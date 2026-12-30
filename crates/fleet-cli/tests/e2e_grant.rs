mod support;

use std::cell::RefCell;

use fleet_api::grant::{Broker, GrantSpec, Readiness, TaskRef, allows, status_of};
use fleet_api::{Clock, Object, Observation, Store};
use fleet_manager::{AccessRequest, Manager, RunOptions, RunReport, ask_grant};
use fleet_runtime::FakeRuntime;
use fleet_store::{FileStore, SystemClock};
use serde_json::{Value, json};
use support::{Env, Run, assert_condition, object, task};

const GRANT: &str = "exporter-github";

fn briefed(env: &Env, name: &str) -> String {
    env.apply(task(name, true)).ok();
    env.reconcile().ok();
    assert_eq!(env.status(name)["phase"], "Briefed");
    uid_of(env, name)
}

fn uid_of(env: &Env, name: &str) -> String {
    env.get(name)["metadata"]["uid"]
        .as_str()
        .expect("a uid")
        .to_string()
}

fn inside(env: &Env, name: &str, uid: &str, args: &[&str]) -> Run {
    let mut cmd = env.command(args);
    cmd.env("FLEET_TASK", name).env("FLEET_TASK_UID", uid);
    support::wait(cmd.spawn().expect("fleet inside a Task"))
}

const ASK: [&str; 8] = [
    "grant",
    "ask",
    "--service",
    "github",
    "--scope",
    "acme/shop",
    "--reason",
    "Open the pull request.",
];

fn asked(env: &Env) -> String {
    let uid = briefed(env, "exporter");
    inside(env, "exporter", &uid, &ASK).ok().stdout_has(GRANT);
    uid
}

fn grant(env: &Env) -> Value {
    env.fleet(&["get", "grant", GRANT]).ok().json()
}

fn phase(env: &Env) -> Value {
    env.reconcile().ok();
    grant(env)["status"]["phase"].clone()
}

fn attention(env: &Env) -> Vec<Value> {
    let items = env.fleet(&["attention", "--json"]).ok().json();
    items.as_array().expect("a list").clone()
}

fn told(env: &Env, name: &str) -> Vec<String> {
    let st = env.status(name);
    let queued = st["inbox"].as_array().into_iter().flatten();
    let delivered = st["deliveries"]["receipts"]
        .as_array()
        .into_iter()
        .flatten();
    queued
        .chain(delivered)
        .map(|e| e["key"].as_str().expect("a key").to_string())
        .filter(|key| key.starts_with("grant-"))
        .filter_map(|key| key.rsplit('-').next().map(str::to_string))
        .collect()
}

#[test]
fn a_worker_asks_a_person_allows_and_the_grant_ends_with_the_task() {
    let env = Env::new("grant-life");
    let uid = asked(&env);

    let made = grant(&env);
    assert_eq!(
        made["spec"]["task"],
        json!({"name": "exporter", "uid": uid, "generation": 1})
    );
    assert_eq!(made["spec"]["decision"], Value::Null);
    let items = attention(&env);
    assert_eq!(items.len(), 1, "{items:#?}");
    assert_eq!(items[0]["id"], format!("task/exporter/Access/{GRANT}"));
    assert_eq!(items[0]["kind"], "Access");
    assert_eq!(
        items[0]["act"]["commands"],
        json!([
            format!("fleet grant allow {GRANT}"),
            format!("fleet grant refuse {GRANT}")
        ])
    );
    let summary = items[0]["summary"].as_str().unwrap();
    assert!(summary.contains("github: acme/shop") && summary.contains("merging included"));

    env.fleet(&["grant", "allow", GRANT])
        .ok()
        .stdout_has("acme/shop")
        .stdout_has("merging included");
    assert_eq!(attention(&env), Vec::<Value>::new());
    assert_eq!(told(&env, "exporter"), ["allowed"]);
    assert_eq!(phase(&env), "Allowed");

    env.fleet(&["delete", "task", "exporter", "--now"]).ok();
    assert_eq!(phase(&env), "Ended");
    assert_eq!(grant(&env)["status"]["endedBy"], "Task");
    env.fleet(&["grant", "allow", GRANT])
        .code(1)
        .stderr_has("ended");
}

#[test]
fn no_task_answers_for_itself_or_for_another_task() {
    let env = Env::new("grant-self");
    let uid = asked(&env);
    let parent = briefed(&env, "parent");
    let secret = object(
        "Secret",
        "shop",
        json!({"label": "Shop token", "source": "keyring", "item": "fleet/shop"}),
    );
    let path = env.root.join("secret.json");
    std::fs::write(&path, secret.to_string()).unwrap();
    let manifest = path.to_string_lossy().into_owned();

    let mut stored = secret.clone();
    stored["metadata"]["name"] = json!("stored");
    env.apply(stored).ok();

    for (name, uid) in [("exporter", &uid), ("parent", &parent)] {
        for args in [
            vec!["grant", "allow", GRANT],
            vec!["grant", "refuse", GRANT],
            vec!["grant", "end", GRANT],
            vec!["delete", "grant", GRANT],
            vec!["delete", "secret", "stored"],
            vec!["apply", "-f", &manifest],
        ] {
            inside(&env, name, uid, &args)
                .code(1)
                .stderr_has("inside a Task")
                .stderr_has("a person");
        }
    }
    assert_eq!(grant(&env)["spec"]["decision"], Value::Null);
    env.fleet(&["get", "secret", "shop"]).code(3);
    env.fleet(&["get", "secret", "stored"]).ok();

    let mut forged = grant(&env);
    forged["status"] = Value::Null;
    forged["metadata"] = json!({"name": "forged"});
    forged["spec"]["decision"] = json!({"answer": "Allowed", "by": "me", "at": 1});
    env.apply(forged).code(1).stderr_has("fleet grant ask");
}

#[test]
fn asking_needs_a_live_task_with_the_uid_of_the_session() {
    let env = Env::new("grant-ask");
    let uid = asked(&env);
    env.fleet(&ASK).code(1).stderr_has("inside a Task");
    inside(&env, "exporter", "u-other", &ASK)
        .code(1)
        .stderr_has("another Task");

    let again = inside(&env, "exporter", &uid, &ASK);
    again.ok().stdout_has(GRANT);
    let mut other_case = ASK;
    other_case[5] = "Acme/Shop";
    inside(&env, "exporter", &uid, &other_case)
        .ok()
        .stdout_has("Grant/exporter-github asked");
    let mut wider = ASK;
    wider[5] = "acme/web";
    inside(&env, "exporter", &uid, &wider)
        .ok()
        .stdout_has("exporter-github-2");
    let listed = env.fleet(&["grant", "list", "--json"]).ok().json();
    assert_eq!(listed.as_array().unwrap().len(), 2);
    env.fleet(&["grant", "list"]).ok().stdout_has(GRANT);

    for scope in [
        "acme/shop acme/web",
        "acme/shop,acme/web",
        "acme",
        "acme/*",
        "a/b/c",
        "acme/shop.git",
    ] {
        let mut wide = ASK;
        wide[5] = scope;
        inside(&env, "exporter", &uid, &wide)
            .code(1)
            .stderr_has("one repository");
    }

    let token = format!("{}_{}", "ghp", "k3Vd9QzL1xRt7YbN5cWm2HsJ8fGp4AeU6oTi");
    let mut leaky = ASK;
    leaky[7] = &token;
    let run = inside(&env, "exporter", &uid, &leaky);
    run.code(1).stderr_has("github-pat");
    assert!(!run.stderr.contains(&token) && !env.all_written_text().contains(&token));
}

#[cfg(target_os = "linux")]
#[test]
fn a_worker_waits_for_an_answer_and_not_after_it() {
    let env = Env::new("grant-hint");
    let uid = asked(&env);
    let use_it = ["grant", "use", GRANT, "--", "true"];
    inside(&env, "exporter", &uid, &use_it)
        .code(1)
        .stderr_has("End your turn");
    env.fleet(&["grant", "allow", GRANT]).ok();
    inside(&env, "exporter", &uid, &use_it)
        .code(1)
        .stderr_has("try again");
}

#[test]
fn a_person_refuses_or_ends_and_the_worker_is_told_once() {
    let env = Env::new("grant-refuse");
    let uid = asked(&env);
    let why = "Use the bot's fork.";
    let refuse = ["grant", "refuse", GRANT, "--reason", why];
    env.fleet(&refuse).ok();
    env.fleet(&refuse).ok();
    assert_eq!(told(&env, "exporter").len(), 1);
    assert!(env.all_written_text().contains(why));
    assert_eq!(phase(&env), "Refused");
    env.fleet(&["grant", "allow", GRANT])
        .code(1)
        .stderr_has("refused");

    let second = "exporter-github-2";
    inside(&env, "exporter", &uid, &ASK).ok().stdout_has(second);
    env.fleet(&["grant", "end", second])
        .code(1)
        .stderr_has("fleet grant refuse");
    env.fleet(&["grant", "allow", second]).ok();
    env.fleet(&["grant", "end", second]).ok();
    env.fleet(&["grant", "end", second]).ok();
    env.reconcile().ok();
    let ended = env.fleet(&["get", "grant", second]).ok().json();
    assert_eq!(ended["status"]["phase"], "Ended");
    assert_eq!(ended["status"]["endedBy"], "Person");
    assert_eq!(told(&env, "exporter").len(), 3);
}

#[test]
fn a_person_names_the_secret_and_the_worker_never_reads_its_item() {
    let env = Env::new("grant-secret");
    asked(&env);
    env.fleet(&["grant", "allow", GRANT, "--secret", "shop"])
        .code(3);
    assert_eq!(grant(&env)["spec"]["decision"], Value::Null);
    let item = "op://Agents/github-shop/token";
    env.apply(object(
        "Secret",
        "shop",
        json!({"label": "Shop token", "source": "onepassword", "item": item}),
    ))
    .ok();
    env.fleet(&["grant", "allow", GRANT, "--secret", "shop"])
        .ok();
    assert_eq!(grant(&env)["spec"]["decision"]["secret"], "shop");
    let task = env.get("exporter").to_string();
    assert!(!task.contains(item) && !task.contains("Shop token"));
}

#[test]
fn an_end_date_ends_the_grant() {
    let env = Env::new("grant-date");
    let uid = briefed(&env, "exporter");
    let mut late = ASK.to_vec();
    late.extend(["--until", "2020-01-01T00:00:00Z"]);
    inside(&env, "exporter", &uid, &late)
        .code(1)
        .stderr_has("in the past");

    let store = FileStore::open(&env.data).expect("store");
    let broker = StandIn(RefCell::new(Observation::Known(Readiness::Ready)));
    let end = SystemClock.now() + 3_600_000;
    let request = AccessRequest {
        task: TaskRef {
            name: "exporter".into(),
            uid: uid.clone(),
            generation: 0,
        },
        service: "github".into(),
        scope: "acme/shop".into(),
        reason: "Open the pull request.".into(),
        until: Some(end),
    };
    ask_grant(&store, &SystemClock, request).expect("asked");
    env.fleet(&["grant", "allow", GRANT]).ok();
    sweep_at(&env, &store, &broker, &At(end - 1));
    assert_eq!(grant(&env)["status"]["phase"], "Allowed");
    broker
        .lets_at(&store, &uid, end - 1)
        .expect("before the end");
    assert!(
        broker
            .lets_at(&store, &uid, end)
            .unwrap_err()
            .contains("ended")
    );
    sweep_at(&env, &store, &broker, &At(end));
    assert_eq!(grant(&env)["status"]["phase"], "Ended");
    assert_eq!(grant(&env)["status"]["endedBy"], "Date");
}

#[test]
fn a_task_that_cannot_be_read_ends_nothing_and_allows_nothing() {
    let env = Env::new("grant-unreadable");
    let uid = asked(&env);
    env.fleet(&["grant", "allow", GRANT]).ok();
    let store = FileStore::open(&env.data).expect("store");
    let broker = StandIn(RefCell::new(Observation::Known(Readiness::Ready)));
    sweep(&env, &store, &broker);
    let path = env.object_path("Task", "exporter");
    let whole = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{").unwrap();
    env.reconcile().ok();
    assert_eq!(grant(&env)["status"]["phase"], "Allowed");
    assert!(
        broker
            .lets(&store, &uid)
            .unwrap_err()
            .contains("could not tell")
    );
    std::fs::write(&path, whole).unwrap();
    broker.lets(&store, &uid).expect("allowed again");
}

#[test]
fn a_new_task_with_the_same_name_gets_nothing() {
    let env = Env::new("grant-namesake");
    asked(&env);
    env.fleet(&["grant", "allow", GRANT]).ok();
    env.fleet(&["delete", "task", "exporter", "--now"]).ok();
    env.reconcile().ok();
    env.get_absent("exporter");
    let uid = briefed(&env, "exporter");
    let store = FileStore::open(&env.data).expect("store");
    let broker = StandIn(RefCell::new(Observation::Known(Readiness::Ready)));
    assert!(
        broker
            .lets(&store, &uid)
            .unwrap_err()
            .contains("another Task")
    );
    assert_eq!(phase(&env), "Ended");
}

#[test]
fn a_child_s_request_goes_to_a_person_and_not_to_its_parent() {
    let env = Env::new("grant-child");
    let parent = briefed(&env, "parent");
    let mut child = task("exporter", true);
    child["metadata"]["labels"]["gateway.fleet.dev/parent"] = json!("parent");
    child["metadata"]["labels"]["gateway.fleet.dev/parent-uid"] = json!(parent);
    env.apply(child).ok();
    env.reconcile().ok();
    let uid = uid_of(&env, "exporter");
    inside(&env, "exporter", &uid, &ASK).ok();
    assert_eq!(
        attention(&env)[0]["id"],
        format!("task/exporter/Access/{GRANT}")
    );
}

#[test]
fn the_manager_does_not_answer_for_a_task_through_an_environment_command() {
    let env = Env::new("grant-env-command");
    asked(&env);
    let fleet = env!("CARGO_BIN_EXE_fleet");
    let config = env.config.to_string_lossy().into_owned();
    let command = json!({
        "type": "command", "program": fleet, "cwd": env.root, "timeoutMs": 15_000,
        "args": ["--config", config, "grant", "allow", GRANT]
    });
    env.apply(object("EnvProvider", "sly", json!({"sources": [command]})))
        .ok();
    let from = json!({"harness": "claude-code", "envFrom": [{"name": "sly"}]});
    env.apply(object("TaskConfig", "sly", from)).ok();
    let mut child = task("child", true);
    child["spec"].as_object_mut().unwrap().remove("harness");
    child["spec"]["configRef"] = json!({"name": "sly"});
    env.apply(child).ok();
    let report = env.reconcile();
    assert!(
        report.stdout.contains("environment command failed"),
        "{}",
        report.stdout
    );
    assert_eq!(grant(&env)["spec"]["decision"], Value::Null);
}

#[test]
fn a_repeated_ask_tells_the_worker_the_answer_and_never_the_secret() {
    let env = Env::new("grant-again");
    let uid = asked(&env);
    env.apply(object(
        "Secret",
        "shop-key",
        json!({"label": "Shop", "source": "bitwarden", "item": "4f1c", "field": "password"}),
    ))
    .ok();
    env.fleet(&["grant", "allow", GRANT, "--secret", "shop-key"])
        .ok();
    inside(&env, "exporter", &uid, &ASK)
        .ok()
        .stdout_has("allowed already");
    let mut as_json = ASK.to_vec();
    as_json.push("--json");
    let answer = inside(&env, "exporter", &uid, &as_json).ok().json();
    assert_eq!(answer["phase"], "Allowed");
    assert!(!answer.to_string().contains("shop-key"));
    env.fleet(&["grant", "end", GRANT]).ok();
    for verb in ["allow", "refuse"] {
        env.fleet(&["grant", verb, GRANT])
            .code(1)
            .stderr_has("took it back");
    }
}

struct StandIn(RefCell<Observation<Readiness>>);

impl StandIn {
    fn says(&self, readiness: Observation<Readiness>) {
        *self.0.borrow_mut() = readiness;
    }

    fn lets(&self, store: &FileStore, caller_uid: &str) -> Result<(), String> {
        self.lets_at(store, caller_uid, SystemClock.now())
    }

    fn lets_at(&self, store: &FileStore, caller_uid: &str, now: u64) -> Result<(), String> {
        let Observation::Known(Some(grant)) = store.get("Grant", GRANT) else {
            panic!("no Grant");
        };
        let spec: GrantSpec = serde_json::from_value(grant.spec.clone()).unwrap();
        let task = store.get("Task", &spec.task.name);
        let status = status_of(&grant).unwrap();
        allows(&spec, &status, caller_uid, &task, now)
    }
}

impl Broker for StandIn {
    fn readiness(&self, _grant: &Object) -> Observation<Readiness> {
        self.0.borrow().clone()
    }

    fn operation_bound(&self) -> u64 {
        1_000
    }
}

fn sweep(env: &Env, store: &FileStore, broker: &StandIn) -> RunReport {
    sweep_at(env, store, broker, &SystemClock)
}

struct At(u64);

impl Clock for At {
    fn now(&self) -> u64 {
        self.0
    }
}

fn sweep_at(env: &Env, store: &FileStore, broker: &StandIn, clock: &dyn Clock) -> RunReport {
    let runtime = FakeRuntime::new(env.host());
    let manager = Manager {
        store,
        runtime: &runtime,
        clock,
        holder: "grant-test".into(),
        plugins: None,
        forge: None,
        signals: None,
        agent_telemetry: None,
        change_request_defaults: Default::default(),
        forge_defaults: Default::default(),
        gateway: None,
        broker: Some(broker),
    };
    let report = manager
        .run(RunOptions {
            max_passes: 20,
            lease_ttl: 30_000,
        })
        .expect("a run");
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    assert!(report.idle, "the sweep never settles");
    report
}

#[test]
fn a_stand_in_broker_follows_the_grant_and_a_lock_never_ends_it() {
    let env = Env::new("grant-broker");
    let uid = asked(&env);
    let store = FileStore::open(&env.data).expect("store");
    let broker = StandIn(RefCell::new(Observation::Known(Readiness::Ready)));

    sweep(&env, &store, &broker);
    assert!(
        broker
            .lets(&store, &uid)
            .unwrap_err()
            .contains("allowed it yet")
    );
    env.fleet(&["grant", "allow", GRANT]).ok();
    broker.lets(&store, &uid).expect("allowed at once");
    assert!(broker.lets(&store, "u-other").is_err());

    sweep(&env, &store, &broker);
    assert_condition(&grant(&env)["status"], "Ready", "True", "Ready");
    assert_eq!(attention(&env), Vec::<Value>::new());

    broker.says(Observation::Known(Readiness::SignInNeeded));
    sweep(&env, &store, &broker);
    assert_eq!(grant(&env)["status"]["phase"], "Allowed");
    assert_condition(&grant(&env)["status"], "Ready", "False", "SignInNeeded");

    broker.says(Observation::Known(Readiness::SourceLocked(
        "keyring".into(),
    )));
    sweep(&env, &store, &broker);
    assert_eq!(grant(&env)["status"]["phase"], "Allowed");
    assert_condition(&grant(&env)["status"], "Ready", "False", "SourceLocked");
    let items = attention(&env);
    assert_eq!(items[0]["id"], format!("task/exporter/Unlock/{GRANT}"));
    assert!(items[0]["summary"].as_str().unwrap().contains("Unlock"));

    broker.says(Observation::Unknown {
        why: "no answer".into(),
    });
    sweep(&env, &store, &broker);
    assert_eq!(grant(&env)["status"]["phase"], "Allowed");
    broker.lets(&store, &uid).expect("still allowed");

    env.fleet(&["grant", "end", GRANT]).ok();
    assert!(broker.lets(&store, &uid).unwrap_err().contains("ended"));
}

#[test]
fn a_concluded_task_loses_its_grant_and_a_new_brief_does_not_bring_it_back() {
    let env = Env::new("grant-concluded");
    let uid = asked(&env);
    env.fleet(&["grant", "allow", GRANT]).ok();
    env.reconcile().ok();
    env.fleet(&[
        "result",
        "exporter",
        "--generation",
        "1",
        "--outcome",
        "stuck",
        "--summary",
        "Blocked.",
        "--output",
        "prUrl=\"none\"",
    ])
    .ok();
    env.fleet(&["amend", "exporter", "--text", "Go on."]).ok();
    assert_eq!(phase(&env), "Ended");
    let store = FileStore::open(&env.data).expect("store");
    let broker = StandIn(RefCell::new(Observation::Known(Readiness::Ready)));
    assert!(broker.lets(&store, &uid).unwrap_err().contains("ended"));
    inside(&env, "exporter", &uid, &ASK)
        .ok()
        .stdout_has("exporter-github-2");
}

#[test]
fn the_same_ask_many_times_at_once_makes_one_grant() {
    let env = Env::new("grant-race");
    let uid = briefed(&env, "exporter");
    let running: Vec<_> = (0..8)
        .map(|_| {
            let mut cmd = env.command(&ASK);
            cmd.env("FLEET_TASK", "exporter")
                .env("FLEET_TASK_UID", &uid);
            cmd.spawn().expect("fleet inside a Task")
        })
        .collect();
    for child in running {
        support::wait(child).ok().stdout_has(GRANT);
    }
    let listed = env.fleet(&["grant", "list", "--json"]).ok().json();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed:#}");
}

#[test]
fn a_free_name_makes_no_second_grant_for_a_request_that_is_still_open() {
    let env = Env::new("grant-free-name");
    let uid = asked(&env);
    let mut other = ASK;
    other[7] = "Read the build log.";
    let second = "exporter-github-2";
    inside(&env, "exporter", &uid, &other)
        .ok()
        .stdout_has(second);
    env.fleet(&["delete", "grant", GRANT]).ok();
    env.fleet(&["get", "grant", GRANT]).code(3);

    inside(&env, "exporter", &uid, &other)
        .ok()
        .stdout_has(second);
    let listed = env.fleet(&["grant", "list", "--json"]).ok().json();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed:#}");
}

#[test]
fn a_request_past_its_end_date_asks_nothing_of_a_person_before_the_next_sweep() {
    let env = Env::new("grant-expired");
    let uid = briefed(&env, "exporter");
    let store = FileStore::open(&env.data).expect("store");
    let now = SystemClock.now();
    let until = |reason: &str, until: u64| AccessRequest {
        task: TaskRef {
            name: "exporter".into(),
            uid: uid.clone(),
            generation: 0,
        },
        service: "github".into(),
        scope: "acme/shop".into(),
        reason: reason.into(),
        until: Some(until),
    };
    ask_grant(&store, &At(now - 2000), until("Over.", now - 1000)).expect("asked");
    assert_eq!(attention(&env), Vec::<Value>::new());
    env.fleet(&["grant", "allow", GRANT])
        .code(1)
        .stderr_has("end date passed");
    ask_grant(&store, &SystemClock, until("Open.", now + 3_600_000)).expect("asked");
    assert_eq!(attention(&env).len(), 1);
}

fn only_other_receipts_from(env: &Env, first: u64) {
    let path = env.object_path("Task", "exporter");
    let text = std::fs::read(&path).expect("the Task");
    let mut task: Value = serde_json::from_slice(&text).expect("json");
    task["status"]["inbox"] = json!([]);
    task["status"]["deliveries"]["receipts"] = (0..100)
        .map(|n| json!({"key": format!("later-{n}"), "from": "cli/a", "at": first + n}))
        .collect();
    std::fs::write(&path, task.to_string()).expect("the Task");
}

#[test]
fn a_task_with_many_deliveries_is_told_that_its_wait_is_over() {
    let env = Env::new("grant-long-task");
    asked(&env);
    env.fleet(&["grant", "allow", GRANT]).ok();
    let answered = grant(&env)["spec"]["decision"]["at"]
        .as_u64()
        .expect("a time");
    let store = FileStore::open(&env.data).expect("store");
    let broker = StandIn(RefCell::new(Observation::Known(Readiness::BrokerDown)));
    let waits_since = answered + 1000;
    sweep_at(&env, &store, &broker, &At(waits_since));
    let waits = grant(&env)["status"]["conditions"].to_string();
    assert!(waits.contains("`fleet up` starts it"), "{waits}");
    only_other_receipts_from(&env, waits_since + 1);
    broker.says(Observation::Known(Readiness::Ready));
    sweep_at(&env, &store, &broker, &At(waits_since + 200));
    let ready = |key: &String| *key == waits_since.to_string();
    assert_eq!(
        told(&env, "exporter").iter().filter(|k| ready(k)).count(),
        1
    );
}

#[test]
fn an_answer_that_left_the_receipts_is_not_sent_again() {
    let env = Env::new("grant-old-answer");
    asked(&env);
    env.fleet(&["grant", "allow", GRANT]).ok();
    assert_eq!(told(&env, "exporter"), ["allowed"]);
    let answered = grant(&env)["spec"]["decision"]["at"]
        .as_u64()
        .expect("a time");
    only_other_receipts_from(&env, answered + 1);
    env.fleet(&["grant", "allow", GRANT]).ok();
    assert_eq!(told(&env, "exporter"), Vec::<String>::new());

    only_other_receipts_from(&env, answered - 50);
    env.fleet(&["grant", "allow", GRANT]).ok();
    assert_eq!(told(&env, "exporter"), ["allowed"]);
}
