mod support;

use serde_json::json;
use support::{Env, Run, task};

fn child_of(env: &Env, name: &str, parent: &str) {
    let mut child = task(name, true);
    child["metadata"]["labels"]["gateway.fleet.dev/parent"] = json!(parent);
    child["metadata"]["labels"]["gateway.fleet.dev/parent-uid"] =
        env.get(parent)["metadata"]["uid"].clone();
    env.apply(child).ok();
    env.reconcile().ok();
}

fn family(name: &str) -> Env {
    let env = Env::new(name);
    env.apply(task("parent", true)).ok();
    env.apply(task("stranger", true)).ok();
    env.reconcile().ok();
    child_of(&env, "child", "parent");
    child_of(&env, "grandchild", "child");
    env
}

fn uid(env: &Env, name: &str) -> String {
    env.get(name)["metadata"]["uid"]
        .as_str()
        .expect("a uid")
        .to_string()
}

fn as_task(env: &mut Env, name: &str, uid: &str) {
    env.set_var("FLEET_TASK", name);
    env.set_var("FLEET_TASK_UID", uid);
}

fn result(env: &Env, task: &str) -> Run {
    env.fleet(&[
        "result",
        task,
        "--generation",
        "1",
        "--outcome",
        "shipped",
        "--summary",
        "done",
        "--output",
        r#"prUrl="none""#,
    ])
}

fn note(env: &Env, task: &str) -> Run {
    env.fleet(&["declare", task, "--json", r#"{"kind":"Note","id":"n"}"#])
}

#[test]
fn a_task_reports_for_its_family_and_not_for_a_stranger() {
    let mut env = family("reporter-family");
    let child = uid(&env, "child");
    as_task(&mut env, "child", &child);

    for refused in [result(&env, "stranger"), note(&env, "stranger")] {
        refused.code(1);
        assert!(
            refused.stderr.contains("reports only for itself"),
            "{}",
            refused.stderr
        );
        assert!(
            refused.stderr.contains("a terminal outside a Task"),
            "{}",
            refused.stderr
        );
    }
    assert!(env.get("stranger")["status"]["result"].is_null());
    for related in ["child", "parent", "grandchild"] {
        note(&env, related).ok();
        result(&env, related).ok();
    }
}

#[test]
fn an_ancestor_reports_for_a_grandchild() {
    let mut env = family("reporter-ancestor");
    let parent = uid(&env, "parent");
    as_task(&mut env, "parent", &parent);

    result(&env, "grandchild").ok();
}

#[test]
fn a_task_does_not_report_past_a_task_that_is_gone() {
    let mut env = family("reporter-gap");
    env.host()
        .set_at_rest(&env.session_key("child"), true)
        .unwrap();
    env.fleet(&["delete", "task", "child"]).ok();
    env.reconcile().ok();
    env.reconcile().ok();
    env.get_absent("child");
    let parent = uid(&env, "parent");
    as_task(&mut env, "parent", &parent);

    let refused = result(&env, "grandchild");

    refused.code(1);
    assert!(
        refused.stderr.contains("reports only for itself"),
        "{}",
        refused.stderr
    );
}

#[test]
fn a_session_of_an_earlier_task_with_the_same_name_reports_nothing() {
    let mut env = family("reporter-earlier");
    as_task(&mut env, "stranger", "u1-of-an-earlier-one");

    for refused in [result(&env, "stranger"), result(&env, "child")] {
        refused.code(1);
        assert!(
            refused.stderr.contains("reports only for itself"),
            "{}",
            refused.stderr
        );
    }
}

#[test]
fn a_session_whose_task_this_store_does_not_hold_reports_for_any_task() {
    let mut env = family("reporter-elsewhere");
    as_task(&mut env, "of-another-store", "u1");

    result(&env, "stranger").ok();
}

#[test]
fn a_person_and_a_hook_that_acts_for_fleet_report_for_any_task() {
    let mut env = family("reporter-person");
    note(&env, "stranger").ok();
    env.set_var("FLEET_TASK", "fleet");

    result(&env, "stranger").ok();
}
