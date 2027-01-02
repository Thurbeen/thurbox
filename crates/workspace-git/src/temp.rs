use std::fs::{self, TryLockError};
use std::io::{ErrorKind, Result as IoResult};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::{Config, check_key, digest, remove_dir};

const LOCK: &str = ".lock";

const RELEASED_BUT_IN_PLACE: &str = ".released-temp";

const LONGEST_SWEEP: Duration = Duration::from_secs(1);

const LONGEST_WAIT_FOR_THE_LOCK: Duration = Duration::from_millis(500);

const NAME_LENGTH: usize = 12;

pub fn make_temp(cfg: &Config, key: &str) -> Result<PathBuf, String> {
    check_key(key)?;
    let folder = folder_of(cfg, key);
    make_own_dir(&cfg.temp_root)?;
    let cannot = |e| format!("cannot make {}: {e}", folder.display());
    {
        let _lock = lock(cfg).map_err(cannot)?;
        match fs::remove_file(released_mark(cfg, key)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(cannot(e)),
            _ => {}
        }
    }
    make_own_dir(&folder)?;
    Ok(folder)
}

pub fn find_temp(cfg: &Config, key: &str) -> Result<Option<PathBuf>, String> {
    check_key(key)?;
    let folder = folder_of(cfg, key);
    for dir in [&cfg.temp_root, &folder] {
        if !is_own_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
            return Ok(None);
        }
    }
    Ok(Some(folder))
}

pub(crate) fn release_temp(cfg: &Config, key: &str) {
    retire_or_mark(cfg, key);
    let (ends, ended) = mpsc::channel::<()>();
    let cfg = cfg.clone();
    let _ = thread::Builder::new().spawn(move || {
        let _ends = ends;
        retire_the_marked(&cfg);
        delete_the_retired(&cfg.temp_root);
    });
    let _ = ended.recv_timeout(LONGEST_SWEEP);
}

fn retire_or_mark(cfg: &Config, key: &str) {
    if let Ok(false) = is_own_dir(&cfg.temp_root) {
        return;
    }
    let held = lock_within(cfg, LONGEST_WAIT_FOR_THE_LOCK);
    let a_start_may_hold_it = matches!(held, Err(TryLockError::WouldBlock));
    if retire(cfg, key).is_err() && !a_start_may_hold_it {
        let _ = mark_released(cfg, key);
    }
}

fn folder_of(cfg: &Config, key: &str) -> PathBuf {
    let name = digest(&format!("{}\n{key}", cfg.root.display()));
    cfg.temp_root.join(&name[..NAME_LENGTH])
}

fn released_mark(cfg: &Config, key: &str) -> PathBuf {
    cfg.root.join(RELEASED_BUT_IN_PLACE).join(key)
}

fn mark_released(cfg: &Config, key: &str) -> IoResult<()> {
    fs::create_dir_all(cfg.root.join(RELEASED_BUT_IN_PLACE))?;
    fs::write(released_mark(cfg, key), "")
}

fn lock(cfg: &Config) -> IoResult<fs::File> {
    let file = fs::File::create(cfg.temp_root.join(LOCK))?;
    file.lock()?;
    Ok(file)
}

fn lock_within(cfg: &Config, limit: Duration) -> Result<fs::File, TryLockError> {
    let file = fs::File::create(cfg.temp_root.join(LOCK)).map_err(TryLockError::Error)?;
    let deadline = Instant::now() + limit;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    }
}

fn retire(cfg: &Config, key: &str) -> IoResult<()> {
    if !is_own_dir(&cfg.temp_root)? {
        return Ok(());
    }
    let folder = folder_of(cfg, key);
    match fs::rename(&folder, retired_now(&folder)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn retire_the_marked(cfg: &Config) {
    let marks = fs::read_dir(cfg.root.join(RELEASED_BUT_IN_PLACE));
    for mark in marks.into_iter().flatten().flatten() {
        let Ok(_lock) = lock(cfg) else {
            return;
        };
        let key = mark.file_name();
        if mark.path().exists() && retire(cfg, &key.to_string_lossy()).is_ok() {
            let _ = fs::remove_file(mark.path());
        }
    }
}

fn delete_the_retired(temp_root: &Path) {
    if !is_own_dir(temp_root).unwrap_or(false) {
        return;
    }
    let Ok(real_root) = temp_root.canonicalize() else {
        return;
    };
    let mut retired: Vec<(u128, PathBuf)> = fs::read_dir(real_root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((retired_at(&entry.path())?, entry.path())))
        .collect();
    retired.sort();
    for (_, folder) in retired {
        let behind_the_others = retired_now(&folder);
        if fs::rename(&folder, &behind_the_others).is_ok() {
            let _ = remove_dir(&behind_the_others);
        }
    }
}

fn retired_now(folder: &Path) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    folder.with_extension(now.as_nanos().to_string())
}

fn retired_at(path: &Path) -> Option<u128> {
    let (name, at) = path.file_name()?.to_str()?.split_once('.')?;
    let is_digest = name.len() == NAME_LENGTH && name.bytes().all(|b| b.is_ascii_hexdigit());
    at.parse().ok().filter(|_| is_digest)
}

fn make_own_dir(dir: &Path) -> Result<(), String> {
    let cannot = |e| format!("cannot make {}: {e}", dir.display());
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(cannot)?;
    if !is_own_dir(dir).map_err(cannot)? {
        return Err(format!("{} is not a directory of this user", dir.display()));
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(cannot)
}

fn is_own_dir(dir: &Path) -> IoResult<bool> {
    match fs::symlink_metadata(dir) {
        Ok(found) => Ok(found.is_dir() && found.uid() == rustix::process::geteuid().as_raw()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_retired_folder_is_deleted() {
        let at = |name: &str| retired_at(&Path::new("/tmp").join(name));
        assert_eq!(at("0123456789ab.17"), Some(17));
        for other in [
            "0123456789ab",
            "notes.2024",
            "0123456789ab.txt",
            "0123456789ab.1.2",
        ] {
            assert_eq!(at(other), None, "{other}");
        }
    }
}
