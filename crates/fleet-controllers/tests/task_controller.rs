use fleet_api::condition::ConditionStatus;
use fleet_api::plan::{Action, EffectOutcome, Intent, Observations, Plan, Probe, Receipt};
use fleet_api::result::{Outcome, TaskResult};
use fleet_api::runtime::{Activity, TrustGap, WorkspaceTrust};
use fleet_api::signal::{Doing, DoingLine, Reported, State};
use fleet_api::task::{Phase, SessionRef, SessionState, TaskStatus};
use fleet_api::{Object, Observation};
use fleet_controllers::{
    MAX_ATTEMPTS, RELEASE_GRACE_MS, RETRY_BACKOFF_MAX_MS, RETRY_DELAY_MS, SESSION_RECHECK_MS,
    TaskController, TaskInput,
};
use serde_json::json;

const NOW: u64 = 1_000_000;

fn task(dispatch: bool, status: Option<TaskStatus>) -> Object {
    let mut o: Object = serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": "t", "uid": "u7", "generation": 1, "resourceVersion": 7, "finalizers": ["fleet.dev/release"]},
        "spec": {"harness": "claude-code", "brief": "do it", "workspace": [], "dispatch": dispatch}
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

fn run(obj: &Object, obs: Observations) -> (Plan, TaskStatus) {
    run_at(obj, obs, NOW)
}

fn probes(obj: &Object) -> Vec<Probe> {
    let input = TaskInput {
        task: obj,
        observations: Observations::default(),
        now: NOW,
    };
    TaskController.probes(&input).unwrap()
}

fn trusted() -> Option<Observation<WorkspaceTrust>> {
    Some(Observation::Known(WorkspaceTrust::Trusted {
        how: "test".into(),
    }))
}

fn cond<'a>(st: &'a TaskStatus, t: &str) -> &'a fleet_api::condition::Condition {
    st.conditions
        .iter()
        .find(|c| c.type_ == t)
        .unwrap_or_else(|| panic!("no {t} in {st:#?}"))
}

fn receipt(action: &str, outcome: Observation<EffectOutcome>) -> Receipt {
    Receipt {
        action: action.into(),
        at: NOW - 10,
        outcome,
    }
}

#[test]
fn an_undispatched_task_asks_nothing_and_does_nothing() {
    let obj = task(false, None);
    assert!(probes(&obj).is_empty());
    let (plan, st) = run(&obj, Observations::default());
    assert!(plan.effects.is_empty());
    assert_eq!(st.phase, Phase::Pending);
    assert_eq!(cond(&st, "Spawned").reason, "AwaitingDispatch");
}

#[test]
fn a_dispatched_task_records_the_spawn_intent_with_its_effect() {
    let obj = task(true, None);
    assert_eq!(
        probes(&obj),
        vec![Probe::Host {
            host: "local".into()
        }]
    );
    let obs = Observations {
        host: Some(Observation::Known(true)),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs);
    assert_eq!(st.phase, Phase::Spawning);
    assert_eq!(plan.effects.len(), 1);
    let e = &plan.effects[0];
    assert_eq!(e.key, "task/t/u7/spawn/1");
    assert!(
        st.intents.contains_key(&e.key),
        "the intent is in the status written before the effect"
    );
    match &e.action {
        Action::Spawn(s) => assert_eq!(
            (s.key.as_str(), s.host.as_str(), s.harness.as_str()),
            ("t.u7", "local", "claude-code")
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(st.observed_generation, 1);
}

#[test]
fn an_unknown_host_never_spawns() {
    let obs = Observations {
        host: Some(Observation::unknown("timeout")),
        ..Default::default()
    };
    let (plan, st) = run(&task(true, None), obs);
    assert!(plan.effects.is_empty());
    assert_eq!(
        cond(&st, "HostReachable").status,
        fleet_api::condition::ConditionStatus::Unknown
    );
}

fn spawning(receipt_outcome: Option<Observation<EffectOutcome>>) -> Object {
    let mut st = TaskStatus {
        phase: Phase::Spawning,
        spawn_attempts: 1,
        ..Default::default()
    };
    if let Some(o) = receipt_outcome {
        st.receipts
            .insert("task/t/u7/spawn/1".into(), receipt("spawn", o));
    }
    task(true, Some(st))
}

#[test]
fn an_intent_without_a_receipt_is_decided_by_the_session_key() {
    let obj = spawning(None);
    assert_eq!(
        probes(&obj),
        vec![Probe::Find {
            host: "local".into(),
            key: "t.u7".into()
        }]
    );

    let found = Observations {
        find: Some(Observation::Known(Some(session()))),
        ..Default::default()
    };
    let (plan, st) = run(&obj, found);
    assert!(plan.effects.is_empty(), "adopted, not respawned");
    assert_eq!(st.phase, Phase::Spawned);
    assert_eq!(cond(&st, "Spawned").reason, "Adopted");

    let unknown = Observations {
        find: Some(Observation::unknown("list unreadable")),
        ..Default::default()
    };
    let (plan, st) = run(&obj, unknown);
    assert!(plan.effects.is_empty(), "Unknown is not absence");
    assert_eq!(st.phase, Phase::Spawning);

    let absent = Observations {
        find: Some(Observation::Known(None)),
        ..Default::default()
    };
    let (plan, st) = run(&obj, absent);
    assert!(plan.effects.is_empty());
    assert_eq!(st.phase, Phase::Pending, "tried again on the next pass");
}

#[test]
fn spawn_attempts_are_bounded() {
    let mut st = TaskStatus {
        phase: Phase::Spawning,
        spawn_attempts: MAX_ATTEMPTS,
        ..Default::default()
    };
    st.receipts.insert(
        format!("task/t/u7/spawn/{MAX_ATTEMPTS}"),
        receipt(
            "spawn",
            Observation::Known(EffectOutcome::Failed { why: "no".into() }),
        ),
    );
    let (plan, st) = run(&task(true, Some(st)), Observations::default());
    assert!(plan.effects.is_empty());
    assert_eq!(st.phase, Phase::Stalled);
    assert_eq!(cond(&st, "NeedsAttention").reason, "Stalled");
}

fn spawn_once(obj: &Object, outcome: EffectOutcome, now: u64) -> (Object, TaskStatus) {
    let host = Observations {
        host: Some(Observation::Known(true)),
        ..Default::default()
    };
    let (plan, mut st) = run_at(obj, host, now);
    assert_eq!(plan.effects.len(), 1, "{st:#?}");
    st.receipts.insert(
        plan.effects[0].key.clone(),
        receipt("spawn", Observation::Known(outcome)),
    );
    let (_, st) = run_at(&task(true, Some(st)), Observations::default(), now);
    (task(true, Some(st.clone())), st)
}

#[test]
fn a_trust_gap_spends_no_attempt_and_never_stalls_the_task() {
    let unmapped = || EffectOutcome::TrustUnmapped {
        harness: "codex-coder".into(),
    };
    let mut obj = task(true, None);
    let mut now = NOW;
    for _ in 0..MAX_ATTEMPTS + 2 {
        let (next, st) = spawn_once(&obj, unmapped(), now);
        assert_eq!(st.phase, Phase::Pending, "{st:#?}");
        assert_eq!(st.spawn_attempts, 0);
        assert_eq!(
            st.receipts.len(),
            1,
            "the given-back attempt reuses its key"
        );
        assert_eq!(cond(&st, "Spawned").reason, "TrustUnmapped");
        assert_eq!(cond(&st, "NeedsAttention").reason, "TrustUnmapped");
        assert_eq!(st.not_before, Some(now + RETRY_DELAY_MS));
        let (plan, _) = run_at(&next, Observations::default(), now + 1);
        assert!(plan.effects.is_empty(), "the retry waits");
        obj = next;
        now += RETRY_DELAY_MS;
    }

    for attempt in 1..=MAX_ATTEMPTS {
        let (next, st) = spawn_once(&obj, EffectOutcome::Failed { why: "no".into() }, now);
        assert_eq!(st.spawn_attempts, attempt);
        assert_eq!(
            cond(&st, "NeedsAttention").status == ConditionStatus::True,
            attempt == MAX_ATTEMPTS,
            "{st:#?}"
        );
        obj = next;
        now += RETRY_DELAY_MS;
    }
    let st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    assert_eq!(st.phase, Phase::Stalled);
    assert_eq!(cond(&st, "Stalled").reason, "SpawnAttemptsExhausted");
}

#[test]
fn an_untrusted_harness_is_named_in_the_attention() {
    let trust = || EffectOutcome::TrustUnmapped {
        harness: "codex-coder".into(),
    };
    let mut obj = task(true, None);
    let mut now = NOW;
    for _ in 0..MAX_ATTEMPTS + 2 {
        let (next, st) = spawn_once(&obj, trust(), now);
        assert_eq!(st.phase, Phase::Pending, "{st:#?}");
        assert_eq!(st.spawn_attempts, 0);
        assert_eq!(cond(&st, "Spawned").reason, "TrustUnmapped");
        let attention = cond(&st, "NeedsAttention");
        assert_eq!(attention.reason, "TrustUnmapped");
        assert!(
            attention
                .message
                .contains("workspace-trust interface for harness codex-coder"),
            "{attention:#?}"
        );
        obj = next;
        now += RETRY_DELAY_MS;
    }
}

#[test]
fn a_mapping_added_while_waiting_spawns_and_resolves_the_attention() {
    let gap = EffectOutcome::TrustUnmapped {
        harness: "codex-coder".into(),
    };
    let (obj, _) = spawn_once(&task(true, None), gap, NOW);
    let later = NOW + RETRY_DELAY_MS;
    let spawned = EffectOutcome::Spawned {
        session: session(),
        adopted: false,
    };
    let (_, st) = spawn_once(&obj, spawned, later);
    assert_eq!(st.phase, Phase::Spawned);
    assert_eq!(st.spawn_attempts, 1);
    assert_eq!(cond(&st, "NeedsAttention").reason, "Resolved");
}

fn spawned(extra: impl FnOnce(&mut TaskStatus)) -> Object {
    let mut st = TaskStatus {
        phase: Phase::Spawned,
        spawn_attempts: 1,
        session: Some(session()),
        ..Default::default()
    };
    extra(&mut st);
    task(true, Some(st))
}

#[test]
fn the_brief_waits_for_a_ready_session() {
    let obj = spawned(|_| {});
    let live = Some(Observation::Known(Some(session())));
    let (plan, _) = run(
        &obj,
        Observations {
            find: live.clone(),
            ready: Some(Observation::Known(false)),
            ..Default::default()
        },
    );
    assert!(
        plan.effects.is_empty(),
        "never type into an unproven session (P7)"
    );
    let (plan, _) = run(
        &obj,
        Observations {
            find: live.clone(),
            ready: Some(Observation::unknown("capture failed")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    let (plan, st) = run(
        &obj,
        Observations {
            find: live,
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            ..Default::default()
        },
    );
    assert_eq!(plan.effects.len(), 1);
    assert_eq!(plan.effects[0].key, "task/t/u7/brief");
    assert_eq!(st.brief_sends, 1);
}

fn after_dialog(plan: &fleet_api::plan::Plan) -> bool {
    matches!(
        plan.effects[0].action,
        Action::Brief {
            after_dialog: true,
            ..
        }
    )
}

#[test]
fn a_brief_held_for_an_open_dialog_waits_and_spends_no_send() {
    const KEY: &str = "task/t/u7/brief";
    let obj = spawned(|st| {
        st.brief_sends = 1;
        st.intents.insert(KEY.into(), intent(NOW - 5));
        st.receipts.insert(
            KEY.into(),
            receipt(
                "brief",
                Observation::Known(EffectOutcome::Held {
                    why: "the agent shows a dialog".into(),
                }),
            ),
        );
    });
    let obs = || Observations {
        find: live(),
        ready: Some(Observation::Known(true)),
        workspace_trust: trusted(),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs());
    assert!(plan.effects.is_empty(), "it waits");
    assert_eq!(st.brief_sends, 0);
    let briefed = st.conditions.iter().find(|c| c.type_ == "Briefed").unwrap();
    assert_eq!(briefed.reason, "DialogOpen");

    let mut waiting = obj.clone();
    waiting.status = serde_json::to_value(&st).unwrap();
    let (plan, st) = run_at(&waiting, obs(), st.not_before.expect("a time"));
    assert_eq!(plan.effects.len(), 1, "then Fleet looks again");
    assert!(after_dialog(&plan));
    assert_eq!(st.brief_sends, 1);
}

#[test]
fn a_brief_without_a_known_receipt_asks_the_session_and_never_resends_blind() {
    let obj = spawned(|st| {
        st.brief_sends = 1;
        st.intents.insert(
            "task/t/u7/brief".into(),
            fleet_api::plan::Intent {
                action: "brief".into(),
                at: NOW - 5,
                generation: 1,
            },
        );
    });
    assert!(probes(&obj).contains(&Probe::BriefDelivered {
        session: session(),
        key: "task/t/u7/brief".into()
    }));
    let live = Some(Observation::Known(Some(session())));

    let (plan, st) = run(
        &obj,
        Observations {
            find: live.clone(),
            brief_delivered: Some(Observation::Known(true)),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    assert_eq!(st.phase, Phase::Briefed);
    assert!(st.brief.as_ref().unwrap().recovered);

    let mut last_probe = obj.clone();
    last_probe.status["briefProbeFailures"] = serde_json::json!(MAX_ATTEMPTS - 1);
    let (plan, st) = run(
        &last_probe,
        Observations {
            find: live.clone(),
            brief_delivered: Some(Observation::unknown("?")),
            ..Default::default()
        },
    );
    assert!(
        plan.effects.is_empty(),
        "never resent on an unknown receipt"
    );
    assert_eq!(st.phase, Phase::Spawned, "a read never stalls the Task");
    assert_eq!(cond(&st, "NeedsAttention").reason, "BriefUnconfirmed");
    assert!(st.not_before.is_some(), "the next read waits");

    let (plan, st) = run(
        &obj,
        Observations {
            find: live,
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            brief_delivered: Some(Observation::Known(false)),
            ..Default::default()
        },
    );
    assert_eq!(
        plan.effects.len(),
        1,
        "Known not delivered: send under the same key"
    );
    assert_eq!(plan.effects[0].key, "task/t/u7/brief");
    assert_eq!(st.brief_sends, 2);
}

#[test]
fn a_result_concludes_and_a_vanished_session_is_worker_gone() {
    let briefed = |extra: fn(&mut TaskStatus)| {
        spawned(|st| {
            st.phase = Phase::Briefed;
            extra(st);
        })
    };
    let (_, st) = run(
        &briefed(|st| {
            st.result = Some(
                serde_json::from_value(json!({"outcome": "shipped", "generation": 1})).unwrap(),
            );
        }),
        Observations::default(),
    );
    assert_eq!(st.phase, Phase::Concluded);

    let gone = Observations {
        find: Some(Observation::Known(None)),
        ..Default::default()
    };
    let (_, st) = run(&briefed(|_| {}), gone);
    assert_eq!(cond(&st, "WorkerGone").reason, "SessionGone");
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkerGone");
    assert_eq!(
        st.phase,
        Phase::Briefed,
        "Q13: never abandoned by the controller"
    );

    let unreadable = Observations {
        find: Some(Observation::unknown("ssh down")),
        ..Default::default()
    };
    let (_, st) = run(&briefed(|_| {}), unreadable);
    assert!(
        st.conditions.iter().all(|c| c.type_ != "WorkerGone"),
        "an unreadable list is never read as gone"
    );
}

fn deleting(st: TaskStatus) -> Object {
    let mut o = task(true, Some(st));
    o.metadata.deletion_timestamp = Some(NOW - 1);
    o
}

#[test]
fn release_runs_only_for_a_session_proven_at_rest_or_gone() {
    let obj = deleting(TaskStatus {
        phase: Phase::Concluded,
        session: Some(session()),
        ..Default::default()
    });
    let live = Some(Observation::Known(Some(session())));
    let (plan, st) = run(
        &obj,
        Observations {
            find: live.clone(),
            at_rest: Some(Observation::Known(false)),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    assert_eq!(st.phase, Phase::Releasing);
    let (plan, _) = run(
        &obj,
        Observations {
            find: live.clone(),
            at_rest: Some(Observation::unknown("?")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    let (plan, _) = run(
        &obj,
        Observations {
            find: live,
            at_rest: Some(Observation::Known(true)),
            ..Default::default()
        },
    );
    assert!(matches!(plan.effects[0].action, Action::Release { .. }));
    let (plan, _) = run(
        &obj,
        Observations {
            find: Some(Observation::Known(None)),
            ..Default::default()
        },
    );
    assert_eq!(
        plan.effects.len(),
        1,
        "a gone session is released without proof of rest"
    );
}

#[test]
fn a_busy_or_unknown_session_is_released_once_the_grace_runs_out() {
    let mut obj = deleting(TaskStatus {
        phase: Phase::Concluded,
        session: Some(session()),
        ..Default::default()
    });
    let observed = |at_rest| Observations {
        find: Some(Observation::Known(Some(session()))),
        at_rest: Some(at_rest),
        ..Default::default()
    };
    obj.metadata.deletion_timestamp = Some(NOW - RELEASE_GRACE_MS + 1);
    for at_rest in [Observation::Known(false), Observation::unknown("?")] {
        let (plan, _) = run(&obj, observed(at_rest));
        assert!(plan.effects.is_empty(), "held within the grace");
    }
    obj.metadata.deletion_timestamp = Some(NOW - RELEASE_GRACE_MS);
    for at_rest in [Observation::Known(false), Observation::unknown("?")] {
        let (plan, st) = run(&obj, observed(at_rest));
        assert!(
            matches!(plan.effects[0].action, Action::Release { .. }),
            "released past the grace: {st:#?}"
        );
    }
}

#[test]
fn a_busy_or_unknown_session_is_released_within_the_grace_when_asked() {
    let mut obj = deleting(TaskStatus {
        phase: Phase::Concluded,
        session: Some(session()),
        release_requested_at: Some(NOW - 1),
        ..Default::default()
    });
    obj.metadata.deletion_timestamp = Some(NOW - 2);
    for at_rest in [Observation::Known(false), Observation::unknown("?")] {
        let (plan, st) = run(
            &obj,
            Observations {
                find: Some(Observation::Known(Some(session()))),
                at_rest: Some(at_rest),
                ..Default::default()
            },
        );
        assert!(
            matches!(plan.effects[0].action, Action::Release { .. }),
            "{st:#?}"
        );
    }
}

#[test]
fn a_released_task_drops_its_finalizer_and_failed_releases_are_bounded() {
    let mut st = TaskStatus {
        phase: Phase::Releasing,
        session: Some(session()),
        release_attempts: 1,
        ..Default::default()
    };
    st.receipts.insert(
        "task/t/u7/release/1".into(),
        receipt("release", Observation::Known(EffectOutcome::Released)),
    );
    let (plan, _) = run(&deleting(st), Observations::default());
    assert_archives_first(&plan);

    let mut st = TaskStatus {
        phase: Phase::Releasing,
        session: Some(session()),
        release_attempts: 3,
        ..Default::default()
    };
    st.receipts.insert(
        "task/t/u7/release/3".into(),
        receipt(
            "release",
            Observation::Known(EffectOutcome::Failed { why: "hook".into() }),
        ),
    );
    let (plan, st) = run(&deleting(st), Observations::default());
    assert!(plan.effects.is_empty() && plan.remove_finalizer.is_none());
    assert_eq!(cond(&st, "Released").reason, "ReleaseFailed");
    assert_eq!(cond(&st, "NeedsAttention").reason, "ReleaseFailed");
}

#[test]
fn release_retries_past_the_bound_back_off_and_say_why() {
    let failed_release = |attempts: u32, at: u64| {
        let mut st = TaskStatus {
            phase: Phase::Releasing,
            session: Some(session()),
            release_attempts: attempts,
            ..Default::default()
        };
        let mut failed = receipt(
            "release",
            Observation::Known(EffectOutcome::Failed {
                why: "cannot remove target: Permission denied".into(),
            }),
        );
        failed.at = at;
        st.receipts
            .insert(format!("task/t/u7/release/{attempts}"), failed);
        deleting(st)
    };
    let gone = || Observations {
        find: Some(Observation::Known(None)),
        ..Default::default()
    };
    let attempts = MAX_ATTEMPTS + 2;
    let backoff = RETRY_DELAY_MS << 2;

    let (plan, st) = run(&failed_release(attempts, NOW - RETRY_DELAY_MS), gone());
    assert!(
        plan.effects.is_empty(),
        "a fixed delay is not enough past the bound"
    );
    assert_eq!(st.not_before, Some(NOW - RETRY_DELAY_MS + backoff));
    let attention = cond(&st, "NeedsAttention");
    assert_eq!(attention.reason, "ReleaseFailed");
    assert!(
        attention.message.contains("Permission denied"),
        "the attention says why: {attention:?}"
    );

    let (plan, _) = run(&failed_release(attempts, NOW - backoff), gone());
    assert_eq!(plan.effects.len(), 1, "retried once the backoff is over");

    let many = 64;
    let now = 10 * RETRY_BACKOFF_MAX_MS;
    let (plan, st) = run_at(&failed_release(many, now - 1), gone(), now);
    assert!(plan.effects.is_empty());
    assert_eq!(
        st.not_before,
        Some(now - 1 + RETRY_BACKOFF_MAX_MS),
        "the backoff has a cap"
    );
    let (plan, _) = run_at(
        &failed_release(many, now - RETRY_BACKOFF_MAX_MS),
        gone(),
        now,
    );
    assert_eq!(plan.effects.len(), 1);
}

#[test]
fn an_unreadable_outbox_holds_a_released_task_for_the_grace_from_its_first_unread() {
    let mut st = TaskStatus {
        phase: Phase::Releasing,
        session: Some(session()),
        release_attempts: 1,
        ..Default::default()
    };
    let mut released = receipt("release", Observation::Known(EffectOutcome::Released));
    released.at = 0;
    st.receipts.insert("task/t/u7/release/1".into(), released);
    fleet_api::condition::set_condition(
        &mut st.conditions,
        "Released",
        ConditionStatus::Unknown,
        "Releasing",
        "attempt 1",
        1,
        0,
    );
    let observed = |drained| Observations {
        outbox_drained: Some(drained),
        ..Default::default()
    };
    let unread = || observed(Observation::unknown("exec failed"));

    let (plan, st) = run(&deleting(st), unread());
    assert!(plan.remove_finalizer.is_none(), "a first unread holds it");
    assert_eq!(cond(&st, "Released").reason, "OutboxUnread");
    assert_eq!(cond(&st, "Released").last_transition_time, NOW);

    let unread_since_now = deleting(st);
    let (plan, st) = run_at(&unread_since_now, unread(), NOW + RELEASE_GRACE_MS - 1);
    assert!(plan.remove_finalizer.is_none(), "held within the grace");
    assert_eq!(cond(&st, "Released").last_transition_time, NOW);
    let (plan, st) = run_at(&unread_since_now, unread(), NOW + RELEASE_GRACE_MS);
    assert_archives_first(&plan);
    assert_eq!(cond(&st, "Released").reason, "OutboxGivenUp");

    let later = NOW + RELEASE_GRACE_MS;
    let (_, draining) = run_at(
        &unread_since_now,
        observed(Observation::Known(false)),
        later - 10,
    );
    assert_eq!(cond(&draining, "Released").reason, "OutboxDraining");
    let (plan, st) = run_at(&deleting(draining), unread(), later);
    assert!(plan.remove_finalizer.is_none(), "a Known read restarts it");
    assert_eq!(cond(&st, "Released").last_transition_time, later);
}

#[test]
fn a_task_that_never_spawned_releases_nothing() {
    let (plan, st) = run(&deleting(TaskStatus::default()), Observations::default());
    assert_archives_first(&plan);
    assert_eq!(cond(&st, "Released").reason, "NothingToRelease");
}

fn assert_archives_first(plan: &Plan) {
    assert_eq!(
        plan.remove_finalizer, None,
        "held until the Task is archived"
    );
    let last = plan.effects.last().expect("an archive effect");
    assert_eq!(last.key, "task/t/u7/archiveTask/1");
    assert_eq!(last.action, Action::ArchiveTask);
}

fn archive_tried(outcome: Observation<EffectOutcome>, attempts: u32, at: u64) -> Object {
    let mut st = TaskStatus {
        archive_attempts: attempts,
        ..Default::default()
    };
    let mut r = receipt("archiveTask", outcome);
    r.at = at;
    st.receipts
        .insert(format!("task/t/u7/archiveTask/{attempts}"), r);
    deleting(st)
}

#[test]
fn a_task_lets_go_only_once_it_is_archived() {
    let archived = Observation::Known(EffectOutcome::Archived {
        already: false,
        off: false,
    });
    let (plan, _) = run(&archive_tried(archived, 1, NOW), Observations::default());
    assert!(plan.effects.is_empty(), "archived once");
    assert_eq!(plan.remove_finalizer.as_deref(), Some("fleet.dev/release"));
}

#[test]
fn a_failed_archive_holds_the_task_and_retries_after_a_delay() {
    let failed = || Observation::Known(EffectOutcome::Failed { why: "disk".into() });
    let (plan, st) = run(&archive_tried(failed(), 1, NOW), Observations::default());
    assert!(plan.effects.is_empty() && plan.remove_finalizer.is_none());
    assert_eq!(st.not_before, Some(NOW + RETRY_DELAY_MS));

    let (plan, st) = run(
        &archive_tried(failed(), 1, NOW - RETRY_DELAY_MS),
        Observations::default(),
    );
    assert_eq!(plan.effects[0].key, "task/t/u7/archiveTask/2");
    assert_eq!(st.archive_attempts, 2);

    let (_, st) = run(
        &archive_tried(failed(), MAX_ATTEMPTS, NOW),
        Observations::default(),
    );
    assert_eq!(cond(&st, "NeedsAttention").reason, "ArchiveFailed");
}

#[test]
fn reconciling_a_settled_task_writes_nothing() {
    let obs = Observations {
        host: Some(Observation::Known(true)),
        ..Default::default()
    };
    let (plan, st) = run(&task(true, None), obs.clone());
    let mut obj = task(true, None);
    obj.status = serde_json::to_value(&st).unwrap();
    obj.status["phase"] = json!("Concluded");
    let (again, _) = run(&obj, obs);
    assert!(plan.status.is_some());
    assert!(again.effects.is_empty());
}

#[test]
fn an_interrupted_release_is_retried_and_still_ends() {
    let intent = |at| fleet_api::plan::Intent {
        action: "release".into(),
        at,
        generation: 1,
    };
    let gone = || Observations {
        find: Some(Observation::Known(None)),
        ..Default::default()
    };
    let mut st = TaskStatus {
        phase: Phase::Releasing,
        session: Some(session()),
        release_attempts: 1,
        ..Default::default()
    };
    st.intents
        .insert("task/t/u7/release/1".into(), intent(NOW - RETRY_DELAY_MS));
    let (plan, _) = run(&deleting(st), gone());
    assert_eq!(
        plan.effects.len(),
        1,
        "an intent with no receipt is tried again"
    );

    let mut st = TaskStatus {
        phase: Phase::Releasing,
        session: Some(session()),
        release_attempts: MAX_ATTEMPTS,
        ..Default::default()
    };
    st.intents
        .insert(format!("task/t/u7/release/{MAX_ATTEMPTS}"), intent(NOW));
    let (plan, st) = run(&deleting(st), gone());
    assert!(plan.effects.is_empty());
    assert_eq!(
        cond(&st, "Released").reason,
        "ReleaseFailed",
        "the bound holds without a receipt too"
    );
}

#[test]
fn a_task_waiting_on_its_host_reaches_a_fixed_point() {
    let unreachable = || Observations {
        host: Some(Observation::Known(false)),
        ..Default::default()
    };
    let (first, st) = run_at(&task(true, None), unreachable(), NOW);
    assert_eq!(cond(&st, "HostReachable").reason, "Unreachable");
    assert!(first.effects.is_empty());
    let (again, _) = run_at(&task(true, Some(st)), unreachable(), NOW + 1_000);
    assert_eq!(again.status, None, "nothing changed, so nothing is written");
}

#[test]
fn a_session_seen_again_clears_worker_gone() {
    let gone = Observations {
        find: Some(Observation::Known(None)),
        ..Default::default()
    };
    let (_, st) = run(&spawned(|st| st.phase = Phase::Briefed), gone);
    assert_eq!(cond(&st, "WorkerGone").status, ConditionStatus::True);
    let back = Observations {
        find: Some(Observation::Known(Some(session()))),
        ..Default::default()
    };
    let (_, st) = run(&task(true, Some(st)), back);
    assert_eq!(cond(&st, "WorkerGone").status, ConditionStatus::False);
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
}

fn entry(key: &str) -> fleet_api::inbox::InboxEntry {
    fleet_api::inbox::InboxEntry {
        key: key.into(),
        from: "cli/someone".into(),
        text: format!("message {key}"),
        about: None,
        answers: Vec::new(),
        amends: None,
        notice: None,
        thread: None,
        queued_at: NOW - 100,
    }
}

fn intent(at: u64) -> fleet_api::plan::Intent {
    fleet_api::plan::Intent {
        action: "brief".into(),
        at,
        generation: 1,
    }
}

fn briefed_with(inbox: &[&str], extra: impl FnOnce(&mut TaskStatus)) -> Object {
    spawned(|st| {
        st.phase = Phase::Briefed;
        st.brief_sends = 1;
        st.inbox = inbox.iter().map(|k| entry(k)).collect();
        extra(st);
    })
}

fn live() -> Option<Observation<Option<SessionRef>>> {
    Some(Observation::Known(Some(session())))
}

#[test]
fn an_entry_goes_to_the_inbox_the_agent_reported_and_the_brief_is_typed() {
    let obj = briefed_with(&["task/t/u7/send/1"], |_| {});
    let reported = fleet_api::signal::Reported {
        inbox: Some("/run/s.sock".into()),
        ..Default::default()
    };
    let (plan, _) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            signals: Some(Observation::Known(reported.clone())),
            ..Default::default()
        },
    );
    match &plan.effects[0].action {
        Action::Brief { inbox, .. } => assert_eq!(
            inbox.as_deref(),
            Some(
                &[
                    "fleet".to_string(),
                    "inbox-post".into(),
                    "/run/s.sock".into(),
                    "--".into(),
                    "message task/t/u7/send/1".into()
                ][..]
            )
        ),
        other => panic!("{other:?}"),
    }
    let (plan, _) = run(
        &spawned(|_| {}),
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            signals: Some(Observation::Known(reported)),
            ..Default::default()
        },
    );
    match &plan.effects[0].action {
        Action::Brief { inbox, .. } => assert_eq!(*inbox, None, "the brief is typed"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_command_entry_is_typed_and_awaits_no_prompt_report() {
    let obj = briefed_with(&[], |st| {
        let mut command = entry("task/t/u7/send/1");
        command.text = "/compact".into();
        st.inbox = vec![command];
    });
    let reported = fleet_api::signal::Reported {
        inbox: Some("/run/s.sock".into()),
        ..Default::default()
    };
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            signals: Some(Observation::Known(reported)),
            ..Default::default()
        },
    );
    match &plan.effects[0].action {
        Action::Brief { inbox, text, .. } => {
            assert_eq!(text, "/compact");
            assert_eq!(*inbox, None, "a command is typed");
        }
        other => panic!("{other:?}"),
    }
    assert!(!st.prompts.contains_key("task/t/u7/send/1"), "{st:#?}");
}

#[test]
fn the_oldest_inbox_entry_is_sent_to_a_ready_session_under_its_key() {
    let obj = briefed_with(&["task/t/u7/send/1", "task/t/u7/send/2"], |_| {});
    assert_eq!(
        probes(&obj),
        vec![
            Probe::Find {
                host: "local".into(),
                key: "t.u7".into()
            },
            Probe::Lost { session: session() },
            Probe::Paused { session: session() },
            Probe::WorkspaceTrust {
                session: session(),
                workspace: fleet_api::task::Workspace::default(),
                ready: None,
            },
            Probe::Ready { session: session() },
            Probe::Activity { session: session() },
            Probe::Screen { session: session() }
        ]
    );
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            ..Default::default()
        },
    );
    assert_eq!(plan.effects.len(), 1, "one entry per pass");
    assert_eq!(plan.effects[0].key, "task/t/u7/send/1");
    match &plan.effects[0].action {
        Action::Brief { text, .. } => assert_eq!(text, "message task/t/u7/send/1"),
        other => panic!("{other:?}"),
    }
    assert!(st.intents.contains_key("task/t/u7/send/1"));
    assert_eq!(st.delivery_attempts["task/t/u7/send/1"].sends, 1);
    assert_eq!(st.phase, Phase::Briefed, "delivery changes no phase");
    assert!(plan.delivery.is_none());
}

#[test]
fn an_inbox_entry_waits_for_a_ready_session() {
    let obj = briefed_with(&["task/t/u7/send/1"], |_| {});
    for ready in [
        Observation::Known(false),
        Observation::unknown("capture failed"),
    ] {
        let (plan, st) = run(
            &obj,
            Observations {
                find: live(),
                ready: Some(ready),
                ..Default::default()
            },
        );
        assert!(plan.effects.is_empty());
        assert!(st.delivery_attempts.is_empty());
        assert_eq!(st.phase, Phase::Briefed);
    }
}

#[test]
fn a_delivered_receipt_moves_the_entry_into_deliveries_in_one_write() {
    let obj = briefed_with(&["task/t/u7/send/1", "task/t/u7/send/2"], |st| {
        st.intents
            .insert("task/t/u7/send/1".into(), intent(NOW - 5));
        st.receipts.insert(
            "task/t/u7/send/1".into(),
            receipt(
                "brief",
                Observation::Known(EffectOutcome::Delivered {
                    already: false,
                    via: None,
                    may_hold: false,
                }),
            ),
        );
        st.delivery_attempts.insert(
            "task/t/u7/send/1".into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: 1,
                ..Default::default()
            },
        );
    });
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            ..Default::default()
        },
    );
    let delivery = plan.delivery.expect("a delivery to record");
    assert_eq!(delivery.key, "task/t/u7/send/1");
    assert!(!delivery.recovered);
    assert!(plan.status.is_some(), "the receipt rides with the status");
    assert!(
        plan.effects.is_empty(),
        "recording a receipt is the pass's work; the next entry waits"
    );
    assert!(
        !st.intents.contains_key("task/t/u7/send/1")
            && !st.receipts.contains_key("task/t/u7/send/1")
            && !st.delivery_attempts.contains_key("task/t/u7/send/1"),
        "the effect records go with the entry: status stays bounded"
    );
    assert_eq!(
        st.inbox.len(),
        2,
        "the controller never edits the list itself"
    );
}

#[test]
fn an_inbox_send_without_a_known_receipt_is_read_back_never_resent_blind() {
    let obj = briefed_with(&["task/t/u7/send/1"], |st| {
        st.intents
            .insert("task/t/u7/send/1".into(), intent(NOW - 5));
        st.delivery_attempts.insert(
            "task/t/u7/send/1".into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: 1,
                ..Default::default()
            },
        );
    });
    assert!(probes(&obj).contains(&Probe::BriefDelivered {
        session: session(),
        key: "task/t/u7/send/1".into()
    }));

    let (plan, _) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            brief_delivered: Some(Observation::Known(true)),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    assert!(plan.delivery.as_ref().is_some_and(|d| d.recovered));

    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            brief_delivered: Some(Observation::Known(false)),
            ..Default::default()
        },
    );
    assert_eq!(plan.effects.len(), 1, "Known not delivered: sent again");
    assert_eq!(plan.effects[0].key, "task/t/u7/send/1");
    assert_eq!(st.delivery_attempts["task/t/u7/send/1"].sends, 2);

    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            brief_delivered: Some(Observation::unknown("journal unreadable")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty(), "Unknown is never a resend");
    assert!(plan.delivery.is_none());
    assert_eq!(st.delivery_attempts["task/t/u7/send/1"].probe_failures, 1);
    assert!(st.not_before.is_some(), "read again after a wait");
}

#[test]
fn three_unreadable_delivery_probes_give_the_entry_up_unsent() {
    let obj = briefed_with(&["task/t/u7/send/1"], |st| {
        st.intents
            .insert("task/t/u7/send/1".into(), intent(NOW - 5));
        st.delivery_attempts.insert(
            "task/t/u7/send/1".into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: 1,
                probe_failures: MAX_ATTEMPTS - 1,
                failed: false,
                ..Default::default()
            },
        );
        fleet_api::condition::set_condition(
            &mut st.conditions,
            "MessageHeld",
            ConditionStatus::True,
            "DialogOpen",
            "",
            1,
            NOW - 5,
        );
    });
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            brief_delivered: Some(Observation::unknown("?")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    assert_eq!(cond(&st, "NeedsAttention").reason, "DeliveryUnconfirmed");
    assert_eq!(cond(&st, "MessageHeld").status, ConditionStatus::False);
    assert_eq!(st.phase, Phase::Briefed, "a read never stalls the Task");
    let attempt = &st.delivery_attempts["task/t/u7/send/1"];
    assert!(attempt.failed, "given up, so later entries go past it");
    assert_eq!(attempt.sends, 1, "never sent again");
    assert_eq!(st.inbox.len(), 1, "the entry stays queued");
    assert!(
        !probes(&task(true, Some(st)))
            .iter()
            .any(|p| matches!(p, Probe::BriefDelivered { .. })),
        "a given-up entry's journal is not read again"
    );
}

#[test]
fn a_refused_inbox_send_waits_then_needs_fresh_readiness() {
    let obj = briefed_with(&["task/t/u7/send/1"], |st| {
        st.intents
            .insert("task/t/u7/send/1".into(), intent(NOW - 5));
        st.receipts.insert(
            "task/t/u7/send/1".into(),
            receipt(
                "brief",
                Observation::Known(EffectOutcome::Failed { why: "busy".into() }),
            ),
        );
        st.delivery_attempts.insert(
            "task/t/u7/send/1".into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: 1,
                ..Default::default()
            },
        );
    });
    let obs = || Observations {
        find: live(),
        ready: Some(Observation::Known(true)),
        workspace_trust: trusted(),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs());
    assert!(plan.effects.is_empty(), "a refused send waits first");
    assert_eq!(st.not_before, Some(NOW - 10 + RETRY_DELAY_MS));
    let (plan, st) = run_at(&obj, obs(), NOW + RETRY_DELAY_MS);
    assert_eq!(plan.effects.len(), 1, "then it is sent again");
    assert_eq!(st.delivery_attempts["task/t/u7/send/1"].sends, 2);
    let (plan, _) = run_at(
        &obj,
        Observations {
            ready: Some(Observation::Known(false)),
            ..obs()
        },
        NOW + RETRY_DELAY_MS,
    );
    assert!(plan.effects.is_empty(), "a retry still needs readiness");
}

#[test]
fn a_message_held_for_an_open_dialog_waits_in_the_inbox_and_spends_no_send() {
    const KEY: &str = "task/t/u7/send/1";
    let obj = briefed_with(&[KEY], |st| {
        st.intents.insert(KEY.into(), intent(NOW - 5));
        st.receipts.insert(
            KEY.into(),
            receipt(
                "brief",
                Observation::Known(EffectOutcome::Held {
                    why: "the agent shows a dialog".into(),
                }),
            ),
        );
        st.delivery_attempts.insert(
            KEY.into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: 1,
                ..Default::default()
            },
        );
    });
    let obs = || Observations {
        find: live(),
        ready: Some(Observation::Known(true)),
        workspace_trust: trusted(),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs());
    assert!(plan.effects.is_empty(), "it waits");
    assert_eq!(st.inbox.len(), 1);
    let held = |st: &TaskStatus| {
        st.conditions
            .iter()
            .find(|c| c.type_ == "MessageHeld")
            .map(|c| (c.status, c.reason.clone()))
    };
    assert_eq!(
        held(&st),
        Some((ConditionStatus::True, "DialogOpen".into()))
    );
    assert!(!st.delivery_attempts.contains_key(KEY));
    assert!(!st.intents.contains_key(KEY) && !st.receipts.contains_key(KEY));
    let again = st.not_before.expect("a time to look again");
    assert!(again > NOW && again < NOW + RETRY_DELAY_MS);

    let mut waiting = obj.clone();
    waiting.status = serde_json::to_value(&st).unwrap();
    let (plan, sent) = run_at(&waiting, obs(), again);
    assert_eq!(plan.effects.len(), 1, "then Fleet looks again");
    assert!(after_dialog(&plan));
    assert_eq!(sent.delivery_attempts[KEY].sends, 1);

    for answer in [
        EffectOutcome::Delivered {
            already: false,
            via: Some("input".into()),
            may_hold: true,
        },
        EffectOutcome::Queued { why: "busy".into() },
        EffectOutcome::Failed { why: "gone".into() },
    ] {
        let mut typed = sent.clone();
        typed.receipts.insert(
            KEY.into(),
            receipt("brief", Observation::Known(answer.clone())),
        );
        waiting.status = serde_json::to_value(&typed).unwrap();
        let (_, st) = run_at(&waiting, obs(), again);
        assert_eq!(
            held(&st).map(|(s, _)| s),
            Some(ConditionStatus::False),
            "{answer:?}"
        );
    }
}

#[test]
fn an_entry_whose_sends_ran_out_raises_delivery_failed_and_later_entries_still_go() {
    let obj = briefed_with(&["task/t/u7/send/1", "task/t/u7/send/2"], |st| {
        st.intents
            .insert("task/t/u7/send/1".into(), intent(NOW - 5));
        st.receipts.insert(
            "task/t/u7/send/1".into(),
            receipt(
                "brief",
                Observation::Known(EffectOutcome::Failed { why: "no".into() }),
            ),
        );
        st.delivery_attempts.insert(
            "task/t/u7/send/1".into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: MAX_ATTEMPTS,
                ..Default::default()
            },
        );
    });
    let obs = || Observations {
        find: live(),
        ready: Some(Observation::Known(true)),
        workspace_trust: trusted(),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs());
    assert!(plan.effects.is_empty(), "a fourth send is never made");
    let attention = cond(&st, "NeedsAttention");
    assert_eq!(attention.reason, "DeliveryFailed");
    assert!(
        attention.message.contains("task/t/u7/send/1"),
        "{attention:?}"
    );
    assert!(st.delivery_attempts["task/t/u7/send/1"].failed);
    assert_eq!(st.phase, Phase::Briefed, "no stall: the session is fine");
    assert_eq!(st.inbox.len(), 2, "the entry stays");

    let (plan, st) = run(&task(true, Some(st)), obs());
    assert_eq!(plan.effects.len(), 1, "the next entry goes out past it");
    assert_eq!(plan.effects[0].key, "task/t/u7/send/2");
    assert_eq!(cond(&st, "NeedsAttention").reason, "DeliveryFailed");
}

#[test]
fn a_concluded_task_delivers_its_inbox_and_concludes_nothing_else() {
    let concluded_checked = |inbox: &[&str], checked: Option<u64>| {
        briefed_with(inbox, |st| {
            st.phase = Phase::Concluded;
            st.result = Some(
                serde_json::from_value(json!({"outcome": "shipped", "generation": 1})).unwrap(),
            );
            st.session_checked_at = checked;
        })
    };
    let concluded = |inbox: &[&str]| concluded_checked(inbox, Some(NOW));
    assert!(
        probes(&concluded(&[])).is_empty(),
        "nothing queued, session just looked up: at rest"
    );
    for checked in [None, Some(NOW - SESSION_RECHECK_MS)] {
        assert_eq!(
            probes(&concluded_checked(&[], checked)),
            vec![
                Probe::Find {
                    host: "local".into(),
                    key: "t.u7".into()
                },
                Probe::Lost { session: session() },
                Probe::Activity { session: session() },
                Probe::Screen { session: session() }
            ],
            "{checked:?}"
        );
    }
    let obj = concluded(&["task/t/u7/send/1"]);
    assert_eq!(
        probes(&obj),
        vec![
            Probe::Find {
                host: "local".into(),
                key: "t.u7".into()
            },
            Probe::Lost { session: session() },
            Probe::Paused { session: session() },
            Probe::WorkspaceTrust {
                session: session(),
                workspace: fleet_api::task::Workspace::default(),
                ready: None,
            },
            Probe::Ready { session: session() },
            Probe::Activity { session: session() },
            Probe::Screen { session: session() }
        ]
    );
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            ..Default::default()
        },
    );
    assert_eq!(plan.effects.len(), 1);
    assert_eq!(plan.effects[0].key, "task/t/u7/send/1");
    assert_eq!(st.phase, Phase::Concluded);
    assert!(
        st.conditions.iter().all(|c| c.type_ == "WorkspaceTrusted"),
        "a delivery touches no other condition"
    );
}

#[test]
fn a_concluded_task_whose_session_is_gone_is_worker_gone_never_respawned() {
    let obj = briefed_with(&["task/t/u7/send/1"], |st| {
        st.phase = Phase::Concluded;
    });
    let (plan, st) = run(
        &obj,
        Observations {
            find: Some(Observation::Known(None)),
            ready: Some(Observation::unknown("no such session")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty(), "no send, no spawn");
    assert_eq!(st.phase, Phase::Concluded);
    assert_eq!(cond(&st, "WorkerGone").reason, "SessionGone");
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkerGone");

    let (plan, st) = run(
        &obj,
        Observations {
            find: Some(Observation::unknown("list unreadable")),
            ready: Some(Observation::unknown("no such session")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty());
    assert!(
        st.conditions.iter().all(|c| c.type_ != "WorkerGone"),
        "an unreadable list is never read as gone"
    );
}

#[test]
fn a_stalled_or_deleting_task_delivers_nothing() {
    let stalled = briefed_with(&["task/t/u7/send/1"], |st| st.phase = Phase::Stalled);
    assert!(probes(&stalled).is_empty());
    let (plan, _) = run(
        &stalled,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty() && plan.delivery.is_none());

    let mut deleting = briefed_with(&["task/t/u7/send/1"], |_| {});
    deleting.metadata.deletion_timestamp = Some(NOW - 1);
    assert!(
        !probes(&deleting)
            .iter()
            .any(|p| matches!(p, Probe::Ready { .. })),
        "a deleting Task does not ask whether it could type"
    );
    let (plan, st) = run(
        &deleting,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            workspace_trust: trusted(),
            at_rest: Some(Observation::Known(true)),
            ..Default::default()
        },
    );
    assert_eq!(st.phase, Phase::Releasing);
    assert!(matches!(plan.effects[0].action, Action::Release { .. }));
    assert!(plan.delivery.is_none());
    assert_eq!(
        st.inbox.len(),
        1,
        "deletion keeps precedence; the entry stays"
    );
}

#[test]
fn in_spawned_the_brief_goes_first_and_an_entry_follows_on_a_later_pass() {
    let obj = spawned(|st| st.inbox = vec![entry("task/t/u7/send/1")]);
    let obs = || Observations {
        find: live(),
        ready: Some(Observation::Known(true)),
        workspace_trust: trusted(),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs());
    assert_eq!(
        plan.effects.len(),
        1,
        "one send per pass, and it is the brief"
    );
    assert_eq!(plan.effects[0].key, "task/t/u7/brief");
    assert!(st.delivery_attempts.is_empty());
    let pending = task(true, Some(st));
    assert!(!probes(&pending).iter().any(
        |p| matches!(p, Probe::BriefDelivered { key, .. } if key.starts_with("task/t/u7/send/"))
    ));
    let (plan, _) = run(
        &pending,
        Observations {
            brief_delivered: Some(Observation::unknown("?")),
            ..obs()
        },
    );
    assert!(plan.effects.is_empty());
}

#[test]
fn more_than_the_bound_queued_is_attention_until_delivered_down() {
    let keys: Vec<String> = (0..=fleet_api::inbox::MAX_INBOX)
        .map(|i| format!("task/t/u7/send/{i}"))
        .collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let obj = briefed_with(&refs, |_| {});
    let (_, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(false)),
            ..Default::default()
        },
    );
    assert_eq!(cond(&st, "NeedsAttention").reason, "InboxFull");
    let mut st = st;
    st.inbox.remove(0);
    let (_, st) = run(
        &task(true, Some(st)),
        Observations {
            find: live(),
            ready: Some(Observation::Known(false)),
            ..Default::default()
        },
    );
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
}

#[test]
fn entries_given_up_on_never_raise_inbox_full() {
    let keys: Vec<String> = (0..=fleet_api::inbox::MAX_INBOX)
        .map(|i| format!("task/t/u7/send/{i}"))
        .collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let obj = briefed_with(&refs, |st| {
        for k in &keys {
            st.delivery_attempts.insert(
                k.clone(),
                fleet_api::inbox::DeliveryAttempt {
                    failed: true,
                    ..Default::default()
                },
            );
        }
    });
    let (_, st) = run(
        &obj,
        Observations {
            find: live(),
            ready: Some(Observation::Known(true)),
            ..Default::default()
        },
    );
    assert!(
        st.conditions.iter().all(|c| c.reason != "InboxFull"),
        "{:#?}",
        st.conditions
    );
}

#[test]
fn the_brief_waits_for_the_agent_to_trust_its_workspace() {
    let obj = spawned(|_| {});
    assert!(probes(&obj).contains(&Probe::WorkspaceTrust {
        session: session(),
        workspace: fleet_api::task::Workspace::default(),
        ready: None,
    }));
    let obs = |trust| Observations {
        find: live(),
        ready: Some(Observation::Known(true)),
        workspace_trust: trust,
        ..Default::default()
    };

    let (plan, st) = run(
        &obj,
        obs(Some(Observation::Known(WorkspaceTrust::Untrusted {
            gap: TrustGap::Unsupported,
            why: "trust it once".into(),
        }))),
    );
    assert!(plan.effects.is_empty());
    assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::False);
    assert_eq!(cond(&st, "WorkspaceTrusted").reason, "Unsupported");
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
    let asks = cond(&st, "NeedsAttention").message.clone();
    assert!(
        asks.starts_with("trust it once")
            && asks.contains("terminal of Task t, for example in thurbox"),
        "{asks}"
    );
    assert_eq!(st.not_before, Some(NOW + RETRY_DELAY_MS));
    assert_eq!(st.brief_sends, 0, "a held brief is not an attempt");

    let (plan, st) = run(&obj, obs(Some(Observation::unknown("unreadable"))));
    assert!(plan.effects.is_empty());
    assert_eq!(
        cond(&st, "WorkspaceTrusted").status,
        ConditionStatus::Unknown
    );
    assert_eq!(st.not_before, None, "asked again on the next pass");
    assert!(st.conditions.iter().all(|c| c.type_ != "NeedsAttention"));

    let (plan, _) = run(&obj, obs(None));
    assert!(plan.effects.is_empty());

    let (_, held) = run(
        &obj,
        obs(Some(Observation::Known(WorkspaceTrust::Untrusted {
            gap: TrustGap::Mismatch,
            why: "another session".into(),
        }))),
    );
    assert_eq!(cond(&held, "NeedsAttention").message, "another session");
    let later = task(true, Some(held));
    let (plan, st) = run_at(&later, obs(trusted()), NOW + RETRY_DELAY_MS);
    assert_eq!(plan.effects.len(), 1);
    assert_eq!(plan.effects[0].key, "task/t/u7/brief");
    assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::True);
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
}

#[test]
fn a_brief_held_for_trust_holds_the_inbox_with_it() {
    let obj = spawned(|st| st.inbox = vec![entry("task/t/u7/send/1")]);
    for trust in [
        None,
        Some(Observation::unknown("unreadable")),
        Some(Observation::Known(WorkspaceTrust::Untrusted {
            gap: TrustGap::Unsupported,
            why: "trust it once".into(),
        })),
    ] {
        let (plan, _) = run(
            &obj,
            Observations {
                find: live(),
                ready: Some(Observation::Known(true)),
                workspace_trust: trust.clone(),
                ..Default::default()
            },
        );
        assert!(
            plan.effects.is_empty(),
            "nothing reaches an untrusted session before its brief: {trust:?}"
        );
    }
}

#[test]
fn an_interactive_agent_that_asks_for_trust_raises_attention_and_holds_the_inbox() {
    const KEY: &str = "task/t/u7/send/1";
    let untrusted = || {
        Some(Observation::Known(WorkspaceTrust::Untrusted {
            gap: TrustGap::Unsupported,
            why: "trust it once".into(),
        }))
    };
    let obs = |trust| Observations {
        ready: Some(Observation::Known(true)),
        workspace_trust: trust,
        ..pause_obs(working(), Observation::Known(false))
    };

    let (plan, st) = run(&interactive(|_| {}), obs(untrusted()));
    assert!(plan.effects.is_empty());
    assert_eq!(cond(&st, "WorkspaceTrusted").reason, "Unsupported");
    let asks = cond(&st, "NeedsAttention");
    assert_eq!(asks.reason, "WorkspaceUntrusted");
    assert!(
        asks.message.contains("terminal of Task t") && !asks.message.contains("brief"),
        "{asks:?}"
    );
    assert!(st.conditions.iter().all(|c| c.type_ != "MessageHeld"));
    assert_eq!(st.not_before, None, "asked again on the next pass");

    let waiting = interactive(|st| st.inbox = vec![entry(KEY)]);
    let (plan, st) = run(&waiting, obs(untrusted()));
    assert!(plan.effects.is_empty(), "nothing is typed into the dialog");
    assert_eq!(cond(&st, "MessageHeld").status, ConditionStatus::True);
    assert_eq!(cond(&st, "MessageHeld").reason, "DialogOpen");
    assert!(st.delivery_attempts.is_empty() && st.inbox.len() == 1);

    let answered = with_status(&waiting, &st);
    let (plan, st) = run(&answered, obs(trusted()));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, KEY);
    assert!(after_dialog(&plan));
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
    assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::True);
}

#[test]
fn an_interactive_agent_that_asks_for_trust_is_still_paused_on_request() {
    let obj = interactive(|st| st.pause_requested_at = Some(NOW - 5));
    let (plan, _) = run(
        &obj,
        Observations {
            workspace_trust: Some(Observation::Known(WorkspaceTrust::Untrusted {
                gap: TrustGap::Unsupported,
                why: "trust it once".into(),
            })),
            ..pause_obs(working(), Observation::Known(false))
        },
    );
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].action, Action::Pause { session: session() });
}

#[test]
fn a_screen_without_a_dialog_ends_the_attention_for_trust() {
    let mut asks = interactive(|_| {});
    asks.spec["harness"] = json!("codex");
    let (_, st) = run(
        &asks,
        Observations {
            workspace_trust: Some(Observation::Known(WorkspaceTrust::Untrusted {
                gap: TrustGap::Unsupported,
                why: "trust it once".into(),
            })),
            ..pause_obs(working(), Observation::Known(false))
        },
    );
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
    let asked = with_status(&asks, &st);
    let after_screen = |text: &str| {
        run(
            &asked,
            Observations {
                ready: Some(Observation::unknown("no report yet")),
                workspace_trust: Some(Observation::unknown("no report yet")),
                screen: Some(Observation::Known(Some(fleet_api::screen::Screen {
                    text: text.into(),
                    title: "codex".into(),
                }))),
                ..pause_obs(working(), Observation::Known(false))
            },
        )
    };
    let after = |text: &str| cond(&after_screen(text).1, "NeedsAttention").status;
    assert_eq!(
        after("› Ask Codex to do anything\n  ? for shortcuts"),
        ConditionStatus::False
    );
    assert_eq!(after("loading"), ConditionStatus::True);
    let (_, st) = after_screen("› Ask Codex to do anything\n  ? for shortcuts");
    assert_eq!(
        cond(&st, "WorkspaceTrusted").status,
        ConditionStatus::Unknown
    );
}

fn asks_for_trust() -> Observations {
    Observations {
        workspace_trust: Some(Observation::Known(WorkspaceTrust::Untrusted {
            gap: TrustGap::Unsupported,
            why: "trust it once".into(),
        })),
        ..pause_obs(not_asked(), Observation::Known(false))
    }
}

fn trust_answered() -> Observations {
    Observations {
        workspace_trust: trusted(),
        ..pause_obs(working(), Observation::Known(false))
    }
}

fn concluded_with(inbox: &[&str], extra: impl FnOnce(&mut TaskStatus)) -> Object {
    briefed_with(inbox, |st| {
        st.phase = Phase::Concluded;
        st.result =
            Some(serde_json::from_value(json!({"outcome": "shipped", "generation": 1})).unwrap());
        st.session_checked_at = Some(NOW);
        extra(st);
    })
}

fn asks_to_trust(obj: &Object) -> bool {
    probes(obj)
        .iter()
        .any(|p| matches!(p, Probe::WorkspaceTrust { .. }))
}

#[test]
fn a_resumed_agent_that_asks_for_trust_raises_attention_once_and_holds_the_inbox() {
    const KEY: &str = "task/t/u7/send/1";
    for waiting in [briefed_with(&[KEY], |_| {}), concluded_with(&[KEY], |_| {})] {
        assert!(asks_to_trust(&waiting));
        let (plan, st) = run(&waiting, asks_for_trust());
        assert!(plan.effects.is_empty(), "nothing is typed into the dialog");
        assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::False);
        assert_eq!(cond(&st, "WorkspaceTrusted").reason, "Unsupported");
        let asks = cond(&st, "NeedsAttention");
        assert_eq!(asks.reason, "WorkspaceUntrusted");
        assert!(
            asks.message.contains("terminal of Task t") && !asks.message.contains("brief"),
            "{asks:?}"
        );
        assert_eq!(cond(&st, "MessageHeld").reason, "DialogOpen");
        assert!(st.delivery_attempts.is_empty() && st.inbox.len() == 1);

        let asked = with_status(&waiting, &st);
        let (plan, _) = run_at(&asked, asks_for_trust(), NOW + 1_000);
        assert!(plan.status.is_none(), "the same question is not news");

        let (plan, st) = run(&asked, trust_answered());
        assert_eq!(plan.effects.len(), 1, "{plan:#?}");
        assert_eq!(plan.effects[0].key, KEY);
        assert!(after_dialog(&plan));
        assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
        assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::True);
    }
}

#[test]
fn a_revived_agent_that_asks_for_trust_raises_attention_while_its_catch_up_note_waits() {
    const KEY: &str = "task/t/u7/catchup/1";
    let revived = briefed_with(&[], |st| {
        st.catch_ups = 1;
        st.catch_up = Some(KEY.into());
    });
    let (plan, st) = run(&revived, asks_for_trust());
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
    assert!(cond(&st, "MessageHeld").message.contains(KEY));

    let (plan, _) = run(&with_status(&revived, &st), trust_answered());
    assert_eq!(plan.effects[0].key, KEY);
    assert!(after_dialog(&plan));
}

#[test]
fn an_agent_that_asks_for_trust_after_its_brief_was_sent_raises_attention() {
    const KEY: &str = "task/t/u7/brief";
    let sent = spawned(|st| {
        st.brief_sends = 1;
        st.intents.insert(KEY.into(), intent(NOW - 5));
        st.prompts.insert(KEY.into(), "digest".into());
    });
    let (plan, st) = run(&sent, asks_for_trust());
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
}

#[test]
fn a_question_for_trust_is_followed_until_it_is_gone() {
    let reports = |st: &mut TaskStatus| {
        st.activity = Some(fleet_api::screen::AgentActivity {
            source: fleet_api::screen::Source::Hook,
            rule: None,
            at: NOW,
        });
    };
    assert!(!asks_to_trust(&briefed_with(&[], reports)));
    assert!(probes(&concluded_with(&[], reports)).is_empty());

    for quiet in [briefed_with(&[], reports), concluded_with(&[], reports)] {
        let (_, mut st) = run(&briefed_with(&[], |_| {}), asks_for_trust());
        st.phase = serde_json::from_value(quiet.status["phase"].clone()).unwrap();
        st.result = serde_json::from_value(quiet.status["result"].clone()).unwrap();
        st.session_checked_at = Some(NOW);
        reports(&mut st);
        let asked = with_status(&quiet, &st);
        assert!(asks_to_trust(&asked), "{:?}", st.phase);

        let (_, unread) = run(
            &asked,
            Observations {
                workspace_trust: Some(Observation::unknown("unreadable")),
                ..trust_answered()
            },
        );
        assert_eq!(cond(&unread, "NeedsAttention").reason, "WorkspaceUntrusted");

        let (_, st) = run(&asked, trust_answered());
        assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
        assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::True);
    }
}

fn asked_for_trust(obj: &Object) -> Object {
    let mut asking = obj.clone();
    if asking.status["phase"] == "Concluded" {
        asking.status["phase"] = json!("Briefed");
        asking.status["result"] = json!(null);
    }
    let (_, st) = run(&asking, asks_for_trust());
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
    let mut asked = with_status(obj, &st);
    asked.status["phase"] = obj.status["phase"].clone();
    asked.status["result"] = obj.status["result"].clone();
    asked
}

#[test]
fn an_entry_given_up_on_asks_for_attention_again_after_the_trust_answer() {
    const KEY: &str = "task/t/u7/send/1";
    let queued = EffectOutcome::Queued {
        why: "nobody reads it".into(),
    };
    let refused = EffectOutcome::Failed { why: "busy".into() };
    for (outcome, reason) in [
        (Observation::Known(queued), "DeliveryQueued"),
        (Observation::Known(refused), "DeliveryFailed"),
        (Observation::unknown("timed out"), "DeliveryUnconfirmed"),
    ] {
        let given_up = |st: &mut TaskStatus| {
            st.inbox = vec![entry(KEY)];
            st.receipts
                .insert(KEY.into(), receipt("brief", outcome.clone()));
            st.delivery_attempts.insert(
                KEY.into(),
                fleet_api::inbox::DeliveryAttempt {
                    sends: 1,
                    failed: true,
                    ..Default::default()
                },
            );
            fleet_api::condition::set_condition(
                &mut st.conditions,
                "NeedsAttention",
                ConditionStatus::True,
                reason,
                "",
                1,
                NOW - 5,
            );
        };
        for obj in [
            briefed_with(&[], given_up),
            concluded_with(&[], given_up),
            interactive(given_up),
        ] {
            let asked = asked_for_trust(&obj);
            for after in [
                trust_answered(),
                pause_obs(not_asked(), Observation::Known(true)),
            ] {
                let (_, st) = run(&asked, after);
                let attention = cond(&st, "NeedsAttention");
                assert_eq!(attention.status, ConditionStatus::True);
                assert_eq!(attention.reason, reason);
                assert!(
                    attention.message.contains(KEY) && attention.message.contains("--drop"),
                    "{attention:?}"
                );
            }
        }
    }
}

#[test]
fn a_session_seen_stopped_or_gone_asks_for_trust_no_more_and_an_unread_one_still_does() {
    let paused = || pause_obs(not_asked(), Observation::Known(true));
    let gone = || Observations {
        find: Some(Observation::Known(None)),
        ..Default::default()
    };
    let unread = || Observations {
        find: Some(Observation::unknown("unreadable")),
        lost: Some(Observation::unknown("unreadable")),
        workspace_trust: Some(Observation::unknown("unreadable")),
        ..pause_obs(not_asked(), not_asked())
    };
    for obj in [
        briefed_with(&[], |_| {}),
        concluded_with(&[], |_| {}),
        interactive(|_| {}),
    ] {
        let asked = asked_for_trust(&obj);
        for stopped in [paused(), gone(), lost_obs(true)] {
            let (_, st) = run(&asked, stopped);
            let trust = cond(&st, "WorkspaceTrusted");
            assert_eq!(trust.status, ConditionStatus::Unknown, "{:?}", st.phase);
            assert_eq!(trust.reason, "TrustUnknown");
            let attention = cond(&st, "NeedsAttention");
            assert!(
                attention.reason != "WorkspaceUntrusted",
                "{:?}: {attention:?}",
                st.phase
            );
            if st.phase == Phase::Concluded {
                assert!(
                    probes(&with_status(&obj, &st)).is_empty(),
                    "at rest again: {:#?}",
                    st.conditions
                );
            }
        }
        let (_, st) = run(&asked, unread());
        assert_eq!(cond(&st, "WorkspaceTrusted").status, ConditionStatus::False);
        assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
    }
}

fn signals(state: Option<State>) -> Option<Observation<Reported>> {
    Some(match state {
        Some(state) => Observation::Known(Reported {
            state: Some(state),
            ..Reported::default()
        }),
        None => Observation::unknown("unreadable"),
    })
}

fn just_started_again(how: &str) -> Object {
    const LONG_AGO: u64 = 1_000;
    let (action, outcome) = match how {
        "resume" => ("resume", EffectOutcome::Resumed),
        "revive" => ("revive", EffectOutcome::Revived),
        _ => ("restart", EffectOutcome::Restarted),
    };
    concluded_with(&[], |st| {
        let key = format!("task/t/u7/{action}/1");
        st.intents.insert(key.clone(), effect_intent(action));
        st.receipts
            .insert(key, receipt(action, Observation::Known(outcome)));
        st.activity = Some(fleet_api::screen::AgentActivity {
            source: fleet_api::screen::Source::Hook,
            rule: None,
            at: LONG_AGO,
        });
        let condition = match how {
            "resume" => {
                st.resumes = 1;
                "Paused"
            }
            "revive" => {
                st.revivals = 1;
                st.revive_attempts = 1;
                "SessionLost"
            }
            _ => {
                st.restarts = 1;
                st.restart_requested = Some(fleet_api::task::RestartRequest {
                    at: NOW - 20,
                    fresh: false,
                });
                st.restart_request_answered = st.restart_requested;
                "Restarted"
            }
        };
        fleet_api::condition::set_condition(
            &mut st.conditions,
            condition,
            ConditionStatus::True,
            "",
            "",
            1,
            LONG_AGO,
        );
    })
}

fn due_at_rest(obj: &Object, now: u64) -> bool {
    fleet_controllers::task::due_at_rest(obj, now)
}

#[test]
fn a_concluded_agent_started_again_is_watched_until_it_reports_or_asks() {
    for how in ["resume", "revive", "restart"] {
        for harness in ["claude-code", "codex"] {
            for read in [Some(State::Started), None] {
                let mut obj = just_started_again(how);
                obj.spec["harness"] = json!(harness);
                let starting = || Observations {
                    signals: signals(read),
                    workspace_trust: Some(Observation::unknown("nothing on the screen yet")),
                    ..pause_obs(not_asked(), Observation::Known(false))
                };
                let (_, st) = run(&obj, starting());
                let obj = with_status(&obj, &st);
                assert!(asks_to_trust(&obj), "{how} {harness} {read:?}");
                assert!(due_at_rest(&obj, NOW + 1_000));

                let (_, st) = run_at(&obj, starting(), NOW + 1_000);
                let obj = with_status(&obj, &st);
                assert!(asks_to_trust(&obj), "an unknown answer is none");
                let (_, silent) = run_at(&obj, starting(), NOW + 61_000);
                assert!(
                    !due_at_rest(&with_status(&obj, &silent), NOW + 61_000),
                    "{how} {harness}: an agent that never reports is left at rest"
                );

                let asking = Observations {
                    signals: signals(read),
                    ..asks_for_trust()
                };
                let (plan, st) = run_at(&obj, asking, NOW + 2_000);
                assert!(plan.effects.is_empty(), "{plan:#?}");
                assert_eq!(cond(&st, "NeedsAttention").reason, "WorkspaceUntrusted");
                assert!(due_at_rest(&with_status(&obj, &st), NOW + 120_000));
            }
        }
    }
}

#[test]
fn a_concluded_agent_that_reports_after_its_start_is_left_at_rest() {
    for how in ["resume", "restart"] {
        let obj = just_started_again(how);
        let reports = Observations {
            signals: signals(Some(State::Idle)),
            ..pause_obs(idle(), Observation::Known(false))
        };
        let (_, st) = run(&obj, reports);
        let obj = with_status(&obj, &st);
        assert!(probes(&obj).is_empty(), "{how}: {st:#?}");
        assert!(!due_at_rest(&obj, NOW));
    }
}

#[test]
fn no_message_is_held_once_a_concluded_task_has_none_to_deliver() {
    let (_, held) = run(
        &concluded_with(&["task/t/u7/send/1"], |_| {}),
        asks_for_trust(),
    );
    assert_eq!(cond(&held, "MessageHeld").status, ConditionStatus::True);
    let nothing_left = concluded_with(&[], |st| st.conditions = held.conditions.clone());
    for obs in [asks_for_trust(), trust_answered()] {
        let (_, st) = run(&nothing_left, obs);
        assert_eq!(cond(&st, "MessageHeld").status, ConditionStatus::False);
    }
}

#[test]
fn an_interactive_agent_whose_trust_is_unknown_still_gets_its_messages() {
    let obj = interactive(|st| st.inbox = vec![entry("task/t/u7/send/1")]);
    let (plan, st) = run(
        &obj,
        Observations {
            ready: Some(Observation::Known(true)),
            workspace_trust: Some(Observation::unknown("unreadable")),
            ..pause_obs(working(), Observation::Known(false))
        },
    );
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert!(st.conditions.iter().all(|c| c.type_ != "NeedsAttention"));
}

fn lost_obs(lost: bool) -> Observations {
    Observations {
        find: live(),
        lost: Some(Observation::Known(lost)),
        ready: Some(Observation::Known(true)),
        ..Default::default()
    }
}

fn with_status(obj: &Object, st: &TaskStatus) -> Object {
    let mut o = obj.clone();
    o.status = serde_json::to_value(st).unwrap();
    o
}

#[test]
fn a_lost_session_is_revived_once_and_its_worker_resumes_its_brief() {
    let obj = briefed_with(&["task/t/u7/send/1"], |st| {
        st.brief = Some(fleet_api::task::BriefRecord {
            key: "task/t/u7/brief".into(),
            generation: 1,
            recovered: false,
        });
    });
    assert!(probes(&obj).contains(&Probe::Lost { session: session() }));
    let (plan, st) = run(&obj, lost_obs(true));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/revive/1");
    assert!(
        matches!(
            &plan.effects[0].action,
            Action::Revive { session: s, conversation: None, launch }
                if *s == session() && launch.host == s.host && launch.key == s.key
        ),
        "{plan:#?}"
    );
    assert_eq!(st.phase, Phase::Briefed, "never respawned");
    assert_eq!(cond(&st, "SessionLost").status, ConditionStatus::True);
    assert!(st.intents.contains_key("task/t/u7/revive/1"));

    let mut st = st;
    st.receipts.insert(
        "task/t/u7/revive/1".into(),
        receipt("revive", Observation::Known(EffectOutcome::Revived)),
    );
    let (plan, st) = run(&with_status(&obj, &st), lost_obs(false));
    assert_eq!(cond(&st, "SessionLost").reason, "Revived");
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/catchup/1"));
    assert_eq!(
        st.revive_attempts, 1,
        "a window back for 10 ms is no recovery"
    );
    let revived_at = st.receipts["task/t/u7/revive/1"].at;
    let (_, later) = run_at(
        &with_status(&obj, &st),
        lost_obs(false),
        revived_at + RETRY_DELAY_MS,
    );
    assert_eq!(later.revive_attempts, 0, "back for {RETRY_DELAY_MS} ms");
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/catchup/1");
    let Action::Brief { text, .. } = &plan.effects[0].action else {
        panic!("{plan:#?}")
    };
    assert!(
        text.contains("restarted") && text.contains("generation 1"),
        "{text}"
    );
    assert!(text.ends_with("do it"), "the brief again: {text}");
    assert!(st.inbox.len() == 1, "the inbox waits for the note");

    let mut st = st;
    st.receipts.insert(
        "task/t/u7/catchup/1".into(),
        receipt(
            "brief",
            Observation::Known(EffectOutcome::Delivered {
                already: false,
                via: None,
                may_hold: false,
            }),
        ),
    );
    let mut obs = lost_obs(false);
    obs.signals = Some(Observation::Known(fleet_api::signal::Reported {
        prompts: [(fleet_api::signal::prompt_digest(text), NOW + RETRY_DELAY_MS)].into(),
        ..Default::default()
    }));
    let (plan, st) = run(&with_status(&obj, &st), obs);
    assert_eq!(st.catch_up, None);
    assert!(!st.receipts.contains_key("task/t/u7/catchup/1"));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/send/1");
    assert_eq!(st.brief.as_ref().unwrap().generation, 1);
}

#[test]
fn a_held_task_is_not_revived_and_unknown_is_not_lost() {
    let obj = task(
        false,
        Some({
            let mut st: TaskStatus =
                serde_json::from_value(briefed_with(&[], |_| {}).status).unwrap();
            st.phase = Phase::Briefed;
            st
        }),
    );
    let (plan, st) = run(&obj, lost_obs(true));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "SessionLost").status, ConditionStatus::True);

    let obj = briefed_with(&[], |_| {});
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            lost: Some(Observation::unknown("cannot tell")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(st.conditions.iter().all(|c| c.type_ != "SessionLost"));
}

#[test]
fn a_conversation_from_the_spec_that_cannot_resume_gives_way_to_a_new_one() {
    let mut obj = briefed_with(&[], |st| {
        st.conversation = Some("old".into());
        st.brief = Some(fleet_api::task::BriefRecord {
            key: "task/t/u7/brief".into(),
            generation: 1,
            recovered: false,
        });
    });
    obj.spec["resumeConversation"] = json!("old");
    let lost_obs = |lost| Observations {
        signals: says(9, "Testing").signals,
        ..lost_obs(lost)
    };
    let mut now = NOW;
    for attempt in 1..=MAX_ATTEMPTS {
        let (plan, st) = run_at(&obj, lost_obs(true), now);
        assert_eq!(plan.effects[0].key, format!("task/t/u7/revive/{attempt}"));
        assert_eq!(st.doing, doing(9, "Testing"));
        assert!(
            matches!(&plan.effects[0].action, Action::Revive { conversation: Some(c), .. } if c == "old"),
            "{plan:#?}"
        );
        let mut st = st;
        st.receipts.insert(
            plan.effects[0].key.clone(),
            Receipt {
                action: "revive".into(),
                at: now,
                outcome: Observation::Known(EffectOutcome::Revived),
            },
        );
        obj = with_status(&obj, &st);
        now += RETRY_DELAY_MS;
    }
    let (plan, st) = run_at(&obj, lost_obs(true), now);
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert!(
        matches!(
            &plan.effects[0].action,
            Action::Revive {
                conversation: None,
                ..
            }
        ),
        "{plan:#?}"
    );
    assert_eq!(st.conversation, None);
    assert_eq!((st.doing.clone(), st.retired_doing), (None, 9));
    assert_eq!(st.retired_conversation.as_deref(), Some("old"));
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/rebrief/1"));
    assert_eq!(cond(&st, "Restarted").reason, "Fresh");
    assert_eq!(cond(&st, "NeedsAttention").reason, "CannotResume");
    assert_ne!(cond(&st, "SessionLost").reason, "CannotResume");
}

#[test]
fn a_conversation_from_the_spec_the_agent_reported_is_never_given_up() {
    let mut obj = briefed_with(&[], |_| {});
    obj.spec["resumeConversation"] = json!("old");
    let reported = fleet_api::signal::Reported {
        conversation: Some("old".into()),
        ..Default::default()
    };
    let (_, st) = run(
        &obj,
        Observations {
            find: live(),
            signals: Some(Observation::Known(reported)),
            ..Default::default()
        },
    );
    assert_eq!(st.conversation.as_deref(), Some("old"));
    obj = with_status(&obj, &st);
    let mut now = NOW;
    for _ in 1..=MAX_ATTEMPTS {
        let (plan, st) = run_at(&obj, lost_obs(true), now);
        let mut st = st;
        st.receipts.insert(
            plan.effects[0].key.clone(),
            Receipt {
                action: "revive".into(),
                at: now,
                outcome: Observation::Known(EffectOutcome::Revived),
            },
        );
        obj = with_status(&obj, &st);
        now += RETRY_DELAY_MS;
    }
    let (plan, st) = run_at(&obj, lost_obs(true), now);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.conversation.as_deref(), Some("old"));
    assert_eq!(cond(&st, "SessionLost").reason, "CannotResume");
}

#[test]
fn revives_wait_between_attempts_and_stop_once_the_session_cannot_resume() {
    let mut obj = briefed_with(&[], |_| {});
    let mut now = NOW;
    for attempt in 1..=MAX_ATTEMPTS {
        let (plan, st) = run_at(&obj, lost_obs(true), now);
        assert_eq!(plan.effects.len(), 1, "attempt {attempt}: {plan:#?}");
        assert_eq!(plan.effects[0].key, format!("task/t/u7/revive/{attempt}"));
        let mut st = st;
        st.receipts.insert(
            plan.effects[0].key.clone(),
            Receipt {
                action: "revive".into(),
                at: now,
                outcome: Observation::Known(EffectOutcome::Revived),
            },
        );
        obj = with_status(&obj, &st);
        let (plan, st) = run_at(&obj, lost_obs(true), now + 1);
        assert!(plan.effects.is_empty(), "{plan:#?}");
        assert_eq!(st.not_before, Some(now + RETRY_DELAY_MS));
        obj = with_status(&obj, &st);
        now += RETRY_DELAY_MS;
    }
    let (plan, st) = run_at(&obj, lost_obs(true), now);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "SessionLost").reason, "CannotResume");
    assert_eq!(cond(&st, "NeedsAttention").reason, "CannotResume");
    let obj = with_status(&obj, &st);
    let (plan, _) = run_at(&obj, lost_obs(true), now + RETRY_DELAY_MS);
    assert!(plan.effects.is_empty(), "revived no more: {plan:#?}");
    let (_, st) = run_at(&obj, lost_obs(false), now);
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
    assert_eq!(cond(&st, "SessionLost").status, ConditionStatus::False);
}

#[test]
fn an_agent_that_exits_right_after_each_revive_still_ends_in_cannot_resume() {
    let tick = 2_000;
    let mut obj = briefed_with(&[], |_| {});
    let mut revived_at: Vec<u64> = Vec::new();
    let mut now = NOW;
    while now < NOW + 10 * RETRY_DELAY_MS {
        let (plan, mut st) = run_at(&obj, lost_obs(true), now);
        let revives: Vec<_> = plan
            .effects
            .iter()
            .filter(|e| matches!(e.action, Action::Revive { .. }))
            .collect();
        if let [revive] = revives.as_slice() {
            revived_at.push(now);
            st.receipts.insert(
                revive.key.clone(),
                Receipt {
                    action: "revive".into(),
                    at: now,
                    outcome: Observation::Known(EffectOutcome::Revived),
                },
            );
            obj = with_status(&obj, &st);
            let (_, st) = run_at(&obj, lost_obs(false), now + 1);
            obj = with_status(&obj, &st);
        } else {
            obj = with_status(&obj, &st);
        }
        now += tick;
    }
    assert!(
        revived_at.len() as u32 <= MAX_ATTEMPTS,
        "{} revives: {revived_at:?}",
        revived_at.len()
    );
    assert!(
        revived_at.windows(2).all(|w| w[1] - w[0] >= RETRY_DELAY_MS),
        "revived sooner than {RETRY_DELAY_MS} ms apart: {revived_at:?}"
    );
    let st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    assert_eq!(cond(&st, "SessionLost").reason, "CannotResume");
    assert_eq!(cond(&st, "NeedsAttention").reason, "CannotResume");
}

#[test]
fn a_revive_that_never_started_the_agent_is_retried_not_counted() {
    let mut obj = briefed_with(&[], |_| {});
    let mut now = NOW;
    for attempt in 1..=MAX_ATTEMPTS + 1 {
        let (plan, mut st) = run_at(&obj, lost_obs(true), now);
        assert_eq!(plan.effects.len(), 1, "attempt {attempt}: {plan:#?}");
        st.receipts.insert(
            plan.effects[0].key.clone(),
            Receipt {
                action: "revive".into(),
                at: now,
                outcome: Observation::unknown("the signal file could not be written"),
            },
        );
        obj = with_status(&obj, &st);
        now += RETRY_DELAY_MS;
    }
    let (_, st) = run_at(&obj, lost_obs(true), now);
    assert_eq!(cond(&st, "SessionLost").reason, "WindowGone", "{st:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "ReviveFailed");
    let (_, st) = run_at(&with_status(&obj, &st), lost_obs(false), now);
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
}

#[test]
fn a_view_request_waits_out_a_lost_check_that_could_not_tell() {
    let obj = briefed_with(&[], |st| {
        st.phase = Phase::Concluded;
        st.result =
            Some(serde_json::from_value(json!({"outcome": "shipped", "generation": 1})).unwrap());
        st.session_checked_at = Some(NOW - 10);
        st.wake_requested_at = Some(NOW - 5);
    });
    let (plan, st) = run(
        &obj,
        Observations {
            find: live(),
            lost: Some(Observation::unknown("cannot tell")),
            ..Default::default()
        },
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(
        st.session_checked_at,
        Some(NOW - 10),
        "the request stays pending"
    );
    let (plan, st) = run(&with_status(&obj, &st), lost_obs(true));
    assert!(
        plan.effects
            .iter()
            .any(|e| matches!(e.action, Action::Revive { .. })),
        "{plan:#?}"
    );
    assert_eq!(st.session_checked_at, Some(NOW));
}

#[test]
fn a_session_lost_before_its_brief_is_revived_and_briefed_once() {
    let obj = spawned(|_| {});
    let (plan, st) = run(&obj, lost_obs(true));
    assert_eq!(plan.effects.len(), 1);
    assert!(matches!(plan.effects[0].action, Action::Revive { .. }));
    let (plan, st) = run(
        &with_status(&obj, &st),
        Observations {
            workspace_trust: trusted(),
            ..lost_obs(false)
        },
    );
    assert_eq!(st.catch_up, None, "no note: the brief itself is still owed");
    assert_eq!(plan.effects.len(), 1);
    assert_eq!(plan.effects[0].key, "task/t/u7/brief");
}

const PAUSE_AFTER: u64 = 60_000;

fn pausable(inbox: &[&str], extra: impl FnOnce(&mut TaskStatus)) -> Object {
    let mut obj = briefed_with(inbox, |st| {
        st.brief = Some(fleet_api::task::BriefRecord {
            key: "task/t/u7/brief".into(),
            generation: 1,
            recovered: false,
        });
        st.conversation = Some("conv-1".into());
        extra(st);
    });
    obj.spec["pauseAfterMs"] = json!(PAUSE_AFTER);
    obj
}

fn set_paused(st: &mut TaskStatus, reason: &str) {
    fleet_api::condition::set_condition(
        &mut st.conditions,
        "Paused",
        ConditionStatus::True,
        reason,
        "",
        1,
        NOW - 100,
    );
}

fn pause_obs(activity: Observation<Activity>, paused: Observation<bool>) -> Observations {
    let signals = match &activity {
        Observation::Known(activity) => Observation::Known(Reported {
            state: Some(match activity {
                Activity::Idle => State::Idle,
                Activity::Active => State::Working,
            }),
            ..Reported::default()
        }),
        Observation::Unknown { why } => Observation::unknown(why.clone()),
    };
    Observations {
        signals: Some(signals),
        find: live(),
        lost: Some(Observation::Known(false)),
        paused: Some(paused),
        activity: Some(activity),
        ready: Some(Observation::Known(true)),
        ..Default::default()
    }
}

fn idle() -> Observation<Activity> {
    Observation::Known(Activity::Idle)
}

fn not_asked<T>() -> Observation<T> {
    Observation::unknown("not asked")
}

fn effect_intent(action: &str) -> fleet_api::plan::Intent {
    fleet_api::plan::Intent {
        action: action.into(),
        at: NOW - 10,
        generation: 1,
    }
}

#[test]
fn only_a_known_idle_lasting_pause_after_ms_pauses() {
    let obj = pausable(&[], |_| {});
    assert!(probes(&obj).contains(&Probe::Activity { session: session() }));
    let (plan, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.idle_since, Some(NOW));

    for activity in [
        Observation::unknown("cannot tell"),
        Observation::Known(Activity::Active),
    ] {
        let later = NOW + PAUSE_AFTER;
        let (plan, after) = run_at(
            &with_status(&obj, &st),
            pause_obs(activity, Observation::Known(false)),
            later,
        );
        assert!(plan.effects.is_empty(), "{plan:#?}");
        assert_eq!(after.idle_since, None);
    }

    let (plan, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(idle(), Observation::Known(false)),
        NOW + PAUSE_AFTER,
    );
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/pause/1");
    assert_eq!(plan.effects[0].action, Action::Pause { session: session() });
    assert!(st.intents.contains_key("task/t/u7/pause/1"));

    let (plan, _) = run(
        &pausable(&[], |st| st.idle_since = Some(0)),
        pause_obs(idle(), Observation::unknown("cannot tell")),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    let plain = briefed_with(&[], |st| st.idle_since = Some(0));
    assert!(probes(&plain).contains(&Probe::Activity { session: session() }));
    let (plan, _) = run(&plain, pause_obs(idle(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
}

fn pause_requested(inbox: &[&str], extra: impl FnOnce(&mut TaskStatus)) -> Object {
    let mut obj = pausable(inbox, |st| {
        st.pause_requested_at = Some(NOW - 5);
        extra(st);
    });
    obj.spec.as_object_mut().unwrap().remove("pauseAfterMs");
    obj
}

fn working() -> Observation<Activity> {
    Observation::Known(Activity::Active)
}

#[test]
fn a_pause_request_pauses_a_working_session_with_no_pause_setting() {
    let obj = pause_requested(&[], |_| {});
    assert!(probes(&obj).contains(&Probe::Paused { session: session() }));
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/pause/1");
    assert_eq!(plan.effects[0].action, Action::Pause { session: session() });

    let mut st = st;
    st.receipts.insert(
        "task/t/u7/pause/1".into(),
        Receipt {
            action: "pause".into(),
            at: NOW,
            outcome: Observation::Known(EffectOutcome::Paused),
        },
    );
    let (plan, st) = run(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(true)),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "Paused").status, ConditionStatus::True);
    assert_eq!(cond(&st, "Paused").reason, "Requested");
    let (plan, _) = run_at(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(true)),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "honoured once: {plan:#?}");
}

#[test]
fn a_concluded_task_at_rest_is_watched_for_its_pause_request() {
    let obj = pause_requested(&[], |st| {
        st.phase = Phase::Concluded;
        st.session_checked_at = Some(NOW);
        st.result =
            Some(serde_json::from_value(json!({"outcome": "shipped", "generation": 1})).unwrap());
    });
    assert!(fleet_controllers::task::due_at_rest(&obj, NOW));
    assert!(probes(&obj).contains(&Probe::Paused { session: session() }));
    let (plan, _) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/pause/1");
}

#[test]
fn a_pause_request_waits_while_a_pause_would_cut_something_short() {
    let cases: Vec<(&str, Object, Observations)> = vec![
        (
            "an entry to deliver",
            pause_requested(&["task/t/u7/send/1"], |_| {}),
            pause_obs(working(), Observation::Known(false)),
        ),
        (
            "a session not proven running",
            pause_requested(&[], |_| {}),
            pause_obs(working(), Observation::unknown("cannot tell")),
        ),
        (
            "a conversation never reported",
            pause_requested(&[], |st| st.conversation = None),
            pause_obs(working(), Observation::Known(false)),
        ),
        (
            "a session already paused",
            pause_requested(&[], |st| set_paused(st, "Idle")),
            pause_obs(working(), Observation::Known(true)),
        ),
        (
            "a held Task",
            {
                let mut held = pause_requested(&[], |_| {});
                held.spec["dispatch"] = json!(false);
                held
            },
            pause_obs(working(), Observation::Known(false)),
        ),
        (
            "a harness Fleet cannot resume",
            {
                let mut aider = pause_requested(&[], |_| {});
                aider.spec["harness"] = json!("aider");
                aider
            },
            pause_obs(working(), Observation::Known(false)),
        ),
    ];
    for (why, obj, obs) in cases {
        let (plan, st) = run(&obj, obs);
        assert!(
            plan.effects
                .iter()
                .all(|e| !matches!(e.action, Action::Pause { .. })),
            "{why}: {plan:#?}"
        );
        assert!(
            st.conditions
                .iter()
                .all(|c| c.type_ != "NeedsAttention" || c.status != ConditionStatus::True),
            "{why}: {st:#?}"
        );
        assert_eq!(st.pause_requested_at, Some(NOW - 5), "{why}: still pending");
    }
}

fn pause_requested_if_idle(inbox: &[&str]) -> Object {
    pause_requested(inbox, |st| st.pause_only_if_idle = true)
}

fn asks_for_a_pause(plan: &fleet_api::plan::Plan) -> bool {
    plan.effects
        .iter()
        .any(|e| matches!(e.action, Action::Pause { .. }))
}

#[test]
fn a_pause_request_for_an_idle_agent_pauses_an_idle_one() {
    let obj = pause_requested_if_idle(&[]);
    let (plan, _) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert!(asks_for_a_pause(&plan), "{plan:#?}");
}

#[test]
fn a_pause_request_for_an_idle_agent_is_over_once_it_works_or_has_an_entry() {
    let runs = || Observation::Known(false);
    for (why, obj, activity, paused) in [
        ("it works", pause_requested_if_idle(&[]), working(), runs()),
        (
            "cannot tell",
            pause_requested_if_idle(&[]),
            Observation::unknown("cannot tell"),
            runs(),
        ),
        (
            "cannot tell whether it runs",
            pause_requested_if_idle(&[]),
            idle(),
            Observation::unknown("cannot tell"),
        ),
        (
            "an entry waits",
            pause_requested_if_idle(&["task/t/u7/send/1"]),
            idle(),
            runs(),
        ),
        (
            "an entry given up on may still arrive",
            pause_requested(&["task/t/u7/send/1"], |st| {
                st.pause_only_if_idle = true;
                st.delivery_attempts.insert(
                    "task/t/u7/send/1".into(),
                    fleet_api::inbox::DeliveryAttempt {
                        failed: true,
                        ..Default::default()
                    },
                );
            }),
            idle(),
            runs(),
        ),
    ] {
        let (plan, st) = run(&obj, pause_obs(activity, paused));
        assert!(!asks_for_a_pause(&plan), "{why}: {plan:#?}");
        assert_eq!(st.pause_request_answered, Some(NOW - 5), "{why}");
        let mut st = st;
        st.inbox.clear();
        let (plan, _) = run_at(
            &with_status(&obj, &st),
            pause_obs(idle(), Observation::Known(false)),
            NOW + 1,
        );
        assert!(!asks_for_a_pause(&plan), "{why}, later: {plan:#?}");
    }
}

#[test]
fn a_pause_request_for_an_idle_codex_needs_a_screen_that_shows_it_idle() {
    use fleet_api::screen::Screen;
    let shows = |title: &str, text: &str| {
        Some(Observation::Known(Some(Screen {
            text: text.into(),
            title: title.into(),
        })))
    };
    let composer = "  ? for shortcuts\n";
    for (why, screen, pauses) in [
        ("it works", shows("⠹ codex", composer), false),
        (
            "it asks for approval",
            shows("[ . ] Action Required | codex", composer),
            false,
        ),
        ("no rule matches", shows("codex", "a pager\n"), false),
        ("no screen", Some(Observation::Known(None)), false),
        (
            "cannot tell",
            Some(Observation::unknown("capture timed out")),
            false,
        ),
        ("nobody looked", None, false),
        ("it is idle", shows("codex", composer), true),
    ] {
        let mut codex = pause_requested_if_idle(&[]);
        codex.spec["harness"] = json!("codex");
        let observed = Observations {
            screen,
            ..pause_obs(idle(), Observation::Known(false))
        };
        let (plan, st) = run(&codex, observed);
        assert_eq!(asks_for_a_pause(&plan), pauses, "{why}: {plan:#?}");
        assert_eq!(st.pause_request_answered, Some(NOW - 5), "{why}");
    }
}

#[test]
fn a_held_concluded_task_answers_a_pause_request_for_an_idle_agent_at_once() {
    let mut held = pause_requested(&[], |st| {
        st.pause_only_if_idle = true;
        st.phase = Phase::Concluded;
        st.session_checked_at = Some(NOW);
        st.result =
            Some(serde_json::from_value(json!({"outcome": "shipped", "generation": 1})).unwrap());
    });
    held.spec["dispatch"] = json!(false);
    assert!(fleet_controllers::task::due_at_rest(&held, NOW));
    let (plan, st) = run(&held, Observations::default());
    assert!(!asks_for_a_pause(&plan), "{plan:#?}");
    assert_eq!(st.pause_request_answered, Some(NOW - 5));

    let mut answered = with_status(&held, &st);
    assert!(!fleet_controllers::task::due_at_rest(&answered, NOW));
    answered.spec["dispatch"] = json!(true);
    let (plan, _) = run(&answered, pause_obs(idle(), Observation::Known(false)));
    assert!(!asks_for_a_pause(&plan), "{plan:#?}");
}

#[test]
fn a_pause_for_an_idle_agent_without_its_receipt_is_read_back_and_never_repeated() {
    let obj = pause_requested_if_idle(&[]);
    let (_, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    let in_flight = with_status(&obj, &st);
    let intent = "task/t/u7/pause/1";

    let (plan, st) = run_at(
        &in_flight,
        pause_obs(idle(), Observation::unknown("cannot tell")),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(st.intents.contains_key(intent), "still in flight");

    let (plan, st) = run_at(
        &in_flight,
        pause_obs(idle(), Observation::Known(false)),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(!st.intents.contains_key(intent));
    assert_eq!(cond(&st, "Paused").reason, "PauseFailed");

    let (plan, st) = run_at(
        &in_flight,
        pause_obs(not_asked(), Observation::Known(true)),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(!st.intents.contains_key(intent));
    assert_eq!(cond(&st, "Paused").reason, "Requested");
    assert_eq!(cond(&st, "Paused").last_transition_time, NOW + 1);
}

#[test]
fn a_pause_in_flight_ends_when_its_session_is_gone_or_lost() {
    let intent = "task/t/u7/pause/1";
    let obj = pause_requested_if_idle(&[]);
    let (_, asked) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    let in_flight = with_status(&obj, &asked);
    let unread = |find, lost| Observations {
        find,
        lost: Some(lost),
        ..pause_obs(not_asked(), not_asked())
    };

    for (why, find, lost) in [
        (
            "gone",
            Some(Observation::Known(None)),
            Observation::Known(false),
        ),
        ("lost", live(), Observation::Known(true)),
    ] {
        let (plan, st) = run_at(&in_flight, unread(find, lost), NOW + 1);
        assert!(!asks_for_a_pause(&plan), "{why}: {plan:#?}");
        assert!(!st.intents.contains_key(intent), "{why}: {st:#?}");
        assert_eq!(cond(&st, "Paused").status, ConditionStatus::False, "{why}");
        assert_eq!(cond(&st, "Paused").reason, "PauseFailed", "{why}");
    }

    let (_, st) = run_at(&in_flight, unread(Some(not_asked()), not_asked()), NOW + 1);
    assert!(st.intents.contains_key(intent), "unknown ends nothing");
}

#[test]
fn a_deleting_task_answers_a_pause_request_for_an_idle_agent_without_a_pause() {
    let mut obj = pause_requested_if_idle(&[]);
    obj.metadata.deletion_timestamp = Some(NOW - 1);
    let (plan, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert!(!asks_for_a_pause(&plan), "{plan:#?}");
    assert_eq!(st.pause_request_answered, Some(NOW - 5));
}

#[test]
fn an_idle_pause_after_a_refused_request_is_not_shown_as_asked_for() {
    let refused = pausable(&[], |st| {
        st.pause_only_if_idle = true;
        st.pause_requested_at = Some(NOW - 5);
        st.pause_request_answered = Some(NOW - 5);
        st.idle_since = Some(0);
    });
    let (plan, mut st) = run(&refused, pause_obs(idle(), Observation::Known(false)));
    assert!(asks_for_a_pause(&plan), "{plan:#?}");
    st.receipts.insert(
        "task/t/u7/pause/1".into(),
        Receipt {
            action: "pause".into(),
            at: NOW,
            outcome: Observation::Known(EffectOutcome::Paused),
        },
    );
    let (_, st) = run(
        &with_status(&refused, &st),
        pause_obs(not_asked(), Observation::Known(true)),
    );
    assert_eq!(cond(&st, "Paused").reason, "Idle");
}

#[test]
fn a_pause_request_older_than_the_last_resume_or_a_later_wake_asks_nothing() {
    let resumed_since = pause_requested(&[], |st| {
        st.pause_requested_at = Some(NOW - 200);
        fleet_api::condition::set_condition(
            &mut st.conditions,
            "Paused",
            ConditionStatus::False,
            "Resumed",
            "",
            1,
            NOW - 100,
        );
    });
    let (plan, st) = run(
        &resumed_since,
        pause_obs(working(), Observation::Known(false)),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.pause_request_answered, Some(NOW - 200), "overtaken");

    let woken_since = pause_requested(&[], |st| st.wake_requested_at = Some(NOW - 1));
    let (plan, st) = run(
        &woken_since,
        pause_obs(working(), Observation::Known(false)),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.pause_request_answered, Some(NOW - 5), "overtaken");
}

#[test]
fn a_refused_pause_request_is_answered_and_not_tried_again() {
    let obj = pause_requested(&[], |st| {
        st.pauses = 1;
        st.intents
            .insert("task/t/u7/pause/1".into(), effect_intent("pause"));
        st.receipts.insert(
            "task/t/u7/pause/1".into(),
            Receipt {
                action: "pause".into(),
                at: NOW - 10,
                outcome: Observation::Known(EffectOutcome::Failed { why: "no".into() }),
            },
        );
    });
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "Paused").reason, "PauseFailed");
    assert_eq!(cond(&st, "Paused").message, "no");
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(working(), Observation::Known(false)),
        NOW + RETRY_DELAY_MS,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(
        st.conditions
            .iter()
            .all(|c| c.type_ != "NeedsAttention" || c.status != ConditionStatus::True),
        "{st:#?}"
    );

    let after_a_resume = pause_requested(&[], |st| {
        fleet_api::condition::set_condition(
            &mut st.conditions,
            "Paused",
            ConditionStatus::False,
            "Resumed",
            "",
            1,
            NOW - 100,
        );
        st.pauses = 1;
        st.intents
            .insert("task/t/u7/pause/1".into(), effect_intent("pause"));
    });
    let (_, st) = run(
        &after_a_resume,
        pause_obs(working(), Observation::Known(false)),
    );
    assert_eq!(cond(&st, "Paused").reason, "PauseFailed");
    let (plan, _) = run_at(
        &with_status(&after_a_resume, &st),
        pause_obs(working(), Observation::Known(false)),
        NOW + RETRY_DELAY_MS,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
}

#[test]
fn a_session_fleet_cannot_resume_on_its_conversation_is_never_paused() {
    let mut aider = pausable(&[], |st| st.idle_since = Some(0));
    aider.spec["harness"] = json!("aider");
    let (plan, st) = run(&aider, pause_obs(idle(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.idle_since, None);
    let unnamed = pausable(&[], |st| {
        st.idle_since = Some(0);
        st.conversation = None;
    });
    let (plan, _) = run(&unnamed, pause_obs(idle(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
}

#[test]
fn a_pause_without_its_receipt_is_read_back_and_never_repeated() {
    let obj = pausable(&[], |st| {
        st.pauses = 1;
        st.intents
            .insert("task/t/u7/pause/1".into(), effect_intent("pause"));
    });

    let (plan, st) = run(&obj, pause_obs(idle(), Observation::unknown("cannot tell")));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(st.intents.contains_key("task/t/u7/pause/1"));

    let (plan, st) = run(&obj, pause_obs(idle(), Observation::Known(true)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "Paused").status, ConditionStatus::True);
    assert_eq!(cond(&st, "Paused").reason, "Idle");
    assert!(!st.intents.contains_key("task/t/u7/pause/1"));
    assert!(
        st.conditions
            .iter()
            .all(|c| c.type_ != "WorkerGone" && c.type_ != "SessionLost")
    );

    let (plan, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "Paused").reason, "PauseFailed");
    assert!(!st.intents.contains_key("task/t/u7/pause/1"));
    assert_eq!(st.idle_since, Some(NOW), "counted again from this Idle");
}

#[test]
fn a_resume_without_its_receipt_is_read_back_and_retried_only_while_stopped() {
    let obj = pausable(&["task/t/u7/send/1"], |st| {
        set_paused(st, "Idle");
        st.resumes = 1;
        st.resume_attempts = 1;
        st.intents
            .insert("task/t/u7/resume/1".into(), effect_intent("resume"));
    });

    let (plan, st) = run(&obj, pause_obs(not_asked(), Observation::Known(false)));
    assert_eq!(cond(&st, "Paused").status, ConditionStatus::False);
    assert_eq!(cond(&st, "Paused").reason, "Resumed");
    assert_eq!(st.catch_up, None);
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/send/1");
    let Action::Brief { text, .. } = &plan.effects[0].action else {
        panic!("{plan:#?}")
    };
    assert_eq!(text, "message task/t/u7/send/1");

    let (plan, st) = run(&obj, pause_obs(not_asked(), Observation::Known(true)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.not_before, Some(NOW - 10 + RETRY_DELAY_MS));
    let (plan, _) = run_at(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(true)),
        NOW + RETRY_DELAY_MS,
    );
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/resume/2");
    assert!(
        matches!(
            &plan.effects[0].action,
            Action::Resume { session: s, conversation: Some(c), launch }
                if *s == session() && c == "conv-1" && launch.host == s.host && launch.key == s.key
        ),
        "{plan:#?}"
    );

    let (plan, st) = run(
        &obj,
        pause_obs(not_asked(), Observation::unknown("cannot tell")),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(st.intents.contains_key("task/t/u7/resume/1"));
}

#[test]
fn stalled_held_and_deleting_tasks_are_never_resumed() {
    let mut held = pausable(&["task/t/u7/send/1"], |st| set_paused(st, "Idle"));
    held.spec["dispatch"] = json!(false);
    let (plan, _) = run(&held, pause_obs(not_asked(), Observation::Known(true)));
    assert!(plan.effects.is_empty(), "{plan:#?}");

    let stalled = pausable(&["task/t/u7/send/1"], |st| {
        set_paused(st, "Idle");
        st.phase = Phase::Stalled;
    });
    let (plan, _) = run(&stalled, pause_obs(not_asked(), Observation::Known(true)));
    assert!(plan.effects.is_empty(), "{plan:#?}");

    let mut deleting = pausable(&["task/t/u7/send/1"], |st| set_paused(st, "Idle"));
    deleting.metadata.deletion_timestamp = Some(NOW);
    let (plan, _) = run(
        &deleting,
        Observations {
            find: live(),
            at_rest: Some(Observation::Known(true)),
            ..Default::default()
        },
    );
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(
        plan.effects[0].action,
        Action::Release { session: session() }
    );
}

#[test]
fn a_catch_up_note_is_read_under_its_own_name_only() {
    let st: TaskStatus =
        serde_json::from_value(json!({"catchUp": "task/t/u7/catch-up/1"})).expect("catchUp");
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/catch-up/1"));
    assert!(
        serde_json::from_value::<TaskStatus>(json!({"resume": "task/t/u7/resume/1"})).is_err(),
        "`resume` is no name of the catch-up note"
    );
}

#[test]
fn a_delivery_to_a_concluded_task_starts_its_idle_time_again() {
    let obj = pausable(&["task/t/u7/send/1"], |st| {
        st.phase = Phase::Concluded;
        st.idle_since = Some(NOW - PAUSE_AFTER);
    });
    let (_, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert_eq!(st.idle_since, None);
}

#[test]
fn a_concluded_task_at_rest_that_is_not_watched_loses_its_idle_time() {
    let mut obj = pausable(&[], |st| {
        st.phase = Phase::Concluded;
        st.idle_since = Some(NOW - PAUSE_AFTER);
    });
    obj.spec["dispatch"] = json!(false);
    let (_, st) = run(
        &obj,
        Observations {
            find: live(),
            ..Default::default()
        },
    );
    assert_eq!(st.idle_since, None);
}

#[test]
fn a_recorded_result_starts_the_idle_time_again() {
    let obj = pausable(&[], |st| {
        st.idle_since = Some(NOW - PAUSE_AFTER);
        st.result = Some(
            serde_json::from_value(json!({
                "outcome": "shipped", "generation": 1, "summary": "done"
            }))
            .unwrap(),
        );
    });
    let (_, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert_eq!(st.phase, Phase::Concluded);
    assert_eq!(st.idle_since, None);
}

#[test]
fn a_concluded_session_found_stopped_is_external_even_while_waiting() {
    let obj = pausable(&["task/t/u7/send/1"], |st| {
        st.phase = Phase::Concluded;
        st.not_before = Some(NOW + RETRY_DELAY_MS);
    });
    let (plan, st) = run(&obj, pause_obs(not_asked(), Observation::Known(true)));
    assert_eq!(cond(&st, "Paused").reason, "External");
    assert!(
        plan.effects.is_empty(),
        "the wait holds the resume: {plan:#?}"
    );
}

#[test]
fn the_status_reports_what_the_runtime_proved_about_the_session() {
    let st = TaskStatus {
        phase: Phase::Briefed,
        session: Some(session()),
        brief: Some(fleet_api::task::BriefRecord {
            key: "task/t/u7/brief".into(),
            generation: 1,
            recovered: false,
        }),
        ..Default::default()
    };
    let obj = task(true, Some(st.clone()));
    let obs = Observations {
        find: Some(Observation::Known(Some(session()))),
        lost: Some(Observation::Known(false)),
        paused: Some(Observation::Known(false)),
        ..Default::default()
    };
    let (_, after) = run(&obj, obs);
    assert_eq!(after.session_state, Some(SessionState::Running));

    let obj = task(true, Some(after));
    let obs = Observations {
        find: Some(Observation::unknown("list unreadable")),
        lost: Some(Observation::unknown("timeout")),
        ..Default::default()
    };
    let (plan, after) = run(&obj, obs);
    assert_eq!(after.session_state, Some(SessionState::Running));
    assert!(plan.status.is_none(), "nothing moved: {plan:#?}");
    let obj = task(true, Some(after));
    let obs = Observations {
        find: Some(Observation::Known(Some(session()))),
        lost: Some(Observation::Known(true)),
        ..Default::default()
    };
    let (_, after) = run(&obj, obs);
    assert_eq!(after.session_state, Some(SessionState::Lost));
    assert_eq!(cond(&after, "SessionLost").status, ConditionStatus::True);
}

#[test]
fn a_harness_with_no_hooks_and_no_screen_rules_reports_no_source() {
    use fleet_api::screen::Source;
    use fleet_api::signal::Reported;
    let observe = |harness: &str| {
        let mut obj = briefed_with(&[], |_| {});
        obj.spec["harness"] = json!(harness);
        let (_, st) = run(
            &obj,
            Observations {
                find: live(),
                signals: Some(Observation::Known(Reported::default())),
                screen: Some(Observation::Known(None)),
                ..Observations::default()
            },
        );
        st.activity.map(|a| a.source)
    };
    assert_eq!(observe("bash"), None, "a shell");
    assert_eq!(observe("claude"), Some(Source::None), "an agent");

    let mut stale = briefed_with(&[], |st| {
        st.activity = Some(fleet_api::screen::AgentActivity {
            source: Source::None,
            rule: None,
            at: 1,
        });
    });
    stale.spec["harness"] = json!("bash");
    let (_, st) = run(
        &stale,
        Observations {
            find: live(),
            signals: Some(Observation::unknown("no signal file on host remote")),
            ..Observations::default()
        },
    );
    assert_eq!(st.activity, None);
}

#[test]
fn the_screen_is_read_only_where_the_hooks_do_not_say_the_state() {
    use fleet_api::screen::{AgentActivity, Screen, Source};
    use fleet_api::signal::{Reported, State};
    use fleet_api::task::AgentState;
    let with = |harness: &str, source: Option<Source>| {
        let mut obj = briefed_with(&[], |st| {
            st.activity = source.map(|source| AgentActivity {
                source,
                rule: None,
                at: 1,
            });
        });
        obj.spec["harness"] = json!(harness);
        obj
    };
    let screen = Probe::Screen { session: session() };
    let asks = |obj: &Object| probes(obj).contains(&screen);
    assert!(
        !asks(&with("claude", Some(Source::Hook))),
        "full hooks speak"
    );
    assert!(asks(&with("claude", Some(Source::Screen))));
    assert!(asks(&with("claude", None)));
    assert!(asks(&with("codex", Some(Source::Hook))), "partial hooks");
    assert!(!asks(&with("aider", None)), "no rules, no capture");

    let approval = Screen {
        text: "Press enter to confirm or esc to cancel\n".into(),
        title: "[ . ] Action Required | codex".into(),
    };
    let observe = |obj: &Object, state: Option<State>, screen: Observation<Option<Screen>>| {
        let (_, st) = run(
            obj,
            Observations {
                find: live(),
                signals: Some(Observation::Known(Reported {
                    state,
                    ..Reported::default()
                })),
                screen: Some(screen),
                ..Observations::default()
            },
        );
        (st.agent_state, st.activity.map(|a| (a.source, a.rule)))
    };
    let codex = with("codex", None);
    assert_eq!(
        observe(
            &codex,
            Some(State::Idle),
            Observation::Known(Some(approval.clone()))
        ),
        (
            Some(AgentState::Attention),
            Some((Source::Screen, Some("codex/action-required".into())))
        )
    );
    assert_eq!(
        observe(
            &with("claude", None),
            Some(State::Idle),
            Observation::Known(Some(approval.clone()))
        ),
        (Some(AgentState::Idle), Some((Source::Hook, None)))
    );
    assert_eq!(
        observe(&codex, None, Observation::Known(None)),
        (Some(AgentState::Unknown), Some((Source::None, None)))
    );
    let (_, st) = run(
        &codex,
        Observations {
            find: live(),
            signals: Some(Observation::unknown("no signal file on host remote")),
            screen: Some(Observation::Known(Some(approval.clone()))),
            ..Observations::default()
        },
    );
    assert_eq!(st.agent_state, Some(AgentState::Attention));
    assert_eq!(st.activity.map(|a| a.source), Some(Source::Screen));
    let (_, st) = run(
        &codex,
        Observations {
            find: live(),
            signals: Some(Observation::unknown("no signal file on host remote")),
            screen: Some(Observation::Known(None)),
            ..Observations::default()
        },
    );
    assert_eq!(
        (st.agent_state, st.activity),
        (None, None),
        "kept as it was"
    );
    let seen = with("codex", Some(Source::Screen));
    let (state, activity) = observe(&seen, None, Observation::unknown("capture timed out"));
    assert_eq!(activity.map(|a| a.0), Some(Source::Screen));
    assert_eq!(state, None, "kept as it was");
}

fn interactive(extra: impl FnOnce(&mut TaskStatus)) -> Object {
    let mut obj = spawned(|st| {
        st.conversation = Some("conv-1".into());
        extra(st);
    });
    obj.spec.as_object_mut().unwrap().remove("brief");
    obj
}

#[test]
fn an_interactive_task_is_paused_on_request_and_a_wake_resumes_it() {
    let obj = interactive(|st| st.pause_requested_at = Some(NOW - 5));
    assert!(probes(&obj).contains(&Probe::Paused { session: session() }));
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/pause/1");
    assert_eq!(plan.effects[0].action, Action::Pause { session: session() });
    assert_eq!(st.phase, Phase::Spawned);
    assert_eq!(cond(&st, "Briefed").reason, "Interactive");

    let mut st = st;
    st.receipts.insert(
        "task/t/u7/pause/1".into(),
        Receipt {
            action: "pause".into(),
            at: NOW,
            outcome: Observation::Known(EffectOutcome::Paused),
        },
    );
    let (plan, st) = run(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(true)),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "Paused").status, ConditionStatus::True);
    assert_eq!(cond(&st, "Paused").reason, "Requested");

    let mut st = st;
    st.wake_requested_at = Some(NOW + 1);
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(true)),
        NOW + 2,
    );
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/resume/1");
    assert!(matches!(
        &plan.effects[0].action,
        Action::Resume { conversation: Some(c), .. } if c == "conv-1"
    ));
    assert!(st.intents.contains_key("task/t/u7/resume/1"));
}

#[test]
fn an_idle_interactive_task_is_paused_after_pause_after_ms() {
    let mut obj = interactive(|st| st.idle_since = Some(NOW - PAUSE_AFTER));
    obj.spec["pauseAfterMs"] = json!(PAUSE_AFTER);
    let (plan, st) = run(&obj, pause_obs(idle(), Observation::Known(false)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/pause/1");
    assert!(st.intents.contains_key("task/t/u7/pause/1"));
}

#[test]
fn an_interactive_task_waits_to_be_pausable() {
    for (why, obj) in [
        (
            "no conversation to resume",
            interactive(|st| {
                st.pause_requested_at = Some(NOW - 5);
                st.conversation = None;
            }),
        ),
        (
            "an entry to deliver",
            interactive(|st| {
                st.pause_requested_at = Some(NOW - 5);
                st.inbox = vec![entry("task/t/u7/send/1")];
            }),
        ),
    ] {
        let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
        assert!(
            !plan.effects.iter().any(|e| e.key.contains("/pause/")),
            "{why}: {plan:#?}"
        );
        assert_eq!(st.pause_requested_at, Some(NOW - 5), "{why}: still pending");
    }
}

fn restart_requested(fresh: bool, extra: impl FnOnce(&mut TaskStatus)) -> Object {
    pausable(&[], |st| {
        st.restart_requested = Some(fleet_api::task::RestartRequest { at: NOW - 5, fresh });
        extra(st);
    })
}

fn restart_receipt(st: &mut TaskStatus, outcome: Observation<EffectOutcome>) {
    st.receipts.insert(
        "task/t/u7/restart/1".into(),
        Receipt {
            action: "restart".into(),
            at: NOW,
            outcome,
        },
    );
}

#[test]
fn a_restart_request_restarts_a_working_session_on_its_conversation_once() {
    let obj = restart_requested(false, |_| {});
    assert!(probes(&obj).contains(&Probe::Paused { session: session() }));
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].key, "task/t/u7/restart/1");
    assert!(
        matches!(
            &plan.effects[0].action,
            Action::Restart { session: s, conversation: Some(c), launch }
                if *s == session() && c == "conv-1" && launch.key == s.key
        ),
        "{plan:#?}"
    );
    assert_eq!(st.restarts, 1);
    assert_eq!(st.restart_request_answered, st.restart_requested);
    assert!(st.intents.contains_key("task/t/u7/restart/1"));

    let mut st = st;
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(false)),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "Restarted").status, ConditionStatus::True);
    assert_eq!(cond(&st, "Restarted").reason, "Resumed");
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));
    assert_eq!(
        st.catch_up, None,
        "a restart on its conversation types nothing"
    );
    assert!(st.intents.is_empty() && st.receipts.is_empty());

    let (plan, _) = run_at(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(false)),
        NOW + 2,
    );
    assert!(plan.effects.is_empty(), "honoured once: {plan:#?}");
}

#[test]
fn a_restart_on_a_conversation_that_is_no_id_is_a_fresh_one() {
    let obj = restart_requested(false, |st| st.conversation = Some("--last".into()));
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert!(
        matches!(
            &plan.effects[0].action,
            Action::Restart {
                conversation: None,
                ..
            }
        ),
        "{plan:#?}"
    );
    assert!(st.restart_request_answered.unwrap().fresh);
}

#[test]
fn a_restart_waits_for_no_idle_time_and_no_inbox() {
    let obj = pausable(&["task/t/u7/send/1"], |st| {
        st.restart_requested = Some(fleet_api::task::RestartRequest {
            at: NOW - 5,
            fresh: false,
        });
    });
    let (plan, _) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].action.name(), "restart");
}

#[test]
fn a_restart_starts_a_paused_session() {
    let obj = restart_requested(false, |st| set_paused(st, "Requested"));
    let (plan, _) = run(&obj, pause_obs(not_asked(), Observation::Known(true)));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    assert_eq!(plan.effects[0].action.name(), "restart");
}

#[test]
fn a_held_task_is_not_restarted() {
    let mut obj = restart_requested(false, |_| {});
    obj.spec["dispatch"] = json!(false);
    let (plan, _) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
}

#[test]
fn a_fresh_restart_starts_a_new_conversation_and_briefs_it_again_with_its_open_questions() {
    let obj = restart_requested(true, |st| {
        st.declared = vec![
            json!({"kind": "Question", "id": "q1", "text": "Which branch?"}),
            json!({"kind": "Question", "id": "q2", "text": "Answered already?"}),
            json!({"kind": "Question", "id": "q3", "text": "Closed already?"}),
            json!({"kind": "QuestionClosed", "id": "x3", "question": "q3", "reason": "moot"}),
        ];
        st.answered.insert(
            "q2".into(),
            fleet_api::talk::Answer {
                key: "task/t/u7/send/9".into(),
                from: "cli".into(),
                at: 1,
            },
        );
    });
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert!(
        matches!(
            &plan.effects[0].action,
            Action::Restart {
                conversation: None,
                ..
            }
        ),
        "{plan:#?}"
    );
    assert_eq!(st.conversation, None);
    assert_eq!(st.retired_conversation.as_deref(), Some("conv-1"));

    let mut st = st;
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let old_report = fleet_api::signal::Reported {
        conversation: Some("conv-1".into()),
        ..Default::default()
    };
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        Observations {
            signals: Some(Observation::Known(old_report)),
            ..pause_obs(not_asked(), Observation::Known(false))
        },
        NOW + 1,
    );
    assert_eq!(cond(&st, "Restarted").reason, "Fresh");
    assert_eq!(
        st.conversation, None,
        "the old conversation is never taken again"
    );
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/rebrief/1"));
    assert_eq!(plan.effects.len(), 1, "{plan:#?}");
    let Action::Brief { text, .. } = &plan.effects[0].action else {
        panic!("{plan:#?}");
    };
    assert!(text.contains("new conversation"), "{text}");
    assert!(text.contains("- q1: Which branch?"), "{text}");
    assert!(!text.contains("q2") && !text.contains("q3"), "{text}");
    assert!(text.contains("do it"), "the brief: {text}");

    let new_report = fleet_api::signal::Reported {
        conversation: Some("conv-2".into()),
        ..Default::default()
    };
    let (_, st) = run_at(
        &with_status(&obj, &st),
        Observations {
            signals: Some(Observation::Known(new_report)),
            ..pause_obs(not_asked(), Observation::Known(false))
        },
        NOW + 2,
    );
    assert_eq!(st.conversation.as_deref(), Some("conv-2"));
}

#[test]
fn a_restart_that_did_not_happen_says_why_and_is_never_repeated() {
    for (outcome, status, reason) in [
        (
            Observation::Known(EffectOutcome::RestartUnsupported {
                why: "runtime r declares no pause".into(),
            }),
            ConditionStatus::False,
            "Unsupported",
        ),
        (
            Observation::Known(EffectOutcome::Failed {
                why: "no process holds the session's key".into(),
            }),
            ConditionStatus::False,
            "RestartFailed",
        ),
        (
            Observation::unknown("the answer was lost"),
            ConditionStatus::Unknown,
            "RestartUnconfirmed",
        ),
    ] {
        let obj = restart_requested(true, |_| {});
        let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
        restart_receipt(&mut st, outcome);
        let (plan, st) = run_at(
            &with_status(&obj, &st),
            pause_obs(working(), Observation::Known(false)),
            NOW + 1,
        );
        assert!(plan.effects.is_empty(), "{reason}: {plan:#?}");
        assert_eq!(cond(&st, "Restarted").status, status, "{reason}");
        assert_eq!(cond(&st, "Restarted").reason, reason);
        assert_eq!(st.catch_up, None, "{reason}: nothing is briefed again");
    }
}

#[test]
fn a_fresh_restart_that_stopped_nothing_keeps_the_conversation() {
    for outcome in [
        EffectOutcome::RestartUnsupported {
            why: "runtime r declares no pause".into(),
        },
        EffectOutcome::Failed {
            why: "no process holds the session's key".into(),
        },
    ] {
        let obj = restart_requested(true, |_| {});
        let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
        restart_receipt(&mut st, Observation::Known(outcome.clone()));
        let (_, st) = run_at(
            &with_status(&obj, &st),
            pause_obs(working(), Observation::Known(false)),
            NOW + 1,
        );
        assert_eq!(st.conversation.as_deref(), Some("conv-1"), "{outcome:?}");
        assert_eq!(st.retired_conversation, None, "{outcome:?}");
    }
}

#[test]
fn a_fresh_restart_whose_answer_was_lost_briefs_the_new_conversation_once_it_reports() {
    let obj = restart_requested(true, |_| {});
    let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    restart_receipt(&mut st, Observation::unknown("the answer was lost"));
    let (_, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(working(), Observation::Known(false)),
        NOW + 1,
    );
    assert_eq!(cond(&st, "Restarted").reason, "RestartUnconfirmed");
    assert_eq!(st.catch_up, None);

    let new_report = fleet_api::signal::Reported {
        conversation: Some("conv-2".into()),
        ..Default::default()
    };
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        Observations {
            signals: Some(Observation::Known(new_report)),
            ..pause_obs(not_asked(), Observation::Known(false))
        },
        NOW + 2,
    );
    assert_eq!(st.conversation.as_deref(), Some("conv-2"));
    assert_eq!(cond(&st, "Restarted").reason, "Fresh");
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/rebrief/1"));
    assert!(
        !plan
            .effects
            .iter()
            .any(|e| matches!(e.action, Action::Restart { .. })),
        "the restart is not repeated: {plan:#?}"
    );
}

#[test]
fn a_restart_asked_during_a_fresh_one_resumes_the_conversation_that_one_started() {
    let asked = |fresh| Some(fleet_api::task::RestartRequest { at: NOW - 5, fresh });
    let tasks = [
        (
            "interactive",
            interactive(|st| st.restart_requested = asked(true)),
        ),
        ("briefed", restart_requested(true, on_generation(1, None))),
        (
            "concluded",
            restart_requested(true, |st| {
                on_generation(1, Some(1))(st);
                st.phase = Phase::Concluded;
            }),
        ),
    ];
    let answers = [None, Some(EffectOutcome::Restarted)];
    let running = || pause_obs(working(), Observation::Known(false));
    let seen = || Observations {
        signals: Some(Observation::Known(Reported {
            conversation: Some("conv-2".into()),
            ..Reported::default()
        })),
        ..running()
    };
    for (task, obj) in &tasks {
        for answer in &answers {
            let case = format!("{task}, {answer:?}");
            let (_, mut st) = run(obj, running());
            assert_eq!((st.restarts, st.conversation.clone()), (1, None), "{case}");
            if let Some(outcome) = answer {
                restart_receipt(&mut st, Observation::Known(outcome.clone()));
            }
            st.restart_requested = Some(fleet_api::task::RestartRequest {
                at: NOW,
                fresh: false,
            });

            let (plan, st) = run_at(&with_status(obj, &st), seen(), NOW + 1);
            assert_eq!(st.restarts, 1, "{case}: {plan:#?}");
            assert_eq!(st.conversation.as_deref(), Some("conv-2"), "{case}");

            let (plan, _) = run_at(&with_status(obj, &st), seen(), NOW + 2);
            assert!(
                plan.effects.iter().any(|e| matches!(
                    &e.action,
                    Action::Restart { conversation: Some(c), .. } if c == "conv-2"
                )),
                "{case}: {plan:#?}"
            );
        }
    }
}

#[test]
fn a_restart_with_no_conversation_to_resume_is_a_fresh_one() {
    let obj = restart_requested(false, |st| st.conversation = None);
    let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert!(st.restart_request_answered.is_some_and(|r| r.fresh));
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let (_, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(false)),
        NOW + 1,
    );
    assert_eq!(cond(&st, "Restarted").reason, "Fresh");
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/rebrief/1"));
}

#[test]
fn a_refused_restart_gives_back_only_the_conversation_it_retired() {
    let obj = restart_requested(true, |st| {
        st.conversation = None;
        st.retired_conversation = Some("conv-0".into());
    });
    let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    restart_receipt(
        &mut st,
        Observation::Known(EffectOutcome::Failed {
            why: "no process holds the session's key".into(),
        }),
    );
    let (_, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(working(), Observation::Known(false)),
        NOW + 1,
    );
    assert_eq!(
        st.conversation, None,
        "conv-0 was retired by an earlier restart"
    );
    assert_eq!(st.retired_conversation.as_deref(), Some("conv-0"));
}

#[test]
fn a_restart_with_no_conversation_whose_answer_was_lost_briefs_the_one_that_reports() {
    let obj = restart_requested(false, |st| st.conversation = None);
    let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    restart_receipt(&mut st, Observation::unknown("the answer was lost"));
    let (_, st) = run_at(
        &with_status(&obj, &st),
        pause_obs(working(), Observation::Known(false)),
        NOW + 1,
    );
    let report = fleet_api::signal::Reported {
        conversation: Some("conv-2".into()),
        ..Default::default()
    };
    let (_, st) = run_at(
        &with_status(&obj, &st),
        Observations {
            signals: Some(Observation::Known(report)),
            ..pause_obs(not_asked(), Observation::Known(false))
        },
        NOW + 2,
    );
    assert_eq!(cond(&st, "Restarted").reason, "Fresh");
    assert_eq!(st.catch_up.as_deref(), Some("task/t/u7/rebrief/1"));
}

#[test]
fn a_harness_no_profile_names_is_never_spawned_and_waits_a_second() {
    let mut obj = task(true, None);
    obj.spec["harness"] = json!("claude-work");
    let obs = Observations {
        host: Some(Observation::Known(true)),
        ..Default::default()
    };
    let (plan, st) = run(&obj, obs);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.phase, Phase::Pending);
    let attention = cond(&st, "NeedsAttention");
    assert_eq!(attention.status, ConditionStatus::True);
    assert_eq!(attention.reason, "HarnessUnknown");
    assert!(attention.message.contains("claude-work"), "{attention:?}");
    assert_eq!(st.not_before, Some(NOW + 1_000));
}

#[test]
fn a_lost_session_of_a_harness_no_profile_names_keeps_its_revive_backoff() {
    let mut obj = briefed_with(&["task/t/u7/send/1"], |st| {
        st.revive_attempts = 2;
        st.revivals = 2;
        st.not_before = Some(NOW + RETRY_DELAY_MS);
    });
    obj.spec["harness"] = json!("claude-work");
    let (plan, st) = run(&obj, lost_obs(true));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "HarnessUnknown");
    assert_eq!(st.not_before, Some(NOW + RETRY_DELAY_MS));
}

#[test]
fn a_paused_session_of_a_harness_no_profile_names_is_never_resumed() {
    let obj = interactive(|st| st.pause_requested_at = Some(NOW - 5));
    let (_, mut st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    st.receipts.insert(
        "task/t/u7/pause/1".into(),
        Receipt {
            action: "pause".into(),
            at: NOW,
            outcome: Observation::Known(EffectOutcome::Paused),
        },
    );
    let (_, mut st) = run(
        &with_status(&obj, &st),
        pause_obs(not_asked(), Observation::Known(true)),
    );
    st.wake_requested_at = Some(NOW + 1);
    let mut unprofiled = with_status(&obj, &st);
    unprofiled.spec["harness"] = json!("claude-work");
    let (plan, st) = run_at(
        &unprofiled,
        pause_obs(not_asked(), Observation::Known(true)),
        NOW + 2,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "HarnessUnknown");
    assert_eq!(st.resumes, 0);
    assert_eq!(st.resume_attempts, 0);
}

#[test]
fn a_restart_of_a_harness_no_profile_names_is_held() {
    let mut obj = restart_requested(false, |_| {});
    obj.spec["harness"] = json!("claude-work");
    let (plan, st) = run(&obj, pause_obs(working(), Observation::Known(false)));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "HarnessUnknown");
    assert_eq!(st.restarts, 0);
    assert_eq!(st.restart_request_answered, None);
}

fn says(seq: u64, text: &str) -> Observations {
    Observations {
        find: live(),
        signals: Some(Observation::Known(Reported {
            state: Some(State::Working),
            doing: Some(DoingLine {
                doing: text.into(),
                seq,
            }),
            ..Reported::default()
        })),
        ..Observations::default()
    }
}

fn doing(seq: u64, text: &str) -> Option<Doing> {
    Some(Doing {
        text: text.into(),
        at: NOW,
        seq,
    })
}

fn on_generation(brief: u64, result: Option<u64>) -> impl FnOnce(&mut TaskStatus) {
    move |st| {
        st.brief = Some(fleet_api::task::BriefRecord {
            key: "task/t/u7/brief".into(),
            generation: brief,
            recovered: false,
        });
        st.result = result.map(|generation| TaskResult {
            outcome: Outcome::Shipped,
            generation,
            summary: String::new(),
            artifacts: Vec::new(),
            outputs: Default::default(),
        });
    }
}

#[test]
fn a_line_keeps_the_time_fleet_first_read_it() {
    let obj = briefed_with(&[], on_generation(1, None));
    let (_, st) = run(&obj, says(5, "Writing the docs"));
    assert_eq!(st.doing, doing(5, "Writing the docs"));
    let again = task(true, Some(st));
    let (_, st) = run_at(&again, says(5, "Writing the docs"), NOW + 60_000);
    assert_eq!(st.doing, doing(5, "Writing the docs"));
}

#[test]
fn a_line_no_pass_read_before_the_result_does_not_come_back_after_an_amendment() {
    let key = "task/t/u7/amend/2";
    let mut obj = briefed_with(&[key], |st| {
        on_generation(1, Some(1))(st);
        st.doing = doing(5, "Testing");
    });
    let (_, st) = run(&obj, Observations::default());
    assert_eq!((st.doing.clone(), st.retired_doing), (None, 5));
    obj.status = serde_json::to_value(&st).unwrap();
    let (plan, st) = run(
        &obj,
        Observations {
            lost: Some(Observation::Known(false)),
            ready: Some(Observation::Known(true)),
            paused: Some(Observation::Known(false)),
            ..says(9, "Opening the change")
        },
    );
    assert_eq!(plan.effects.len(), 1, "this pass sends: {plan:#?}");
    assert_eq!((st.doing.clone(), st.retired_doing), (None, 9));

    let amended = briefed_with(&[], |amended| {
        on_generation(2, Some(1))(amended);
        amended.retired_doing = st.retired_doing;
    });
    let (_, st) = run(&amended, says(9, "Opening the change"));
    assert_eq!(st.doing, None);
    let (_, st) = run(&amended, says(12, "Writing the docs"));
    assert_eq!(st.doing, doing(12, "Writing the docs"));
}

#[test]
fn a_line_written_while_the_amendment_waits_for_its_proof_is_not_retired() {
    let key = "task/t/u7/amend/2";
    let obj = briefed_with(&[key], |st| {
        on_generation(1, Some(1))(st);
        st.doing = doing(9, "Opening the change");
        st.intents.insert(
            key.into(),
            Intent {
                action: "send".into(),
                at: NOW,
                generation: 2,
            },
        );
    });
    let (_, st) = run(&obj, says(12, "Writing the docs"));
    assert_eq!((st.doing, st.retired_doing), (None, 9));
}

#[test]
fn only_a_fresh_restart_ends_the_line() {
    for (fresh, want) in [(true, None), (false, doing(9, "Testing"))] {
        let obj = briefed_with(&[], |st| {
            on_generation(1, None)(st);
            st.conversation = Some("c1".into());
            st.doing = doing(5, "Reading");
            st.restart_requested = Some(fleet_api::task::RestartRequest { at: NOW - 5, fresh });
        });
        let (_, st) = run(
            &obj,
            Observations {
                lost: Some(Observation::Known(false)),
                paused: Some(Observation::Known(false)),
                ..says(9, "Testing")
            },
        );
        assert_eq!(st.restarts, 1);
        assert_eq!(st.doing, want, "fresh {fresh}");
        let restarted = task(true, Some(st));
        let (_, st) = run(&restarted, says(9, "Testing"));
        assert_eq!(st.doing, want, "fresh {fresh}");
    }
}

#[test]
fn a_fresh_restart_that_started_nothing_keeps_the_line() {
    let failures = [
        EffectOutcome::RestartUnsupported {
            why: "runtime r declares no pause".into(),
        },
        EffectOutcome::Failed {
            why: "no process holds the session's key".into(),
        },
    ];
    let seen = |seq, text| Observations {
        lost: Some(Observation::Known(false)),
        paused: Some(Observation::Known(false)),
        ..says(seq, text)
    };
    for outcome in failures {
        for conversation in [Some("conv-1".to_string()), None] {
            let obj = restart_requested(true, |st| {
                on_generation(1, None)(st);
                st.conversation = conversation.clone();
            });
            let (_, mut st) = run(&obj, seen(9, "Testing"));
            assert_eq!((st.restarts, st.doing.clone()), (1, None));
            restart_receipt(&mut st, Observation::Known(outcome.clone()));
            let failed = with_status(&obj, &st);

            let (_, st) = run_at(&failed, seen(9, "Testing"), NOW + 1);
            assert_eq!(cond(&st, "Restarted").status, ConditionStatus::False);
            assert_eq!(st.doing, doing(9, "Testing"), "{outcome:?}");
            let (_, st) = run_at(&with_status(&obj, &st), seen(9, "Testing"), NOW + 2);
            assert_eq!(st.doing, doing(9, "Testing"), "{outcome:?}");

            let (_, st) = run_at(&failed, seen(12, "Pushing"), NOW + 1);
            assert_eq!(st.doing.map(|d| d.seq), Some(12), "{outcome:?}");
        }
    }
}

#[test]
fn a_failed_fresh_restart_does_not_bring_back_a_line_a_result_ended() {
    let obj = restart_requested(true, on_generation(1, None));
    let seen = || Observations {
        lost: Some(Observation::Known(false)),
        paused: Some(Observation::Known(false)),
        ..says(9, "Testing")
    };
    let (_, mut st) = run(&obj, seen());
    assert_eq!(st.restarts, 1);
    on_generation(1, Some(1))(&mut st);
    restart_receipt(
        &mut st,
        Observation::Known(EffectOutcome::Failed {
            why: "no process holds the session's key".into(),
        }),
    );
    let (_, st) = run_at(&with_status(&obj, &st), seen(), NOW + 1);
    assert_eq!((st.doing.clone(), st.retired_doing), (None, 9));
    let (_, st) = run_at(&with_status(&obj, &st), seen(), NOW + 2);
    assert_eq!(cond(&st, "Restarted").reason, "RestartFailed");
    assert_eq!((st.doing, st.retired_doing), (None, 9));
}

#[test]
fn a_restart_of_a_concluded_task_records_whether_its_session_runs() {
    let cases = [
        (
            false,
            Observation::Known(EffectOutcome::Restarted),
            false,
            (ConditionStatus::False, "Resumed"),
        ),
        (
            true,
            Observation::unknown("the answer was lost"),
            true,
            (ConditionStatus::True, "External"),
        ),
    ];
    for (fresh, outcome, stopped, (status, reason)) in cases {
        let obj = restart_requested(fresh, |st| {
            on_generation(1, Some(1))(st);
            st.phase = Phase::Concluded;
            if !fresh {
                set_paused(st, "Idle");
            }
        });
        let (plan, mut st) = run(&obj, pause_obs(not_asked(), Observation::Known(!fresh)));
        assert_eq!(plan.effects.len(), 1, "fresh {fresh}: {plan:#?}");
        assert_eq!(plan.effects[0].action.name(), "restart");
        restart_receipt(&mut st, outcome);
        let (_, st) = run_at(
            &with_status(&obj, &st),
            pause_obs(not_asked(), Observation::Known(stopped)),
            NOW + 1,
        );
        assert_eq!(cond(&st, "Paused").status, status, "fresh {fresh}");
        assert_eq!(cond(&st, "Paused").reason, reason, "fresh {fresh}");
    }
}

#[test]
fn a_session_lost_in_a_failed_fresh_restart_is_revived_on_its_conversation_with_its_line() {
    let obj = restart_requested(true, on_generation(1, None));
    let seen = |lost| Observations {
        lost: Some(Observation::Known(lost)),
        paused: Some(Observation::Known(false)),
        ..says(9, "Testing")
    };
    let (_, mut st) = run(&obj, seen(false));
    assert_eq!((st.restarts, st.conversation.clone()), (1, None));
    restart_receipt(
        &mut st,
        Observation::Known(EffectOutcome::Failed {
            why: "no process holds the session's key".into(),
        }),
    );
    let (plan, st) = run_at(&with_status(&obj, &st), seen(true), NOW + 1);
    assert!(
        matches!(
            &plan.effects[..],
            [effect] if matches!(
                &effect.action,
                Action::Revive { conversation: Some(c), .. } if c == "conv-1"
            )
        ),
        "{plan:#?}"
    );
    assert_eq!(cond(&st, "Restarted").reason, "RestartFailed");
    assert_eq!(st.doing, doing(9, "Testing"));
}

const BRIEF_KEY: &str = "task/t/u7/brief";
const SUBMIT_KEY: &str = "task/t/u7/brief/submit";

fn typed_brief(harness: &str) -> Object {
    let mut st = TaskStatus {
        phase: Phase::Spawned,
        session: Some(session()),
        brief_sends: 1,
        conversation: Some("conv-1".into()),
        ..TaskStatus::default()
    };
    st.intents.insert(
        BRIEF_KEY.into(),
        fleet_api::plan::Intent {
            action: "brief".into(),
            at: NOW - 20,
            generation: 1,
        },
    );
    st.prompts
        .insert(BRIEF_KEY.into(), fleet_api::signal::prompt_digest("do it"));
    st.receipts.insert(
        BRIEF_KEY.into(),
        receipt(
            "brief",
            Observation::Known(EffectOutcome::Delivered {
                already: false,
                via: Some("input".into()),
                may_hold: true,
            }),
        ),
    );
    let mut obj = task(true, Some(st));
    obj.spec["harness"] = json!(harness);
    obj
}

fn reports(state: fleet_api::signal::State, prompt_at: Option<u64>) -> Observations {
    Observations {
        find: live(),
        lost: Some(Observation::Known(false)),
        workspace_trust: trusted(),
        ready: Some(Observation::Known(true)),
        signals: Some(Observation::Known(fleet_api::signal::Reported {
            state: Some(state),
            prompts: prompt_at
                .map(|at| (fleet_api::signal::prompt_digest("do it"), at))
                .into_iter()
                .collect(),
            ..Default::default()
        })),
        ..Default::default()
    }
}

#[test]
fn a_brief_an_idle_agent_never_took_is_submitted_a_bounded_number_of_times_then_a_person_is_asked()
{
    use fleet_api::signal::State;
    let mut obj = typed_brief("claude-code");
    let mut submits = Vec::new();
    for second in 0..=45 {
        let now = NOW + second * 1_000;
        let (plan, st) = run_at(&obj, reports(State::Idle, None), now);
        for effect in &plan.effects {
            assert_eq!(effect.key, SUBMIT_KEY);
            assert!(
                matches!(&effect.action, Action::Submit { text, .. } if text == "do it"),
                "{effect:?}"
            );
            submits.push(second);
        }
        let asks = st
            .conditions
            .iter()
            .any(|c| c.reason == "BriefNotTaken" && c.status == ConditionStatus::True);
        assert_eq!(asks, second >= 40, "after {second} s");
        assert_eq!((st.phase, st.brief_sends), (Phase::Spawned, 1));
        obj = with_status(&obj, &st);
    }
    assert_eq!(submits, [10, 20, 30]);

    let late = reports(State::Prompt, Some(NOW + 46_000));
    let (plan, st) = run_at(&obj, late, NOW + 47_000);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.phase, Phase::Briefed);
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);
    assert!(!st.intents.contains_key(SUBMIT_KEY) && st.delivery_attempts.is_empty());
}

#[test]
fn a_brief_is_not_submitted_to_an_agent_that_works_or_reports_only_its_turns_end() {
    use fleet_api::signal::State;
    for (harness, state) in [
        ("claude-code", State::Working),
        ("claude-code", State::Blocked),
        ("codex", State::Idle),
    ] {
        let mut obj = typed_brief(harness);
        for second in [0, 60] {
            let (plan, st) = run_at(&obj, reports(state, None), NOW + second * 1_000);
            assert!(plan.effects.is_empty(), "{harness} {state:?}: {plan:#?}");
            obj = with_status(&obj, &st);
        }
    }
}

#[test]
fn a_restart_before_the_brief_was_taken_starts_afresh_and_briefs_the_new_agent() {
    use fleet_api::signal::State;
    let obj = typed_brief("claude-code");
    let mut st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    st.restart_requested = Some(fleet_api::task::RestartRequest {
        at: NOW - 5,
        fresh: false,
    });
    st.not_before = Some(NOW + 60_000);
    let (plan, mut st) = run(&with_status(&obj, &st), reports(State::Idle, None));
    assert!(
        matches!(
            &plan.effects[..],
            [e] if matches!(&e.action, Action::Restart { conversation: None, .. })
        ),
        "a conversation with no prompt cannot be resumed: {plan:#?}"
    );

    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let (plan, st) = run_at(&with_status(&obj, &st), reports(State::Idle, None), NOW + 1);
    assert!(
        matches!(&plan.effects[..], [e] if e.key == BRIEF_KEY && e.action.name() == "brief"),
        "{plan:#?}"
    );
    assert_eq!((st.phase, st.brief_sends), (Phase::Spawned, 1));
    assert_eq!(st.catch_up, None, "the brief itself is sent, not a note");
}

fn resumed_without_its_brief() -> (Object, TaskStatus) {
    let mut obj = typed_brief("claude-code");
    obj.spec["resumeConversation"] = json!("conv-old");
    let (obj, _) = with_restart_requested(&obj, false);
    let (plan, st) = run(&obj, reports(fleet_api::signal::State::Idle, None));
    assert!(
        matches!(
            &plan.effects[..],
            [e] if matches!(
                &e.action,
                Action::Restart { conversation: Some(c), .. } if c == "conv-1"
            )
        ),
        "the Task was made to go on with its conversation: {plan:#?}"
    );
    (obj, st)
}

#[test]
fn a_restart_of_a_resumed_task_keeps_its_conversation_and_briefs_it() {
    use fleet_api::signal::State;
    let (obj, mut st) = resumed_without_its_brief();
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let (plan, st) = run_at(&with_status(&obj, &st), reports(State::Idle, None), NOW + 1);
    assert!(
        matches!(&plan.effects[..], [e] if e.key == BRIEF_KEY && e.action.name() == "brief"),
        "{plan:#?}"
    );
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));
}

#[test]
fn a_resumed_task_whose_conversation_was_discarded_restarts_afresh() {
    let mut obj = typed_brief("claude-code");
    obj.spec["resumeConversation"] = json!("conv-old");
    let (obj, mut st) = with_restart_requested(&obj, false);
    st.retired_conversation = Some("conv-old".into());
    let (plan, _) = run(
        &with_status(&obj, &st),
        reports(fleet_api::signal::State::Idle, None),
    );
    assert!(
        matches!(
            &plan.effects[..],
            [e] if matches!(&e.action, Action::Restart { conversation: None, .. })
        ),
        "the new conversation has no prompt to resume: {plan:#?}"
    );
}

#[test]
fn a_kept_conversation_is_not_briefed_again_when_it_may_have_taken_the_brief_as_it_stopped() {
    let (obj, mut st) = resumed_without_its_brief();
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let (plan, st) = run_at(&with_status(&obj, &st), unreadable_reports(), NOW + 1);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    let asked = cond(&st, "NeedsAttention");
    assert_eq!(
        (asked.status, asked.reason.as_str()),
        (ConditionStatus::True, "BriefUnconfirmed")
    );
    let taken = reports(fleet_api::signal::State::Idle, Some(NOW + 1));
    let (plan, st) = run_at(&with_status(&obj, &st), taken, NOW + 2);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_ne!(cond(&st, "NeedsAttention").status, ConditionStatus::True);
    assert_eq!(st.phase, Phase::Briefed);
}

#[test]
fn a_brief_taken_as_the_agent_stopped_is_not_sent_again_after_the_restart() {
    let (obj, mut st) = resumed_without_its_brief();
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let taken = reports(fleet_api::signal::State::Idle, Some(NOW + 1));
    let (plan, st) = run_at(&with_status(&obj, &st), taken, NOW + 2);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.phase, Phase::Briefed);
}

#[test]
fn a_resumed_task_that_took_another_text_is_told_that_a_restart_keeps_its_conversation() {
    use fleet_api::signal::State;
    let mut obj = typed_brief("claude-code");
    obj.spec["resumeConversation"] = json!("conv-old");
    let (_, st) = run(&obj, reports(State::Idle, None));
    let mut other = reports(State::Working, None);
    if let Some(Observation::Known(r)) = &mut other.signals {
        r.prompts.insert("continue".into(), NOW + 1);
        r.prompt_seqs.insert("continue".into(), 9);
    }
    let (_, st) = run_at(&with_status(&obj, &st), other, NOW + 60_000);
    let asked = cond(&st, "NeedsAttention");
    assert_eq!(asked.reason, "BriefNotTaken");
    assert!(
        asked.message.contains("keeps that conversation"),
        "{asked:?}"
    );
}

#[test]
fn a_restart_asked_for_as_the_brief_is_reported_keeps_the_conversation_that_took_it() {
    use fleet_api::signal::State;
    let obj = typed_brief("claude-code");
    let mut st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    st.restart_requested = Some(fleet_api::task::RestartRequest {
        at: NOW - 5,
        fresh: false,
    });
    let (plan, st) = run(
        &with_status(&obj, &st),
        reports(State::Prompt, Some(NOW - 3)),
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.phase, Phase::Briefed);
    assert_eq!(st.restart_request_answered, None, "the restart is next");
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));
}

fn with_restart_requested(obj: &Object, fresh: bool) -> (Object, TaskStatus) {
    let mut st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    st.restart_requested = Some(fleet_api::task::RestartRequest { at: NOW - 5, fresh });
    (with_status(obj, &st), st)
}

fn unreadable_reports() -> Observations {
    Observations {
        signals: Some(Observation::unknown("ssh: connection timed out")),
        ..reports(fleet_api::signal::State::Idle, None)
    }
}

#[test]
fn a_restart_waits_while_nobody_can_tell_whether_the_brief_was_taken() {
    use fleet_api::signal::State;
    let (obj, _) = with_restart_requested(&typed_brief("claude-code"), false);
    let (plan, st) = run(&obj, unreadable_reports());
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.restart_request_answered, None);
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));
    assert_eq!(st.retired_conversation, None);
    let asked = cond(&st, "NeedsAttention");
    assert_eq!(
        (asked.status, asked.reason.as_str()),
        (ConditionStatus::True, "BriefUnconfirmed")
    );
    assert!(
        asked.message.contains("ssh: connection timed out")
            && asked.message.contains("fleet restart t --fresh"),
        "{asked:?}"
    );
    let held = with_status(&obj, &st);

    let (plan, st) = run_at(&held, reports(State::Prompt, Some(NOW - 3)), NOW + 1);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(st.phase, Phase::Briefed);
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);

    let (plan, _) = run_at(&held, reports(State::Idle, None), NOW + 1);
    assert!(
        matches!(
            &plan.effects[..],
            [e] if matches!(&e.action, Action::Restart { conversation: None, .. })
        ),
        "{plan:#?}"
    );
}

#[test]
fn a_fresh_restart_does_not_wait_to_learn_whether_the_brief_was_taken() {
    let (obj, _) = with_restart_requested(&typed_brief("claude-code"), true);
    let (plan, st) = run(&obj, unreadable_reports());
    assert!(
        matches!(
            &plan.effects[..],
            [e] if matches!(&e.action, Action::Restart { conversation: None, .. })
        ),
        "{plan:#?}"
    );
    assert_eq!(st.retired_conversation.as_deref(), Some("conv-1"));
}

#[test]
fn the_retry_that_an_unconfirmed_fresh_restart_asks_for_is_not_held() {
    let (obj, mut st) = restarting_brief();
    restart_receipt(&mut st, Observation::unknown("timed out"));
    let (_, mut st) = run_at(&with_status(&obj, &st), unreadable_reports(), NOW + 1);
    let asked = cond(&st, "NeedsAttention");
    assert_eq!(asked.reason, "RestartUnconfirmed");
    assert!(asked.message.contains("`fleet restart t` again"));

    st.restart_requested = Some(fleet_api::task::RestartRequest {
        at: NOW + 2,
        fresh: false,
    });
    let (plan, st) = run_at(&with_status(&obj, &st), unreadable_reports(), NOW + 3);
    assert!(
        matches!(
            &plan.effects[..],
            [e] if matches!(&e.action, Action::Restart { conversation: None, .. })
        ),
        "{plan:#?}"
    );
    assert_eq!(st.restarts, 2);
}

#[test]
fn a_retry_held_after_a_failed_restart_says_how_to_go_on() {
    let (obj, mut st) = restarting_brief();
    let failed = EffectOutcome::Failed {
        why: "no window".into(),
    };
    restart_receipt(&mut st, Observation::Known(failed));
    let (_, mut st) = run_at(&with_status(&obj, &st), unreadable_reports(), NOW + 1);
    assert_eq!(cond(&st, "NeedsAttention").reason, "RestartFailed");
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));

    st.restart_requested = Some(fleet_api::task::RestartRequest {
        at: NOW + 2,
        fresh: false,
    });
    for second in 3..6 {
        let (plan, next) = run_at(&with_status(&obj, &st), unreadable_reports(), NOW + second);
        assert!(plan.effects.is_empty(), "{plan:#?}");
        let asked = cond(&next, "NeedsAttention");
        assert_eq!(asked.reason, "BriefUnconfirmed");
        assert!(asked.message.contains("fleet restart t --fresh"));
        st = next;
    }
}

#[test]
fn a_restart_reads_the_answer_that_came_while_the_reports_were_unreadable() {
    let (obj, mut st) = restarting_brief();
    restart_receipt(&mut st, Observation::Known(EffectOutcome::Restarted));
    let (_, st) = run_at(&with_status(&obj, &st), unreadable_reports(), NOW + 1);
    assert_eq!(cond(&st, "Restarted").reason, "Fresh");
}

#[test]
fn a_restart_keeps_the_conversation_of_a_brief_that_needs_no_proof() {
    use fleet_api::signal::State;
    let (obj, mut st) = with_restart_requested(&typed_brief("claude-code"), false);
    st.prompts.clear();
    let (plan, delivered) = run(&with_status(&obj, &st), reports(State::Idle, None));
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(delivered.phase, Phase::Briefed);
    assert_eq!(delivered.conversation.as_deref(), Some("conv-1"));

    st.receipts.insert(
        BRIEF_KEY.into(),
        receipt("brief", Observation::unknown("timed out")),
    );
    let unread = Observations {
        brief_delivered: Some(Observation::unknown("ssh: connection timed out")),
        ..reports(State::Idle, None)
    };
    let (plan, held) = run(&with_status(&obj, &st), unread);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(held.restart_request_answered, None);
    assert_eq!(held.conversation.as_deref(), Some("conv-1"));
}

fn restarting_brief() -> (Object, TaskStatus) {
    let obj = typed_brief("claude-code");
    let mut st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    st.restart_requested = Some(fleet_api::task::RestartRequest {
        at: NOW - 5,
        fresh: false,
    });
    let (_, st) = run(
        &with_status(&obj, &st),
        reports(fleet_api::signal::State::Idle, None),
    );
    (obj, st)
}

#[test]
fn a_restart_with_no_answer_holds_the_brief_until_the_new_agent_is_seen_and_asks_meanwhile() {
    use fleet_api::signal::State;
    let (obj, mut st) = restarting_brief();
    restart_receipt(&mut st, Observation::unknown("timed out"));
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        reports(State::Started, None),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "RestartUnconfirmed");
    assert!(
        cond(&st, "NeedsAttention")
            .message
            .contains("fleet restart t")
    );

    let mut seen = reports(State::Idle, None);
    if let Some(Observation::Known(r)) = &mut seen.signals {
        r.conversation = Some("conv-2".into());
    }
    let (plan, st) = run_at(&with_status(&obj, &st), seen.clone(), NOW + 2);
    assert!(
        plan.effects.is_empty(),
        "nothing is sent as the send is forgotten: {plan:#?}"
    );
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::False);

    let (plan, st) = run_at(&with_status(&obj, &st), seen, NOW + 3);
    assert!(
        matches!(&plan.effects[..], [e] if e.key == BRIEF_KEY),
        "{plan:#?}"
    );
    assert!(st.intents.contains_key(BRIEF_KEY) && st.prompts.contains_key(BRIEF_KEY));
}

#[test]
fn a_failed_restart_of_an_agent_without_its_brief_asks_for_another() {
    use fleet_api::signal::State;
    let (obj, mut st) = restarting_brief();
    let failed = EffectOutcome::Failed {
        why: "no window".into(),
    };
    restart_receipt(&mut st, Observation::Known(failed));
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        reports(State::Started, None),
        NOW + 1,
    );
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert_eq!(cond(&st, "NeedsAttention").reason, "RestartFailed");
    assert_eq!(st.conversation.as_deref(), Some("conv-1"));
}

#[test]
fn an_agent_that_took_another_text_is_not_said_to_be_waiting() {
    use fleet_api::signal::State;
    let obj = typed_brief("claude-code");
    let (_, st) = run(&obj, reports(State::Idle, None));
    let mut other = reports(State::Working, None);
    if let Some(Observation::Known(r)) = &mut other.signals {
        r.prompts.insert("edited".into(), NOW + 1);
        r.prompt_seqs.insert("edited".into(), 9);
    }
    let (plan, st) = run_at(&with_status(&obj, &st), other, NOW + 60_000);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(
        cond(&st, "NeedsAttention")
            .message
            .contains("took another text"),
        "{st:#?}"
    );
}

#[test]
fn a_text_the_agent_took_while_the_brief_was_held_does_not_count_against_the_brief() {
    use fleet_api::signal::State;
    let idle_after_another_text = || {
        let mut seen = reports(State::Idle, None);
        if let Some(Observation::Known(r)) = &mut seen.signals {
            r.prompts.insert("hello".into(), NOW + 1);
            r.prompt_seqs.insert("hello".into(), 9);
        }
        seen
    };
    let obj = typed_brief("claude-code");
    let (_, mut st) = run(&obj, reports(State::Idle, None));
    let held = EffectOutcome::Held {
        why: "the agent shows a dialog".into(),
    };
    st.receipts
        .insert(BRIEF_KEY.into(), receipt("brief", Observation::Known(held)));
    let (_, st) = run(&with_status(&obj, &st), reports(State::Idle, None));
    let looks_again = st.not_before.expect("a time");

    let (plan, mut st) = run_at(
        &with_status(&obj, &st),
        idle_after_another_text(),
        looks_again,
    );
    assert!(
        matches!(&plan.effects[..], [e] if e.key == BRIEF_KEY),
        "{plan:#?}"
    );
    let typed: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    st.receipts
        .insert(BRIEF_KEY.into(), typed.receipts[BRIEF_KEY].clone());
    let (_, st) = run_at(
        &with_status(&obj, &st),
        idle_after_another_text(),
        looks_again + 1_000,
    );
    let (plan, st) = run_at(
        &with_status(&obj, &st),
        idle_after_another_text(),
        looks_again + 12_000,
    );
    assert!(
        matches!(&plan.effects[..], [e] if e.key == SUBMIT_KEY),
        "{plan:#?}"
    );
    assert!(st.conditions.iter().all(|c| c.reason != "BriefNotTaken"));
}

#[test]
fn a_brief_whose_send_had_no_answer_is_submitted_too() {
    use fleet_api::signal::State;
    let obj = typed_brief("claude-code");
    let mut st: TaskStatus = serde_json::from_value(obj.status.clone()).unwrap();
    st.receipts.insert(
        BRIEF_KEY.into(),
        receipt("brief", Observation::unknown("timed out")),
    );
    let mut submits = 0;
    for second in (0..=150).step_by(30) {
        let (plan, next) = run_at(
            &with_status(&obj, &st),
            reports(State::Idle, None),
            NOW + second * 1_000,
        );
        submits += plan.effects.iter().filter(|e| e.key == SUBMIT_KEY).count();
        assert_eq!(
            plan.effects.len(),
            plan.effects.iter().filter(|e| e.key == SUBMIT_KEY).count()
        );
        st = next;
    }
    assert_eq!(submits, 3);
    assert_eq!(cond(&st, "NeedsAttention").reason, "BriefNotTaken");
}

#[test]
fn an_unfinished_restart_still_asks_after_another_reason_came_and_went() {
    use fleet_api::signal::State;
    let (obj, mut st) = restarting_brief();
    restart_receipt(&mut st, Observation::unknown("timed out"));
    let silent = || reports(State::Started, None);
    let (_, st) = run_at(&with_status(&obj, &st), silent(), NOW + 1);
    let absent = Observations {
        find: Some(Observation::Known(None)),
        ..silent()
    };
    let (_, st) = run_at(&with_status(&obj, &st), absent, NOW + 2);
    assert_eq!(cond(&st, "NeedsAttention").reason, "WorkerGone");

    let (_, st) = run_at(&with_status(&obj, &st), silent(), NOW + 3);
    assert_eq!(cond(&st, "NeedsAttention").reason, "RestartUnconfirmed");
    assert_eq!(cond(&st, "NeedsAttention").status, ConditionStatus::True);
}

#[test]
fn a_brief_reported_as_another_text_before_the_next_pass_is_not_said_to_be_waiting() {
    use fleet_api::signal::State;
    let obj = task(
        true,
        Some(TaskStatus {
            phase: Phase::Spawned,
            session: Some(session()),
            ..TaskStatus::default()
        }),
    );
    let (plan, mut st) = run(&obj, reports(State::Idle, None));
    assert_eq!(plan.effects[0].key, BRIEF_KEY);
    st.receipts.insert(
        BRIEF_KEY.into(),
        receipt(
            "brief",
            Observation::Known(EffectOutcome::Delivered {
                already: false,
                via: Some("input".into()),
                may_hold: true,
            }),
        ),
    );
    let mut other = reports(State::Idle, None);
    if let Some(Observation::Known(r)) = &mut other.signals {
        r.prompts.insert("reworded".into(), NOW + 1);
        r.prompt_seqs.insert("reworded".into(), 9);
    }
    let (plan, st) = run_at(&with_status(&obj, &st), other, NOW + 1_000);
    assert!(plan.effects.is_empty(), "{plan:#?}");
    assert!(
        cond(&st, "NeedsAttention")
            .message
            .contains("took another text"),
        "{st:#?}"
    );
}
