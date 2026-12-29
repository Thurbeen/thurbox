#![cfg(unix)]

use std::time::{Duration, Instant};

use fleet_exec::{Spec, in_the_foreground, keep};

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
