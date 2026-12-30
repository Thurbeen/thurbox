use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use fleet_api::grant::{Broker, Readiness};
use fleet_api::{Millis, Object, Observation};

use crate::service::BrokerConfig;
use crate::wire::{Reply, Request, SourceReport};

pub use crate::wire::Save as SaveItem;

const QUICK_MS: Millis = 2_000;
const SETTLING_MS: Millis = 1_000;
const SWEEP_MS: Millis = 750;
const PATIENCE_OF_A_SWEEP_MS: Millis = 100;
const READING_MS: Millis = 90_000;
const PROMPT_MS: Millis = 180_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerError {
    Down,
    NotOnThisSystem,
    Refused(String),
    Unknown(String),
}

impl std::fmt::Display for BrokerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrokerError::Down => f.write_str("the broker does not run on this machine; `fleet up` starts it, and a Grant works only on the machine of `fleet up`"),
            BrokerError::NotOnThisSystem => {
                f.write_str("Fleet has a broker on Linux only, WSL included")
            }
            BrokerError::Refused(why) => f.write_str(why),
            BrokerError::Unknown(why) => write!(f, "no answer from the broker: {why}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Client {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    dir: PathBuf,
    services: BrokerConfig,
}

#[derive(Debug)]
pub struct Opened {
    pub env: BTreeMap<String, String>,
    #[cfg(target_os = "linux")]
    _pass_lives_while_open: std::os::unix::net::UnixStream,
}

impl Client {
    pub fn new(data_dir: &Path) -> Client {
        Client {
            dir: crate::client::dir_in(data_dir),
            services: BrokerConfig::default(),
        }
    }

    pub fn for_the_manager(data_dir: &Path, services: &BrokerConfig) -> Client {
        Client {
            services: services.clone(),
            ..Client::new(data_dir)
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn is_up(&self) -> bool {
        #[cfg(target_os = "linux")]
        return crate::socket::connect(&self.dir).is_ok();
        #[cfg(not(target_os = "linux"))]
        return false;
    }

    pub fn save(&self, item: SaveItem) -> Result<(), BrokerError> {
        self.done(&Request::Save(item), READING_MS)
    }

    pub fn unlock(&self, source: &str) -> Result<(), BrokerError> {
        let source = source.to_string();
        self.done(&Request::Unlock { source }, PROMPT_MS)
    }

    pub fn sources(&self) -> Result<Vec<SourceReport>, BrokerError> {
        match self.call(&Request::Sources, READING_MS)?.0 {
            Reply::Sources(sources) => Ok(sources),
            other => Err(unexpected(&other)),
        }
    }

    pub fn settled_readiness(&self, grant: &str) -> Result<Readiness, BrokerError> {
        self.readiness_within(grant, SETTLING_MS, QUICK_MS)
    }

    fn readiness_within(
        &self,
        grant: &str,
        patience_ms: u64,
        bound: Millis,
    ) -> Result<Readiness, BrokerError> {
        let grant = grant.to_string();
        let request = Request::Readiness { grant, patience_ms };
        match self.call(&request, bound)?.0 {
            Reply::Readiness(readiness) => Ok(readiness),
            other => Err(unexpected(&other)),
        }
    }

    fn done(&self, request: &Request, bound: Millis) -> Result<(), BrokerError> {
        match self.call(request, bound)?.0 {
            Reply::Done => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn open(&self, grant: &str) -> Result<Opened, BrokerError> {
        let grant = grant.to_string();
        match self.call(&Request::Use { grant }, READING_MS)? {
            (Reply::Opened(env), stream) => Ok(Opened {
                env,
                _pass_lives_while_open: stream,
            }),
            (other, _) => Err(unexpected(&other)),
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn open(&self, _grant: &str) -> Result<Opened, BrokerError> {
        Err(BrokerError::NotOnThisSystem)
    }

    #[cfg(target_os = "linux")]
    fn call(
        &self,
        request: &Request,
        bound: Millis,
    ) -> Result<(Reply, std::os::unix::net::UnixStream), BrokerError> {
        use std::io::ErrorKind::{ConnectionRefused, NotFound};
        let stream = crate::socket::connect(&self.dir).map_err(|e| match e.kind() {
            NotFound | ConnectionRefused => BrokerError::Down,
            _ => BrokerError::Unknown(e.to_string()),
        })?;
        crate::socket::ask(&stream, request, std::time::Duration::from_millis(bound))
            .map(|reply| (reply, stream))
            .map_err(|e| BrokerError::Unknown(e.to_string()))
    }

    #[cfg(not(target_os = "linux"))]
    fn call(&self, _request: &Request, _bound: Millis) -> Result<(Reply, ()), BrokerError> {
        Err(BrokerError::NotOnThisSystem)
    }
}

pub fn dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("broker")
}

fn unexpected(reply: &Reply) -> BrokerError {
    match reply {
        Reply::Refused(why) => BrokerError::Refused(why.clone()),
        Reply::Unknown(why) => BrokerError::Unknown(why.clone()),
        _ => BrokerError::Unknown("it speaks another version; restart fleet up".into()),
    }
}

impl Broker for Client {
    fn readiness(&self, grant: &Object) -> Observation<Readiness> {
        let service = grant.spec["service"].as_str().unwrap_or_default();
        if let Some(missing) = self.services.what_misses(service) {
            return Observation::Known(missing);
        }
        match self.readiness_within(&grant.metadata.name, PATIENCE_OF_A_SWEEP_MS, SWEEP_MS) {
            Ok(readiness) => Observation::Known(readiness),
            Err(BrokerError::Down) => Observation::Known(Readiness::BrokerDown),
            Err(never @ BrokerError::NotOnThisSystem) => {
                Observation::Known(Readiness::CannotBeUsed(never.to_string()))
            }
            Err(e) => Observation::Unknown { why: e.to_string() },
        }
    }

    fn operation_bound(&self) -> Millis {
        if self.services.services.is_empty() {
            return 0;
        }
        let write_and_read = 2;
        SWEEP_MS * write_and_read
    }
}
