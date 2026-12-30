use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::thread;

use fleet_api::task::{PauseWhen, TaskStatus};
use fleet_api::{
    Clock, DeleteOutcome, FieldManager, Object, Observation, OwnerReference, Store, StoreError,
};
use fleet_store::FileStore;
use serde_json::{Value, json};

static SEQ: AtomicU32 = AtomicU32::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("store")
            .join(format!("{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[derive(Debug, Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl TestClock {
    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

fn task(name: &str) -> Object {
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": name},
        "spec": {"harness": "h", "brief": "b", "workspace": []}
    }))
    .unwrap()
}

fn known(o: Observation<Option<Object>>) -> Option<Object> {
    match o {
        Observation::Known(v) => v,
        Observation::Unknown { why } => panic!("unexpected Unknown: {why}"),
    }
}

fn status(phase: &str) -> Value {
    json!({"phase": phase, "observedGeneration": 1})
}

#[test]
fn create_is_exclusive_under_a_race() {
    let dir = Dir::new("create-race");
    let store = FileStore::open(&dir.0).unwrap();
    drop(store);
    let wins = Arc::new(AtomicU32::new(0));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (root, wins) = (dir.0.clone(), wins.clone());
            thread::spawn(move || {
                let store = FileStore::open(&root).unwrap();
                match store.create(task("same"), FieldManager::Apply) {
                    Ok(_) => {
                        wins.fetch_add(1, Ordering::SeqCst);
                    }
                    Err(StoreError::AlreadyExists(_)) => {}
                    Err(e) => panic!("{e}"),
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(wins.load(Ordering::SeqCst), 1);
    assert!(
        fs::read_dir(dir.0.join("tmp")).unwrap().next().is_none(),
        "no temp file left"
    );
}

#[test]
fn a_brief_that_a_runtime_types_nothing_of_is_refused_on_create_and_on_change() {
    let dir = Dir::new("blank-brief");
    let store = FileStore::open(&dir.0).unwrap();
    let cron = |brief: &str| -> Object {
        serde_json::from_value(json!({
            "apiVersion": "fleet/v1alpha1",
            "kind": "CronTask",
            "metadata": {"name": "nightly"},
            "spec": {
                "schedule": "0 2 * * *",
                "template": {"spec": {"harness": "h", "brief": brief, "workspace": []}}
            }
        }))
        .unwrap()
    };
    let refused = store
        .create(cron("\u{7}"), FieldManager::Apply)
        .unwrap_err();
    assert!(refused.to_string().contains("brief is blank"), "{refused}");
    let made = store.create(cron("Go."), FieldManager::Apply).unwrap();
    let refused = store
        .update_spec(
            "CronTask",
            "nightly",
            cron("\u{7}").spec,
            None,
            made.metadata.resource_version,
            FieldManager::Apply,
        )
        .unwrap_err();
    assert!(refused.to_string().contains("brief is blank"), "{refused}");
}

#[test]
fn compare_and_swap_loses_no_update() {
    let dir = Dir::new("cas");
    let store = FileStore::open(&dir.0).unwrap();
    store.create(task("counter"), FieldManager::Apply).unwrap();
    let threads = 6;
    let per = 15;
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let root = dir.0.clone();
            thread::spawn(move || {
                let store = FileStore::open(&root).unwrap();
                let mut conflicts = 0;
                for _ in 0..per {
                    loop {
                        let cur = known(store.get("Task", "counter")).unwrap();
                        let n: u64 = cur
                            .metadata
                            .labels
                            .get("n")
                            .map_or(0, |v| v.parse().unwrap());
                        let labels = BTreeMap::from([("n".to_string(), (n + 1).to_string())]);
                        let rv = cur.metadata.resource_version;
                        match store.update_spec(
                            "Task",
                            "counter",
                            cur.spec.clone(),
                            Some(labels),
                            rv,
                            FieldManager::Apply,
                        ) {
                            Ok(_) => break,
                            Err(StoreError::Conflict { .. }) => conflicts += 1,
                            Err(e) => panic!("{e}"),
                        }
                    }
                }
                conflicts
            })
        })
        .collect();
    let conflicts: u32 = handles.into_iter().map(|h| h.join().unwrap()).sum();
    let end = known(store.get("Task", "counter")).unwrap();
    assert_eq!(
        end.metadata.labels["n"],
        (threads * per).to_string(),
        "every increment landed"
    );
    assert_eq!(end.metadata.generation, 1, "labels do not bump generation");
    let _ = conflicts;
}

#[test]
fn a_stale_write_is_a_conflict() {
    let dir = Dir::new("stale");
    let store = FileStore::open(&dir.0).unwrap();
    let a = store.create(task("t"), FieldManager::Apply).unwrap();
    let mut spec = a.spec.clone();
    spec["dispatch"] = json!(true);
    let b = store
        .update_spec(
            "Task",
            "t",
            spec.clone(),
            None,
            a.metadata.resource_version,
            FieldManager::Apply,
        )
        .unwrap();
    assert_eq!(b.metadata.generation, 2);
    let err = store
        .update_spec(
            "Task",
            "t",
            spec,
            None,
            a.metadata.resource_version,
            FieldManager::Apply,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Conflict { expected, actual, .. } if expected == a.metadata.resource_version && actual == b.metadata.resource_version)
    );
}

#[test]
fn a_crashed_write_leaves_the_old_record_and_no_temp() {
    let dir = Dir::new("torn");
    let store = FileStore::open(&dir.0).unwrap();
    let a = store.create(task("t"), FieldManager::Apply).unwrap();
    drop(store);
    fs::write(dir.0.join("tmp").join("999-0.tmp"), b"{\"half\": ").unwrap();
    let store = FileStore::open(&dir.0).unwrap();
    assert!(
        fs::read_dir(dir.0.join("tmp")).unwrap().next().is_none(),
        "open removes a dead writer's temp file"
    );
    assert_eq!(
        known(store.get("Task", "t")).unwrap(),
        a,
        "the record is the last complete one"
    );
}

#[test]
fn a_torn_record_is_unknown_and_blocks_writes() {
    let dir = Dir::new("corrupt");
    let store = FileStore::open(&dir.0).unwrap();
    store.create(task("t"), FieldManager::Apply).unwrap();
    let path = dir.0.join("objects").join("Task").join("t.json");
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    assert!(store.get("Task", "t").is_unknown());
    assert!(store.list("Task").is_unknown(), "never a partial list");
    assert!(
        matches!(
            store.create(task("t"), FieldManager::Apply),
            Err(StoreError::Unknown(_))
        ),
        "a create cannot tell whether the name is free"
    );
    assert!(matches!(
        store.delete("Task", "t", FieldManager::Apply),
        Err(StoreError::Unknown(_))
    ));
    assert_eq!(
        known(store.get("Task", "absent")),
        None,
        "absence is still Known"
    );
}

#[test]
fn a_record_holding_another_name_is_corrupt() {
    let dir = Dir::new("misfiled");
    let store = FileStore::open(&dir.0).unwrap();
    store.create(task("a"), FieldManager::Apply).unwrap();
    let objects = dir.0.join("objects").join("Task");
    fs::copy(objects.join("a.json"), objects.join("b.json")).unwrap();
    assert!(store.get("Task", "b").is_unknown());
}

#[test]
fn each_field_manager_writes_only_its_own_status_fields() {
    let dir = Dir::new("owners");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();

    let err = store
        .update_status(
            "Task",
            "t",
            status("Briefed"),
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("worker may not write status.")),
        "{err}"
    );
    let err = store
        .update_status(
            "Task",
            "t",
            status("Briefed"),
            t.metadata.resource_version,
            FieldManager::Apply,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");

    let t = store
        .update_status(
            "Task",
            "t",
            status("Briefed"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    let mut with_result = t.status.clone();
    with_result["result"] = json!({"outcome": "shipped", "generation": 1});
    let err = store
        .update_status(
            "Task",
            "t",
            with_result.clone(),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("status.result")),
        "{err}"
    );
    let t = store
        .update_status(
            "Task",
            "t",
            with_result,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap();
    let st: TaskStatus = serde_json::from_value(t.status).unwrap();
    assert!(st.result.is_some());

    let err = store.update_status(
        "Task",
        "t",
        json!({"phase": "NotAPhase"}),
        t.metadata.resource_version,
        FieldManager::TaskController,
        Some(&lease),
    );
    assert!(
        matches!(err, Err(StoreError::Invalid(_))),
        "status must parse as the kind's status"
    );
    let cfg: Object =
        serde_json::from_value(json!({"apiVersion": "fleet/v1alpha1", "kind": "TaskConfig",
        "metadata": {"name": "worker"}, "spec": {"harness": "h", "hostRef": "local"}}))
        .unwrap();
    assert!(
        matches!(
            store.create(cfg, FieldManager::Apply),
            Err(StoreError::Invalid(_))
        ),
        "unsupported kinds are refused"
    );
    let err = store.update_status(
        "TaskConfig",
        "worker",
        json!({}),
        1,
        FieldManager::TaskController,
        Some(&lease),
    );
    assert!(
        matches!(err, Err(StoreError::Forbidden(_))),
        "no other kind has a status"
    );
}

#[test]
fn a_controller_writes_only_under_the_current_lease() {
    let dir = Dir::new("lease");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let rv = t.metadata.resource_version;

    let err = store
        .update_status(
            "Task",
            "t",
            status("Spawning"),
            rv,
            FieldManager::TaskController,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::LeaseLost(_)));

    let a = store.acquire_lease("a", 1_000).unwrap();
    assert!(
        matches!(store.acquire_lease("b", 1_000), Err(StoreError::LeaseHeld { ref holder, .. }) if holder == "a")
    );
    assert!(
        matches!(
            store.acquire_lease("a", 1_000),
            Err(StoreError::LeaseHeld { .. })
        ),
        "not even under the same holder name"
    );
    let a = store.renew_lease(&a, 1_000).unwrap();

    clock.advance(1_001);
    let err = store
        .update_status(
            "Task",
            "t",
            status("Spawning"),
            rv,
            FieldManager::TaskController,
            Some(&a),
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::LeaseLost(_)),
        "an expired lease fences its holder"
    );
    let b = store.acquire_lease("b", 1_000).unwrap();
    assert!(
        b.token > a.token,
        "the fencing token grows when the lease changes hands"
    );
    assert!(
        matches!(store.renew_lease(&a, 1_000), Err(StoreError::LeaseLost(_))),
        "a lost lease cannot be renewed back"
    );
    store
        .update_status(
            "Task",
            "t",
            status("Spawning"),
            rv,
            FieldManager::TaskController,
            Some(&b),
        )
        .unwrap();

    store.release_lease(&b).unwrap();
    let c = store.acquire_lease("c", 1_000).unwrap();
    assert!(c.token > b.token, "release keeps the token monotonic");
    assert!(matches!(
        store.update_status(
            "Task",
            "t",
            status("Spawned"),
            rv + 1,
            FieldManager::TaskController,
            Some(&b)
        ),
        Err(StoreError::LeaseLost(_))
    ));
}

#[test]
fn a_holder_reclaims_its_own_expired_lease_but_never_one_taken_since() {
    let dir = Dir::new("reclaim");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    let a = store.acquire_lease("a", 1_000).unwrap();
    clock.advance(5_000);
    assert!(matches!(
        store.renew_lease(&a, 1_000),
        Err(StoreError::LeaseLost(_))
    ));
    let reclaimed = store.reclaim_lease(&a, 1_000).unwrap();
    assert_eq!(reclaimed.token, a.token, "the token is unchanged");
    assert_eq!(reclaimed.expires_at, clock.now() + 1_000);
    store.renew_lease(&reclaimed, 1_000).unwrap();

    clock.advance(5_000);
    let again = store.acquire_lease("a", 1_000).unwrap();
    assert!(
        matches!(
            store.reclaim_lease(&reclaimed, 1_000),
            Err(StoreError::LeaseLost(_))
        ),
        "the same holder under a newer token took it"
    );
    store.renew_lease(&again, 1_000).unwrap();

    clock.advance(5_000);
    let b = store.acquire_lease("b", 1_000).unwrap();
    assert!(matches!(
        store.reclaim_lease(&a, 1_000),
        Err(StoreError::LeaseLost(_))
    ));
    store.renew_lease(&b, 1_000).unwrap();
}

#[test]
fn finalizers_hold_deletion_and_only_the_controller_removes_them() {
    let dir = Dir::new("finalizers");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    assert_eq!(t.metadata.finalizers, vec!["fleet.dev/release".to_string()]);
    assert!(matches!(
        store.delete("Task", "t", FieldManager::TaskController),
        Err(StoreError::Forbidden(_))
    ));
    assert_eq!(
        store.delete("Task", "t", FieldManager::Apply).unwrap(),
        DeleteOutcome::Marked
    );
    let t = known(store.get("Task", "t")).expect("still there");
    assert!(t.is_deleting());
    let mut spec = t.spec.clone();
    spec["dispatch"] = json!(true);
    assert!(matches!(
        store.update_spec(
            "Task",
            "t",
            spec,
            None,
            t.metadata.resource_version,
            FieldManager::Apply
        ),
        Err(StoreError::Forbidden(_))
    ));

    let lease = store.acquire_lease("m", 10_000).unwrap();
    let rv = t.metadata.resource_version;
    assert!(matches!(
        store.remove_finalizer(
            "Task",
            "t",
            "fleet.dev/release",
            rv,
            FieldManager::Worker,
            &lease
        ),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        store.remove_finalizer(
            "Task",
            "t",
            "fleet.dev/release",
            rv - 1,
            FieldManager::TaskController,
            &lease
        ),
        Err(StoreError::Conflict { .. })
    ));
    assert_eq!(
        store
            .remove_finalizer(
                "Task",
                "t",
                "fleet.dev/release",
                rv,
                FieldManager::TaskController,
                &lease
            )
            .unwrap(),
        DeleteOutcome::Removed
    );
    assert_eq!(known(store.get("Task", "t")), None);
}

#[test]
fn nothing_owns_a_task() {
    let dir = Dir::new("no-owners");
    let store = FileStore::open(&dir.0).unwrap();
    let parent = store.create(task("parent"), FieldManager::Apply).unwrap();
    let mut child = task("child");
    child.metadata.owner_references = vec![OwnerReference {
        kind: "Task".into(),
        name: "parent".into(),
        uid: parent.metadata.uid.clone(),
        controller: true,
    }];
    assert!(
        matches!(
            store.create(child, FieldManager::Apply),
            Err(StoreError::Invalid(_))
        ),
        "an owner reference is refused"
    );
    assert_eq!(known(store.get("Task", "child")), None);
}
#[test]
fn metadata_the_store_assigns_cannot_be_supplied() {
    let dir = Dir::new("assigned");
    let store = FileStore::open(&dir.0).unwrap();
    let mut t = task("t");
    t.metadata.uid = "u1".into();
    assert!(matches!(
        store.create(t, FieldManager::Apply),
        Err(StoreError::Invalid(_))
    ));
    let mut t = task("t");
    t.status = json!({"phase": "Concluded"});
    assert!(matches!(
        store.create(t, FieldManager::Apply),
        Err(StoreError::Invalid(_))
    ));
    let mut t = task("../escape");
    t.metadata.name = "../escape".into();
    assert!(matches!(
        store.create(t, FieldManager::Apply),
        Err(StoreError::Invalid(_))
    ));
    assert!(
        store.get("Task", "../escape").is_unknown(),
        "an invalid name is refused, not looked up"
    );
}

#[test]
fn a_foreign_or_newer_directory_is_refused() {
    let dir = Dir::new("foreign");
    fs::create_dir_all(&dir.0).unwrap();
    fs::write(dir.0.join("notes.txt"), b"x").unwrap();
    assert!(matches!(
        FileStore::open(&dir.0),
        Err(StoreError::Invalid(_))
    ));
    let dir = Dir::new("newer");
    fs::create_dir_all(&dir.0).unwrap();
    fs::write(
        dir.0.join("store.json"),
        br#"{"format": "fleet-store", "version": 2}"#,
    )
    .unwrap();
    assert!(matches!(
        FileStore::open(&dir.0),
        Err(StoreError::Unsupported(_))
    ));
}

#[cfg(unix)]
#[test]
fn not_found_and_inaccessible_are_different_answers() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("perm");
    let store = FileStore::open(&dir.0).unwrap();
    store.create(task("t"), FieldManager::Apply).unwrap();
    let kind_dir = dir.0.join("objects").join("Task");
    fs::set_permissions(&kind_dir, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&kind_dir).is_ok();
    let (get, list) = (store.get("Task", "t"), store.list("Task"));
    fs::set_permissions(&kind_dir, fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return; // running as root: permissions do not apply
    }
    assert!(get.is_unknown(), "{get:?}");
    assert!(list.is_unknown(), "{list:?}");
}

#[test]
fn a_finalizer_never_comes_off_a_live_object() {
    let dir = Dir::new("live-finalizer");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let err = store
        .remove_finalizer(
            "Task",
            "t",
            "fleet.dev/release",
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    assert_eq!(
        store.delete("Task", "t", FieldManager::Apply).unwrap(),
        DeleteOutcome::Marked
    );
}

#[test]
fn a_new_lease_token_is_above_every_earlier_one_even_when_the_lease_record_is_lost() {
    let dir = Dir::new("lost-lease");
    let store = FileStore::open(&dir.0).unwrap();
    let old = store.acquire_lease("a", 10_000).unwrap();
    fs::remove_file(dir.0.join("lease.json")).unwrap();
    let new = store.acquire_lease("b", 10_000).unwrap();
    assert!(new.token > old.token, "{} after {}", new.token, old.token);
}

#[test]
fn a_lease_token_ahead_of_the_counter_still_never_goes_back() {
    let dir = Dir::new("token-ahead");
    let store = FileStore::open(&dir.0).unwrap();
    fs::write(
        dir.0.join("lease.json"),
        json!({"holder": "old", "token": 100, "expiresAt": 0}).to_string(),
    )
    .unwrap();
    let upgraded = store.acquire_lease("a", 10_000).unwrap();
    assert!(upgraded.token > 100, "{}", upgraded.token);
    fs::remove_file(dir.0.join("lease.json")).unwrap();
    let next = store.acquire_lease("b", 10_000).unwrap();
    assert!(
        next.token > upgraded.token,
        "{} after {}",
        next.token,
        upgraded.token
    );
}

#[test]
fn one_process_at_a_time_holds_the_manager_lock() {
    let dir = Dir::new("manager-lock");
    let store = FileStore::open(&dir.0).unwrap();
    let held = store.lock_manager().unwrap().expect("a free lock is taken");
    assert!(
        store.lock_manager().unwrap().is_none(),
        "a held lock is refused"
    );
    drop(held);
    assert!(
        store.lock_manager().unwrap().is_some(),
        "a released lock is free"
    );
    assert!(
        FileStore::open(&dir.0).is_ok(),
        "the manager's files belong to the store"
    );
}

#[test]
fn a_stale_token_is_refused_even_under_the_same_holder_name() {
    let dir = Dir::new("same-holder");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let old = store.acquire_lease("m", 1_000).unwrap();
    clock.advance(1_001);
    let new = store.acquire_lease("m", 1_000).unwrap();
    assert_eq!(old.holder, new.holder);
    assert!(new.token > old.token);
    let rv = t.metadata.resource_version;
    let err = store
        .update_status(
            "Task",
            "t",
            status("Spawning"),
            rv,
            FieldManager::TaskController,
            Some(&old),
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::LeaseLost(_)),
        "the token, not the name, fences: {err}"
    );
    assert!(matches!(
        store.renew_lease(&old, 1_000),
        Err(StoreError::LeaseLost(_))
    ));
    store
        .update_status(
            "Task",
            "t",
            status("Spawning"),
            rv,
            FieldManager::TaskController,
            Some(&new),
        )
        .unwrap();
}

#[test]
fn concurrent_creates_of_distinct_objects_get_distinct_uids_and_versions() {
    let dir = Dir::new("distinct");
    drop(FileStore::open(&dir.0).unwrap());
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let root = dir.0.clone();
            thread::spawn(move || {
                let store = FileStore::open(&root).unwrap();
                (0..5)
                    .map(|j| {
                        store
                            .create(task(&format!("t{i}-{j}")), FieldManager::Apply)
                            .unwrap()
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let all: Vec<Object> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    let uids: std::collections::BTreeSet<_> = all.iter().map(|o| o.metadata.uid.clone()).collect();
    let rvs: std::collections::BTreeSet<_> =
        all.iter().map(|o| o.metadata.resource_version).collect();
    assert_eq!(
        (uids.len(), rvs.len()),
        (40, 40),
        "every uid and resourceVersion is unique"
    );
    match FileStore::open(&dir.0).unwrap().list("Task") {
        Observation::Known(objs) => assert_eq!(objs.len(), 40),
        Observation::Unknown { why } => panic!("{why}"),
    }
}

#[test]
fn a_writer_waits_out_a_slow_lock_holder_instead_of_failing_busy() {
    let dir = Dir::new("slow-holder");
    let store = FileStore::open(&dir.0).unwrap();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.0.join("lock"))
        .unwrap();
    lock.lock().unwrap();
    let root = dir.0.clone();
    let waiter = thread::spawn(move || {
        FileStore::open(&root).and_then(|s| s.create(task("late"), FieldManager::Apply))
    });
    thread::sleep(std::time::Duration::from_secs(11));
    lock.unlock().unwrap();
    let created = waiter.join().unwrap();
    assert!(
        created.is_ok(),
        "the waiter must get the lock once it is free: {created:?}"
    );
    assert!(known(store.get("Task", "late")).is_some());
}

fn change_request(name: &str) -> Object {
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "ChangeRequest",
        "metadata": {"name": name},
        "spec": {"url": "https://forge.test/acme/widgets/pull/7"}
    }))
    .unwrap()
}

#[test]
fn a_controllers_delete_is_fenced_by_uid_version_and_lease() {
    let dir = Dir::new("delete-fenced");
    let store = FileStore::open(&dir.0).unwrap();
    let cr = FieldManager::ChangeRequestController;
    let created = store
        .create(change_request("cr-1"), FieldManager::Apply)
        .unwrap();
    let (uid, rv) = (
        created.metadata.uid.clone(),
        created.metadata.resource_version,
    );
    let lease = store.acquire_lease("m", 60_000).unwrap();

    assert!(matches!(
        store.delete_fenced(
            "ChangeRequest",
            "cr-1",
            &uid,
            rv,
            FieldManager::Apply,
            &lease
        ),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        store.delete_fenced("ChangeRequest", "cr-1", &uid, rv + 1, cr.clone(), &lease),
        Err(StoreError::Conflict { .. })
    ));
    store
        .delete("ChangeRequest", "cr-1", FieldManager::Apply)
        .unwrap();
    let again = store
        .create(change_request("cr-1"), FieldManager::Apply)
        .unwrap();
    assert_ne!(again.metadata.uid, uid);
    assert!(matches!(
        store.delete_fenced(
            "ChangeRequest",
            "cr-1",
            &uid,
            again.metadata.resource_version,
            cr.clone(),
            &lease
        ),
        Err(StoreError::Conflict { .. })
    ));
    assert!(
        known(store.get("ChangeRequest", "cr-1")).is_some(),
        "still there"
    );
    store.release_lease(&lease).unwrap();
    let (uid2, rv2) = (again.metadata.uid.clone(), again.metadata.resource_version);
    assert!(matches!(
        store.delete_fenced("ChangeRequest", "cr-1", &uid2, rv2, cr.clone(), &lease),
        Err(StoreError::LeaseLost(_))
    ));
    let lease = store.acquire_lease("m", 60_000).unwrap();
    assert_eq!(
        store
            .delete_fenced("ChangeRequest", "cr-1", &uid2, rv2, cr.clone(), &lease)
            .unwrap(),
        DeleteOutcome::Removed,
        "no finalizer: the record goes at once"
    );
    assert!(known(store.get("ChangeRequest", "cr-1")).is_none());
}

#[test]
fn change_request_status_belongs_to_its_controller_alone() {
    let dir = Dir::new("cr-status-owner");
    let store = FileStore::open(&dir.0).unwrap();
    let created = store
        .create(change_request("cr-2"), FieldManager::Apply)
        .unwrap();
    let rv = created.metadata.resource_version;
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let status = json!({"phase": "Watching", "revision": 1, "everReady": true, "droppedBefore": 0});
    for by in [
        FieldManager::Apply,
        FieldManager::Worker,
        FieldManager::TaskController,
    ] {
        let err = store
            .update_status(
                "ChangeRequest",
                "cr-2",
                status.clone(),
                rv,
                by.clone(),
                Some(&lease),
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(_) | StoreError::LeaseLost(_)),
            "{by:?}: {err}"
        );
    }
    assert!(
        matches!(
            store.update_status(
                "ChangeRequest",
                "cr-2",
                json!({"phase": "Elsewhere"}),
                rv,
                FieldManager::ChangeRequestController,
                Some(&lease)
            ),
            Err(StoreError::Invalid(_))
        ),
        "a status its readers would refuse is not stored"
    );
    store
        .update_status(
            "ChangeRequest",
            "cr-2",
            status,
            rv,
            FieldManager::ChangeRequestController,
            Some(&lease),
        )
        .unwrap();
    let mut other = change_request("cr-2").spec;
    other["url"] = json!("https://forge.test/acme/widgets/pull/8");
    let current = known(store.get("ChangeRequest", "cr-2")).unwrap();
    assert!(matches!(
        store.update_spec(
            "ChangeRequest",
            "cr-2",
            other,
            None,
            current.metadata.resource_version,
            FieldManager::Apply
        ),
        Err(StoreError::Invalid(_))
    ));
}

use fleet_api::inbox::{DeliveryReceipt, InboxAbout, InboxEntry, MAX_DELIVERIES, MAX_INBOX};

fn entry(key: &str) -> InboxEntry {
    InboxEntry {
        key: key.into(),
        from: "cli/tester".into(),
        text: format!("message {key}"),
        about: None,
        answers: Vec::new(),
        amends: None,
        notice: None,
        thread: None,
        queued_at: 1,
    }
}

fn receipt(key: &str) -> DeliveryReceipt {
    DeliveryReceipt {
        key: key.into(),
        from: String::new(),
        at: 2,
        recovered: false,
        delivered_via: None,
        may_hold: false,
    }
}

fn inbox_status(obj: &Object) -> TaskStatus {
    serde_json::from_value(obj.status.clone()).unwrap_or_default()
}

#[test]
fn an_inbox_key_is_refused_while_queued_or_receipted() {
    let dir = Dir::new("inbox-dup");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = store
        .append_inbox(
            "t",
            entry("k1"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    let err = store
        .append_inbox(
            "t",
            entry("k1"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::AlreadyExists(_)), "{err}");
    assert_eq!(inbox_status(&t).inbox.len(), 1, "nothing was written");

    let rv = t.metadata.resource_version;
    let t = store
        .record_delivery(
            "t",
            t.status.clone(),
            receipt("k1"),
            rv,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap();
    assert_eq!(t.metadata.resource_version, rv + 1, "one write");
    let st = inbox_status(&t);
    assert!(st.inbox.is_empty());
    assert_eq!(st.deliveries.receipts.len(), 1);
    assert_eq!(st.deliveries.receipts[0].key, "k1");
    assert_eq!(st.deliveries.receipts[0].from, "cli/tester");
    let err = store
        .append_inbox(
            "t",
            entry("k1"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::AlreadyExists(_)),
        "a receipted key is refused too: {err}"
    );
    assert!(matches!(
        store.record_delivery(
            "t",
            t.status.clone(),
            receipt("k9"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        ),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn the_inbox_bound_and_the_delivered_revision_hold_on_append() {
    let dir = Dir::new("inbox-bound");
    let store = FileStore::open(&dir.0).unwrap();
    let mut t = store.create(task("t"), FieldManager::Apply).unwrap();
    for i in 0..=MAX_INBOX {
        t = store
            .append_inbox(
                "t",
                entry(&format!("k{i}")),
                t.metadata.resource_version,
                FieldManager::Cli,
                None,
            )
            .unwrap_or_else(|e| panic!("append {i}: {e}"));
    }
    assert_eq!(inbox_status(&t).inbox.len(), MAX_INBOX + 1);
    let err = store
        .append_inbox(
            "t",
            entry("one-more"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("still to deliver")),
        "{err}"
    );
    assert_eq!(inbox_status(&t).inbox.len(), MAX_INBOX + 1);

    let dir2 = Dir::new("inbox-revision");
    let store2 = FileStore::open(&dir2.0).unwrap();
    let mut r = store2.create(task("r"), FieldManager::Apply).unwrap();
    let relay = |key: &str, revision: u64| InboxEntry {
        from: "cli/relay".into(),
        about: Some(InboxAbout {
            uid: "c1".into(),
            revision,
            head: Some("abc".into()),
        }),
        ..entry(key)
    };
    let lease2 = store2.acquire_lease("m", 60_000).unwrap();
    r = store2
        .append_inbox(
            "r",
            relay("relay/7", 7),
            r.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    r = store2
        .record_delivery(
            "r",
            r.status.clone(),
            receipt("relay/7"),
            r.metadata.resource_version,
            FieldManager::TaskController,
            &lease2,
        )
        .unwrap();
    for i in 0..MAX_DELIVERIES {
        let k = format!("s{i}");
        r = store2
            .append_inbox(
                "r",
                entry(&k),
                r.metadata.resource_version,
                FieldManager::Cli,
                None,
            )
            .unwrap();
        r = store2
            .record_delivery(
                "r",
                r.status.clone(),
                receipt(&k),
                r.metadata.resource_version,
                FieldManager::TaskController,
                &lease2,
            )
            .unwrap();
    }
    let st = inbox_status(&r);
    assert_eq!(
        st.deliveries.receipts.len(),
        MAX_DELIVERIES,
        "newest 100 kept"
    );
    assert!(
        !st.deliveries.delivered("relay/7"),
        "the oldest rotated out"
    );
    assert_eq!(
        st.deliveries.revisions["c1"], 7,
        "kept per mirror uid, past the receipt"
    );
    let err = store2
        .append_inbox(
            "r",
            relay("relay/7b", 7),
            r.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("revision 7")),
        "{err}"
    );
    store2
        .append_inbox(
            "r",
            relay("relay/8", 8),
            r.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
}

#[test]
fn only_named_callers_reach_the_inbox_and_never_through_a_status_write() {
    let dir = Dir::new("inbox-callers");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let rv = t.metadata.resource_version;
    for by in [
        FieldManager::Apply,
        FieldManager::Worker,
        FieldManager::TaskController,
    ] {
        let err = store
            .append_inbox("t", entry("k1"), rv, by.clone(), Some(&lease))
            .unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{by:?}: {err}");
    }
    let mut mislabelled = entry("k1");
    mislabelled.from = "forge/cr-1".into();
    assert!(matches!(
        store.append_inbox("t", mislabelled, rv, FieldManager::Cli, None),
        Err(StoreError::Invalid(_))
    ));
    let t = store
        .append_inbox("t", entry("k1"), rv, FieldManager::Cli, None)
        .unwrap();

    let mut replaced = t.status.clone();
    replaced["inbox"] = json!([]);
    for (by, lease) in [
        (FieldManager::TaskController, Some(&lease)),
        (FieldManager::Worker, None),
    ] {
        let err = store
            .update_status(
                "Task",
                "t",
                replaced.clone(),
                t.metadata.resource_version,
                by.clone(),
                lease,
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains("status.inbox")),
            "{by:?}: {err}"
        );
    }
    let mut edited = t.status.clone();
    edited["inbox"][0]["text"] = json!("tampered");
    let err = store
        .record_delivery(
            "t",
            edited,
            receipt("k1"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    for by in [FieldManager::Cli, FieldManager::Worker, FieldManager::Apply] {
        let err = store
            .record_delivery(
                "t",
                t.status.clone(),
                receipt("k1"),
                t.metadata.resource_version,
                by.clone(),
                &lease,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{by:?}: {err}");
    }
    let mut moved = t.status.clone();
    moved["phase"] = json!("Briefed");
    let t = store
        .record_delivery(
            "t",
            moved,
            receipt("k1"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap();
    assert_eq!(t.status["phase"], "Briefed");
    assert!(t.status["inbox"].as_array().is_none_or(Vec::is_empty));
    let stale = store.acquire_lease("n", 10_000);
    assert!(stale.is_err(), "the lease is held");
    let t2 = store
        .append_inbox(
            "t",
            entry("k2"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    store.release_lease(&lease).unwrap();
    assert!(matches!(
        store.record_delivery(
            "t",
            t2.status.clone(),
            receipt("k2"),
            t2.metadata.resource_version,
            FieldManager::TaskController,
            &lease
        ),
        Err(StoreError::LeaseLost(_))
    ));
    store.delete("Task", "t", FieldManager::Apply).unwrap();
    let t = known(store.get("Task", "t")).unwrap();
    assert!(matches!(
        store.append_inbox(
            "t",
            entry("k3"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None
        ),
        Err(StoreError::Forbidden(_))
    ));
}

#[test]
fn concurrent_appends_and_removes_lose_nothing() {
    let dir = Dir::new("inbox-race");
    let store = FileStore::open(&dir.0).unwrap();
    store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let senders = 4;
    let per = 6;
    let appenders: Vec<_> = (0..senders)
        .map(|s| {
            let root = dir.0.clone();
            thread::spawn(move || {
                let store = FileStore::open(&root).unwrap();
                for i in 0..per {
                    loop {
                        let cur = known(store.get("Task", "t")).unwrap();
                        let e = entry(&format!("s{s}-{i}"));
                        match store.append_inbox(
                            "t",
                            e,
                            cur.metadata.resource_version,
                            FieldManager::Cli,
                            None,
                        ) {
                            Ok(_) => break,
                            Err(StoreError::Conflict { .. } | StoreError::Forbidden(_)) => {
                                thread::sleep(std::time::Duration::from_millis(2));
                            }
                            Err(e) => panic!("{e}"),
                        }
                    }
                }
            })
        })
        .collect();
    let mut delivered = 0;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while delivered < senders * per {
        assert!(
            std::time::Instant::now() < deadline,
            "delivered {delivered}"
        );
        let cur = known(store.get("Task", "t")).unwrap();
        let st = inbox_status(&cur);
        let Some(head) = st.inbox.first() else {
            thread::sleep(std::time::Duration::from_millis(2));
            continue;
        };
        match store.record_delivery(
            "t",
            cur.status.clone(),
            receipt(&head.key),
            cur.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        ) {
            Ok(_) => delivered += 1,
            Err(StoreError::Conflict { .. }) => {}
            Err(e) => panic!("{e}"),
        }
    }
    for h in appenders {
        h.join().unwrap();
    }
    let st = inbox_status(&known(store.get("Task", "t")).unwrap());
    assert!(st.inbox.is_empty(), "{:?}", st.inbox);
    let keys: std::collections::BTreeSet<_> = st
        .deliveries
        .receipts
        .iter()
        .map(|r| r.key.clone())
        .collect();
    assert_eq!(
        keys.len(),
        senders * per,
        "every entry delivered exactly once"
    );
    assert!(
        fs::read_dir(dir.0.join("tmp")).unwrap().next().is_none(),
        "no temp file left"
    );
}

#[test]
fn a_torn_inbox_write_leaves_the_last_complete_record() {
    let dir = Dir::new("inbox-torn");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let t = store
        .append_inbox(
            "t",
            entry("k1"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    drop(store);
    fs::write(dir.0.join("tmp").join("999-0.tmp"), b"{\"half\": ").unwrap();
    let store = FileStore::open(&dir.0).unwrap();
    assert!(fs::read_dir(dir.0.join("tmp")).unwrap().next().is_none());
    assert_eq!(known(store.get("Task", "t")).unwrap(), t);
    assert_eq!(inbox_status(&t).inbox.len(), 1);
    let path = dir.0.join("objects").join("Task").join("t.json");
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    assert!(matches!(
        store.append_inbox(
            "t",
            entry("k2"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None
        ),
        Err(StoreError::Unknown(_))
    ));
    assert!(matches!(
        store.record_delivery(
            "t",
            t.status.clone(),
            receipt("k1"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease
        ),
        Err(StoreError::Unknown(_))
    ));
    assert_eq!(
        fs::read(&path).unwrap(),
        &bytes[..bytes.len() / 2],
        "never repaired"
    );
}

#[test]
fn task_controller_relays_its_subscription_cursors_and_notices_in_one_write() {
    use fleet_api::subscription::{SubscriptionCursor, SubscriptionsStatus};
    let dir = Dir::new("relay-notice");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let cursors = |after: u64, notices: u64| {
        serde_json::to_value(SubscriptionsStatus {
            notices,
            cursors: vec![SubscriptionCursor {
                board: "shared".into(),
                filter: Default::default(),
                board_uid: Some("b1".into()),
                after,
                notice: Some(format!("notice/{notices}")),
            }],
        })
        .unwrap()
    };
    let notice = |key: &str| InboxEntry {
        from: "board/shared".into(),
        ..entry(key)
    };
    let mut mislabelled = notice("notice/1");
    mislabelled.from = "cli/shared".into();
    assert!(matches!(
        store.record_relay(
            "t",
            cursors(3, 1),
            vec![mislabelled],
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease
        ),
        Err(StoreError::Invalid(_))
    ));
    let err = store
        .record_relay(
            "t",
            json!({"changes": {}}),
            vec![],
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)), "{err}");
    let t = store
        .record_relay(
            "t",
            cursors(3, 1),
            vec![notice("notice/1")],
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.subscriptions.cursors[0].after, 3);
    assert_eq!(st.inbox.len(), 1);

    let err = store
        .record_relay(
            "t",
            cursors(5, 2),
            vec![notice("notice/1")],
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::AlreadyExists(_)), "{err}");
    let st = inbox_status(&store.get("Task", "t").known().unwrap().clone().unwrap());
    assert_eq!(st.subscriptions.cursors[0].after, 3, "the cursor stays");
    assert_eq!(st.inbox.len(), 1);
}

#[test]
fn a_relay_lands_the_cursor_and_its_entries_together_or_not_at_all() {
    use fleet_api::follow::{ChangeEntry, ForgeStatus};
    let dir = Dir::new("relay");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let relay = |key: &str, revision: u64| InboxEntry {
        from: "forge/cr-1".into(),
        about: Some(InboxAbout {
            uid: "c1".into(),
            revision,
            head: Some("abc".into()),
        }),
        ..entry(key)
    };
    let forge = |cursor: u64| {
        let mut f = ForgeStatus::default();
        f.changes
            .insert("cr-1".into(), ChangeEntry::joined("c1", cursor));
        serde_json::to_value(f).unwrap()
    };
    for by in [
        FieldManager::Apply,
        FieldManager::Worker,
        FieldManager::Cli,
        FieldManager::ChangeRequestController,
    ] {
        let err = store
            .record_relay(
                "t",
                forge(1),
                vec![relay("relay/1", 1)],
                t.metadata.resource_version,
                by.clone(),
                &lease,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{by:?}: {err}");
    }
    let mut mislabelled = relay("relay/1", 1);
    mislabelled.from = "cli/forge".into();
    assert!(matches!(
        store.record_relay(
            "t",
            forge(1),
            vec![mislabelled],
            t.metadata.resource_version,
            FieldManager::ForgeController,
            &lease
        ),
        Err(StoreError::Invalid(_))
    ));
    let stale = fleet_api::LeaseToken {
        token: lease.token.saturating_sub(1),
        ..lease.clone()
    };
    assert!(matches!(
        store.record_relay(
            "t",
            forge(1),
            vec![relay("relay/1", 1)],
            t.metadata.resource_version,
            FieldManager::ForgeController,
            &stale
        ),
        Err(StoreError::LeaseLost(_))
    ));
    let t = store
        .record_relay(
            "t",
            forge(1),
            vec![relay("relay/1", 1)],
            t.metadata.resource_version,
            FieldManager::ForgeController,
            &lease,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.forge.as_ref().unwrap().changes["cr-1"].cursor, 1);
    assert_eq!(st.inbox.len(), 1);

    let err = store
        .record_relay(
            "t",
            forge(2),
            vec![relay("relay/2", 2), relay("relay/1", 1)],
            t.metadata.resource_version,
            FieldManager::ForgeController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::AlreadyExists(_)), "{err}");
    let st = inbox_status(&store.get("Task", "t").known().unwrap().clone().unwrap());
    assert_eq!(st.forge.as_ref().unwrap().changes["cr-1"].cursor, 1);
    assert_eq!(st.inbox.len(), 1);
    assert!(matches!(
        store.record_relay(
            "t",
            forge(2),
            vec![relay("relay/2", 2)],
            t.metadata.resource_version - 1,
            FieldManager::ForgeController,
            &lease
        ),
        Err(StoreError::Conflict { .. })
    ));
    let t = store
        .record_relay(
            "t",
            forge(2),
            Vec::new(),
            t.metadata.resource_version,
            FieldManager::ForgeController,
            &lease,
        )
        .unwrap();
    assert_eq!(inbox_status(&t).forge.unwrap().changes["cr-1"].cursor, 2);

    let mut other = t.status.clone();
    other["forge"]["changes"]["cr-1"]["cursor"] = json!(9);
    for (by, lease) in [
        (FieldManager::TaskController, Some(&lease)),
        (FieldManager::Worker, None),
    ] {
        let err = store
            .update_status(
                "Task",
                "t",
                other.clone(),
                t.metadata.resource_version,
                by.clone(),
                lease,
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains("status.forge")),
            "{by:?}: {err}"
        );
    }
    let mut declared = t.status.clone();
    declared["declared"] = json!([{"kind": "ChangeRequest", "url": "u", "name": "cr-1"}]);
    let err = store
        .update_status(
            "Task",
            "t",
            declared.clone(),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("status.declared")),
        "{err}"
    );
    let t = store
        .update_status(
            "Task",
            "t",
            declared,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap();
    let mut bad = t.status.clone();
    bad["declared"] = json!([{"url": "no kind"}]);
    let err = store
        .update_status(
            "Task",
            "t",
            bad,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Invalid(ref m) if m.contains("kind")),
        "{err}"
    );
    let t = store
        .append_inbox(
            "t",
            relay("relay/3", 3),
            t.metadata.resource_version,
            FieldManager::ForgeController,
            Some(&lease),
        )
        .unwrap();
    assert_eq!(inbox_status(&t).inbox.len(), 2);
    assert!(matches!(
        store.append_inbox(
            "t",
            relay("relay/4", 4),
            t.metadata.resource_version,
            FieldManager::ForgeController,
            None
        ),
        Err(StoreError::LeaseLost(_))
    ));
}

fn plugin_registration() -> fleet_api::plugin::Registration {
    serde_json::from_value(json!({"manifest":{"name":"issues","protocol":1,"kinds":[{"kind":"Issue","pollMs":1000,"finalizer":true,"immutableSpec":true,"spec":{"type":"object","required":["number"],"properties":{"number":{"type":"integer"}},"additionalProperties":false},"status":{"type":"object","properties":{"phase":{"type":"string"}},"additionalProperties":false}}]},"config":{"program":"fixture","cwd":"fixture"}})).unwrap()
}
fn plugin_object() -> Object {
    serde_json::from_value(json!({"apiVersion":"fleet/v1alpha1","kind":"Issue","metadata":{"name":"one"},"spec":{"number":1}})).unwrap()
}
#[test]
fn plugin_status_and_verbs_are_fenced_and_never_write_worker_results() {
    use fleet_api::plugin::{CREATOR, Mutation, Patch};
    let dir = Dir::new("plugin-rights");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone())
        .unwrap()
        .with_plugins(&[plugin_registration()])
        .unwrap();
    let obj = store.create(plugin_object(), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("test", 100).unwrap();
    let writer = fleet_api::plugin::writer_for_store("issues");
    assert!(matches!(
        store.update_status(
            "Issue",
            "one",
            json!({"phase":"Ready"}),
            obj.metadata.resource_version,
            writer.clone(),
            None
        ),
        Err(StoreError::LeaseLost(_))
    ));
    assert!(
        store
            .update_status(
                "Issue",
                "one",
                json!({"phase":1}),
                obj.metadata.resource_version,
                writer.clone(),
                Some(&lease)
            )
            .is_err()
    );
    let updated = store
        .update_status(
            "Issue",
            "one",
            json!({"phase":"Ready","host":{}}),
            obj.metadata.resource_version,
            writer.clone(),
            Some(&lease),
        )
        .unwrap();
    assert!(
        store
            .update_spec(
                "Issue",
                "one",
                json!({"number":2}),
                None,
                updated.metadata.resource_version,
                FieldManager::Apply
            )
            .is_err()
    );
    store
        .plugin_mutate(Mutation::Create(task("child")), writer.clone(), &lease)
        .unwrap();
    let child = known(store.get("Task", "child")).unwrap();
    assert_eq!(child.metadata.labels[CREATOR], "issues");
    let bad = Patch {
        kind: "Task".into(),
        name: "child".into(),
        uid: child.metadata.uid.clone(),
        spec: json!({"brief":"overwrite"}),
    };
    assert!(
        store
            .plugin_mutate(Mutation::Patch(bad), writer.clone(), &lease)
            .is_err()
    );
    let stale = Patch {
        kind: "Task".into(),
        name: "child".into(),
        uid: "replaced".into(),
        spec: json!({"dispatch":true}),
    };
    assert!(
        store
            .plugin_mutate(Mutation::Patch(stale), writer.clone(), &lease)
            .is_err()
    );
    assert!(
        store
            .update_status(
                "Task",
                "child",
                json!({"result":{"outcome":"shipped","summary":"forged"}}),
                child.metadata.resource_version,
                writer.clone(),
                Some(&lease)
            )
            .is_err()
    );
    clock.advance(101);
    assert!(matches!(
        store.plugin_mutate(Mutation::Create(task("expired")), writer, &lease),
        Err(StoreError::LeaseLost(_))
    ));
    assert!(known(store.get("Task", "expired")).is_none());
}

fn conversation(name: &str) -> Object {
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Conversation",
        "metadata": {"name": name},
        "spec": {"account": "fake-main", "address": "fake:C0123ABCD:1730000000000", "route": "eng"}
    }))
    .unwrap()
}

fn listener(name: &str) -> Object {
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Listener",
        "metadata": {"name": name},
        "spec": {"account": "fake-main"}
    }))
    .unwrap()
}

fn delivery(id: &str, message: &str) -> fleet_api::gateway::Delivery {
    serde_json::from_value(json!({
        "id": id, "verified": "connection", "receivedAt": 7,
        "event": {"type": "message", "conversation": {"platform": "fake", "chat": "C0123ABCD", "thread": "1730000000000"},
                  "id": message, "author": {"id": "U0123ABCD", "name": "Alex", "kind": "person"},
                  "at": 1_730_000_300_000u64, "text": "hi"}
    }))
    .unwrap()
}

fn listener_of(account: &str) -> FieldManager {
    FieldManager::Listener(account.into())
}

#[test]
fn a_conversation_is_created_by_apply_or_its_accounts_listener_and_its_spool_has_no_owner() {
    use fleet_api::conversation::{ConversationStatus, RECEIVED_CAP, Spooled};
    let dir = Dir::new("conversation");
    let store = FileStore::open(&dir.0).unwrap();
    assert!(store.served_kinds().iter().any(|k| k == "Conversation"));
    assert!(store.served_kinds().iter().any(|k| k == "Listener"));
    for by in [
        FieldManager::Worker,
        FieldManager::Cli,
        FieldManager::ConversationController,
        FieldManager::ListenerController,
    ] {
        assert!(
            matches!(
                store.create(conversation("conv-1"), by.clone()),
                Err(StoreError::Forbidden(_))
            ),
            "{by:?} creates nothing"
        );
    }
    assert!(matches!(
        store.create(task("t"), listener_of("fake-main")),
        Err(StoreError::Forbidden(_))
    ));
    let c = store
        .create(conversation("conv-1"), listener_of("fake-main"))
        .unwrap();
    assert!(c.metadata.finalizers.is_empty(), "no finalizer");
    let rv = c.metadata.resource_version;
    let lease = store.acquire_lease("m", 60_000).unwrap();

    assert!(matches!(
        store.receive_event("conv-1", delivery("Ev1", "m1"), rv, listener_of("other")),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        store.receive_event("conv-1", delivery("Ev1", "m1"), rv, FieldManager::Apply),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        store.receive_event(
            "conv-1",
            delivery("Ev1", "m1"),
            rv + 1,
            listener_of("fake-main")
        ),
        Err(StoreError::Conflict { .. })
    ));
    let (c, outcome) = store
        .receive_event(
            "conv-1",
            delivery("Ev1", "m1"),
            rv,
            listener_of("fake-main"),
        )
        .unwrap();
    assert_eq!(outcome, Spooled::Written);
    let st: ConversationStatus = serde_json::from_value(c.status.clone()).unwrap();
    assert_eq!(st.received.len(), 1);
    assert_eq!(st.revision, 0, "the verb numbers nothing");
    let (same, outcome) = store
        .receive_event(
            "conv-1",
            delivery("Ev1", "m1"),
            c.metadata.resource_version,
            listener_of("fake-main"),
        )
        .unwrap();
    assert_eq!(outcome, Spooled::Duplicate);
    assert_eq!(same.metadata.resource_version, c.metadata.resource_version);
    let mut rv = c.metadata.resource_version;
    for i in 2..=RECEIVED_CAP {
        let (c, _) = store
            .receive_event(
                "conv-1",
                delivery(&format!("Ev{i}"), &format!("m{i}")),
                rv,
                listener_of("fake-main"),
            )
            .unwrap();
        rv = c.metadata.resource_version;
    }
    let err = store
        .receive_event(
            "conv-1",
            delivery("Ev-over", "m-over"),
            rv,
            listener_of("fake-main"),
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("holds 100 unread events")),
        "{err}"
    );

    let current = known(store.get("Conversation", "conv-1")).unwrap();
    let mut drained = current.status.clone();
    drained["received"] = json!([]);
    drained["revision"] = json!(1);
    for (by, lease_arg) in [
        (FieldManager::ConversationController, Some(&lease)),
        (listener_of("fake-main"), None),
        (FieldManager::Apply, None),
    ] {
        let err = store
            .update_status(
                "Conversation",
                "conv-1",
                drained.clone(),
                current.metadata.resource_version,
                by.clone(),
                lease_arg,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{by:?}: {err}");
    }
    for by in [
        FieldManager::Apply,
        FieldManager::ChangeRequestController,
        FieldManager::ListenerController,
        listener_of("fake-main"),
    ] {
        assert!(matches!(
            store.record_received(
                "conv-1",
                drained.clone(),
                current.metadata.resource_version,
                by.clone(),
                &lease
            ),
            Err(StoreError::Forbidden(_))
        ));
    }
    let stale = fleet_api::LeaseToken {
        token: lease.token.saturating_sub(1),
        ..lease.clone()
    };
    assert!(matches!(
        store.record_received(
            "conv-1",
            drained.clone(),
            current.metadata.resource_version,
            FieldManager::ConversationController,
            &stale
        ),
        Err(StoreError::LeaseLost(_))
    ));
    let mut grown = current.status.clone();
    grown["received"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::to_value(delivery("Ev-new", "m-new")).unwrap());
    assert!(matches!(
        store.record_received(
            "conv-1",
            grown,
            current.metadata.resource_version,
            FieldManager::ConversationController,
            &lease
        ),
        Err(StoreError::Forbidden(_))
    ));
    let mut altered = current.status.clone();
    altered["received"][0]["receivedAt"] = json!(99);
    assert!(matches!(
        store.record_received(
            "conv-1",
            altered,
            current.metadata.resource_version,
            FieldManager::ConversationController,
            &lease
        ),
        Err(StoreError::Forbidden(_))
    ));
    let mut half = current.status.clone();
    half["received"].as_array_mut().unwrap().drain(..50);
    half["revision"] = json!(1);
    let c = store
        .record_received(
            "conv-1",
            half,
            current.metadata.resource_version,
            FieldManager::ConversationController,
            &lease,
        )
        .unwrap();
    let st: ConversationStatus = serde_json::from_value(c.status.clone()).unwrap();
    assert_eq!(st.received.len(), 50);
    assert_eq!(st.revision, 1);
    let c = store
        .record_received(
            "conv-1",
            drained.clone(),
            c.metadata.resource_version,
            FieldManager::ConversationController,
            &lease,
        )
        .unwrap();
    let st: ConversationStatus = serde_json::from_value(c.status.clone()).unwrap();
    assert!(st.received.is_empty());
    let again = store
        .record_received(
            "conv-1",
            c.status.clone(),
            c.metadata.resource_version,
            FieldManager::ConversationController,
            &lease,
        )
        .unwrap();
    assert_eq!(again.metadata.resource_version, c.metadata.resource_version);
    assert!(matches!(
        store.update_spec(
            "Conversation",
            "conv-1",
            json!({"account": "fake-main", "address": "fake:C0123ABCD:2", "route": "eng"}),
            None,
            c.metadata.resource_version,
            FieldManager::Apply
        ),
        Err(StoreError::Invalid(_))
    ));
    assert_eq!(
        store
            .delete("Conversation", "conv-1", FieldManager::Apply)
            .unwrap(),
        DeleteOutcome::Removed,
        "no finalizer: the record goes at once"
    );
    assert!(matches!(
        store.receive_event("conv-1", delivery("Ev9", "m9"), 1, listener_of("fake-main")),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_conversations_controller_deletes_its_own_fenced_and_a_bad_status_is_refused() {
    let dir = Dir::new("conversation-delete");
    let store = FileStore::open(&dir.0).unwrap();
    let c = store
        .create(conversation("conv-2"), FieldManager::Apply)
        .unwrap();
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let (uid, rv) = (c.metadata.uid.clone(), c.metadata.resource_version);
    assert!(matches!(
        store.record_received(
            "conv-2",
            json!({"phase": "Sideways"}),
            rv,
            FieldManager::ConversationController,
            &lease
        ),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        store.update_status(
            "Conversation",
            "conv-2",
            json!({"phase": "Untied", "revision": 0, "droppedBefore": 0}),
            rv,
            FieldManager::ConversationController,
            None
        ),
        Err(StoreError::LeaseLost(_))
    ));
    for by in [
        FieldManager::Apply,
        FieldManager::ListenerController,
        listener_of("fake-main"),
    ] {
        assert!(matches!(
            store.delete_fenced("Conversation", "conv-2", &uid, rv, by, &lease),
            Err(StoreError::Forbidden(_))
        ));
    }
    assert!(matches!(
        store.delete_fenced(
            "Conversation",
            "conv-2",
            "another-uid",
            rv,
            FieldManager::ConversationController,
            &lease
        ),
        Err(StoreError::Conflict { .. })
    ));
    assert_eq!(
        store
            .delete_fenced(
                "Conversation",
                "conv-2",
                &uid,
                rv,
                FieldManager::ConversationController,
                &lease
            )
            .unwrap(),
        DeleteOutcome::Removed
    );
}

#[test]
fn a_listeners_beats_and_refusals_move_only_through_the_verbs_mutations() {
    use fleet_api::listener::{Beat, BeatState, INSTANCE_CAP, ListenerStatus};
    let dir = Dir::new("listener");
    let store = FileStore::open(&dir.0).unwrap();
    let l = store
        .create(listener("listener-fake-main"), listener_of("fake-main"))
        .unwrap();
    let rv = l.metadata.resource_version;
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let beat = |at: u64| Beat {
        state: BeatState::Connected,
        digest: "sha256:x".into(),
        at,
        sent_at: at,
        last_delivery_at: None,
    };
    for by in [
        FieldManager::Apply,
        FieldManager::ListenerController,
        listener_of("other"),
    ] {
        assert!(
            matches!(
                store.record_beat("listener-fake-main", "a1", beat(1), rv, by.clone()),
                Err(StoreError::Forbidden(_))
            ),
            "{by:?}"
        );
        assert!(matches!(
            store.record_refusal("listener-fake-main", "SpoolFull", false, 1, rv, by),
            Err(StoreError::Forbidden(_))
        ));
    }
    assert!(matches!(
        store.record_beat(
            "listener-fake-main",
            " ",
            beat(1),
            rv,
            listener_of("fake-main")
        ),
        Err(StoreError::Invalid(_))
    ));
    let l = store
        .record_beat(
            "listener-fake-main",
            "a1",
            beat(1),
            rv,
            listener_of("fake-main"),
        )
        .unwrap();
    assert!(matches!(
        store.record_beat(
            "listener-fake-main",
            "a1",
            beat(2),
            rv,
            listener_of("fake-main")
        ),
        Err(StoreError::Conflict { .. })
    ));
    let l = store
        .record_refusal(
            "listener-fake-main",
            "WrongVerified",
            true,
            5,
            l.metadata.resource_version,
            listener_of("fake-main"),
        )
        .unwrap();
    let st: ListenerStatus = serde_json::from_value(l.status.clone()).unwrap();
    assert_eq!(st.beats["a1"].at, 1);
    assert_eq!(st.refused.as_ref().unwrap().counts["WrongVerified"], 1);
    assert_eq!(st.refused.as_ref().unwrap().last_fault_at, Some(5));
    assert_eq!(st.beat_revision, 2);
    assert_eq!(st.seen, 0, "the controller's fields are untouched");
    let mut rv = l.metadata.resource_version;
    for i in 2..=INSTANCE_CAP + 1 {
        let l = store
            .record_beat(
                "listener-fake-main",
                &format!("a{i}"),
                beat(i as u64),
                rv,
                listener_of("fake-main"),
            )
            .unwrap();
        rv = l.metadata.resource_version;
    }
    let current = known(store.get("Listener", "listener-fake-main")).unwrap();
    let st: ListenerStatus = serde_json::from_value(current.status.clone()).unwrap();
    assert_eq!(st.beats.len(), INSTANCE_CAP);
    assert!(
        !st.beats.contains_key("a1"),
        "the oldest instance was evicted"
    );

    let mut judged = current.status.clone();
    judged["seen"] = json!(st.beat_revision);
    judged["conditions"] = json!([{"type": "Accepted", "status": "True", "reason": "Loaded",
                                   "lastTransitionTime": 9, "observedGeneration": 1}]);
    assert!(matches!(
        store.update_status(
            "Listener",
            "listener-fake-main",
            judged.clone(),
            current.metadata.resource_version,
            FieldManager::ListenerController,
            None
        ),
        Err(StoreError::LeaseLost(_))
    ));
    for by in [
        FieldManager::Apply,
        FieldManager::ConversationController,
        listener_of("fake-main"),
    ] {
        assert!(matches!(
            store.update_status(
                "Listener",
                "listener-fake-main",
                judged.clone(),
                current.metadata.resource_version,
                by,
                Some(&lease)
            ),
            Err(StoreError::Forbidden(_))
        ));
    }
    let l = store
        .update_status(
            "Listener",
            "listener-fake-main",
            judged,
            current.metadata.resource_version,
            FieldManager::ListenerController,
            Some(&lease),
        )
        .unwrap();
    for field in ["beats", "refused", "beatRevision"] {
        let mut touched = l.status.clone();
        touched[field] = match field {
            "beats" => json!({}),
            "refused" => Value::Null,
            _ => json!(99),
        };
        if touched[field].is_null() {
            touched.as_object_mut().unwrap().remove(field);
        }
        let err = store
            .update_status(
                "Listener",
                "listener-fake-main",
                touched,
                l.metadata.resource_version,
                FieldManager::ListenerController,
                Some(&lease),
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains(field)),
            "{field}: {err}"
        );
    }
    assert!(matches!(
        store.update_spec(
            "Listener",
            "listener-fake-main",
            json!({"account": "other"}),
            None,
            l.metadata.resource_version,
            FieldManager::Apply
        ),
        Err(StoreError::Invalid(_))
    ));
    assert_eq!(
        store
            .delete_fenced(
                "Listener",
                "listener-fake-main",
                &l.metadata.uid,
                l.metadata.resource_version,
                FieldManager::ListenerController,
                &lease
            )
            .unwrap(),
        DeleteOutcome::Removed
    );
}

#[test]
fn the_gateway_kinds_are_reserved_against_plugin_manifests_and_validated_on_write() {
    use fleet_api::plugin::{Manifest, validate_manifest};
    for kind in ["Conversation", "conversations", "LISTENER", "Listeners"] {
        let manifest: Manifest = serde_json::from_value(json!({
            "protocol": 1, "name": "chat", "kinds": [{"kind": kind, "pollMs": 1000, "spec": {"type": "object"}, "status": null}]
        }))
        .unwrap();
        assert!(validate_manifest(&manifest, "chat").is_err(), "{kind}");
    }
    let dir = Dir::new("gateway-validate");
    let store = FileStore::open(&dir.0).unwrap();
    for (what, spec) in [
        (
            "no route",
            json!({"account": "fake-main", "address": "fake:C1"}),
        ),
        (
            "bad address",
            json!({"account": "fake-main", "address": "fake", "route": "eng"}),
        ),
        (
            "bad account name",
            json!({"account": "Fake Main", "address": "fake:C1", "route": "eng"}),
        ),
        (
            "zero poll",
            json!({"account": "fake-main", "address": "fake:C1", "route": "eng", "pollMs": 0}),
        ),
        (
            "unknown field",
            json!({"account": "fake-main", "address": "fake:C1", "route": "eng", "retainMs": 1}),
        ),
    ] {
        let mut c = conversation("conv-x");
        c.spec = spec;
        assert!(
            matches!(
                store.create(c, FieldManager::Apply),
                Err(StoreError::Invalid(_))
            ),
            "{what}"
        );
    }
    let mut l = listener("listener-x");
    l.spec = json!({"account": "Not A Name"});
    assert!(matches!(
        store.create(l, FieldManager::Apply),
        Err(StoreError::Invalid(_))
    ));
    let mut owned = conversation("conv-y");
    owned.metadata.owner_references = vec![OwnerReference {
        kind: "Task".into(),
        name: "t".into(),
        uid: "u".into(),
        controller: true,
    }];
    assert!(matches!(
        store.create(owned, FieldManager::Apply),
        Err(StoreError::Invalid(_))
    ));
    let c = store
        .create(conversation("conv-z"), FieldManager::Apply)
        .unwrap();
    let path = dir
        .0
        .join("objects")
        .join("Conversation")
        .join("conv-z.json");
    let mut raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    raw["status"] = json!({"phase": "Untied", "messages": "none"});
    fs::write(&path, raw.to_string()).unwrap();
    assert!(store.get("Conversation", "conv-z").is_unknown());
    assert!(matches!(
        store.receive_event(
            "conv-z",
            delivery("Ev1", "m1"),
            c.metadata.resource_version,
            listener_of("fake-main")
        ),
        Err(StoreError::Unknown(_))
    ));
}

#[test]
fn a_conversation_task_is_created_fenced_by_its_controller_and_its_labels_are_fixed() {
    use fleet_api::conversation::{CONVERSATION_LABEL, CONVERSATION_UID_LABEL};
    let dir = Dir::new("conversation-task");
    let store = FileStore::open(&dir.0).unwrap();
    let mut labelled = task("conv-1");
    labelled
        .metadata
        .labels
        .insert(CONVERSATION_LABEL.into(), "conv".into());
    labelled
        .metadata
        .labels
        .insert(CONVERSATION_UID_LABEL.into(), "c7".into());
    let by = FieldManager::ConversationController;
    assert!(matches!(
        store.create(labelled.clone(), by.clone()),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        store.create(labelled.clone(), FieldManager::Apply),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        store.create(labelled.clone(), listener_of("fake-main")),
        Err(StoreError::Forbidden(_))
    ));
    let lease = store.acquire_lease("m", 60_000).unwrap();
    for other in [
        FieldManager::TaskController,
        FieldManager::ForgeController,
        FieldManager::ListenerController,
    ] {
        assert!(
            matches!(
                store.create_fenced(labelled.clone(), other.clone(), &lease),
                Err(StoreError::Forbidden(_))
            ),
            "{other:?}"
        );
    }
    assert!(
        store
            .create_fenced(task("not-a-conversation-kind"), by.clone(), &lease)
            .is_ok()
    );
    let stale = fleet_api::LeaseToken {
        holder: "m".into(),
        token: lease.token + 1,
        expires_at: lease.expires_at,
    };
    assert!(matches!(
        store.create_fenced(labelled.clone(), by.clone(), &stale),
        Err(StoreError::LeaseLost(_))
    ));
    let created = store
        .create_fenced(labelled.clone(), by.clone(), &lease)
        .unwrap();
    assert_eq!(created.metadata.labels, labelled.metadata.labels);
    assert_eq!(
        created.metadata.finalizers,
        vec!["fleet.dev/release".to_string()]
    );
    assert!(matches!(
        store.create_fenced(labelled.clone(), by.clone(), &lease),
        Err(StoreError::AlreadyExists(_))
    ));
    let rv = created.metadata.resource_version;
    let mut changed = labelled.metadata.labels.clone();
    changed.insert(CONVERSATION_UID_LABEL.into(), "c8".into());
    assert!(matches!(
        store.update_spec(
            "Task",
            "conv-1",
            created.spec.clone(),
            Some(changed),
            rv,
            FieldManager::Apply
        ),
        Err(StoreError::Forbidden(_))
    ));
    let mut dropped = labelled.metadata.labels.clone();
    dropped.remove(CONVERSATION_LABEL);
    assert!(matches!(
        store.update_spec(
            "Task",
            "conv-1",
            created.spec.clone(),
            Some(dropped),
            rv,
            FieldManager::Apply
        ),
        Err(StoreError::Forbidden(_))
    ));
    let mut same = labelled.metadata.labels.clone();
    same.insert("topic".into(), "x".into());
    let kept = store
        .update_spec(
            "Task",
            "conv-1",
            created.spec.clone(),
            Some(same.clone()),
            rv,
            FieldManager::Apply,
        )
        .unwrap();
    assert_eq!(kept.metadata.labels, same);
    let mut plain = task("plain");
    plain.metadata.labels.insert("topic".into(), "x".into());
    let plain = store.create(plain, FieldManager::Apply).unwrap();
    let mut adding = plain.metadata.labels.clone();
    adding.insert(CONVERSATION_LABEL.into(), "conv".into());
    assert!(matches!(
        store.update_spec(
            "Task",
            "plain",
            plain.spec.clone(),
            Some(adding),
            plain.metadata.resource_version,
            FieldManager::Apply
        ),
        Err(StoreError::Forbidden(_))
    ));
}

fn with_questions(store: &FileStore, name: &str, lease: &fleet_api::LeaseToken) -> Object {
    let t = store.create(task(name), FieldManager::Apply).unwrap();
    let t = store
        .update_status(
            "Task",
            name,
            status("Briefed"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(lease),
        )
        .unwrap();
    let mut declared = t.status.clone();
    declared["declared"] = json!([
        {"kind": "Question", "id": "q1", "text": "Which export?"},
        {"kind": "Question", "id": "q2", "text": "Restart it?"},
        {"kind": "Comment", "id": "c1", "text": "Looking."},
    ]);
    store
        .update_status(
            "Task",
            name,
            declared,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap()
}

fn with_artifact(store: &FileStore, name: &str, lease: &fleet_api::LeaseToken) -> Object {
    let t = with_questions(store, name, lease);
    let mut declared = t.status.clone();
    declared["declared"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind": "Artifact", "id": "design", "title": "Design", "revision": 1}));
    store
        .update_status(
            "Task",
            name,
            declared,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap()
}

fn thread_note(key: &str, id: &str, artifact: &str) -> InboxEntry {
    InboxEntry {
        thread: Some(fleet_api::artifact::ThreadNote {
            id: id.into(),
            artifact: artifact.into(),
            revision: 1,
            anchor: None,
            text: format!("message {key}"),
        }),
        ..entry(key)
    }
}

#[test]
fn an_append_records_its_thread_the_store_settles_it_and_no_status_write_changes_it() {
    use fleet_api::artifact::ThreadState;
    let dir = Dir::new("threads");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = with_artifact(&store, "t", &lease);
    for bad in [
        thread_note("k1", "t-1", "plan"),
        thread_note("k1", "t-2", "design"),
    ] {
        let err = store
            .append_inbox(
                "t",
                bad,
                t.metadata.resource_version,
                FieldManager::Cli,
                None,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err}");
    }
    let t = store
        .append_inbox(
            "t",
            thread_note("k1", "t-1", "design"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.inbox.len(), 1);
    assert_eq!(st.threads["t-1"].state, ThreadState::Open);
    assert_eq!(st.threads["t-1"].messages[0].key, "k1");
    assert_eq!(st.threads["t-1"].messages[0].declared, 4);
    let err = store
        .append_inbox(
            "t",
            thread_note("k2", "t-1", "plan"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)), "{err}");

    let mut cleared = t.status.clone();
    cleared["threads"] = json!({});
    let mut forged = t.status.clone();
    forged["threads"]["t-1"]["state"] = json!("resolved");
    for status in [cleared, forged] {
        for (by, lease) in [
            (FieldManager::TaskController, Some(&lease)),
            (FieldManager::Worker, None),
        ] {
            let err = store
                .update_status(
                    "Task",
                    "t",
                    status.clone(),
                    t.metadata.resource_version,
                    by.clone(),
                    lease,
                )
                .unwrap_err();
            assert!(
                matches!(err, StoreError::Forbidden(ref m) if m.contains("status.threads")),
                "{by:?}: {err}"
            );
        }
    }

    let mut replied = t.status.clone();
    replied["declared"]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind": "Comment", "id": "re-1", "thread": "t-1", "text": "Because."}));
    let t = store
        .update_status(
            "Task",
            "t",
            replied,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap();
    assert_eq!(inbox_status(&t).threads["t-1"].state, ThreadState::Replied);
}

#[test]
fn a_dropped_thread_message_leaves_its_thread_and_a_retried_one_follows_its_new_key() {
    use fleet_api::artifact::ThreadState;
    let dir = Dir::new("thread-resolve");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = with_artifact(&store, "t", &lease);
    let t = store
        .append_inbox(
            "t",
            thread_note("k1", "t-1", "design"),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    let give_up = |t: &Object, key: &str| {
        let mut st = inbox_status(t);
        st.delivery_attempts.insert(
            key.into(),
            fleet_api::inbox::DeliveryAttempt {
                sends: 1,
                failed: true,
                ..Default::default()
            },
        );
        store
            .update_status(
                "Task",
                "t",
                serde_json::to_value(&st).unwrap(),
                t.metadata.resource_version,
                FieldManager::TaskController,
                Some(&lease),
            )
            .unwrap()
    };
    let t = give_up(&t, "k1");
    let retry = fleet_api::inbox::Retry {
        key: "k1-copy".into(),
        queued_at: 2,
    };
    let t = store
        .resolve_inbox(
            "t",
            "k1",
            Some(retry),
            t.metadata.resource_version,
            FieldManager::Cli,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.threads["t-1"].messages[0].key, "k1-copy");
    assert_eq!(st.threads["t-1"].state, ThreadState::Open);

    let t = give_up(&t, "k1-copy");
    let t = store
        .resolve_inbox(
            "t",
            "k1-copy",
            None,
            t.metadata.resource_version,
            FieldManager::Cli,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert!(st.threads["t-1"].messages.is_empty(), "{:#?}", st.threads);
    assert_eq!(
        st.threads["t-1"].state,
        ThreadState::Resolved,
        "the worker owes no reply to a message it never got"
    );
}

#[test]
fn an_append_records_its_answers_first_wins_and_refuses_an_undeclared_question() {
    let dir = Dir::new("answers");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = with_questions(&store, "t", &lease);
    let answering = |key: &str, ids: &[&str]| InboxEntry {
        answers: ids.iter().map(|s| s.to_string()).collect(),
        ..entry(key)
    };
    for bad in ["q9", "c1", ""] {
        let err = store
            .append_inbox(
                "t",
                answering("k1", &[bad]),
                t.metadata.resource_version,
                FieldManager::Cli,
                None,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{bad:?}: {err}");
        assert!(
            inbox_status(&known(store.get("Task", "t")).unwrap())
                .inbox
                .is_empty()
        );
    }
    let t = store
        .append_inbox(
            "t",
            answering("k1", &["q1"]),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.inbox.len(), 1);
    assert_eq!(st.inbox[0].answers, vec!["q1".to_string()]);
    let first = st.answered["q1"].clone();
    assert_eq!(
        (first.key.as_str(), first.from.as_str(), first.at),
        ("k1", "cli/tester", 1)
    );
    assert!(!st.answered.contains_key("q2"));
    let t = store
        .append_inbox(
            "t",
            answering("k2", &["q1", "q2"]),
            t.metadata.resource_version,
            FieldManager::Cli,
            None,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.inbox.len(), 2);
    assert_eq!(st.answered["q1"], first);
    assert_eq!(st.answered["q2"].key, "k2");
    let mut cleared = t.status.clone();
    cleared["answered"] = json!({});
    for (by, lease) in [
        (FieldManager::TaskController, Some(&lease)),
        (FieldManager::Worker, None),
    ] {
        let err = store
            .update_status(
                "Task",
                "t",
                cleared.clone(),
                t.metadata.resource_version,
                by.clone(),
                lease,
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains("status.answered")),
            "{by:?}: {err}"
        );
    }
    let t = store
        .record_delivery(
            "t",
            t.status.clone(),
            receipt("k1"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap();
    assert_eq!(inbox_status(&t).answered["q1"], first);
}

#[test]
fn the_gateway_relay_lands_its_status_its_entries_and_their_answers_together_or_not_at_all() {
    use fleet_api::talk::{ConversationTie, GatewayStatus, TieState};
    let dir = Dir::new("gateway-relay");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = with_questions(&store, "t", &lease);
    let gateway = |cursor: u64| {
        serde_json::to_value(GatewayStatus {
            conversation: Some(ConversationTie {
                name: "conv-1".into(),
                uid: "c1".into(),
                state: TieState::Tied,
            }),
            cursor,
            seen: cursor,
            ..GatewayStatus::default()
        })
        .unwrap()
    };
    let relay = |key: &str, revision: u64, ids: &[&str]| InboxEntry {
        from: "gateway/conv-1".into(),
        about: Some(InboxAbout {
            uid: "c1".into(),
            revision,
            head: None,
        }),
        answers: ids.iter().map(|s| s.to_string()).collect(),
        ..entry(key)
    };
    for by in [
        FieldManager::Apply,
        FieldManager::Cli,
        FieldManager::ConversationController,
    ] {
        let err = store
            .record_relay(
                "t",
                gateway(1),
                vec![relay("gw/1", 1, &[])],
                t.metadata.resource_version,
                by.clone(),
                &lease,
            )
            .unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{by:?}: {err}");
    }
    let mut mislabelled = relay("gw/1", 1, &[]);
    mislabelled.from = "forge/conv-1".into();
    assert!(matches!(
        store.record_relay(
            "t",
            gateway(1),
            vec![mislabelled],
            t.metadata.resource_version,
            FieldManager::GatewayController,
            &lease
        ),
        Err(StoreError::Invalid(_))
    ));
    let err = store
        .record_relay(
            "t",
            gateway(1),
            vec![relay("gw/1", 1, &["q9"])],
            t.metadata.resource_version,
            FieldManager::GatewayController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)), "{err}");
    let st = inbox_status(&known(store.get("Task", "t")).unwrap());
    assert!(st.gateway.is_none() && st.inbox.is_empty());
    let t = store
        .record_relay(
            "t",
            gateway(1),
            vec![relay("gw/1", 1, &["q1"])],
            t.metadata.resource_version,
            FieldManager::GatewayController,
            &lease,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.gateway.as_ref().unwrap().cursor, 1);
    assert_eq!(st.inbox.len(), 1);
    assert_eq!(st.answered["q1"].from, "gateway/conv-1");
    assert!(
        st.forge.is_none(),
        "the Forge controller's field is untouched"
    );
    let err = store
        .record_relay(
            "t",
            gateway(2),
            vec![relay("gw/2", 2, &[]), relay("gw/1", 1, &[])],
            t.metadata.resource_version,
            FieldManager::GatewayController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::AlreadyExists(_)), "{err}");
    assert_eq!(
        inbox_status(&known(store.get("Task", "t")).unwrap())
            .gateway
            .unwrap()
            .cursor,
        1
    );
    let mut other = t.status.clone();
    other["gateway"]["cursor"] = json!(9);
    for (by, lease) in [
        (FieldManager::TaskController, Some(&lease)),
        (FieldManager::Worker, None),
    ] {
        let err = store
            .update_status(
                "Task",
                "t",
                other.clone(),
                t.metadata.resource_version,
                by.clone(),
                lease,
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains("status.gateway")),
            "{by:?}: {err}"
        );
    }
    let t = store
        .record_relay(
            "t",
            json!({"changes": {"cr-1": {"uid": "x", "cursor": 3}}}),
            Vec::new(),
            t.metadata.resource_version,
            FieldManager::ForgeController,
            &lease,
        )
        .unwrap();
    let st = inbox_status(&t);
    assert_eq!(st.forge.as_ref().unwrap().changes["cr-1"].cursor, 3);
    assert_eq!(st.gateway.as_ref().unwrap().cursor, 1);
    let t = store
        .record_relay(
            "t",
            serde_json::to_value(GatewayStatus::default()).unwrap(),
            Vec::new(),
            t.metadata.resource_version,
            FieldManager::GatewayController,
            &lease,
        )
        .unwrap();
    assert!(t.status.get("gateway").is_none(), "{:#}", t.status);
}

#[test]
fn a_plugins_append_records_its_answers_under_the_same_checks() {
    use fleet_api::plugin::{Append, Mutation};
    let dir = Dir::new("plugin-answers");
    let store = FileStore::open(&dir.0)
        .unwrap()
        .with_plugins(&[plugin_registration()])
        .unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let writer = fleet_api::plugin::writer_for_store("issues");
    store
        .plugin_mutate(Mutation::Create(task("own")), writer.clone(), &lease)
        .unwrap();
    let t = known(store.get("Task", "own")).unwrap();
    let t = store
        .update_status(
            "Task",
            "own",
            status("Briefed"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    let mut declared = t.status.clone();
    declared["declared"] = json!([{"kind": "Question", "id": "q1", "text": "?"}]);
    let t = store
        .update_status(
            "Task",
            "own",
            declared,
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap();
    let append = |key: &str, ids: &[&str]| {
        Mutation::Append(Append {
            task: "own".into(),
            uid: t.metadata.uid.clone(),
            key: key.into(),
            text: "the nightly one".into(),
            answers: ids.iter().map(|s| s.to_string()).collect(),
        })
    };
    assert!(matches!(
        store.plugin_mutate(append("a1", &["q9"]), writer.clone(), &lease),
        Err(StoreError::Invalid(_))
    ));
    assert_eq!(
        store
            .plugin_mutate(append("a1", &["q1"]), writer.clone(), &lease)
            .unwrap(),
        json!("applied")
    );
    let st = inbox_status(&known(store.get("Task", "own")).unwrap());
    assert_eq!(st.answered["q1"].from, "plugin/issues");
    assert_eq!(
        st.answered["q1"].key,
        format!("task/own/{}/plugin/issues/a1", t.metadata.uid)
    );
    assert_eq!(st.inbox[0].answers, vec!["q1".to_string()]);
}

fn labelled(name: &str, parent: &str, uid: &str) -> Object {
    let mut t = task(name);
    t.metadata
        .labels
        .insert("gateway.fleet.dev/parent".into(), parent.into());
    t.metadata
        .labels
        .insert("gateway.fleet.dev/parent-uid".into(), uid.into());
    t
}

#[test]
fn the_parent_labels_are_accepted_only_at_creation_from_a_writer_with_scope_over_the_parent() {
    use fleet_api::plugin::Mutation;
    let dir = Dir::new("parent-labels");
    let any: fleet_api::plugin::Registration = serde_json::from_value(json!({
        "manifest":{"name":"broad","protocol":1,"kinds":[{"kind":"Ticket","pollMs":1000,"spec":{"type":"object"},"status":null}]},
        "config":{"program":"fixture","cwd":"fixture","tasks":"any"}
    }))
    .unwrap();
    let store = FileStore::open(&dir.0)
        .unwrap()
        .with_plugins(&[plugin_registration(), any])
        .unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let p = store.create(task("p"), FieldManager::Apply).unwrap();
    let uid = p.metadata.uid.clone();
    let mut half = task("c");
    half.metadata
        .labels
        .insert("gateway.fleet.dev/parent".into(), "p".into());
    let err = store.create(half, FieldManager::Apply).unwrap_err();
    assert!(
        matches!(err, StoreError::Invalid(ref m) if m.contains("gateway.fleet.dev/parent-uid")),
        "{err}"
    );
    let err = store
        .create(labelled("c", "nobody", &uid), FieldManager::Apply)
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Invalid(ref m) if m.contains("does not exist")),
        "{err}"
    );
    let err = store
        .create(labelled("c", "p", "u0-wrong"), FieldManager::Apply)
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Invalid(ref m) if m.contains("uid")),
        "{err}"
    );
    let path = dir.0.join("objects").join("Task").join("p.json");
    let bytes = fs::read(&path).unwrap();
    fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    assert!(matches!(
        store.create(labelled("c", "p", &uid), FieldManager::Apply),
        Err(StoreError::Unknown(_))
    ));
    fs::write(&path, &bytes).unwrap();
    assert!(store.get("Task", "c").known().unwrap().is_none());
    let c = store
        .create(labelled("c", "p", &uid), FieldManager::Apply)
        .unwrap();
    let q = store.create(task("q"), FieldManager::Apply).unwrap();
    let mut moved = c.metadata.labels.clone();
    moved.insert("gateway.fleet.dev/parent".into(), "q".into());
    moved.insert(
        "gateway.fleet.dev/parent-uid".into(),
        q.metadata.uid.clone(),
    );
    for labels in [BTreeMap::new(), moved] {
        let err = store
            .update_spec(
                "Task",
                "c",
                c.spec.clone(),
                Some(labels),
                c.metadata.resource_version,
                FieldManager::Apply,
            )
            .unwrap_err();
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains("gateway.fleet.dev/parent")),
            "{err}"
        );
    }
    let mut more = c.metadata.labels.clone();
    more.insert("topic".into(), "x".into());
    let c = store
        .update_spec(
            "Task",
            "c",
            c.spec.clone(),
            Some(more),
            c.metadata.resource_version,
            FieldManager::Apply,
        )
        .unwrap();
    assert_eq!(c.metadata.labels["gateway.fleet.dev/parent"], "p");
    assert_eq!(c.metadata.labels["topic"], "x");
    let own = fleet_api::plugin::writer_for_store("issues");
    let err = store
        .plugin_mutate(
            Mutation::Create(labelled("pc", "p", &uid)),
            own.clone(),
            &lease,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("may not name Task/p as a parent")),
        "{err}"
    );
    assert!(store.get("Task", "pc").known().unwrap().is_none());
    store
        .plugin_mutate(Mutation::Create(task("own-parent")), own.clone(), &lease)
        .unwrap();
    let own_uid = known(store.get("Task", "own-parent")).unwrap().metadata.uid;
    assert_eq!(
        store
            .plugin_mutate(
                Mutation::Create(labelled("pc", "own-parent", &own_uid)),
                own,
                &lease
            )
            .unwrap(),
        json!("created")
    );
    let broad = fleet_api::plugin::writer_for_store("broad");
    assert_eq!(
        store
            .plugin_mutate(Mutation::Create(labelled("bc", "p", &uid)), broad, &lease)
            .unwrap(),
        json!("created")
    );
    assert_eq!(
        store.delete("Task", "p", FieldManager::Apply).unwrap(),
        DeleteOutcome::Marked
    );
    let err = store
        .create(labelled("d", "p", &uid), FieldManager::Apply)
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("being deleted")),
        "{err}"
    );
}

fn amendment(generation: u64) -> fleet_api::task::Amendment {
    fleet_api::task::Amendment {
        text: format!("amendment {generation}"),
        reason: None,
        outputs: Default::default(),
        from: "cli/tester".into(),
        at: 1,
        generation,
    }
}

fn amends(t: &Object, generation: u64) -> InboxEntry {
    InboxEntry {
        amends: Some(generation),
        notice: None,
        thread: None,
        ..entry(&fleet_api::inbox::amend_key(
            "t",
            &t.metadata.uid,
            generation,
        ))
    }
}

#[test]
fn an_amendment_lands_in_spec_and_inbox_together_and_only_through_amend() {
    let dir = Dir::new("amend");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let rv = t.metadata.resource_version;
    let mut born = task("u");
    born.spec["amendments"] = serde_json::to_value(vec![amendment(2)]).unwrap();
    assert!(matches!(
        store.create(born, FieldManager::Apply),
        Err(StoreError::Invalid(_))
    ));
    assert!(matches!(
        store.append_inbox("t", amends(&t, 2), rv, FieldManager::Cli, None),
        Err(StoreError::Forbidden(_))
    ));
    for by in [
        FieldManager::Apply,
        FieldManager::Worker,
        FieldManager::TaskController,
    ] {
        let err = store
            .amend_task("t", amendment(2), amends(&t, 2), rv, by.clone())
            .unwrap_err();
        assert!(matches!(err, StoreError::Forbidden(_)), "{by:?}: {err}");
    }
    for (a, e) in [(amendment(3), amends(&t, 2)), (amendment(2), amends(&t, 3))] {
        assert!(matches!(
            store.amend_task("t", a, e, rv, FieldManager::Cli),
            Err(StoreError::Invalid(_))
        ));
    }
    assert!(matches!(
        store.amend_task("t", amendment(2), amends(&t, 2), rv + 1, FieldManager::Cli),
        Err(StoreError::Conflict { .. })
    ));
    let done = store
        .amend_task("t", amendment(2), amends(&t, 2), rv, FieldManager::Cli)
        .unwrap();
    assert_eq!(done.metadata.generation, 2);
    assert_eq!(done.spec["amendments"][0]["text"], "amendment 2");
    assert!(
        done.spec.get("host").is_none(),
        "the spec is never re-encoded"
    );
    assert_eq!(inbox_status(&done).inbox[0].amends, Some(2));
    let mut dropped = done.spec.clone();
    dropped.as_object_mut().unwrap().remove("amendments");
    assert!(matches!(
        store.update_spec(
            "Task",
            "t",
            dropped,
            None,
            done.metadata.resource_version,
            FieldManager::Apply
        ),
        Err(StoreError::Invalid(_))
    ));
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let stalled = store
        .update_status(
            "Task",
            "t",
            json!({"phase": "Stalled", "observedGeneration": 2, "inbox": done.status["inbox"]}),
            done.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    assert!(matches!(
        store.amend_task(
            "t",
            amendment(3),
            amends(&t, 3),
            stalled.metadata.resource_version,
            FieldManager::Cli
        ),
        Err(StoreError::Forbidden(_))
    ));
}

#[test]
fn the_gateway_controller_creates_an_opened_threads_conversation_and_spools_only_fleets_post() {
    let dir = Dir::new("gateway-opened");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let by = FieldManager::GatewayController;
    assert!(
        matches!(
            store.create(conversation("conv-1"), by.clone()),
            Err(StoreError::Forbidden(_))
        ),
        "a controller creates under the lease only"
    );
    assert!(matches!(
        store.create_fenced(task("t"), by.clone(), &lease),
        Err(StoreError::Forbidden(_))
    ));
    let c = store
        .create_fenced(conversation("conv-1"), by.clone(), &lease)
        .unwrap();
    let rv = c.metadata.resource_version;
    assert!(matches!(
        store.receive_event("conv-1", delivery("Ev1", "m1"), rv, by.clone()),
        Err(StoreError::Forbidden(_))
    ));
    let mut own = delivery("fleet/task/t/u1/gateway/question/q1", "m0");
    own.verified = fleet_api::gateway::Verified::Fleet;
    let (_, spooled) = store
        .receive_event("conv-1", own.clone(), rv, by.clone())
        .unwrap();
    assert_eq!(spooled, fleet_api::conversation::Spooled::Written);
    let rv = store
        .get("Conversation", "conv-1")
        .known()
        .cloned()
        .flatten()
        .unwrap()
        .metadata
        .resource_version;
    let (_, again) = store.receive_event("conv-1", own, rv, by).unwrap();
    assert_eq!(again, fleet_api::conversation::Spooled::Duplicate);
}

#[test]
fn only_a_concluded_conversation_task_is_retired_and_only_by_its_conversation() {
    use fleet_api::conversation::{CONVERSATION_LABEL, CONVERSATION_UID_LABEL};
    let dir = Dir::new("retire-task");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let by = FieldManager::ConversationController;
    let mut labelled = task("conv-1");
    labelled
        .metadata
        .labels
        .insert(CONVERSATION_LABEL.into(), "conv".into());
    labelled
        .metadata
        .labels
        .insert(CONVERSATION_UID_LABEL.into(), "c7".into());
    let created = store.create_fenced(labelled, by.clone(), &lease).unwrap();
    let uid = created.metadata.uid.clone();
    let retire = |uid: &str, conv: &str, by: FieldManager| {
        store.retire_conversation_task("conv-1", uid, conv, by, &lease)
    };
    assert!(matches!(
        retire(&uid, "c7", by.clone()),
        Err(StoreError::Forbidden(ref m)) if m.contains("not Concluded")
    ));
    store
        .update_status(
            "Task",
            "conv-1",
            status("Concluded"),
            created.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    assert!(matches!(
        retire(&uid, "c7", FieldManager::TaskController),
        Err(StoreError::Forbidden(_))
    ));
    assert!(matches!(
        retire(&uid, "c8", by.clone()),
        Err(StoreError::Forbidden(ref m)) if m.contains("not created for this thread")
    ));
    assert!(matches!(
        retire("u-other", "c7", by.clone()),
        Err(StoreError::Conflict { .. })
    ));
    assert_eq!(
        retire(&uid, "c7", by.clone()).unwrap(),
        DeleteOutcome::Marked
    );
    assert!(known(store.get("Task", "conv-1")).unwrap().is_deleting());
    assert_eq!(
        retire(&uid, "c7", by.clone()).unwrap(),
        DeleteOutcome::Marked
    );
    assert!(matches!(
        store.retire_conversation_task("absent", &uid, "c7", by, &lease),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_plugins_amend_is_fenced_on_its_generation_and_keeps_fleet_amends_checks() {
    use fleet_api::plugin::{Amend, Append, Mutation};
    let dir = Dir::new("plugin-amend");
    let store = FileStore::open(&dir.0)
        .unwrap()
        .with_plugins(&[plugin_registration()])
        .unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let writer = fleet_api::plugin::writer_for_store("issues");
    let mut own = task("own");
    own.spec["outputs"] = json!({"prUrl": {"type": "string"}});
    store
        .plugin_mutate(Mutation::Create(own), writer.clone(), &lease)
        .unwrap();
    let uid = known(store.get("Task", "own")).unwrap().metadata.uid;
    let amend = |task: &str, uid: &str, generation: u64, outputs: Value| {
        Mutation::Amend(Amend {
            task: task.into(),
            uid: uid.into(),
            text: "Review the new push.".into(),
            reason: Some(" head moved ".into()),
            outputs: serde_json::from_value(outputs).unwrap(),
            if_generation: generation,
        })
    };
    assert!(matches!(
        store.plugin_mutate(amend("own", &uid, 1, json!({"prUrl": {"type": "string"}})), writer.clone(), &lease),
        Err(StoreError::Invalid(why)) if why.contains("already declared")
    ));
    assert_eq!(
        store
            .plugin_mutate(
                amend("own", &uid, 1, json!({"verdict": {"type": "string"}})),
                writer.clone(),
                &lease
            )
            .unwrap(),
        json!("applied")
    );
    let t = known(store.get("Task", "own")).unwrap();
    assert_eq!(t.metadata.generation, 2);
    let amendments = t.spec["amendments"].as_array().unwrap();
    assert_eq!(amendments.len(), 1);
    assert_eq!(amendments[0]["from"], "plugin/issues");
    assert_eq!(amendments[0]["reason"], "head moved");
    assert_eq!(amendments[0]["generation"], 2);
    let st = inbox_status(&t);
    assert_eq!(st.inbox.len(), 1);
    assert_eq!(st.inbox[0].key, format!("task/own/{uid}/amend/2"));
    assert_eq!(st.inbox[0].from, "plugin/issues");
    assert_eq!(st.inbox[0].amends, Some(2));

    assert!(matches!(
        store.plugin_mutate(amend("own", &uid, 1, json!({})), writer.clone(), &lease),
        Err(StoreError::Precondition(why)) if why.contains("generation 2, not 1")
    ));
    assert_eq!(
        known(store.get("Task", "own")).unwrap().spec["amendments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(matches!(
        store.plugin_mutate(
            amend("own", "replaced", 2, json!({})),
            writer.clone(),
            &lease
        ),
        Err(StoreError::Forbidden(_))
    ));

    for n in 0..=MAX_INBOX {
        let _ = store.plugin_mutate(
            Mutation::Append(Append {
                task: "own".into(),
                uid: uid.clone(),
                key: format!("m{n}"),
                text: "more".into(),
                answers: Vec::new(),
            }),
            writer.clone(),
            &lease,
        );
    }
    assert!(matches!(
        store.plugin_mutate(amend("own", &uid, 2, json!({})), writer.clone(), &lease),
        Err(StoreError::Forbidden(why)) if why.contains("still to deliver")
    ));

    let foreign = store.create(task("foreign"), FieldManager::Apply).unwrap();
    assert!(matches!(
        store.plugin_mutate(amend("foreign", &foreign.metadata.uid, 1, json!({})), writer.clone(), &lease),
        Err(StoreError::Forbidden(why)) if why.contains("foreign Task")
    ));

    store
        .plugin_mutate(Mutation::Create(task("stalled")), writer.clone(), &lease)
        .unwrap();
    let s = known(store.get("Task", "stalled")).unwrap();
    store
        .update_status(
            "Task",
            "stalled",
            status("Stalled"),
            s.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    assert!(matches!(
        store.plugin_mutate(amend("stalled", &s.metadata.uid, 1, json!({})), writer.clone(), &lease),
        Err(StoreError::Forbidden(why)) if why.contains("Stalled")
    ));
    store
        .plugin_mutate(Mutation::Create(task("going")), writer.clone(), &lease)
        .unwrap();
    let g = known(store.get("Task", "going")).unwrap();
    store.delete("Task", "going", FieldManager::Apply).unwrap();
    assert!(known(store.get("Task", "going")).unwrap().is_deleting());
    assert!(matches!(
        store.plugin_mutate(
            amend("going", &g.metadata.uid, g.metadata.generation, json!({})),
            writer,
            &lease
        ),
        Err(StoreError::Forbidden(_))
    ));
    assert_eq!(
        known(store.get("Task", "foreign"))
            .unwrap()
            .metadata
            .generation,
        1
    );
}

fn board(name: &str, spec: Value) -> Object {
    serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Board",
        "metadata": {"name": name},
        "spec": spec
    }))
    .unwrap()
}

fn cli(user: &str) -> fleet_api::event::Source {
    fleet_api::event::Source::Cli(fleet_api::event::CliSource::new(user).unwrap())
}

fn note(key: Option<&str>) -> fleet_api::event::Publish {
    fleet_api::event::Publish {
        event_type: "note".into(),
        subject: None,
        key: key.map(str::to_string),
        correlation: None,
        data: json!(1),
    }
}

fn publish(store: &FileStore, board: &str, key: Option<&str>) -> fleet_api::event::Appended {
    store
        .append_events(
            board,
            &cli("alice"),
            vec![note(key)],
            FieldManager::Cli,
            None,
        )
        .unwrap()
        .pop()
        .unwrap()
}

fn page_seqs(store: &FileStore, board: &str, after: u64) -> Vec<u64> {
    match store.read_events(board, after, 100).unwrap() {
        fleet_api::event::Page::Events(events) => events.iter().map(|e| e.seq).collect(),
        expired => panic!("{expired:?}"),
    }
}

#[test]
fn a_board_log_is_appended_only_by_its_typed_mutation() {
    let dir = Dir::new("board-writers");
    let store = FileStore::open(&dir.0).unwrap();
    let b = store
        .create(board("b", json!({})), FieldManager::Apply)
        .unwrap();
    for by in [
        FieldManager::Apply,
        FieldManager::Worker,
        FieldManager::TaskController,
    ] {
        let refused = store.append_events("b", &cli("alice"), vec![note(None)], by, None);
        assert!(
            matches!(refused, Err(StoreError::Forbidden(_))),
            "{refused:?}"
        );
    }
    let status = store.update_status(
        "Board",
        "b",
        json!({"head": 9, "oldest": 1}),
        b.metadata.resource_version,
        FieldManager::TaskController,
        None,
    );
    assert!(
        matches!(status, Err(StoreError::Forbidden(_))),
        "{status:?}"
    );
    let batch = store
        .append_events(
            "b",
            &cli("alice"),
            vec![note(Some("k")), note(Some("k")), note(None)],
            FieldManager::Cli,
            None,
        )
        .unwrap();
    let seqs: Vec<(u64, bool)> = batch.iter().map(|a| (a.event.seq, a.duplicate)).collect();
    assert_eq!(seqs, vec![(1, false), (1, true), (2, false)]);
    let b = known(store.get("Board", "b")).unwrap();
    assert_eq!(b.status, json!({"head": 2, "oldest": 1}));
}

fn task_source(lineage: &[(&str, &str)]) -> fleet_api::event::Source {
    fleet_api::event::Source::Task(fleet_api::event::TaskSource {
        task: "a".into(),
        uid: "ua".into(),
        lineage: lineage
            .iter()
            .map(|(task, uid)| fleet_api::event::TaskRef {
                task: (*task).into(),
                uid: (*uid).into(),
            })
            .collect(),
    })
}

#[test]
fn task_controller_appends_as_a_task_only_under_the_lease() {
    let dir = Dir::new("board-task-source");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("b", json!({})), FieldManager::Apply)
        .unwrap();
    let source = task_source(&[]);
    let refused = store.append_events(
        "b",
        &source,
        vec![note(Some("k"))],
        FieldManager::TaskController,
        None,
    );
    assert!(
        matches!(refused, Err(StoreError::LeaseLost(_))),
        "{refused:?}"
    );
    let refused = store.append_events("b", &source, vec![note(None)], FieldManager::Cli, None);
    assert!(
        matches!(refused, Err(StoreError::Forbidden(_))),
        "{refused:?}"
    );
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let first = store
        .append_events(
            "b",
            &source,
            vec![note(Some("k"))],
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    assert_eq!(first[0].event.seq, 1);
    let again = store
        .append_events(
            "b",
            &task_source(&[("p", "up")]),
            vec![note(Some("k"))],
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    assert!(again[0].duplicate, "the same Task, whatever its lineage");
    assert_eq!(again[0].event.seq, 1);
    store.release_lease(&lease).unwrap();
    let stale = store.append_events(
        "b",
        &source,
        vec![note(Some("k2"))],
        FieldManager::TaskController,
        Some(&lease),
    );
    assert!(matches!(stale, Err(StoreError::LeaseLost(_))), "{stale:?}");
}

#[test]
fn only_task_controller_publishes_the_fleet_prefix_and_only_as_itself() {
    use fleet_api::event::{ControllerSource, Source};
    let dir = Dir::new("board-controller-source");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("fleet", json!({})), FieldManager::Apply)
        .unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let mut phase = note(Some("task/ua/phase/1"));
    phase.event_type = "fleet.task.phase".into();
    let as_task_controller =
        Source::Controller(ControllerSource::of(&FieldManager::TaskController));
    let as_forge = Source::Controller(ControllerSource::of(&FieldManager::ForgeController));

    for (source, by) in [
        (cli("alice"), FieldManager::Cli),
        (task_source(&[]), FieldManager::TaskController),
    ] {
        let refused = store.append_events("fleet", &source, vec![phase.clone()], by, Some(&lease));
        assert!(
            matches!(refused, Err(StoreError::Invalid(_))),
            "{refused:?}"
        );
    }
    for (source, by) in [
        (as_forge, FieldManager::TaskController),
        (as_task_controller.clone(), FieldManager::ForgeController),
        (as_task_controller.clone(), FieldManager::Cli),
    ] {
        let refused = store.append_events("fleet", &source, vec![phase.clone()], by, Some(&lease));
        assert!(
            matches!(refused, Err(StoreError::Forbidden(_))),
            "{refused:?}"
        );
    }
    let unleased = store.append_events(
        "fleet",
        &as_task_controller,
        vec![phase.clone()],
        FieldManager::TaskController,
        None,
    );
    assert!(
        matches!(unleased, Err(StoreError::LeaseLost(_))),
        "{unleased:?}"
    );
    let first = store
        .append_events(
            "fleet",
            &as_task_controller,
            vec![phase.clone(), phase.clone()],
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    assert_eq!(first[0].event.source.name(), "controller/task-controller");
    assert!(first[1].duplicate, "{first:?}");
    assert_eq!(page_seqs(&store, "fleet", 0), vec![1]);
}

#[test]
fn a_torn_last_line_is_skipped_by_a_reader_and_cut_by_the_next_append() {
    let dir = Dir::new("board-torn");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("b", json!({})), FieldManager::Apply)
        .unwrap();
    publish(&store, "b", None);
    let segment = dir.0.join("boards/b/00000000000000000001.jsonl");
    let mut bytes = fs::read(&segment).unwrap();
    bytes.extend_from_slice(br#"{"board":"b","seq":2,"#);
    fs::write(&segment, &bytes).unwrap();
    assert_eq!(page_seqs(&store, "b", 0), vec![1]);
    assert_eq!(publish(&store, "b", None).event.seq, 2);
    assert_eq!(page_seqs(&store, "b", 0), vec![1, 2]);
}

#[test]
fn a_line_appended_before_a_crash_keeps_its_seq() {
    let dir = Dir::new("board-crash");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("b", json!({})), FieldManager::Apply)
        .unwrap();
    publish(&store, "b", Some("k"));
    let path = dir.0.join("objects/Board/b.json");
    let mut obj: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    obj.as_object_mut().unwrap().remove("status");
    fs::write(&path, serde_json::to_vec(&obj).unwrap()).unwrap();
    let again = publish(&store, "b", Some("k"));
    assert_eq!((again.event.seq, again.duplicate), (1, true));
    let b = known(store.get("Board", "b")).unwrap();
    assert_eq!(
        b.status,
        json!({"head": 1, "oldest": 1}),
        "a retry corrects the status"
    );
    assert_eq!(publish(&store, "b", None).event.seq, 2);
}

#[test]
fn retention_by_age_drops_old_segments_and_a_key_from_them() {
    let dir = Dir::new("board-age");
    let clock = Arc::new(TestClock(AtomicU64::new(1_000)));
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    store
        .create(
            board(
                "b",
                json!({"retention": {"maxAgeSeconds": 60, "maxCount": 10}}),
            ),
            FieldManager::Apply,
        )
        .unwrap();
    publish(&store, "b", Some("k"));
    clock.advance(1_000);
    publish(&store, "b", None);
    clock.advance(37_000);
    publish(&store, "b", None);
    clock.advance(23_500);
    assert_eq!(publish(&store, "b", None).event.seq, 4);
    assert_eq!(
        store.read_events("b", 0, 100).unwrap(),
        fleet_api::event::Page::Expired { oldest: 2 }
    );
    assert_eq!(page_seqs(&store, "b", 1), vec![2, 3, 4]);
    let reused = publish(&store, "b", Some("k"));
    assert_eq!((reused.event.seq, reused.duplicate), (5, false));
}

#[test]
fn retention_by_age_runs_before_dedupe_and_drops_the_newest_segment_too() {
    let dir = Dir::new("board-age-newest");
    let clock = Arc::new(TestClock(AtomicU64::new(1_000)));
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    store
        .create(
            board("b", json!({"retention": {"maxAgeSeconds": 60}})),
            FieldManager::Apply,
        )
        .unwrap();
    publish(&store, "b", Some("k"));
    publish(&store, "b", None);
    clock.advance(60_001);
    let again = publish(&store, "b", Some("k"));
    assert_eq!((again.event.seq, again.duplicate), (3, false));
    assert_eq!(
        store.read_events("b", 1, 100).unwrap(),
        fleet_api::event::Page::Expired { oldest: 3 }
    );
    let b = known(store.get("Board", "b")).unwrap();
    assert_eq!(b.status, json!({"head": 3, "oldest": 3}));
}

#[test]
fn a_duplicate_only_publish_still_applies_retention() {
    let dir = Dir::new("board-age-duplicate");
    let clock = Arc::new(TestClock(AtomicU64::new(1_000)));
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    store
        .create(
            board(
                "b",
                json!({"retention": {"maxAgeSeconds": 60, "maxCount": 10}}),
            ),
            FieldManager::Apply,
        )
        .unwrap();
    publish(&store, "b", None);
    clock.advance(1_000);
    publish(&store, "b", None);
    clock.advance(38_000);
    publish(&store, "b", Some("k"));
    clock.advance(22_500);
    let again = publish(&store, "b", Some("k"));
    assert_eq!((again.event.seq, again.duplicate), (3, true));
    let b = known(store.get("Board", "b")).unwrap();
    assert_eq!(b.status, json!({"head": 3, "oldest": 2}));
}

#[test]
fn a_lost_or_torn_key_sidecar_is_rebuilt_from_its_segment() {
    let dir = Dir::new("board-sidecar");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(
            board("b", json!({"retention": {"maxCount": 10}})),
            FieldManager::Apply,
        )
        .unwrap();
    publish(&store, "b", Some("sealed"));
    publish(&store, "b", Some("newest"));
    let log = dir.0.join("boards/b");
    fs::remove_file(log.join("00000000000000000001.keys")).unwrap();
    fs::write(log.join("00000000000000000002.keys"), b"{\"sou").unwrap();
    for (key, seq) in [("sealed", 1), ("newest", 2)] {
        let again = publish(&store, "b", Some(key));
        assert_eq!((again.event.seq, again.duplicate), (seq, true), "{key}");
    }
}

#[test]
fn a_stray_file_in_a_board_log_is_ignored() {
    let dir = Dir::new("board-stray");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("b", json!({})), FieldManager::Apply)
        .unwrap();
    publish(&store, "b", None);
    let log = dir.0.join("boards/b");
    for stray in [
        ".DS_Store",
        ".00000000000000000001.jsonl.swp",
        "1.jsonl",
        "notes",
    ] {
        fs::write(log.join(stray), b"junk").unwrap();
    }
    assert_eq!(publish(&store, "b", None).event.seq, 2);
    assert_eq!(page_seqs(&store, "b", 0), vec![1, 2]);
}

#[cfg(unix)]
#[test]
fn a_board_log_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("board-modes");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("b", json!({})), FieldManager::Apply)
        .unwrap();
    publish(&store, "b", Some("k"));
    let log = dir.0.join("boards/b");
    for path in [
        dir.0.join("boards"),
        log.clone(),
        log.join("00000000000000000001.jsonl"),
        log.join("00000000000000000001.keys"),
    ] {
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{} is {mode:o}", path.display());
    }
}

#[test]
fn only_a_view_asks_for_a_wake_and_no_status_write_changes_it() {
    let dir = Dir::new("wake");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let rv = t.metadata.resource_version;

    let err = store
        .request_wake("t", 7, rv, FieldManager::TaskController)
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");

    let t = store.request_wake("t", 7, rv, FieldManager::Cli).unwrap();
    assert_eq!(t.metadata.resource_version, rv + 1, "one write");
    let st = inbox_status(&t);
    assert_eq!(st.wake_requested_at, Some(7));
    assert_eq!(
        TaskStatus {
            wake_requested_at: None,
            ..st
        },
        TaskStatus::default(),
        "no other field changes"
    );

    let mut status = t.status.clone();
    status["wakeRequestedAt"] = json!(8);
    let err = store
        .update_status(
            "Task",
            "t",
            status,
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
}

#[test]
fn only_the_cli_asks_for_a_pause_and_no_status_write_changes_it() {
    let dir = Dir::new("pause-request");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let rv = t.metadata.resource_version;

    let err = store
        .request_pause("t", 7, PauseWhen::Now, rv, FieldManager::TaskController)
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    let err = store
        .request_pause("missing", 7, PauseWhen::Now, rv, FieldManager::Cli)
        .unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)), "{err}");

    let t = store
        .request_pause("t", 6, PauseWhen::OnlyIfIdle, rv, FieldManager::Cli)
        .unwrap();
    assert!(inbox_status(&t).pause_only_if_idle);
    let rv = t.metadata.resource_version;
    let t = store
        .request_pause("t", 7, PauseWhen::Now, rv, FieldManager::Cli)
        .unwrap();
    assert_eq!(t.metadata.resource_version, rv + 1, "one write");
    let st = inbox_status(&t);
    assert_eq!(st.pause_requested_at, Some(7));
    assert_eq!(
        TaskStatus {
            pause_requested_at: None,
            ..st
        },
        TaskStatus::default(),
        "no other field changes"
    );

    let mut status = t.status.clone();
    status["pauseOnlyIfIdle"] = json!(true);
    let err = store
        .update_status(
            "Task",
            "t",
            status,
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
}

#[test]
fn a_pause_request_after_the_clock_stepped_back_is_later_than_all_before_it() {
    let dir = Dir::new("pause-clock");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let ask = |at, rv| {
        store
            .request_pause("t", at, PauseWhen::OnlyIfIdle, rv, FieldManager::Cli)
            .unwrap()
    };
    let t = ask(1_000, t.metadata.resource_version);
    let t = ask(10, t.metadata.resource_version);
    assert_eq!(inbox_status(&t).pause_requested_at, Some(1_001), "waiting");

    let mut status = t.status.clone();
    status["pauseRequestAnswered"] = json!(1_001);
    status["conditions"] = json!([{
        "type": "Paused", "status": "False", "reason": "Resumed",
        "lastTransitionTime": 2_000, "observedGeneration": 1
    }]);
    let t = store
        .update_status(
            "Task",
            "t",
            status,
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    let t = ask(20, t.metadata.resource_version);
    let st = inbox_status(&t);
    assert_eq!(st.pause_requested_at, Some(2_001), "after a resume");
    assert!(st.pause_is_requested());

    let t = store
        .request_wake("t", 3_000, t.metadata.resource_version, FieldManager::Cli)
        .unwrap();
    let st = inbox_status(&ask(30, t.metadata.resource_version));
    assert_eq!(st.pause_requested_at, Some(3_001), "after a wake");
    assert!(st.pause_is_requested());
}

#[test]
fn an_answered_pause_request_keeps_no_field_that_an_older_fleet_refuses() {
    let dir = Dir::new("pause-answered");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    for (name, delivers) in [("t", false), ("u", true)] {
        let created = store.create(task(name), FieldManager::Apply).unwrap();
        let mut rv = created.metadata.resource_version;
        if delivers {
            rv = store
                .append_inbox(name, entry("k"), rv, FieldManager::Cli, None)
                .unwrap()
                .metadata
                .resource_version;
        }
        let asked = store
            .request_pause(name, 6, PauseWhen::OnlyIfIdle, rv, FieldManager::Cli)
            .unwrap();
        let mut rv = asked.metadata.resource_version;
        for (answered, kept) in [(5, true), (6, false)] {
            let mut status = store
                .get("Task", name)
                .known()
                .cloned()
                .flatten()
                .unwrap()
                .status;
            status["pauseRequestAnswered"] = json!(answered);
            let written = if delivers && answered == 6 {
                store.record_delivery(
                    name,
                    status,
                    receipt("k"),
                    rv,
                    FieldManager::TaskController,
                    &lease,
                )
            } else {
                store.update_status(
                    "Task",
                    name,
                    status,
                    rv,
                    FieldManager::TaskController,
                    Some(&lease),
                )
            }
            .unwrap();
            rv = written.metadata.resource_version;
            assert_eq!(
                written.status.get("pauseOnlyIfIdle").is_some(),
                kept,
                "{name}, answered {answered}: {:#}",
                written.status
            );
        }
    }
}

#[test]
fn a_task_that_waits_for_its_brief_can_be_asked_to_restart() {
    let dir = Dir::new("restart-spawned");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 60_000).unwrap();
    let request = fleet_api::task::RestartRequest {
        at: 7,
        fresh: false,
    };
    let mut waits = task("waits-on-its-brief");
    waits.spec["dispatch"] = json!(true);
    let waits = store.create(waits, FieldManager::Apply).unwrap();
    let spawned = TaskStatus {
        phase: fleet_api::task::Phase::Spawned,
        session: Some(fleet_api::task::SessionRef {
            id: "s0".into(),
            host: "local".into(),
            key: "waits.u".into(),
        }),
        ..TaskStatus::default()
    };
    let waits = store
        .update_status(
            "Task",
            "waits-on-its-brief",
            serde_json::to_value(&spawned).unwrap(),
            waits.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    store
        .request_restart(
            "waits-on-its-brief",
            request,
            waits.metadata.resource_version,
            FieldManager::Cli,
        )
        .expect("a Task that still waits for its brief can be restarted");
}

#[test]
fn only_the_cli_asks_for_a_restart_of_a_briefed_dispatched_task_and_no_status_write_changes_it() {
    let dir = Dir::new("restart-request");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let request = fleet_api::task::RestartRequest { at: 7, fresh: true };
    let mut held = task("held");
    held.spec["dispatch"] = json!(false);
    let held = store.create(held, FieldManager::Apply).unwrap();
    let err = store
        .request_restart(
            "held",
            request,
            held.metadata.resource_version,
            FieldManager::Cli,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");

    let mut t = task("t");
    t.spec["dispatch"] = json!(true);
    let t = store.create(t, FieldManager::Apply).unwrap();
    let rv = t.metadata.resource_version;
    let err = store
        .request_restart("t", request, rv, FieldManager::Cli)
        .unwrap_err();
    assert!(err.to_string().contains("no session"), "{err}");

    let briefed = TaskStatus {
        phase: fleet_api::task::Phase::Briefed,
        session: Some(fleet_api::task::SessionRef {
            id: "s1".into(),
            host: "local".into(),
            key: "t.u".into(),
        }),
        ..TaskStatus::default()
    };
    let t = store
        .update_status(
            "Task",
            "t",
            serde_json::to_value(&briefed).unwrap(),
            rv,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    let rv = t.metadata.resource_version;
    let err = store
        .request_restart("t", request, rv, FieldManager::TaskController)
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    let t = store
        .request_restart("t", request, rv, FieldManager::Cli)
        .unwrap();
    assert_eq!(t.metadata.resource_version, rv + 1, "one write");
    let st = inbox_status(&t);
    assert_eq!(st.restart_requested, Some(request));
    assert_eq!(
        TaskStatus {
            restart_requested: None,
            ..st
        },
        briefed,
        "no other field changes"
    );

    let mut status = t.status.clone();
    status["restartRequested"] = json!({"at": 8});
    let err = store
        .update_status(
            "Task",
            "t",
            status,
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
}

#[test]
fn a_given_up_relay_is_retried_after_a_newer_revision_was_delivered() {
    let dir = Dir::new("inbox-retry-older-relay");
    let store = FileStore::open(&dir.0).unwrap();
    let t = store.create(task("t"), FieldManager::Apply).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let relay = |key: &str, revision: u64| InboxEntry {
        about: Some(InboxAbout {
            uid: "c1".into(),
            revision,
            head: None,
        }),
        ..entry(key)
    };
    let mut t = t;
    for (key, revision) in [("r7", 7), ("r8", 8)] {
        t = store
            .append_inbox(
                "t",
                relay(key, revision),
                t.metadata.resource_version,
                FieldManager::Cli,
                None,
            )
            .unwrap();
    }
    let mut st = inbox_status(&t);
    st.delivery_attempts.insert(
        "r7".into(),
        fleet_api::inbox::DeliveryAttempt {
            sends: 1,
            failed: true,
            ..Default::default()
        },
    );
    let t = store
        .update_status(
            fleet_api::task::KIND,
            "t",
            serde_json::to_value(&st).unwrap(),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    let t = store
        .record_delivery(
            "t",
            t.status.clone(),
            receipt("r8"),
            t.metadata.resource_version,
            FieldManager::TaskController,
            &lease,
        )
        .unwrap();
    let retry = fleet_api::inbox::Retry {
        key: "copy".into(),
        queued_at: 2,
    };
    let t = store
        .resolve_inbox(
            "t",
            "r7",
            Some(retry),
            t.metadata.resource_version,
            FieldManager::Cli,
        )
        .expect("a person's retry is not a second relay of revision 7");
    let st = inbox_status(&t);
    let keys: Vec<&str> = st.inbox.iter().map(|e| e.key.as_str()).collect();
    assert_eq!(keys, vec!["copy"]);
    assert_eq!(st.inbox[0].about.as_ref().unwrap().revision, 7);
}

#[test]
fn a_lease_far_from_expiry_is_renewed_without_a_write() {
    let dir = Dir::new("lease-renew-quiet");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone()).unwrap();
    let lease_file = dir.0.join("lease.json");
    let acquired = store.acquire_lease("m", 30_000).unwrap();
    let mut marked = fs::read(&lease_file).unwrap();
    marked.extend_from_slice(b"\n \n");
    fs::write(&lease_file, &marked).unwrap();

    clock.advance(10_000);
    let kept = store.renew_lease(&acquired, 30_000).unwrap();

    assert_eq!(kept, acquired, "the lease still covers half its TTL");
    assert_eq!(
        fs::read(&lease_file).unwrap(),
        marked,
        "lease.json was not rewritten, not even with the same lease"
    );

    clock.advance(5_000);
    let renewed = store.renew_lease(&kept, 30_000).unwrap();
    assert_eq!(
        renewed.expires_at, 45_000,
        "with half the TTL or less left, it is renewed"
    );
    assert_eq!(renewed.token, acquired.token);

    clock.advance(30_001);
    assert!(
        matches!(
            store.renew_lease(&renewed, 30_000),
            Err(StoreError::LeaseLost(_))
        ),
        "an expired lease is still not renewed back"
    );
}

fn workflow_task(name: &str, workflow_uid: &str) -> Object {
    let mut t = task(name);
    t.metadata
        .labels
        .insert(fleet_api::workflow::NAME_LABEL.into(), "w".into());
    t.metadata
        .labels
        .insert(fleet_api::workflow::UID_LABEL.into(), workflow_uid.into());
    t
}

#[test]
fn only_the_workflow_controller_labels_a_task_for_a_workflow() {
    let dir = Dir::new("workflow-labels");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    for err in [
        store
            .create(workflow_task("t", "wu"), FieldManager::Apply)
            .unwrap_err(),
        store
            .create_fenced(
                workflow_task("t", "wu"),
                FieldManager::CronTaskController,
                &lease,
            )
            .unwrap_err(),
    ] {
        assert!(
            matches!(err, StoreError::Forbidden(ref m) if m.contains("workflow.fleet.dev/")),
            "{err}"
        );
    }
    store
        .create_fenced(
            workflow_task("t", "wu"),
            FieldManager::WorkflowController,
            &lease,
        )
        .unwrap();
    let t = known(store.get("Task", "t")).unwrap();
    let mut labels = t.metadata.labels.clone();
    labels.insert(fleet_api::workflow::UID_LABEL.into(), "other".into());
    let err = store
        .update_spec(
            "Task",
            "t",
            t.spec.clone(),
            Some(labels),
            t.metadata.resource_version,
            FieldManager::Apply,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("workflow.fleet.dev/uid")),
        "{err}"
    );
}

#[test]
fn a_workflow_retires_only_a_running_task_it_created_under_that_uid() {
    let dir = Dir::new("workflow-retire");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let by = FieldManager::WorkflowController;
    let t = store
        .create_fenced(workflow_task("t", "wu"), by.clone(), &lease)
        .unwrap();
    store.create(task("plain"), FieldManager::Apply).unwrap();
    let plain = known(store.get("Task", "plain")).unwrap();

    let err = store
        .retire_workflow_task(
            "t",
            &t.metadata.uid,
            "wu",
            FieldManager::CronTaskController,
            &lease,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    let err = store
        .retire_workflow_task("t", "not-its-uid", "wu", by.clone(), &lease)
        .unwrap_err();
    assert!(matches!(err, StoreError::Conflict { .. }), "{err}");
    let err = store
        .retire_workflow_task("plain", &plain.metadata.uid, "wu", by.clone(), &lease)
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    let err = store
        .retire_workflow_task("t", &t.metadata.uid, "other", by.clone(), &lease)
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");

    store
        .retire_workflow_task("t", &t.metadata.uid, "wu", by.clone(), &lease)
        .unwrap();
    assert!(known(store.get("Task", "t")).unwrap().is_deleting());
    store
        .retire_workflow_task("t", &t.metadata.uid, "wu", by, &lease)
        .unwrap();
}

#[test]
fn a_workflow_is_held_by_its_finalizer_until_its_controller_lets_go() {
    let dir = Dir::new("workflow-finalizer");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let w: Object = serde_json::from_value(json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Workflow",
        "metadata": {"name": "w"},
        "spec": {
            "template": {"spec": {"harness": "h", "brief": "b", "workspace": []}},
            "nodes": [{"id": "a"}]
        }
    }))
    .unwrap();
    let w = store.create(w, FieldManager::Apply).unwrap();
    assert_eq!(w.metadata.finalizers, [fleet_api::workflow::FINALIZER]);
    store.delete("Workflow", "w", FieldManager::Apply).unwrap();
    let w = known(store.get("Workflow", "w")).unwrap();
    let w = store
        .update_status(
            "Workflow",
            "w",
            json!({"phase": "Running"}),
            w.metadata.resource_version,
            FieldManager::WorkflowController,
            Some(&lease),
        )
        .unwrap();
    store
        .remove_finalizer(
            "Workflow",
            "w",
            fleet_api::workflow::FINALIZER,
            w.metadata.resource_version,
            FieldManager::WorkflowController,
            &lease,
        )
        .unwrap();
    assert!(known(store.get("Workflow", "w")).is_none());
}

#[test]
fn a_settled_workflow_node_task_refuses_the_retry_of_an_amendment_it_never_received() {
    let dir = Dir::new("workflow-node-retry");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let t = store
        .create_fenced(
            workflow_task("t", "wu"),
            FieldManager::WorkflowController,
            &lease,
        )
        .unwrap();
    let key = amends(&t, 2).key;
    let t = store
        .amend_task(
            "t",
            amendment(2),
            amends(&t, 2),
            t.metadata.resource_version,
            FieldManager::Cli,
        )
        .unwrap();
    let mut st = inbox_status(&t);
    st.delivery_attempts.insert(
        key.clone(),
        fleet_api::inbox::DeliveryAttempt {
            sends: 1,
            failed: true,
            ..Default::default()
        },
    );
    let t = store
        .update_status(
            fleet_api::task::KIND,
            "t",
            serde_json::to_value(&st).unwrap(),
            t.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap();
    let mut st = inbox_status(&t);
    st.result = Some(fleet_api::result::TaskResult {
        outcome: fleet_api::result::Outcome::Failed,
        generation: 1,
        summary: "first".into(),
        artifacts: Vec::new(),
        outputs: Default::default(),
    });
    let t = store
        .update_status(
            fleet_api::task::KIND,
            "t",
            serde_json::to_value(&st).unwrap(),
            t.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap();
    let retry = fleet_api::inbox::Retry {
        key: "copy".into(),
        queued_at: 2,
    };
    let err = store
        .resolve_inbox(
            "t",
            &key,
            Some(retry),
            t.metadata.resource_version,
            FieldManager::Cli,
        )
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m.contains("Workflow")),
        "{err}"
    );
    store
        .resolve_inbox(
            "t",
            &key,
            None,
            t.metadata.resource_version,
            FieldManager::Cli,
        )
        .expect("dropping the given-up amendment stays allowed");
}

fn record(name: &str, uid: &str, deleted: u64, events: usize) -> fleet_api::archive::Record {
    let mut t = task(name);
    t.metadata.uid = uid.into();
    t.metadata.deletion_timestamp = Some(deleted);
    fleet_api::archive::Record {
        archived_at: deleted,
        task: t,
        events: (0..events)
            .map(|n| {
                serde_json::from_value(json!({
                    "board": "shared", "seq": n + 1, "time": deleted, "type": "note",
                    "source": {"task": name, "uid": uid, "lineage": []}, "data": {}
                }))
                .unwrap()
            })
            .collect(),
    }
}

const JAN_2026: u64 = 1_767_225_600_000;
const DAY: u64 = 86_400_000;

#[test]
fn a_second_archive_of_a_uid_keeps_the_first_file() {
    let dir = Dir::new("archive-once");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("t", 30_000).unwrap();
    let first = store
        .archive_task(&record("a", "u1-x", JAN_2026, 1), &lease)
        .unwrap();
    let again = store
        .archive_task(&record("a", "u1-x", JAN_2026, 0), &lease)
        .unwrap();
    assert_eq!(
        (first.written, again.written),
        (
            fleet_api::archive::Written::New,
            fleet_api::archive::Written::Already
        )
    );
    let kept = store.archived_task("u1-x").unwrap().expect("archived");
    assert_eq!(kept.events.len(), 1, "the first write stays");
}

#[test]
fn an_archive_write_prunes_the_months_past_max_age_on_the_store_clock() {
    let dir = Dir::new("archive-prune");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone())
        .unwrap()
        .with_archiving(fleet_api::archive::Archiving::from_max_age_days(30));
    clock.advance(JAN_2026);
    let lease = store.acquire_lease("t", 30_000).unwrap();
    store
        .archive_task(&record("old", "u1-x", JAN_2026, 0), &lease)
        .unwrap();
    clock.advance(70 * DAY);
    let lease = store.acquire_lease("t", 30_000).unwrap();
    store
        .archive_task(&record("new", "u2-y", JAN_2026 + 70 * DAY, 0), &lease)
        .unwrap();
    let months: Vec<_> = store
        .archived()
        .unwrap()
        .into_iter()
        .map(|e| (e.month, e.name))
        .collect();
    assert_eq!(months, [("2026-03".to_string(), "new".to_string())]);
    assert!(!dir.0.join("archive").join("2026-01").exists());
}

fn archive_twice(store: &FileStore, clock: &TestClock) -> fleet_api::archive::Archived {
    clock.advance(JAN_2026);
    let lease = store.acquire_lease("t", 30_000).unwrap();
    store
        .archive_task(&record("old", "u1-x", JAN_2026, 0), &lease)
        .unwrap();
    clock.advance(400 * DAY);
    let lease = store.acquire_lease("t", 30_000).unwrap();
    store
        .archive_task(&record("new", "u2-y", JAN_2026 + 400 * DAY, 0), &lease)
        .unwrap()
}

#[test]
fn a_zero_max_age_keeps_every_month() {
    let dir = Dir::new("archive-forever");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone())
        .unwrap()
        .with_archiving(fleet_api::archive::Archiving::from_max_age_days(0));
    let archived = archive_twice(&store, &clock);
    assert!(archived.not_pruned.is_empty());
    assert_eq!(store.archived().unwrap().len(), 2, "nothing is pruned");
}

#[cfg(unix)]
#[test]
fn a_month_that_cannot_be_pruned_is_reported_and_the_write_stands() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("archive-unprunable");
    let clock = Arc::new(TestClock::default());
    let store = FileStore::open_with_clock(&dir.0, clock.clone())
        .unwrap()
        .with_archiving(fleet_api::archive::Archiving::from_max_age_days(30));
    clock.advance(JAN_2026);
    let lease = store.acquire_lease("t", 30_000).unwrap();
    store
        .archive_task(&record("old", "u1-x", JAN_2026, 0), &lease)
        .unwrap();
    let january = dir.0.join("archive").join("2026-01");
    fs::set_permissions(&january, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(january.join("probe"), "").is_ok() {
        fs::set_permissions(&january, fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    clock.advance(400 * DAY);
    let lease = store.acquire_lease("t", 30_000).unwrap();
    let archived = store
        .archive_task(&record("new", "u2-y", JAN_2026 + 400 * DAY, 0), &lease)
        .unwrap();
    fs::set_permissions(&january, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(archived.written, fleet_api::archive::Written::New);
    assert_eq!(archived.not_pruned.len(), 1, "{:?}", archived.not_pruned);
    assert!(archived.not_pruned[0].contains("2026-01"));
}

#[test]
fn a_delete_now_marks_the_task_and_asks_for_its_release_in_one_write() {
    let dir = Dir::new("delete-now");
    let store = FileStore::open(&dir.0).unwrap();
    let lease = store.acquire_lease("m", 10_000).unwrap();
    let live = store.create(task("t"), FieldManager::Apply).unwrap();
    let read = || store.get("Task", "t").known().cloned().flatten().unwrap();
    let err = store
        .delete_task_now("t", FieldManager::TaskController)
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
    assert!(!read().is_deleting());

    let outcome = store.delete_task_now("t", FieldManager::Cli).unwrap();
    assert_eq!(outcome, DeleteOutcome::Marked);
    let marked = read();
    assert_eq!(
        marked.metadata.resource_version,
        live.metadata.resource_version + 1,
        "one write"
    );
    let first_asked = marked.metadata.deletion_timestamp;
    assert!(first_asked.is_some());
    assert_eq!(inbox_status(&marked).release_requested_at, first_asked);

    store.delete_task_now("t", FieldManager::Cli).unwrap();
    let again = read();
    assert_eq!(again.metadata.deletion_timestamp, first_asked);

    let mut status = again.status.clone();
    status["releaseRequestedAt"] = json!(8);
    let err = store
        .update_status(
            "Task",
            "t",
            status,
            again.metadata.resource_version,
            FieldManager::TaskController,
            Some(&lease),
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::Forbidden(_)), "{err}");
}

fn nested(levels: usize) -> Value {
    (0..levels).fold(json!(1), |inner, _| json!([inner]))
}

#[test]
fn a_status_that_would_not_read_back_is_refused_and_the_old_one_stays() {
    let dir = Dir::new("reads-back");
    let store = FileStore::open(&dir.0).unwrap();
    let made = store.create(task("a"), FieldManager::Apply).unwrap();
    let mut status = made.status.as_object().cloned().unwrap_or_default();
    status.insert(
        "declared".into(),
        json!([{"kind": "Note", "x": nested(200)}]),
    );

    let refused = store.update_status(
        "Task",
        "a",
        Value::Object(status),
        made.metadata.resource_version,
        FieldManager::Worker,
        None,
    );

    assert!(
        matches!(refused, Err(StoreError::Invalid(_))),
        "{refused:?}"
    );
    assert_eq!(known(store.get("Task", "a")), Some(made));
}

#[test]
fn a_stored_declaration_deeper_than_a_new_one_may_be_stays_readable_and_writable() {
    let dir = Dir::new("deep-declaration");
    let store = FileStore::open(&dir.0).unwrap();
    let made = store.create(task("a"), FieldManager::Apply).unwrap();
    let deep = json!({"kind": "Note", "x": nested(100)});
    assert!(fleet_api::follow::validate_declaration(&deep).is_err());
    let path = dir.0.join("objects/Task/a.json");
    let mut stored = serde_json::to_value(&made).unwrap();
    stored["status"] = json!({"declared": [deep]});
    fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();

    let read = known(store.get("Task", "a")).expect("the Task");

    assert_eq!(read.status["declared"][0], deep);
    assert_eq!(FileStore::unreadable_records(&dir.0).unwrap(), []);
    store
        .update_status(
            "Task",
            "a",
            read.status.clone(),
            read.metadata.resource_version,
            FieldManager::Worker,
            None,
        )
        .unwrap();
}

#[test]
fn an_event_that_would_not_read_back_is_refused_and_the_board_stays_readable() {
    let dir = Dir::new("event-reads-back");
    let store = FileStore::open(&dir.0).unwrap();
    store
        .create(board("shared", json!({})), FieldManager::Apply)
        .unwrap();
    let mut deep = note(None);
    deep.data = nested(200);

    let refused = store.append_events("shared", &cli("alice"), vec![deep], FieldManager::Cli, None);

    assert!(
        matches!(refused, Err(StoreError::Invalid(_))),
        "{refused:?}"
    );
    publish(&store, "shared", None);
}

#[cfg(unix)]
#[test]
fn a_store_directory_is_private_also_when_it_was_made_open() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Dir::new("private");
    fs::create_dir_all(&dir.0).unwrap();
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o755)).unwrap();

    FileStore::open(&dir.0).unwrap();

    let mode = fs::metadata(&dir.0).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[cfg(unix)]
#[test]
fn a_store_behind_a_linked_directory_is_private_and_keeps_its_link() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, link) = (Dir::new("linked"), Dir::new("link"));
    fs::create_dir_all(&dir.0).unwrap();
    fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&dir.0, &link.0).unwrap();

    let store = FileStore::open(&link.0).unwrap();
    store.create(task("a"), FieldManager::Apply).unwrap();

    let mode = fs::metadata(&dir.0).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(fs::symlink_metadata(&link.0).unwrap().is_symlink());
    assert!(dir.0.join("objects/Task/a.json").exists());
    fs::remove_file(&link.0).unwrap();
}
