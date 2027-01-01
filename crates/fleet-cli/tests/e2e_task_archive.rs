mod support;

use std::io::Write;

use serde_json::json;
use support::{Env, wait};

fn session_env(name: &str) -> Env {
    let mut env = Env::new(name);
    env.set_var("USER", "tester");
    env.fleet(&["init"]).ok();
    env.apply(support::task("t1", true)).ok();
    env.reconcile().ok();
    env
}

fn session_var(env: &Env, var: &str) -> String {
    let session = env
        .host()
        .session(&env.session_key("t1"))
        .unwrap()
        .expect("a session");
    session.env.get(var).cloned().expect("a session variable")
}

fn publish_as_the_task(env: &Env) {
    let mut cmd = env.command(&["event", "publish", "--type", "work.done", "--data", "{}"]);
    for var in ["FLEET_SIGNAL_FILE", "FLEET_EVENT_FILE"] {
        cmd.env(var, session_var(env, var));
    }
    wait(cmd.spawn().expect("fleet event publish")).ok();
    env.reconcile().ok();
}

fn delete_and_release(env: &Env) {
    env.fleet(&["delete", "task", "t1"]).ok();
    env.host()
        .set_at_rest(&env.session_key("t1"), true)
        .unwrap();
    for _ in 0..4 {
        env.reconcile().ok();
    }
    env.get_absent("t1");
}

#[test]
fn a_delete_if_unchanged_keeps_a_task_that_got_a_message_since_it_was_read() {
    let env = session_env("delete-if-unchanged");
    let version = |env: &Env| env.get("t1")["metadata"]["resourceVersion"].to_string();
    let seen = version(&env);
    env.fleet(&["send", "t1", "One more thing."]).ok();

    env.fleet(&["delete", "task", "t1", "--if-unchanged", &seen])
        .code(5)
        .stderr_has("Task/t1")
        .stderr_has("read the resource again and decide whether the command still applies");
    assert!(env.get("t1")["metadata"]["deletionTimestamp"].is_null());
    env.reconcile().ok();
    let session = env.host().session(&env.session_key("t1")).unwrap();
    let texts = session.expect("a session").texts;
    assert_eq!(texts.last().expect("a message"), "One more thing.");

    env.fleet(&["delete", "task", "t1", "--if-unchanged", &version(&env)])
        .ok()
        .stdout_has("marked for deletion");
    env.fleet(&["send", "t1", "Too late."])
        .code(1)
        .stderr_has("being deleted");
}

#[test]
fn a_delete_if_unchanged_keeps_a_board_that_got_an_event_and_a_task_made_again() {
    let env = session_env("delete-if-unchanged-others");
    let board = json!({"apiVersion": "fleet/v1alpha1", "kind": "Board",
        "metadata": {"name": "ci"}, "spec": {}});
    env.apply(board).ok();
    let read = env.fleet(&["get", "board", "ci"]).ok().json();
    let seen = read["metadata"]["resourceVersion"].to_string();
    env.fleet(&[
        "event", "publish", "--board", "ci", "--type", "a", "--data", "{}",
    ])
    .ok();
    env.fleet(&["delete", "board", "ci", "--if-unchanged", &seen])
        .code(5);
    let read = env.fleet(&["get", "board", "ci"]).ok().json();
    let seen = read["metadata"]["resourceVersion"].to_string();
    env.fleet(&["delete", "board", "ci", "--if-unchanged", &seen])
        .ok();
    env.fleet(&["get", "board", "ci"]).code(3);

    let seen = env.get("t1")["metadata"]["resourceVersion"].to_string();
    delete_and_release(&env);
    env.apply(support::task("t1", true)).ok();
    env.fleet(&["delete", "task", "t1", "--if-unchanged", &seen])
        .code(5);
    assert!(env.get("t1")["metadata"]["deletionTimestamp"].is_null());
}

#[test]
fn a_delete_if_unchanged_does_not_go_with_now() {
    let env = session_env("delete-if-unchanged-now");
    env.fleet(&["delete", "--help"])
        .ok()
        .stdout_has("--if-unchanged <RESOURCE_VERSION>");
    env.fleet(&["delete", "task", "t1", "--now", "--if-unchanged", "1"])
        .code(2);
    assert!(env.get("t1")["metadata"]["deletionTimestamp"].is_null());
}

#[test]
fn a_deleted_task_is_archived_with_its_own_events_and_read_back() {
    let env = session_env("archive-delete");
    let uid = env.get("t1")["metadata"]["uid"].clone();
    publish_as_the_task(&env);
    env.fleet(&["event", "publish", "--type", "not.its.own", "--data", "{}"])
        .ok();

    delete_and_release(&env);

    let archived = env.archived("t1");
    assert_eq!(archived["task"]["metadata"]["name"], "t1", "{archived:#}");
    assert_eq!(archived["task"]["metadata"]["uid"], uid);
    assert!(archived["task"]["metadata"]["deletionTimestamp"].is_u64());
    let types: Vec<_> = archived["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|e| e["type"].clone())
        .collect();
    assert_eq!(types, [json!("work.done")], "only the Task's own events");
    assert_eq!(env.archived(uid.as_str().unwrap()), archived, "by uid too");

    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    assert_eq!(listed.as_array().map(Vec::len), Some(1), "{listed:#}");
    assert_eq!(listed[0]["name"], "t1");
    assert_eq!(listed[0]["uid"], uid);
    env.fleet(&["archive", "list"]).ok().stdout_has("t1");
    env.fleet(&["archive", "get", "nope"]).code(3);
}

#[cfg(unix)]
#[test]
fn an_archive_file_is_owner_only_and_named_by_month_name_and_uid() {
    use std::os::unix::fs::PermissionsExt;
    let env = session_env("archive-file");
    let uid = env.get("t1")["metadata"]["uid"]
        .as_str()
        .unwrap()
        .to_string();
    delete_and_release(&env);
    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    let file = std::path::PathBuf::from(listed[0]["file"].as_str().expect("a file"));
    assert!(
        file.starts_with(env.data.join("archive")),
        "{}",
        file.display()
    );
    assert_eq!(
        file.file_name().unwrap().to_string_lossy(),
        format!("t1.{uid}.json.zst")
    );
    let month = file
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        month.len() == 7 && month.as_bytes()[4] == b'-',
        "a yyyy-mm directory: {month}"
    );
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn enabled_false_turns_the_archive_off() {
    let env = session_env("archive-off");
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(&env.config)
        .unwrap();
    writeln!(config, "\n[archive]\nenabled = false").unwrap();
    delete_and_release(&env);
    env.fleet(&["archive", "get", "t1"]).code(3);
    assert!(!env.data.join("archive").exists());
}

#[test]
fn archiving_prunes_the_months_older_than_max_age_days() {
    let env = session_env("archive-prune");
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(&env.config)
        .unwrap();
    writeln!(config, "\n[archive]\nmaxAgeDays = 1").unwrap();
    delete_and_release(&env);
    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    let kept = std::path::PathBuf::from(listed[0]["file"].as_str().unwrap());
    let old_month = env.data.join("archive").join("2000-01");
    std::fs::create_dir(&old_month).unwrap();
    let old = old_month.join("t0.u1-old.json.zst");
    std::fs::copy(&kept, &old).unwrap();

    env.apply(support::task("t2", true)).ok();
    env.reconcile().ok();
    env.fleet(&["delete", "task", "t2"]).ok();
    env.host()
        .set_at_rest(&env.session_key("t2"), true)
        .unwrap();
    for _ in 0..4 {
        env.reconcile().ok();
    }

    assert!(!old_month.exists(), "a month past maxAgeDays is pruned");
    assert!(kept.exists(), "this month is kept");
    assert_eq!(env.archived("t2")["task"]["metadata"]["name"], "t2");
}

#[test]
fn with_the_archive_off_an_unreadable_board_holds_no_deletion() {
    let env = session_env("archive-off-board");
    publish_as_the_task(&env);
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(&env.config)
        .unwrap();
    writeln!(config, "\n[archive]\nenabled = false").unwrap();
    for segment in std::fs::read_dir(env.data.join("boards").join("shared")).unwrap() {
        std::fs::write(segment.unwrap().path(), "not an event\n").unwrap();
    }
    delete_and_release(&env);
}

#[test]
fn a_name_used_twice_reads_back_its_newest_task() {
    let env = session_env("archive-reuse");
    let first = env.get("t1")["metadata"]["uid"].clone();
    delete_and_release(&env);
    env.apply(support::task("t1", true)).ok();
    env.reconcile().ok();
    let second = env.get("t1")["metadata"]["uid"].clone();
    delete_and_release(&env);

    assert_ne!(first, second);
    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    let second_file = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["uid"] == second)
        .expect("the second archive")["file"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::File::options()
        .write(true)
        .open(second_file)
        .unwrap()
        .set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    assert_eq!(env.archived("t1")["task"]["metadata"]["uid"], second);
    assert_eq!(
        env.archived(first.as_str().unwrap())["task"]["metadata"]["uid"],
        first
    );
    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    assert_eq!(listed.as_array().map(Vec::len), Some(2), "{listed:#}");
}

#[test]
fn a_task_with_the_longest_name_is_archived_and_read_back() {
    let env = Env::new("archive-long-name");
    env.fleet(&["init"]).ok();
    let name = format!("t{}", "a".repeat(249));
    env.apply(support::task(&name, false)).ok();
    env.reconcile().ok();
    env.fleet(&["delete", "task", &name]).ok();
    for _ in 0..4 {
        env.reconcile().ok();
    }
    env.get_absent(&name);
    assert_eq!(
        env.archived(&name)["task"]["metadata"]["name"],
        name.as_str()
    );
    let shorter = format!("t{}", "a".repeat(248));
    env.fleet(&["archive", "get", &shorter]).code(3);
}

#[test]
fn a_zero_max_age_keeps_every_archive() {
    let env = session_env("archive-forever");
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(&env.config)
        .unwrap();
    writeln!(config, "\n[archive]\nmaxAgeDays = 0").unwrap();
    delete_and_release(&env);
    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    let kept = std::path::PathBuf::from(listed[0]["file"].as_str().unwrap());
    let old_month = env.data.join("archive").join("2000-01");
    std::fs::create_dir(&old_month).unwrap();
    std::fs::copy(&kept, old_month.join("t0.u1-old.json.zst")).unwrap();

    env.apply(support::task("t2", true)).ok();
    env.reconcile().ok();
    env.fleet(&["delete", "task", "t2"]).ok();
    env.host()
        .set_at_rest(&env.session_key("t2"), true)
        .unwrap();
    for _ in 0..4 {
        env.reconcile().ok();
    }

    assert!(old_month.exists(), "nothing is pruned");
    assert_eq!(env.archived("t2")["task"]["metadata"]["name"], "t2");
}

#[cfg(unix)]
#[test]
fn a_month_that_cannot_be_pruned_is_reported_and_the_task_still_goes() {
    use std::os::unix::fs::PermissionsExt;
    let env = session_env("archive-unprunable");
    let mut config = std::fs::OpenOptions::new()
        .append(true)
        .open(&env.config)
        .unwrap();
    writeln!(config, "\n[archive]\nmaxAgeDays = 1").unwrap();
    delete_and_release(&env);
    let listed = env.fleet(&["archive", "list", "--json"]).ok().json();
    let kept = std::path::PathBuf::from(listed[0]["file"].as_str().unwrap());
    let old_month = env.data.join("archive").join("2000-01");
    std::fs::create_dir(&old_month).unwrap();
    std::fs::copy(&kept, old_month.join("t0.u1-old.json.zst")).unwrap();
    std::fs::set_permissions(&old_month, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::write(old_month.join("probe"), "").is_ok() {
        std::fs::set_permissions(&old_month, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }

    env.apply(support::task("t2", true)).ok();
    env.reconcile().ok();
    env.fleet(&["delete", "task", "t2"]).ok();
    env.host()
        .set_at_rest(&env.session_key("t2"), true)
        .unwrap();
    let mut unknowns = Vec::new();
    for _ in 0..4 {
        let report = env.reconcile().ok().json();
        unknowns.extend(report["unknowns"].as_array().cloned().unwrap_or_default());
    }
    std::fs::set_permissions(&old_month, std::fs::Permissions::from_mode(0o700)).unwrap();

    env.get_absent("t2");
    assert_eq!(env.archived("t2")["task"]["metadata"]["name"], "t2");
    assert!(
        unknowns.iter().any(|u| {
            let u = u.as_str().unwrap_or_default();
            u.contains("archive not pruned") && u.contains("2000-01")
        }),
        "{unknowns:#?}"
    );
}
