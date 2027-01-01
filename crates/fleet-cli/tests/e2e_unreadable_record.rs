mod support;

use std::fs;

use serde_json::Value;
use support::{Env, task};

fn nested(levels: usize) -> String {
    format!("{}1{}", "[".repeat(levels), "]".repeat(levels))
}

fn two_tasks(name: &str) -> Env {
    let env = Env::new(name);
    env.apply(task("worker", true)).ok();
    env.apply(task("other", true)).ok();
    env.reconcile().ok();
    env
}

fn torn_board(env: &Env) {
    let boards = env.data.join("objects/Board");
    fs::create_dir_all(&boards).expect("a folder");
    fs::write(boards.join("shared.json"), "{").expect("a torn record");
}

fn check_named<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no check names {name}: {report:#}"))
}

fn hint(check: &Value) -> &str {
    check["hint"].as_str().unwrap_or_default()
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
}

#[test]
fn a_declaration_nested_too_deeply_is_refused_and_every_task_goes_on() {
    let env = two_tasks("nested-declaration");

    let refused = env.fleet(&[
        "declare",
        "worker",
        "--json",
        &format!(r#"{{"kind":"Note","x":{}}}"#, nested(124)),
    ]);

    refused.code(1);
    assert!(refused.stderr.contains("nested"), "{}", refused.stderr);
    env.fleet(&["send", "other", "go on"]).ok();
    env.reconcile().ok();
    let key = env.session_key("other");
    let texts = env.host().session(&key).unwrap().expect("a session").texts;
    assert!(texts.iter().any(|t| t.contains("go on")), "{texts:?}");
}

#[test]
fn doctor_names_each_unreadable_file() {
    let env = two_tasks("doctor-unreadable");
    let records = env.data.join("objects/Task");
    fs::write(records.join("worker.json"), "{").expect("a torn record");
    let other = fs::read_to_string(records.join("other.json")).expect("a record");
    let newer = other.replacen("\"status\": {", "\"status\": {\"ofANewerFleet\": 1,", 1);
    assert_ne!(newer, other);
    fs::write(records.join("other.json"), newer).expect("a record of a newer version");
    fs::write(records.join("other.json.bak"), other).expect("a copy");

    let run = env.fleet(&["doctor", "--json"]);

    run.code(1);
    let report = run.json();
    for (name, file) in [
        ("Task/worker", "worker.json"),
        ("Task/other", "other.json"),
        ("Task/other.json.bak", "other.json.bak"),
    ] {
        let check = check_named(&report, name);
        assert_eq!(check["level"], "fail");
        assert!(check["detail"].as_str().unwrap().contains(file), "{check}");
        assert!(
            hint(check).starts_with("if a newer Fleet wrote it"),
            "{check}"
        );
    }
}

#[test]
fn doctor_names_a_plugins_record_that_fleet_cannot_read() {
    let env = two_tasks("doctor-plugin-record");
    let task = fs::read_to_string(env.data.join("objects/Task/other.json")).expect("a record");
    let mut ticket: Value = serde_json::from_str(&task).expect("a record");
    ticket["kind"] = "Ticket".into();
    ticket["spec"] = serde_json::json!({});
    ticket["status"] = Value::Null;
    ticket["metadata"]["name"] = "whole".into();
    let tickets = env.data.join("objects/Ticket");
    fs::create_dir_all(&tickets).expect("a folder");
    fs::write(tickets.join("whole.json"), ticket.to_string()).expect("a record");
    ticket["metadata"]["name"] = "damaged".into();
    ticket["metadata"]["resourceVersion"] = 0.into();
    fs::write(tickets.join("damaged.json"), ticket.to_string()).expect("a record");

    let report = env.fleet(&["doctor", "--json"]).json();

    assert_eq!(check_named(&report, "Ticket/damaged")["level"], "fail");
    let named = |name: &str| {
        let checks = report["checks"].as_array().unwrap();
        checks.iter().any(|c| c["name"] == name)
    };
    assert!(!named("Ticket/whole"), "{report:#}");
}

#[cfg(target_os = "linux")]
#[test]
fn doctor_names_a_file_whose_name_is_not_text() {
    use std::os::unix::ffi::OsStrExt;
    let env = two_tasks("doctor-file-name");
    let name = std::ffi::OsStr::from_bytes(b"\xff.json");
    fs::write(env.data.join("objects/Task").join(name), "{}").expect("a file");

    let report = env.fleet(&["doctor", "--json"]).json();

    assert_eq!(check_named(&report, "Task/\u{fffd}.json")["level"], "fail");
}

#[test]
fn doctor_says_to_keep_the_events_of_an_unreadable_board() {
    let env = two_tasks("doctor-board");
    torn_board(&env);

    let report = env.fleet(&["doctor", "--json"]).json();

    let hint = hint(check_named(&report, "Board/shared"));
    let keep_events = hint.find("copy the folder boards/shared").expect(hint);
    let move_record = hint.find("move that file").expect(hint);
    assert!(keep_events < move_record, "{hint}");
}

#[test]
fn doctor_says_that_the_session_of_an_unreadable_task_keeps_running() {
    let env = two_tasks("doctor-task");
    fs::write(env.data.join("objects/Task/worker.json"), "{").expect("a torn record");

    let report = env.fleet(&["doctor", "--json"]).json();

    let hint = hint(check_named(&report, "Task/worker"));
    assert!(hint.contains("its session keeps running"), "{hint}");
}

#[cfg(unix)]
#[test]
fn doctor_asks_to_correct_the_owner_or_mode_of_a_record_it_may_not_open() {
    let env = two_tasks("doctor-denied-record");
    let record = env.data.join("objects/Task/worker.json");
    set_mode(&record, 0o000);
    if fs::read(&record).is_ok() {
        return;
    }

    let report = env.fleet(&["doctor", "--json"]).json();

    let hint = hint(check_named(&report, "Task/worker"));
    assert!(hint.starts_with("correct the owner or the mode"), "{hint}");
    assert!(!hint.contains("move"), "{hint}");
}

#[cfg(unix)]
#[test]
fn doctor_names_a_folder_it_may_not_open_and_the_unreadable_records_of_the_others() {
    let env = two_tasks("doctor-denied-folder");
    torn_board(&env);
    let tasks = env.data.join("objects/Task");
    set_mode(&tasks, 0o000);
    let readable = fs::read_dir(&tasks).is_ok();

    let run = env.fleet(&["doctor", "--json"]);
    set_mode(&tasks, 0o700);
    if readable {
        return;
    }

    let report = run.json();
    assert_eq!(check_named(&report, "Board/shared")["level"], "fail");
    let folder = check_named(&report, "Task");
    assert_eq!(folder["level"], "fail");
    assert!(
        hint(folder).starts_with("correct the owner or the mode"),
        "{folder}"
    );
}
