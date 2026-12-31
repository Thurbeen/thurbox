use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fleet_api::Millis;
use serde::{Deserialize, Serialize};

const FILE: &str = "uses.ndjson";
const OLDER: &str = "uses.1.ndjson";
const LARGEST: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Use {
    pub at: Millis,
    pub grant: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub outcome: UseOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UseOutcome {
    Allowed,
    Refused,
}

#[derive(Debug)]
pub struct UseLog {
    dir: PathBuf,
    file: Mutex<File>,
}

impl UseLog {
    pub fn open(dir: &Path) -> io::Result<UseLog> {
        Ok(UseLog {
            dir: dir.to_path_buf(),
            file: Mutex::new(append_to(dir)?),
        })
    }

    pub fn write(&self, used: &Use) -> io::Result<()> {
        let mut line = serde_json::to_string(used)?;
        line.push('\n');
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if file.metadata()?.len() >= LARGEST {
            match fs::rename(self.dir.join(FILE), self.dir.join(OLDER)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            *file = append_to(&self.dir)?;
        }
        let whole_lines = file.metadata()?.len();
        file.write_all(line.as_bytes()).or_else(|e| {
            file.set_len(whole_lines)?;
            Err(e)
        })
    }

    pub fn read(dir: &Path) -> io::Result<Vec<Use>> {
        let mut uses = Vec::new();
        for name in [OLDER, FILE] {
            let text = match fs::read_to_string(dir.join(name)) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            uses.extend(text.lines().filter_map(|l| serde_json::from_str(l).ok()));
        }
        Ok(uses)
    }
}

fn append_to(dir: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(dir.join(FILE))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_log_that_was_only_half_put_aside_goes_on() {
        let dir = std::env::temp_dir().join(format!("fleet-uses-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let log = UseLog::open(&dir).unwrap();
        log.file.lock().unwrap().set_len(LARGEST).unwrap();
        fs::rename(dir.join(FILE), dir.join(OLDER)).unwrap();
        let used = Use {
            at: 1,
            grant: "exporter-shop".into(),
            grant_uid: None,
            task: None,
            caller_uid: None,
            method: None,
            host: None,
            path: None,
            outcome: UseOutcome::Allowed,
            why: None,
        };
        log.write(&used).unwrap();
        let read = UseLog::read(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read, [used]);
    }
}
