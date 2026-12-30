#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use fleet_exec::{Spec, in_the_foreground, keep};
use signal_hook::iterator::SignalsInfo;
use signal_hook::iterator::exfiltrator::raw::WithRawSiginfo;

fn sh(script: &str) -> Spec {
    Spec::new("sh", Duration::ZERO).args(["-c", script])
}

fn exits(kept: &mut fleet_exec::Kept, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if kept.has_exited() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn a_kept_program_runs_until_its_stdin_closes() {
    let mut kept = keep(&sh("read line; exit 0")).unwrap();
    assert!(!exits(&mut kept, Duration::from_millis(200)));
    let started = Instant::now();
    kept.stop();
    assert!(kept.has_exited());
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_kept_program_that_ignores_its_stdin_is_killed() {
    let mut kept = keep(&sh("while :; do sleep 0.1; done")).unwrap();
    kept.stop();
    assert!(kept.has_exited());
}

#[test]
fn the_exit_code_of_a_foreground_command_comes_back() {
    assert_eq!(in_the_foreground(&sh("exit 7")).unwrap(), 7);
    assert_eq!(in_the_foreground(&sh("kill -TERM $$")).unwrap(), 143);
    assert!(in_the_foreground(&Spec::new("fleet-no-such-program", Duration::ZERO)).is_err());
}

#[test]
fn a_signal_that_a_program_sends_goes_on_to_the_foreground_command() {
    let where_the_system_says_who_sent_it = ["INT", "QUIT"]
        .into_iter()
        .filter(|_| cfg!(target_os = "linux"));
    for signal in ["HUP", "TERM"]
        .into_iter()
        .chain(where_the_system_says_who_sent_it)
    {
        let script = format!(
            "trap 'exit 7' {signal}; kill -{signal} $PPID; for _ in $(seq 100); do sleep 0.05; done"
        );
        assert_eq!(in_the_foreground(&sh(&script)).unwrap(), 7, "{signal}");
    }
}

const NOTES: &str = "FLEET_TEST_NOTES";

fn runs_itself_as(role: &str) -> Vec<String> {
    vec!["--exact".into(), role.into()]
}

#[test]
fn the_wrapper_of_the_terminal_test() {
    if std::env::var(NOTES).is_ok() {
        let itself = std::env::current_exe().unwrap();
        let counter = Spec::new(itself.display().to_string(), Duration::ZERO)
            .args(runs_itself_as("the_command_of_the_terminal_test"));
        assert_eq!(in_the_foreground(&counter).unwrap(), 0);
    }
}

#[test]
fn the_command_of_the_terminal_test() {
    let Ok(notes) = std::env::var(NOTES).map(PathBuf::from) else {
        return;
    };
    let mut interrupts = SignalsInfo::<WithRawSiginfo>::new([signal_hook::consts::SIGINT]).unwrap();
    fs::write(notes.join("started"), "").unwrap();
    let mut heard = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    while heard == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        heard += interrupts.pending().count();
    }
    std::thread::sleep(Duration::from_millis(500));
    heard += interrupts.pending().count();
    fs::write(notes.join("heard"), heard.to_string()).unwrap();
}

#[test]
fn an_interrupt_of_the_terminal_reaches_the_command_once() {
    let notes = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("interrupt-{}", std::process::id()));
    fs::create_dir_all(&notes).unwrap();
    let pty = portable_pty::native_pty_system()
        .openpty(portable_pty::PtySize::default())
        .unwrap();
    let mut wrapper = portable_pty::CommandBuilder::new(std::env::current_exe().unwrap());
    wrapper.args(runs_itself_as("the_wrapper_of_the_terminal_test"));
    wrapper.env(NOTES, &notes);
    let mut running = pty.slave.spawn_command(wrapper).unwrap();
    let mut keyboard = pty.master.take_writer().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !notes.join("started").exists() {
        assert!(Instant::now() < deadline, "the command did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    keyboard.write_all(b"\x03").unwrap();
    assert!(running.wait().unwrap().success());
    assert_eq!(fs::read_to_string(notes.join("heard")).unwrap(), "1");
    fs::remove_dir_all(&notes).unwrap();
}
