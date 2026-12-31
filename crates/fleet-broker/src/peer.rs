use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use crate::caller;

const SOCKET_TABLES: [&str; 2] = ["/proc/net/tcp", "/proc/net/tcp6"];

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    uid: u32,
    inode: u64,
}

pub fn task_uids(peer_port: u16, broker_port: u16) -> io::Result<BTreeSet<String>> {
    let mut entries = Vec::new();
    for table in SOCKET_TABLES {
        match fs::read_to_string(table) {
            Ok(text) => entries.extend(between(&text, peer_port, broker_port)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let user = rustix::process::geteuid().as_raw();
    if entries.is_empty() || entries.iter().any(|e| e.uid != user) {
        return Err(io::Error::other("the connection is not from your user"));
    }
    let holders = holders_of(&entries)?;
    if holders.is_empty() {
        return Err(io::Error::other("no process holds the connection"));
    }
    let mut uids = BTreeSet::new();
    for pid in holders {
        uids.extend(caller::task_uids_of(pid)?);
    }
    Ok(uids)
}

fn between(table: &str, local_port: u16, remote_port: u16) -> Vec<Entry> {
    let port = |address: &str| u16::from_str_radix(address.rsplit(':').next()?, 16).ok();
    let entry = |line: &str| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [_, local, remote, _, _, _, _, uid, _, inode, ..] = fields[..] else {
            return None;
        };
        (port(local)? == local_port && port(remote)? == remote_port).then_some(Entry {
            uid: uid.parse().ok()?,
            inode: inode.parse().ok()?,
        })
    };
    table.lines().skip(1).filter_map(entry).collect()
}

fn holders_of(entries: &[Entry]) -> io::Result<Vec<u32>> {
    let links: Vec<String> = entries
        .iter()
        .map(|e| format!("socket:[{}]", e.inode))
        .collect();
    let holds = |fds: &Path| {
        fs::read_dir(fds)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|fd| fs::read_link(fd.path()).ok())
            .any(|link| links.iter().any(|l| link.as_os_str() == l.as_str()))
    };
    Ok(fs::read_dir("/proc")?
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            holds(&entry.path().join("fd")).then_some(pid)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_found_from_the_side_of_the_caller() {
        let table = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 0100007F:C000 01 00000000:00000000 00:00000000 00000000  1000        0 11 1 0 20 4 30 10 -1
   1: 0100007F:C000 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1001        0 22 1 0 20 4 30 10 -1
";
        let found = between(table, 0xC000, 0x1F90);
        assert_eq!(
            found,
            [Entry {
                uid: 1001,
                inode: 22
            }]
        );
        assert!(between(table, 0xC001, 0x1F90).is_empty());
    }

    #[test]
    fn a_connection_of_this_process_is_its_own() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let to = listener.local_addr().unwrap();
        let stream = std::net::TcpStream::connect(to).unwrap();
        let from = stream.local_addr().unwrap();
        task_uids(from.port(), to.port()).unwrap();
        assert!(task_uids(1, to.port()).is_err());
    }
}
