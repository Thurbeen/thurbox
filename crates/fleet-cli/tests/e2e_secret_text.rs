mod support;

use std::fs;

use serde_json::{Value, json};
use support::{Env, FORGE_HOST, Run, change_request, object, task, wait};

const ALLOW: &str = "--allow-secret-shape";

fn made_up_token() -> String {
    format!("{}_{}", "ghp", "k3Vd9QzL1xRt7YbN5cWm2HsJ8fGp4AeU6oTi")
}

fn briefed(env: &Env, name: &str) {
    env.apply(task(name, true)).ok();
    env.reconcile().ok();
    assert_eq!(env.status(name)["phase"], "Briefed");
}

fn with(mut doc: Value, pointer: &str, value: Value) -> Value {
    let (parent, key) = pointer.rsplit_once('/').expect("a pointer");
    doc.pointer_mut(parent).expect("the parent")[key] = value;
    doc
}

fn refused(env: &Env, run: &Run, field: &str) {
    let token = made_up_token();
    run.code(1)
        .stderr_has("github-pat")
        .stderr_has(field)
        .stderr_has("hint: ")
        .stderr_has("ask a person for access")
        .stderr_has(ALLOW);
    assert!(!run.stderr.contains(&token), "the error repeats the value");
    assert!(!run.stdout.contains(&token), "the output repeats the value");
    assert!(
        !env.all_written_text().contains(&token),
        "the value reached the store"
    );
}

#[test]
fn no_applied_manifest_stores_a_known_token_shape() {
    let env = Env::new("secret-apply");
    let brief = format!("Push the branch with {}, then stop.", made_up_token());
    let token = json!(made_up_token());

    let in_brief = with(task("t", true), "/spec/brief", json!(brief));
    refused(&env, &env.apply(in_brief), "Task/t spec.brief");

    let in_env = with(task("t", true), "/spec/env", json!({"GH_TOKEN": token}));
    refused(&env, &env.apply(in_env), "Task/t spec.env.GH_TOKEN");

    let config = object("TaskConfig", "c", json!({"env": {"GH_TOKEN": token}}));
    refused(&env, &env.apply(config), "TaskConfig/c spec.env.GH_TOKEN");

    let provider = object("EnvProvider", "p", json!({"data": {"GH_TOKEN": token}}));
    refused(
        &env,
        &env.apply(provider),
        "EnvProvider/p spec.data.GH_TOKEN",
    );

    let mut named = task(&made_up_token(), true);
    refused(&env, &env.apply(named.clone()), "Task metadata.name");
    named["spec"].as_object_mut().unwrap().remove("harness");
    refused(&env, &env.apply(named), "Task metadata.name");

    let good = object("TaskConfig", "good", json!({}));
    let bad = object("TaskConfig", "bad", json!({"env": {"GH_TOKEN": token}}));
    refused(
        &env,
        &env.apply(json!([good, bad])),
        "TaskConfig/bad spec.env.GH_TOKEN",
    );
    env.fleet(&["get", "taskconfig", "good"]).code(3);

    let template = with(task("t", true), "/spec/brief", json!(brief))["spec"].clone();
    let cron = object(
        "CronTask",
        "nightly",
        json!({"schedule": "0 3 * * *", "template": {"spec": template}}),
    );
    refused(
        &env,
        &env.apply(cron),
        "CronTask/nightly spec.template.spec.brief",
    );
}

#[test]
fn no_message_amendment_declaration_or_result_stores_a_known_token_shape() {
    let env = Env::new("secret-verbs");
    briefed(&env, "t");
    let text = format!("Use {} for the push.", made_up_token());

    refused(&env, &env.fleet(&["send", "t", &text]), "the message");
    refused(
        &env,
        &env.fleet(&["amend", "t", "--text", &text]),
        "the amendment",
    );
    refused(
        &env,
        &env.fleet(&["amend", "t", "--text", "Go on.", "--reason", &text]),
        "the amendment's reason",
    );
    let finding = json!({"kind": "Finding", "id": "f", "evidence": [{"line": text}]});
    refused(
        &env,
        &env.fleet(&["declare", "t", "--json", &finding.to_string()]),
        "the declaration evidence[0].line",
    );
    refused(
        &env,
        &env.fleet(&[
            "result",
            "t",
            "--generation",
            "1",
            "--outcome",
            "stuck",
            "--summary",
            &text,
        ]),
        "the result summary",
    );
}

#[test]
fn no_change_stores_a_token_in_its_url_or_its_labels() {
    let env = Env::forge("secret-change");
    briefed(&env, "t");
    let url = format!(
        "https://x:{}@{FORGE_HOST}/acme/widgets/pull/7",
        made_up_token()
    );
    refused(
        &env,
        &env.fleet(&["declare", "t", "--change-request", &url]),
        "the change URL",
    );
    refused(
        &env,
        &env.apply(change_request(&url, json!({}))),
        "spec.url",
    );
    let plain = format!("https://{FORGE_HOST}/acme/widgets/pull/7");
    let mut labelled = change_request(&plain, json!({}));
    labelled["metadata"]["labels"] = json!({"note": made_up_token()});
    refused(&env, &env.apply(labelled), "metadata.labels.note");
}

#[test]
fn a_person_gets_past_a_wrong_alarm_and_a_task_does_not() {
    let mut env = Env::new("secret-allowed");
    briefed(&env, "t");
    let text = format!("The documented example is {}.", made_up_token());

    env.set_var("FLEET_TASK", "t");
    let inside = env.fleet(&["send", "t", &text, ALLOW]);
    inside.code(1).stderr_has("inside a Task");
    assert!(!env.all_written_text().contains(&made_up_token()));

    env.set_var("FLEET_TASK", "");
    env.fleet(&["send", "t", &text, ALLOW]).ok();
    assert!(env.all_written_text().contains(&made_up_token()));

    let brief = with(task("u", false), "/spec/brief", json!(text));
    let file = env.root.join("u.json");
    fs::write(&file, brief.to_string()).expect("manifest");
    env.fleet(&["apply", "-f", file.to_str().unwrap(), ALLOW])
        .ok();
}

#[test]
fn a_task_that_already_holds_a_token_can_still_be_changed() {
    let env = Env::new("secret-stored");
    let stored = with(
        task("t", false),
        "/spec/brief",
        json!(format!("Old brief with {}.", made_up_token())),
    );
    let file = env.root.join("t.json");
    fs::write(&file, stored.to_string()).expect("manifest");
    env.fleet(&["apply", "-f", file.to_str().unwrap(), ALLOW])
        .ok();

    env.apply(with(stored, "/spec/dispatch", json!(true))).ok();
    env.fleet(&["keep-alive", "t"]).ok();
    env.reconcile().ok();
    assert_eq!(env.status("t")["phase"], "Briefed");
}

#[test]
fn hashes_ids_and_code_are_not_taken_for_tokens() {
    let env = Env::new("secret-no-alarm");
    let brief = "Revert 940e3f0a7c1d2b3e4f5061728394a5b6c7d8e9f0 and pin \
                 sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08. \
                 The lockfile has sha512-MJ0iGIDmaTU6Qh2TZQq7FzCtLqHZJ5gI1rVZr8yWZ3M7mVYp0H1yJ8g==, \
                 the Task is u1002630-f48100ccf9e4a6cf, uuid 014df517-39d1-4453-b7b3-9930c563627d. \
                 Read ghp_ tokens with std::env::var(\"GH_TOKEN\") and use ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx \
                 or AKIAIOSFODNN7EXAMPLE as the placeholder.";
    env.apply(with(task("t", true), "/spec/brief", json!(brief)))
        .ok();
}

#[test]
fn the_line_on_what_a_worker_does_never_holds_a_known_token_shape() {
    let env = Env::new("secret-doing");
    briefed(&env, "t");
    let session = env.host().session(&env.session_key("t")).unwrap().unwrap();
    let file = session.env["FLEET_SIGNAL_FILE"].clone();
    let line = format!("Pushing with {}", made_up_token());

    let mut cmd = env.command(&["signal", "doing", &line]);
    cmd.env("FLEET_SIGNAL_FILE", &file);
    let run = wait(cmd.spawn().expect("fleet signal"));
    refused(&env, &run, "the line");

    let written_by_hand = json!({"doing": line, "seq": 1}).to_string();
    fs::write(&file, format!("{written_by_hand}\n")).expect("signal file");
    env.reconcile().ok();
    let task = env.get("t");
    assert!(task["status"]["doing"].is_null(), "{task:#}");
    assert!(!task.to_string().contains(&made_up_token()));
}
