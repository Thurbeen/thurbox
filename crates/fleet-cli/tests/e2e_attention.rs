mod support;

use std::io::{BufRead, BufReader};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use fleet_api::forge::{
    Branches, ChangeSnapshot, ChangeState, Checks, FailingCheck, HeadSeen, Mergeable,
    ReviewDecision, Threads,
};
use serde_json::{Value, json};
use support::{Env, FORGE_HOST, base_config, derived_name, task};

const PROJECT: &str = "acme/widgets";
const URL: &str = "https://forge.test/acme/widgets/pull/7";

fn signal(env: &Env, name: &str, state: &str) {
    let file = env
        .data
        .join("signals")
        .join(format!("{}.jsonl", env.session_key(name)));
    let mut cmd = env.command(&["signal", state]);
    cmd.env("FLEET_SIGNAL_FILE", &file);
    support::wait(cmd.spawn().expect("fleet signal")).ok();
    env.reconcile().ok();
}

fn attention(env: &Env) -> Vec<Value> {
    env.fleet(&["attention", "--json"])
        .ok()
        .json()
        .as_array()
        .expect("a list")
        .clone()
}

fn ids(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|i| i["id"].as_str().expect("an id").to_string())
        .collect()
}

fn item<'a>(items: &'a [Value], id: &str) -> &'a Value {
    items
        .iter()
        .find(|i| i["id"] == id)
        .unwrap_or_else(|| panic!("no item {id} in {items:#?}"))
}

fn briefed(env: &Env, name: &str) {
    env.apply(task(name, true)).ok();
    env.reconcile().ok();
    assert_eq!(env.status(name)["phase"], "Briefed");
}

#[test]
fn a_blocked_agent_an_open_question_and_a_stuck_result_are_items_until_their_facts_change() {
    let env = Env::new("attention-items");
    env.apply(base_config()).ok();
    briefed(&env, "t1");
    assert_eq!(attention(&env), Vec::<Value>::new());

    signal(&env, "t1", "blocked");
    let items = attention(&env);
    assert_eq!(ids(&items), vec!["task/t1/Blocked"]);
    let blocked = item(&items, "task/t1/Blocked");
    assert_eq!(blocked["task"], "t1");
    assert_eq!(blocked["kind"], "Blocked");
    assert_eq!(blocked["act"]["commands"], json!(["fleet status task t1"]));
    env.fleet(&["attention"])
        .ok()
        .stdout_has("task/t1/Blocked")
        .stdout_has("fleet status task t1");

    signal(&env, "t1", "working");
    assert_eq!(attention(&env), Vec::<Value>::new());

    env.fleet(&[
        "declare",
        "t1",
        "--json",
        r#"{"kind":"Question","id":"q1","text":"Ship it?"}"#,
    ])
    .ok();
    let items = attention(&env);
    assert_eq!(ids(&items), vec!["task/t1/Question/q1"]);
    assert_eq!(
        item(&items, "task/t1/Question/q1")["act"]["commands"],
        json!(["fleet send t1 --answers q1"])
    );
    env.fleet(&["send", "t1", "--answers", "q1", "yes"]).ok();
    assert_eq!(attention(&env), Vec::<Value>::new());

    env.fleet(&[
        "declare",
        "t1",
        "--json",
        r#"{"kind":"Question","id":"q1; echo","text":"Ship that?"}"#,
    ])
    .ok();
    let items = attention(&env);
    assert_eq!(
        item(&items, "task/t1/Question/q1; echo")["act"]["commands"],
        json!(["fleet get task t1"]),
        "only a plain id goes into a command"
    );
    env.fleet(&["send", "t1", "--answers", "q1; echo", "yes"])
        .ok();
    assert_eq!(attention(&env), Vec::<Value>::new());

    env.fleet(&[
        "declare",
        "t1",
        "--json",
        r#"{"kind":"Question","id":"q2\u001b[1m","text":"Red \u001b[31m or\u009b2J blue?\r\nPick one."}"#,
    ])
    .ok();
    let shown = env.fleet(&["attention"]);
    assert!(
        shown.stdout.contains(r"Red \u{1b}[31m or\u{9b}2J blue?"),
        "{:?}",
        shown.stdout
    );
    assert!(
        shown.stdout.contains("blue?\n    Pick one."),
        "{:?}",
        shown.stdout
    );
    env.fleet(&["send", "t1", "--answers", "q2\u{1b}[1m", "red"])
        .ok();
    let shown = env.fleet(&["status", "task", "t1"]);
    assert!(
        shown.stdout.contains(r"answered q2\u{1b}[1m by"),
        "{:?}",
        shown.stdout
    );

    let mut child = task("child", true);
    child["metadata"]["labels"]["gateway.fleet.dev/parent"] = json!("t1");
    child["metadata"]["labels"]["gateway.fleet.dev/parent-uid"] =
        env.get("t1")["metadata"]["uid"].clone();
    env.apply(child).ok();
    env.reconcile().ok();
    env.fleet(&[
        "declare",
        "child",
        "--json",
        r#"{"kind":"Question","id":"q1","text":"Which one?"}"#,
    ])
    .ok();
    assert_eq!(
        attention(&env),
        Vec::<Value>::new(),
        "a child's Question goes to its parent"
    );

    env.fleet(&[
        "result",
        "t1",
        "--generation",
        "1",
        "--outcome",
        "stuck",
        "--summary",
        "Blocked on the vendor's API key.",
        "--output",
        r#"prUrl="none""#,
    ])
    .ok();
    let items = attention(&env);
    assert_eq!(ids(&items), vec!["task/t1/Outcome/1"]);
    let outcome = item(&items, "task/t1/Outcome/1");
    assert!(
        outcome["summary"]
            .as_str()
            .unwrap()
            .contains("Blocked on the vendor's API key."),
        "{outcome:#}"
    );
    assert_eq!(
        outcome["act"]["commands"],
        json!(["fleet amend t1", "fleet restart t1", "fleet delete task t1"])
    );
}

#[test]
fn a_closed_question_leaves_attention_and_takes_no_answer() {
    let env = Env::new("attention-closed");
    env.apply(base_config()).ok();
    briefed(&env, "t1");
    let declare = |item: Value| env.fleet(&["declare", "t1", "--json", &item.to_string()]);
    let close = json!({"kind": "QuestionClosed", "id": "close-q1", "question": "q1",
                       "reason": "The scope changed.", "replacedBy": "q2"});
    declare(close.clone())
        .code(1)
        .stderr_has("no declared Question has the id");
    declare(json!({"kind": "Question", "id": "q1", "text": "Ship it?"})).ok();
    assert_eq!(ids(&attention(&env)), vec!["task/t1/Question/q1"]);

    declare(close.clone()).ok();
    assert_eq!(attention(&env), Vec::<Value>::new());
    declare(close.clone()).ok();
    assert_eq!(
        env.status("t1")["declared"].as_array().unwrap().len(),
        2,
        "the same close again changes nothing"
    );
    let mut again = close;
    again["id"] = json!("close-q1-again");
    declare(again)
        .code(1)
        .stderr_has("already closed: The scope changed.");

    env.fleet(&["send", "t1", "--answers", "q1", "yes"])
        .code(1)
        .stderr_has("is closed: The scope changed. (replaced by q2)");
    let status = env.status("t1");
    assert!(status["answered"].get("q1").is_none(), "{status:#}");
    assert!(
        status["inbox"].as_array().is_none_or(Vec::is_empty),
        "{status:#}"
    );
    env.fleet(&["status", "task", "t1"])
        .ok()
        .stdout_has("closed q1: The scope changed. (replaced by q2)");

    for text in ["Ship it?", "Ship half of it?"] {
        declare(json!({"kind": "Question", "id": "q1", "text": text}))
            .code(1)
            .stderr_has("declare the new text under a new id");
    }
    declare(json!({"kind": "Question", "id": "q2", "text": "Ship half of it?"})).ok();
    assert_eq!(ids(&attention(&env)), vec!["task/t1/Question/q2"]);
    env.fleet(&["send", "t1", "--answers", "q2", "yes"]).ok();
    declare(
        json!({"kind": "QuestionClosed", "id": "close-q2", "question": "q2",
                   "reason": "Too late."}),
    )
    .code(1)
    .stderr_has("already answered");
}

fn ready(base: &str) -> ChangeSnapshot {
    ChangeSnapshot {
        state: ChangeState::Open,
        head: HeadSeen {
            id: "aaa111".into(),
            checks: Checks::Passed,
            failing: Vec::new(),
        },
        review_decision: ReviewDecision::Approved,
        mergeable: Mergeable {
            value: Some(true),
            reason: None,
        },
        threads: Threads { unresolved: 0 },
        reviews: Vec::new(),
        notes: Vec::new(),
        branches: Some(Branches {
            base: base.into(),
            default: "main".into(),
        }),
    }
}

#[test]
fn a_counted_change_waits_on_a_person_once_the_worker_is_idle_and_a_stacked_one_does_not_count() {
    let env = Env::forge("attention-change");
    let forge = env.fake_forge();
    forge
        .update(|s| s.login = Some("fleet-bot".into()))
        .unwrap();
    forge.set_change(PROJECT, "7", ready("main")).unwrap();
    env.apply(base_config()).ok();
    briefed(&env, "t1");
    env.fleet(&["declare", "t1", "--change-request", URL]).ok();
    env.reconcile().ok();
    let cr = derived_name("fake", FORGE_HOST, PROJECT, "7");
    assert_eq!(
        env.change_request_status(&cr)["branches"],
        json!({"base": "main", "default": "main"}),
        "the mirror keeps both branches"
    );

    signal(&env, "t1", "working");
    assert_eq!(attention(&env), Vec::<Value>::new(), "a busy worker acts");

    signal(&env, "t1", "idle");
    let merge = format!("task/t1/Merge/{cr}");
    let items = attention(&env);
    assert_eq!(ids(&items), vec![merge.clone()]);
    assert_eq!(item(&items, &merge)["act"]["urls"], json!([URL]));

    forge.set_change(PROJECT, "7", ready("feature")).unwrap();
    env.expire_wait_of("ChangeRequest", &cr);
    env.reconcile().ok();
    assert_eq!(
        attention(&env),
        Vec::<Value>::new(),
        "a change stacked on another does not count"
    );

    let mut failed = ready("main");
    failed.head = HeadSeen {
        id: "bbb222".into(),
        checks: Checks::Failed,
        failing: vec![FailingCheck {
            name: "test".into(),
            url: Some("https://ci.test/run/1".into()),
        }],
    };
    failed.review_decision = ReviewDecision::None;
    forge.set_change(PROJECT, "7", failed).unwrap();
    env.expire_wait_of("ChangeRequest", &cr);
    env.reconcile().ok();
    signal(&env, "t1", "idle");
    let checks = format!("task/t1/Checks/{cr}");
    let items = attention(&env);
    assert_eq!(
        ids(&items),
        vec![checks.clone(), format!("task/t1/Review/{cr}")],
        "a ready change that is not approved also waits on a review"
    );
    assert_eq!(
        item(&items, &checks)["act"]["urls"],
        json!([URL, "https://ci.test/run/1"])
    );
}

#[test]
fn watch_streams_raised_and_cleared_by_item_id() {
    let env = Env::new("attention-watch");
    env.apply(base_config()).ok();
    briefed(&env, "t1");
    let mut child = env.spawn(&["attention", "--watch", "--json", "--poll-ms", "100"]);
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let next_event = || -> Value {
        let line = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("an event within the bound");
        serde_json::from_str(&line).expect("NDJSON")
    };
    assert_eq!(next_event()["type"], "synced");
    signal(&env, "t1", "blocked");
    let raised = next_event();
    signal(&env, "t1", "working");
    let cleared = next_event();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(raised["type"], "raised", "{raised:#}");
    assert_eq!(raised["id"], "task/t1/Blocked");
    assert_eq!(
        raised["item"]["act"]["commands"],
        json!(["fleet status task t1"])
    );
    assert_eq!(cleared, json!({"type": "cleared", "id": "task/t1/Blocked"}));
}
