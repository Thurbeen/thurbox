use std::path::Path;
use std::time::{Duration, Instant};

use fleet_broker::Client;

use crate::config::Config;
use crate::{Failure, fail};

const START_BOUND: Duration = Duration::from_secs(5);
const BETWEEN_STARTS: Duration = Duration::from_secs(5);

pub struct Kept {
    client: Client,
    launch: Box<dyn Fn() -> std::io::Result<fleet_exec::Kept>>,
    process: Option<fleet_exec::Kept>,
    last_start: Instant,
}

impl Kept {
    pub fn beside_the_manager(client: Client, config: &Path, data_dir: &Path) -> Kept {
        let (config, data_dir) = (config.to_path_buf(), data_dir.to_path_buf());
        let mut kept = Kept {
            client,
            launch: Box::new(move || launch(&config, &data_dir)),
            process: None,
            last_start: Instant::now(),
        };
        if cfg!(target_os = "linux") {
            kept.start();
            kept.wait_until_it_answers();
        }
        kept
    }

    pub fn start_again_if_gone(&mut self) {
        let gone = self.process.as_mut().is_none_or(|p| p.has_exited());
        if cfg!(target_os = "linux") && gone && self.last_start.elapsed() >= BETWEEN_STARTS {
            eprintln!("the broker stopped; starting it again");
            self.start();
        }
    }

    fn start(&mut self) {
        self.process = None;
        self.last_start = Instant::now();
        match (self.launch)() {
            Ok(process) => self.process = Some(process),
            Err(e) => eprintln!("could not start the broker: {e}"),
        }
    }

    fn wait_until_it_answers(&mut self) {
        while !self.client.is_up() && self.last_start.elapsed() < START_BOUND {
            if self.process.as_mut().is_none_or(|p| p.has_exited()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn launch(config: &Path, data_dir: &Path) -> std::io::Result<fleet_exec::Kept> {
    let mut spec = fleet_exec::Spec::new(std::env::current_exe()?, Duration::ZERO);
    if config.exists() {
        spec = spec.arg("--config").arg(config);
    }
    fleet_exec::keep(&spec.arg("--data-dir").arg(data_dir).arg("broker"))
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_manager_does_not_wait_for_a_broker_that_it_starts_again() {
        let never_answers = || {
            let forever = fleet_exec::Spec::new("sleep", Duration::ZERO).arg("infinity");
            fleet_exec::keep(&forever)
        };
        let mut kept = Kept {
            client: Client::new(Path::new("/no/broker/is/here")),
            launch: Box::new(never_answers),
            process: None,
            last_start: Instant::now() - BETWEEN_STARTS,
        };
        let asked = Instant::now();
        kept.start_again_if_gone();
        let waited = asked.elapsed();
        assert!(kept.process.is_some(), "the broker was started");
        assert!(waited < Duration::from_millis(400), "waited {waited:?}");
    }
}
