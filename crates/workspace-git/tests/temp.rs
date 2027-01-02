#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use workspace_git::{Answer, Config, discard, find_temp, make, make_temp, release};

const WORKSPACE_GIT: &str = env!("CARGO_BIN_EXE_workspace-git");

struct Sandbox {
    base: PathBuf,
    cfg: Config,
    _tmp: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Sandbox {
        let tmp = tempfile::tempdir().expect("tempdir");
        let base = tmp.path().to_path_buf();
        Sandbox {
            cfg: Config::new(base.join("root")),
            base,
            _tmp: tmp,
        }
    }

    fn used(&self, key: &str) -> PathBuf {
        let dir = make_temp(&self.cfg, key).expect("a temporary folder");
        fs::create_dir_all(dir.join("deep/er")).expect("a folder in it");
        fs::write(dir.join("deep/er/file"), "left behind").expect("a file in it");
        dir
    }

    fn folders_named(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.cfg.temp_root)
            .expect("the folders")
            .map(|entry| entry.expect("a folder").path())
            .filter(|path| !path.ends_with(".lock"))
            .collect()
    }

    fn wait_until_left(&self, what: &str, is_it: impl Fn(&[PathBuf]) -> bool) -> Vec<PathBuf> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let left = self.folders_named();
            if is_it(&left) {
                return left;
            }
            assert!(Instant::now() < deadline, "{what}: {left:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_until_none_is_left(&self) {
        self.wait_until_left("no folder", <[PathBuf]>::is_empty);
    }

    fn call(&self, program: &mut Command, mut request: Value) -> Value {
        request["root"] = json!(self.cfg.root);
        request["key"] = json!("t.one");
        let mut child = program
            .env("HOME", &self.base)
            .env_remove("XDG_STATE_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("workspace-git runs");
        let mut stdin = child.stdin.take().expect("its stdin");
        stdin
            .write_all(request.to_string().as_bytes())
            .expect("the request");
        drop(stdin);
        let out = child.wait_with_output().expect("an answer");
        serde_json::from_slice(&out.stdout).expect("JSON")
    }

    fn ask(&self, verb: &str, request: Value) -> Value {
        self.call(Command::new(WORKSPACE_GIT).arg(verb), request)
    }

    fn asked_folder(&self) -> PathBuf {
        let made = self.ask("temp", json!({"make": true}));
        PathBuf::from(made["temp"]["dir"].as_str().expect("a folder"))
    }

    fn mark_released(&self, key: &str) {
        let marks = self.cfg.root.join(".released-temp");
        fs::create_dir_all(&marks).expect("marks");
        fs::write(marks.join(key), "").expect("a mark");
    }

    fn stopped_release(&self, key: &str) {
        let dir = self.cfg.root.join(key);
        fs::create_dir_all(&dir).expect("a workspace");
        let record = json!({"urls": [], "dirs": [], "trees": [], "releasing": true});
        fs::write(dir.join(".fleet-workspace.json"), record.to_string()).expect("record");
    }
}

fn is_used(dir: &Path) -> bool {
    dir.join("deep/er/file").is_file()
}

#[test]
fn a_key_keeps_one_folder_until_its_release() {
    let s = Sandbox::new();
    let [one, two] = ["t.one", "t.two"].map(|key| s.used(key));
    assert_ne!(one, two);
    assert_eq!(make_temp(&s.cfg, "t.one").expect("the same folder"), one);
    assert!(is_used(&one), "asking again empties nothing");
    assert_eq!(find_temp(&s.cfg, "t.one").expect("found"), Some(one));

    release(&s.cfg, "t.one").expect("release");
    assert_eq!(find_temp(&s.cfg, "t.one").expect("found"), None);
    assert!(is_used(&two), "another key keeps its own");
    release(&s.cfg, "t.one").expect("a second release");
    discard(&s.cfg, "t.two").expect("discard");
    s.wait_until_none_is_left();
}

#[test]
fn a_release_that_fails_keeps_the_folder_and_the_next_one_removes_it() {
    let s = Sandbox::new();
    let dir = s.used("t.one");
    let record = s.cfg.root.join("t.one/.fleet-workspace.json");
    fs::create_dir_all(&record).expect("no record");
    release(&s.cfg, "t.one").expect_err("the record cannot be read");
    assert!(is_used(&dir));
    fs::remove_dir(&record).expect("remove");
    release(&s.cfg, "t.one").expect("release");
    s.wait_until_none_is_left();
}

#[test]
fn a_release_that_runs_again_removes_the_folder() {
    let s = Sandbox::new();
    s.used("t.one");
    s.stopped_release("t.one");
    release(&s.cfg, "t.one").expect("release");
    assert!(!s.cfg.root.join("t.one").exists());
    s.wait_until_none_is_left();
}

#[test]
fn a_release_that_sets_a_folder_aside_removes_the_temporary_one() {
    let s = Sandbox::new();
    s.used("t.one");
    let unknown = s.cfg.root.join("t.one/unknown");
    fs::create_dir_all(&unknown).expect("a folder no repository knows");
    fs::write(unknown.join("work"), "work").expect("work");
    release(&s.cfg, "t.one").expect("release");
    assert!(s.cfg.root.join(".set-aside/t.one").is_dir());
    s.wait_until_none_is_left();
}

#[test]
fn a_make_that_finishes_an_old_release_keeps_the_folder() {
    let s = Sandbox::new();
    let dir = s.used("t.one");
    s.stopped_release("t.one");
    let made = make(&s.cfg, "t.one", &[]).expect("make");
    assert!(
        matches!(made, Answer::Made { adopted: false, .. }),
        "{made:?}"
    );
    assert!(is_used(&dir));
}

fn allow(dir: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(dir, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[test]
fn a_folder_that_cannot_be_deleted_goes_behind_the_others_and_is_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let closed = s.used("t.one").join("deep");
    allow(&closed, 0o000);
    if fs::read_dir(&closed).is_ok() {
        return;
    }
    release(&s.cfg, "t.one").expect("release");
    assert_eq!(find_temp(&s.cfg, "t.one").expect("found"), None);
    let left = s.wait_until_left("one folder", |left| left.len() == 1);

    let again = s.used("t.one");
    release(&s.cfg, "t.two").expect("release");
    s.wait_until_left("the tried folder behind the others", |now| {
        now.len() == 2 && now.iter().any(|path| *path != again && *path > left[0])
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while s.folders_named() != std::slice::from_ref(&again) {
        assert!(Instant::now() < deadline, "{:?}", s.folders_named());
        for tried in s.folders_named().iter().filter(|path| **path != again) {
            let open = fs::Permissions::from_mode(0o700);
            let _ = fs::set_permissions(tried.join("deep"), open);
        }
        release(&s.cfg, "t.two").expect("release");
    }
    assert!(is_used(&again), "a folder in use stays");
}

#[test]
fn a_folder_that_cannot_be_moved_holds_up_no_release_and_goes_with_a_later_one() {
    let s = Sandbox::new();
    let dir = s.used("t.one");
    allow(&s.cfg.temp_root, 0o500);
    if fs::write(s.cfg.temp_root.join("probe"), "").is_ok() {
        return;
    }
    release(&s.cfg, "t.one").expect("release");
    release(&s.cfg, "t.one").expect("a second release");
    assert!(is_used(&dir));

    allow(&s.cfg.temp_root, 0o700);
    release(&s.cfg, "t.two").expect("release");
    s.wait_until_none_is_left();
}

#[test]
fn a_folder_that_a_start_may_be_taking_back_is_not_marked() {
    let s = Sandbox::new();
    let dir = s.used("t.one");
    let start = fs::File::create(s.cfg.temp_root.join(".lock")).expect("the lock");
    start.lock().expect("locked");
    allow(&s.cfg.temp_root, 0o500);
    if fs::write(s.cfg.temp_root.join("probe"), "").is_ok() {
        return;
    }
    release(&s.cfg, "t.one").expect("release");
    drop(start);

    allow(&s.cfg.temp_root, 0o700);
    release(&s.cfg, "t.two").expect("release");
    assert!(is_used(&dir), "the folder of a session that started again");
}

#[test]
fn a_new_session_takes_back_a_folder_that_could_not_be_moved() {
    let s = Sandbox::new();
    let dir = s.used("t.one");
    s.mark_released("t.one");
    assert_eq!(make_temp(&s.cfg, "t.one").expect("its folder"), dir);
    release(&s.cfg, "t.two").expect("release");
    assert!(is_used(&dir), "no sweep takes the folder of a live session");
}

#[test]
fn a_release_answers_while_a_sweep_still_runs() {
    let s = Sandbox::new();
    s.used("t.one");
    s.mark_released("t.two");
    let held = fs::File::create(s.cfg.temp_root.join(".lock")).expect("the lock");
    held.lock().expect("locked");
    let asked = Instant::now();
    release(&s.cfg, "t.one").expect("release");
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert_eq!(find_temp(&s.cfg, "t.one").expect("found"), None);
}

#[test]
fn a_mount_in_a_folder_keeps_the_files_behind_it() {
    let s = Sandbox::new();
    let in_a_namespace = |script: &str| {
        Command::new("unshare")
            .args(["-rm", "sh", "-ec", script, "sh"])
            .args([&s.base, Path::new(WORKSPACE_GIT)])
            .env("HOME", &s.base)
            .env_remove("XDG_STATE_HOME")
            .output()
    };
    if !in_a_namespace("mkdir \"$1/try\"; mount --bind \"$1/try\" \"$1/try\"")
        .is_ok_and(|out| out.status.success())
    {
        eprintln!("skipping: no private mount namespace here");
        return;
    }
    let outside = s.base.join("outside");
    fs::create_dir_all(&outside).expect("a folder outside");
    fs::write(outside.join("kept"), "work").expect("a file outside");
    let released = in_a_namespace(
        r#"
        ask() { printf '{"root":"%s/root","key":"t.one"%s}' "$base" "$2" | "$program" "$1"; }
        base=$1 program=$2
        ask temp ',"make":true' > /dev/null
        for dir in "$base"/.local/state/fleet/t/*; do
            mkdir "$dir/a mount"
            mount --bind "$base/outside" "$dir/a mount"
        done
        ask release ''
        ls "$base"/.local/state/fleet/t/*/"a mount"
        "#,
    )
    .expect("unshare");
    let said = String::from_utf8_lossy(&released.stdout).into_owned();
    assert!(
        said.contains("released") && said.contains("kept"),
        "{said}{}",
        String::from_utf8_lossy(&released.stderr)
    );
    assert!(outside.join("kept").is_file());
}

#[test]
fn a_folder_is_private_and_no_link_is_followed() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let s = Sandbox::new();
    let dir = s.used("t.one");
    allow(&dir, 0o755);
    make_temp(&s.cfg, "t.one").expect("the same folder");
    for private in [&s.cfg.temp_root, &dir] {
        let mode = fs::metadata(private)
            .expect("its mode")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700, "{}", private.display());
    }
    let outside = s.base.join("outside");
    fs::create_dir_all(&outside).expect("a folder outside");
    fs::write(outside.join("kept"), "work").expect("a file outside");
    symlink(&outside, dir.join("link")).expect("a link in it");
    fs::set_permissions(dir.join("deep/er"), fs::Permissions::from_mode(0o555)).expect("chmod");
    release(&s.cfg, "t.one").expect("release");
    s.wait_until_none_is_left();

    symlink(&outside, &dir).expect("a link in its place");
    make_temp(&s.cfg, "t.one").expect_err("a link is no folder of its own");
    assert_eq!(find_temp(&s.cfg, "t.one").expect("found"), None);
    release(&s.cfg, "t.one").expect("release");
    s.wait_until_none_is_left();
    assert!(outside.join("kept").is_file());
}

#[test]
fn a_parent_that_is_a_link_is_refused_and_left_alone() {
    let s = Sandbox::new();
    let elsewhere = s.used("t.one");
    let link = s.base.join("link");
    std::os::unix::fs::symlink(&s.cfg.temp_root, &link).expect("a link");
    let linked = Config {
        temp_root: link,
        ..s.cfg.clone()
    };
    make_temp(&linked, "t.one").expect_err("a link");
    release(&linked, "t.one").expect("release");
    assert!(is_used(&elsewhere));
}

#[test]
fn a_home_that_holds_no_folder_holds_up_no_release() {
    let s = Sandbox::new();
    let file = s.base.join("file");
    fs::write(&file, "").expect("a file");
    let below_a_file = Config {
        temp_root: file.join("tmp"),
        ..s.cfg.clone()
    };
    make_temp(&below_a_file, "t.one").expect_err("no place for a folder");
    release(&below_a_file, "t.one").expect("release");
}

#[test]
fn the_program_makes_finds_and_releases_the_folder_in_the_home() {
    let s = Sandbox::new();
    assert_eq!(s.ask("temp", json!({"make": false})), "none");
    let dir = s.asked_folder();
    let found = s.ask("temp", json!({"make": false}));
    assert_eq!(found["temp"]["dir"], json!(dir));
    let parent = s.base.join(".local/state/fleet/t");
    assert_eq!(dir.parent(), Some(parent.as_path()));
    assert_eq!(s.ask("release", json!({})), "released");
    assert!(!dir.exists());
}

#[test]
fn the_path_below_the_home_leaves_room_for_a_socket() {
    let s = Sandbox::new();
    let dir = s.asked_folder();
    let below_the_home = dir.strip_prefix(&s.base).expect("in the home");
    assert!(
        below_the_home.as_os_str().len() <= 33,
        "a longer path breaks sockets: {}",
        below_the_home.display()
    );
}

#[test]
fn a_release_answers_when_no_thread_can_be_made() {
    let s = Sandbox::new();
    let dir = s.asked_folder();
    let released = s.call(
        Command::new("bash").args(["-c", "ulimit -u 1; exec \"$0\" release", WORKSPACE_GIT]),
        json!({}),
    );
    assert_eq!(released, "released");
    assert!(!dir.exists());
}
