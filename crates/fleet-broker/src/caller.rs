use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::net::UnixStream;

use fleet_api::signal::TASK_UID_ENV;

const FIRST_PROCESS: u32 = 1;
const PARENT_AFTER_NAME: usize = 1;

pub fn task_uids(stream: &UnixStream) -> io::Result<BTreeSet<String>> {
    let peer = rustix::net::sockopt::socket_peercred(stream)?;
    task_uids_of(peer.pid.as_raw_nonzero().get().unsigned_abs())
}

pub fn task_uids_of(pid: u32) -> io::Result<BTreeSet<String>> {
    let shared = line_of(std::process::id())?;
    let mut uids: BTreeSet<String> = task_uid_of(pid)?.into_iter().collect();
    for ancestor in line_of(pid)?.into_iter().skip(1) {
        if shared.contains(&ancestor) {
            break;
        }
        match task_uid_of(ancestor) {
            Ok(uid) => uids.extend(uid),
            // Linux hides the environment of a login program, such as sshd, above a person's shell.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
            Err(e) => return Err(e),
        }
    }
    Ok(uids)
}

fn line_of(pid: u32) -> io::Result<Vec<u32>> {
    let mut line = vec![pid];
    let mut parent = parent_of(pid)?;
    while parent > FIRST_PROCESS && !line.contains(&parent) {
        match parent_of(parent) {
            Ok(next) => {
                line.push(parent);
                parent = next;
            }
            Err(e) => {
                let now = parent_of(line[line.len() - 1])?;
                if now == parent && !is_hidden(&e) {
                    return Err(e);
                }
                if now == parent {
                    break;
                }
                parent = now;
            }
        }
    }
    Ok(line)
}

fn is_hidden(error: &io::Error) -> bool {
    // Linux with `hidepid` answers either way for a process of another user.
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
    )
}

fn parent_of(pid: u32) -> io::Result<u32> {
    let stat = fs::read(format!("/proc/{pid}/stat"))?;
    stat.iter()
        .rposition(|b| *b == b')')
        .and_then(|name_end| {
            String::from_utf8_lossy(&stat[name_end + 1..])
                .split_whitespace()
                .nth(PARENT_AFTER_NAME)?
                .parse()
                .ok()
        })
        .ok_or_else(|| io::Error::other(format!("process {pid} has no readable parent")))
}

fn task_uid_of(pid: u32) -> io::Result<Option<String>> {
    let environ = fs::read(format!("/proc/{pid}/environ"))?;
    Ok(environ.split(|b| *b == 0).find_map(|var| {
        let uid = var
            .strip_prefix(TASK_UID_ENV.as_bytes())?
            .strip_prefix(b"=")?;
        (!uid.is_empty()).then(|| String::from_utf8_lossy(uid).into_owned())
    }))
}
