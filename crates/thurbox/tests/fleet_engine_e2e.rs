#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use thurbox::kernel::command::{Command, CommandBus, Phase};
use thurbox::kernel::snapshot::fleet::FleetWatch;
use thurbox::kernel::snapshot::{Deleting, SessionRow, SnapshotSource, SnapshotStore, SourceRead};

#[path = "../../runtime-mux/tests/support/tmux_server.rs"]
mod tmux_server;

const BOUND: Duration = Duration::from_secs(60);

fn fleet_bin() -> Option<PathBuf> {
    let found = std::env::var_os("FLEET_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            Path::new(env!("CARGO_BIN_EXE_thurbox-cli"))
                .parent()
                .map(|dir| dir.join("fleet"))
        })
        .filter(|p| p.is_file());
    if found.is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no fleet binary in CI, where the tests that drive Fleet must run"
        );
        eprintln!("skipping: no fleet binary; build it with `cargo build -p fleet-cli`");
    }
    found
}

fn git_init(dir: &Path) {
    for args in [
        &["init", "-q", "-b", "main"][..],
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ][..],
    ] {
        let mut git = Process::new("git");
        git.args(args).current_dir(dir);
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
            "GIT_PREFIX",
            "GIT_NAMESPACE",
            "GIT_CONFIG_PARAMETERS",
        ] {
            git.env_remove(var);
        }
        assert!(git.status().expect("git").success(), "git {args:?}");
    }
}

struct Fleet {
    root: tempfile::TempDir,
    program: PathBuf,
}

impl Fleet {
    fn new(bin: PathBuf) -> Fleet {
        Fleet::with(bin, "[runtime]\nkind = \"fake\"\ndir = \"fake\"\n", "")
    }

    fn with(bin: PathBuf, runtime: &str, env: &str) -> Fleet {
        let root = tempfile::Builder::new()
            .prefix("fleet-engine-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .expect("root");
        let r = root.path();
        std::fs::create_dir_all(r.join("tmp")).expect("tmp");
        for (var, dir) in [
            ("THURBOX_CONFIG_DIR", "thurbox-config"),
            ("THURBOX_DATA_DIR", "thurbox-data"),
        ] {
            std::fs::create_dir_all(r.join(dir)).expect("thurbox dir");
            std::env::set_var(var, r.join(dir));
        }
        std::fs::write(
            r.join("fleet.toml"),
            format!("version = 1\n\n[data]\ndir = \"data\"\n\n{runtime}"),
        )
        .expect("config");
        let program = r.join("fleet.sh");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nexec env -i HOME='{r}' TMPDIR='{r}/tmp' PATH='{r}/bin:{p}' {env} '{bin}' --config '{r}/fleet.toml' \"$@\"\n",
                p = tmux_server::system_path(),
                r = r.display(),
                bin = bin.display()
            ),
        )
        .expect("program");
        make_executable(&program);
        Fleet { root, program }
    }

    fn initialized(bin: PathBuf) -> Fleet {
        let fleet = Fleet::new(bin);
        let config = fleet.root.path().join("fleet.toml");
        std::fs::remove_file(&config).expect("fresh config");
        fleet.run(&["init"]).ok();
        let mut doc: toml::Table =
            toml::from_str(&std::fs::read_to_string(&config).unwrap()).expect("init's config");
        doc.remove("runtimes");
        doc.remove("hosts");
        let fake = fleet.root.path().join("fake");
        doc.insert(
            "runtime".into(),
            toml::Value::Table(toml::Table::from_iter([
                ("kind".to_string(), toml::Value::String("fake".into())),
                (
                    "dir".to_string(),
                    toml::Value::String(fake.to_string_lossy().into_owned()),
                ),
            ])),
        );
        doc.insert(
            "data".into(),
            toml::Value::Table(toml::Table::from_iter([(
                "dir".to_string(),
                toml::Value::String(fleet.data().to_string_lossy().into_owned()),
            )])),
        );
        std::fs::write(&config, toml::to_string(&doc).unwrap()).expect("config");
        fleet
    }

    fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    fn map(&self, repo: &Path) {
        git_init(repo);
    }

    fn run(&self, args: &[&str]) -> Run {
        self.run_stdin(args, "")
    }

    fn run_stdin(&self, args: &[&str], input: &str) -> Run {
        use std::io::Write;
        let mut child = Process::new(&self.program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("fleet");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .expect("stdin");
        let out = child.wait_with_output().expect("fleet");
        Run {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn apply(&self, manifest: Value) {
        self.run_stdin(&["apply", "-f", "-"], &manifest.to_string())
            .ok();
    }

    fn get(&self, name: &str) -> Option<Value> {
        let run = self.run(&["get", "task", name]);
        (run.code == Some(0)).then(|| serde_json::from_str(&run.stdout).expect("JSON"))
    }

    fn up(&self) {
        use std::os::unix::process::CommandExt;
        let mut manager = Process::new(&self.program)
            .arg("up")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("fleet up");
        std::thread::spawn(move || manager.wait());
        until("a manager holds the lease", || self.manager().is_some());
    }

    fn manager(&self) -> Option<u32> {
        let lease: Value =
            serde_json::from_slice(&std::fs::read(self.data().join("lease.json")).ok()?).ok()?;
        lease["holder"]
            .as_str()?
            .strip_prefix("fleet-up-")?
            .split('@')
            .next()?
            .parse()
            .ok()
    }
}

impl Drop for Fleet {
    fn drop(&mut self) {
        if let Some(pid) = self.manager() {
            let _ = Process::new("kill").arg(pid.to_string()).status();
        }
    }
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Run {
    fn ok(&self) -> &Run {
        assert_eq!(
            self.code,
            Some(0),
            "stdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
        self
    }
}

#[cfg(unix)]
struct PathGuard {
    saved: Option<std::ffi::OsString>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

fn fake_ssh_first(dir: &Path) -> PathGuard {
    // `cargo test` runs tests as threads of one process, which share one `PATH`.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = std::env::var_os("PATH");
    let mut dirs = vec![dir.to_path_buf()];
    dirs.extend(std::env::split_paths(&saved.clone().unwrap_or_default()));
    std::env::set_var("PATH", std::env::join_paths(dirs).expect("PATH"));
    PathGuard { saved, _lock: lock }
}

impl Drop for PathGuard {
    fn drop(&mut self) {
        match self.saved.take() {
            Some(path) => std::env::set_var("PATH", path),
            None => std::env::remove_var("PATH"),
        }
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn task(name: &str) -> Value {
    json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": name},
        "spec": {
            "harness": "claude-code",
            "host": "local",
            "brief": format!("Do the work for {name}."),
            "workspace": [format!("file:///work/{name}")],
        }
    })
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + BOUND;
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn store_over(fleet: &Fleet) -> SnapshotStore {
    store_of(FleetWatch::spawn(link(&fleet.program)))
}

fn store_of(source: FleetWatch) -> SnapshotStore {
    SnapshotStore::with_source(Box::new(source), &Default::default())
}

fn names(store: &mut SnapshotStore) -> Vec<String> {
    store.refresh_if_due();
    let mut names: Vec<String> = store
        .current()
        .sessions
        .iter()
        .map(|row| row.name.clone())
        .collect();
    names.sort();
    names
}

#[test]
fn the_snapshot_shows_each_fleet_task_as_a_session_and_follows_a_deletion() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    fleet.apply(json!([task("alpha"), task("beta")]));

    let mut store = store_over(&fleet);
    until("both Tasks are rows", || {
        names(&mut store) == ["alpha", "beta"]
    });
    let alpha = store
        .current()
        .session("local:alpha")
        .expect("by name")
        .clone();
    assert_eq!(alpha.agent, "claude-code");
    assert_eq!(alpha.backend, "fleet");
    assert_eq!(alpha.cwd.as_deref(), Some(Path::new("/work/alpha")));

    fleet.run(&["delete", "task", "beta"]).ok();
    fleet.run(&["reconcile"]).ok();
    until("the deleted Task's row goes", || {
        names(&mut store) == ["alpha"]
    });
    assert_eq!(store.current().error, None);
}

#[test]
fn a_held_task_on_a_remote_repository_groups_under_that_repository() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    let held = |name: &str, url: &str| {
        let mut held = task(name);
        held["spec"]["dispatch"] = json!(false);
        held["spec"]["workspace"] = json!([url]);
        held
    };
    fleet.apply(json!([
        held("pages", "git+https://github.com/LeTuR/websites.git"),
        held(
            "old-repos",
            "git+https://github.com/LeTuR/websites.git?branch=old-repos"
        ),
    ]));

    let mut store = store_over(&fleet);
    until("both Tasks are rows", || {
        names(&mut store) == ["old-repos", "pages"]
    });
    for id in ["local:pages", "local:old-repos"] {
        let row = store.current().session(id).expect("by name").clone();
        assert_eq!(row.cwd, None, "{id}");
        assert_eq!(row.repo.as_deref(), Some("websites"), "{id}");
        assert_eq!(row.repos, ["websites"], "{id}");
    }
}

#[test]
fn an_unreadable_store_is_an_error_until_it_reads_again() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    fleet.apply(json!([task("alpha")]));
    let mut store = store_over(&fleet);
    until("the Task is a row", || names(&mut store) == ["alpha"]);

    let junk = fleet.data().join("objects").join("Task").join("junk.txt");
    std::fs::write(&junk, "?").expect("junk");
    until("the error is published", || {
        store.refresh_if_due();
        store
            .current()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("unexpected file"))
    });
    assert_eq!(names(&mut store), ["alpha"], "the last rows stand");

    std::fs::remove_file(&junk).expect("junk");
    until("the error clears", || {
        store.refresh_if_due();
        store.current().error.is_none()
    });
}

#[test]
fn a_fleet_that_will_not_answer_is_an_error_beside_the_last_rows() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    let mut store = SnapshotStore::with_source(
        Box::new(FleetWatch::spawn(link(
            &fleet.root.path().join("no-such-fleet"),
        ))),
        &Default::default(),
    );
    until("the error is published", || {
        store.refresh_if_due();
        store.current().error.is_some()
    });
    let error = store.current().error.clone().unwrap();
    assert!(error.contains("fleet version"), "{error}");
}

fn fleet_bus(program: &Path) -> CommandBus {
    CommandBus::fleet(link(program))
}

fn link(program: &Path) -> thurbox::fleet_link::FleetLink {
    thurbox::fleet_link::FleetLink::local(program.to_string_lossy())
}

fn run_command(bus: &mut CommandBus, command: Command) -> Result<(), String> {
    let id = bus.dispatch(command);
    let deadline = Instant::now() + BOUND;
    loop {
        bus.poll();
        match bus.inflight().into_iter().find(|entry| entry.id == id) {
            None => return Ok(()),
            Some(entry) if entry.phase == Phase::Failed => {
                return Err(entry.error.unwrap_or_default())
            }
            Some(_) => {}
        }
        assert!(Instant::now() < deadline, "command {id} never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_commands_create_send_to_and_delete_fleet_tasks() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    let repo = fleet.root.path().join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    fleet.map(&repo);
    let mut bus = fleet_bus(&fleet.program);

    run_command(
        &mut bus,
        Command::Create {
            name: "gamma".into(),
            repo: repo.to_string_lossy().into_owned(),
            agent: Some("claude-code".into()),
            host: None,
            fleet: None,
            worktree: None,
            branch: None,
            base: None,
            extras: Vec::new(),
        },
    )
    .expect("create");
    let gamma = fleet.get("gamma").expect("the Task");
    assert_eq!(gamma["spec"]["harness"], "claude-code");
    assert_eq!(gamma["spec"]["host"], "local");
    assert_eq!(gamma["spec"]["dispatch"], true);
    assert_eq!(
        gamma["spec"]["workspace"],
        json!([format!("git+file://{}?branch=gamma", repo.display())])
    );
    assert!(gamma["spec"]["brief"].is_null(), "{gamma:#}");

    run_command(
        &mut bus,
        Command::Send {
            session: "gamma".into(),
            text: "hello there".into(),
        },
    )
    .expect("send");
    let inbox = fleet.get("gamma").unwrap()["status"]["inbox"].clone();
    assert_eq!(inbox[0]["text"], "hello there", "{inbox:#}");

    run_command(
        &mut bus,
        Command::Delete {
            session: "gamma".into(),
            force: false,
        },
    )
    .expect("delete");
    let gamma = fleet.get("gamma");
    assert!(
        gamma
            .as_ref()
            .is_none_or(|t| t["metadata"]["deletionTimestamp"].is_u64()),
        "{gamma:#?}"
    );

    let missing = run_command(
        &mut bus,
        Command::Send {
            session: "nobody".into(),
            text: "hi".into(),
        },
    )
    .expect_err("no such Task");
    assert!(missing.contains("nobody"), "{missing}");
}

#[test]
fn keep_alive_sets_and_clears_the_tasks_flag_and_the_row_shows_it() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    fleet.apply(json!([task("alpha")]));
    let mut store = store_over(&fleet);
    until("the Task is a row", || names(&mut store) == ["alpha"]);
    assert!(!store.current().session("local:alpha").unwrap().keep_alive);
    let mut bus = fleet_bus(&fleet.program);

    for on in [true, false] {
        run_command(
            &mut bus,
            Command::KeepAlive {
                session: "alpha".into(),
                on,
            },
        )
        .expect("keep-alive");
        assert_eq!(
            fleet.get("alpha").unwrap()["spec"]["keepAlive"].as_bool() == Some(true),
            on
        );
        until("the row follows the flag", || {
            store.refresh_if_due();
            store.current().session("local:alpha").unwrap().keep_alive == on
        });
    }
}

#[test]
fn a_created_session_keeps_the_name_it_was_given() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    fleet.map(fleet.root.path());
    let mut bus = fleet_bus(&fleet.program);
    run_command(
        &mut bus,
        Command::Create {
            name: "Read the code".into(),
            repo: fleet.root.path().to_string_lossy().into_owned(),
            agent: Some("claude-code".into()),
            host: None,
            fleet: None,
            worktree: None,
            branch: None,
            base: None,
            extras: Vec::new(),
        },
    )
    .expect("create");

    let mut store = store_over(&fleet);
    until("the row arrives", || {
        store.refresh_if_due();
        store.current().session("local:read-the-code").is_some()
    });
    assert_eq!(
        store.current().session("local:read-the-code").unwrap().name,
        "Read the code"
    );
}

#[test]
fn a_name_already_taken_is_refused_and_the_task_left_alone() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    fleet.map(fleet.root.path());
    let mut bus = fleet_bus(&fleet.program);
    let create = |name: &str| Command::Create {
        name: name.into(),
        repo: fleet.root.path().to_string_lossy().into_owned(),
        agent: Some("claude-code".into()),
        host: None,
        fleet: None,
        worktree: None,
        branch: None,
        base: None,
        extras: Vec::new(),
    };
    run_command(&mut bus, create("Review")).expect("the first");
    let refused = run_command(&mut bus, create("review")).expect_err("the same Task");
    assert!(refused.contains("already"), "{refused}");
    assert_eq!(
        fleet.get("review").unwrap()["metadata"]["labels"]["thurbox.dev/name"],
        "Review"
    );
}

#[test]
fn a_bridged_stream_with_no_snapshot_shows_its_output() {
    let Some(bin) = fleet_bin() else { return };
    let _isolated_thurbox_dirs = Fleet::new(bin.clone());
    let dir = tempfile::tempdir().expect("dir");
    let program = dir.path().join("fleet");
    let argv = json!([
        bin,
        "term-bridge",
        "--",
        "sh",
        "-c",
        "echo bridged-marker; exec cat"
    ]);
    std::fs::write(
        &program,
        format!("#!/bin/sh\necho '{}'\n", json!({"stream": {"argv": argv}})),
    )
    .expect("fleet");
    make_executable(&program);

    let (tx, rx) = std::sync::mpsc::channel();
    let mut store = SnapshotStore::with_source(Box::new(Fed(rx)), &Default::default());
    let mut bridged = row("bridged", "fleet", dir.path());
    bridged.key = Some("bridged.u1".into());
    tx.send(SourceRead {
        harnesses: None,
        hosts: None,
        sessions: vec![bridged],
        error: None,
        removed: Vec::new(),
        fleets: Vec::new(),
    })
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let mut terminals = thurbox::kernel::terminal::Terminals::with_registry(
        std::sync::Arc::new(thurbox::backend::wiring::local_only(&Default::default())),
        &Default::default(),
    );
    terminals.attach_fleet_through(link(&program));
    until("the pane shows the bridged output", || {
        store.refresh_if_due();
        terminals.sync(store.current(), 24, 80);
        if let Some(failure) = terminals.failure("local:bridged") {
            eprintln!("attach: {failure}");
        }
        terminals
            .visible_text("local:bridged")
            .is_some_and(|text| text.contains("bridged-marker"))
    });
}

#[test]
fn a_confirmed_delete_is_checked_then_deletes_the_task() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    fleet.apply(json!([task("alpha"), task("beta")]));
    let mut bus = fleet_bus(&fleet.program);
    let guarded = |session: &str, cwd: &str| Command::Guarded {
        inner: Box::new(Command::Delete {
            session: session.into(),
            force: true,
        }),
        session: session.into(),
        backend_id: None,
        cwd: Some(PathBuf::from(cwd)),
        member_dirs: vec![PathBuf::from(cwd)],
    };

    let moved = run_command(&mut bus, guarded("beta", "/work/elsewhere"))
        .expect_err("the target moved since it was confirmed");
    assert!(moved.contains("confirmation target changed"), "{moved}");
    assert!(fleet.get("beta").unwrap()["metadata"]["deletionTimestamp"].is_null());

    run_command(&mut bus, guarded("alpha", "/work/alpha")).expect("the confirmed delete");
    assert!(fleet.get("alpha").unwrap()["metadata"]["deletionTimestamp"].is_u64());
}

struct Fed(std::sync::mpsc::Receiver<SourceRead>);

impl SnapshotSource for Fed {
    fn poll(&mut self) -> Option<SourceRead> {
        self.0.try_recv().ok()
    }
}

fn row(name: &str, backend: &str, cwd: &Path) -> SessionRow {
    let mut row = thurbox::kernel::snapshot::fleet::row_of(
        &link(Path::new("fleet")),
        &json!({
            "metadata": {"name": name},
            "spec": {"harness": "claude-code", "workspace": [format!("file://{}", cwd.display())]},
        }),
    );
    row.backend = backend.into();
    row
}

#[test]
fn a_deleted_session_stays_hidden_until_the_source_drops_it() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut store = SnapshotStore::with_source(Box::new(Fed(rx)), &Default::default());
    let read = |names: &[&str]| SourceRead {
        sessions: names
            .iter()
            .map(|name| row(name, "fleet", Path::new("/w")))
            .collect(),
        ..Default::default()
    };
    tx.send(read(&["kept", "gone"])).unwrap();
    store.refresh_if_due();
    store.hide_until_gone("local:gone".into());
    assert_eq!(names(&mut store), ["kept"]);

    tx.send(read(&["kept", "gone"])).unwrap();
    assert_eq!(names(&mut store), ["kept"], "a read from before the delete");
    tx.send(read(&["kept"])).unwrap();
    assert_eq!(names(&mut store), ["kept"]);
    tx.send(read(&["kept", "gone"])).unwrap();
    assert_eq!(names(&mut store), ["gone", "kept"], "made again since");

    store.hide_until_gone("local:gone".into());
    tx.send(SourceRead {
        removed: vec!["local:gone".into()],
        ..read(&["kept", "gone"])
    })
    .unwrap();
    assert_eq!(names(&mut store), ["gone", "kept"], "the new one shows");
}

#[test]
fn a_stuck_deletion_deleted_again_stays_listed() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut store = SnapshotStore::with_source(Box::new(Fed(rx)), &Default::default());
    let mut stuck = row("stuck", "fleet", Path::new("/w"));
    stuck.deleting = Some(Deleting {
        since_ms: 1,
        why: Some("waiting for the session to be at rest".into()),
    });
    let read = || SourceRead {
        sessions: vec![stuck.clone()],
        ..Default::default()
    };
    tx.send(read()).unwrap();
    assert_eq!(names(&mut store), ["stuck"]);

    store.hide_until_gone("stuck".into());
    tx.send(read()).unwrap();
    assert_eq!(names(&mut store), ["stuck"]);
}

// A Darwin pty discards unread input instead of blocking the writer, so none is refused.
#[cfg(not(target_os = "macos"))]
#[test]
fn refused_input_is_a_notice_and_leaves_the_grid_alone() {
    use std::io::Write;
    let Some(bin) = fleet_bin() else { return };
    let argv: Vec<String> = [
        bin.to_string_lossy().as_ref(),
        "term-bridge",
        "--",
        "sh",
        "-c",
        "exec sleep 60",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (tx, notices) = std::sync::mpsc::channel();
    let mut adopted =
        thurbox::kernel::terminal::stream_pane::adopt_reporting(&argv, 24, 80, tx, "busy")
            .expect("the stream opens");
    let output = std::mem::replace(&mut adopted.output, Box::new(std::iter::empty()));
    let (chunks_tx, chunks) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for chunk in output {
            if chunks_tx.send(format!("{chunk:?}")).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + BOUND;
    let notice = loop {
        adopted
            .input
            .write_all(&vec![b'x'; 256 << 10])
            .expect("a refusal is no error");
        if let Ok(notice) = notices.try_recv() {
            break notice;
        }
        assert!(Instant::now() < deadline, "no notice");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(notice, "input dropped: busy isn't reading");
    let drawn: Vec<String> = chunks.try_iter().collect();
    assert!(
        drawn.iter().all(|chunk| !chunk.contains("input dropped")),
        "the notice reached the grid: {drawn:?}"
    );
}

fn dirty_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().expect("repo");
    let git = |args: &[&str]| {
        let mut command = Process::new("git");
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_PREFIX",
            "GIT_NAMESPACE",
        ] {
            command.env_remove(var);
        }
        let status = command
            .args(args)
            .current_dir(repo.path())
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(repo.path().join("file"), "x").unwrap();
    repo
}

#[test]
fn a_fleet_row_elsewhere_is_not_examined_by_git() {
    let repo = dirty_repo();
    let mut elsewhere = row("on-fleet", "fleet", repo.path());
    elsewhere.remote_host = Some("devbox".into());
    let (tx, rx) = std::sync::mpsc::channel();
    let mut store = SnapshotStore::with_source(Box::new(Fed(rx)), &Default::default());
    tx.send(SourceRead {
        harnesses: None,
        hosts: None,
        sessions: vec![elsewhere, row("local", "tmux", repo.path())],
        error: None,
        removed: Vec::new(),
        fleets: Vec::new(),
    })
    .unwrap();
    until("the local row has its git state", || {
        store.refresh_if_due();
        store
            .current()
            .session("local:local")
            .is_some_and(|r| r.git.is_some())
    });
    assert_eq!(store.current().session("local:on-fleet").unwrap().git, None);
}

#[test]
fn a_fleet_row_elsewhere_is_not_diffed_here() {
    use thurbox::kernel::diff::{Diff, DiffStore};
    let repo = dirty_repo();
    let mut elsewhere = row("on-fleet", "fleet", repo.path());
    elsewhere.remote_host = Some("devbox".into());
    let mut diffs = DiffStore::new();
    diffs.request_row(&elsewhere);
    until("the diff is answered", || {
        diffs.poll();
        !matches!(diffs.get("local:on-fleet"), Some(Diff::Pending) | None)
    });
    match diffs.get("local:on-fleet") {
        Some(Diff::Failed(why)) => assert!(why.contains("devbox"), "{why}"),
        other => panic!("diffed here: {other:?}"),
    }
}

#[test]
fn thurbox_starts_no_fleet_up_and_says_which_command_does() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::initialized(bin);
    std::env::set_var("FLEET_CONFIG", fleet.root.path().join("fleet.toml"));
    fleet.apply(json!([task("alpha")]));
    let mut store = store_of(FleetWatch::spawn(link(&fleet.program)));
    until("the Task is a row", || {
        names(&mut store).contains(&"alpha".to_string())
    });
    until("the Fleet says how to start its manager", || {
        store.refresh_if_due();
        store.current().fleets.first().is_some_and(|f| {
            f.state == thurbox::kernel::snapshot::FleetState::Down
                && f.why.as_deref()
                    == Some(
                        format!(
                            "Fleet not running · {}",
                            link(&fleet.program).start_manager(&json!({"supervisor": null}))
                        )
                        .as_str(),
                    )
        })
    });
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(fleet.manager(), None);

    fleet.up();
    until("the Fleet is up", || {
        store.refresh_if_due();
        store.current().fleets.first().is_some_and(|f| {
            f.state == thurbox::kernel::snapshot::FleetState::Up && f.why.is_none()
        })
    });
}

struct Sockets(PathBuf);

impl Sockets {
    fn new() -> Sockets {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
            .unwrap_or_else(tmux_server::short_temp_dir);
        let dir = base.join(format!("tfp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("socket dir");
        Sockets(dir)
    }
}

impl Drop for Sockets {
    fn drop(&mut self) {
        let _ = Process::new("tmux")
            .env("TMUX_TMPDIR", &self.0)
            .env_remove("TMUX")
            .args(["-L", "runtime-mux", "kill-server"])
            .output();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_fleet_session_has_a_terminal_pane_through_fleet_attach() {
    let Some(bin) = fleet_bin() else { return };
    let runtime_mux = bin.with_file_name("runtime-mux");
    if !runtime_mux.is_file() || !bin.with_file_name("workspace-git").is_file() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no runtime-mux or workspace-git binary beside fleet in CI, where this test must run"
        );
        eprintln!(
            "skipping: build runtime-mux and workspace-git (`cargo build -p runtime-mux -p workspace-git`)"
        );
        return;
    }
    if thurbox::paths::resolve_on_path("tmux").is_none() {
        eprintln!("skipping: tmux is not installed");
        return;
    }
    let sockets = Sockets::new();
    let fleet = Fleet::with(
        bin,
        &format!(
            "[runtimes.mux]\nprogram = '{}'\ncallTimeoutMs = 10000\n",
            runtime_mux.display()
        ),
        &format!("TMUX_TMPDIR='{}'", sockets.0.display()),
    );
    let harness_dir = fleet.root.path().join("bin");
    std::fs::create_dir_all(&harness_dir).expect("bin");
    let harness = harness_dir.join("claude");
    std::fs::write(
        &harness,
        "#!/bin/sh\necho ready-marker\nwhile IFS= read -r l; do echo \"pong-$l\"; done\n",
    )
    .expect("harness");
    make_executable(&harness);
    let work = fleet.root.path().join("work");
    std::fs::create_dir_all(&work).expect("work");
    let mut t1 = task("t1");
    t1["spec"]["workspace"] = json!([format!("file://{}", work.display())]);
    t1["spec"]["dispatch"] = json!(true);
    fleet.apply(t1);
    fleet.run(&["reconcile"]).ok();

    let mut store = store_over(&fleet);
    until("the Task has its session", || {
        store.refresh_if_due();
        store
            .current()
            .session("local:t1")
            .is_some_and(|row| row.key.is_some())
    });
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let mut terminals = thurbox::kernel::terminal::Terminals::with_registry(
        std::sync::Arc::new(thurbox::backend::wiring::local_only(&Default::default())),
        &Default::default(),
    );
    terminals.attach_fleet_through(link(&fleet.program));
    let mut screen = |terminals: &mut thurbox::kernel::terminal::Terminals| {
        store.refresh_if_due();
        terminals.sync(store.current(), 24, 80);
        if let Some(failure) = terminals.failure("local:t1") {
            eprintln!("attach: {failure}");
        }
        terminals.visible_text("local:t1").unwrap_or_default()
    };
    until("the pane shows the agent's screen", || {
        screen(&mut terminals).contains("ready-marker")
    });
    assert!(
        terminals.send("local:t1", b"ping\r".to_vec()),
        "the pane takes input"
    );
    until("the agent answers what was typed", || {
        screen(&mut terminals).contains("pong-ping")
    });
}

const PAUSING_CLAUDE: &str = r#"#!/bin/bash
case " $* " in
  *" --resume "*) echo resumed-marker; fleet signal working ;;
  *) echo fresh-marker; fleet signal idle ;;
esac
while IFS= read -r line; do
  text=$line
  while IFS= read -r -t 0.5 more; do text=$text$'\n'$more; done
  text=$(printf '%s' "$text" | tr -d '\033' | sed 's/\[20[01]~//g')
  json=$(printf '%s' "$text" | awk 'BEGIN { ORS = "" } { gsub(/\\/, "\\\\"); gsub(/"/, "\\\""); if (NR > 1) print "\\n"; print }')
  fleet signal prompt "{\"prompt\":\"$json\",\"session_id\":\"conv-1\"}"
  fleet signal idle
done
"#;

const START_TO_PANE: Duration = Duration::from_secs(10);

fn paused_session() -> Option<PausedSession> {
    let bin = fleet_bin()?;
    let runtime_mux = bin.with_file_name("runtime-mux");
    if !runtime_mux.is_file() || !bin.with_file_name("workspace-git").is_file() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no runtime-mux or workspace-git binary beside fleet in CI, where this test must run"
        );
        eprintln!(
            "skipping: build runtime-mux and workspace-git (`cargo build -p runtime-mux -p workspace-git`)"
        );
        return None;
    }
    if thurbox::paths::resolve_on_path("tmux").is_none() {
        eprintln!("skipping: tmux is not installed");
        return None;
    }
    let sockets = Sockets::new();
    let fleet = Fleet::with(
        bin.clone(),
        &format!(
            "[runtimes.mux]\nprogram = '{}'\ncallTimeoutMs = 10000\n",
            runtime_mux.display()
        ),
        &format!("TMUX_TMPDIR='{}'", sockets.0.display()),
    );
    let bin_dir = fleet.root.path().join("bin");
    std::fs::create_dir_all(&bin_dir).expect("bin");
    std::os::unix::fs::symlink(&bin, bin_dir.join("fleet")).expect("fleet on the agent's PATH");
    std::fs::write(bin_dir.join("claude"), PAUSING_CLAUDE).expect("harness");
    make_executable(&bin_dir.join("claude"));
    let work = fleet.root.path().join("work");
    std::fs::create_dir_all(&work).expect("work");
    let mut t1 = task("t1");
    t1["spec"]["harness"] = json!("claude");
    t1["spec"]["workspace"] = json!([format!("file://{}", work.display())]);
    t1["spec"]["dispatch"] = json!(true);
    t1["spec"]["configRef"] = json!({"name": "pausing"});
    fleet.apply(json!([
        {"apiVersion": "fleet/v1alpha1", "kind": "TaskConfig",
         "metadata": {"name": "pausing"}, "spec": {"pauseAfterMs": 1}},
        t1,
    ]));

    fleet.up();
    let store = store_of(FleetWatch::spawn(link(&fleet.program)));
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut terminals = {
        let _entered = runtime.enter();
        thurbox::kernel::terminal::Terminals::with_registry(
            std::sync::Arc::new(thurbox::backend::wiring::local_only(&Default::default())),
            &Default::default(),
        )
    };
    terminals.attach_fleet_through(link(&fleet.program));
    let mut session = PausedSession {
        _sockets: sockets,
        fleet,
        store,
        terminals,
        runtime,
    };
    let deadline = Instant::now() + BOUND;
    while !session
        .frame()
        .0
        .is_some_and(|row| row.status == thurbox::session::SessionState::Stopped)
        || session.terminals.failure("local:t1")
            != Some("the session is paused: start it to resume its agent")
    {
        assert!(
            Instant::now() < deadline,
            "never paused with its pane saying why: {:?}; Task status: {:#}",
            session.terminals.failure("local:t1"),
            session
                .fleet
                .get("t1")
                .map(|t| t["status"].clone())
                .unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(session)
}

struct PausedSession {
    _sockets: Sockets,
    fleet: Fleet,
    store: SnapshotStore,
    terminals: thurbox::kernel::terminal::Terminals,
    runtime: tokio::runtime::Runtime,
}

impl PausedSession {
    fn frame(&mut self) -> (Option<thurbox::kernel::snapshot::SessionRow>, String) {
        let _entered = self.runtime.enter();
        self.store.refresh_if_due();
        self.terminals.sync(self.store.current(), 24, 80);
        let row = self.store.current().session("local:t1").cloned();
        (
            row,
            self.terminals.visible_text("local:t1").unwrap_or_default(),
        )
    }

    fn start(&self) -> std::thread::JoinHandle<Result<(), String>> {
        let program = self.fleet.program.clone();
        std::thread::spawn(move || {
            run_command(
                &mut fleet_bus(&program),
                Command::Start {
                    session: "t1".into(),
                },
            )
        })
    }
}

#[test]
fn starting_a_paused_session_shows_its_resumed_agent_in_the_running_interface() {
    use thurbox::session::SessionState;
    let Some(mut session) = paused_session() else {
        return;
    };

    let started = Instant::now();
    let start = session.start();
    let mut running = None;
    let mut start_returned = None;
    let shown = loop {
        let (row, text) = session.frame();
        if running.is_none() && row.is_some_and(|row| row.status != SessionState::Stopped) {
            running = Some(started.elapsed());
        }
        if start_returned.is_none() && start.is_finished() {
            start_returned = Some(started.elapsed());
        }
        if text.contains("resumed-marker") {
            break started.elapsed();
        }
        assert!(
            started.elapsed() < BOUND,
            "the resumed agent never reached the pane: {:?}; Task status: {:#}",
            session.terminals.failure("local:t1"),
            session.fleet.get("t1").expect("the Task")["status"]
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    start.join().unwrap().expect("start");
    eprintln!(
        "start returned after {start_returned:?}, the row ran after {running:?}, the pane showed the resumed agent after {shown:?}"
    );
    assert!(
        shown < START_TO_PANE,
        "the pane showed the resumed agent {shown:?} after Start, past {START_TO_PANE:?}: start returned after {start_returned:?}, the row ran after {running:?}"
    );
}

#[test]
fn a_shell_asked_for_on_a_paused_session_opens_once_start_resumes_it() {
    let Some(mut session) = paused_session() else {
        return;
    };
    let row = session.frame().0.expect("the paused row");

    assert_eq!(
        session
            .terminals
            .open_shell(&row, 24, 80)
            .expect("a shell is asked for on a paused session"),
        thurbox::kernel::terminal::ShellOpening::AfterStart,
        "the shell waits for the Start the interface dispatches"
    );
    session.terminals.start_requested("local:t1");
    let start = session.start();

    let shell = thurbox::kernel::terminal::shell_surface("local:t1");
    let deadline = Instant::now() + BOUND;
    while !session.terminals.has_shell("local:t1") {
        session.frame();
        assert!(
            Instant::now() < deadline,
            "the shell never opened: {:?}; Task status: {:#}",
            session.terminals.failure("local:t1"),
            session.fleet.get("t1").expect("the Task")["status"]
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    start.join().unwrap().expect("start");
    assert!(
        session
            .terminals
            .send(&shell, b"echo shell-$((6*7))\r".to_vec()),
        "the shell takes input"
    );
    until("the shell answers", || {
        session.frame();
        session
            .terminals
            .visible_text(&shell)
            .is_some_and(|text| text.contains("shell-42"))
    });
}

#[test]
fn an_interactive_rows_status_follows_its_agents_hooks() {
    use thurbox::session::SessionState;
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin.clone());
    let mut t = task("alpha");
    t["spec"].as_object_mut().unwrap().remove("brief");
    t["spec"]["dispatch"] = json!(true);
    fleet.apply(json!([t]));
    fleet.run(&["reconcile"]).ok();
    let key = fleet.get("alpha").expect("the Task")["status"]["session"]["key"]
        .as_str()
        .expect("a session key")
        .to_string();
    let file = fleet.data().join("signals").join(format!("{key}.jsonl"));
    let signal = |state: &str| {
        let ran = Process::new(&bin)
            .args(["signal", state])
            .env("FLEET_SIGNAL_FILE", &file)
            .stdin(std::process::Stdio::null())
            .status()
            .expect("fleet signal");
        assert!(ran.success());
        fleet.run(&["reconcile"]).ok();
    };
    let mut store = store_over(&fleet);
    let status = |store: &mut SnapshotStore| {
        store.refresh_if_due();
        store.current().session("local:alpha").map(|row| row.status)
    };
    signal("idle");
    until("the row is idle", || {
        status(&mut store) == Some(SessionState::Idle)
    });
    signal("working");
    until("the row works", || {
        status(&mut store) == Some(SessionState::Working)
    });
    signal("idle");
    until("the row is idle again", || {
        status(&mut store) == Some(SessionState::Idle)
    });
}

#[test]
fn an_interactive_rows_status_shows_working_attention_and_idle() {
    use thurbox::session::SessionState;
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin.clone());
    let mut t = task("alpha");
    t["spec"].as_object_mut().unwrap().remove("brief");
    t["spec"]["dispatch"] = json!(true);
    fleet.apply(json!([t]));
    fleet.run(&["reconcile"]).ok();
    let key = fleet.get("alpha").expect("the Task")["status"]["session"]["key"]
        .as_str()
        .expect("a session key")
        .to_string();
    let file = fleet.data().join("signals").join(format!("{key}.jsonl"));
    let signal = |state: &str| {
        let ran = Process::new(&bin)
            .args(["signal", state])
            .env("FLEET_SIGNAL_FILE", &file)
            .stdin(std::process::Stdio::null())
            .status()
            .expect("fleet signal");
        assert!(ran.success());
        fleet.run(&["reconcile"]).ok();
    };
    let mut store = store_over(&fleet);
    let status = |store: &mut SnapshotStore| {
        store.refresh_if_due();
        store.current().session("local:alpha").map(|row| row.status)
    };
    signal("working");
    until("the row works", || {
        status(&mut store) == Some(SessionState::Working)
    });
    signal("blocked");
    until("the row waits on a person", || {
        status(&mut store) == Some(SessionState::Blocked)
    });
    signal("idle");
    until("the row is idle", || {
        status(&mut store) == Some(SessionState::Idle)
    });
}

#[test]
fn a_concluded_task_fleet_paused_is_a_stopped_row_that_start_resumes() {
    use thurbox::session::SessionState;
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin.clone());
    let mut t = task("alpha");
    t["spec"]["dispatch"] = json!(true);
    t["spec"]["configRef"] = json!({"name": "pausing"});
    fleet.apply(json!([
        {"apiVersion": "fleet/v1alpha1", "kind": "TaskConfig",
         "metadata": {"name": "pausing"}, "spec": {"pauseAfterMs": 600_000}},
        t,
    ]));
    fleet.run(&["reconcile"]).ok();
    fleet
        .run(&[
            "result",
            "alpha",
            "--generation",
            "1",
            "--outcome",
            "shipped",
        ])
        .ok();
    fleet.run(&["reconcile"]).ok();
    let key = fleet.get("alpha").expect("the Task")["status"]["session"]["key"]
        .as_str()
        .expect("a session key")
        .to_string();
    let ran = Process::new(&bin)
        .args(["signal", "idle"])
        .env(
            "FLEET_SIGNAL_FILE",
            fleet.data().join("signals").join(format!("{key}.jsonl")),
        )
        .stdin(Stdio::null())
        .status()
        .expect("fleet signal");
    assert!(ran.success());
    fleet.run(&["reconcile"]).ok();
    let object = fleet.data().join("objects/Task/alpha.json");
    let mut stored: Value =
        serde_json::from_slice(&std::fs::read(&object).expect("the Task's file")).unwrap();
    assert!(stored["status"]["idleSince"].is_u64(), "{stored:#}");
    stored["status"]["idleSince"] = json!(0);
    std::fs::write(&object, stored.to_string()).expect("idle long enough");
    fleet.run(&["reconcile"]).ok();
    let mut stored: Value =
        serde_json::from_slice(&std::fs::read(&object).expect("the Task's file")).unwrap();
    stored["status"]["sessionCheckedAt"] = json!(0);
    std::fs::write(&object, stored.to_string()).expect("a session recheck due");
    fleet.run(&["reconcile"]).ok();
    let paused = fleet.get("alpha").expect("the Task")["status"].clone();
    assert_eq!(paused["phase"], "Concluded", "{paused:#}");
    assert_eq!(paused["sessionState"], "Idle", "{paused:#}");
    assert!(
        paused["conditions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "Paused" && c["status"] == "True" && c["reason"] == "Idle"),
        "{paused:#}"
    );

    let mut store = store_over(&fleet);
    let row = |store: &mut SnapshotStore| {
        store.refresh_if_due();
        store.current().session("local:alpha").cloned()
    };
    until("the row is read", || row(&mut store).is_some());
    let napping = row(&mut store).unwrap();
    assert_eq!(
        (
            napping.status,
            napping.stopped,
            napping.state_why.as_deref()
        ),
        (SessionState::Stopped, true, Some("paused · idle")),
        "Task status: {paused:#}"
    );

    let manager = std::thread::spawn({
        let program = fleet.program.clone();
        move || {
            let deadline = Instant::now() + BOUND;
            while Instant::now() < deadline {
                let _ = Process::new(&program)
                    .arg("reconcile")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let task = Process::new(&program)
                    .args(["get", "task", "alpha"])
                    .output()
                    .expect("fleet get");
                let task: Value = serde_json::from_slice(&task.stdout).unwrap_or_default();
                if task["status"]["conditions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|c| c["type"] == "Paused" && c["status"] == "False")
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
    let started = run_command(
        &mut fleet_bus(&fleet.program),
        Command::Start {
            session: "alpha".into(),
        },
    );
    if let Err(e) = started {
        assert!(e.contains("offers no live view"), "start: {e}");
    }
    manager.join().unwrap();
    until("the row is no longer stopped", || {
        row(&mut store).is_some_and(|row| row.status != SessionState::Stopped && !row.stopped)
    });
}

const CLAUDE_THAT_CAN_BREAK: &str = r#"#!/bin/sh
[ -e "$PWD/broken" ] && exit 1
fleet signal idle
while IFS= read -r line; do
  fleet signal prompt '{"prompt":"x","session_id":"conv-1"}'
  fleet signal idle
done
"#;

impl Fleet {
    fn skip_revive_wait(&self, name: &str) {
        let path = self.data().join(format!("objects/Task/{name}.json"));
        let mut stored: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("the Task's file")).unwrap();
        if stored["status"]["notBefore"].is_u64() {
            stored["status"]["notBefore"] = json!(0);
            std::fs::write(&path, stored.to_string()).expect("a revive due");
        }
    }
}

#[test]
fn after_a_reboot_only_the_session_fleet_revives_reads_as_restoring() {
    use thurbox::kernel::snapshot::Recovery;
    let Some(bin) = fleet_bin() else { return };
    let runtime_mux = bin.with_file_name("runtime-mux");
    if !runtime_mux.is_file()
        || !bin.with_file_name("workspace-git").is_file()
        || thurbox::paths::resolve_on_path("tmux").is_none()
    {
        assert!(
            std::env::var_os("CI").is_none(),
            "no tmux, runtime-mux or workspace-git in CI, where this test must run"
        );
        eprintln!("skipping: needs tmux and `cargo build -p runtime-mux -p workspace-git`");
        return;
    }
    let sockets = Sockets::new();
    let fleet = Fleet::with(
        bin.clone(),
        &format!(
            "[runtimes.mux]\nprogram = '{}'\ncallTimeoutMs = 10000\n",
            runtime_mux.display()
        ),
        &format!("TMUX_TMPDIR='{}'", sockets.0.display()),
    );
    let bin_dir = fleet.root.path().join("bin");
    std::fs::create_dir_all(&bin_dir).expect("bin");
    std::os::unix::fs::symlink(&bin, bin_dir.join("fleet")).expect("fleet on PATH");
    std::fs::write(bin_dir.join("claude"), CLAUDE_THAT_CAN_BREAK).expect("harness");
    make_executable(&bin_dir.join("claude"));

    let names = ["returns", "unsaved", "parked"];
    let work = |name: &str| fleet.root.path().join("work").join(name);
    let applied = |name: &str, dispatch: bool| {
        let mut task = task(name);
        task["spec"]["workspace"] = json!([format!("file://{}", work(name).display())]);
        task["spec"]["dispatch"] = json!(dispatch);
        task
    };
    for name in names {
        std::fs::create_dir_all(work(name)).expect("work");
        fleet.apply(applied(name, true));
    }
    let status = |name: &str| fleet.get(name).expect("the Task")["status"].clone();
    until("every agent runs", || {
        fleet.run(&["reconcile"]).ok();
        names
            .iter()
            .all(|name| status(name)["agentState"] == "idle")
    });
    fleet.apply(applied("parked", false));

    for name in ["returns", "unsaved"] {
        std::fs::write(work(name).join("broken"), "").expect("broken");
    }
    Process::new("tmux")
        .env("TMUX_TMPDIR", &sockets.0)
        .env_remove("TMUX")
        .args(["-L", "runtime-mux", "kill-server"])
        .output()
        .expect("tmux");
    for entry in std::fs::read_dir(&sockets.0).expect("socket dir") {
        std::fs::remove_dir_all(entry.expect("entry").path()).expect("tmux's directory");
    }

    let mut store = store_over(&fleet);
    let mut recovery = |name: &str| {
        store.refresh_if_due();
        store
            .current()
            .session(&format!("local:{name}"))
            .and_then(|row| row.recovery)
    };
    until("one session cannot be resumed", || {
        fleet.skip_revive_wait("unsaved");
        fleet.run(&["reconcile"]).ok();
        recovery("unsaved") == Some(Recovery::CannotResume)
    });
    assert_eq!(recovery("parked"), Some(Recovery::Held));
    assert_eq!(
        recovery("returns"),
        Some(Recovery::Waiting),
        "no manager runs"
    );

    fleet.up();
    until("the manager is seen to run", || {
        recovery("returns") == Some(Recovery::Restoring)
    });
    let torn = fleet.data().join("objects/Task/torn.json");
    std::fs::write(&torn, "{").expect("a torn record");
    until("the unreadable record is seen", || {
        recovery("returns") == Some(Recovery::Waiting)
    });
    std::fs::remove_file(&torn).expect("mended");
    until("every record can be read again", || {
        recovery("returns") == Some(Recovery::Restoring)
    });
    std::fs::remove_file(work("returns").join("broken")).expect("mended");
    until("the session is back", || recovery("returns").is_none());
    let conditions = &status("returns")["conditions"];
    assert!(
        conditions
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "SessionLost" && c["status"] == "False"),
        "{conditions:#}"
    );
    assert_eq!(recovery("unsaved"), Some(Recovery::CannotResume));
    assert_eq!(recovery("parked"), Some(Recovery::Held));
}

#[test]
fn the_link_reaches_a_fleet_over_ssh() {
    use thurbox::fleet_link::FleetLink;
    use thurbox::session::settings::{FleetDef, FleetTransport};
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    let root = fleet.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let log = root.join("ssh.log");
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2 ;; *) break ;; esac; done\n\
             [ \"$1\" = devbox ] || exit 255\n\
             shift\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             eval \"exec $*\"\n",
            log = log.display()
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let _path = fake_ssh_first(&ssh_bin);

    let link = FleetLink::of(
        "devbox",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "devbox".into(),
                ssh_opts: Vec::new(),
            },
            program: fleet.program.to_string_lossy().into_owned(),
            config: None,
        },
    );
    link.run(
        &["apply", "--create-only", "-f", "-"],
        Some(&task("remote").to_string()),
    )
    .expect("apply over ssh");
    let text = "it's \"done\"; $HOME `x` | y";
    link.run(&["send", "remote", text], None)
        .expect("send over ssh");
    let got = link
        .command(&["get", "task", "remote"])
        .stdin(Stdio::null())
        .output()
        .expect("get over ssh");
    assert_eq!(got.status.code(), Some(0));
    let task: Value = serde_json::from_slice(&got.stdout).expect("JSON over ssh");
    assert_eq!(task["status"]["inbox"][0]["text"], text, "{task:#}");
    let gone = link
        .command(&["get", "task", "absent"])
        .stdin(Stdio::null())
        .output()
        .expect("get over ssh");
    assert_eq!(gone.status.code(), Some(3), "not found, through ssh");
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    assert_eq!(calls.lines().count(), 4, "{calls}");
    assert!(
        calls
            .lines()
            .all(|call| call.starts_with(&*fleet.program.to_string_lossy())),
        "{calls}"
    );
}

#[test]
fn doctor_reports_each_listed_fleet() {
    let Some(bin) = fleet_bin() else { return };
    let laptop = Fleet::new(bin.clone());
    let remote = Fleet::new(bin.clone());
    let root = laptop.root.path();
    let box_root = remote.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let log = root.join("ssh.log");
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o|-p) shift 2 ;; -*) shift ;; *) break ;; esac; done\n\
             dest=$1; shift\n\
             printf '%s %s\\n' \"$dest\" \"$*\" >> '{log}'\n\
             case \"$dest\" in\n\
             box) exec env -i HOME='{b}' TMPDIR='{b}/tmp' PATH='{p}' sh -c \"exec $*\" ;;\n\
             *) echo \"ssh: connect to host $dest port 22: Connection refused\" >&2; exit 255 ;;\n\
             esac\n",
            p = tmux_server::system_path(),
            log = log.display(),
            b = box_root.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let config_dir = root.join("thurbox-config");
    std::fs::write(
        config_dir.join("settings.toml"),
        format!(
            "[fleets.laptop]\nprogram = '{laptop}'\n\n\
             [fleets.box]\ntransport = {{ ssh = \"box\" }}\nprogram = '{bin}'\nconfig = '{config}'\n\n\
             [fleets.gpu]\ntransport = {{ ssh = \"gpu\", ssh_opts = [\"-p\", \"2222\"] }}\n",
            laptop = laptop.program.display(),
            bin = bin.display(),
            config = box_root.join("fleet.toml").display(),
        ),
    )
    .expect("settings");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = vec![ssh_bin];
    dirs.extend(std::env::split_paths(&path));
    let out = Process::new(env!("CARGO_BIN_EXE_thurbox-cli"))
        .args(["--json", "doctor"])
        .env("PATH", std::env::join_paths(dirs).expect("PATH"))
        .env("THURBOX_CONFIG_DIR", &config_dir)
        .env("THURBOX_DATA_DIR", root.join("thurbox-data"))
        .stdin(Stdio::null())
        .output()
        .expect("doctor");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
    let fleets = report["fleets"].as_array().expect("fleets");
    let names: Vec<&str> = fleets.iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(names, ["box", "gpu", "laptop"], "{report:#}");
    let fleet = |name: &str| fleets.iter().find(|f| f["name"] == name).unwrap();
    assert!(fleet("box")["version"].is_string(), "{report:#}");
    assert!(fleet("box")["unreachable"].is_null(), "{report:#}");
    assert!(fleet("laptop")["version"].is_string(), "{report:#}");
    assert!(
        fleet("gpu")["unreachable"]
            .as_str()
            .is_some_and(|why| why.contains("Connection refused")),
        "{report:#}"
    );
    assert_eq!(fleet("box")["in_force"], true, "{report:#}");
    assert_eq!(fleet("laptop")["in_force"], false, "{report:#}");
    let check = |key: &str, fleet: &str| {
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["key"] == key && c["fleet"] == fleet)
            .unwrap_or_else(|| panic!("no {key} check of {fleet}: {report:#}"))
            .clone()
    };
    assert_eq!(check("fleet", "box")["level"], "ok", "{report:#}");
    assert_eq!(check("fleet", "laptop")["level"], "ok", "{report:#}");
    assert_eq!(check("fleet", "gpu")["level"], "warn", "{report:#}");
    assert!(
        check("fleet-manager", "box")["fix"]
            .as_str()
            .is_some_and(|d| d == "fleet service install --now on that machine"),
        "{report:#}"
    );
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    assert!(
        calls.lines().any(|call| call
            == format!(
                "box {} --config {} version --json",
                bin.display(),
                box_root.join("fleet.toml").display()
            )),
        "{calls}"
    );
    assert_eq!(
        calls.lines().filter(|c| c.starts_with("gpu ")).count(),
        1,
        "{calls}"
    );
}

#[test]
fn every_listed_fleet_is_followed_in_one_list() {
    use thurbox::fleet_link::FleetLink;
    use thurbox::kernel::snapshot::fleet::FleetWatches;
    use thurbox::session::settings::{FleetDef, FleetTransport};
    use thurbox::session::SessionState;
    let Some(bin) = fleet_bin() else { return };
    let laptop = Fleet::new(bin.clone());
    let remote = Fleet::new(bin.clone());
    laptop.apply(json!([task("review")]));
    remote.apply(json!([task("review"), task("audit")]));
    let root = laptop.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let down = root.join("box-down");
    let pids = root.join("ssh.pids");
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2 ;; *) break ;; esac; done\n\
             [ \"$1\" = box ] && [ ! -e '{down}' ] || {{ echo 'ssh: connect to host box port 22: No route to host' >&2; exit 255; }}\n\
             shift\n\
             echo $$ >> '{pids}'\n\
             eval \"exec $*\"\n",
            down = down.display(),
            pids = pids.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let _path = fake_ssh_first(&ssh_bin);

    let local = FleetLink::of(
        "laptop",
        &FleetDef {
            program: laptop.program.to_string_lossy().into_owned(),
            ..FleetDef::default()
        },
    );
    let over_ssh = FleetLink::of(
        "box",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "box".into(),
                ssh_opts: Vec::new(),
            },
            program: remote.program.to_string_lossy().into_owned(),
            config: None,
        },
    );
    let soon = thurbox::kernel::snapshot::fleet::Cadence {
        retry: Duration::from_millis(200),
        ..Default::default()
    };
    let source = FleetWatches::new(
        "box",
        vec![
            FleetWatch::spawn_every(over_ssh, soon),
            FleetWatch::spawn(local),
        ],
    );
    let mut store = SnapshotStore::with_source(Box::new(source), &Default::default());
    let ids = |store: &mut SnapshotStore| {
        store.refresh_if_due();
        let mut ids: Vec<String> = store
            .current()
            .sessions
            .iter()
            .map(|row| row.id.clone())
            .collect();
        ids.sort();
        ids
    };
    until("both Fleets' Tasks are rows", || {
        ids(&mut store) == ["box:audit", "box:review", "laptop:review"]
    });
    let row = |store: &SnapshotStore, id: &str| store.current().session(id).cloned().unwrap();
    assert_eq!(row(&store, "box:review").fleet(), Some("box"));
    assert_eq!(row(&store, "box:review").name, "review");
    assert_eq!(row(&store, "laptop:review").fleet(), Some("laptop"));
    assert_eq!(
        row(&store, "box:review").remote_host.as_deref(),
        Some("box")
    );
    assert_eq!(row(&store, "laptop:review").remote_host, None);

    std::fs::write(&down, "").expect("down");
    for pid in std::fs::read_to_string(&pids).expect("pids").lines() {
        let _ = Process::new("kill").arg(pid).status();
    }
    until("box's rows are marked unreachable", || {
        store.refresh_if_due();
        store.current().session("box:review").map(|r| r.status) == Some(SessionState::Unreachable)
    });
    assert_eq!(
        ids(&mut store),
        ["box:audit", "box:review", "laptop:review"],
        "no row is dropped"
    );
    assert_eq!(row(&store, "box:audit").status, SessionState::Unreachable);
    assert_ne!(
        row(&store, "laptop:review").status,
        SessionState::Unreachable
    );
    until("the error names box and why it cannot be asked", || {
        store.refresh_if_due();
        store
            .current()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("box: ") && e.contains("No route to host"))
    });
    assert_eq!(
        ids(&mut store),
        ["box:audit", "box:review", "laptop:review"],
        "still no row is dropped"
    );

    std::fs::remove_file(&down).expect("up again");
    until("box's rows are reachable again", || {
        store.refresh_if_due();
        ["box:review", "box:audit"].iter().all(|id| {
            store
                .current()
                .session(id)
                .is_some_and(|r| r.status != SessionState::Unreachable)
        })
    });
    until("the error clears", || {
        store.refresh_if_due();
        store.current().error.is_none()
    });
}

#[test]
fn a_creation_is_awaited_by_its_fleet_qualified_id() {
    use thurbox::fleet_link::FleetLink;
    use thurbox::session::settings::FleetDef;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut store = SnapshotStore::with_source(Box::new(Fed(rx)), &Default::default());
    let fleet_row = |fleet: &str, task: &str| {
        thurbox::kernel::snapshot::fleet::row_of(
            &FleetLink::of(fleet, &FleetDef::default()),
            &json!({"metadata": {"name": task}}),
        )
    };
    tx.send(SourceRead {
        sessions: vec![fleet_row("laptop", "review")],
        ..Default::default()
    })
    .unwrap();
    store.refresh_if_due();
    let bus = CommandBus::fleet(FleetLink::of("box", &FleetDef::default()));
    let id = bus
        .created_id("Review", None)
        .expect("a Fleet bus names what it creates");
    assert_eq!(id, "box:review");
    let several = CommandBus::fleet(thurbox::fleet_link::Fleets::new(
        "laptop",
        vec![
            FleetLink::of("laptop", &FleetDef::default()),
            FleetLink::of("box", &FleetDef::default()),
        ],
    ));
    assert_eq!(
        several.created_id("Review", Some("box")).as_deref(),
        Some("box:review")
    );
    assert_eq!(
        several.created_id("Review", None).as_deref(),
        Some("laptop:review")
    );
    let ticket = store.request_refresh_awaiting(vec![id.clone()]);
    store.refresh_if_due();
    assert!(
        !store.fresh_since(ticket),
        "laptop's session of the same name is not the one created"
    );
    tx.send(SourceRead {
        sessions: vec![fleet_row("laptop", "review"), fleet_row("box", "review")],
        ..Default::default()
    })
    .unwrap();
    store.refresh_if_due();
    assert!(store.fresh_since(ticket));
    assert_eq!(
        store.current().session(&id).and_then(|r| r.fleet()),
        Some("box")
    );
}

#[test]
fn doctor_reports_whether_a_remote_fleets_manager_runs() {
    let Some(bin) = fleet_bin() else { return };
    let remote = Fleet::new(bin.clone());
    let root = remote.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let log = root.join("ssh.log");
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o|-p) shift 2 ;; -*) shift ;; *) break ;; esac; done\n\
             shift\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             exec env -i HOME='{r}' TMPDIR='{r}/tmp' PATH='{p}' sh -c \"exec $*\"\n",
            p = tmux_server::system_path(),
            log = log.display(),
            r = root.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let config_dir = root.join("thurbox-config");
    std::fs::write(
        config_dir.join("settings.toml"),
        format!(
            "[fleets.box]\ntransport = {{ ssh = \"box\" }}\nprogram = '{bin}'\nconfig = '{config}'\n",
            bin = bin.display(),
            config = root.join("fleet.toml").display(),
        ),
    )
    .expect("settings");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = vec![ssh_bin];
    dirs.extend(std::env::split_paths(&path));
    let path = std::env::join_paths(dirs).expect("PATH");
    let manager = || {
        let out = Process::new(env!("CARGO_BIN_EXE_thurbox-cli"))
            .args(["--json", "doctor"])
            .env("PATH", &path)
            .env("THURBOX_CONFIG_DIR", &config_dir)
            .env("THURBOX_DATA_DIR", root.join("thurbox-data"))
            .stdin(Stdio::null())
            .output()
            .expect("doctor");
        let report: Value = serde_json::from_slice(&out.stdout).expect("doctor JSON");
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["key"] == "fleet-manager" && c["fleet"] == "box")
            .unwrap_or_else(|| panic!("no fleet-manager check: {report:#}"))
            .clone()
    };

    let down = manager();
    assert_eq!(down["level"], "fail", "{down:#}");
    let detail = down["detail"].as_str().unwrap();
    assert!(detail.contains("manager not running"), "{detail}");
    let fix = down["fix"].as_str().unwrap_or_default();
    assert_eq!(fix, "fleet service install --now on that machine", "{fix}");
    assert!(!detail.contains("cannot tell"), "{detail}");
    assert_eq!(remote.manager(), None, "doctor started no manager");

    let mut unit = Process::new(&remote.program)
        .arg("up")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("fleet up");
    until("box's manager holds the lease", || {
        remote.manager().is_some()
    });
    let up = manager();
    assert_eq!(up["level"], "ok", "{up:#}");
    assert!(
        up["detail"]
            .as_str()
            .is_some_and(|d| d.contains("manager running")),
        "{up:#}"
    );
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    assert!(
        !calls
            .lines()
            .any(|c| c.ends_with(" up") || c.contains(" up ")),
        "{calls}"
    );
    let _ = unit.kill();
    let _ = unit.wait();
}

#[test]
fn each_command_goes_to_its_sessions_fleet() {
    use thurbox::fleet_link::{FleetLink, Fleets};
    use thurbox::session::settings::{FleetDef, FleetTransport};
    let Some(bin) = fleet_bin() else { return };
    let laptop = Fleet::new(bin.clone());
    let remote = Fleet::new(bin.clone());
    laptop.apply(json!([task("review")]));
    remote.apply(json!([task("review")]));
    let root = laptop.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let down = root.join("box-down");
    let log = root.join("ssh.log");
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2 ;; *) break ;; esac; done\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             [ \"$1\" = box ] && [ ! -e '{down}' ] || {{ echo 'ssh: connect to host box port 22: No route to host' >&2; exit 255; }}\n\
             shift\n\
             eval \"exec $*\"\n",
            down = down.display(),
            log = log.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let _path = fake_ssh_first(&ssh_bin);

    let local = FleetLink::of(
        "laptop",
        &FleetDef {
            program: laptop.program.to_string_lossy().into_owned(),
            ..FleetDef::default()
        },
    );
    let over_ssh = FleetLink::of(
        "box",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "box".into(),
                ssh_opts: Vec::new(),
            },
            program: remote.program.to_string_lossy().into_owned(),
            config: None,
        },
    );
    let mut bus = CommandBus::fleet(Fleets::new("laptop", vec![local, over_ssh]));
    run_command(
        &mut bus,
        Command::Send {
            session: "box:review".into(),
            text: "for box only".into(),
        },
    )
    .expect("send to box");
    let inbox = |fleet: &Fleet| fleet.get("review").unwrap()["status"]["inbox"].clone();
    assert_eq!(
        inbox(&remote)[0]["text"],
        "for box only",
        "{:#}",
        inbox(&remote)
    );
    assert!(
        inbox(&laptop).as_array().is_none_or(|i| i.is_empty()),
        "{:#}",
        inbox(&laptop)
    );
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    assert!(
        calls
            .lines()
            .any(|call| call.starts_with("box ") && call.ends_with("send review 'for box only'")),
        "{calls}"
    );

    run_command(
        &mut bus,
        Command::Rename {
            session: "laptop:review".into(),
            name: "audit".into(),
        },
    )
    .expect("rename on the laptop");
    let label = |fleet: &Fleet| {
        fleet.get("review").unwrap()["metadata"]["labels"]["thurbox.dev/name"].clone()
    };
    assert_eq!(label(&laptop), "audit");
    assert!(label(&remote).is_null(), "box's Task is left alone");

    std::fs::write(&down, "").expect("down");
    let refused = run_command(
        &mut bus,
        Command::Guarded {
            inner: Box::new(Command::Delete {
                session: "box:review".into(),
                force: true,
            }),
            session: "box:review".into(),
            backend_id: None,
            cwd: None,
            member_dirs: Vec::new(),
        },
    )
    .expect_err("box cannot be asked");
    assert!(
        refused.contains("box") && refused.contains("No route to host"),
        "{refused}"
    );
    assert!(remote.get("review").is_some(), "the Task is left alone");
}

#[test]
fn a_remote_fleets_session_pane_works_over_the_link() {
    use thurbox::fleet_link::FleetLink;
    use thurbox::session::settings::{FleetDef, FleetTransport};
    let Some(bin) = fleet_bin() else { return };
    let runtime_mux = bin.with_file_name("runtime-mux");
    if !runtime_mux.is_file() || !bin.with_file_name("workspace-git").is_file() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no runtime-mux or workspace-git binary beside fleet in CI, where this test must run"
        );
        eprintln!(
            "skipping: build runtime-mux and workspace-git (`cargo build -p runtime-mux -p workspace-git`)"
        );
        return;
    }
    if thurbox::paths::resolve_on_path("tmux").is_none() {
        eprintln!("skipping: tmux is not installed");
        return;
    }
    let sockets = Sockets::new();
    let fleet = Fleet::with(
        bin,
        &format!(
            "[runtimes.mux]\nprogram = '{}'\ncallTimeoutMs = 10000\n",
            runtime_mux.display()
        ),
        &format!("TMUX_TMPDIR='{}'", sockets.0.display()),
    );
    let harness_dir = fleet.root.path().join("bin");
    std::fs::create_dir_all(&harness_dir).expect("bin");
    let harness = harness_dir.join("claude");
    std::fs::write(
        &harness,
        "#!/bin/sh\necho ready-marker\nwhile IFS= read -r l; do echo \"pong-$l\"; done\n",
    )
    .expect("harness");
    make_executable(&harness);
    let work = fleet.root.path().join("work");
    std::fs::create_dir_all(&work).expect("work");
    let mut t1 = task("t1");
    t1["spec"]["workspace"] = json!([format!("file://{}", work.display())]);
    t1["spec"]["dispatch"] = json!(true);
    fleet.apply(t1);
    fleet.run(&["reconcile"]).ok();

    let root = fleet.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let (down, log, pids) = (
        root.join("down"),
        root.join("ssh.log"),
        root.join("ssh.pids"),
    );
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2 ;; *) break ;; esac; done\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             [ \"$1\" = box ] && [ ! -e '{down}' ] || {{ echo 'ssh: connect to host box port 22: No route to host' >&2; exit 255; }}\n\
             shift\n\
             echo $$ >> '{pids}'\n\
             eval \"exec $*\"\n",
            down = down.display(),
            log = log.display(),
            pids = pids.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let _path = fake_ssh_first(&ssh_bin);
    let over_ssh = FleetLink::of(
        "box",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "box".into(),
                ssh_opts: Vec::new(),
            },
            program: fleet.program.to_string_lossy().into_owned(),
            config: None,
        },
    );

    let mut store = store_of(FleetWatch::spawn(over_ssh.clone()));
    until("the Task has its session", || {
        store.refresh_if_due();
        store
            .current()
            .session("box:t1")
            .is_some_and(|row| row.key.is_some())
    });
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let mut terminals = thurbox::kernel::terminal::Terminals::with_registry(
        std::sync::Arc::new(thurbox::backend::wiring::local_only(&Default::default())),
        &Default::default(),
    );
    terminals.attach_fleet_through(over_ssh);
    terminals.retry_failed_attaches_after(Duration::from_secs(3));
    let screen = |store: &mut SnapshotStore,
                  terminals: &mut thurbox::kernel::terminal::Terminals| {
        store.refresh_if_due();
        terminals.sync(store.current(), 24, 80);
        terminals.visible_text("box:t1").unwrap_or_default()
    };
    until("the pane shows the agent's screen", || {
        screen(&mut store, &mut terminals).contains("ready-marker")
    });
    assert!(
        terminals.send("box:t1", b"ping\r".to_vec()),
        "the pane takes input"
    );
    until("the agent answers what was typed", || {
        screen(&mut store, &mut terminals).contains("pong-ping")
    });
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    let attached = |calls: &str| calls.lines().filter(|c| c.contains(" attach t1 ")).count();
    assert_eq!(attached(&calls), 1, "{calls}");
    assert!(
        calls
            .lines()
            .any(|c| !c.contains(&*fleet.program.to_string_lossy())),
        "the stream itself ran over ssh: {calls}"
    );

    std::fs::write(&down, "").expect("down");
    for pid in std::fs::read_to_string(&pids).expect("pids").lines() {
        let _ = Process::new("kill").arg(pid).status();
    }
    until("the pane says box cannot be reached", || {
        screen(&mut store, &mut terminals);
        terminals.failure("box:t1").is_some_and(|why| {
            why.contains("the Fleet box cannot be reached") && why.contains("No route to host")
        })
    });
    let asked = || attached(&std::fs::read_to_string(&log).unwrap_or_default());
    let refused_at = asked();
    for _ in 0..20 {
        screen(&mut store, &mut terminals);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(asked(), refused_at, "the attach is not tried again at once");

    std::fs::remove_file(&down).expect("up");
    until("the pane is back", || {
        screen(&mut store, &mut terminals);
        terminals.send("box:t1", b"again\r".to_vec())
    });
    until("the agent answers after the link came back", || {
        screen(&mut store, &mut terminals).contains("pong-again")
    });
}

#[test]
fn a_remote_fleets_companion_shell_opens_on_its_machine_through_fleet_shell() {
    use thurbox::fleet_link::FleetLink;
    use thurbox::session::settings::{FleetDef, FleetTransport};
    let Some(bin) = fleet_bin() else { return };
    let runtime_mux = bin.with_file_name("runtime-mux");
    if !runtime_mux.is_file() || !bin.with_file_name("workspace-git").is_file() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no runtime-mux or workspace-git binary beside fleet in CI, where this test must run"
        );
        eprintln!(
            "skipping: build runtime-mux and workspace-git (`cargo build -p runtime-mux -p workspace-git`)"
        );
        return;
    }
    if thurbox::paths::resolve_on_path("tmux").is_none() {
        eprintln!("skipping: tmux is not installed");
        return;
    }
    let sockets = Sockets::new();
    let fleet = Fleet::with(
        bin,
        &format!(
            "[runtimes.mux]\nprogram = '{}'\ncallTimeoutMs = 10000\n",
            runtime_mux.display()
        ),
        &format!("TMUX_TMPDIR='{}' SHELL=/bin/sh", sockets.0.display()),
    );
    let harness_dir = fleet.root.path().join("bin");
    std::fs::create_dir_all(&harness_dir).expect("bin");
    let harness = harness_dir.join("claude");
    std::fs::write(&harness, "#!/bin/sh\nexec sleep 600\n").expect("harness");
    make_executable(&harness);
    let work = fleet.root.path().join("work");
    std::fs::create_dir_all(&work).expect("work");
    let work = work.canonicalize().expect("canonical work");
    let mut t1 = task("t1");
    t1["spec"]["workspace"] = json!([format!("file://{}", work.display())]);
    t1["spec"]["dispatch"] = json!(true);
    fleet.apply(t1);
    fleet.run(&["reconcile"]).ok();

    let root = fleet.root.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let log = root.join("ssh.log");
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2 ;; *) break ;; esac; done\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             [ \"$1\" = box ] || {{ echo 'ssh: connect to host box port 22: No route to host' >&2; exit 255; }}\n\
             shift\n\
             eval \"exec $*\"\n",
            log = log.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let _path = fake_ssh_first(&ssh_bin);
    let over_ssh = FleetLink::of(
        "box",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "box".into(),
                ssh_opts: Vec::new(),
            },
            program: fleet.program.to_string_lossy().into_owned(),
            config: None,
        },
    );

    let mut store = store_of(FleetWatch::spawn(over_ssh.clone()));
    until("the Task has its session", || {
        store.refresh_if_due();
        store
            .current()
            .session("box:t1")
            .is_some_and(|row| row.key.is_some())
    });
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let _entered = runtime.enter();
    let mut terminals = thurbox::kernel::terminal::Terminals::with_registry(
        std::sync::Arc::new(thurbox::backend::wiring::local_only(&Default::default())),
        &Default::default(),
    );
    terminals.attach_fleet_through(over_ssh);
    until("the session's pane is attached", || {
        store.refresh_if_due();
        terminals.sync(store.current(), 24, 80);
        terminals.is_attached("box:t1")
    });

    let row = store.current().session("box:t1").cloned().expect("the row");
    terminals
        .open_shell(&row, 24, 80)
        .expect("a shell is asked for");
    until("the companion shell opens", || {
        store.refresh_if_due();
        terminals.sync(store.current(), 24, 80);
        terminals.has_shell("box:t1")
    });
    let shell = thurbox::kernel::terminal::shell_surface("box:t1");
    assert!(
        terminals.send(&shell, b"pwd > shell-pwd\r".to_vec()),
        "the shell takes input"
    );
    let out = work.join("shell-pwd");
    until("the shell runs in the Task's directory on box", || {
        store.refresh_if_due();
        terminals.sync(store.current(), 24, 80);
        std::fs::read_to_string(&out).is_ok_and(|text| !text.is_empty())
    });
    assert_eq!(
        std::fs::read_to_string(&out).unwrap().trim(),
        work.display().to_string()
    );
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    assert!(
        calls.lines().any(|c| c.contains(" shell t1 --json")),
        "the shell was asked of box's Fleet: {calls}"
    );
}

#[test]
fn a_fleet_thurbox_cannot_speak_to_is_refused() {
    use thurbox::fleet_link::{FleetLink, Fleets};
    use thurbox::kernel::snapshot::fleet::FleetWatches;
    use thurbox::session::settings::{FleetDef, FleetTransport};
    let dir = tempfile::Builder::new()
        .prefix("fleet-v2-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("dir");
    let root = dir.path();
    let ssh_bin = root.join("ssh-bin");
    std::fs::create_dir_all(&ssh_bin).expect("ssh-bin");
    let log = root.join("ssh.log");
    let fleet = root.join("fleet");
    std::fs::write(
        &fleet,
        "#!/bin/sh\n[ \"$1\" = version ] || exit 1\n\
         echo '{\"version\":\"9.0.0\",\"apiVersions\":[\"fleet/v2\"],\"harnesses\":[\"claude\"]}'\n",
    )
    .expect("fleet");
    make_executable(&fleet);
    let ssh = ssh_bin.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\n\
             while [ $# -gt 0 ]; do case \"$1\" in -o) shift 2 ;; *) break ;; esac; done\n\
             [ \"$1\" = box ] || {{ echo \"ssh: connect to host $1 port 22: No route to host\" >&2; exit 255; }}\n\
             shift\n\
             printf '%s\\n' \"$*\" >> '{log}'\n\
             eval \"exec $*\"\n",
            log = log.display(),
        ),
    )
    .expect("ssh");
    make_executable(&ssh);
    let _path = fake_ssh_first(&ssh_bin);
    let link = FleetLink::of(
        "box",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "box".into(),
                ssh_opts: Vec::new(),
            },
            program: fleet.to_string_lossy().into_owned(),
            config: None,
        },
    );

    let gpu = FleetLink::of(
        "gpu",
        &FleetDef {
            transport: FleetTransport::Ssh {
                ssh: "gpu".into(),
                ssh_opts: Vec::new(),
            },
            program: fleet.to_string_lossy().into_owned(),
            config: None,
        },
    );
    let source = FleetWatches::new(
        "box",
        vec![FleetWatch::spawn(link.clone()), FleetWatch::spawn(gpu)],
    );
    let mut store = SnapshotStore::with_source(Box::new(source), &Default::default());
    until("box is shown incompatible, gpu unreachable", || {
        store.refresh_if_due();
        store.current().error.as_deref().is_some_and(|e| {
            e.contains("box: incompatible")
                && e.contains("fleet/v2")
                && e.contains("gpu: the Fleet gpu cannot be reached")
        })
    });
    let error = store.current().error.clone().unwrap_or_default();
    assert!(!error.contains("gpu: incompatible"), "{error}");
    let mut bus = CommandBus::fleet(Fleets::from(link));
    let refused = run_command(
        &mut bus,
        Command::Send {
            session: "box:review".into(),
            text: "hello".into(),
        },
    )
    .expect_err("box speaks another API");
    assert!(refused.contains("incompatible"), "{refused}");
    std::thread::sleep(Duration::from_millis(500));
    let calls = std::fs::read_to_string(&log).expect("ssh log");
    assert!(
        calls.lines().all(|call| call.ends_with("version --json")),
        "only version is asked of an incompatible Fleet: {calls}"
    );
}

#[cfg(target_os = "linux")]
mod an_update {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Child;

    const RELEASE: &str = "3.99.0";

    fn make_script(path: &Path, script: &str) {
        std::fs::write(path, script).expect("script");
        make_executable(path);
    }

    struct Install {
        root: tempfile::TempDir,
        manager: Option<Child>,
    }

    impl Install {
        fn new(fleet: &Path) -> Install {
            let root = tempfile::Builder::new()
                .prefix("update-fleet-")
                .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
                .expect("root");
            let install = Install {
                root,
                manager: None,
            };
            for dir in [
                "install",
                "feed",
                "stage",
                "fakebin",
                "home",
                "tmp",
                "thurbox-config",
                "thurbox-data",
            ] {
                std::fs::create_dir_all(install.path(dir)).expect("dir");
            }
            let cli = install.path("install/thurbox-cli");
            if std::fs::hard_link(env!("CARGO_BIN_EXE_thurbox-cli"), &cli).is_err() {
                std::fs::copy(env!("CARGO_BIN_EXE_thurbox-cli"), &cli).expect("thurbox-cli");
            }
            std::fs::copy(fleet, install.path("install/fleet")).expect("fleet");
            std::fs::write(
                install.config(),
                format!(
                    "version = 1\n\n[data]\ndir = '{}'\n\n[runtime]\nkind = \"fake\"\ndir = '{}'\n",
                    install.data().display(),
                    install.path("fake").display()
                ),
            )
            .expect("fleet config");
            install.publish(fleet);
            install
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.root.path().join(rel)
        }

        fn config(&self) -> PathBuf {
            self.path("fleet.toml")
        }

        fn data(&self) -> PathBuf {
            self.path("fleet-data")
        }

        fn fleet(&self) -> PathBuf {
            self.path("install/fleet")
        }

        fn publish(&self, fleet: &Path) {
            let stage = self.path("stage");
            for name in [
                "thurbox",
                "thurbox-cli",
                "runtime-mux",
                "runtime-herdr",
                "workspace-git",
            ] {
                make_script(&stage.join(name), "#!/bin/sh\nexit 0\n");
            }
            std::fs::copy(fleet, stage.join("fleet")).expect("fleet");
            let target = thurbox::update::self_update::current_target().expect("target");
            let archive = thurbox::update::self_update::archive_name(RELEASE, target);
            let packed = Process::new("tar")
                .arg("czf")
                .arg(self.path("feed").join(&archive))
                .arg("-C")
                .arg(&stage)
                .args([
                    "thurbox",
                    "thurbox-cli",
                    "fleet",
                    "runtime-mux",
                    "runtime-herdr",
                    "workspace-git",
                ])
                .status()
                .expect("tar");
            assert!(packed.success(), "tar the release archive");
            let digest = Process::new("sha256sum")
                .arg(self.path("feed").join(&archive))
                .output()
                .expect("sha256sum");
            let digest = String::from_utf8_lossy(&digest.stdout);
            let digest = digest.split_whitespace().next().expect("a digest");
            std::fs::write(
                self.path("feed")
                    .join(format!("thurbox-{RELEASE}-sha256sums.txt")),
                format!("{digest}  {archive}\n"),
            )
            .expect("checksums");
            make_script(
                &self.path("fakebin/curl"),
                &format!(
                    "#!/bin/sh\n\
                     out=''\n\
                     url=''\n\
                     while [ $# -gt 0 ]; do\n\
                     case \"$1\" in -o) out=$2; shift 2 ;; *) url=$1; shift ;; esac\n\
                     done\n\
                     if [ -z \"$out\" ]; then\n\
                     printf '%s' '{list}'\n\
                     exit 0\n\
                     fi\n\
                     exec cp \"{feed}/${{url##*/}}\" \"$out\"\n",
                    list = json!([{"tag_name": format!("v{RELEASE}")}]),
                    feed = self.path("feed").display(),
                ),
            );
        }

        fn env(&self, command: &mut Process) {
            command
                .env_clear()
                .env("HOME", self.path("home"))
                .env("TMPDIR", self.path("tmp"))
                .env("THURBOX_CONFIG_DIR", self.path("thurbox-config"))
                .env("THURBOX_DATA_DIR", self.path("thurbox-data"))
                .env("FLEET_CONFIG", self.config())
                .env(
                    "PATH",
                    format!(
                        "{}:{}:{}",
                        self.path("fakebin").display(),
                        self.path("install").display(),
                        tmux_server::system_path()
                    ),
                );
        }

        fn fleet_run(&self, args: &[&str], input: Option<&str>) -> std::process::Output {
            use std::io::Write;
            let mut command = Process::new(self.fleet());
            self.env(&mut command);
            let mut child = command
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("fleet");
            let mut stdin = child.stdin.take().expect("stdin");
            stdin
                .write_all(input.unwrap_or_default().as_bytes())
                .expect("stdin");
            drop(stdin);
            let out = child.wait_with_output().expect("fleet");
            assert!(
                out.status.success(),
                "fleet {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            out
        }

        fn task(&self, name: &str) -> Value {
            serde_json::from_slice(&self.fleet_run(&["get", "task", name], None).stdout)
                .expect("JSON")
        }

        fn holder(&self) -> Option<u32> {
            let out = self.fleet_run(&["version", "--json"], None);
            let version: Value = serde_json::from_slice(&out.stdout).expect("JSON");
            if version["manager"]["held"] != json!(true) {
                return None;
            }
            version["manager"]["holder"]
                .as_str()?
                .strip_prefix("fleet-up-")?
                .split('@')
                .next()?
                .parse()
                .ok()
        }

        fn start_manager(&mut self) -> u32 {
            self.start_manager_from(&self.fleet())
        }

        fn start_manager_from(&mut self, program: &Path) -> u32 {
            let mut command = Process::new(program);
            self.env(&mut command);
            let child = command
                .arg("up")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .expect("fleet up");
            let pid = child.id();
            self.manager = Some(child);
            until("the manager holds the lease", || self.holder() == Some(pid));
            pid
        }

        fn update(&self) -> std::process::Output {
            let mut command = Process::new(self.path("install/thurbox-cli"));
            self.env(&mut command);
            command
                .args(["update", "--force"])
                .stdin(Stdio::null())
                .output()
                .expect("thurbox-cli update")
        }

        fn managers_on_installed_fleet(&self) -> Vec<u32> {
            let installed = self.fleet();
            std::fs::read_dir("/proc")
                .expect("/proc")
                .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
                .filter(|pid| {
                    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe == installed)
                        && std::fs::read(format!("/proc/{pid}/cmdline"))
                            .is_ok_and(|cmdline| cmdline.split(|b| *b == 0).any(|arg| arg == b"up"))
                })
                .collect()
        }
    }

    impl Drop for Install {
        fn drop(&mut self) {
            if let Some(pid) = self.holder() {
                let _ = Process::new("kill").arg(pid.to_string()).status();
            }
            if let Some(mut child) = self.manager.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn alpha() -> Value {
        json!({
            "apiVersion": "fleet/v1alpha1",
            "kind": "Task",
            "metadata": {"name": "alpha"},
            "spec": {
                "harness": "claude-code",
                "host": "local",
                "dispatch": true,
                "workspace": ["file:///work/alpha"],
            }
        })
    }

    #[test]
    fn leaves_the_running_fleet_up_and_names_the_command_that_restarts_it() {
        let Some(bin) = fleet_bin() else { return };
        let mut install = Install::new(&bin);
        make_script(&install.path("fakebin/systemctl"), "#!/bin/sh\nexit 0\n");
        install.fleet_run(&["service", "install", "--name", "engine"], None);
        let old = install.start_manager();

        let updated = install.update();
        let stdout = String::from_utf8_lossy(&updated.stdout);
        assert!(
            updated.status.success(),
            "update: {stdout}\n{}",
            String::from_utf8_lossy(&updated.stderr)
        );
        assert_eq!(install.holder(), Some(old), "{stdout}");
        assert!(
            stdout.contains("systemctl --user restart engine.service"),
            "{stdout}"
        );
    }

    #[test]
    fn with_no_fleet_up_running_starts_none() {
        let Some(bin) = fleet_bin() else { return };
        let install = Install::new(&bin);
        install.fleet_run(&["apply", "-f", "-"], Some(&alpha().to_string()));

        let updated = install.update();
        assert!(
            updated.status.success(),
            "update: {}\n{}",
            String::from_utf8_lossy(&updated.stdout),
            String::from_utf8_lossy(&updated.stderr)
        );
        assert_eq!(install.holder(), None);
        assert!(install.managers_on_installed_fleet().is_empty());
        assert!(
            !String::from_utf8_lossy(&updated.stdout).contains("systemctl --user restart"),
            "{}",
            String::from_utf8_lossy(&updated.stdout)
        );
        assert!(install.task("alpha")["metadata"]["uid"].is_string());
    }

    #[test]
    fn says_a_fleet_whose_program_it_did_not_replace_keeps_the_old_release() {
        let Some(bin) = fleet_bin() else { return };
        let mut install = Install::new(&bin);
        let elsewhere = install.path("elsewhere");
        std::fs::create_dir_all(&elsewhere).expect("elsewhere");
        let other = elsewhere.join("fleet");
        std::fs::copy(&bin, &other).expect("another fleet");
        std::fs::write(
            install.path("thurbox-config/settings.toml"),
            format!("[fleets.laptop]\nprogram = '{}'\n", other.display()),
        )
        .expect("settings");
        let old = install.start_manager_from(&other);

        let updated = install.update();
        let stdout = String::from_utf8_lossy(&updated.stdout);
        assert!(
            updated.status.success(),
            "update: {stdout}\n{}",
            String::from_utf8_lossy(&updated.stderr)
        );
        assert_eq!(install.holder(), Some(old), "{stdout}");
        assert!(stdout.contains("did not replace"), "{stdout}");
        assert!(!stdout.contains("systemctl --user restart"), "{stdout}");
    }
}

#[test]
fn each_runtimes_local_place_is_this_machine() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::with(
        bin,
        "[runtimes.mux]\nprogram = 'runtime-absent'\ndefault = true\n\n\
         [runtimes.mux.places.local]\n\n\
         [runtimes.herdr]\nprogram = 'runtime-absent'\n\n\
         [runtimes.herdr.places.local]\n",
        "",
    );
    let mut on_herdr = task("on-herdr");
    on_herdr["spec"]["host"] = json!("herdr/local");
    fleet.apply(on_herdr);
    let mut store = store_over(&fleet);
    let mut shown = Vec::new();
    until("Fleet's places reach the snapshot", || {
        store.refresh_if_due();
        shown = store
            .current()
            .hosts
            .iter()
            .flatten()
            .map(|row| (row.name.clone(), row.detail.clone()))
            .collect::<Vec<_>>();
        shown.len() == 2
    });
    assert_eq!(
        shown,
        [
            ("local".to_string(), "this machine (mux)".to_string()),
            (
                "herdr/local".to_string(),
                "this machine (herdr)".to_string()
            ),
        ]
    );
    until("the Task on herdr/local is a row", || {
        !names(&mut store).is_empty()
    });
    assert_eq!(
        store
            .current()
            .session("local:on-herdr")
            .expect("the row")
            .remote_host,
        None
    );
}

#[test]
fn a_session_row_names_the_place_its_task_runs_on() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::with(
        bin,
        "[runtimes.mux]\nprogram = 'runtime-absent'\ndefault = true\n\n\
         [runtimes.mux.places.local]\n\n\
         [runtimes.herdr]\nprogram = 'runtime-absent'\n\n\
         [runtimes.herdr.places.local]\n",
        "",
    );
    let mut on_herdr = task("on-herdr");
    on_herdr["spec"]["host"] = json!("herdr/local");
    fleet.apply(on_herdr);
    let mut on_mux = task("on-mux");
    on_mux["spec"]["host"] = json!("local");
    fleet.apply(on_mux);
    let mut store = store_over(&fleet);
    until("both Tasks are rows", || names(&mut store).len() == 2);
    let place = |id: &str| store.current().session(id).expect("the row").place.clone();
    assert_eq!(place("local:on-herdr").as_deref(), Some("herdr/local"));
    assert_eq!(place("local:on-mux").as_deref(), Some("local"));
}

#[test]
fn a_session_row_names_the_place_its_task_config_gives_it() {
    let Some(bin) = fleet_bin() else { return };
    let fleet = Fleet::new(bin);
    let mut inherits = task("inherits");
    inherits["spec"]
        .as_object_mut()
        .expect("a spec")
        .remove("host");
    inherits["spec"]["dispatch"] = json!(true);
    inherits["spec"]["configRef"] = json!({"name": "on-herdr"});
    fleet.apply(json!([
        {"apiVersion": "fleet/v1alpha1", "kind": "TaskConfig",
         "metadata": {"name": "on-herdr"}, "spec": {"host": "herdr/local"}},
        inherits,
    ]));
    fleet.run(&["reconcile"]).ok();
    let stored = fleet.get("inherits").expect("the Task");
    assert_eq!(
        stored["status"]["execution"]["host"], "herdr/local",
        "{stored:#}"
    );
    let mut store = store_over(&fleet);
    until("the Task is a row", || !names(&mut store).is_empty());
    assert_eq!(
        store
            .current()
            .session("local:inherits")
            .expect("the row")
            .place
            .as_deref(),
        Some("herdr/local")
    );
}
