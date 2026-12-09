#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

const AGENTS_TOML: &str = r#"config_version = 1
default = "claude"

[[agents]]
name = "claude"
command = "claude"
resume_args = ["--resume", "{id}"]

[[agents]]
name = "aider-x"
command = "aider"
args = ["--no-auto-commits"]
additional_dir_args = ["--add-dir", "{dir}"]
resume_args = ["--restore", "{id}"]
setup = ["pip install aider-chat"]
"#;

const HOSTS_TOML: &str = r#"config_version = 1

[[hosts]]
name = "devbox"
destination = "me@devbox"
ssh_opts = ["-o", "ControlMaster=auto"]
socket = "thurbox"
worktrees_dir = "/srv/worktrees"
"#;

const SCHEMA: &str = "
CREATE TABLE sessions (id TEXT PRIMARY KEY, name TEXT NOT NULL, agent TEXT NOT NULL DEFAULT 'claude',
  backend_type TEXT NOT NULL DEFAULT 'tmux', agent_session_id TEXT, cwd TEXT,
  created_at INTEGER NOT NULL, deleted_at INTEGER);
CREATE TABLE worktrees (session_id TEXT, repo_path TEXT, worktree_path TEXT, branch TEXT,
  created_at INTEGER, deleted_at INTEGER);
CREATE TABLE automations (id INTEGER PRIMARY KEY, name TEXT NOT NULL, enabled INTEGER NOT NULL,
  schedule_kind TEXT NOT NULL, schedule_spec TEXT NOT NULL, timezone TEXT, action_kind TEXT NOT NULL,
  target_session TEXT, repo_path TEXT, worktree_branch TEXT, base_branch TEXT, agent TEXT,
  prompt TEXT NOT NULL, action_command TEXT);
INSERT INTO sessions VALUES ('s1', 'Fix Login', 'claude', 'tmux', 'abc-123', '/src/app-wt', 1, NULL);
INSERT INTO sessions VALUES ('s2', 'notes', 'aider-x', 'ssh:devbox', NULL, '/home/me/notes', 2, NULL);
INSERT INTO sessions VALUES ('s3', 'gone', 'claude', 'tmux', NULL, '/tmp/gone', 3, 99);
INSERT INTO sessions VALUES ('s4', 'multi', 'claude', 'tmux', NULL, '/src/zeta-wt', 4, NULL);
INSERT INTO sessions VALUES ('s5', 'fix-login', 'claude', 'tmux', 'def-456', '/src/other', 5, NULL);
INSERT INTO sessions VALUES ('s6', 'win', 'claude', 'wsl:Ubuntu-22.04', NULL, '/home/me/win', 6, NULL);
INSERT INTO sessions VALUES ('s7', 'term', 'shell', 'tmux', NULL, '/home/me', 7, NULL);
INSERT INTO worktrees VALUES ('s1', '/src/app', '/src/app-wt', 'thurbox/fix-login', 1, NULL);
INSERT INTO worktrees VALUES ('s4', '/src/alpha', '/src/alpha-wt', 'b1', 4, NULL);
INSERT INTO worktrees VALUES ('s4', '/src/zeta', '/src/zeta-wt', 'b2', 4, NULL);
INSERT INTO automations VALUES (1, 'Nightly review', 1, 'cron', '0 3 * * *', 'Etc/UTC', 'spawn', NULL,
  '/src/app', NULL, 'main', 'claude', 'Review yesterday''s commits.', NULL);
INSERT INTO automations VALUES (2, 'poke', 1, 'cron', '*/5 * * * *', 'UTC', 'send', 's1', NULL, NULL,
  NULL, NULL, 'continue', NULL);
INSERT INTO automations VALUES (3, 'paris', 1, 'cron', '0 9 * * *', 'Europe/Paris', 'spawn', NULL,
  '/src/app', NULL, NULL, 'claude', 'Morning triage.', NULL);
INSERT INTO automations VALUES (4, 'local', 1, 'cron', '0 8 * * *', NULL, 'spawn', NULL,
  '/src/app', NULL, NULL, 'claude', 'Local morning.', NULL);
INSERT INTO automations VALUES (5, 'off', 0, 'cron', '0 1 * * *', 'UTC', 'spawn', NULL,
  '/src/app', NULL, NULL, 'claude', 'Paused.', NULL);
INSERT INTO automations VALUES (6, 'Nightly-Review', 1, 'cron', '0 4 * * *', 'UTC', 'spawn', NULL,
  '/src/app', NULL, NULL, 'claude', 'Second pass.', NULL);
ALTER TABLE automations ADD COLUMN action_extra_repos TEXT;
";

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

fn sqlite3() -> Option<PathBuf> {
    let found = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("sqlite3"))
            .find(|p| p.is_file())
    });
    if found.is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no sqlite3 in CI, where the 2.x migration must be tested"
        );
        eprintln!("skipping: no sqlite3 on PATH");
    }
    found
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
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

    fn has(&self, needle: &str) -> &Run {
        assert!(
            self.stdout.contains(needle),
            "{needle:?} not in stdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
        self
    }

    fn lacks(&self, needle: &str) -> &Run {
        assert!(
            !self.stdout.contains(needle),
            "{needle:?} in stdout:\n{}",
            self.stdout
        );
        self
    }
}

struct V2 {
    root: tempfile::TempDir,
    fleet: PathBuf,
    bin: PathBuf,
}

impl V2 {
    fn new(fleet_bin: &Path, sqlite3: &Path) -> V2 {
        let root = tempfile::Builder::new()
            .prefix("migrate-v2-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
            .expect("root");
        let r = root.path();
        for dir in ["tmp", "bin", "config", "data"] {
            std::fs::create_dir_all(r.join(dir)).expect("dir");
        }
        std::fs::write(
            r.join("fleet.toml"),
            "version = 1\n\n[data]\ndir = \"store\"\n\n[runtime]\nkind = \"fake\"\ndir = \"fake\"\n",
        )
        .expect("fleet config");
        let fleet = r.join("fleet.sh");
        std::fs::write(
            &fleet,
            format!(
                "#!/bin/sh\nexec /usr/bin/env -i HOME='{r}' TMPDIR='{r}/tmp' PATH='/usr/bin:/bin' '{bin}' --config '{r}/fleet.toml' \"$@\"\n",
                r = r.display(),
                bin = fleet_bin.display()
            ),
        )
        .expect("fleet wrapper");
        make_executable(&fleet);
        std::os::unix::fs::symlink(sqlite3, r.join("bin/sqlite3")).expect("sqlite3 link");
        std::fs::write(
            r.join("config/settings.toml"),
            format!(
                "config_version = 1\nmultiplexer = \"tmux\"\n\n[fleets.local]\ntransport = \"local\"\nprogram = \"{}\"\n",
                fleet.display()
            ),
        )
        .expect("settings");
        std::fs::write(r.join("config/agents.toml"), AGENTS_TOML).expect("agents");
        std::fs::write(r.join("config/hosts.toml"), HOSTS_TOML).expect("hosts");
        let out = Command::new(sqlite3)
            .arg(r.join("data/thurbox.db"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                child.stdin.take().unwrap().write_all(SCHEMA.as_bytes())?;
                child.wait()
            })
            .expect("sqlite3");
        assert!(out.success(), "the 2.x database fixture");
        V2 {
            bin: r.join("bin"),
            root,
            fleet,
        }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.path().join(rel)
    }

    fn migrate(&self, args: &[&str]) -> Run {
        self.migrate_with_path(args, &format!("{}:/usr/bin:/bin", self.bin.display()))
    }

    fn migrate_json(&self) -> Value {
        let run = self.migrate_as(
            "--json",
            &[],
            &format!("{}:/usr/bin:/bin", self.bin.display()),
        );
        run.ok();
        serde_json::from_str(&run.stdout).expect("JSON report")
    }

    fn migrate_with_path(&self, args: &[&str], path: &str) -> Run {
        self.migrate_as("--text", args, path)
    }

    fn migrate_as(&self, format: &str, args: &[&str], path: &str) -> Run {
        let out = Command::new(env!("CARGO_BIN_EXE_thurbox-cli"))
            .arg(format)
            .arg("migrate")
            .args(args)
            .env_clear()
            .env("HOME", self.root.path())
            .env("TMPDIR", self.path("tmp"))
            .env("PATH", path)
            .env("THURBOX_CONFIG_DIR", self.path("config"))
            .env("THURBOX_DATA_DIR", self.path("data"))
            .stdin(Stdio::null())
            .output()
            .expect("thurbox-cli");
        Run {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn fleet_json(&self, args: &[&str]) -> Option<Value> {
        let out = Command::new(&self.fleet)
            .args(args)
            .output()
            .expect("fleet");
        out.status
            .success()
            .then(|| serde_json::from_slice(&out.stdout).expect("fleet JSON"))
    }

    fn sql(&self, statements: &str) {
        let ok = Command::new(self.bin.join("sqlite3"))
            .arg(self.path("data/thurbox.db"))
            .arg(statements)
            .status()
            .expect("sqlite3");
        assert!(ok.success(), "{statements}");
    }

    fn apply(&self, manifest: &Value) {
        let mut apply = Command::new(&self.fleet)
            .args(["apply", "-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("fleet apply");
        {
            use std::io::Write;
            apply
                .stdin
                .take()
                .unwrap()
                .write_all(manifest.to_string().as_bytes())
                .expect("manifest");
        }
        assert!(apply.wait().expect("fleet apply").success());
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        for dir in ["config", "data"] {
            for entry in std::fs::read_dir(self.path(dir)).expect("dir") {
                let path = entry.expect("entry").path();
                if path.is_file() {
                    out.insert(path.clone(), std::fs::read(&path).expect("file"));
                }
            }
        }
        out
    }
}

fn setup() -> Option<V2> {
    let fleet = fleet_bin()?;
    let sqlite3 = sqlite3()?;
    Some(V2::new(&fleet, &sqlite3))
}

#[test]
fn a_dry_run_prints_the_plan_and_changes_nothing() {
    let Some(v2) = setup() else { return };
    let before = v2.files();
    v2.migrate(&["--dry-run"])
        .ok()
        .has("dry run")
        .has("Task/fix-login")
        .has("CronTask/nightly-review");
    assert_eq!(before, v2.files());
    assert!(v2.fleet_json(&["get", "task", "fix-login"]).is_none());
}

#[test]
fn the_2x_state_becomes_fleet_objects_and_ready_to_paste_tables() {
    let Some(v2) = setup() else { return };
    let db = std::fs::read(v2.path("data/thurbox.db")).expect("db");
    let settings = std::fs::read_to_string(v2.path("config/settings.toml")).expect("settings");
    v2.migrate(&[])
        .ok()
        .has("Task/fix-login")
        .has("Task/notes")
        .lacks("Task/gone")
        .has("cd /src/app-wt && claude --resume abc-123")
        .lacks("def-456")
        .has("local time zone")
        .has("CronTask/off: it was disabled")
        .lacks("harnesses/claude.toml")
        .has("session \"term\": its agent shell has no Fleet harness profile")
        .has("Task/notes: write harnesses/aider-x.toml (below) before you dispatch it")
        .has("CronTask/nightly-review")
        .has("poke")
        .has("paris")
        .has("[runtimes.mux.places.devbox]")
        .has("destination = \"me@devbox\"")
        .has("worktrees_dir")
        .has("harnesses/aider-x.toml")
        .has("program = \"aider\"")
        .has(r#"args = ["{program}", "{launch_args}", "--restore", "{conversation}"]"#)
        .has("add_dir = \"--add-dir\"")
        .has("setup")
        .has("multiplexer");

    let fix = v2
        .fleet_json(&["get", "task", "fix-login"])
        .expect("Task fix-login");
    assert_eq!(
        fix["spec"]["workspace"],
        serde_json::json!(["git+file:///src/app?branch=thurbox/fix-login"])
    );
    assert_eq!(fix["spec"]["harness"], "claude");
    assert_eq!(fix["spec"]["host"], "local");
    assert_eq!(fix["spec"]["dispatch"], false);
    assert_eq!(fix["spec"]["brief"], "");
    assert_eq!(fix["metadata"]["labels"]["thurbox.dev/name"], "Fix Login");

    let notes = v2
        .fleet_json(&["get", "task", "notes"])
        .expect("Task notes");
    assert_eq!(
        notes["spec"]["workspace"],
        serde_json::json!(["file:///home/me/notes"])
    );
    assert_eq!(notes["spec"]["host"], "mux/devbox");
    assert_eq!(notes["spec"]["harness"], "aider-x");

    let cron = v2
        .fleet_json(&["get", "crontask", "nightly-review"])
        .expect("CronTask nightly-review");
    assert_eq!(cron["spec"]["schedule"], "0 3 * * *");
    assert_eq!(cron["spec"]["suspend"], true);
    assert_eq!(cron["spec"]["template"]["spec"]["harness"], "claude");
    assert_eq!(
        cron["spec"]["template"]["spec"]["brief"],
        "Review yesterday's commits."
    );
    assert_eq!(
        cron["spec"]["template"]["spec"]["workspace"],
        serde_json::json!(["git+file:///src/app#main"])
    );
    assert!(v2.fleet_json(&["get", "task", "term"]).is_none());
    assert!(v2.fleet_json(&["get", "crontask", "paris"]).is_none());
    assert!(v2.fleet_json(&["get", "crontask", "local"]).is_none());
    assert_eq!(
        v2.fleet_json(&["get", "crontask", "off"])
            .expect("CronTask off")["spec"]["suspend"],
        true
    );

    let multi = v2
        .fleet_json(&["get", "task", "multi"])
        .expect("Task multi");
    assert_eq!(
        multi["spec"]["workspace"],
        serde_json::json!([
            "git+file:///src/zeta?branch=b2",
            "git+file:///src/alpha?branch=b1"
        ])
    );
    let twin = v2
        .fleet_json(&["get", "task", "fix-login-s5"])
        .expect("Task fix-login-s5");
    assert_eq!(twin["metadata"]["labels"]["thurbox.dev/name"], "fix-login");
    assert_eq!(twin["spec"]["resumeConversation"], "def-456");
    assert!(fix["spec"].get("resumeConversation").is_none(), "{fix:#}");
    let win = v2.fleet_json(&["get", "task", "win"]).expect("Task win");
    assert_eq!(win["spec"]["host"], "mux/ubuntu-22.04");
    assert!(v2.path("data/thurbox.db.migrated").exists());
    assert!(!v2.path("config/interface.json").exists());
    let second = v2
        .fleet_json(&["get", "crontask", "nightly-review-6"])
        .expect("CronTask nightly-review-6");
    assert_eq!(second["spec"]["template"]["spec"]["brief"], "Second pass.");
    assert!(v2.fleet_json(&["get", "crontask", "poke"]).is_none());

    assert_eq!(std::fs::read(v2.path("data/thurbox.db")).expect("db"), db);
    assert_eq!(
        std::fs::read_to_string(v2.path("config/settings.toml.v2")).expect("settings.v2"),
        settings
    );
    let cleaned = std::fs::read_to_string(v2.path("config/settings.toml")).expect("settings");
    assert!(!cleaned.contains("multiplexer"), "{cleaned}");
    assert!(cleaned.contains("[fleets.local]"), "{cleaned}");
    assert_eq!(
        std::fs::read_to_string(v2.path("config/agents.toml")).expect("agents"),
        AGENTS_TOML
    );
    assert_eq!(
        std::fs::read_to_string(v2.path("config/hosts.toml")).expect("hosts"),
        HOSTS_TOML
    );
}

#[test]
fn a_second_run_imports_nothing_again() {
    let Some(v2) = setup() else { return };
    v2.migrate(&[]).ok();
    let files = v2.files();
    let run = v2.migrate(&[]);
    run.ok()
        .has("Already imported")
        .has("cd /src/app-wt && claude --resume abc-123");
    assert_eq!(files, v2.files());
    let tasks = v2.fleet_json(&["list", "task", "--json"]).expect("tasks");
    assert_eq!(tasks.as_array().map(Vec::len), Some(5), "{tasks:#}");
}

#[test]
fn each_printed_harness_profile_loads_in_fleet() {
    let Some(v2) = setup() else { return };
    let report = v2.migrate_json();
    let harnesses = report["harnesses"].as_array().expect("harnesses");
    assert_eq!(harnesses.len(), 1, "{report:#}");
    let dir = v2.path("harnesses");
    std::fs::create_dir_all(&dir).expect("harnesses dir");
    std::fs::write(
        dir.join("aider-x.toml"),
        harnesses[0]["toml"].as_str().expect("profile"),
    )
    .expect("profile");
    let version = v2
        .fleet_json(&["version", "--json"])
        .expect("fleet version");
    assert!(
        version["harnesses"]
            .as_array()
            .is_some_and(|names| names.iter().any(|n| n == "aider-x")),
        "{version:#}"
    );
}

#[test]
fn a_name_fleet_already_holds_gets_the_2x_id() {
    let Some(v2) = setup() else { return };
    let taken = serde_json::json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": "notes"},
        "spec": {"harness": "codex", "brief": "", "workspace": ["file:///elsewhere"], "dispatch": false},
    });
    v2.apply(&taken);
    v2.migrate(&[])
        .ok()
        .has("Task/notes-s2")
        .lacks("Not imported:\n  Task");
    let notes = v2
        .fleet_json(&["get", "task", "notes-s2"])
        .expect("Task notes-s2");
    assert_eq!(notes["metadata"]["labels"]["thurbox.dev/name"], "notes");
    assert!(v2.path("data/thurbox.db.migrated").exists());
    v2.migrate(&[])
        .ok()
        .has("Already imported")
        .has("Task/notes-s2");
}

#[test]
fn a_refused_apply_keeps_the_startup_notice() {
    let Some(v2) = setup() else { return };
    let picky = v2.path("fleet-picky.sh");
    std::fs::write(
        &picky,
        format!(
            "#!/bin/sh\nif [ \"$1\" = apply ]; then\n  input=$(/bin/cat)\n  case \"$input\" in\n    *'\"name\":\"notes\"'*) echo 'error: refused' >&2; exit 1 ;;\n  esac\n  printf '%s' \"$input\" | exec '{fleet}' \"$@\"\nfi\nexec '{fleet}' \"$@\"\n",
            fleet = v2.fleet.display()
        ),
    )
    .expect("picky fleet");
    make_executable(&picky);
    let settings = v2.path("config/settings.toml");
    let text = std::fs::read_to_string(&settings).expect("settings");
    let fleet = v2.fleet.display().to_string();
    std::fs::write(
        &settings,
        text.replace(&fleet, &picky.display().to_string()),
    )
    .expect("settings");
    v2.migrate(&[])
        .ok()
        .has("Not imported:")
        .has("Task/notes: fleet apply: refused")
        .has("Task/fix-login");
    assert!(v2.fleet_json(&["get", "task", "fix-login"]).is_some());
    assert!(v2.fleet_json(&["get", "task", "notes"]).is_none());
    assert!(!v2.path("data/thurbox.db.migrated").exists());
}

#[test]
fn a_fleet_that_does_not_answer_gets_no_profiles_and_keeps_the_notice() {
    let Some(v2) = setup() else { return };
    let settings = v2.path("config/settings.toml");
    let text = std::fs::read_to_string(&settings).expect("settings");
    let fleet = v2.fleet.display().to_string();
    std::fs::write(&settings, text.replace(&fleet, "/nonexistent/fleet")).expect("settings");
    v2.migrate(&[])
        .ok()
        .has("fleet did not say which harness profiles it has")
        .lacks("harnesses/aider-x.toml")
        .has("[runtimes.mux.places.devbox]");
    assert!(!v2.path("data/thurbox.db.migrated").exists());
}

#[test]
fn without_sqlite3_the_rest_is_migrated_and_the_database_named() {
    let Some(v2) = setup() else { return };
    v2.migrate_with_path(&[], "/nonexistent")
        .ok()
        .has("sqlite3")
        .has("[runtimes.mux.places.devbox]")
        .has("harnesses/aider-x.toml");
    assert!(v2.fleet_json(&["get", "task", "fix-login"]).is_none());
    assert!(!v2.path("data/thurbox.db.migrated").exists());
}

#[test]
fn an_agent_that_extends_another_gets_the_resolved_profile_and_its_sessions() {
    let Some(v2) = setup() else { return };
    let agents = v2.path("config/agents.toml");
    let mut text = std::fs::read_to_string(&agents).expect("agents");
    text.push_str(
        "\n[[agents]]\nname = \"claude-strict\"\nextends = \"claude\"\nappend_args = [\"--permission-mode\", \"plan\"]\n",
    );
    std::fs::write(&agents, text).expect("agents");
    v2.sql("INSERT INTO sessions VALUES ('s8', 'demo', 'claude-strict', 'tmux', 'conv-8', '/src/demo', 8, NULL);");

    let report = v2.migrate_json();
    let harnesses = report["harnesses"].as_array().expect("harnesses");
    let strict = harnesses
        .iter()
        .find(|h| h["file"] == "harnesses/claude-strict.toml")
        .unwrap_or_else(|| panic!("no claude-strict profile: {report:#}"));
    let profile: toml::Table = strict["toml"]
        .as_str()
        .expect("profile")
        .parse()
        .expect("profile TOML");
    assert_eq!(profile["program"].as_str(), Some("claude"), "{profile:#?}");
    assert_eq!(
        profile["launch"]["add_dir"].as_str(),
        Some("--add-dir"),
        "{profile:#?}"
    );
    assert_eq!(
        profile["launch"]["args"],
        toml::Value::from(vec!["--permission-mode", "plan"]),
        "{profile:#?}"
    );
    assert_eq!(
        profile["resume"]["args"],
        toml::Value::from(vec![
            "{program}",
            "{launch_args}",
            "--resume",
            "{conversation}"
        ]),
        "{profile:#?}"
    );
    let demo = v2
        .fleet_json(&["get", "task", "demo"])
        .unwrap_or_else(|| panic!("no Task demo: {report:#}"));
    assert_eq!(demo["spec"]["harness"], "claude-strict");
    assert!(
        report["to_do"].to_string().contains("claude-strict.toml"),
        "{report:#}"
    );
}

#[test]
fn a_session_whose_task_exists_is_already_imported_whatever_its_agent() {
    let Some(v2) = setup() else { return };
    v2.apply(&serde_json::json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": "my-term", "labels": {"thurbox.dev/v2-session": "s7"}},
        "spec": {"harness": "codex", "brief": "", "workspace": ["file:///home/me"], "dispatch": false},
    }));
    v2.migrate(&[])
        .ok()
        .has("Already imported")
        .has("Task/my-term")
        .lacks("session \"term\"");
}

#[test]
fn a_session_with_no_directory_whose_task_exists_is_already_imported() {
    let Some(v2) = setup() else { return };
    v2.sql(
        "INSERT INTO sessions VALUES ('s9', 'loose', 'claude', 'tmux', 'conv-9', NULL, 9, NULL);",
    );
    v2.apply(&serde_json::json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": "my-loose", "labels": {"thurbox.dev/v2-session": "s9"}},
        "spec": {"harness": "claude", "brief": "", "workspace": ["file:///home/me"], "dispatch": false},
    }));
    v2.migrate(&[])
        .ok()
        .has("Already imported")
        .has("Task/my-loose")
        .lacks("session \"loose\"");
}

#[test]
fn the_2x_theme_editor_and_manual_order_reach_interface_json() {
    let Some(v2) = setup() else { return };
    v2.sql(
        "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO metadata VALUES ('active_theme', 'nord');
         INSERT INTO metadata VALUES ('editor_command', 'code --wait');
         INSERT INTO metadata VALUES ('editor_mode', 'gui');
         ALTER TABLE sessions ADD COLUMN display_order INTEGER;
         UPDATE sessions SET display_order = 0 WHERE id = 's6';
         UPDATE sessions SET display_order = 1 WHERE id = 's4';
         UPDATE sessions SET display_order = 2 WHERE id = 's1';",
    );
    let before = v2.files();
    v2.migrate(&["--dry-run"])
        .ok()
        .has("nord")
        .has("code --wait");
    assert_eq!(before, v2.files());

    v2.migrate(&[])
        .ok()
        .has("theme: nord")
        .has("editor_command: code --wait");
    let text = std::fs::read_to_string(v2.path("config/interface.json")).expect("interface.json");
    let interface: Value = serde_json::from_str(&text).expect("interface JSON");
    assert_eq!(interface["theme"], "nord", "{interface:#}");
    assert_eq!(interface["editor_command"], "code --wait", "{interface:#}");
    assert_eq!(interface["editor_mode"], "gui", "{interface:#}");
    assert_eq!(
        interface["order"],
        serde_json::json!([
            "local:win",
            "local:multi",
            "local:fix-login",
            "local:notes",
            "local:fix-login-s5"
        ]),
        "{interface:#}"
    );
}

#[test]
fn a_value_the_user_already_set_is_kept_and_a_custom_theme_is_carried() {
    let Some(v2) = setup() else { return };
    v2.sql(
        "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO metadata VALUES ('active_theme', 'my-own');
         INSERT INTO metadata VALUES ('editor_command', 'code --wait');
         INSERT INTO metadata VALUES ('editor_mode', 'gui');
         ALTER TABLE sessions ADD COLUMN display_order INTEGER;",
    );
    std::fs::write(
        v2.path("config/interface.json"),
        r#"{"editor_command": "hx", "editor_mode": "auto"}"#,
    )
    .expect("interface.json");
    v2.migrate(&[]).ok().has("my-own").has("Task/fix-login");
    let text = std::fs::read_to_string(v2.path("config/interface.json")).expect("interface.json");
    let interface: Value = serde_json::from_str(&text).expect("interface JSON");
    assert_eq!(interface["editor_command"], "hx", "{interface:#}");
    assert_eq!(interface["editor_mode"], "auto", "{interface:#}");
    assert_eq!(interface["theme"], "my-own", "{interface:#}");
    assert!(interface.get("order").is_none(), "{interface:#}");
}

#[test]
fn an_import_with_a_refused_task_leaves_the_order_for_a_later_run() {
    let Some(v2) = setup() else { return };
    let picky = v2.path("fleet-refuses-notes.sh");
    std::fs::write(
        &picky,
        format!(
            "#!/bin/sh\nif [ \"$1\" = apply ]; then\n  /bin/cat > '{r}/tmp/manifest.json'\n  if /bin/grep -q '\"name\":\"notes\"' '{r}/tmp/manifest.json'; then echo 'error: refused' >&2; exit 1; fi\n  exec '{fleet}' \"$@\" < '{r}/tmp/manifest.json'\nfi\nexec '{fleet}' \"$@\"\n",
            r = v2.path("").display(),
            fleet = v2.fleet.display()
        ),
    )
    .expect("picky fleet");
    make_executable(&picky);
    let settings = v2.path("config/settings.toml");
    let text = std::fs::read_to_string(&settings).expect("settings");
    let fleet = v2.fleet.display().to_string();
    std::fs::write(
        &settings,
        text.replace(&fleet, &picky.display().to_string()),
    )
    .expect("settings");
    v2.sql(
        "ALTER TABLE sessions ADD COLUMN display_order INTEGER;
         UPDATE sessions SET display_order = 0 WHERE id = 's1';",
    );
    v2.migrate(&[])
        .ok()
        .has("Task/notes: fleet apply: refused")
        .lacks("order:");
    assert!(v2.fleet_json(&["get", "task", "fix-login"]).is_some());
    assert!(!v2.path("config/interface.json").exists());

    std::fs::write(&settings, &text).expect("settings");
    v2.migrate(&[]).ok().has("Task/notes");
    let interface: Value = serde_json::from_str(
        &std::fs::read_to_string(v2.path("config/interface.json")).expect("interface.json"),
    )
    .expect("interface JSON");
    assert_eq!(
        interface["order"],
        serde_json::json!([
            "local:fix-login",
            "local:notes",
            "local:multi",
            "local:fix-login-s5",
            "local:win"
        ]),
        "{interface:#}"
    );
}
