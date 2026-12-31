mod support;

use serde_json::{Value, json};
use support::{Env, assert_condition, object, wait};

const PAUSE_AFTER_MS: u64 = 600_000;

fn setup(name: &str) -> Env {
    let env = Env::new(name);
    let mut t = support::task("t1", true);
    t["spec"]["configRef"] = json!({"name": "pausing"});
    env.apply(json!([
        object(
            "TaskConfig",
            "pausing",
            json!({"pauseAfterMs": PAUSE_AFTER_MS})
        ),
        t
    ]))
    .ok();
    env
}

fn signal_file(env: &Env) -> String {
    let session = env
        .host()
        .session(&env.session_key("t1"))
        .unwrap()
        .expect("a session");
    session
        .env
        .get("FLEET_SIGNAL_FILE")
        .cloned()
        .expect("FLEET_SIGNAL_FILE in the session's environment")
}

fn signal(env: &Env, file: &str, args: &[&str]) {
    let mut cmd = env.command(&[&["signal"], args].concat());
    cmd.env("FLEET_SIGNAL_FILE", file);
    wait(cmd.spawn().expect("fleet signal")).ok();
}

fn session_state(env: &Env) -> Value {
    env.get("t1")["status"]["sessionState"].clone()
}

fn expire_idle(env: &Env) {
    let path = env.object_path("Task", "t1");
    let mut obj: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(obj["status"]["idleSince"].is_u64(), "{:#}", obj["status"]);
    obj["status"]["idleSince"] = json!(0);
    std::fs::write(&path, obj.to_string()).unwrap();
}

#[test]
fn the_agents_hooks_drive_its_session_state_and_an_idle_one_pauses() {
    let env = setup("signal-state");
    env.reconcile().ok();
    assert_eq!(env.status("t1")["phase"], "Briefed");
    let file = signal_file(&env);
    assert_eq!(session_state(&env), "Running");

    signal(&env, &file, &["working"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Running");
    assert!(env.get("t1")["status"]["idleSince"].is_null());

    signal(&env, &file, &["idle"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Idle");
    assert_eq!(env.calls("pause"), 0, "idle, but not for long enough yet");
    expire_idle(&env);
    env.reconcile().ok();
    assert_eq!(env.calls("pause"), 1);
    assert_condition(&env.status("t1"), "Paused", "True", "Idle");
}

#[test]
fn a_signal_file_fleet_cannot_read_concludes_nothing() {
    let env = setup("signal-unreadable");
    env.reconcile().ok();
    let file = signal_file(&env);
    signal(&env, &file, &["idle"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Idle");
    expire_idle(&env);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    env.reconcile().ok();
    assert_eq!(env.calls("pause"), 0, "Unknown never pauses");
    assert_ne!(
        session_state(&env),
        "Idle",
        "an unread report proves no idleness"
    );
}

#[test]
fn a_signal_outside_a_fleet_session_does_nothing() {
    let env = Env::new("signal-outside");
    env.fleet(&["signal", "idle"]).ok();
    env.fleet(&["signal", "busy"]).code(2);
}

#[test]
fn a_turn_that_ends_with_background_work_is_not_idle_and_never_pauses() {
    let env = setup("signal-background");
    env.reconcile().ok();
    let file = signal_file(&env);
    // Claude Code's Stop payload lists a shell still running.
    let stop = json!({"session_id": "c1", "background_tasks": [{"id": "b1", "type": "shell", "status": "running"}], "session_crons": []});
    signal(&env, &file, &["idle", &stop.to_string()]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Running");
    assert!(env.get("t1")["status"]["idleSince"].is_null());
    let cron = json!({"background_tasks": [], "session_crons": [{"id": "k1"}]});
    signal(&env, &file, &["idle", &cron.to_string()]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Running");
    assert_eq!(env.calls("pause"), 0);

    let done = json!({"background_tasks": [], "session_crons": []});
    signal(&env, &file, &["idle", &done.to_string()]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Idle");
}

fn artifact_watch() -> Value {
    json!({
        "id": "s1",
        "type": "monitor",
        "status": "running",
        "description": "live updates for artifact https://claude.ai/artifact/A1 (auto-armed on publish)"
    })
}

fn stop_with(tasks: Value) -> String {
    json!({"session_id": "c1", "hook_event_name": "Stop", "background_tasks": tasks, "session_crons": []})
        .to_string()
}

#[test]
fn a_concluded_session_that_only_watches_an_artifact_pauses_and_wakes_for_its_inbox() {
    let env = setup("signal-artifact-watch");
    env.reconcile().ok();
    let file = signal_file(&env);
    env.fleet(&[
        "result",
        "t1",
        "--generation",
        "1",
        "--outcome",
        "shipped",
        "--summary",
        "done",
        "--output",
        "prUrl=\"https://example.test/pr/1\"",
        "--output",
        "tests=1",
    ])
    .ok();
    signal(
        &env,
        &file,
        &["idle", &stop_with(json!([artifact_watch()]))],
    );
    env.reconcile().ok();
    assert_eq!(env.status("t1")["phase"], "Concluded");
    assert_eq!(session_state(&env), "Idle", "a watch is not work");
    expire_idle(&env);
    env.reconcile().ok();
    assert_eq!(env.calls("pause"), 1);
    assert_condition(&env.status("t1"), "Paused", "True", "Idle");

    env.fleet(&["send", "t1", "one more thing"]).ok();
    env.reconcile().ok();
    assert_condition(&env.status("t1"), "Paused", "False", "Resumed");
}

#[test]
fn work_beside_an_artifact_watch_still_counts_as_work() {
    let env = setup("signal-artifact-watch-and-work");
    env.reconcile().ok();
    let file = signal_file(&env);
    let build = json!({"id": "b1", "type": "shell", "status": "running", "command": "cargo build"});
    let monitor = json!({
        "id": "m1",
        "type": "monitor",
        "status": "running",
        "description": "live updates for artifact upload",
        "command": "tail -f upload.log"
    });
    let unknown_monitor =
        json!({"id": "m2", "type": "monitor", "status": "running", "description": "deploy events"});
    for work in [build, monitor, unknown_monitor] {
        signal(
            &env,
            &file,
            &["idle", &stop_with(json!([artifact_watch(), work]))],
        );
        env.reconcile().ok();
        assert_eq!(session_state(&env), "Running", "{work}");
        assert!(env.get("t1")["status"]["idleSince"].is_null());
    }
    assert_eq!(env.calls("pause"), 0);
}

#[test]
fn an_interactive_sessions_hooks_drive_its_session_state() {
    let env = Env::new("signal-interactive");
    let mut t = support::task("t1", true);
    t["spec"].as_object_mut().unwrap().remove("brief");
    t["spec"].as_object_mut().unwrap().remove("outputs");
    env.apply(json!([t])).ok();
    env.reconcile().ok();
    let file = signal_file(&env);
    assert_eq!(session_state(&env), "Running", "nothing reported yet");

    signal(&env, &file, &["idle"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Idle", "{:#}", env.get("t1")["status"]);

    signal(&env, &file, &["working"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Running");

    signal(&env, &file, &["idle"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Idle");
}

#[test]
fn an_interactive_sessions_hooks_drive_its_agent_state() {
    let env = Env::new("signal-agent-state");
    let mut t = support::task("t1", true);
    t["spec"].as_object_mut().unwrap().remove("brief");
    t["spec"].as_object_mut().unwrap().remove("outputs");
    env.apply(json!([t])).ok();
    env.reconcile().ok();
    let file = signal_file(&env);
    let agent_state = |env: &Env| env.get("t1")["status"]["agentState"].clone();
    assert_eq!(agent_state(&env), "unknown", "nothing reported yet");
    for (word, state) in [
        ("working", "working"),
        ("blocked", "attention"),
        ("prompt", "working"),
        ("idle", "idle"),
    ] {
        signal(&env, &file, &[word]);
        env.reconcile().ok();
        assert_eq!(
            agent_state(&env),
            state,
            "after `fleet signal {word}`: {:#}",
            env.get("t1")["status"]
        );
    }
}

#[test]
fn an_idle_notification_keeps_an_idle_agent_idle() {
    let env = Env::new("signal-idle-notification");
    let mut t = support::task("t1", true);
    t["spec"].as_object_mut().unwrap().remove("brief");
    t["spec"].as_object_mut().unwrap().remove("outputs");
    env.apply(json!([t])).ok();
    env.reconcile().ok();
    let file = signal_file(&env);
    signal(&env, &file, &["idle"]);
    signal(
        &env,
        &file,
        &[
            "blocked",
            r#"{"hook_event_name":"Notification","notification_type":"idle_prompt"}"#,
        ],
    );
    env.reconcile().ok();
    let status = env.get("t1")["status"].clone();
    assert_eq!(status["sessionState"], "Idle", "{status:#}");
    assert_eq!(status["agentState"], "idle", "{status:#}");

    signal(
        &env,
        &file,
        &[
            "blocked",
            r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#,
        ],
    );
    env.reconcile().ok();
    assert_eq!(env.get("t1")["status"]["agentState"], "attention");
}

#[test]
fn a_harness_profile_names_the_payload_fields_fleet_signal_reads() {
    let env = Env::new("signal-harness-fields");
    let mut t = support::task("t1", true);
    t["spec"].as_object_mut().unwrap().remove("brief");
    t["spec"].as_object_mut().unwrap().remove("outputs");
    env.apply(json!([t])).ok();
    let harnesses = env.config.parent().unwrap().join("harnesses");
    std::fs::create_dir_all(&harnesses).unwrap();
    std::fs::write(
        harnesses.join("vendor.toml"),
        "name = \"vendor\"\nprogram = \"vendor\"\nauthority = \"full\"\n\n[payload]\nconversation = [\"sessionID\"]\n",
    )
    .unwrap();
    env.reconcile().ok();
    let file = signal_file(&env);
    let conversation = |env: &Env| env.get("t1")["status"]["conversation"].clone();

    signal(
        &env,
        &file,
        &[
            "idle",
            "--harness",
            "vendor",
            r#"{"sessionID":"v1","session_id":"no"}"#,
        ],
    );
    env.reconcile().ok();
    assert_eq!(conversation(&env), "v1");

    let mut cmd = env.command(&["signal", "idle", r#"{"sessionID":"v2"}"#]);
    cmd.env("FLEET_SIGNAL_FILE", &file)
        .env("FLEET_HARNESS", "vendor");
    wait(cmd.spawn().expect("fleet signal")).ok();
    env.reconcile().ok();
    assert_eq!(conversation(&env), "v2");

    signal(
        &env,
        &file,
        &["idle", r#"{"sessionID":"v3","session_id":"c3"}"#],
    );
    env.reconcile().ok();
    assert_eq!(conversation(&env), "c3");
}

#[test]
fn a_session_is_started_with_its_harness_named() {
    let env = setup("signal-harness-env");
    env.reconcile().ok();
    let session = env
        .host()
        .session(&env.session_key("t1"))
        .unwrap()
        .expect("a session");
    assert_eq!(
        session.env.get("FLEET_HARNESS").map(String::as_str),
        Some("claude-code")
    );
}

#[test]
fn a_hook_reads_the_profiles_fleet_launched_it_with() {
    let env = setup("signal-harness-dir");
    env.reconcile().ok();
    let file = signal_file(&env);
    let dir = env.root.join("elsewhere");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("vendor.toml"),
        "name = \"vendor\"\nprogram = \"vendor\"\nauthority = \"full\"\n\n[payload]\nconversation = [\"sessionID\"]\n",
    )
    .unwrap();
    std::fs::write(dir.join("broken.toml"), "not toml [").unwrap();
    let mut cmd = env.command(&["signal", "idle", r#"{"sessionID":"d1"}"#]);
    cmd.env("FLEET_SIGNAL_FILE", &file)
        .env("FLEET_HARNESS", "vendor")
        .env("FLEET_HARNESS_DIR", &dir);
    wait(cmd.spawn().expect("fleet signal")).ok();
    env.reconcile().ok();
    assert_eq!(env.get("t1")["status"]["conversation"], "d1");
}

fn doing(env: &Env) -> Value {
    env.get("t1")["status"]["doing"].clone()
}

fn conclude(env: &Env, generation: &str) {
    env.fleet(&[
        "result",
        "t1",
        "--generation",
        generation,
        "--outcome",
        "shipped",
        "--output",
        "prUrl=\"https://example.test/pr/1\"",
        "--output",
        "tests=1",
    ])
    .ok();
}

#[test]
fn a_worker_replaces_the_line_on_what_it_does_now() {
    let env = setup("signal-doing");
    env.reconcile().ok();
    let file = signal_file(&env);
    assert!(doing(&env).is_null());
    env.fleet(&["list", "tasks"]).ok().stdout_has("DOING");

    signal(&env, &file, &["working"]);
    signal(&env, &file, &["doing", "Writing  the failing\ttest "]);
    env.reconcile().ok();
    assert_eq!(doing(&env)["text"], "Writing the failing test");
    assert!(doing(&env)["at"].is_u64(), "{:#}", doing(&env));
    assert_eq!(env.get("t1")["status"]["agentState"], "working");

    signal(&env, &file, &["doing", "Waiting for the nightly release"]);
    signal(&env, &file, &["idle"]);
    env.reconcile().ok();
    assert_eq!(doing(&env)["text"], "Waiting for the nightly release");
    assert_eq!(env.get("t1")["status"]["agentState"], "idle");

    env.fleet(&["list", "tasks"])
        .ok()
        .stdout_has("Waiting for the nightly release");
    env.fleet(&["status", "task", "t1"])
        .ok()
        .stdout_has("doing Waiting for the nightly release");
    let status = env.fleet(&["status", "task", "t1", "--json"]).ok().json();
    assert_eq!(status["doing"]["text"], "Waiting for the nightly release");
}

#[test]
fn a_line_on_what_a_worker_does_never_changes_its_agent_state() {
    let env = setup("signal-doing-state");
    env.reconcile().ok();
    let file = signal_file(&env);
    signal(&env, &file, &["blocked"]);
    signal(&env, &file, &["doing", "Reading the brief"]);
    env.reconcile().ok();
    assert_eq!(doing(&env)["text"], "Reading the brief");
    assert_eq!(env.get("t1")["status"]["agentState"], "attention");

    signal(&env, &file, &["idle"]);
    signal(&env, &file, &["doing", "Waiting for an answer"]);
    env.reconcile().ok();
    assert_eq!(session_state(&env), "Idle");
    expire_idle(&env);
    env.reconcile().ok();
    assert_eq!(env.calls("pause"), 1);
    assert_eq!(doing(&env)["text"], "Waiting for an answer");
}

#[test]
fn a_result_ends_the_line_and_an_amendment_does_not_bring_it_back() {
    let env = setup("signal-doing-result");
    env.reconcile().ok();
    let file = signal_file(&env);
    signal(&env, &file, &["doing", "Opening the change"]);
    env.reconcile().ok();
    assert_eq!(doing(&env)["text"], "Opening the change");
    conclude(&env, "1");
    env.reconcile().ok();
    assert_eq!(env.status("t1")["phase"], "Concluded");
    assert!(doing(&env).is_null(), "{:#}", doing(&env));

    env.fleet(&["amend", "t1", "--text", "Also cover the docs."])
        .ok();
    env.reconcile().ok();
    env.reconcile().ok();
    assert_eq!(env.status("t1")["phase"], "Briefed");
    signal(&env, &file, &["working"]);
    env.reconcile().ok();
    assert!(doing(&env).is_null(), "{:#}", doing(&env));

    signal(&env, &file, &["doing", "Writing the docs"]);
    env.reconcile().ok();
    assert_eq!(doing(&env)["text"], "Writing the docs");
}

#[test]
fn a_line_that_is_no_short_line_is_refused() {
    let env = setup("signal-doing-refused");
    env.reconcile().ok();
    let file = signal_file(&env);
    for (text, why) in [
        ("  ", "empty"),
        ("Clearing \u{1b}[2J the screen", "control character"),
        ("Reading \u{202e}backwards", "control character"),
        (&*"long ".repeat(40), "at most 120 characters"),
    ] {
        let mut cmd = env.command(&["signal", "doing", text]);
        cmd.env("FLEET_SIGNAL_FILE", &file);
        wait(cmd.spawn().expect("fleet signal"))
            .code(1)
            .stderr_has(why);
    }
    env.fleet(&["signal", "doing", "Outside a session"]).ok();
    env.reconcile().ok();
    assert!(doing(&env).is_null(), "{:#}", doing(&env));
}
