#![allow(dead_code)]

#[cfg(target_os = "linux")]
pub mod broker;
pub mod otlp;
pub mod view;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use fleet_forge::FakeForge;
use fleet_gateway::FakeGateway;
use fleet_runtime::{FakeHost, Fault};
use serde_json::{Value, json};

static SEQ: AtomicU32 = AtomicU32::new(0);
const TIMEOUT: Duration = Duration::from_secs(60);

pub const FORGE_HOST: &str = "forge.test";
pub const GATEWAY_ACCOUNT: &str = "fake-main";
pub const GATEWAY_ROUTE: &str = "eng";
pub const GATEWAY_CHANNEL: &str = "C0123ABCD";
pub const ALEX_ID: &str = "U0123ABCD";
pub const SAM_ID: &str = "U0456EFGH";
pub const GATEWAY_BRIEF: &str = "Answer the thread. Declare what you want said.\n";
pub const GITHUB_HOST: &str = "github.test";
pub const GITLAB_HOST: &str = "gitlab.test";
pub const AZURE_DEVOPS_HOST: &str = "dev.azure.com";
pub const BITBUCKET_HOST: &str = "bitbucket.org";

pub struct Env {
    pub root: PathBuf,
    pub data: PathBuf,
    pub fake: PathBuf,
    pub config: PathBuf,
    tmp: PathBuf,
    path: Option<PathBuf>,
    vars: Vec<(String, String)>,
}

#[derive(Debug)]
pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    pub fn ok(&self) -> &Run {
        assert_eq!(
            self.code,
            Some(0),
            "expected success\nstdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
        self
    }

    pub fn code(&self, code: i32) -> &Run {
        assert_eq!(
            self.code,
            Some(code),
            "expected exit {code}\nstdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
        self
    }

    pub fn crashed(&self) -> &Run {
        assert!(
            !matches!(self.code, Some(0..=7)),
            "expected a crash, got exit {:?}\nstdout:\n{}\nstderr:\n{}",
            self.code,
            self.stdout,
            self.stderr
        );
        self
    }

    pub fn stderr_has(&self, needle: &str) -> &Run {
        assert!(
            self.stderr.contains(needle),
            "stderr lacks {needle:?}:\n{}",
            self.stderr
        );
        self
    }

    pub fn stdout_has(&self, needle: &str) -> &Run {
        assert!(
            self.stdout.contains(needle),
            "stdout lacks {needle:?}:\n{}",
            self.stdout
        );
        self
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{}", self.stdout))
    }
}

impl Env {
    pub fn new(name: &str) -> Env {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("e2e")
            .join(format!("{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("tmp")).expect("test root");
        let config = root.join("fleet.toml");
        fs::write(
            &config,
            "version = 1\n\n[data]\ndir = \"data\"\n\n[runtime]\nkind = \"fake\"\ndir = \"fake\"\n",
        )
        .expect("config");
        Env {
            data: root.join("data"),
            fake: root.join("fake"),
            tmp: root.join("tmp"),
            config,
            root,
            path: None,
            vars: Vec::new(),
        }
    }

    pub fn forge(name: &str) -> Env {
        let env = Env::new(name);
        let mut cfg = fs::read_to_string(&env.config).expect("config");
        cfg.push_str(&format!(
            "\n[forge]\ncallTimeoutMs = 3000\n\n[forge.hosts]\n\"{FORGE_HOST}\" = {{ kind = \"fake\", dir = \"forge\" }}\n"
        ));
        fs::write(&env.config, cfg).expect("config");
        env
    }

    pub fn forge_stubs(name: &str) -> Env {
        let mut env = Env::new(name);
        let stub_dir = env.root.join("stub");
        fs::create_dir_all(&stub_dir).expect("stub dir");
        let bin = env.root.join("forge-bin");
        fs::create_dir_all(&bin).expect("forge bin");
        let exe = if cfg!(windows) { ".exe" } else { "" };
        let gh = bin.join(format!("gh{exe}"));
        let glab = bin.join(format!("glab{exe}"));
        let az = bin.join(format!("az{exe}"));
        let curl = bin.join(format!("curl{exe}"));
        fs::copy(stub_exe(), &gh).expect("gh stub");
        fs::copy(stub_exe(), &glab).expect("glab stub");
        fs::copy(stub_exe(), &az).expect("az stub");
        fs::copy(stub_exe(), &curl).expect("curl stub");
        let mut cfg = fs::read_to_string(&env.config).expect("config");
        cfg.push_str(&format!(
            "\n[forge]\ncallTimeoutMs = 3000\n\n[forge.hosts]\n\"{GITHUB_HOST}\" = {{ kind = \"github\", cli = '{}' }}\n\"{GITLAB_HOST}\" = {{ kind = \"gitlab\", cli = '{}' }}\n\"{AZURE_DEVOPS_HOST}\" = {{ kind = \"azure-devops\", cli = '{}' }}\n\"{BITBUCKET_HOST}\" = {{ kind = \"bitbucket-cloud\", cli = '{}' }}\n",
            gh.to_string_lossy(),
            glab.to_string_lossy(),
            az.to_string_lossy(),
            curl.to_string_lossy()
        ));
        fs::write(&env.config, cfg).expect("config");
        env.vars.push((
            "FLEET_STUB_DIR".into(),
            stub_dir.to_string_lossy().into_owned(),
        ));
        env
    }

    pub fn service_stub(name: &str, program: &str) -> Env {
        let mut env = Env::new(name);
        fs::create_dir_all(env.stub_dir()).expect("stub dir");
        let bin = env.root.join("service-bin");
        fs::create_dir_all(&bin).expect("service bin");
        fs::copy(
            stub_exe(),
            bin.join(format!("{program}{}", std::env::consts::EXE_SUFFIX)),
        )
        .expect("service stub");
        env.vars.push((
            "FLEET_STUB_DIR".into(),
            env.stub_dir().to_string_lossy().into_owned(),
        ));
        env.only_on_path(&bin);
        env
    }

    pub fn gateway(name: &str) -> Env {
        let env = Env::new(name);
        let mut cfg = fs::read_to_string(&env.config).expect("config");
        cfg.push_str(&gateway_section(&env.root));
        fs::write(&env.config, cfg).expect("config");
        fs::create_dir_all(env.root.join("briefs")).expect("briefs dir");
        fs::write(env.root.join("briefs/conversation.md"), GATEWAY_BRIEF).expect("brief");
        env
    }

    pub fn gateway_workspace(&self) -> String {
        format!(
            "{}/work/conversations",
            self.root.to_string_lossy().replace('\\', "/")
        )
    }

    pub fn set_gateway(&self, section: &str) {
        let cfg = fs::read_to_string(&self.config).expect("config");
        let head = cfg.split("\n[gateway]\n").next().expect("head").to_string();
        fs::write(&self.config, format!("{head}{section}")).expect("config");
    }

    pub fn fake_gateway(&self) -> FakeGateway {
        FakeGateway::open(GATEWAY_ACCOUNT, &self.root.join("gateway")).expect("fake gateway")
    }

    pub fn fake_forge(&self) -> FakeForge {
        FakeForge::open(FORGE_HOST, &self.root.join("forge")).expect("fake forge")
    }

    pub fn forge_calls(&self, host: &str) -> Vec<Value> {
        self.stub_calls()
            .into_iter()
            .filter(|c| {
                matches!(
                    c["argv"][0].as_str(),
                    Some("api" | "devops" | "repos" | "--include")
                ) && c["argv"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|x| x.as_str().is_some_and(|s| s.contains(host)))
                })
            })
            .collect()
    }

    pub fn change_request(&self, name: &str) -> Value {
        self.fleet(&["get", "changerequest", name]).ok().json()
    }

    pub fn change_request_status(&self, name: &str) -> Value {
        self.fleet(&["status", "changerequest", name, "--json"])
            .ok()
            .json()
    }

    pub fn set_var(&mut self, k: &str, v: &str) {
        self.vars.push((k.into(), v.into()));
    }

    pub fn stub_dir(&self) -> PathBuf {
        self.root.join("stub")
    }

    pub fn stub(&self) -> Value {
        fs::read(self.stub_dir().join("state.json"))
            .map(|b| serde_json::from_slice(&b).expect("stub state"))
            .unwrap_or_else(|_| json!({}))
    }

    pub fn edit_stub(&self, f: impl FnOnce(&mut Value)) {
        let mut s = self.stub();
        f(&mut s);
        fs::write(
            self.stub_dir().join("state.json"),
            serde_json::to_vec_pretty(&s).expect("json"),
        )
        .expect("write stub state");
    }

    pub fn stub_fault(&self, call: &str, mode: &str, times: u32) {
        self.stub_fault_after(call, mode, times, 0);
    }

    pub fn stub_fault_after(&self, call: &str, mode: &str, times: u32, after: u32) {
        self.edit_stub(|s| {
            if !s["faults"].is_array() {
                s["faults"] = json!([]);
            }
            s["faults"]
                .as_array_mut()
                .expect("faults")
                .push(json!({"call": call, "mode": mode, "times": times, "after": after}));
        });
    }

    pub fn stub_calls(&self) -> Vec<Value> {
        let log = fs::read_to_string(self.stub_dir().join("calls.jsonl")).unwrap_or_default();
        let complete = log.rfind('\n').map_or("", |end| &log[..end]);
        complete
            .lines()
            .map(|l| serde_json::from_str(l).expect("call line"))
            .collect()
    }

    pub fn grandchildren(&self) -> Vec<u32> {
        fs::read_to_string(self.stub_dir().join("grandchildren"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    }

    pub fn all_written_text(&self) -> String {
        fn walk(dir: &Path, out: &mut String) {
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if let Ok(b) = fs::read(&p) {
                    out.push_str(&String::from_utf8_lossy(&b));
                }
            }
        }
        let mut out = String::new();
        walk(&self.data, &mut out);
        walk(&self.stub_dir(), &mut out);
        out
    }

    pub fn without_tools(name: &str) -> Env {
        let mut env = Env::new(name);
        let empty = env.root.join("empty-path");
        fs::create_dir_all(&empty).expect("empty PATH dir");
        env.path = Some(empty);
        env
    }

    pub fn only_on_path(&mut self, dir: &Path) {
        self.path = Some(dir.to_path_buf());
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fleet"));
        cmd.arg("--config").arg(&self.config).args(args);
        cmd.env_clear();
        for (k, v) in &self.vars {
            cmd.env(k, v);
        }
        // Windows reads the home from USERPROFILE.
        cmd.env("HOME", &self.root)
            .env_remove("XDG_STATE_HOME")
            .env("USERPROFILE", &self.root)
            .env("TMPDIR", &self.tmp)
            .env("TMP", &self.tmp)
            .env("TEMP", &self.tmp);
        match &self.path {
            Some(p) => {
                cmd.env("PATH", p);
            }
            None => {
                if let Some(path) = std::env::var_os("PATH") {
                    cmd.env("PATH", path);
                }
            }
        }
        if cfg!(windows) {
            for var in ["SYSTEMROOT", "WINDIR"] {
                if let Some(v) = std::env::var_os(var) {
                    cmd.env(var, v);
                }
            }
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    pub fn profile_unhooked(&self, harness: &str) {
        if fleet_api::harness::Profiles::bundled()
            .find(harness)
            .is_some()
        {
            return;
        }
        let dir = self.config.parent().expect("config dir").join("harnesses");
        fs::create_dir_all(&dir).expect("harnesses");
        fs::write(
            dir.join(format!("{harness}.toml")),
            format!("name = \"{harness}\"\nprogram = \"{harness}\"\nauthority = \"none\"\n"),
        )
        .expect("profile");
    }

    pub fn spawn(&self, args: &[&str]) -> Child {
        self.command(args).spawn().expect("spawn fleet")
    }

    pub fn fleet(&self, args: &[&str]) -> Run {
        wait(self.spawn(args))
    }

    pub fn fleet_stdin(&self, args: &[&str], input: &str) -> Run {
        wait_with_input(self.command(args), input)
    }

    pub fn shell(&self, line: &str) -> Command {
        let mut sh = Command::new("sh");
        sh.args(["-c", line]).env_clear();
        for (name, value) in self.command(&[]).get_envs() {
            if let Some(value) = value {
                sh.env(name, value);
            }
        }
        sh.stdout(Stdio::piped()).stderr(Stdio::piped());
        sh
    }

    pub fn receive(&self, delivery_id: &str, event: Value) -> Run {
        let envelope = json!({
            "verified": "connection",
            "receivedAt": now_ms(),
            "payload": {"id": delivery_id, "event": event}
        });
        self.fleet_stdin(
            &["gateway", "receive", "--account", GATEWAY_ACCOUNT, "--json"],
            &envelope.to_string(),
        )
    }

    pub fn beat(&self, instance: &str, state: &str, digest: &str) -> Run {
        let beat = json!({
            "instance": instance, "state": state, "digest": digest,
            "sentAt": now_ms(), "lastDeliveryAt": null
        });
        self.fleet_stdin(
            &[
                "gateway",
                "receive",
                "--account",
                GATEWAY_ACCOUNT,
                "--beat",
                "--json",
            ],
            &beat.to_string(),
        )
    }

    pub fn conversation_status(&self, name: &str) -> Value {
        self.fleet(&["status", "conversation", name, "--json"])
            .ok()
            .json()
    }

    pub fn listener_status(&self, name: &str) -> Value {
        self.fleet(&["status", "listener", name, "--json"])
            .ok()
            .json()
    }

    pub fn apply(&self, doc: Value) -> Run {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = self.root.join(format!("apply-{n}.json"));
        fs::write(&path, serde_json::to_vec_pretty(&doc).expect("json")).expect("write doc");
        let path = path.to_string_lossy().into_owned();
        self.fleet(&["apply", "-f", &path])
    }

    pub fn reconcile(&self) -> Run {
        self.fleet(&["reconcile", "--json"])
    }

    pub fn host(&self) -> FakeHost {
        FakeHost::open(&self.fake).expect("fake host")
    }

    pub fn fault(&self, fault: Fault) {
        self.host().add_fault(fault).expect("fault");
    }

    pub fn get(&self, name: &str) -> Value {
        self.fleet(&["get", "task", name]).ok().json()
    }

    pub fn status(&self, name: &str) -> Value {
        self.fleet(&["status", "task", name, "--json"]).ok().json()
    }

    pub fn archived(&self, name: &str) -> Value {
        self.fleet(&["archive", "get", name]).ok().json()
    }

    pub fn get_absent(&self, name: &str) {
        self.fleet(&["get", "task", name]).code(3);
    }

    pub fn session_key(&self, name: &str) -> String {
        let uid = self.get(name)["metadata"]["uid"]
            .as_str()
            .expect("uid")
            .to_string();
        format!("{name}.{uid}")
    }

    pub fn calls(&self, call: &str) -> u64 {
        self.host().calls(call).expect("calls")
    }

    pub fn assert_no_temp(&self) {
        let tmp = self.data.join("tmp");
        let left: Vec<_> = fs::read_dir(tmp)
            .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "temp files left behind: {left:?}");
    }

    pub fn expire_wait(&self, name: &str) {
        self.expire_wait_of("Task", name);
    }

    pub fn expire_wait_of(&self, kind: &str, name: &str) {
        let path = self.object_path(kind, name);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        if obj["status"]["notBefore"].is_u64() {
            obj["status"]["notBefore"] = json!(0);
            fs::write(&path, obj.to_string()).expect("record");
        }
    }

    pub fn backdate_condition(&self, task: &str, type_: &str, by_ms: u64) {
        let path = self.object_path("Task", task);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        let c = obj["status"]["conditions"]
            .as_array_mut()
            .and_then(|cs| cs.iter_mut().find(|c| c["type"] == type_))
            .expect("condition");
        let at = c["lastTransitionTime"].as_u64().expect("transition time");
        c["lastTransitionTime"] = json!(at.saturating_sub(by_ms));
        fs::write(&path, obj.to_string()).expect("record");
    }

    pub fn forget_prompt_boundaries(&self, name: &str) {
        let path = self.object_path("Task", name);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        if let Some(attempts) = obj["status"]["deliveryAttempts"].as_object_mut() {
            for attempt in attempts.values_mut() {
                attempt.as_object_mut().unwrap().remove("otherPromptSeq");
            }
            fs::write(&path, obj.to_string()).expect("record");
        }
    }

    pub fn expire_idle_waits(&self, name: &str) {
        let path = self.object_path("Task", name);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        if let Some(attempts) = obj["status"]["deliveryAttempts"].as_object_mut() {
            for attempt in attempts.values_mut() {
                if attempt["idleSince"].is_u64() {
                    attempt["idleSince"] = json!(0);
                }
            }
            obj["status"].as_object_mut().unwrap().remove("notBefore");
            fs::write(&path, obj.to_string()).expect("record");
        }
    }

    pub fn forget_announced(&self, name: &str) {
        let path = self.object_path("Task", name);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        if let Some(gateway) = obj["status"]["gateway"].as_object_mut() {
            gateway.remove("announced");
            fs::write(&path, obj.to_string()).expect("record");
        }
    }

    pub fn expire_receipts(&self, name: &str) {
        let path = self.object_path("Task", name);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        if let Some(receipts) = obj["status"]["receipts"].as_object_mut() {
            for receipt in receipts.values_mut() {
                receipt["at"] = json!(0);
            }
            fs::write(&path, obj.to_string()).expect("record");
        }
    }

    pub fn expire_session_check(&self, name: &str) {
        let path = self.object_path("Task", name);
        let mut obj: Value =
            serde_json::from_slice(&fs::read(&path).expect("record")).expect("json");
        if obj["status"]["sessionCheckedAt"].is_u64() {
            obj["status"]["sessionCheckedAt"] = json!(0);
            fs::write(&path, obj.to_string()).expect("record");
        }
    }

    pub fn object_path(&self, kind: &str, name: &str) -> PathBuf {
        self.data
            .join("objects")
            .join(kind)
            .join(format!("{name}.json"))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if !thread::panicking() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

pub fn wait_with_input(mut cmd: Command, input: &str) -> Run {
    use std::io::Write;
    cmd.stdin(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn");
    let mut stdin = child.stdin.take().expect("stdin");
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    wait(child)
}

pub fn wait(child: Child) -> Run {
    wait_within(child, TIMEOUT)
}

pub fn wait_within(mut child: Child, bound: Duration) -> Run {
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
    let out = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let err = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + bound;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fleet did not finish within {bound:?}");
            }
            Err(e) => panic!("waiting for fleet: {e}"),
        }
    };
    Run {
        code: status.code(),
        stdout: out.join().expect("stdout"),
        stderr: err.join().expect("stderr"),
    }
}

pub fn base_config() -> Value {
    json!([])
}

pub fn task(name: &str, dispatch: bool) -> Value {
    json!({
        "apiVersion": "fleet/v1alpha1",
        "kind": "Task",
        "metadata": {"name": name, "labels": {"topic": "e2e"}},
        "spec": {
            "harness": "claude-code",
            "host": "local",
            "brief": format!("Do the work for {name}."),
            "workspace": [],
            "dispatch": dispatch,
            "outputs": {"prUrl": {"type": "string", "required": true}, "tests": {"type": "integer"}}
        }
    })
}

pub fn condition<'a>(status: &'a Value, type_: &str) -> &'a Value {
    status["conditions"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["type"] == type_))
        .unwrap_or_else(|| panic!("no condition {type_} in {status:#}"))
}

pub fn assert_condition(status: &Value, type_: &str, want: &str, reason: &str) {
    let c = condition(status, type_);
    assert_eq!(c["status"], want, "{type_} in {status:#}");
    assert_eq!(c["reason"], reason, "{type_} in {status:#}");
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

pub fn stub_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_fleet-test-stub"))
}

pub fn alive_after(pid: u32, within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if !alive(pid) {
            return false;
        }
        if Instant::now() >= deadline {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // A zombie has exited; only a running or sleeping process counts.
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => !stat
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
        Err(_) => Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
    }
}

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
}

pub fn object(kind: &str, name: &str, spec: Value) -> Value {
    json!({"apiVersion": "fleet/v1alpha1", "kind": kind, "metadata": {"name": name}, "spec": spec})
}

pub fn change_request(url: &str, extra: Value) -> Value {
    let mut spec = json!({"url": url});
    if let Some(o) = extra.as_object() {
        spec.as_object_mut().unwrap().extend(o.clone());
    }
    json!({"apiVersion": "fleet/v1alpha1", "kind": "ChangeRequest", "metadata": {}, "spec": spec})
}

pub fn derived_name(kind: &str, host: &str, project: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let canonical = format!("{kind}/{host}/{project}/{id}").to_lowercase();
    let hex: String = Sha256::digest(canonical.as_bytes())
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("cr-{hex}")
}

pub fn gateway_section(root: &Path) -> String {
    let root = root.to_string_lossy().replace('\\', "/");
    format!(
        "\n[gateway]\ncallTimeoutMs = 3000\nquestions = \"{GATEWAY_ROUTE}\"\n\n\
[gateway.accounts.{GATEWAY_ACCOUNT}]\nplatform = \"fake\"\nbot = \"B0FLEET001\"\ninbound = \"connection\"\ndir = \"gateway\"\n\n\
[gateway.people.alex]\n{GATEWAY_ACCOUNT} = \"{ALEX_ID}\"\n\n\
[gateway.people.sam]\n{GATEWAY_ACCOUNT} = \"{SAM_ID}\"\n\n\
[gateway.routes.{GATEWAY_ROUTE}]\naccount = \"{GATEWAY_ACCOUNT}\"\nchannels = [\"{GATEWAY_CHANNEL}\"]\nmention = \"required\"\nallow = [\"alex\", \"sam\"]\n\
taskConfig = \"conversation\"\nbrief = \"{root}/briefs/conversation.md\"\nworkspace = {{ base = \"{root}/work/conversations\" }}\n"
    )
}

pub fn message_event(thread: &str, id: &str, author: &str, at: u64, text: &str) -> Value {
    let conversation = thread.split(':').collect::<Vec<_>>();
    let mut conv = json!({"platform": conversation[0], "chat": conversation[1]});
    if let Some(t) = conversation.get(2) {
        conv["thread"] = json!(t);
    }
    json!({
        "type": "message", "conversation": conv, "id": id,
        "author": {"id": author, "name": "Alex", "kind": "person"},
        "at": at, "text": text
    })
}

pub fn conversation_name(account: &str, address: &str) -> String {
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(format!("{account}/{address}").as_bytes())
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("conv-{hex}")
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
