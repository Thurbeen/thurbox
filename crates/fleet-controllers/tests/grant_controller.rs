use fleet_api::grant::{GrantStatus, Phase, Readiness};
use fleet_api::{Object, Observation};
use fleet_controllers::{GrantController, GrantInput};
use serde_json::{Value, json};

fn object(kind: &str, uid: &str, spec: Value, status: Value) -> Object {
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": kind,
        "metadata": {"name": "exporter", "uid": uid, "generation": 2, "resourceVersion": 3},
        "spec": spec,
        "status": status,
    }))
    .expect("an object")
}

fn allowed_grant() -> Object {
    let spec = json!({
        "task": {"name": "exporter", "uid": "u1", "generation": 2},
        "service": "github",
        "scope": "acme/shop",
        "reason": "Open the pull request.",
        "decision": {"answer": "Allowed", "by": "alex", "at": 1},
    });
    object("Grant", "g1", spec, json!({"phase": "Allowed"}))
}

fn phase_with(task: Observation<Option<Object>>) -> Phase {
    let grant = allowed_grant();
    let input = GrantInput {
        object: &grant,
        task,
        readiness: Observation::Known(Readiness::Ready),
        now: 10,
    };
    let status = GrantController.reconcile(&input).unwrap().expect("a write");
    serde_json::from_value::<GrantStatus>(status).unwrap().phase
}

fn task(uid: &str, status: Value) -> Observation<Option<Object>> {
    Observation::Known(Some(object("Task", uid, json!({}), status)))
}

#[test]
fn only_a_known_end_of_the_task_ends_a_grant() {
    let result = |generation: u64| {
        json!({
            "phase": "Briefed",
            "result": {"generation": generation, "outcome": "shipped"}
        })
    };
    let unknown = Observation::Unknown {
        why: "unreadable".into(),
    };
    for (what, task, want) in [
        ("an unreadable Task", unknown, Phase::Allowed),
        (
            "an unreadable status",
            task("u1", json!({"phase": 7})),
            Phase::Allowed,
        ),
        (
            "a running Task",
            task("u1", json!({"phase": "Briefed"})),
            Phase::Allowed,
        ),
        ("an older result", task("u1", result(1)), Phase::Allowed),
        (
            "a result a sweep missed",
            task("u1", result(2)),
            Phase::Ended,
        ),
        (
            "a namesake",
            task("u2", json!({"phase": "Briefed"})),
            Phase::Ended,
        ),
        ("no Task", Observation::Known(None), Phase::Ended),
    ] {
        assert_eq!(phase_with(task), want, "{what}");
    }
}
