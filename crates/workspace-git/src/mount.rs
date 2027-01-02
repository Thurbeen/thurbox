use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Result as IoResult};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const MOUNTS: &str = "/proc/self/mountinfo";

pub(crate) fn may_hold_a_mount(path: &Path) -> bool {
    finds_a_mount(path, |point, path| point.starts_with(path), true)
}

pub(crate) fn is_a_mount_point(path: &Path) -> bool {
    finds_a_mount(path, |point, path| point == path, false)
}

fn finds_a_mount(path: &Path, is_sought: fn(&Path, &Path) -> bool, below: bool) -> bool {
    let found = match fs::symlink_metadata(path) {
        Ok(found) => found,
        Err(e) => return e.kind() != ErrorKind::NotFound,
    };
    let (Some(Ok(parent)), Some(name)) = (path.parent().map(Path::canonicalize), path.file_name())
    else {
        return true;
    };
    let when_unknown = below;
    if cfg!(target_os = "linux") {
        let real = parent.join(name);
        let points = fs::read(MOUNTS).map(|mounts| mount_points(&mounts));
        return match points {
            Ok(points) if !points.is_empty() => points.iter().any(|point| is_sought(point, &real)),
            _ => when_unknown,
        };
    }
    let leaves = || {
        let device = fs::metadata(&parent)?.dev();
        Ok::<_, std::io::Error>(
            found.dev() != device || (below && found.is_dir() && leaves_the_device(path, device)?),
        )
    };
    leaves().unwrap_or(true)
}

fn mount_points(mounts: &[u8]) -> Vec<PathBuf> {
    mounts
        .split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(|point| PathBuf::from(OsString::from_vec(without_octal_escapes(point))))
        .collect()
}

fn without_octal_escapes(text: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((first, after)) = rest.split_first() {
        let escaped = after
            .get(..3)
            .filter(|_| *first == b'\\')
            .and_then(|digits| u8::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok());
        plain.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() {
            &after[3..]
        } else {
            after
        };
    }
    plain
}

fn leaves_the_device(dir: &Path, device: u64) -> IoResult<bool> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let found = fs::symlink_metadata(&path)?;
        if found.dev() != device || (found.is_dir() && leaves_the_device(&path, device)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mount_points_are_read_without_their_escapes() {
        let mounts = b"22 1 0:21 / / rw - ext4 /dev/a rw\n\
            90 22 0:44 / /home/a\\040b/mnt rw - fuse.sshfs host:/ rw\n\
            91 22 0:21 /x /home/c\\134\\011d rw shared:1 - ext4 /dev/a rw\n";
        let points = ["/", "/home/a b/mnt", "/home/c\\\td"].map(PathBuf::from);
        assert_eq!(mount_points(mounts), points);
    }

    #[test]
    fn a_folder_on_one_device_holds_no_mount() {
        let dir = tempfile::tempdir().expect("a folder");
        fs::create_dir_all(dir.path().join("deep/er")).expect("a folder in it");
        let device = fs::metadata(dir.path()).expect("its device").dev();
        assert!(!leaves_the_device(dir.path(), device).expect("read"));
        assert!(leaves_the_device(dir.path(), device + 1).expect("read"));
        assert!(!may_hold_a_mount(dir.path()));
        assert!(!may_hold_a_mount(&dir.path().join("none")));
    }
}
