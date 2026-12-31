use std::collections::HashMap;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fleet_api::grant::{self, GrantSpec, Readiness};
use fleet_api::secret::{self, SecretSpec};
use fleet_api::validate::typed;
use fleet_api::{Clock, Object, Observation, Store, task};
use rustix::process::{DumpableBehavior, set_dumpable_behavior};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::client::dir_in;
use crate::held::{Held, Missing, Wanted};
use crate::keyring::Keyring;
use crate::service::{BrokerConfig, ServiceConfig};
use crate::source::{SourceError, Value};
use crate::uses::{Use, UseLog, UseOutcome};
use crate::wire::{Reply, Request, Save};
use crate::{caller, proxy, socket};

const USE_PATIENCE: Duration = Duration::from_secs(60);
const LOOK_FOR_ENDED_GRANTS: Duration = Duration::from_secs(2);
const GOES_ON_UNCHECKED_FOR: Duration = Duration::from_secs(10);
pub const AFTER_A_FAILED_ACCEPT: Duration = Duration::from_millis(100);
const GRANT_URL_ENV: &str = "FLEET_GRANT_URL";

pub type SharedStore = Arc<dyn Store + Send + Sync>;

pub struct Broker {
    store: SharedStore,
    clock: Arc<dyn Clock + Send + Sync>,
    services: BrokerConfig,
    held: Arc<Held>,
    passes: Mutex<HashMap<String, Lent>>,
    log: UseLog,
    pub port: u16,
}

#[derive(Debug, Clone)]
pub struct Pass {
    pub grant: String,
    grant_uid: String,
    pub caller_uid: String,
    closed: watch::Receiver<()>,
}

struct Lent {
    pass: Pass,
    closes_the_pass_on_drop: Option<watch::Sender<()>>,
    checked: Instant,
}

pub struct Allowed {
    pub service: ServiceConfig,
    grant_uid: String,
    task: String,
    wanted: Wanted,
}

pub struct Refusal {
    pub why: String,
    grant: Option<(String, String)>,
}

pub fn serve(
    store: SharedStore,
    clock: Arc<dyn Clock + Send + Sync>,
    services: BrokerConfig,
    data_dir: &Path,
) -> io::Result<()> {
    set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    let dir = dir_in(data_dir);
    let _only_broker = socket::be_the_only_broker(&dir)?;
    stop_with_the_manager();
    let control = socket::listen(&dir)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let broker = Arc::new(Broker {
        store,
        clock,
        services,
        held: Held::new(vec![Box::new(Keyring)]),
        passes: Mutex::default(),
        log: UseLog::open(&dir)?,
        port: listener.local_addr()?.port(),
    });
    proxy::start(listener, broker.clone())?;
    let sweeper = broker.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(LOOK_FOR_ENDED_GRANTS);
            sweeper.forget_ended();
        }
    });
    for stream in control.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(e) => {
                eprintln!("broker: {e}");
                std::thread::sleep(AFTER_A_FAILED_ACCEPT);
                continue;
            }
        };
        let broker = broker.clone();
        std::thread::spawn(move || {
            if let Err(e) = broker.answer(&stream) {
                eprintln!("broker: {e}");
            }
        });
    }
    Ok(())
}

fn stop_with_the_manager() {
    std::thread::spawn(|| {
        let mut held_open_by_the_manager = io::stdin();
        let mut rest = [0; 64];
        while held_open_by_the_manager
            .read(&mut rest)
            .is_ok_and(|n| n > 0)
        {}
        std::process::exit(0);
    });
}

fn secret_of<'a>(name: &str, spec: &'a GrantSpec) -> Result<&'a String, String> {
    let decision = spec.decision.as_ref();
    decision.and_then(|d| d.secret.as_ref()).ok_or_else(|| {
        format!(
            "it was allowed without a Secret; a person ends it with `fleet grant end {name}`, then ask again"
        )
    })
}

impl Broker {
    fn answer(&self, stream: &UnixStream) -> io::Result<()> {
        let request: Request = match socket::first_line(stream) {
            Ok(request) => request,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        let reply = match request {
            Request::Readiness { grant, patience_ms } => {
                match self.readiness(&grant, Duration::from_millis(patience_ms)) {
                    Observation::Known(readiness) => Reply::Readiness(readiness),
                    Observation::Unknown { why } => Reply::Unknown(why),
                }
            }
            Request::Use { grant } => return self.lend(stream, &grant),
            Request::Sources => {
                let sources = self.held.sources();
                Reply::Sources(sources.iter().map(|s| s.report()).collect())
            }
            Request::Save(save) => done(from_a_person(stream).and_then(|()| self.save(save))),
            Request::Unlock { source } => done(from_a_person(stream).and_then(|()| {
                let source = self.held.source(&source)?;
                source.unlock().map_err(|e| source.explain(e))
            })),
        };
        socket::send(stream, &reply)
    }

    fn lend(&self, stream: &UnixStream, grant: &str) -> io::Result<()> {
        let opened = one_task(stream)
            .map_err(|why| (why, None))
            .and_then(|caller| self.open(grant, &caller).map_err(|why| (why, Some(caller))));
        let (pass, env) = match opened {
            Ok(opened) => opened,
            Err((refusal, caller)) => {
                self.note_refusal(grant, &refusal, caller)?;
                return socket::send(stream, &Reply::Refused(refusal.why));
            }
        };
        let sent = socket::send(stream, &Reply::Opened(env));
        socket::wait_for_hang_up(stream);
        self.passes().remove(&pass);
        sent
    }

    fn open(
        &self,
        name: &str,
        caller_uid: &str,
    ) -> Result<(String, std::collections::BTreeMap<String, String>), Refusal> {
        let allowed = self.allowed(name, None, caller_uid)?;
        self.value(name, &allowed, USE_PATIENCE)
            .map_err(|why| allowed.refuse(name, why))?;
        let pass = new_pass().map_err(|e| allowed.refuse(name, e.to_string()))?;
        let address = format!("http://127.0.0.1:{}/{pass}", self.port);
        let mut env = allowed.service.env_for(&address);
        env.insert(GRANT_URL_ENV.into(), address);
        let (sender, closed) = watch::channel(());
        let lent = Lent {
            pass: Pass {
                grant: name.into(),
                grant_uid: allowed.grant_uid,
                caller_uid: caller_uid.into(),
                closed,
            },
            closes_the_pass_on_drop: Some(sender),
            checked: Instant::now(),
        };
        self.passes().insert(pass.clone(), lent);
        Ok((pass, env))
    }

    pub fn pass(&self, pass: &str) -> Option<Pass> {
        self.passes().get(pass).map(|lent| lent.pass.clone())
    }

    pub fn allowed_by(&self, pass: &Pass) -> Result<(Allowed, Value), Refusal> {
        let check = || self.allowed(&pass.grant, Some(&pass.grant_uid), &pass.caller_uid);
        let before = check()?;
        let value = self
            .value(&pass.grant, &before, USE_PATIENCE)
            .map_err(|why| before.refuse(&pass.grant, why))?;
        let now = check()?;
        if now.wanted != before.wanted {
            return Err(now.refuse(&pass.grant, "its Secret changed; try again".into()));
        }
        if pass.is_closed() {
            return Err(now.refuse(
                &pass.grant,
                "this access is over; run `fleet grant use` again".into(),
            ));
        }
        Ok((now, value))
    }

    fn allowed(&self, name: &str, uid: Option<&str>, caller: &str) -> Result<Allowed, Refusal> {
        let unnamed = |why: String| Refusal { why, grant: None };
        let object = match self.store.get(grant::KIND, name) {
            Observation::Known(Some(object)) if !object.is_deleting() => object,
            Observation::Known(_) => return Err(unnamed(format!("there is no Grant {name}"))),
            Observation::Unknown { why } => {
                return Err(unnamed(format!("could not read the Grant {name}: {why}")));
            }
        };
        let refuse = |why: String| Refusal {
            why: format!("Grant/{name}: {why}"),
            grant: Some((name.to_string(), object.metadata.uid.clone())),
        };
        if uid.is_some_and(|uid| uid != object.metadata.uid) {
            return Err(refuse("the Grant has ended".into()));
        }
        let spec: GrantSpec =
            typed(grant::KIND, &object.spec).map_err(|e| refuse(e.to_string()))?;
        let status = grant::status_of(&object).map_err(|e| refuse(e.to_string()))?;
        let task = self.store.get(task::KIND, &spec.task.name);
        grant::allows(&spec, &status, caller, &task, self.clock.now()).map_err(&refuse)?;
        let service = self.services.find(&spec.service).map_err(&refuse)?.clone();
        let wanted = self.wanted(name, &spec).map_err(refuse)?;
        Ok(Allowed {
            service,
            grant_uid: object.metadata.uid,
            task: spec.task.name,
            wanted,
        })
    }

    fn wanted(&self, grant: &str, spec: &GrantSpec) -> Result<Wanted, String> {
        let name = secret_of(grant, spec)?;
        let object = match self.store.get(secret::KIND, name) {
            Observation::Known(Some(object)) if !object.is_deleting() => object,
            Observation::Known(_) => {
                return Err(format!("the Secret {name} is gone; make it again"));
            }
            Observation::Unknown { why } => {
                return Err(format!("could not read the Secret {name}: {why}"));
            }
        };
        let secret: SecretSpec = typed(secret::KIND, &object.spec).map_err(|e| e.to_string())?;
        Ok(Wanted {
            secret_uid: object.metadata.uid,
            secret_generation: object.metadata.generation,
            source: secret.source,
            item: secret.item,
            field: secret.field,
        })
    }

    fn value(&self, name: &str, allowed: &Allowed, patience: Duration) -> Result<Value, String> {
        let grant = (name, allowed.grant_uid.as_str());
        self.held
            .value(grant, &allowed.wanted, patience)
            .map_err(|missing| match missing {
                Missing::StillReading => {
                    format!("{} has not answered yet; try again", allowed.wanted.source)
                }
                Missing::Source(why) => match self.held.source(&allowed.wanted.source) {
                    Ok(source) => source.explain(why),
                    Err(unknown) => unknown,
                },
            })
    }

    fn readiness(&self, name: &str, patience: Duration) -> Observation<Readiness> {
        let unknown = |why: String| Observation::Unknown { why };
        let spec = match self.store.get(grant::KIND, name) {
            Observation::Known(Some(object)) => typed::<GrantSpec>(grant::KIND, &object.spec),
            Observation::Known(None) => return unknown(format!("there is no Grant {name}")),
            Observation::Unknown { why } => return unknown(why),
        };
        let spec = match spec {
            Ok(spec) => spec,
            Err(e) => return unknown(e.to_string()),
        };
        if let Some(missing) = self.services.what_misses(&spec.service) {
            return Observation::Known(missing);
        }
        if let Err(why) = secret_of(name, &spec) {
            return Observation::Known(Readiness::CannotBeUsed(why));
        }
        if let Err(why) = self.wanted(name, &spec) {
            return Observation::Known(Readiness::SetupNeeded(why));
        }
        let allowed = match self.allowed(name, None, &spec.task.uid) {
            Ok(allowed) => allowed,
            Err(refusal) => return unknown(refusal.why),
        };
        let grant = (name, allowed.grant_uid.as_str());
        match self.held.value(grant, &allowed.wanted, patience) {
            Ok(_) => Observation::Known(Readiness::Ready),
            Err(Missing::StillReading) => unknown("the broker is reading the secret".into()),
            Err(Missing::Source(SourceError::Locked)) => {
                Observation::Known(Readiness::SourceLocked(allowed.wanted.source))
            }
            Err(Missing::Source(SourceError::Setup(why))) => {
                Observation::Known(Readiness::SetupNeeded(why))
            }
            Err(Missing::Source(SourceError::Unknown(why))) => unknown(why),
        }
    }

    fn save(&self, save: Save) -> Result<(), String> {
        let value = Value::new(Zeroizing::new(save.value))?;
        let source = self.held.source(&save.source)?;
        source
            .save(&save.item, &save.label, &value)
            .map_err(|e| source.explain(e))?;
        self.held.forget_item(&save.source, &save.item);
        Ok(())
    }

    fn forget_ended(&self) {
        self.held
            .forget_ended(|name, uid| self.is_in_use(name, uid) != Observation::Known(false));
        let lent: Vec<(String, Pass)> = self
            .passes()
            .iter()
            .map(|(key, lent)| (key.clone(), lent.pass.clone()))
            .collect();
        for (key, pass) in lent {
            let in_use = self.is_in_use(&pass.grant, &pass.grant_uid);
            if let Some(lent) = self.passes().get_mut(&key) {
                lent.go_on_if(&in_use);
            }
        }
    }

    fn is_in_use(&self, name: &str, uid: &str) -> Observation<bool> {
        let grant: Object = match self.store.get(grant::KIND, name) {
            Observation::Known(Some(grant)) if grant.metadata.uid == uid => grant,
            Observation::Known(_) => return Observation::Known(false),
            Observation::Unknown { why } => return Observation::Unknown { why },
        };
        let task = match grant.spec["task"]["name"].as_str() {
            Some(task) => self.store.get(task::KIND, task),
            None => return Observation::Known(false),
        };
        match (grant::is_in_use(&grant, &task, self.clock.now()), task) {
            (true, Observation::Unknown { why }) => Observation::Unknown { why },
            (in_use, _) => Observation::Known(in_use),
        }
    }

    pub fn note(&self, mut used: Use) -> io::Result<()> {
        used.at = self.clock.now();
        self.log.write(&used)
    }

    fn note_refusal(
        &self,
        asked: &str,
        refusal: &Refusal,
        caller_uid: Option<String>,
    ) -> io::Result<()> {
        let stored = || match self.store.get(grant::KIND, asked) {
            Observation::Known(Some(grant)) => Some((asked.to_string(), grant.metadata.uid)),
            _ => None,
        };
        let Some((grant, grant_uid)) = refusal.grant.clone().or_else(stored) else {
            return Ok(());
        };
        self.note(Use {
            at: 0,
            grant,
            grant_uid: Some(grant_uid),
            task: None,
            caller_uid,
            method: None,
            host: None,
            path: None,
            outcome: UseOutcome::Refused,
            why: Some(refusal.why.clone()),
        })
    }

    fn passes(&self) -> std::sync::MutexGuard<'_, HashMap<String, Lent>> {
        self.passes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Lent {
    fn go_on_if(&mut self, in_use: &Observation<bool>) {
        if *in_use == Observation::Known(true) {
            self.checked = Instant::now();
        }
        let ended = *in_use == Observation::Known(false);
        if ended || self.checked.elapsed() >= GOES_ON_UNCHECKED_FOR {
            self.closes_the_pass_on_drop = None;
        }
    }
}

impl Allowed {
    fn refuse(&self, grant: &str, why: String) -> Refusal {
        Refusal {
            why: format!("Grant/{grant}: {why}"),
            grant: Some((grant.into(), self.grant_uid.clone())),
        }
    }
}

impl Pass {
    fn is_closed(&self) -> bool {
        self.closed.has_changed().is_err()
    }

    pub async fn closes(mut self) {
        while self.closed.changed().await.is_ok() {}
    }

    pub fn used(&self, allowed: Option<&Allowed>, why: Option<String>) -> Use {
        Use {
            at: 0,
            grant: self.grant.clone(),
            grant_uid: Some(self.grant_uid.clone()),
            task: allowed.map(|a| a.task.clone()),
            caller_uid: Some(self.caller_uid.clone()),
            method: None,
            host: None,
            path: None,
            outcome: if why.is_some() {
                UseOutcome::Refused
            } else {
                UseOutcome::Allowed
            },
            why,
        }
    }
}

fn done(outcome: Result<(), String>) -> Reply {
    outcome.map_or_else(Reply::Refused, |()| Reply::Done)
}

fn from_a_person(stream: &UnixStream) -> Result<(), String> {
    let uids = caller::task_uids(stream).map_err(|e| format!("could not tell who asks: {e}"))?;
    if uids.is_empty() {
        return Ok(());
    }
    Err("this is refused inside a Task; a person runs it, in a terminal outside the Task".into())
}

fn one_task(stream: &UnixStream) -> Result<String, Refusal> {
    let refuse = |why: String| Refusal { why, grant: None };
    let uids =
        caller::task_uids(stream).map_err(|e| refuse(format!("could not tell who asks: {e}")))?;
    let mut uids = uids.into_iter();
    match (uids.next(), uids.next()) {
        (Some(uid), None) => Ok(uid),
        (None, _) => Err(refuse(
            "a Grant is used only inside a Task: it belongs to the Task that asked".into(),
        )),
        (Some(_), Some(_)) => Err(refuse(
            "the command runs under more than one Task, so the broker cannot tell which one asks"
                .into(),
        )),
    }
}

fn new_pass() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lent_and_last_checked(ago: Duration) -> Lent {
        let (sender, closed) = watch::channel(());
        Lent {
            pass: Pass {
                grant: "g".into(),
                grant_uid: "u".into(),
                caller_uid: "c".into(),
                closed,
            },
            closes_the_pass_on_drop: Some(sender),
            checked: Instant::now().checked_sub(ago).expect("a time before"),
        }
    }

    #[test]
    fn a_good_check_lets_a_pass_go_on_and_starts_the_time_again() {
        let too_long = GOES_ON_UNCHECKED_FOR + Duration::from_secs(1);
        let unknown = Observation::Unknown {
            why: "made up".into(),
        };
        let mut lent = lent_and_last_checked(too_long);
        lent.go_on_if(&Observation::Known(true));
        lent.go_on_if(&unknown);
        assert!(!lent.pass.is_closed());

        let mut lent = lent_and_last_checked(too_long);
        lent.go_on_if(&unknown);
        assert!(lent.pass.is_closed());

        let mut lent = lent_and_last_checked(Duration::ZERO);
        lent.go_on_if(&Observation::Known(false));
        assert!(lent.pass.is_closed());
    }
}
