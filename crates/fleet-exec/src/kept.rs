use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use process_wrap::std::{ChildWrapper, CommandWrap};

use crate::{GRACE, Spec, children, command};

pub struct Kept {
    child: Box<dyn ChildWrapper>,
    record: Option<children::Record>,
    exited: bool,
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kept")
            .field("exited", &self.exited)
            .finish_non_exhaustive()
    }
}

pub fn keep(spec: &Spec) -> io::Result<Kept> {
    let mut cmd = command(spec);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let mut wrap = CommandWrap::from(cmd);
    #[cfg(unix)]
    wrap.wrap(process_wrap::std::ProcessGroup::leader());
    #[cfg(windows)]
    wrap.wrap(process_wrap::std::JobObject);
    let record = children::Record::intend()?;
    let mut kept = Kept {
        child: wrap.spawn()?,
        record,
        exited: false,
    };
    if let Some(record) = &kept.record {
        let recorded = record.started(kept.child.id());
        if recorded.is_err() {
            kept.stop();
        }
        recorded?;
    }
    Ok(kept)
}

impl Kept {
    pub fn has_exited(&mut self) -> bool {
        self.exited = self.exited || !matches!(self.child.try_wait(), Ok(None));
        self.exited
    }

    pub fn stop(&mut self) {
        drop(self.child.stdin().take());
        let deadline = Instant::now() + GRACE;
        while !self.has_exited() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !self.exited {
            let _ = self.child.start_kill();
            let _ = self.child.wait();
            self.exited = true;
        }
        self.record = None;
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn in_the_foreground(spec: &Spec) -> io::Result<u8> {
    let status = wait_through_signals(command(spec))?;
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .unwrap_or_else(|| code_of_a_signal(status)))
}

#[cfg(unix)]
fn wait_through_signals(mut command: std::process::Command) -> io::Result<ExitStatus> {
    use rustix::process::{Pid, Signal, kill_process};
    use signal_hook::consts::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};
    use signal_hook::iterator::SignalsInfo;
    use signal_hook::iterator::exfiltrator::WithOrigin;
    use signal_hook::low_level::siginfo::Cause;
    let ignored = ignored_signals();
    let heard = [SIGHUP, SIGINT, SIGQUIT, SIGTERM]
        .into_iter()
        .filter(|signal| ignored >> (signal - 1) & 1 == 0);
    let mut signals = SignalsInfo::<WithOrigin>::new(heard)?;
    let listening = signals.handle();
    let mut child = command.spawn()?;
    let pid = Pid::from_child(&child);
    let passing_on = std::thread::spawn(move || {
        for origin in signals.forever() {
            // A terminal sends SIGINT and SIGQUIT to the child as well. A program that signals the
            // whole group looks the same as one that signals this process, so the child hears both.
            let sent_by_a_program = matches!(origin.cause, Cause::Sent(_));
            let sent_to_this_process_only = match origin.signal {
                SIGHUP => Signal::HUP,
                SIGTERM => Signal::TERM,
                SIGINT if sent_by_a_program => Signal::INT,
                SIGQUIT if sent_by_a_program => Signal::QUIT,
                _ => continue,
            };
            let _ = kill_process(pid, sent_to_this_process_only);
        }
    });
    let status = child.wait();
    listening.close();
    let _ = passing_on.join();
    status
}

#[cfg(unix)]
fn ignored_signals() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:"))?;
            u64::from_str_radix(mask.trim(), 16).ok()
        })
        .unwrap_or(0)
}

#[cfg(not(unix))]
fn wait_through_signals(mut command: std::process::Command) -> io::Result<ExitStatus> {
    command.status()
}

#[cfg(unix)]
fn code_of_a_signal(status: ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt;
    const SHELLS_ADD: i32 = 128;
    status
        .signal()
        .and_then(|signal| u8::try_from(SHELLS_ADD + signal).ok())
        .unwrap_or(1)
}

#[cfg(not(unix))]
fn code_of_a_signal(_status: ExitStatus) -> u8 {
    1
}
