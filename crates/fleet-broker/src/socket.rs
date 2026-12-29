use std::fs::{self, DirBuilder, File, Permissions, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::wire::{Reply, Request};

const SOCKET: &str = "broker.sock";
const LOCK: &str = "broker.lock";
const OLD_BROKER_STOPS_WITHIN: Duration = Duration::from_secs(3);
const FIRST_LINE_WITHIN: Duration = Duration::from_secs(5);
const LONGEST_LINE: u64 = 1024 * 1024;

fn short_path_to(dir: &File) -> PathBuf {
    // A Unix socket's path holds at most 107 bytes, and a data directory can be longer.
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(SOCKET)
}

pub fn be_the_only_broker(dir: &Path) -> io::Result<File> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    let lock = File::create(dir.join(LOCK))?;
    let deadline = Instant::now() + OLD_BROKER_STOPS_WITHIN;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::Error(e)) => return Err(e),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::other("another broker runs for this store"));
            }
        }
    }
}

pub fn listen(dir: &Path) -> io::Result<UnixListener> {
    let opened = File::open(dir)?;
    let path = short_path_to(&opened);
    match fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    UnixListener::bind(&path)
}

pub fn connect(dir: &Path) -> io::Result<UnixStream> {
    let opened = File::open(dir)?;
    UnixStream::connect(short_path_to(&opened))
}

pub fn ask(stream: &UnixStream, request: &Request, bound: Duration) -> io::Result<Reply> {
    stream.set_read_timeout(Some(bound))?;
    stream.set_write_timeout(Some(bound))?;
    send(stream, request)?;
    receive(stream)
}

pub fn send(mut stream: &UnixStream, message: &impl Serialize) -> io::Result<()> {
    let mut line = zeroize::Zeroizing::new(serde_json::to_vec(message)?);
    line.push(b'\n');
    stream.write_all(&line)
}

pub fn first_line<T: DeserializeOwned>(stream: &UnixStream) -> io::Result<T> {
    stream.set_read_timeout(Some(FIRST_LINE_WITHIN))?;
    receive(stream)
}

pub fn receive<T: DeserializeOwned>(stream: &UnixStream) -> io::Result<T> {
    let mut line = zeroize::Zeroizing::new(Vec::new());
    BufReader::new(stream.take(LONGEST_LINE)).read_until(b'\n', &mut line)?;
    if line.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the other side hung up",
        ));
    }
    Ok(serde_json::from_slice(&line)?)
}

pub fn wait_for_hang_up(mut stream: &UnixStream) {
    let _ = stream.set_read_timeout(None);
    let mut rest = [0; 64];
    while stream.read(&mut rest).is_ok_and(|n| n > 0) {}
}
