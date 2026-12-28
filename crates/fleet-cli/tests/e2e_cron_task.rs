mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fleet_api::{Clock, FieldManager, Observation, Store};
use fleet_manager::{Manager, RunOptions};
use fleet_runtime::{FakeHost, FakeRuntime};
use fleet_store::FileStore;
use serde_json::{Value, json};
use support::Env;

const MONDAY_3AM: u64 = 1_794_798_000_000;
const MINUTE: u64 = 60_000;
const DAY: u64 = 86_400_000;

#[derive(Debug)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct World {
    _env: Env,
    clock: Arc<TestClock>,
    store: FileStore,
    runtime: FakeRuntime,
}

impl World {
    fn new(name: &str, at: u64) -> World {
        let env = Env::new(name);
        let clock = Arc::new(TestClock(AtomicU64::new(at)));
        let store = FileStore::open_with_clock(&env.data, clock.clone()).expect("store");
        let runtime = FakeRuntime::new(FakeHost::open(&env.fake).expect("fake host"));
        World {
            _env: env,
            clock,
            store,
            runtime,
        }
    }

    fn at(&self, t: u64) {
        self.clock.0.store(t, Ordering::SeqCst);
    }

    fn reconcile(&self) {
        let manager = Manager {
            plugins: None,
            store: &self.store,
            runtime: &self.runtime,
            clock: self.clock.as_ref(),
            holder: "cron-task-test".into(),
            forge: None,
            signals: None,
            agent_telemetry: None,
            broker: None,
            change_request_defaults: Default::default(),
            forge_defaults: Default::default(),
            gateway: None,
        };
        let report = manager
            .run(RunOptions {
                max_passes: 20,
                lease_ttl: 30_000,
            })
            .expect("a run");
        assert!(report.errors.is_empty(), "{:#?}", report.errors);
    }

    fn apply(&self, doc: Value) {
        let obj = serde_json::from_value(doc).expect("an object");
        fleet_manager::apply(
            &self.store,
            obj,
            &Default::default(),
            false,
            Default::default(),
        )
        .expect("applied");
    }

    fn cron_task(&self, name: &str) -> Value {
        match self.store.get("CronTask", name) {
            Observation::Known(Some(o)) => serde_json::to_value(o).unwrap(),
            other => panic!("CronTask/{name}: {other:?}"),
        }
    }

    fn tasks_of(&self, name: &str) -> Vec<Value> {
        let Observation::Known(tasks) = self.store.list("Task") else {
            panic!("list Task");
        };
        tasks
            .into_iter()
            .filter(|t| {
                t.metadata
                    .labels
                    .get("crontask.fleet.dev/name")
                    .map(String::as_str)
                    == Some(name)
                    && !t.is_deleting()
            })
            .map(|t| serde_json::to_value(t).unwrap())
            .collect()
    }

    fn agents_rest(&self) {
        FakeHost::open(&self._env.fake)
            .expect("fake host")
            .update(|s| s.sessions.values_mut().for_each(|x| x.at_rest = true))
            .expect("agents at rest");
    }

    fn until_released(&self, from: u64) {
        for step in 1..=60 {
            if names_of_all(self) == ["nightly-29914740"] {
                return;
            }
            self.at(from + step * 2 * MINUTE);
            self.reconcile();
        }
    }

    fn crash_before_create(&self, at: u64) {
        self.crash_with(at, 1, 0, None);
    }

    fn crash_with(&self, at: u64, attempts: u32, unknowns: u32, receipt: Option<Value>) {
        let lease = self
            .store
            .acquire_lease("test-crash", 30_000)
            .expect("lease");
        let Observation::Known(Some(obj)) = self.store.get("CronTask", "nightly") else {
            panic!("CronTask/nightly");
        };
        let minutes = at / MINUTE;
        let mut status = obj.status.clone();
        status["effects"][format!("create/{minutes}")] = json!({
            "intent": {"action": "create", "at": at, "generation": obj.metadata.generation},
            "attempts": attempts,
            "unknowns": unknowns,
            "task": format!("nightly-{minutes}"),
            "scheduled": at,
        });
        if let Some(receipt) = receipt {
            status["effects"][format!("create/{minutes}")]["receipt"] = receipt;
        }
        status["lastConsidered"] = json!(at);
        status["notBefore"] = json!(at);
        self.store
            .update_status(
                "CronTask",
                "nightly",
                status,
                obj.metadata.resource_version,
                FieldManager::CronTaskController,
                Some(&lease),
            )
            .expect("intent written");
        self.store.release_lease(&lease).expect("release");
    }

    fn conclude(&self, task: &str) {
        let lease = self
            .store
            .acquire_lease("test-conclude", 30_000)
            .expect("lease");
        let Observation::Known(Some(obj)) = self.store.get("Task", task) else {
            panic!("Task/{task}");
        };
        let mut status = obj.status.clone();
        status["phase"] = json!("Concluded");
        self.store
            .update_status(
                "Task",
                task,
                status,
                obj.metadata.resource_version,
                FieldManager::TaskController,
                Some(&lease),
            )
            .expect("concluded");
        self.store.release_lease(&lease).expect("release");
    }
}

fn nightly(extra: Value) -> Value {
    let mut doc = json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "CronTask",
        "metadata": {"name": "nightly"},
        "spec": {
            "schedule": "0 3 * * *",
            "template": {
                "metadata": {"labels": {"team": "review"}},
                "spec": {
                    "harness": "claude-code",
                    "host": "local",
                    "brief": "Review what landed today.",
                    "workspace": [],
                    "dispatch": true
                }
            }
        }
    });
    if let Value::Object(fields) = extra {
        for (k, v) in fields {
            doc["spec"][k] = v;
        }
    }
    doc
}

fn names(tasks: &[Value]) -> Vec<String> {
    tasks
        .iter()
        .map(|t| t["metadata"]["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_cron_task_creates_one_task_per_scheduled_time() {
    let w = World::new("cron-once", MONDAY_3AM - 10 * MINUTE);
    w.apply(nightly(json!({})));
    w.reconcile();
    assert!(w.tasks_of("nightly").is_empty(), "before its time");
    let st = &w.cron_task("nightly")["status"];
    assert_eq!(st["nextScheduleTime"], MONDAY_3AM);
    assert_eq!(st["phase"], "Scheduled");

    w.at(MONDAY_3AM + 5_000);
    w.reconcile();
    w.reconcile();
    let tasks = w.tasks_of("nightly");
    assert_eq!(
        names(&tasks),
        ["nightly-29913300"],
        "one Task, however often it is asked"
    );
    let task = &tasks[0];
    assert_eq!(task["metadata"]["labels"]["team"], "review");
    let uid = w.cron_task("nightly")["metadata"]["uid"].clone();
    assert_eq!(task["metadata"]["labels"]["crontask.fleet.dev/uid"], uid);
    assert_eq!(task["spec"]["brief"], "Review what landed today.");
    let st = &w.cron_task("nightly")["status"];
    assert_eq!(st["lastScheduleTime"], MONDAY_3AM);
    assert_eq!(st["nextScheduleTime"], MONDAY_3AM + DAY);
    assert_eq!(st["active"], json!(["nightly-29913300"]));
    let record = &st["effects"]["create/29913300"];
    assert_eq!(record["intent"]["action"], "create");
    assert_eq!(record["receipt"]["outcome"]["known"]["type"], "created");
}

#[test]
fn forbid_skips_a_time_while_a_task_runs_and_allow_does_not() {
    let w = World::new("cron-forbid", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({})));
    w.at(MONDAY_3AM);
    w.reconcile();
    assert_eq!(w.tasks_of("nightly").len(), 1);
    w.at(MONDAY_3AM + DAY);
    w.reconcile();
    assert_eq!(w.tasks_of("nightly").len(), 1, "Forbid is the default");
    let st = w.cron_task("nightly")["status"].clone();
    support::assert_condition(&st, "Skipped", "True", "Forbidden");

    let a = World::new("cron-allow", MONDAY_3AM - MINUTE);
    a.apply(nightly(json!({"concurrencyPolicy": "Allow"})));
    a.at(MONDAY_3AM);
    a.reconcile();
    a.at(MONDAY_3AM + DAY);
    a.reconcile();
    assert_eq!(a.tasks_of("nightly").len(), 2);
}

#[test]
fn replace_retires_the_running_task_before_it_creates() {
    let w = World::new("cron-replace", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({"concurrencyPolicy": "Replace"})));
    w.at(MONDAY_3AM);
    w.reconcile();
    w.at(MONDAY_3AM + DAY);
    w.reconcile();
    w.agents_rest();
    w.until_released(MONDAY_3AM + DAY);
    assert_eq!(
        names(&w.tasks_of("nightly")),
        ["nightly-29914740"],
        "only the new Task is left running"
    );
}

#[test]
fn replace_waits_until_the_old_task_is_gone() {
    let w = World::new("cron-replace-wait", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({"concurrencyPolicy": "Replace"})));
    w.at(MONDAY_3AM);
    w.reconcile();
    for step in 0..5 {
        w.at(MONDAY_3AM + DAY + step * MINUTE);
        w.reconcile();
    }
    let Observation::Known(all) = w.store.list("Task") else {
        panic!("list Task");
    };
    let names: Vec<&str> = all.iter().map(|t| t.metadata.name.as_str()).collect();
    assert_eq!(
        names,
        ["nightly-29913300"],
        "no replacement while the old agent works"
    );
    assert!(all[0].is_deleting(), "the old Task is being released");
    let st = w.cron_task("nightly")["status"].clone();
    support::assert_condition(&st, "Skipped", "False", "Replacing");

    w.agents_rest();
    w.until_released(MONDAY_3AM + DAY + 10 * MINUTE);
    assert_eq!(names_of_all(&w), ["nightly-29914740"]);
}

fn names_of_all(w: &World) -> Vec<String> {
    let Observation::Known(all) = w.store.list("Task") else {
        panic!("list Task");
    };
    all.into_iter().map(|t| t.metadata.name).collect()
}

#[test]
fn a_recovered_create_counts_as_running_under_forbid() {
    let w = World::new("cron-crash-forbid", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({})));
    w.reconcile();
    w.crash_before_create(MONDAY_3AM);
    w.at(MONDAY_3AM + DAY + MINUTE);
    w.reconcile();
    assert_eq!(names(&w.tasks_of("nightly")), ["nightly-29913300"]);
}

#[test]
fn an_expired_pending_create_does_not_block_the_next_time() {
    let w = World::new("cron-crash-expired", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({"startingDeadlineSeconds": 600})));
    w.reconcile();
    w.crash_before_create(MONDAY_3AM);
    w.at(MONDAY_3AM + DAY + MINUTE);
    w.reconcile();
    assert_eq!(names(&w.tasks_of("nightly")), ["nightly-29914740"]);
}

#[test]
fn a_create_unknown_three_times_needs_attention_and_is_retried() {
    let w = World::new("cron-unknown", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({})));
    w.reconcile();
    w.crash_with(
        MONDAY_3AM,
        3,
        2,
        Some(json!({"action": "create", "at": MONDAY_3AM,
                    "outcome": {"unknown": {"why": "the store could not tell"}}})),
    );
    w.at(MONDAY_3AM + MINUTE);
    w.reconcile();
    let st = w.cron_task("nightly")["status"].clone();
    support::assert_condition(&st, "NeedsAttention", "True", "CreateUnknown");
    assert_eq!(
        names(&w.tasks_of("nightly")),
        ["nightly-29913300"],
        "retried"
    );
    w.at(MONDAY_3AM + 3 * MINUTE);
    w.reconcile();
    let st = w.cron_task("nightly")["status"].clone();
    support::assert_condition(&st, "NeedsAttention", "False", "Resolved");
}

#[test]
fn a_recovered_create_obeys_suspend_and_the_deadline() {
    let w = World::new("cron-crash-suspend", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({})));
    w.reconcile();
    w.crash_before_create(MONDAY_3AM);
    w.apply(nightly(json!({"suspend": true})));
    w.at(MONDAY_3AM + MINUTE);
    w.reconcile();
    assert!(w.tasks_of("nightly").is_empty(), "suspended");

    let d = World::new("cron-crash-deadline", MONDAY_3AM - MINUTE);
    d.apply(nightly(json!({"startingDeadlineSeconds": 600})));
    d.reconcile();
    d.crash_before_create(MONDAY_3AM);
    d.at(MONDAY_3AM + 30 * MINUTE);
    d.reconcile();
    assert!(d.tasks_of("nightly").is_empty(), "past its deadline");
    let st = d.cron_task("nightly")["status"].clone();
    support::assert_condition(&st, "Skipped", "True", "MissedDeadline");
}

#[test]
fn a_time_missed_past_its_deadline_is_skipped() {
    let w = World::new("cron-deadline", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({"startingDeadlineSeconds": 600})));
    w.reconcile();
    w.at(MONDAY_3AM + 30 * MINUTE);
    w.reconcile();
    assert!(w.tasks_of("nightly").is_empty());
    let st = w.cron_task("nightly")["status"].clone();
    support::assert_condition(&st, "Skipped", "True", "MissedDeadline");
    assert_eq!(st["nextScheduleTime"], MONDAY_3AM + DAY);
}

#[test]
fn a_suspended_cron_task_creates_nothing() {
    let w = World::new("cron-suspend", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({"suspend": true})));
    w.at(MONDAY_3AM + MINUTE);
    w.reconcile();
    assert!(w.tasks_of("nightly").is_empty());
    let st = w.cron_task("nightly")["status"].clone();
    assert_eq!(st["phase"], "Suspended");
}

#[test]
fn history_keeps_the_newest_concluded_tasks() {
    let w = World::new("cron-history", MONDAY_3AM - MINUTE);
    w.apply(nightly(
        json!({"historyLimit": 1, "concurrencyPolicy": "Allow"}),
    ));
    for day in 0..3 {
        w.at(MONDAY_3AM + day * DAY);
        w.reconcile();
        let newest = names(&w.tasks_of("nightly")).pop().unwrap();
        w.conclude(&newest);
    }
    w.at(MONDAY_3AM + 3 * DAY - MINUTE);
    w.reconcile();
    assert_eq!(names(&w.tasks_of("nightly")), ["nightly-29916180"]);
}

#[test]
fn a_task_history_retires_is_archived_and_read_back() {
    let w = World::new("cron-archive", MONDAY_3AM - MINUTE);
    w.apply(nightly(
        json!({"historyLimit": 1, "concurrencyPolicy": "Allow"}),
    ));
    for day in 0..3 {
        w.at(MONDAY_3AM + day * DAY);
        w.reconcile();
        let newest = names(&w.tasks_of("nightly")).pop().unwrap();
        w.conclude(&newest);
    }
    w.agents_rest();
    for step in 1..=6 {
        w.at(MONDAY_3AM + 3 * DAY - MINUTE + step * 2 * MINUTE);
        w.reconcile();
    }
    let archived = w._env.archived("nightly-29914740");
    assert_eq!(
        archived["task"]["metadata"]["labels"]["crontask.fleet.dev/name"], "nightly",
        "{archived:#}"
    );
    assert_eq!(archived["task"]["status"]["phase"], "Releasing");
}

#[test]
fn a_task_that_concludes_leaves_active_and_history_at_once() {
    let w = World::new("cron-conclude", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({"historyLimit": 3})));
    for day in 0..4 {
        if let Some(previous) = names(&w.tasks_of("nightly")).pop() {
            w.conclude(&previous);
        }
        w.at(MONDAY_3AM + day * DAY);
        w.reconcile();
    }
    w.at(MONDAY_3AM + 3 * DAY + 10 * MINUTE);
    w.reconcile();
    let newest = "nightly-29917620";
    let st = w.cron_task("nightly")["status"].clone();
    assert_eq!(st["active"], json!([newest]));
    assert_eq!(st["notBefore"], st["nextScheduleTime"]);
    w.conclude(newest);

    w.at(MONDAY_3AM + 3 * DAY + 60 * MINUTE);
    w.reconcile();
    let st = w.cron_task("nightly")["status"].clone();
    assert_eq!(st["active"], Value::Null, "{st:#}");
    assert_eq!(
        names(&w.tasks_of("nightly")),
        ["nightly-29914740", "nightly-29916180", newest]
    );
}

#[test]
fn a_task_deleted_before_it_dispatches_leaves_active_at_once() {
    let w = World::new("cron-deleted", MONDAY_3AM - MINUTE);
    let mut doc = nightly(json!({}));
    doc["spec"]["template"]["spec"]["dispatch"] = json!(false);
    w.apply(doc);
    w.at(MONDAY_3AM);
    w.reconcile();
    w.at(MONDAY_3AM + 10 * MINUTE);
    w.reconcile();
    let st = w.cron_task("nightly")["status"].clone();
    assert_eq!(st["active"], json!(["nightly-29913300"]));
    assert_eq!(st["notBefore"], st["nextScheduleTime"]);
    fleet_manager::delete(&w.store, "Task", "nightly-29913300").expect("deleted");

    w.at(MONDAY_3AM + 60 * MINUTE);
    w.reconcile();
    assert!(names_of_all(&w).is_empty(), "{:?}", names_of_all(&w));
    let st = w.cron_task("nightly")["status"].clone();
    assert_eq!(st["active"], Value::Null, "{st:#}");
}

#[test]
fn an_intent_without_a_receipt_adopts_the_task_and_never_makes_a_second() {
    let w = World::new("cron-crash", MONDAY_3AM - MINUTE);
    w.apply(nightly(json!({})));
    w.at(MONDAY_3AM);
    w.reconcile();
    let lease = w.store.acquire_lease("test-crash", 30_000).expect("lease");
    let Observation::Known(Some(obj)) = w.store.get("CronTask", "nightly") else {
        panic!("CronTask/nightly");
    };
    let mut status = obj.status.clone();
    status["effects"]["create/29913300"]
        .as_object_mut()
        .unwrap()
        .remove("receipt");
    status["notBefore"] = json!(MONDAY_3AM);
    w.store
        .update_status(
            "CronTask",
            "nightly",
            status,
            obj.metadata.resource_version,
            FieldManager::CronTaskController,
            Some(&lease),
        )
        .expect("receipt removed");
    w.store.release_lease(&lease).expect("release");

    w.at(MONDAY_3AM + MINUTE);
    w.reconcile();
    assert_eq!(w.tasks_of("nightly").len(), 1);
    let record = &w.cron_task("nightly")["status"]["effects"]["create/29913300"];
    assert_eq!(
        record["receipt"]["outcome"]["known"]["adopted"], true,
        "{record:#}"
    );
}

#[test]
fn the_cli_takes_shows_and_deletes_a_cron_task_and_refuses_a_bad_one() {
    let env = Env::new("cron-cli");
    env.apply(nightly(json!({}))).ok();
    assert_eq!(
        env.fleet(&["get", "crontask", "nightly"]).ok().json()["spec"]["schedule"],
        "0 3 * * *"
    );
    env.fleet(&["list", "crontasks"]).ok().stdout_has("nightly");

    env.apply(nightly(json!({"schedule": "0 3 * *"})))
        .code(1)
        .stderr_has("schedule");
    let mut bad = nightly(json!({}));
    bad["spec"]["template"]["spec"]["host"] = json!("");
    env.apply(bad).code(1).stderr_has("spec.template.spec");
    let mut amended = nightly(json!({}));
    amended["spec"]["template"]["spec"]["amendments"] =
        json!([{"text": "and the docs", "from": "cli/me", "at": 1, "generation": 2}]);
    env.apply(amended).code(1).stderr_has("amendments");
    let mut labelled = nightly(json!({}));
    labelled["spec"]["template"]["metadata"]["labels"]["crontask.fleet.dev/uid"] = json!("x");
    env.apply(labelled)
        .code(1)
        .stderr_has("set only by a controller");
    let mut task = support::task("forged", false);
    task["metadata"]["labels"]["crontask.fleet.dev/name"] = json!("nightly");
    env.apply(task).stderr_has("crontask.fleet.dev/name");

    env.fleet(&["delete", "crontask", "nightly"])
        .ok()
        .stdout_has("CronTask/nightly deleted");
    env.fleet(&["get", "crontask", "nightly"]).code(3);
}

#[test]
#[ignore = "run by a_cron_tasks_create_and_retire_are_spans with OTEL_* set"]
fn cron_task_effects_under_otel() {
    let telemetry = otel_env::init("fleet", "test", &[], otel_env::Logs::Off).expect("telemetry");
    {
        let w = World::new("cron-otel", MONDAY_3AM - MINUTE);
        w.apply(nightly(json!({"concurrencyPolicy": "Replace"})));
        w.at(MONDAY_3AM);
        w.reconcile();
        w.at(MONDAY_3AM + DAY);
        w.reconcile();
    }
    telemetry.shutdown();
}

#[test]
fn a_cron_tasks_create_and_retire_are_spans() {
    let collector = support::otlp::Collector::start();
    let mut child = std::process::Command::new(std::env::current_exe().expect("this test"));
    child.args(["cron_task_effects_under_otel", "--exact", "--ignored"]);
    for (key, _) in std::env::vars() {
        if key.starts_with("OTEL_") || key == "TRACEPARENT" {
            child.env_remove(key);
        }
    }
    let out = child
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", &collector.endpoint)
        .output()
        .expect("the child test");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let spans = collector.spans();
    for (kind, outcome) in [("create", "created"), ("retireScheduled", "deleted")] {
        let span = spans
            .iter()
            .find(|s| s.name == format!("effect {kind}"))
            .unwrap_or_else(|| {
                let names: std::collections::BTreeSet<_> =
                    spans.iter().map(|s| s.name.clone()).collect();
                panic!("no `effect {kind}` span in {names:#?}")
            });
        assert_eq!(span.attrs["fleet.effect"], kind, "{span:#?}");
        assert_eq!(span.attrs["fleet.outcome"], outcome, "{span:#?}");
        assert_eq!(span.attrs["fleet.kind"], "CronTask", "{span:#?}");
        assert_eq!(span.attrs["fleet.name"], "nightly", "{span:#?}");
        let parent = spans
            .iter()
            .find(|s| s.span_id == span.parent)
            .expect("the effect's reconcile");
        assert_eq!(parent.name, "reconcile CronTask", "{span:#?}");
    }
    let points = collector.points();
    for kind in ["create", "retireScheduled"] {
        assert!(
            points.iter().any(|p| p.metric == "fleet.effects"
                && p.attrs.get("fleet.effect").map(String::as_str) == Some(kind)),
            "{kind} in fleet.effects: {points:#?}"
        );
    }
}
