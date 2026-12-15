use fleet_api::condition::ConditionStatus;
use fleet_api::inbox::InboxEntry;
use fleet_api::login::{Incident, LoginView, Reason};
use fleet_api::plan::{Action, Observations, Plan};
use fleet_api::signal::{LoginFailed, Reported, State};
use fleet_api::task::{AgentState, BriefRecord, Phase, SessionRef, TaskStatus};
use fleet_api::{Object, Observation};
use fleet_controllers::{TaskController, TaskInput};
use serde_json::json;

const NOW: u64 = 1_000_000;

fn task(status: Option<TaskStatus>) -> Object {
    let mut o: Object = serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": "t", "uid": "u7", "generation": 1, "resourceVersion": 7, "finalizers": ["fleet.dev/release"]},
        "spec": {"harness": "claude", "brief": "do it", "workspace": [], "dispatch": true}
    }))
    .unwrap();
    if let Some(s) = status {
        o.status = serde_json::to_value(s).unwrap();
    }
    o
}

fn session() -> SessionRef {
    SessionRef {
        id: "s1".into(),
        host: "local".into(),
        key: "t.u7".into(),
    }
}

fn briefed() -> TaskStatus {
    TaskStatus {
        phase: Phase::Briefed,
        session: Some(session()),
        brief: Some(BriefRecord {
            key: "task/t/u7/brief/1".into(),
            generation: 1,
            recovered: false,
        }),
        ..TaskStatus::default()
    }
}

fn run_at(obj: &Object, obs: Observations, now: u64) -> (Plan, TaskStatus) {
    let input = TaskInput {
        task: obj,
        observations: obs,
        now,
    };
    let plan = TaskController.reconcile(&input).unwrap();
    let st = match &plan.status {
        Some(v) => serde_json::from_value(v.clone()).unwrap(),
        None => serde_json::from_value(obj.status.clone()).unwrap_or_default(),
    };
    (plan, st)
}

fn broken() -> Option<Observation<LoginView>> {
    Some(Observation::Known(LoginView {
        name: "claude.local".into(),
        open: Some(Incident {
            id: 1,
            opened_at: NOW - 100,
            reason: Reason::TurnFailed {
                error: "authentication_failed".into(),
                task: "t".into(),
            },
            tasks: vec!["t".into()],
        }),
        proven_at: None,
        closed: None,
    }))
}

fn works_again(proven_at: u64) -> Option<Observation<LoginView>> {
    Some(Observation::Known(LoginView {
        name: "claude.local".into(),
        open: None,
        proven_at: Some(proven_at),
        closed: Some(1),
    }))
}

fn stopped_by_login(at: u64) -> Reported {
    Reported {
        state: Some(State::Blocked),
        login: Some(LoginFailed {
            error: "authentication_failed".into(),
            at,
        }),
        ..Reported::default()
    }
}

fn held(st: &TaskStatus) -> bool {
    st.conditions
        .iter()
        .any(|c| c.type_ == "LoginHeld" && c.status == ConditionStatus::True)
}

#[test]
fn a_broken_login_holds_the_spawn_and_spends_no_attempt() {
    let obj = task(None);
    let (plan, st) = run_at(
        &obj,
        Observations {
            host: Some(Observation::Known(true)),
            login: broken(),
            ..Observations::default()
        },
        NOW,
    );
    assert!(plan.effects.is_empty());
    assert_eq!(st.phase, Phase::Pending);
    assert_eq!(st.spawn_attempts, 0);
    assert!(held(&st));
    assert!(st.not_before.is_some_and(|t| t > NOW));

    let obj = task(Some(TaskStatus {
        not_before: None,
        ..st
    }));
    let (plan, st) = run_at(
        &obj,
        Observations {
            host: Some(Observation::Known(true)),
            login: works_again(NOW),
            ..Observations::default()
        },
        NOW + 1,
    );
    assert!(matches!(plan.effects[0].action, Action::Spawn(_)));
    assert!(!held(&st));
}

#[test]
fn a_login_that_cannot_be_read_holds_the_spawn_briefly() {
    let obj = task(None);
    let (plan, st) = run_at(
        &obj,
        Observations {
            host: Some(Observation::Known(true)),
            login: Some(Observation::unknown("store read failed")),
            ..Observations::default()
        },
        NOW,
    );
    assert!(
        plan.effects.is_empty(),
        "an unreadable Login is not a healthy one"
    );
    assert_eq!(st.spawn_attempts, 0);
    assert!(
        st.conditions
            .iter()
            .any(|c| c.type_ == "LoginHeld" && c.reason == "LoginUnreadable")
    );
    assert!(st.not_before.is_some_and(|t| t > NOW && t <= NOW + 1_000));

    let obj = task(Some(TaskStatus {
        not_before: None,
        ..st
    }));
    let (plan, st) = run_at(
        &obj,
        Observations {
            host: Some(Observation::Known(true)),
            login: works_again(NOW),
            ..Observations::default()
        },
        NOW + 1,
    );
    assert!(matches!(plan.effects[0].action, Action::Spawn(_)));
    let cleared = st
        .conditions
        .iter()
        .find(|c| c.type_ == "LoginHeld")
        .unwrap();
    assert_eq!(
        (cleared.status, cleared.reason.as_str()),
        (ConditionStatus::False, "LoginWorks"),
        "a read that works clears the unreadable state"
    );
}

#[test]
fn a_turn_that_failed_on_the_login_turns_the_task_red_and_is_recorded() {
    let obj = task(Some(briefed()));
    let (_, st) = run_at(
        &obj,
        Observations {
            find: Some(Observation::Known(Some(session()))),
            signals: Some(Observation::Known(stopped_by_login(NOW - 5))),
            login: broken(),
            ..Observations::default()
        },
        NOW,
    );
    assert_eq!(st.agent_state, Some(AgentState::Attention));
    assert_eq!(
        st.login_failed.as_ref().map(|f| f.error.as_str()),
        Some("authentication_failed")
    );
}

#[test]
fn an_inbox_entry_waits_while_the_login_is_broken() {
    let mut st = briefed();
    st.inbox.push(InboxEntry {
        key: "task/t/u7/send/1".into(),
        from: "cli".into(),
        text: "hello".into(),
        about: None,
        answers: Vec::new(),
        amends: None,
        notice: None,
        thread: None,
        queued_at: NOW - 10,
    });
    let obj = task(Some(st));
    let (plan, st) = run_at(
        &obj,
        Observations {
            find: Some(Observation::Known(Some(session()))),
            ready: Some(Observation::Known(true)),
            login: broken(),
            ..Observations::default()
        },
        NOW,
    );
    assert!(plan.effects.is_empty());
    assert!(held(&st));
}

#[test]
fn a_task_the_login_stopped_gets_one_note_to_continue_once_it_works_again() {
    let mut st = briefed();
    st.login_failed = Some(LoginFailed {
        error: "authentication_failed".into(),
        at: NOW - 1_000,
    });
    let obj = task(Some(st));
    let obs = || Observations {
        find: Some(Observation::Known(Some(session()))),
        ready: Some(Observation::Known(true)),
        login: works_again(NOW - 10),
        ..Observations::default()
    };
    let (plan, st) = run_at(&obj, obs(), NOW);
    assert_eq!(st.login_nudged, Some(1));
    let key = st.catch_up.clone().expect("a note to continue");
    assert!(key.contains("/relogin/"));
    let text = plan
        .effects
        .iter()
        .find_map(|e| match &e.action {
            Action::Brief { text, .. } if e.key == key => Some(text.clone()),
            _ => None,
        })
        .expect("the note is sent");
    assert!(text.contains("authentication_failed") && text.contains("Continue"));

    let obj = task(Some(TaskStatus {
        catch_up: None,
        ..st
    }));
    let (_, st) = run_at(&obj, obs(), NOW + 1);
    assert_eq!(st.catch_up, None, "one note per incident");
}

#[test]
fn a_recovery_older_than_the_failure_sends_no_note() {
    let mut st = briefed();
    st.login_failed = Some(LoginFailed {
        error: "authentication_failed".into(),
        at: NOW - 5,
    });
    let obj = task(Some(st));
    let (_, st) = run_at(
        &obj,
        Observations {
            find: Some(Observation::Known(Some(session()))),
            login: works_again(NOW - 100),
            ..Observations::default()
        },
        NOW,
    );
    assert_eq!(st.catch_up, None);
    assert_eq!(st.login_nudged, None);
}
