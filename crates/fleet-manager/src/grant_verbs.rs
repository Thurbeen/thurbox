use fleet_api::grant::{
    self, Answer, Decision, EndedBy, GRANT_SOURCE_PREFIX, GrantSpec, Phase, TakenBack, TaskRef,
};
use fleet_api::inbox::{CLI_SOURCE_PREFIX, InboxEntry};
use fleet_api::meta::API_VERSION;
use fleet_api::secret_text::{SecretText, refuse_new};
use fleet_api::task::{self, TaskStatus};
use fleet_api::validate::typed;
use fleet_api::{
    Clock, FieldManager, LeaseToken, Millis, Object, Observation, Store, StoreError, secret,
};
use fleet_controllers::GrantController;
use serde_json::json;

use crate::verbs::{CAS_TRIES, refuse_new_secrets};

const MAX_GRANTS_OF_ONE_NAME: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessRequest {
    pub task: TaskRef,
    pub service: String,
    pub scope: String,
    pub reason: String,
    pub until: Option<Millis>,
}

pub fn ask_grant(
    store: &dyn Store,
    clock: &dyn Clock,
    request: AccessRequest,
) -> Result<Object, StoreError> {
    let now = clock.now();
    let mut spec = GrantSpec {
        task: request.task,
        service: request.service,
        scope: request.scope,
        reason: request.reason,
        until: request.until,
        decision: None,
        taken_back: None,
    };
    if spec.until.is_some_and(|until| until <= now) {
        return Err(StoreError::Invalid("--until is in the past".into()));
    }
    let task = known(store.get(task::KIND, &spec.task.name))?
        .ok_or_else(|| StoreError::NotFound(format!("Task/{}", spec.task.name)))?;
    if task.metadata.uid != spec.task.uid {
        return Err(StoreError::Forbidden(format!(
            "{} is another Task now: this session belongs to uid {}",
            task.key(),
            spec.task.uid
        )));
    }
    if grant::is_concluded(&task) {
        return Err(StoreError::Forbidden(format!(
            "Task/{} has a result, so it cannot ask for access; after an amendment, ask again in your next turn",
            spec.task.name
        )));
    }
    spec.task.generation = grant::brief_generation(&task).max(1);
    let task = Observation::Known(Some(task));
    if spec.task_has_ended(&task) == Some(true) {
        return Err(StoreError::Forbidden(format!(
            "Task/{} has ended, so it cannot ask for access",
            spec.task.name
        )));
    }
    let open = known(store.list(grant::KIND))?
        .into_iter()
        .find(|g| is_the_same_open_ask(g, &spec, &task, now).unwrap_or(false));
    if let Some(open) = open {
        return Ok(open);
    }
    let base = format!("{}-{}", short(&spec.task.name), spec.service);
    for n in 1..=MAX_GRANTS_OF_ONE_NAME {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        let obj: Object = serde_json::from_value(json!({
            "apiVersion": API_VERSION,
            "kind": grant::KIND,
            "metadata": {"name": name},
            "spec": spec,
        }))
        .map_err(|e| StoreError::Invalid(format!("Grant/{name}: {e}")))?;
        refuse_new_secrets(store, &obj, &name, SecretText::Refuse)?;
        store.validate(&obj)?;
        match store.create(obj, FieldManager::Apply) {
            Err(StoreError::AlreadyExists(_)) => {}
            done => return done,
        }
        if let Some(found) = known(store.get(grant::KIND, &name))?
            && is_the_same_open_ask(&found, &spec, &task, now)?
        {
            return Ok(found);
        }
    }
    Err(StoreError::Forbidden(format!(
        "{MAX_GRANTS_OF_ONE_NAME} Grants are named {base} already; a person deletes the old ones"
    )))
}

pub fn allow_grant(
    store: &dyn Store,
    clock: &dyn Clock,
    name: &str,
    user: &str,
    secret: Option<String>,
) -> Result<Object, StoreError> {
    if let Some(secret) = &secret
        && known(store.get(secret::KIND, secret))?.is_none()
    {
        return Err(StoreError::NotFound(format!("Secret/{secret}")));
    }
    let done = change(store, clock, name, |spec, now| {
        match &spec.decision {
            None if secret.is_none() && spec.service != grant::GITHUB => {
                return Err(StoreError::Invalid(format!(
                    "name the secret to use: `fleet grant allow {name} --secret NAME`. `fleet list secrets` lists them, and `fleet secret add NAME` makes one"
                )));
            }
            Some(d) if d.answer == Answer::Refused => return Err(already_refused(name)),
            Some(_) if spec.taken_back.is_some() => return Err(taken_back(name)),
            Some(d) if d.secret != secret => {
                return Err(StoreError::Forbidden(format!(
                    "Grant/{name} is already allowed with another Secret; end it, and the worker asks again"
                )));
            }
            Some(_) => {}
            None => {
                spec.decision = Some(Decision {
                    answer: Answer::Allowed,
                    by: user.to_string(),
                    at: now,
                    reason: None,
                    secret: secret.clone(),
                });
            }
        }
        Ok(())
    })?;
    let spec: GrantSpec = typed(grant::KIND, &done.spec)?;
    let text = format!(
        "Grant {name} is allowed: {}, {}. It ends with this Task{}. {}",
        spec.service,
        spec.scope,
        if spec.until.is_some() {
            " or on its end date"
        } else {
            ""
        },
        if spec.service == grant::GITHUB {
            "It records the answer only: the broker cannot sign in to GitHub yet, so it hands out no access.".to_string()
        } else {
            format!(
                "Run a command with it: `fleet grant use {name} -- COMMAND`. The broker adds the secret to the command's requests; you never see it."
            )
        }
    );
    tell(store, clock, &done, "allowed", Teller::Person(user), text)?;
    Ok(done)
}

pub fn refuse_grant(
    store: &dyn Store,
    clock: &dyn Clock,
    name: &str,
    user: &str,
    reason: Option<String>,
    secrets: SecretText,
) -> Result<Object, StoreError> {
    refuse_new(secrets, "the reason", &json!(reason), None)?;
    let done = change(store, clock, name, |spec, now| match &spec.decision {
        Some(_) if spec.taken_back.is_some() => Err(taken_back(name)),
        Some(d) if d.answer == Answer::Allowed => Err(StoreError::Forbidden(format!(
            "Grant/{name} is already allowed; `fleet grant end {name}` takes it back"
        ))),
        Some(_) => Ok(()),
        None => {
            spec.decision = Some(Decision {
                answer: Answer::Refused,
                by: user.to_string(),
                at: now,
                reason: reason.clone(),
                secret: None,
            });
            Ok(())
        }
    })?;
    let spec: GrantSpec = typed(grant::KIND, &done.spec)?;
    let why = spec.decision.as_ref().and_then(|d| d.reason.as_deref());
    let text = match why {
        Some(why) => format!("Grant {name} is refused: {why}"),
        None => format!("Grant {name} is refused. Go on without it."),
    };
    tell(store, clock, &done, "refused", Teller::Person(user), text)?;
    Ok(done)
}

pub fn end_grant(
    store: &dyn Store,
    clock: &dyn Clock,
    name: &str,
    user: &str,
) -> Result<Object, StoreError> {
    let done = change(store, clock, name, |spec, now| {
        match spec.decision.as_ref().map(|d| d.answer) {
            None => Err(StoreError::Forbidden(format!(
                "Grant/{name} is not allowed yet; `fleet grant refuse {name}` answers it"
            ))),
            Some(Answer::Refused) => Err(already_refused(name)),
            Some(Answer::Allowed) => {
                spec.taken_back.get_or_insert_with(|| TakenBack {
                    by: user.to_string(),
                    at: now,
                });
                Ok(())
            }
        }
    })?;
    let text = format!("Grant {name} is taken back. Go on without it, or ask again.");
    tell(store, clock, &done, "ended", Teller::Person(user), text)?;
    Ok(done)
}

fn change(
    store: &dyn Store,
    clock: &dyn Clock,
    name: &str,
    act: impl Fn(&mut GrantSpec, Millis) -> Result<(), StoreError>,
) -> Result<Object, StoreError> {
    for _ in 0..CAS_TRIES {
        let obj = known(store.get(grant::KIND, name))?
            .ok_or_else(|| StoreError::NotFound(format!("Grant/{name}")))?;
        let before: GrantSpec = typed(grant::KIND, &obj.spec)?;
        let now = clock.now();
        let refused = before.decision.as_ref().map(|d| d.answer) == Some(Answer::Refused);
        let ended = match grant::status_of(&obj)? {
            _ if refused => None,
            st if st.phase == Phase::Ended => st.ended_by,
            _ => before.ended_by(&store.get(task::KIND, &before.task.name), now),
        };
        if let Some(by) = ended.filter(|by| *by != EndedBy::Person) {
            let what = match by {
                EndedBy::Date => "its end date passed",
                _ => "its Task ended",
            };
            return Err(StoreError::Forbidden(format!(
                "Grant/{name} has ended: {what}"
            )));
        }
        let mut next = before.clone();
        act(&mut next, now)?;
        if next == before {
            return Ok(obj);
        }
        let spec = serde_json::to_value(&next)
            .map_err(|e| StoreError::Invalid(format!("Grant/{name}: {e}")))?;
        let at = obj.metadata.resource_version;
        match store.update_spec(grant::KIND, name, spec, None, at, FieldManager::Apply) {
            Err(StoreError::Conflict { .. }) => continue,
            done => return done,
        }
    }
    Err(StoreError::Busy(format!(
        "Grant/{name}: kept conflicting with other writers"
    )))
}

#[derive(Clone, Copy)]
pub(crate) enum Teller<'a> {
    Person(&'a str),
    Controller(&'a LeaseToken),
}

pub(crate) fn tell(
    store: &dyn Store,
    clock: &dyn Clock,
    answered: &Object,
    what: &str,
    teller: Teller<'_>,
    text: String,
) -> Result<(), StoreError> {
    let spec: GrantSpec = typed(grant::KIND, &answered.spec)?;
    let key = format!("grant-{}-{what}", answered.metadata.uid);
    let taken_back = spec.taken_back.as_ref().map(|t| t.at);
    let answered_at = taken_back.or(spec.decision.as_ref().map(|d| d.at));
    let (from, by, lease, not_told_again_after) = match teller {
        Teller::Person(user) => (
            format!("{CLI_SOURCE_PREFIX}{user}"),
            FieldManager::Cli,
            None,
            answered_at,
        ),
        Teller::Controller(lease) => (
            format!("{GRANT_SOURCE_PREFIX}{}", answered.metadata.name),
            GrantController::MANAGER,
            Some(lease),
            None,
        ),
    };
    for _ in 0..CAS_TRIES {
        let Some(task) = known(store.get(task::KIND, &spec.task.name))? else {
            return Ok(());
        };
        if task.metadata.uid != spec.task.uid || task.is_deleting() {
            return Ok(());
        }
        let st: TaskStatus = if task.status.is_null() {
            TaskStatus::default()
        } else {
            typed(task::KIND, &task.status)?
        };
        if st.deliveries.delivered(&key)
            || st.inbox.iter().any(|e| e.key == key)
            || not_told_again_after.is_some_and(|at| st.deliveries.forgot_some_since(at))
        {
            return Ok(());
        }
        let entry = InboxEntry {
            key: key.clone(),
            from: from.clone(),
            text: text.clone(),
            about: None,
            answers: Vec::new(),
            amends: None,
            notice: None,
            thread: None,
            queued_at: clock.now(),
        };
        let at = task.metadata.resource_version;
        match store.append_inbox(&spec.task.name, entry, at, by.clone(), lease) {
            Err(StoreError::Conflict { .. }) => continue,
            done => return done.map(|_| ()),
        }
    }
    Err(StoreError::Busy(format!(
        "{} is answered, but its Task kept changing; run the command again to tell the worker",
        answered.key()
    )))
}

fn is_the_same_open_ask(
    found: &Object,
    asked: &GrantSpec,
    task: &Observation<Option<Object>>,
    now: Millis,
) -> Result<bool, StoreError> {
    let spec: GrantSpec = typed(grant::KIND, &found.spec)?;
    let refused = spec.decision.as_ref().map(|d| d.answer) == Some(Answer::Refused);
    let over = refused || spec.ended_by(task, now).is_some() || grant::status_of(found)?.is_final();
    Ok(!over && spec.asks_the_same_as(asked) && !found.is_deleting())
}

fn taken_back(name: &str) -> StoreError {
    StoreError::Forbidden(format!(
        "Grant/{name} has ended: a person took it back; the worker asks again"
    ))
}

fn already_refused(name: &str) -> StoreError {
    StoreError::Forbidden(format!(
        "Grant/{name} is already refused; the worker asks again"
    ))
}

fn short(task: &str) -> &str {
    task[..task.len().min(180)].trim_end_matches(['-', '.'])
}

fn known<T>(seen: Observation<T>) -> Result<T, StoreError> {
    match seen {
        Observation::Known(found) => Ok(found),
        Observation::Unknown { why } => Err(StoreError::Unknown(why)),
    }
}
