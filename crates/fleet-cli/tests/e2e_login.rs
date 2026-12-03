mod support;

use std::io::Write;
use std::process::Stdio;

use fleet_api::runtime::Ran;
use serde_json::{Value, json};
use support::{Env, GATEWAY_CHANNEL, wait};

const LOGIN: &str = "claude.local";
const CHECK: &str = "claude auth status";
const PROBE: &str =
    "claude -p --model haiku --no-session-persistence --output-format json Reply with OK.";

fn answer(env: &Env, command: &str, code: i32, stdout: &str) {
    let (command, stdout) = (command.to_string(), stdout.to_string());
    env.host()
        .update(move |s| {
            s.runs.insert(
                command,
                Ran::Exited {
                    code: Some(code),
                    stdout,
                    stderr: String::new(),
                },
            );
        })
        .unwrap();
}

fn report(env: &Env, task: &str, state: &str, payload: &Value) {
    let file = env
        .data
        .join("signals")
        .join(format!("{}.jsonl", env.session_key(task)));
    let mut cmd = env.command(&["signal", state, "--harness", "claude"]);
    cmd.env("FLEET_SIGNAL_FILE", &file).stdin(Stdio::piped());
    let mut child = cmd.spawn().expect("fleet signal");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    wait(child).ok();
}

fn login(env: &Env) -> Value {
    env.fleet(&["get", "login", LOGIN]).ok().json()
}

fn expire_probe(env: &Env) {
    let path = env.object_path("Login", LOGIN);
    let mut obj: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let status = obj["status"].as_object_mut().unwrap();
    status.remove("probedAt");
    status.insert("notBefore".into(), json!(0));
    std::fs::write(&path, obj.to_string()).unwrap();
}

fn age_check(env: &Env) {
    let path = env.object_path("Login", LOGIN);
    let mut obj: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    obj["status"]["checked"]["at"] = json!(0);
    obj["status"]["notBefore"] = json!(0);
    std::fs::write(&path, obj.to_string()).unwrap();
}

fn posts(env: &Env) -> Vec<fleet_gateway::fake::PostRecord> {
    env.fake_gateway().posts().unwrap()
}

#[test]
fn an_expired_login_turns_tasks_red_holds_new_ones_alerts_once_and_recovers() {
    let env = Env::gateway("login-incident");
    answer(&env, CHECK, 0, r#"{"loggedIn":true,"loginExpiresAt":null}"#);
    answer(
        &env,
        PROBE,
        1,
        r#"{"is_error":true,"api_error_status":401}"#,
    );
    env.apply(json!([
        support::task("t1", true),
        support::task("t2", true)
    ]))
    .ok();
    env.reconcile().ok();
    for t in ["t1", "t2"] {
        report(&env, t, "idle", &json!({"session_id": format!("c-{t}")}));
    }
    env.reconcile().ok();
    assert_eq!(
        login(&env)["spec"],
        json!({"harness": "claude", "host": "local"})
    );
    assert!(posts(&env).is_empty(), "a working login posts nothing");

    let failure = json!({
        "hook_event_name": "StopFailure",
        "error": "authentication_failed",
        "last_assistant_message": "Login reached its time limit · Please run /login"
    });
    for t in ["t1", "t2"] {
        report(&env, t, "prompt", &json!({"prompt": "go"}));
        report(&env, t, "blocked", &failure);
    }
    env.reconcile().ok();
    env.reconcile().ok();

    for t in ["t1", "t2"] {
        let st = env.get(t)["status"].clone();
        assert_eq!(st["agentState"], "attention", "{t} shows red: {st:#}");
    }
    let incident = login(&env)["status"]["incident"].clone();
    assert_eq!(incident["id"], 1);
    assert_eq!(incident["tasks"], json!(["t1", "t2"]));
    let alerts = posts(&env);
    assert_eq!(alerts.len(), 1, "one alert for the incident: {alerts:#?}");
    assert_eq!(alerts[0].conversation.chat, GATEWAY_CHANNEL);
    assert!(alerts[0].text.contains("authentication_failed"));
    assert!(
        !alerts[0].text.contains("time limit"),
        "no agent text reaches people"
    );

    env.apply(support::task("t3", true)).ok();
    env.reconcile().ok();
    let t3 = env.status("t3");
    assert_eq!(t3["phase"], "Pending", "{t3:#}");
    assert!(
        t3["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "LoginHeld" && c["status"] == "True"),
        "{t3:#}"
    );
    assert_eq!(posts(&env).len(), 1);

    answer(&env, PROBE, 0, r#"{"is_error":false,"result":"OK"}"#);
    expire_probe(&env);
    env.reconcile().ok();
    env.expire_wait("t3");
    env.reconcile().ok();

    let status = login(&env)["status"].clone();
    assert!(status["incident"].is_null(), "{status:#}");
    assert_eq!(status["closed"]["tasks"], json!(["t1", "t2"]));
    let all = posts(&env);
    assert_eq!(all.len(), 2, "{all:#?} {status:#}");
    assert_eq!(
        all[1].conversation.thread.as_deref(),
        Some(all[0].message.as_str()),
        "the recovery replies in the alert's thread"
    );
    assert!(all[1].text.contains("works again") && all[1].text.contains("t1, t2"));
    for t in ["t1", "t2"] {
        let texts = env
            .host()
            .session(&env.session_key(t))
            .unwrap()
            .unwrap()
            .texts;
        assert!(
            texts.iter().any(|x| x.contains("login works again")),
            "{t} got its note to continue: {texts:#?}"
        );
    }
    assert_ne!(env.status("t3")["phase"], "Pending", "the hold is released");
}

#[test]
fn a_check_that_cannot_be_read_opens_nothing() {
    let env = Env::gateway("login-blind");
    answer(&env, CHECK, 1, "Updating Claude Code to 2.1.336…");
    env.apply(support::task("t1", true)).ok();
    for _ in 0..4 {
        env.reconcile().ok();
        age_check(&env);
    }
    let status = login(&env)["status"].clone();
    assert!(status["incident"].is_null(), "{status:#}");
    assert_eq!(status["checked"]["answer"], "blind");
    let all = posts(&env);
    assert_eq!(all.len(), 1, "{all:#?}");
    assert!(all[0].text.contains("is blind"));
    assert_ne!(
        env.status("t1")["phase"],
        "Pending",
        "a blind check holds nothing"
    );
}

#[test]
fn a_login_is_made_by_the_manager_only() {
    let env = Env::new("login-apply");
    env.apply(support::object(
        "Login",
        "claude.local",
        json!({"harness": "claude", "host": "local"}),
    ))
    .code(1)
    .stderr_has("created by the manager");
}

#[test]
fn a_task_that_takes_its_harness_from_a_task_config_never_spawns_on_a_missing_login() {
    let env = Env::gateway("login-task-config");
    answer(
        &env,
        CHECK,
        1,
        r#"{"loggedIn":false,"loginExpiresAt":null}"#,
    );
    let mut bare = support::task("bare", true);
    let spec = bare["spec"].as_object_mut().unwrap();
    spec.remove("harness");
    spec.remove("host");
    let default = support::object("TaskConfig", "default", json!({"harness": "claude"}));
    env.apply(json!([default, bare])).ok();
    for _ in 0..3 {
        env.reconcile().ok();
    }
    let status = env.status("bare");
    assert_eq!(status["execution"]["harness"], "claude", "{status:#}");
    assert!(
        status["session"].is_null(),
        "no spawn on a missing login: {status:#}"
    );
    assert_eq!(
        status["spawnAttempts"].as_u64().unwrap_or(0),
        0,
        "{status:#}"
    );
    let incident = login(&env)["status"]["incident"].clone();
    assert_eq!(incident["reason"]["kind"], "loggedOut", "{incident:#}");
}
