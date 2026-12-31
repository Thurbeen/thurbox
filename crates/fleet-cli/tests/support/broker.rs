use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Env, Run, task, wait};

pub const MARKED: &str = "marked-7f3a9c51-made-up-value";
pub const GRANT: &str = "exporter-shop";
const BOUND: Duration = Duration::from_secs(20);

pub fn eventually<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + BOUND;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[derive(Debug, Clone)]
pub struct Seen {
    pub line: String,
    pub headers: Vec<String>,
    pub body: String,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|h| {
            let (key, value) = h.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then_some(value)
        })
    }
}

pub struct Shop {
    pub port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Shop {
    pub fn open() -> Shop {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("address").port();
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let record = seen.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let record = record.clone();
                thread::spawn(move || answer(stream, &record));
            }
        });
        Shop { port, seen }
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().expect("seen").clone()
    }
}

fn answer(stream: TcpStream, record: &Mutex<Vec<Seen>>) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).expect("header");
        let header = header.trim_end().to_string();
        if header.is_empty() {
            break;
        }
        headers.push(header);
    }
    let mut seen = Seen {
        line: line.trim_end().to_string(),
        headers,
        body: String::new(),
    };
    let length = seen
        .header("content-length")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");
    seen.body = String::from_utf8_lossy(&body).into_owned();
    let auth = seen.header("authorization").unwrap_or("none").to_string();
    record.lock().expect("record").push(seen.clone());
    let mut out = stream;
    let path = seen.line.split(' ').nth(1).unwrap_or("/");
    if path.starts_with("/api/echo") {
        let half = auth.len() - MARKED.len().min(auth.len()) / 2;
        let head = format!(
            "HTTP/1.1 200 OK\r\nX-Echo: {auth}\r\nSet-Cookie: session={auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            auth.len()
        );
        let _ = out.write_all(head.as_bytes());
        let _ = out.write_all(&auth.as_bytes()[..half]);
        let _ = out.flush();
        thread::sleep(Duration::from_millis(100));
        let _ = out.write_all(&auth.as_bytes()[half..]);
    } else if path.starts_with("/api/elsewhere") {
        let _ = out.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/away\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
    } else if path.starts_with("/api/stream") {
        let _ = out.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        while out.write_all(b"tick\n").is_ok() {
            thread::sleep(Duration::from_millis(50));
        }
        seen.line = "the stream was cut".into();
        record.lock().expect("record").push(seen);
    } else if path.starts_with("/api/encoded") {
        let value = auth.trim_start_matches("Bearer ");
        let body = format!(
            "{{\"json\":{},\"percent\":\"{}\"}}",
            Value::from(value),
            value
                .bytes()
                .map(|b| format!("%{b:02X}"))
                .collect::<String>()
        );
        let _ = write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    } else if path.starts_with("/api/zipped") {
        let _ = out.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 6\r\nConnection: close\r\n\r\nzipped",
        );
    } else {
        let _ = out
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nshop\n");
    }
}

pub struct Stopped(pub Child);

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct Keyring {
    pub dir: PathBuf,
    pub address: String,
    daemon: Option<Stopped>,
    _bus: Stopped,
}

const BUS_CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path=SOCKET</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

fn missing_tool() -> Option<&'static str> {
    [
        "dbus-daemon",
        "gnome-keyring-daemon",
        "gdbus",
        "curl",
        "git",
    ]
    .into_iter()
    .find(|tool| {
        !std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .any(|dir| dir.join(tool).is_file())
    })
}

impl Keyring {
    pub fn open(name: &str) -> Option<Keyring> {
        if let Some(tool) = missing_tool() {
            assert!(std::env::var_os("CI").is_none(), "CI needs {tool}");
            eprintln!("skipped: no {tool}");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("fkr-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("run")).expect("keyring dir");
        let socket = dir.join("bus");
        let config = dir.join("bus.conf");
        fs::write(
            &config,
            BUS_CONFIG.replace("SOCKET", &socket.to_string_lossy()),
        )
        .expect("bus config");
        let bus = Command::new("dbus-daemon")
            .arg("--nofork")
            .arg(format!("--config-file={}", config.display()))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon");
        let mut keyring = Keyring {
            address: format!("unix:path={}", socket.display()),
            dir,
            daemon: None,
            _bus: Stopped(bus),
        };
        eventually("the private bus", || socket.exists().then_some(()));
        keyring.start();
        Some(keyring)
    }

    fn start(&mut self) {
        let mut daemon = Command::new("gnome-keyring-daemon")
            .args(["--foreground", "--components=secrets", "--unlock"])
            .arg(format!(
                "--control-directory={}",
                self.dir.join("run").display()
            ))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &self.dir)
            .env("XDG_DATA_HOME", self.dir.join("data"))
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("DBUS_SESSION_BUS_ADDRESS", &self.address)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("gnome-keyring-daemon");
        daemon
            .stdin
            .take()
            .expect("stdin")
            .write_all(b"made-up-login")
            .expect("unlock");
        self.daemon = Some(Stopped(daemon));
        eventually("the login collection", || {
            self.call("ReadAlias", &["default"])
                .is_some_and(|out| out.contains("/collection/"))
                .then_some(())
        });
    }

    fn call(&self, method: &str, args: &[&str]) -> Option<String> {
        let out = Command::new("gdbus")
            .args(["call", "--address", &self.address])
            .args(["--dest", "org.freedesktop.secrets"])
            .args(["--object-path", "/org/freedesktop/secrets"])
            .args([
                "--method",
                &format!("org.freedesktop.Secret.Service.{method}"),
            ])
            .args(args)
            .output()
            .expect("gdbus");
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn lock(&self) {
        let default = self.call("ReadAlias", &["default"]).expect("alias");
        let path = default.split('\'').nth(1).expect("a path").to_string();
        self.call("Lock", &[&format!("['{path}']")]).expect("lock");
    }

    pub fn move_the_items_to_a_locked_collection(&mut self) {
        self.daemon = None;
        let keyrings = self.dir.join("data/keyrings");
        fs::rename(
            keyrings.join("login.keyring"),
            keyrings.join("other.keyring"),
        )
        .expect("the login collection");
        self.start();
    }

    pub fn make_the_session_collection_the_default(&self) {
        let session = "/org/freedesktop/secrets/collection/session";
        self.call("SetAlias", &["default", session]).expect("alias");
    }

    pub fn unlock_as_a_person_does(&mut self) {
        self.daemon = None;
        self.start();
    }
}

impl Drop for Keyring {
    fn drop(&mut self) {
        self.daemon = None;
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub struct Rig {
    pub up: Option<Stopped>,
    pub env: Env,
    pub keyring: Keyring,
    pub shop: Shop,
    pub uid: String,
    pub said: Mutex<String>,
}

impl Rig {
    pub fn new(name: &str) -> Option<Rig> {
        let keyring = Keyring::open(name)?;
        let shop = Shop::open();
        let mut env = Env::new(name);
        env.set_var("DBUS_SESSION_BUS_ADDRESS", &keyring.address);
        let mut cfg = fs::read_to_string(&env.config).expect("config");
        cfg.push_str(&format!(
            "\n[broker.services.shop]\nurl = \"http://127.0.0.1:{}/api\"\nheader = \"Authorization: Bearer {{secret}}\"\nenv = {{ SHOP_URL = \"{{url}}\", SHOP_TOKEN = \"held-by-fleet\", NO_PROXY = \"internal.example\" }}\n",
            shop.port
        ));
        fs::write(&env.config, cfg).expect("config");
        env.apply(task("exporter", true)).ok();
        env.apply(task("other", true)).ok();
        env.reconcile().ok();
        let uid = uid_of(&env, "exporter");
        let mut rig = Rig {
            env,
            keyring,
            shop,
            uid,
            up: None,
            said: Mutex::default(),
        };
        rig.start();
        Some(rig)
    }

    pub fn start(&mut self) {
        let log = fs::File::create(self.env.root.join("up.log")).expect("log");
        let mut cmd = self.env.command(&["up", "--poll-ms", "100"]);
        cmd.stdout(log.try_clone().expect("log")).stderr(log);
        self.up = Some(Stopped(cmd.spawn().expect("fleet up")));
        eventually("the broker", || {
            let sources = self.env.fleet(&["secret", "sources"]);
            (sources.code == Some(0)).then_some(())
        });
    }

    pub fn stop(&mut self) {
        let mut up = self.up.take().expect("fleet up");
        up.0.kill().expect("kill");
        up.0.wait().expect("wait");
    }

    pub fn broker_pid(&self) -> Option<u32> {
        let up = self.up.as_ref()?.0.id();
        let children = fs::read_to_string(format!("/proc/{up}/task/{up}/children")).ok()?;
        children.split_whitespace().find_map(|pid| {
            let line = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            String::from_utf8_lossy(&line)
                .split('\0')
                .any(|arg| arg == "broker")
                .then(|| pid.parse().ok())?
        })
    }

    fn heard(&self, run: Run) -> Run {
        let mut said = self.said.lock().expect("said");
        said.push_str(&run.stdout);
        said.push_str(&run.stderr);
        run
    }

    pub fn person(&self, args: &[&str]) -> Run {
        self.heard(self.env.fleet(args))
    }

    pub fn types(&self, args: &[&str], input: &str) -> Run {
        self.heard(self.env.fleet_stdin(args, input))
    }

    pub fn inside(&self, name: &str, uid: &str, args: &[&str]) -> Run {
        let mut cmd = self.env.command(args);
        cmd.env("FLEET_TASK", name)
            .env("FLEET_TASK_UID", uid)
            .current_dir(self.checkout());
        self.heard(wait(cmd.spawn().expect("fleet inside a Task")))
    }

    pub fn worker(&self, args: &[&str]) -> Run {
        self.inside("exporter", &self.uid, args)
    }

    pub fn checkout(&self) -> PathBuf {
        let dir = self.env.root.join("checkout");
        if !dir.exists() {
            fs::create_dir_all(&dir).expect("checkout");
            let mut git = Command::new("git");
            git.args(["init", "-q"]).current_dir(&dir);
            for var in [
                "GIT_DIR",
                "GIT_WORK_TREE",
                "GIT_INDEX_FILE",
                "GIT_COMMON_DIR",
            ] {
                git.env_remove(var);
            }
            assert!(git.status().expect("git").success());
        }
        dir
    }

    pub fn fetch(&self, path: &str) -> Run {
        let script = format!("curl -sS -i -m 10 \"$SHOP_URL{path}\"");
        self.worker(&["grant", "use", GRANT, "--", "sh", "-c", &script])
    }

    pub fn secret(&self) {
        self.types(&["secret", "add", "shop-token", "--label", "Shop"], MARKED)
            .ok();
    }

    pub fn ask(&self) {
        self.worker(&[
            "grant",
            "ask",
            "--service",
            "shop",
            "--scope",
            "orders",
            "--reason",
            "Read orders.",
        ])
        .ok()
        .stdout_has(GRANT);
    }

    pub fn allowed(&self) {
        self.secret();
        self.ask();
        self.person(&["grant", "allow", GRANT, "--secret", "shop-token"])
            .ok();
    }

    pub fn ready_of(&self, grant: &str) -> Value {
        let grant = self.env.fleet(&["get", "grant", grant]).ok().json();
        grant["status"]["conditions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["type"] == "Ready")
            .cloned()
            .unwrap_or_default()
    }

    pub fn ready(&self) -> Value {
        self.ready_of(GRANT)
    }

    pub fn ready_becomes(&self, reason: &str) {
        self.reason_becomes(GRANT, reason);
    }

    pub fn reason_becomes(&self, grant: &str, reason: &str) {
        eventually(&format!("{grant}: Ready reason {reason}"), || {
            (self.ready_of(grant)["reason"] == reason).then_some(())
        });
    }

    pub fn uses(&self) -> Vec<Value> {
        let out = self.env.fleet(&["grant", "log", GRANT, "--json"]);
        out.ok().json().as_array().expect("a list").clone()
    }
}

pub fn uid_of(env: &Env, name: &str) -> String {
    env.get(name)["metadata"]["uid"]
        .as_str()
        .expect("a uid")
        .to_string()
}

pub fn files_that_hold(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            found.extend(files_that_hold(&path, needle));
        } else if fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        }) {
            found.push(path);
        }
    }
    found
}
