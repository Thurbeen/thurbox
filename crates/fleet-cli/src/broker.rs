use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fleet_broker::Client;

use crate::config::Config;
use crate::{Failure, fail};

const START_BOUND: Duration = Duration::from_secs(5);
const START_BOUND_UNDER_THE_LEASE: Duration = Duration::from_millis(500);
const BETWEEN_STARTS: Duration = Duration::from_secs(5);

pub struct Kept {
    client: Client,
    config: PathBuf,
    data_dir: PathBuf,
    process: Option<fleet_exec::Kept>,
    last_start: Instant,
}

impl Kept {
    pub fn beside_the_manager(client: Client, config: &Path, data_dir: &Path) -> Kept {
        let mut kept = Kept {
            client,
            config: config.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            process: None,
            last_start: Instant::now(),
        };
        if cfg!(target_os = "linux") {
            kept.start(START_BOUND);
        }
        kept
    }

    pub fn start_again_if_gone(&mut self) {
        let gone = self.process.as_mut().is_none_or(|p| p.has_exited());
        if cfg!(target_os = "linux") && gone && self.last_start.elapsed() >= BETWEEN_STARTS {
            eprintln!("the broker stopped; starting it again");
            self.start(START_BOUND_UNDER_THE_LEASE);
        }
    }

    fn start(&mut self, bound: Duration) {
        self.process = None;
        self.last_start = Instant::now();
        match self.launch() {
            Ok(process) => self.process = Some(process),
            Err(e) => {
                eprintln!("could not start the broker: {e}");
                return;
            }
        }
        while !self.client.is_up() && self.last_start.elapsed() < bound {
            if self.process.as_mut().is_none_or(|p| p.has_exited()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn launch(&self) -> std::io::Result<fleet_exec::Kept> {
        let mut spec = fleet_exec::Spec::new(std::env::current_exe()?, Duration::ZERO);
        if self.config.exists() {
            spec = spec.arg("--config").arg(&self.config);
        }
        fleet_exec::keep(&spec.arg("--data-dir").arg(&self.data_dir).arg("broker"))
    }
}

#[cfg(target_os = "linux")]
pub fn cmd_broker(config: &Config, data_dir: &Path) -> Result<(), Failure> {
    use std::sync::Arc;
    let store = fleet_store::FileStore::open(data_dir)?;
    let clock = Arc::new(fleet_store::SystemClock);
    fleet_broker::serve(Arc::new(store), clock, config.broker.clone(), data_dir)
        .map_err(|e| fail(format!("broker: {e}")))
}

#[cfg(not(target_os = "linux"))]
pub fn cmd_broker(_config: &Config, _data_dir: &Path) -> Result<(), Failure> {
    Err(fail(fleet_broker::BrokerError::NotOnThisSystem.to_string()))
}
