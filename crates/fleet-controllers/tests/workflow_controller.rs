use fleet_api::meta::Object;
use fleet_api::plan::{Action, Plan};
use fleet_controllers::{WorkflowController, WorkflowInput};
use serde_json::{Value, json};

const T: u64 = 1_794_798_000_000;

fn workflow(nodes: Value, extra: Value) -> Object {
    let mut obj = json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Workflow",
        "metadata": {"name": "ship", "uid": "w1", "generation": 1, "resourceVersion": 1,
                     "finalizers": ["fleet.dev/workflow-tasks"]},
        "spec": {
            "template": {
                "metadata": {"labels": {"team": "release"}},
                "spec": {"harness": "claude-code", "brief": "Template.", "workspace": []}
            },
            "nodes": nodes
        },
        "status": null
    });
    for (k, v) in extra.as_object().expect("an object") {
        obj["spec"][k] = v.clone();
    }
    serde_json::from_value(obj).expect("a Workflow")
}

fn diamond(c_when: &str) -> Object {
    workflow(
        json!([
            {"id": "a", "spec": {"brief": "Do a."}},
            {"id": "b", "spec": {"brief": "Do b."}},
            {"id": "c", "needs": ["a", "b"], "when": c_when, "spec": {"brief": "Do c."}}
        ]),
        json!({}),
    )
}

fn task(name: &str, result: Option<&str>) -> Object {
    let mut status = json!({"phase": "Briefed"});
    if let Some(outcome) = result {
        status["result"] = json!({
            "outcome": outcome, "generation": 1, "summary": format!("{name} says {outcome}"),
            "outputs": {"prUrl": format!("https://example.test/{name}")}
        });
    }
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": name, "uid": format!("u-{name}"), "generation": 1,
                     "labels": {"workflow.fleet.dev/name": "ship", "workflow.fleet.dev/uid": "w1"}},
        "spec": {"harness": "claude-code", "brief": "b", "workspace": []},
        "status": status
    }))
    .expect("a Task")
}

fn plan(obj: &Object, tasks: &[Object]) -> Plan {
    WorkflowController
        .reconcile(&WorkflowInput {
            object: obj,
            tasks: tasks.iter().collect(),
            now: T,
        })
        .expect("a plan")
}

fn created(plan: &Plan) -> Vec<String> {
    plan.creates
        .iter()
        .map(|c| c.object.metadata.name.clone())
        .collect()
}

fn after(obj: &Object, plan: &Plan) -> Object {
    let mut next = obj.clone();
    if let Some(status) = &plan.status {
        next.status = status.clone();
    }
    for create in &plan.creates {
        next.status["effects"][&create.key]["receipt"] = json!({
            "action": "create", "at": T,
            "outcome": {"known": {"type": "created",
                                  "uid": format!("u-{}", create.object.metadata.name),
                                  "adopted": false}}
        });
    }
    next.status["pendingEvents"] = json!([]);
    next
}

fn phase(obj: &Object, node: &str) -> Value {
    obj.status["nodes"][node]["phase"].clone()
}

fn started(obj: &Object) -> Object {
    let p = plan(obj, &[]);
    after(obj, &p)
}

#[test]
fn nodes_without_needs_start_together_and_the_rest_wait() {
    let obj = diamond("succeeded");
    let p = plan(&obj, &[]);
    assert_eq!(created(&p), ["ship-a", "ship-b"]);
    let a = &p.creates[0].object;
    assert_eq!(a.spec["brief"], "Do a.");
    assert_eq!(a.spec["harness"], "claude-code");
    assert_eq!(a.metadata.labels["team"], "release");
    assert_eq!(a.metadata.labels["workflow.fleet.dev/name"], "ship");
    assert_eq!(a.metadata.labels["workflow.fleet.dev/uid"], "w1");
    let st = p.status.clone().expect("a status");
    assert_eq!(st["phase"], "Running", "{st:#}");
    assert_eq!(st["nodes"]["a"]["phase"], "Running");
    assert_eq!(st["nodes"]["a"]["task"], "ship-a");
    assert_eq!(st["nodes"]["c"]["phase"], "Waiting");
    assert_eq!(st["effects"]["create/a"]["intent"]["action"], "create");
    let events: Vec<(&str, &str)> = st["pendingEvents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["type"].as_str().unwrap(), e["key"].as_str().unwrap()))
        .collect();
    assert!(
        events.contains(&("fleet.workflow.phase", "workflow/w1/phase/Running")),
        "{events:?}"
    );
    assert!(
        events.contains(&("fleet.workflow.node", "workflow/w1/node/a/Running")),
        "{events:?}"
    );
}

#[test]
fn a_node_waits_until_every_need_has_settled() {
    let obj = started(&diamond("succeeded"));
    let tasks = [task("ship-a", Some("shipped")), task("ship-b", None)];
    let p = plan(&obj, &tasks);
    assert!(p.creates.is_empty(), "{:?}", created(&p));
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "a"), "Succeeded");
    assert_eq!(obj.status["nodes"]["a"]["outcome"], "shipped");
    assert_eq!(obj.status["nodes"]["a"]["uid"], "u-ship-a");
    assert_eq!(phase(&obj, "b"), "Running");
    assert_eq!(phase(&obj, "c"), "Waiting");
    assert_eq!(obj.status["phase"], "Running");
}

#[test]
fn a_node_whose_needs_shipped_starts_with_what_they_left_quoted() {
    let obj = started(&diamond("succeeded"));
    let tasks = [
        task("ship-a", Some("shipped")),
        task("ship-b", Some("shipped")),
    ];
    let p = plan(&obj, &tasks);
    assert_eq!(created(&p), ["ship-c"]);
    let brief = p.creates[0].object.spec["brief"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(brief.starts_with("Do c.\n"), "{brief}");
    for line in [
        "> [a] task: \"ship-a\"",
        "> [a] outcome: \"shipped\"",
        "> [a] summary: \"ship-a says shipped\"",
        "> [a] outputs: {\"prUrl\":\"https://example.test/ship-a\"}",
        "> [b] outcome: \"shipped\"",
    ] {
        assert!(brief.lines().any(|l| l == line), "{line} in:\n{brief}");
    }
    let obj = after(&obj, &p);
    let tasks = [
        task("ship-a", Some("shipped")),
        task("ship-b", Some("shipped")),
        task("ship-c", Some("shipped")),
    ];
    let p = plan(&obj, &tasks);
    let obj = after(&obj, &p);
    assert_eq!(obj.status["phase"], "Succeeded");
    let events = p.status.unwrap()["pendingEvents"].clone();
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["key"] == "workflow/w1/phase/Succeeded"),
        "{events:#}"
    );
}

#[test]
fn a_failed_need_skips_its_node_and_fails_the_workflow() {
    let obj = started(&diamond("succeeded"));
    for outcome in ["failed", "stuck", "not-applicable"] {
        let tasks = [
            task("ship-a", Some(outcome)),
            task("ship-b", Some("shipped")),
        ];
        let p = plan(&obj, &tasks);
        assert!(p.creates.is_empty(), "{outcome}: {:?}", created(&p));
        let next = after(&obj, &p);
        assert_eq!(phase(&next, "a"), "Failed", "{outcome}");
        assert_eq!(phase(&next, "c"), "Skipped", "{outcome}");
        assert!(
            next.status["nodes"]["c"]["reason"]
                .as_str()
                .unwrap()
                .contains("\"a\""),
            "{:#}",
            next.status
        );
        assert_eq!(next.status["phase"], "Failed", "{outcome}");
    }
}

#[test]
fn a_skip_carries_down_the_graph_in_one_pass() {
    let obj = started(&workflow(
        json!([{"id": "a"}, {"id": "c", "needs": ["b"]}, {"id": "b", "needs": ["a"]}]),
        json!({}),
    ));
    let p = plan(&obj, &[task("ship-a", Some("failed"))]);
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "b"), "Skipped");
    assert_eq!(phase(&obj, "c"), "Skipped");
    assert_eq!(obj.status["phase"], "Failed");
}

#[test]
fn an_always_node_runs_once_its_needs_settle_whatever_they_did() {
    let obj = started(&diamond("always"));
    let p = plan(
        &obj,
        &[task("ship-a", Some("failed")), task("ship-b", None)],
    );
    assert!(p.creates.is_empty(), "b has not settled");
    let obj = after(&obj, &p);
    let p = plan(
        &obj,
        &[
            task("ship-a", Some("failed")),
            task("ship-b", Some("shipped")),
        ],
    );
    assert_eq!(created(&p), ["ship-c"]);
    let brief = p.creates[0].object.spec["brief"].as_str().unwrap();
    assert!(
        brief.lines().any(|l| l == "> [a] outcome: \"failed\""),
        "{brief}"
    );
}

#[test]
fn parallelism_caps_the_nodes_that_run_at_once() {
    let obj = workflow(
        json!([{"id": "a"}, {"id": "b"}, {"id": "c"}]),
        json!({"parallelism": 2}),
    );
    let p = plan(&obj, &[]);
    assert_eq!(created(&p), ["ship-a", "ship-b"]);
    let obj = after(&obj, &p);
    let p = plan(&obj, &[task("ship-a", None), task("ship-b", None)]);
    assert!(p.creates.is_empty());
    let obj = after(&obj, &p);
    let p = plan(
        &obj,
        &[task("ship-a", None), task("ship-b", Some("failed"))],
    );
    assert_eq!(created(&p), ["ship-c"], "a failure frees a place");
}

#[test]
fn an_intent_without_a_receipt_adopts_the_task_it_made() {
    let mut obj = diamond("succeeded");
    obj.status = json!({
        "phase": "Running",
        "observedGeneration": 1,
        "nodes": {"a": {"phase": "Running", "task": "ship-a"},
                  "b": {"phase": "Running", "task": "ship-b"},
                  "c": {"phase": "Waiting"}},
        "effects": {
            "create/a": {"intent": {"action": "create", "at": T, "generation": 1},
                         "attempts": 1, "task": "ship-a"},
            "create/b": {"intent": {"action": "create", "at": T, "generation": 1},
                         "attempts": 1, "task": "ship-b"}
        }
    });
    let p = plan(&obj, &[task("ship-a", None)]);
    assert_eq!(created(&p), ["ship-b"], "only the Task not found");
    let st = p.status.expect("a status");
    let a = &st["effects"]["create/a"];
    assert_eq!(a["receipt"]["outcome"]["known"]["adopted"], true, "{a:#}");
    assert_eq!(st["nodes"]["a"]["uid"], "u-ship-a");
    assert_eq!(st["effects"]["create/b"]["attempts"], 2);
}

#[test]
fn a_task_found_before_any_intent_is_adopted_too() {
    let p = plan(&diamond("succeeded"), &[task("ship-a", None)]);
    assert_eq!(created(&p), ["ship-b"]);
    let st = p.status.expect("a status");
    assert_eq!(st["nodes"]["a"]["phase"], "Running");
    assert_eq!(st["nodes"]["a"]["uid"], "u-ship-a");
}

#[test]
fn a_task_that_vanishes_before_its_result_fails_its_node() {
    let obj = started(&diamond("succeeded"));
    let obj = after(
        &obj,
        &plan(&obj, &[task("ship-a", None), task("ship-b", None)]),
    );
    let p = plan(&obj, &[task("ship-b", None)]);
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "a"), "Failed");
    assert_eq!(obj.status["nodes"]["a"]["reason"], "TaskGone");
    assert!(p.creates.is_empty(), "a node never starts twice");
}

#[test]
fn the_first_result_settles_a_node_for_good() {
    let obj = started(&diamond("succeeded"));
    let obj = after(
        &obj,
        &plan(
            &obj,
            &[task("ship-a", Some("shipped")), task("ship-b", None)],
        ),
    );
    let p = plan(
        &obj,
        &[task("ship-a", Some("failed")), task("ship-b", None)],
    );
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "a"), "Succeeded");
    assert_eq!(obj.status["nodes"]["a"]["outcome"], "shipped");
}

#[test]
fn a_create_refused_three_times_fails_its_node() {
    let mut obj = diamond("succeeded");
    obj.status = json!({
        "phase": "Running",
        "observedGeneration": 1,
        "nodes": {"a": {"phase": "Running", "task": "ship-a"},
                  "b": {"phase": "Running", "task": "ship-b"},
                  "c": {"phase": "Waiting"}},
        "effects": {
            "create/a": {"intent": {"action": "create", "at": T, "generation": 1},
                         "receipt": {"action": "create", "at": T, "outcome":
                            {"known": {"type": "failed", "why": "Task/ship-a exists"}}},
                         "attempts": 3, "refusals": 2, "task": "ship-a"}
        }
    });
    let p = plan(&obj, &[task("ship-b", None)]);
    assert!(!created(&p).contains(&"ship-a".to_string()));
    let st = p.status.expect("a status");
    assert_eq!(st["nodes"]["a"]["phase"], "Failed");
    assert!(
        st["nodes"]["a"]["reason"]
            .as_str()
            .unwrap()
            .contains("Task/ship-a exists"),
        "{st:#}"
    );
}

#[test]
fn a_deleted_workflow_retires_its_tasks_then_releases_its_finalizer() {
    let mut obj = started(&diamond("succeeded"));
    obj.metadata.deletion_timestamp = Some(T);
    let mut leaving = task("ship-b", None);
    leaving.metadata.deletion_timestamp = Some(T);
    let p = plan(&obj, &[task("ship-a", Some("shipped")), leaving.clone()]);
    assert!(p.creates.is_empty());
    let retired: Vec<(String, String)> = p
        .effects
        .iter()
        .map(|e| match &e.action {
            Action::RetireWorkflowTask { name, uid } => (name.clone(), uid.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(retired, [("ship-a".to_string(), "u-ship-a".to_string())]);
    assert_eq!(p.effects[0].key, "retire/u-ship-a");
    let st = p.status.expect("the intent first");
    assert_eq!(
        st["effects"]["retire/u-ship-a"]["intent"]["action"],
        "retireWorkflowTask"
    );
    assert_eq!(p.remove_finalizer, None, "a Task is still there");

    let p = plan(&obj, &[leaving]);
    assert!(p.effects.is_empty());
    assert_eq!(p.remove_finalizer, None);

    let p = plan(&obj, &[]);
    assert_eq!(
        p.remove_finalizer.as_deref(),
        Some("fleet.dev/workflow-tasks")
    );
}

#[test]
fn a_settled_workflow_is_not_due_and_a_running_one_is() {
    assert!(WorkflowController::due(&diamond("succeeded")));
    let obj = started(&diamond("succeeded"));
    assert!(WorkflowController::due(&obj));
    let tasks = [
        task("ship-a", Some("failed")),
        task("ship-b", Some("shipped")),
    ];
    let done = after(&obj, &plan(&obj, &tasks));
    assert_eq!(done.status["phase"], "Failed");
    assert!(!WorkflowController::due(&done));
    let mut owed = done.clone();
    owed.status["pendingEvents"] = json!([{"type": "fleet.workflow.phase", "data": {}}]);
    assert!(WorkflowController::due(&owed), "events still to publish");
    let mut deleting = done.clone();
    deleting.metadata.deletion_timestamp = Some(T);
    assert!(WorkflowController::due(&deleting));
    assert!(plan(&done, &tasks).status.is_none(), "nothing changes");
}

fn brief_of_c(p: &Plan) -> String {
    let c = p
        .creates
        .iter()
        .find(|c| c.object.metadata.name == "ship-c")
        .expect("ship-c is created");
    c.object.spec["brief"]
        .as_str()
        .expect("a brief")
        .to_string()
}

#[test]
fn a_need_amended_after_it_settled_is_quoted_as_it_settled() {
    let obj = started(&diamond("succeeded"));
    let obj = after(
        &obj,
        &plan(
            &obj,
            &[task("ship-a", Some("shipped")), task("ship-b", None)],
        ),
    );
    let mut amended = task("ship-a", Some("failed"));
    amended.status["result"]["generation"] = json!(2);
    amended.status["result"]["summary"] = json!("amended later");
    amended.status["result"]["outputs"] = json!({"prUrl": "https://example.test/other"});
    let p = plan(&obj, &[amended, task("ship-b", Some("shipped"))]);
    let brief = brief_of_c(&p);
    assert!(brief.contains("ship-a says shipped"), "{brief}");
    assert!(brief.contains("https://example.test/ship-a"), "{brief}");
    assert!(!brief.contains("amended later"), "{brief}");
    assert!(!brief.contains("https://example.test/other"), "{brief}");
}

#[test]
fn a_need_whose_task_is_gone_is_quoted_as_it_settled() {
    let obj = started(&diamond("succeeded"));
    let obj = after(
        &obj,
        &plan(
            &obj,
            &[task("ship-a", Some("shipped")), task("ship-b", None)],
        ),
    );
    let p = plan(&obj, &[task("ship-b", Some("shipped"))]);
    let brief = brief_of_c(&p);
    assert!(brief.contains("ship-a says shipped"), "{brief}");
    assert!(brief.contains("https://example.test/ship-a"), "{brief}");
}

fn answered(obj: &Object, plan: &Plan, outcome: Value) -> Object {
    let mut next = obj.clone();
    if let Some(status) = &plan.status {
        next.status = status.clone();
    }
    for create in &plan.creates {
        next.status["effects"][&create.key]["receipt"] =
            json!({"action": "create", "at": T, "outcome": outcome.clone()});
    }
    next.status["pendingEvents"] = json!([]);
    next
}

fn unknown() -> Value {
    json!({"unknown": {"why": "the store did not answer"}})
}

fn refused() -> Value {
    json!({"known": {"type": "failed", "why": "Task/ship-a exists"}})
}

fn single() -> Object {
    workflow(json!([{"id": "a"}]), json!({}))
}

fn attention(obj: &Object) -> Option<(Value, Value)> {
    obj.status["conditions"]
        .as_array()?
        .iter()
        .find(|c| c["type"] == "NeedsAttention")
        .map(|c| (c["status"].clone(), c["reason"].clone()))
}

#[test]
fn a_create_is_given_up_only_after_three_refusals_whatever_doubt_came_before() {
    let mut obj = single();
    for outcome in [unknown(), unknown(), refused(), refused()] {
        let p = plan(&obj, &[]);
        assert_eq!(created(&p), ["ship-a"], "{:#}", obj.status);
        obj = answered(&obj, &p, outcome);
    }
    let p = plan(&obj, &[]);
    assert_eq!(
        created(&p),
        ["ship-a"],
        "two refusals so far: {:#}",
        obj.status
    );
    let obj = answered(&obj, &p, refused());
    let p = plan(&obj, &[]);
    assert!(p.creates.is_empty(), "{:?}", created(&p));
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "a"), "Failed");
    assert!(
        obj.status["nodes"]["a"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("CreateFailed"),
        "{:#}",
        obj.status
    );
}

#[test]
fn two_creates_in_doubt_do_not_need_attention_yet() {
    let mut obj = single();
    for _ in 0..2 {
        let p = plan(&obj, &[]);
        assert_eq!(created(&p), ["ship-a"]);
        obj = answered(&obj, &p, unknown());
    }
    let p = plan(&obj, &[]);
    assert_eq!(created(&p), ["ship-a"], "it is tried again");
    let next = answered(&obj, &p, unknown());
    assert_ne!(
        attention(&next).map(|(status, _)| status),
        Some(json!("True")),
        "{:#}",
        next.status
    );
}

#[test]
fn a_node_whose_created_task_is_gone_fails_without_a_second_create() {
    let obj = started(&diamond("succeeded"));
    let p = plan(&obj, &[]);
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "a"), "Failed");
    assert_eq!(obj.status["nodes"]["a"]["reason"], "TaskGone");
    assert_eq!(obj.status["nodes"]["a"]["uid"], "u-ship-a");
    assert!(p.creates.is_empty(), "{:?}", created(&p));
}

#[test]
fn three_creates_in_doubt_need_attention_until_one_is_known() {
    let mut obj = single();
    for _ in 0..3 {
        let p = plan(&obj, &[]);
        assert_eq!(created(&p), ["ship-a"]);
        obj = answered(&obj, &p, unknown());
    }
    let p = plan(&obj, &[]);
    assert_eq!(created(&p), ["ship-a"], "it is tried again");
    let next = answered(&obj, &p, unknown());
    assert_eq!(
        attention(&next),
        Some((json!("True"), json!("CreateUnknown"))),
        "{:#}",
        next.status
    );
    let obj = after(&next, &plan(&next, &[]));
    let p = plan(&obj, &[task("ship-a", None)]);
    let obj = after(&obj, &p);
    assert_eq!(
        attention(&obj),
        Some((json!("False"), json!("Resolved"))),
        "{:#}",
        obj.status
    );
    assert_eq!(phase(&obj, "a"), "Running");
}

#[test]
fn parallelism_one_holds_an_always_node_until_a_place_is_free() {
    let obj = workflow(
        json!([{"id": "a"}, {"id": "b"}, {"id": "c", "needs": ["a"], "when": "always",
                "spec": {"brief": "Clean up."}}]),
        json!({"parallelism": 1}),
    );
    let p = plan(&obj, &[]);
    assert_eq!(created(&p), ["ship-a"]);
    let obj = after(&obj, &p);
    let p = plan(&obj, &[task("ship-a", Some("failed"))]);
    assert_eq!(created(&p), ["ship-b"], "one place, taken in spec order");
    let obj = after(&obj, &p);
    assert_eq!(phase(&obj, "c"), "Waiting");
    let p = plan(
        &obj,
        &[task("ship-a", Some("failed")), task("ship-b", None)],
    );
    assert!(p.creates.is_empty(), "{:?}", created(&p));
    let obj = after(&obj, &p);
    let p = plan(
        &obj,
        &[
            task("ship-a", Some("failed")),
            task("ship-b", Some("shipped")),
        ],
    );
    assert_eq!(
        created(&p),
        ["ship-c"],
        "the always node runs after a failed"
    );
    let obj = after(&obj, &p);
    let p = plan(
        &obj,
        &[
            task("ship-a", Some("failed")),
            task("ship-b", Some("shipped")),
            task("ship-c", Some("shipped")),
        ],
    );
    let obj = after(&obj, &p);
    assert_eq!(obj.status["phase"], "Failed");
}
