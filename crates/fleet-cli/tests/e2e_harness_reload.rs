mod support;

use std::io::{BufRead, BufReader};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fleet_api::runtime::Ran;
use fleet_runtime::FakeSession;
use serde_json::{Value, json};
use support::{Env, task};

const WITHIN: Duration = Duration::from_secs(30);

struct Up {
    env: Env,
    child: Child,
    stderr: Arc<Mutex<String>>,
}

impl Drop for Up {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Up {
    fn start(name: &str) -> Up {
        let env = Env::new(name);
        env.apply(task("started", true)).ok();
        let mut child = env.spawn(&["up", "--poll-ms", "100"]);
        let stderr = Arc::new(Mutex::new(String::new()));
        let pipe = BufReader::new(child.stderr.take().unwrap());
        let sink = stderr.clone();
        std::thread::spawn(move || {
            for line in pipe.lines().map_while(Result::ok) {
                sink.lock().unwrap().push_str(&(line + "\n"));
            }
        });
        let up = Up { env, child, stderr };
        up.session("started");
        up
    }

    fn harnesses(&self) -> std::path::PathBuf {
        self.env.config.parent().unwrap().join("harnesses")
    }

    fn write_profile(&self, account: &str) {
        std::fs::create_dir_all(self.harnesses()).unwrap();
        std::fs::write(
            self.harnesses().join("claude-work.toml"),
            format!(
                "name = \"claude-work\"\nprogram = \"claude\"\nauthority = \"full\"\n\n[launch]\nenv = {{ CLAUDE_CONFIG_DIR = \"{account}\" }}\n\n[login.check]\nargs = [\"claude-work-auth\"]\njson = {{ logged_in = \"loggedIn\" }}\n"
            ),
        )
        .unwrap();
    }

    fn remove_profile(&self) {
        std::fs::remove_file(self.harnesses().join("claude-work.toml")).unwrap();
    }

    fn read_again(&self, times: usize) {
        self.until(
            &format!("fleet up to read the profiles {times} times"),
            || {
                let seen = self
                    .stderr
                    .lock()
                    .unwrap()
                    .matches("harness profiles read again")
                    .count();
                (seen >= times).then_some(())
            },
        );
    }

    fn apply_work_task(&self, name: &str) {
        let mut t = task(name, true);
        t["spec"]["harness"] = json!("claude-work");
        self.env.apply(t).ok();
    }

    fn session(&self, name: &str) -> FakeSession {
        let key = self.env.session_key(name);
        self.until(&format!("a session for {name}"), || {
            self.env.host().session(&key).unwrap()
        })
    }

    fn no_session(&self, name: &str) {
        let key = self.env.session_key(name);
        assert!(
            self.env.host().session(&key).unwrap().is_none(),
            "{name} has a session"
        );
    }

    fn attention(&self, name: &str) -> Value {
        self.until(&format!("{name} to need attention"), || {
            let st = self.env.status(name);
            let c = st["conditions"]
                .as_array()?
                .iter()
                .find(|c| c["type"] == "NeedsAttention" && c["status"] == "True")?
                .clone();
            Some(c)
        })
    }

    fn until<T>(&self, what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + WITHIN;
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(Instant::now() < deadline, "waited {WITHIN:?} for {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn config_dir(s: &FakeSession) -> Option<&str> {
    s.env.get("CLAUDE_CONFIG_DIR").map(String::as_str)
}

#[test]
fn a_profile_written_after_fleet_up_started_launches_checks_and_is_doctored() {
    let up = Up::start("reload-added");
    up.env
        .host()
        .update(|s| {
            s.runs.insert(
                "claude-work-auth".into(),
                Ran::Exited {
                    code: Some(0),
                    stdout: r#"{"loggedIn":true}"#.into(),
                    stderr: String::new(),
                },
            );
        })
        .unwrap();
    up.write_profile("/accounts/work");
    up.apply_work_task("t1");

    let s = up.session("t1");
    assert_eq!(s.argv[0], "claude", "{:?}", s.argv);
    assert_eq!(config_dir(&s), Some("/accounts/work"), "{:?}", s.env);

    let answer = up.until("the Login of claude-work to be checked", || {
        let login: Value =
            serde_json::from_str(&up.env.fleet(&["get", "login", "claude-work.local"]).stdout)
                .ok()?;
        login["status"]["checked"]["answer"]
            .as_str()
            .map(String::from)
    });
    assert_eq!(answer, "loggedIn");

    let doctor = up.env.fleet(&["doctor", "--json"]).json();
    let checks = doctor["checks"].as_array().unwrap();
    assert!(
        checks
            .iter()
            .any(|c| c["area"] == "harness" && c["name"] == "claude-work"),
        "{doctor:#}"
    );
}

#[test]
fn a_task_naming_no_profile_waits_and_starts_once_the_profile_appears() {
    let up = Up::start("reload-missing");
    up.env
        .apply(support::object("TaskConfig", "default", json!({})))
        .ok();
    up.apply_work_task("t1");

    let c = up.attention("t1");
    assert_eq!(c["reason"], "HarnessUnknown", "{c:#}");
    assert!(
        c["message"].as_str().unwrap().contains("claude-work"),
        "{c:#}"
    );
    up.no_session("t1");

    up.write_profile("/accounts/work");
    let s = up.session("t1");
    assert_eq!(s.argv[0], "claude", "{:?}", s.argv);
    assert_eq!(config_dir(&s), Some("/accounts/work"), "{:?}", s.env);
    up.until("the attention to settle", || {
        let st = up.env.status("t1");
        let open = st["conditions"]
            .as_array()?
            .iter()
            .any(|c| c["type"] == "NeedsAttention" && c["status"] == "True");
        (!open).then_some(())
    });
}

#[test]
fn a_changed_profile_starts_new_sessions_and_a_removed_one_holds_every_launch() {
    let up = Up::start("reload-changed");
    up.write_profile("/accounts/one");
    up.read_again(1);
    up.apply_work_task("t1");
    assert_eq!(config_dir(&up.session("t1")), Some("/accounts/one"));

    up.write_profile("/accounts/two");
    up.read_again(2);
    up.apply_work_task("t2");
    assert_eq!(config_dir(&up.session("t2")), Some("/accounts/two"));
    assert_eq!(config_dir(&up.session("t1")), Some("/accounts/one"));

    up.remove_profile();
    up.read_again(3);
    up.apply_work_task("t3");
    assert_eq!(up.attention("t3")["reason"], "HarnessUnknown");
    up.no_session("t3");

    let before = up.session("t1").restarts.len();
    up.env.host().reboot().unwrap();
    assert_eq!(up.attention("t1")["reason"], "HarnessUnknown");
    let held = up.session("t1");
    assert_eq!(held.restarts.len(), before, "{:?}", held.restarts);

    up.write_profile("/accounts/two");
    up.until("t1 to revive", || {
        let s = up.env.host().session(&up.env.session_key("t1")).ok()??;
        let argv = s.restarts.get(before)?.clone();
        Some(argv)
    });
    let revived = up.session("t1");
    assert!(
        revived
            .restarts
            .iter()
            .all(|argv| argv.first().map(String::as_str) == Some("claude")),
        "{:?}",
        revived.restarts
    );
}

#[test]
fn a_harness_named_by_the_task_config_waits_for_its_profile_too() {
    let up = Up::start("reload-config-harness");
    up.env
        .apply(support::object(
            "TaskConfig",
            "default",
            json!({"harness": "claude-work"}),
        ))
        .ok();
    let mut t = task("t1", true);
    t["spec"].as_object_mut().unwrap().remove("harness");
    up.env.apply(t).ok();

    assert_eq!(up.attention("t1")["reason"], "HarnessUnknown");
    up.no_session("t1");

    up.write_profile("/accounts/work");
    let s = up.session("t1");
    assert_eq!(s.argv[0], "claude", "{:?}", s.argv);
    assert_eq!(config_dir(&s), Some("/accounts/work"), "{:?}", s.env);
}

#[cfg(unix)]
#[test]
fn a_profile_that_could_not_be_read_is_read_once_it_can_be() {
    use std::os::unix::fs::PermissionsExt;
    let up = Up::start("reload-unreadable");
    up.apply_work_task("t1");
    assert_eq!(up.attention("t1")["reason"], "HarnessUnknown");
    let key = up.env.session_key("t1");
    let staged = up.env.root.join("claude-work.toml");
    std::fs::write(
        &staged,
        "name = \"claude-work\"\nprogram = \"claude\"\nauthority = \"full\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&staged).is_ok() {
        return;
    }
    std::fs::create_dir_all(up.harnesses()).unwrap();
    let profile = up.harnesses().join("claude-work.toml");
    std::fs::rename(&staged, &profile).unwrap();
    up.until("fleet up to report the unreadable profile", || {
        up.stderr
            .lock()
            .unwrap()
            .contains("claude-work.toml")
            .then_some(())
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(up.env.host().session(&key).unwrap().is_none());

    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o644)).unwrap();
    let s = up.until("a session for t1", || up.env.host().session(&key).unwrap());
    assert_eq!(s.argv[0], "claude", "{:?}", s.argv);
}
