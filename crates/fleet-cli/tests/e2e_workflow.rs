mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fleet_api::result::{Outcome, TaskResult};
use fleet_api::{Clock, Object, Observation, Store};
use fleet_manager::{Manager, RunOptions};
use fleet_runtime::{FakeHost, FakeRuntime, FileSignals};
use fleet_store::FileStore;
use serde_json::{Value, json};
use support::Env;

const TEST_CLOCK_BEHIND_HOST: u64 = 86_400_000;
const MINUTE: u64 = 60_000;

#[derive(Debug)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct World {
    env: Env,
    clock: Arc<TestClock>,
    store: FileStore,
    runtime: FakeRuntime,
}

impl World {
    fn new(name: &str) -> World {
        let env = Env::new(name);
        let clock = Arc::new(TestClock(AtomicU64::new(
            support::now_ms() - TEST_CLOCK_BEHIND_HOST,
        )));
        let store = FileStore::open_with_clock(&env.data, clock.clone()).expect("store");
        let runtime = FakeRuntime::new(FakeHost::open(&env.fake).expect("fake host"));
        World {
            env,
            clock,
            store,
            runtime,
        }
    }

    fn reconcile(&self) {
        self.clock.0.fetch_add(MINUTE, Ordering::SeqCst);
        let signals = FileSignals::open(self.env.data.join("signals")).expect("signals");
        let manager = Manager {
            plugins: None,
            store: &self.store,
            runtime: &self.runtime,
            clock: self.clock.as_ref(),
            holder: "workflow-test".into(),
            forge: None,
            signals: Some(&signals),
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

    fn workflow(&self, name: &str) -> Option<Value> {
        match self.store.get("Workflow", name) {
            Observation::Known(o) => o.map(|o| serde_json::to_value(o).unwrap()),
            other => panic!("Workflow/{name}: {other:?}"),
        }
    }

    fn status(&self, name: &str) -> Value {
        self.workflow(name)
            .unwrap_or_else(|| panic!("Workflow/{name} is gone"))["status"]
            .clone()
    }

    fn all_tasks_of(&self, workflow: &str) -> Vec<Object> {
        let Observation::Known(tasks) = self.store.list("Task") else {
            panic!("list Task");
        };
        tasks
            .into_iter()
            .filter(|t| {
                t.metadata
                    .labels
                    .get("workflow.fleet.dev/name")
                    .map(String::as_str)
                    == Some(workflow)
            })
            .collect()
    }

    fn task_names(&self, workflow: &str) -> Vec<String> {
        self.all_tasks_of(workflow)
            .into_iter()
            .filter(|t| !t.is_deleting())
            .map(|t| t.metadata.name)
            .collect()
    }

    fn task(&self, name: &str) -> Value {
        match self.store.get("Task", name) {
            Observation::Known(Some(o)) => serde_json::to_value(o).unwrap(),
            other => panic!("Task/{name}: {other:?}"),
        }
    }

    fn finish(&self, task: &str, outcome: Outcome, summary: &str) {
        let result = TaskResult {
            outcome,
            generation: 1,
            summary: summary.to_string(),
            artifacts: Vec::new(),
            outputs: [(
                "prUrl".to_string(),
                json!(format!("https://example.test/{task}")),
            )]
            .into_iter()
            .collect(),
        };
        fleet_manager::record_result(&self.store, task, result, Default::default())
            .expect("result recorded");
    }

    fn host(&self) -> FakeHost {
        FakeHost::open(&self.env.fake).expect("fake host")
    }

    fn agents_rest(&self) {
        self.host()
            .update(|s| s.sessions.values_mut().for_each(|x| x.at_rest = true))
            .expect("agents at rest");
    }

    fn texts_of(&self, task: &str) -> Vec<String> {
        let uid = self.task(task)["metadata"]["uid"]
            .as_str()
            .expect("uid")
            .to_string();
        self.host()
            .session(&format!("{task}.{uid}"))
            .expect("fake host")
            .expect("a session")
            .texts
    }
}

fn node(id: &str, needs: &[&str]) -> Value {
    json!({"id": id, "needs": needs, "spec": {"brief": format!("Do step {id}.")}})
}

fn workflow(nodes: Vec<Value>) -> Value {
    json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Workflow",
        "metadata": {"name": "ship"},
        "spec": {
            "template": {
                "metadata": {"labels": {"team": "release"}},
                "spec": {
                    "harness": "claude-code",
                    "host": "local",
                    "brief": "Unused: every node names its own brief.",
                    "workspace": [],
                    "dispatch": true,
                    "outputs": {"prUrl": {"type": "string"}}
                }
            },
            "nodes": nodes
        }
    })
}

fn diamond() -> Value {
    workflow(vec![node("a", &[]), node("b", &[]), node("c", &["a", "b"])])
}

fn node_phase(status: &Value, id: &str) -> Value {
    status["nodes"][id]["phase"].clone()
}

#[test]
fn a_node_starts_once_its_needs_ship_and_reads_what_they_left() {
    let w = World::new("workflow-diamond");
    w.apply(diamond());
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b"]);
    let st = w.status("ship");
    assert_eq!(st["phase"], "Running", "{st:#}");
    assert_eq!(node_phase(&st, "c"), "Waiting", "{st:#}");

    let a = w.task("ship-a");
    assert_eq!(a["spec"]["brief"], "Do step a.");
    assert_eq!(a["metadata"]["labels"]["team"], "release");
    let uid = w.workflow("ship").unwrap()["metadata"]["uid"].clone();
    assert_eq!(a["metadata"]["labels"]["workflow.fleet.dev/uid"], uid);

    w.finish("ship-a", Outcome::Shipped, "a is done");
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b"], "c waits for b");
    w.finish("ship-b", Outcome::Shipped, "b is done");
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b", "ship-c"]);

    let brief = w.task("ship-c")["spec"]["brief"]
        .as_str()
        .expect("a brief")
        .to_string();
    assert!(brief.starts_with("Do step c."), "{brief}");
    for needed in ["a", "b"] {
        for fact in [
            format!("ship-{needed}"),
            "shipped".to_string(),
            format!("{needed} is done"),
            format!("https://example.test/ship-{needed}"),
        ] {
            assert!(
                brief
                    .lines()
                    .any(|l| l.starts_with(&format!("> [{needed}] ")) && l.contains(&fact)),
                "{fact} is quoted as data in:\n{brief}"
            );
        }
    }

    w.finish("ship-c", Outcome::Shipped, "c is done");
    w.reconcile();
    let st = w.status("ship");
    assert_eq!(st["phase"], "Succeeded", "{st:#}");
    for id in ["a", "b", "c"] {
        assert_eq!(node_phase(&st, id), "Succeeded", "{st:#}");
        assert_eq!(st["nodes"][id]["outcome"], "shipped", "{st:#}");
        assert_eq!(st["nodes"][id]["task"], format!("ship-{id}"), "{st:#}");
    }
}

#[test]
fn a_failed_need_skips_its_node_and_fails_the_workflow() {
    let w = World::new("workflow-skip");
    w.apply(diamond());
    w.reconcile();
    w.finish("ship-a", Outcome::Failed, "a broke");
    w.finish("ship-b", Outcome::Shipped, "b is done");
    w.reconcile();
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b"], "no Task for c");
    let st = w.status("ship");
    assert_eq!(node_phase(&st, "a"), "Failed", "{st:#}");
    assert_eq!(node_phase(&st, "b"), "Succeeded", "{st:#}");
    assert_eq!(node_phase(&st, "c"), "Skipped", "{st:#}");
    assert_eq!(st["phase"], "Failed", "{st:#}");
}

#[test]
fn a_node_task_with_a_result_refuses_an_amendment_so_its_first_result_settles_the_node() {
    let w = World::new("workflow-first-result");
    w.apply(diamond());
    w.reconcile();
    let retry = fleet_manager::AmendRequest {
        text: "Try again.".into(),
        ..Default::default()
    };
    let person = fleet_api::inbox::Sender::Person("person".into());
    fleet_manager::amend(&w.store, w.clock.as_ref(), "ship-b", &person, &retry)
        .expect("a node Task with no result yet takes an amendment");

    w.finish("ship-a", Outcome::Failed, "a broke");
    let refused = fleet_manager::amend(&w.store, w.clock.as_ref(), "ship-a", &person, &retry);
    assert!(
        matches!(&refused, Err(fleet_api::StoreError::Forbidden(why)) if why.contains("Workflow")),
        "{refused:?}"
    );
    let a = w.task("ship-a");
    let mut later = a["status"].clone();
    later["result"]["generation"] = json!(2);
    later["result"]["outcome"] = json!("shipped");
    let replaced = w.store.update_status(
        "Task",
        "ship-a",
        later,
        a["metadata"]["resourceVersion"]
            .as_u64()
            .expect("a version"),
        fleet_api::FieldManager::Worker,
        None,
    );
    assert!(
        matches!(&replaced, Err(fleet_api::StoreError::Forbidden(why)) if why.contains("Workflow")),
        "no path replaces a node Task's first result: {replaced:?}"
    );
    w.reconcile();
    let st = w.status("ship");
    assert_eq!(node_phase(&st, "a"), "Failed", "{st:#}");
    assert_eq!(st["nodes"]["a"]["summary"], "a broke", "{st:#}");
}

#[test]
fn an_always_node_runs_once_its_needs_settle_whatever_they_did() {
    let w = World::new("workflow-always");
    let mut always = node("c", &["a", "b"]);
    always["when"] = json!("always");
    w.apply(workflow(vec![node("a", &[]), node("b", &[]), always]));
    w.reconcile();
    w.finish("ship-a", Outcome::Failed, "a broke");
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b"], "b still runs");
    w.finish("ship-b", Outcome::Shipped, "b is done");
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b", "ship-c"]);
    let brief = w.task("ship-c")["spec"]["brief"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        brief.lines().any(|l| l == "> [a] outcome: \"failed\""),
        "{brief}"
    );
    w.finish("ship-c", Outcome::Shipped, "cleaned up");
    w.reconcile();
    assert_eq!(w.status("ship")["phase"], "Failed", "a still failed");
}

#[test]
fn a_task_subscribed_to_workflow_phases_hears_running_and_succeeded() {
    let w = World::new("workflow-events");
    w.apply(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Board",
        "metadata": {"name": "fleet"},
        "spec": {}
    }));
    let mut watcher = support::task("watcher", true);
    watcher["spec"]["subscriptions"] =
        json!([{"board": "fleet", "filter": {"type": "fleet.workflow.phase"}}]);
    w.apply(watcher);
    w.reconcile();
    let notices = |w: &World| {
        w.texts_of("watcher")
            .into_iter()
            .filter(|t| t.contains("fleet event list --board fleet"))
            .count()
    };
    assert_eq!(notices(&w), 0);

    w.apply(workflow(vec![node("a", &[])]));
    w.reconcile();
    assert_eq!(notices(&w), 1, "told it runs");
    w.finish("ship-a", Outcome::Shipped, "a is done");
    w.reconcile();
    assert_eq!(notices(&w), 2, "told it succeeded");

    let fleet_api::event::Page::Events(events) = w
        .store
        .read_events("fleet", 0, 1000)
        .expect("the fleet board")
    else {
        panic!("expired");
    };
    let phases: Vec<Value> = events
        .iter()
        .filter(|e| e.event_type == "fleet.workflow.phase")
        .map(|e| e.data["to"].clone())
        .collect();
    assert_eq!(phases, [json!("Running"), json!("Succeeded")]);
    assert!(
        events
            .iter()
            .any(|e| e.event_type == "fleet.workflow.node" && e.data["node"] == "a"),
        "node events too"
    );
}

#[test]
fn deleting_a_workflow_retires_its_tasks_before_it_goes() {
    let w = World::new("workflow-delete");
    w.apply(diamond());
    w.reconcile();
    assert_eq!(w.task_names("ship").len(), 2);
    fleet_manager::delete(&w.store, "Workflow", "ship").expect("deleted");
    w.reconcile();
    let tasks = w.all_tasks_of("ship");
    assert_eq!(tasks.len(), 2, "still releasing");
    assert!(tasks.iter().all(Object::is_deleting), "{tasks:#?}");
    assert!(
        w.workflow("ship").is_some(),
        "held until its Tasks are gone"
    );

    w.agents_rest();
    for _ in 0..30 {
        if w.workflow("ship").is_none() {
            break;
        }
        w.reconcile();
    }
    assert!(w.all_tasks_of("ship").is_empty());
    assert!(w.workflow("ship").is_none(), "gone once its Tasks are");
    for task in &tasks {
        let archived = w.env.archived(&task.metadata.uid);
        assert_eq!(
            archived["task"]["metadata"]["name"],
            task.metadata.name.as_str()
        );
    }
}

#[test]
fn a_workflow_deleted_before_its_first_reconcile_goes() {
    let w = World::new("workflow-delete-unreconciled");
    w.apply(diamond());
    assert!(w.status("ship").is_null(), "not reconciled yet");
    fleet_manager::delete(&w.store, "Workflow", "ship").expect("deleted");
    for _ in 0..3 {
        w.reconcile();
    }
    assert!(w.all_tasks_of("ship").is_empty());
    assert!(w.workflow("ship").is_none(), "gone with no Task to retire");
}

#[test]
fn applying_the_same_workflow_again_changes_nothing() {
    let w = World::new("workflow-again");
    w.apply(diamond());
    w.reconcile();
    w.apply(diamond());
    w.reconcile();
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b"]);
    let obj = w.workflow("ship").unwrap();
    assert_eq!(obj["metadata"]["generation"], 1);
    assert_eq!(obj["status"]["effects"]["create/a"]["attempts"], 1);
}

#[test]
fn parallelism_one_runs_ready_nodes_one_after_the_other() {
    let w = World::new("workflow-parallelism");
    let mut doc = workflow(vec![node("a", &[]), node("b", &[])]);
    doc["spec"]["parallelism"] = json!(1);
    w.apply(doc);
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a"]);
    assert_eq!(node_phase(&w.status("ship"), "b"), "Waiting");
    w.finish("ship-a", Outcome::Shipped, "a is done");
    w.reconcile();
    assert_eq!(w.task_names("ship"), ["ship-a", "ship-b"]);
}

fn named(mut doc: Value, name: &str) -> Value {
    doc["metadata"]["name"] = json!(name);
    doc
}

#[test]
fn apply_refuses_a_graph_that_cannot_run_and_names_the_node() {
    let env = Env::new("workflow-refusals");
    let refused = |doc: Value, needles: &[&str]| {
        let run = env.apply(doc);
        run.code(1);
        for needle in needles {
            run.stderr_has(needle);
        }
    };
    refused(
        workflow(vec![node("a", &[]), node("a", &[])]),
        &["duplicate", "\"a\""],
    );
    refused(
        workflow(vec![node("a", &["ghost"])]),
        &["unknown", "\"ghost\""],
    );
    refused(
        workflow(vec![
            node("a", &["c"]),
            node("b", &["a"]),
            node("c", &["b"]),
        ]),
        &["cycle", "\"a\""],
    );
    let many: Vec<Value> = (0..101).map(|i| node(&format!("n{i}"), &[])).collect();
    refused(workflow(many), &["100"]);
    refused(
        workflow(vec![node("Not_A_Label", &[])]),
        &["\"Not_A_Label\""],
    );
    let long_node = "n".repeat(63);
    refused(
        named(workflow(vec![node(&long_node, &[])]), &"w".repeat(190)),
        &[&format!("{long_node:?}"), "Task's name"],
    );
    let mut idle = diamond();
    idle["spec"]["parallelism"] = json!(0);
    refused(idle, &["spec.parallelism"]);
    let mut labelled = diamond();
    labelled["spec"]["template"]["metadata"]["labels"]["workflow.fleet.dev/uid"] = json!("x");
    refused(labelled, &["set only by a controller"]);
    let mut amended = diamond();
    amended["spec"]["nodes"][0]["spec"]["amendments"] =
        json!([{"text": "and the docs", "from": "cli/me", "at": 1, "generation": 2}]);
    refused(amended, &["amendments"]);
    let mut silent = diamond();
    silent["spec"]["template"]["spec"]
        .as_object_mut()
        .expect("a template spec")
        .remove("brief");
    silent["spec"]["nodes"][2]["spec"] = json!({});
    refused(silent, &["\"c\"", "brief"]);
    let mut blank = diamond();
    blank["spec"]["nodes"][2]["spec"]["brief"] = json!("");
    refused(blank, &["\"c\"", "brief"]);
    let mut forged = support::task("forged", false);
    forged["metadata"]["labels"]["workflow.fleet.dev/name"] = json!("ship");
    env.apply(forged)
        .code(1)
        .stderr_has("workflow.fleet.dev/name");

    env.apply(named(diamond(), &"w".repeat(200))).ok();
    env.apply(diamond()).ok();
    let mut changed = diamond();
    changed["spec"]["nodes"][0]["spec"]["brief"] = json!("Do something else.");
    refused(changed, &["immutable"]);
}

#[test]
fn fleet_status_prints_each_node_with_its_needs_phase_task_and_outcome() {
    let mut env = Env::new("workflow-status");
    env.set_var("USER", "tester");
    env.fleet(&["init"]).ok();
    env.apply(diamond()).ok();
    env.reconcile().ok();
    env.fleet(&[
        "result",
        "ship-a",
        "--generation",
        "1",
        "--outcome",
        "shipped",
        "--output",
        "prUrl=\"https://example.test/ship-a\"",
    ])
    .ok();
    env.reconcile().ok();
    let run = env.fleet(&["status", "workflow", "ship"]);
    run.ok();
    let line = |id: &str| {
        run.stdout
            .lines()
            .find(|l| l.split_whitespace().next() == Some(id))
            .unwrap_or_else(|| panic!("no line for node {id} in:\n{}", run.stdout))
            .to_string()
    };
    let a = line("a");
    for want in ["Succeeded", "ship-a", "shipped"] {
        assert!(a.contains(want), "{want} in {a:?}");
    }
    let b = line("b");
    for want in ["Running", "ship-b"] {
        assert!(b.contains(want), "{want} in {b:?}");
    }
    let c = line("c");
    for want in ["a,b", "Waiting"] {
        assert!(c.contains(want), "{want} in {c:?}");
    }
}

#[test]
fn a_task_of_the_same_name_that_the_workflow_did_not_make_fails_the_node() {
    let w = World::new("workflow-taken-name");
    w.apply(support::task("ship-a", false));
    w.apply(diamond());
    for _ in 0..4 {
        w.reconcile();
    }
    w.finish("ship-b", Outcome::Shipped, "b is done");
    w.reconcile();
    let st = w.status("ship");
    assert_eq!(node_phase(&st, "a"), "Failed", "{st:#}");
    let reason = st["nodes"]["a"]["reason"].as_str().unwrap_or_default();
    assert!(
        reason.starts_with("CreateFailed") && reason.contains("Task/ship-a"),
        "{st:#}"
    );
    assert_eq!(st["effects"]["create/a"]["refusals"], 2, "{st:#}");
    assert_eq!(node_phase(&st, "c"), "Skipped", "{st:#}");
    let person = w.task("ship-a");
    assert!(
        person["metadata"]["labels"]
            .get("workflow.fleet.dev/uid")
            .is_none(),
        "the person's Task is not taken: {person:#}"
    );
}

#[test]
fn a_node_task_a_person_deletes_fails_the_node_and_skips_its_dependents() {
    let w = World::new("workflow-task-deleted");
    w.apply(diamond());
    w.reconcile();
    w.finish("ship-b", Outcome::Shipped, "b is done");
    fleet_manager::delete(&w.store, "Task", "ship-a").expect("deleted");
    w.agents_rest();
    for _ in 0..30 {
        if w.all_tasks_of("ship").len() == 1 {
            break;
        }
        w.reconcile();
    }
    w.reconcile();
    let st = w.status("ship");
    assert_eq!(node_phase(&st, "a"), "Failed", "{st:#}");
    assert_eq!(st["nodes"]["a"]["reason"], "TaskGone", "{st:#}");
    assert_eq!(node_phase(&st, "c"), "Skipped", "{st:#}");
    assert_eq!(st["phase"], "Failed", "{st:#}");
    assert_eq!(
        w.task_names("ship"),
        ["ship-b"],
        "no Task for a again, none for c"
    );
}
