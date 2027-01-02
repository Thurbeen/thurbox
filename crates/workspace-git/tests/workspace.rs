use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use workspace_git::{Answer, Config, discard, inspect, make, release};

const GIT_LOCATION_ENV: [&str; 10] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

fn git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    for var in GIT_LOCATION_ENV {
        cmd.env_remove(var);
    }
    let out = cmd
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Sandbox {
    _tmp: tempfile::TempDir,
    base: PathBuf,
    cfg: Config,
}

impl Sandbox {
    fn new() -> Sandbox {
        let tmp = tempfile::tempdir().expect("tempdir");
        let base = plain(tmp.path().canonicalize().expect("canonical tempdir"));
        let cfg = Config::new(base.join("root"));
        Sandbox {
            _tmp: tmp,
            base,
            cfg,
        }
    }

    fn origin(&self, name: &str) -> PathBuf {
        let dir = self.base.join(name);
        fs::create_dir_all(&dir).expect("origin dir");
        git(&dir, &["init", "-q"]);
        fs::write(dir.join("README"), format!("{name}\n")).expect("README");
        git(&dir, &["add", "README"]);
        git(&dir, &["commit", "-q", "-m", "first"]);
        dir
    }

    fn bare(&self, name: &str) -> PathBuf {
        let origin = self.origin(&format!("{name}-work"));
        let bare = self.base.join(format!("{name}.git"));
        git(
            &self.base,
            &[
                "clone",
                "-q",
                "--bare",
                &origin.display().to_string(),
                &bare.display().to_string(),
            ],
        );
        bare
    }

    fn branch(&self, origin: &Path, branch: &str, file: &str) {
        git(origin, &["checkout", "-q", "-b", branch]);
        fs::write(origin.join(file), branch).expect("branch file");
        git(origin, &["add", file]);
        git(origin, &["commit", "-q", "-m", branch]);
        git(origin, &["checkout", "-q", "main"]);
    }

    fn make(&self, key: &str, urls: &[String]) -> Answer {
        make(&self.cfg, key, urls).expect("an answer")
    }

    fn made(&self, key: &str, urls: &[String]) -> (Vec<String>, bool) {
        match self.make(key, urls) {
            Answer::Made { dirs, adopted } => (dirs, adopted),
            other => panic!("expected Made, got {other:?}"),
        }
    }

    fn source(&self) -> PathBuf {
        let mut sources: Vec<PathBuf> = fs::read_dir(self.cfg.root.join(".sources"))
            .expect("sources")
            .map(|e| e.expect("entry").path())
            .filter(|p| p.is_dir())
            .collect();
        assert_eq!(sources.len(), 1, "one source: {sources:?}");
        sources.remove(0)
    }
}

fn url(scheme: &str, path: &Path) -> String {
    let text = path.display().to_string().replace('\\', "/");
    if text.starts_with('/') {
        format!("{scheme}://{text}")
    } else {
        format!("{scheme}:///{text}")
    }
}

fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) => PathBuf::from(rest),
        None => path,
    }
}

fn lists_worktree(listed: &str, tree: &Path) -> bool {
    let canonical = |p: &Path| plain(p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
    let tree = canonical(tree);
    listed
        .lines()
        .filter_map(|l| l.strip_prefix("worktree "))
        .any(|p| canonical(Path::new(p)) == tree)
}

fn main_checkout(checkout: &Path) -> PathBuf {
    plain(checkout.canonicalize().expect("canonical checkout"))
}

fn branch_of(dir: &str) -> String {
    git(Path::new(dir), &["branch", "--show-current"])
}

#[test]
fn one_git_url_makes_a_worktree_on_a_branch_named_after_the_key() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let (dirs, adopted) = s.made("t.one", &[url("git+file", &origin)]);
    assert!(!adopted);
    assert_eq!(
        dirs,
        [s.cfg.root.join("t.one").join("app").display().to_string()]
    );
    assert_eq!(
        fs::read_to_string(Path::new(&dirs[0]).join("README"))
            .unwrap()
            .replace("\r\n", "\n"),
        "app\n"
    );
    assert_eq!(branch_of(&dirs[0]), "t.one");
    assert!(s.cfg.root.join("t.one/.fleet-workspace.json").is_file());
}

#[test]
fn a_second_call_with_the_key_adopts_the_same_directories() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let urls = [url("git+file", &origin)];
    let (first, _) = s.made("t.again", &urls);
    let (second, adopted) = s.made("t.again", &urls);
    assert!(adopted);
    assert_eq!(first, second);
}

#[test]
fn the_same_key_with_other_urls_fails() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let lib = s.origin("lib");
    s.made("t.other", &[url("git+file", &app)]);
    match s.make("t.other", &[url("git+file", &lib)]) {
        Answer::Failed { why } => assert!(why.contains("other URLs"), "{why}"),
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn several_urls_answer_one_directory_each_in_order() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let lib = s.origin("lib");
    let notes = s.base.join("notes");
    fs::create_dir_all(&notes).unwrap();
    let (dirs, _) = s.made(
        "t.many",
        &[
            url("git+file", &app),
            url("git+file", &lib),
            url("file", &notes),
        ],
    );
    assert_eq!(
        dirs,
        [
            s.cfg.root.join("t.many").join("app").display().to_string(),
            s.cfg.root.join("t.many").join("lib").display().to_string(),
            notes.display().to_string(),
        ]
    );
    assert_eq!(
        fs::read_to_string(Path::new(&dirs[1]).join("README"))
            .unwrap()
            .replace("\r\n", "\n"),
        "lib\n"
    );
}

#[test]
fn a_branch_query_checks_out_an_existing_branch() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    s.branch(&origin, "feat-x", "x.txt");
    let (dirs, _) = s.made(
        "t.existing",
        &[format!("{}?branch=feat-x#main", url("git+file", &origin))],
    );
    assert_eq!(branch_of(&dirs[0]), "feat-x");
    assert!(
        Path::new(&dirs[0]).join("x.txt").is_file(),
        "the branch's own file"
    );
}

#[test]
fn a_branch_query_makes_a_new_branch_from_the_fragment() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    s.branch(&origin, "v2", "v2.txt");
    let (dirs, _) = s.made(
        "t.new",
        &[format!("{}?branch=fresh#v2", url("git+file", &origin))],
    );
    assert_eq!(branch_of(&dirs[0]), "fresh");
    assert!(Path::new(&dirs[0]).join("v2.txt").is_file(), "made from v2");
}

#[test]
fn a_fragment_alone_bases_the_key_branch_on_it() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    s.branch(&origin, "v2", "v2.txt");
    let (dirs, _) = s.made("t.frag", &[format!("{}#v2", url("git+file", &origin))]);
    assert_eq!(branch_of(&dirs[0]), "t.frag");
    assert!(Path::new(&dirs[0]).join("v2.txt").is_file());
}

#[test]
fn a_branch_checked_out_elsewhere_gets_a_numbered_one() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let u = format!("{}?branch=shared", url("git+file", &origin));
    let (one, _) = s.made("t.first", std::slice::from_ref(&u));
    let (two, _) = s.made("t.second", &[u]);
    assert_eq!(branch_of(&one[0]), "shared");
    assert_eq!(branch_of(&two[0]), "shared-2");
}

#[test]
fn a_dirty_release_is_preserved_and_a_git_file_url_restores_it() {
    let s = Sandbox::new();
    let origin = s.bare("app");
    let (dirs, _) = s.made("t.dirty", &[url("git+file", &origin)]);
    let tree = PathBuf::from(&dirs[0]);
    fs::write(tree.join("README"), "edited\n").unwrap();
    fs::write(tree.join("new.txt"), "untracked\n").unwrap();
    release(&s.cfg, "t.dirty").expect("release");
    assert!(!tree.exists(), "the worktree goes");
    assert!(
        !s.cfg.root.join("t.dirty").exists(),
        "the key's directory goes"
    );
    let source = s.source();
    let preserved = "refs/fleet/preserved/t.dirty/app";
    git(&source, &["rev-parse", "--verify", preserved]);
    git(&source, &["rev-parse", "--verify", "refs/heads/t.dirty"]);

    let restore = format!("{}#{preserved}", url("git+file", &source));
    let (back, _) = s.made("t.restored", &[restore]);
    let tree = Path::new(&back[0]);
    // `core.autocrlf` on a Windows runner checks out CRLF.
    let text = |name: &str| {
        fs::read_to_string(tree.join(name))
            .unwrap()
            .replace("\r\n", "\n")
    };
    assert_eq!(text("README"), "edited\n");
    assert_eq!(text("new.txt"), "untracked\n");
}

#[cfg(unix)]
#[test]
fn a_release_removes_read_only_directories_after_preserving_the_work() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let origin = s.bare("app");
    let (dirs, _) = s.made("t.read-only", &[url("git+file", &origin)]);
    let tree = PathBuf::from(&dirs[0]);
    fs::write(tree.join("new.txt"), "kept\n").unwrap();
    let build = tree.join("target").join("debug");
    fs::create_dir_all(&build).unwrap();
    fs::write(build.join("out"), "binary").unwrap();
    let read_only = fs::Permissions::from_mode(0o555);
    fs::set_permissions(&build, read_only.clone()).unwrap();
    fs::set_permissions(tree.join("target"), read_only).unwrap();
    if fs::remove_file(build.join("out")).is_ok() {
        return;
    }
    let released = release(&s.cfg, "t.read-only");
    if build.exists() {
        let writable = fs::Permissions::from_mode(0o755);
        let _ = fs::set_permissions(tree.join("target"), writable.clone());
        let _ = fs::set_permissions(&build, writable);
    }
    released.expect("release");
    assert!(!tree.exists(), "the worktree goes");
    let source = s.source();
    let preserved = "refs/fleet/preserved/t.read-only/app";
    assert_eq!(
        git(&source, &["show", &format!("{preserved}:new.txt")]),
        "kept"
    );
}

#[cfg(unix)]
#[test]
fn a_release_removes_what_git_left_of_a_read_only_worktree_root() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let origin = s.bare("app");
    let (dirs, _) = s.made("t.root", &[url("git+file", &origin)]);
    let tree = PathBuf::from(&dirs[0]);
    fs::write(tree.join("new.txt"), "kept\n").unwrap();
    fs::set_permissions(&tree, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::remove_file(tree.join("new.txt")).is_ok() {
        return;
    }
    let released = release(&s.cfg, "t.root");
    if tree.exists() {
        let _ = fs::set_permissions(&tree, fs::Permissions::from_mode(0o755));
    }
    released.expect("release");
    assert!(!tree.exists(), "the worktree goes");
    let preserved = "refs/fleet/preserved/t.root/app";
    assert_eq!(
        git(&s.source(), &["show", &format!("{preserved}:new.txt")]),
        "kept"
    );
}

#[cfg(unix)]
#[test]
fn a_release_moves_a_read_only_folder_beside_the_worktrees_aside() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let origin = s.bare("app");
    let (dirs, _) = s.made("t.beside", &[url("git+file", &origin)]);
    let key_dir = PathBuf::from(&dirs[0]).parent().unwrap().to_path_buf();
    let stray = key_dir.join("stray");
    fs::create_dir_all(&stray).unwrap();
    fs::write(stray.join("out"), "left").unwrap();
    fs::set_permissions(&stray, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::remove_file(stray.join("out")).is_ok() {
        return;
    }
    let released = release(&s.cfg, "t.beside");
    if stray.exists() {
        let _ = fs::set_permissions(&stray, fs::Permissions::from_mode(0o755));
    }
    released.expect("release");
    assert!(!key_dir.exists(), "the key's directory goes");
    let out = set_aside(&s, "t.beside")[0].join("out");
    assert_eq!(fs::read_to_string(out).expect("out"), "left");
}

#[test]
fn a_clean_release_preserves_nothing_and_keeps_the_branch() {
    let s = Sandbox::new();
    let origin = s.bare("app");
    s.made("t.clean", &[url("git+file", &origin)]);
    release(&s.cfg, "t.clean").expect("release");
    let source = s.source();
    assert_eq!(git(&source, &["for-each-ref", "refs/fleet/preserved"]), "");
    git(&source, &["rev-parse", "--verify", "refs/heads/t.clean"]);
}

#[test]
fn a_file_url_is_used_as_it_is_and_survives_release() {
    let s = Sandbox::new();
    let notes = s.base.join("my notes");
    fs::create_dir_all(&notes).unwrap();
    fs::write(notes.join("n.txt"), "keep").unwrap();
    let (dirs, _) = s.made("t.file", &[url("file", &s.base.join("my%20notes"))]);
    assert_eq!(dirs, [notes.display().to_string()]);
    let (_, adopted) = s.made("t.file", &[url("file", &s.base.join("my%20notes"))]);
    assert!(adopted);
    release(&s.cfg, "t.file").expect("release");
    assert_eq!(fs::read_to_string(notes.join("n.txt")).unwrap(), "keep");
}

#[test]
fn a_scheme_it_does_not_handle_is_unsupported() {
    let s = Sandbox::new();
    let answer = s.make("t.hg", &["hg+https://example.invalid/r".to_string()]);
    assert!(
        matches!(&answer, Answer::Unsupported { url } if url == "hg+https://example.invalid/r"),
        "{answer:?}"
    );
}

#[test]
fn a_partial_workspace_is_rolled_back_and_made_again() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    fs::create_dir_all(s.cfg.root.join("t.partial/app")).unwrap();
    fs::write(s.cfg.root.join("t.partial/app/stale"), "x").unwrap();
    let (dirs, adopted) = s.made("t.partial", &[url("git+file", &origin)]);
    assert!(!adopted);
    assert!(!Path::new(&dirs[0]).join("stale").exists());
    assert_eq!(branch_of(&dirs[0]), "t.partial");
}

#[test]
fn a_failing_url_rolls_back_what_was_made() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let answer = s.make(
        "t.fails",
        &[
            url("git+file", &origin),
            url("git+file", &s.base.join("missing")),
        ],
    );
    assert!(matches!(answer, Answer::Failed { .. }), "{answer:?}");
    assert!(
        !s.cfg.root.join("t.fails").exists(),
        "nothing of the key is left"
    );
    let worktrees = git(&origin, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("t.fails"), "{worktrees}");
}

#[test]
fn preserved_work_past_its_retention_is_pruned_on_the_next_call() {
    let mut s = Sandbox::new();
    s.cfg.preserve_days = 0;
    let origin = s.bare("app");
    let (dirs, _) = s.made("t.old", &[url("git+file", &origin)]);
    fs::write(Path::new(&dirs[0]).join("w.txt"), "w").unwrap();
    release(&s.cfg, "t.old").expect("release");
    let source = s.source();
    git(
        &source,
        &["rev-parse", "--verify", "refs/fleet/preserved/t.old/app"],
    );
    s.made("t.next", &[url("git+file", &origin)]);
    assert_eq!(git(&source, &["for-each-ref", "refs/fleet/preserved"]), "");
}

#[test]
fn a_released_branch_origin_already_has_is_pruned() {
    let s = Sandbox::new();
    let origin = s.bare("app");
    let root = s.cfg.root.display().to_string();
    let urls = [url("git+file", &origin)];
    let run = |verb: &str, key: &str| {
        let mut request = serde_json::json!({"root": root, "key": key});
        if verb == "make" {
            request["urls"] = serde_json::json!(urls);
        }
        run_program(verb, request)
    };
    run("make", "t.merged");
    assert_eq!(run("release", "t.merged"), serde_json::json!("released"));
    run("make", "t.after");
    let heads = git(
        &s.source(),
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    assert!(!heads.contains("t.merged"), "{heads}");
    assert!(heads.contains("t.after"), "a branch in use stays: {heads}");
}

fn run_program(verb: &str, request: serde_json::Value) -> serde_json::Value {
    let home = tempfile::tempdir().expect("a home");
    let mut child = Command::new(env!("CARGO_BIN_EXE_workspace-git"))
        .arg(verb)
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env_remove("XDG_STATE_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run workspace-git");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).expect("JSON")
}

#[test]
fn the_program_answers_a_make_and_a_release_as_json() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let root = s.cfg.root.display().to_string();
    let made = run_program(
        "make",
        serde_json::json!({"root": root, "key": "t.cli", "urls": [url("git+file", &origin)]}),
    );
    assert_eq!(made["made"]["adopted"], false, "{made}");
    assert_eq!(
        made["made"]["dirs"][0],
        s.cfg.root.join("t.cli").join("app").display().to_string()
    );
    let released = run_program("release", serde_json::json!({"root": root, "key": "t.cli"}));
    assert_eq!(released, serde_json::json!("released"));
    assert!(!s.cfg.root.join("t.cli").exists());
}

#[test]
fn a_discard_removes_the_workspace_and_preserves_nothing() {
    let s = Sandbox::new();
    let origin = s.bare("app");
    let (dirs, _) = s.made("t.discard", &[url("git+file", &origin)]);
    fs::write(Path::new(&dirs[0]).join("setup.txt"), "made by setup").unwrap();
    workspace_git::discard(&s.cfg, "t.discard").expect("discard");
    assert!(!s.cfg.root.join("t.discard").exists());
    assert_eq!(
        git(&s.source(), &["for-each-ref", "refs/fleet/preserved"]),
        ""
    );
}

#[test]
fn inspect_answers_the_urls_and_directories_of_a_whole_workspace() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let urls = [url("git+file", &origin)];
    assert_eq!(
        workspace_git::inspect(&s.cfg, "t.seen").expect("inspect"),
        None
    );
    let (dirs, _) = s.made("t.seen", &urls);
    assert_eq!(
        workspace_git::inspect(&s.cfg, "t.seen").expect("inspect"),
        Some(workspace_git::Workspace {
            urls: urls.to_vec(),
            dirs
        })
    );
}

#[test]
fn concurrent_makes_of_one_new_repository_all_succeed() {
    for round in 0..4 {
        let sandbox = Sandbox::new();
        let origin = sandbox.origin("app");
        let url = url("git+file", &origin);
        let answers: Vec<Answer> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..6)
                .map(|i| {
                    let cfg = sandbox.cfg.clone();
                    let url = url.clone();
                    scope.spawn(move || make(&cfg, &format!("k.{i}"), &[url]).expect("answer"))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("thread"))
                .collect()
        });
        for answer in answers {
            assert!(
                matches!(answer, Answer::Made { .. }),
                "round {round}: {answer:?}"
            );
        }
    }
}

#[test]
fn a_local_checkout_gets_a_worktree_of_itself() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let (dirs, _) = s.made(
        "t.co",
        &[format!("{}?branch=feature#main", url("git+file", &origin))],
    );
    let tree = PathBuf::from(&dirs[0]);
    let listed = git(&origin, &["worktree", "list", "--porcelain"]);
    assert!(
        lists_worktree(&listed, &tree),
        "the checkout lists the worktree: {listed}"
    );
    fs::write(tree.join("work.txt"), "work\n").unwrap();
    git(&tree, &["add", "work.txt"]);
    git(&tree, &["commit", "-q", "-m", "work"]);
    assert_eq!(
        git(&origin, &["log", "-1", "--format=%s", "feature"]),
        "work",
        "the commit is on the checkout's own branch"
    );
    assert!(
        !s.cfg
            .root
            .join(".sources")
            .read_dir()
            .map(|mut d| d.any(|e| e.unwrap().path().is_dir()))
            .unwrap_or(false),
        "no source of its own"
    );
}

fn behind_checkout(s: &Sandbox) -> (PathBuf, String) {
    let upstream = s.bare("app");
    let checkout = s.base.join("app");
    git(
        &s.base,
        &[
            "clone",
            "-q",
            &upstream.display().to_string(),
            &checkout.display().to_string(),
        ],
    );
    let work = s.base.join("app-work");
    fs::write(work.join("moved.txt"), "moved\n").unwrap();
    git(&work, &["add", "moved.txt"]);
    git(&work, &["commit", "-q", "-m", "moved"]);
    git(
        &work,
        &["push", "-q", &upstream.display().to_string(), "main"],
    );
    (checkout, git(&work, &["rev-parse", "HEAD"]))
}

#[test]
fn a_checkouts_default_base_is_its_freshly_fetched_upstream() {
    let s = Sandbox::new();
    let (checkout, moved) = behind_checkout(&s);
    let (dirs, _) = s.made(
        "t.up",
        &[format!("{}?branch=fresh", url("git+file", &checkout))],
    );
    assert_eq!(git(Path::new(&dirs[0]), &["rev-parse", "HEAD"]), moved);
}

#[test]
fn an_origin_base_on_a_checkout_is_fetched_before_the_make() {
    let s = Sandbox::new();
    let (checkout, moved) = behind_checkout(&s);
    let (dirs, _) = s.made(
        "t.origin",
        &[format!(
            "{}?branch=fresh#origin/main",
            url("git+file", &checkout)
        )],
    );
    assert_eq!(git(Path::new(&dirs[0]), &["rev-parse", "HEAD"]), moved);
}

#[test]
fn a_checkout_follows_an_upstream_that_changed_its_default_branch() {
    let s = Sandbox::new();
    let (checkout, _) = behind_checkout(&s);
    let upstream = s.base.join("app.git");
    let work = s.base.join("app-work");
    git(&work, &["checkout", "-q", "-b", "develop"]);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "develop"]);
    git(
        &work,
        &["push", "-q", &upstream.display().to_string(), "develop"],
    );
    git(&upstream, &["symbolic-ref", "HEAD", "refs/heads/develop"]);
    let develop = git(&work, &["rev-parse", "HEAD"]);
    let (dirs, _) = s.made(
        "t.moved",
        &[format!("{}?branch=fresh", url("git+file", &checkout))],
    );
    assert_eq!(git(Path::new(&dirs[0]), &["rev-parse", "HEAD"]), develop);
}

#[test]
fn without_origin_head_the_default_is_origin_main_then_master() {
    for branch in ["main", "master"] {
        let s = Sandbox::new();
        let (checkout, moved) = behind_checkout(&s);
        if branch == "master" {
            let upstream = s.base.join("app.git");
            git(&upstream, &["branch", "-m", "main", "master"]);
            git(&checkout, &["branch", "-m", "main", "master"]);
            git(&checkout, &["update-ref", "-d", "refs/remotes/origin/main"]);
        }
        git(&checkout, &["remote", "set-head", "origin", "-d"]);
        git(
            &checkout,
            &["config", "remote.origin.followRemoteHEAD", "never"],
        );
        let (dirs, _) = s.made(
            "t.fallback",
            &[format!("{}?branch=fresh", url("git+file", &checkout))],
        );
        assert_eq!(
            git(Path::new(&dirs[0]), &["rev-parse", "HEAD"]),
            moved,
            "from origin/{branch}"
        );
    }
}

#[test]
fn an_origin_base_wins_over_a_local_branch_of_that_name() {
    let s = Sandbox::new();
    let (checkout, moved) = behind_checkout(&s);
    git(&checkout, &["branch", "origin/main", "main"]);
    git(&checkout, &["tag", "origin/main", "main"]);
    let (dirs, _) = s.made(
        "t.shadow",
        &[format!(
            "{}?branch=fresh#origin/main",
            url("git+file", &checkout)
        )],
    );
    assert_eq!(git(Path::new(&dirs[0]), &["rev-parse", "HEAD"]), moved);
}

#[test]
fn a_local_base_on_a_checkout_is_its_own_branch() {
    let s = Sandbox::new();
    let (checkout, _) = behind_checkout(&s);
    let local = git(&checkout, &["rev-parse", "main"]);
    let (dirs, _) = s.made(
        "t.local",
        &[format!("{}?branch=fresh#main", url("git+file", &checkout))],
    );
    assert_eq!(git(Path::new(&dirs[0]), &["rev-parse", "HEAD"]), local);
}

#[test]
fn an_existing_branch_of_a_checkout_is_its_real_branch() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    s.branch(&origin, "feat-x", "x.txt");
    let (dirs, _) = s.made(
        "t.real",
        &[format!("{}?branch=feat-x#main", url("git+file", &origin))],
    );
    let tree = PathBuf::from(&dirs[0]);
    assert_eq!(branch_of(&dirs[0]), "feat-x");
    fs::write(tree.join("more.txt"), "more\n").unwrap();
    git(&tree, &["add", "more.txt"]);
    git(&tree, &["commit", "-q", "-m", "more"]);
    assert_eq!(
        git(&origin, &["log", "-1", "--format=%s", "feat-x"]),
        "more"
    );
}

#[test]
fn a_release_preserves_a_checkouts_dirty_work_in_the_checkout() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let (dirs, _) = s.made(
        "t.keep",
        &[format!("{}?branch=keep#main", url("git+file", &origin))],
    );
    let tree = PathBuf::from(&dirs[0]);
    fs::write(tree.join("draft.txt"), "draft\n").unwrap();
    release(&s.cfg, "t.keep").expect("release");
    assert!(!tree.exists(), "the worktree goes");
    let listed = git(&origin, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("t.keep"), "{listed}");
    let preserved = "refs/fleet/preserved/t.keep/app";
    assert_eq!(
        git(&origin, &["show", &format!("{preserved}:draft.txt")]),
        "draft"
    );
    git(&origin, &["rev-parse", "--verify", "refs/heads/keep"]);
    assert!(
        git(&origin, &["status", "--porcelain"]).is_empty(),
        "nothing is left in the user's working tree"
    );
}

fn repository_lock(root: &Path, repository: &Path) -> fs::File {
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(repository.display().to_string().as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    fs::create_dir_all(root.join(".sources")).unwrap();
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join(".sources").join(format!("{digest}.lock")))
        .unwrap()
}

#[test]
fn the_retention_leaves_a_repository_another_call_holds() {
    let mut s = Sandbox::new();
    s.cfg.preserve_days = 0;
    let remote = s.bare("app");
    let (dirs, _) = s.made("t.held", &[url("git+file", &remote)]);
    fs::write(Path::new(&dirs[0]).join("w.txt"), "w").unwrap();
    release(&s.cfg, "t.held").expect("release");
    let source = s.source();
    let preserved = "refs/fleet/preserved/t.held/app";
    let other = s.origin("other");

    let held = repository_lock(&s.cfg.root, &source);
    held.lock().unwrap();
    s.made("t.during", &[url("git+file", &other)]);
    git(&source, &["rev-parse", "--verify", preserved]);
    drop(held);

    s.made("t.after", &[url("git+file", &other)]);
    assert_eq!(git(&source, &["for-each-ref", PRESERVED_PREFIX]), "");
}

const PRESERVED_PREFIX: &str = "refs/fleet/preserved";

#[test]
fn a_linked_worktree_url_makes_its_worktree_from_the_main_checkout() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let linked = s.base.join("app-linked");
    git(
        &origin,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            &linked.display().to_string(),
        ],
    );
    let (dirs, _) = s.made(
        "t.linked",
        &[format!(
            "{}?branch=from-linked#main",
            url("git+file", &linked)
        )],
    );
    git(
        &origin,
        &[
            "worktree",
            "remove",
            "--force",
            &linked.display().to_string(),
        ],
    );
    fs::write(Path::new(&dirs[0]).join("w.txt"), "w\n").unwrap();
    release(&s.cfg, "t.linked").expect("the release after the linked worktree went");
    assert!(!Path::new(&dirs[0]).exists());
    git(
        &origin,
        &[
            "rev-parse",
            "--verify",
            "refs/fleet/preserved/t.linked/app-linked",
        ],
    );
}

#[test]
fn a_subdirectory_url_takes_the_checkouts_one_lock() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    fs::create_dir_all(origin.join("sub")).unwrap();
    let held = repository_lock(&s.cfg.root, &main_checkout(&origin));
    held.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let cfg = s.cfg.clone();
    let sub = format!(
        "{}?branch=sub-branch#main",
        url("git+file", &origin.join("sub"))
    );
    let maker = std::thread::spawn(move || {
        let answer = make(&cfg, "t.sub", &[sub]).expect("answer");
        let _ = tx.send(answer);
    });
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(500))
            .is_err(),
        "the make went on while the checkout's lock was held"
    );
    drop(held);
    let answer = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the make finishes once the lock is free");
    assert!(matches!(answer, Answer::Made { .. }), "{answer:?}");
    maker.join().unwrap();
}

#[test]
fn a_discard_waits_on_no_other_keys_repository() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let remote = s.bare("lib");
    s.made("t.lib", &[url("git+file", &remote)]);
    s.made("t.mine", &[url("git+file", &origin)]);
    let held = repository_lock(&s.cfg.root, &s.source());
    held.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let cfg = s.cfg.clone();
    let discarding = std::thread::spawn(move || {
        let done = workspace_git::discard(&cfg, "t.mine");
        let _ = tx.send(done);
    });
    let done = rx.recv_timeout(std::time::Duration::from_secs(5));
    drop(held);
    discarding.join().unwrap();
    done.expect("the discard waited on another key's repository")
        .expect("discard");
    assert!(!s.cfg.root.join("t.mine").exists());
}

#[test]
fn a_linked_worktree_with_no_base_starts_from_its_own_head() {
    let s = Sandbox::new();
    let origin = s.origin("app");
    let linked = s.base.join("app-side");
    git(
        &origin,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            &linked.display().to_string(),
        ],
    );
    fs::write(linked.join("side.txt"), "side\n").unwrap();
    git(&linked, &["add", "side.txt"]);
    git(&linked, &["commit", "-q", "-m", "side"]);
    let (dirs, _) = s.made(
        "t.side",
        &[format!("{}?branch=from-side", url("git+file", &linked))],
    );
    assert!(
        Path::new(&dirs[0]).join("side.txt").is_file(),
        "the new branch starts from the linked worktree's HEAD"
    );
}

const LONG_AGO: &str = "2020-01-01T00:00:00Z";

fn preserved(repository: &Path) -> Vec<String> {
    git(
        repository,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/fleet/preserved",
        ],
    )
    .lines()
    .map(str::to_string)
    .collect()
}

fn commit(dir: &Path, file: &str) -> String {
    fs::write(dir.join(file), file).expect("work");
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

fn reaches(repository: &Path, from: &str, commit: &str) -> bool {
    git(repository, &["rev-list", from])
        .lines()
        .any(|line| line == commit)
}

fn worktree_of_a_bare(s: &Sandbox, key: &str) -> (PathBuf, PathBuf) {
    let bare = s.bare("app");
    let (dirs, _) = s.made(key, &[url("git+file", &bare)]);
    (PathBuf::from(&dirs[0]), s.source())
}

#[test]
fn a_release_keeps_commits_no_branch_names() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["checkout", "-q", "--detach"]);
    let work = commit(&tree, "detached");

    release(&s.cfg, "k.a1").expect("release");

    assert_eq!(preserved(&source), ["refs/fleet/preserved/k.a1/app"]);
    assert!(reaches(&source, "refs/fleet/preserved/k.a1/app", &work));
}

fn amend_long_ago(tree: &Path) {
    let mut cmd = Command::new("git");
    for var in GIT_LOCATION_ENV {
        cmd.env_remove(var);
    }
    let amended = cmd
        .current_dir(tree)
        .env("GIT_COMMITTER_DATE", LONG_AGO)
        .args(["-c", "user.name=Test"])
        .args(["-c", "user.email=test@example.invalid"])
        .args(["commit", "-q", "--no-gpg-sign", "--amend", "--no-edit"])
        .status()
        .expect("run git");
    assert!(amended.success());
}

#[test]
fn an_old_commit_kept_on_release_outlives_the_next_make() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["checkout", "-q", "--detach"]);
    commit(&tree, "detached");
    amend_long_ago(&tree);
    let work = git(&tree, &["rev-parse", "HEAD"]);
    release(&s.cfg, "k.a1").expect("release");

    s.made("k.b1", &[url("git+file", &s.base.join("app.git"))]);

    assert!(reaches(&source, "refs/fleet/preserved/k.a1/app", &work));
}

#[test]
fn a_detached_head_at_a_known_commit_is_not_preserved() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["checkout", "-q", "--detach"]);

    release(&s.cfg, "k.a1").expect("release");

    assert!(preserved(&source).is_empty());
}

#[test]
fn a_release_keeps_the_work_of_a_repository_inside_the_worktree() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let nested = tree.join("tools/nested");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    let on_main = commit(&nested, "first");
    git(&nested, &["checkout", "-q", "-b", "other"]);
    let on_other = commit(&nested, "second");
    git(&nested, &["checkout", "-q", "main"]);
    fs::write(nested.join("draft"), "draft").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    assert!(preserved(&source).iter().any(|name| name == kept));
    assert!(reaches(&source, kept, &on_main));
    assert!(reaches(&source, kept, &on_other));
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
    assert!(git(&source, &["log", "-1", "--format=%s", kept]).contains("tools/nested"));
}

#[test]
fn a_clone_inside_the_worktree_that_holds_nothing_new_is_not_preserved() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library");
    for version in ["v1", "v2"] {
        git(&library, &["checkout", "-q", "--detach", "main"]);
        commit(&library, version);
        git(&library, &["tag", version]);
    }
    git(&library, &["checkout", "-q", "main"]);
    git(
        &tree,
        &["clone", "-q", &library.display().to_string(), "library"],
    );
    assert_eq!(git(&tree.join("library"), &["tag"]), "v1\nv2");

    release(&s.cfg, "k.a1").expect("release");

    assert_eq!(preserved(&source), ["refs/fleet/preserved/k.a1/app"]);
}

#[test]
fn a_shallow_clone_inside_the_worktree_keeps_its_files() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library");
    commit(&library, "newer");
    git(
        &tree,
        &[
            "clone",
            "-q",
            "--depth",
            "1",
            &url("file", &library),
            "library",
        ],
    );
    commit(&tree.join("library"), "work");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    assert_eq!(git(&source, &["show", &format!("{kept}:work")]), "work");
    assert_eq!(
        git(&source, &["rev-parse", "--is-shallow-repository"]),
        "false"
    );
}

#[test]
fn a_repository_with_no_commit_inside_the_worktree_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let nested = tree.join("nested");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    fs::write(nested.join("draft"), "draft").expect("draft");
    fs::write(tree.join("beside"), "beside").expect("beside");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(git(&source, &["show", &format!("{kept}:beside")]), "beside");
    assert_eq!(
        git(&source, &["show", &format!("{kept}+nested/1:draft")]),
        "draft"
    );
}

#[test]
fn a_release_keeps_commits_of_a_repository_made_over_the_worktree() {
    for dirty in [false, true] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        fs::remove_file(tree.join(".git")).expect("the worktree's .git");
        git(&tree, &["init", "-q"]);
        let work = commit(&tree, "fresh");
        if dirty {
            fs::write(tree.join("draft"), "draft").expect("draft");
        }
        git(&tree, &["add", "README"]);
        git(&tree, &["commit", "-q", "-m", "all"]);

        release(&s.cfg, "k.a1").expect("release");

        let kept = "refs/fleet/preserved/k.a1/app";
        assert_eq!(preserved(&source), [kept], "dirty: {dirty}");
        assert!(reaches(&source, kept, &work), "dirty: {dirty}");
        assert!(!tree.exists());
    }
}

#[test]
fn a_release_without_the_record_preserves_the_work() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "draft").expect("draft");
    fs::remove_file(s.cfg.root.join("k.a1/.fleet-workspace.json")).expect("record");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
    assert!(!tree.exists());
}

#[test]
fn a_second_release_of_a_key_keeps_what_the_first_preserved() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "first").expect("draft");
    release(&s.cfg, "k.a1").expect("release");
    let kept = "refs/fleet/preserved/k.a1/app";
    let first = git(&source, &["rev-parse", kept]);
    let (dirs, _) = s.made("k.a1", &[url("git+file", &s.base.join("app.git"))]);
    fs::write(Path::new(&dirs[0]).join("draft"), "second").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "second");
    assert!(reaches(&source, kept, &first));
}

#[test]
fn a_release_keeps_commits_made_in_a_submodule() {
    let s = Sandbox::new();
    let library = s.origin("library");
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(
        &tree,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            &library.display().to_string(),
            "library",
        ],
    );
    git(&tree, &["commit", "-q", "-m", "submodule"]);
    let work = commit(&tree.join("library"), "work");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    assert!(reaches(&source, kept, &work));
}

#[test]
fn a_branch_with_no_commit_yet_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["checkout", "-q", "--orphan", "fresh"]);
    fs::write(tree.join("draft"), "draft").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
}

const LOCAL_CLONES: [&str; 2] = ["-c", "protocol.file.allow=always"];

fn tree_with_submodule(s: &Sandbox) -> (PathBuf, PathBuf) {
    let library = s.origin("library");
    let (tree, source) = worktree_of_a_bare(s, "k.a1");
    let mut add = LOCAL_CLONES.to_vec();
    let library = library.display().to_string();
    add.extend(["submodule", "--quiet", "add", &library, "library"]);
    git(&tree, &add);
    git(&tree, &["commit", "-q", "-m", "submodule"]);
    (tree, source)
}

#[test]
fn a_release_keeps_a_submodule_commit_that_the_branch_names() {
    let s = Sandbox::new();
    let (tree, source) = tree_with_submodule(&s);
    let work = commit(&tree.join("library"), "work");
    git(&tree, &["commit", "-q", "-am", "bump"]);

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    assert_eq!(preserved(&source), [kept]);
    assert!(reaches(&source, kept, &work));
}

#[test]
fn a_release_keeps_another_branch_of_a_submodule_that_the_status_leaves_out() {
    let s = Sandbox::new();
    let (tree, source) = tree_with_submodule(&s);
    let library = tree.join("library");
    git(&library, &["checkout", "-q", "-b", "other"]);
    let work = commit(&library, "work");
    git(&library, &["checkout", "-q", "main"]);
    git(&tree, &["config", "submodule.library.ignore", "all"]);
    fs::write(library.join("draft"), "draft").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    assert!(reaches(&source, kept, &work));
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
}

#[test]
fn a_release_keeps_the_work_of_worktrees_beside_and_below_the_first() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join(".gitignore"), "/agents/\n").expect("ignore");
    git(&tree, &["add", "-A"]);
    git(&tree, &["commit", "-q", "-m", "ignore"]);
    git(&tree, &["worktree", "add", "-q", "--detach", "../beside"]);
    git(&tree, &["worktree", "add", "-q", "--detach", "agents/one"]);
    let beside = commit(&tree.join("../beside"), "beside");
    let below = commit(&tree.join("agents/one"), "below");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1";
    assert!(reaches(&source, &format!("{kept}/beside"), &beside));
    assert!(reaches(&source, &format!("{kept}/app+nested/1"), &below));
    assert!(!git(&source, &["worktree", "list"]).contains("k.a1"));
}

#[test]
fn a_release_keeps_a_clone_beside_the_worktree() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    git(&tree, &["clone", "-q", &library, "../library"]);
    let work = commit(&tree.join("../library"), "work");

    release(&s.cfg, "k.a1").expect("release");

    assert!(reaches(&source, "refs/fleet/preserved/k.a1/library", &work));
}

#[test]
fn a_worktree_of_a_shallow_checkout_keeps_each_of_its_commits() {
    let s = Sandbox::new();
    let app = s.origin("app");
    commit(&app, "second");
    let shallow = s.base.join("shallow");
    let to = shallow.display().to_string();
    git(
        &s.base,
        &["clone", "-q", "--depth", "1", &url("file", &app), &to],
    );
    let (dirs, _) = s.made("k.a1", &[url("git+file", &shallow)]);
    let tree = PathBuf::from(&dirs[0]);
    git(&tree, &["checkout", "-q", "--detach"]);
    let first = commit(&tree, "one");
    commit(&tree, "two");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/shallow";
    assert!(reaches(&shallow, kept, &first));
}

#[test]
fn a_clone_without_its_whole_history_keeps_the_files_of_every_branch() {
    for part in ["--depth=1", "--filter=blob:none"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        let library = s.origin("library");
        commit(&library, "newer");
        git(&library, &["config", "uploadpack.allowFilter", "true"]);
        git(
            &tree,
            &["clone", "-q", part, &url("file", &library), "library"],
        );
        let clone = tree.join("library");
        git(&clone, &["checkout", "-q", "-b", "other"]);
        commit(&clone, "on-other");
        git(&clone, &["checkout", "-q", "main"]);
        fs::write(clone.join("draft"), "draft").expect("draft");

        release(&s.cfg, "k.a1").expect(part);

        let kept = "refs/fleet/preserved/k.a1/app+nested/1";
        let show = |file: &str| git(&source, &["show", file]);
        assert_eq!(show(&format!("{kept}:draft")), "draft", "{part}");
        assert_eq!(show(&format!("{kept}^1:on-other")), "on-other", "{part}");
    }
}

#[cfg(unix)]
#[test]
fn a_release_below_a_linked_root_without_the_record_preserves_the_work() {
    let mut s = Sandbox::new();
    let linked = s.base.join("linked");
    fs::create_dir_all(s.base.join("real")).expect("real");
    std::os::unix::fs::symlink(s.base.join("real"), &linked).expect("link");
    s.cfg.root = linked;
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "draft").expect("draft");
    fs::remove_file(s.cfg.root.join("k.a1/.fleet-workspace.json")).expect("record");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
}

fn set_aside(s: &Sandbox, key: &str) -> Vec<PathBuf> {
    let folder = s.cfg.root.join(".set-aside").join(key);
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .map(|entry| entry.expect("entry").path())
        .collect()
}

#[test]
fn a_worktree_whose_repository_is_gone_is_set_aside_until_its_retention_ends() {
    let mut s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    fs::write(Path::new(&dirs[0]).join("draft"), "draft").expect("draft");
    fs::remove_dir_all(&app).expect("the project is deleted");

    release(&s.cfg, "k.a1").expect("release");

    assert!(!s.cfg.root.join("k.a1").exists());
    let kept = set_aside(&s, "k.a1");
    assert_eq!(kept.len(), 1);
    let draft = fs::read_to_string(kept[0].join("draft")).expect("draft");
    assert_eq!(draft, "draft");

    let other = url("git+file", &s.origin("other"));
    s.made("k.a2", std::slice::from_ref(&other));
    assert_eq!(set_aside(&s, "k.a1"), kept);
    s.cfg.preserve_days = 0;
    s.made("k.a3", &[other]);
    assert_eq!(set_aside(&s, "k.a1"), Vec::<PathBuf>::new());
}

#[test]
fn a_worktree_whose_checkout_is_no_repository_now_is_set_aside() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    fs::write(Path::new(&dirs[0]).join("draft"), "draft").expect("draft");
    fs::rename(app.join(".git"), s.base.join("moved")).expect("move");

    release(&s.cfg, "k.a1").expect("release");

    assert!(set_aside(&s, "k.a1")[0].join("draft").exists());
}

#[test]
fn a_release_keeps_every_stash_of_a_clone_and_leaves_no_ref_behind() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    let inside = tree.join("inside");
    git(&tree, &["clone", "-q", &library, "inside"]);
    for text in ["one", "two"] {
        fs::write(inside.join("README"), text).expect("edit");
        git(&inside, &["stash", "-q"]);
    }
    let older = git(&inside, &["rev-parse", "stash@{1}"]);

    release(&s.cfg, "k.a1").expect("release");

    assert!(reaches(
        &source,
        "refs/fleet/preserved/k.a1/app+nested/1",
        &older
    ));
    let refs = git(
        &source,
        &["for-each-ref", "--format=%(refname)", "refs/fleet"],
    );
    assert_eq!(refs.lines().collect::<Vec<_>>(), preserved(&source));
}

#[cfg(unix)]
#[test]
fn a_link_inside_or_beside_the_worktree_is_kept_as_a_link() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library");
    commit(&library, "elsewhere");
    for (to, link) in [
        (Path::new("."), "one"),
        (Path::new("."), "two"),
        (&library, "library"),
        (&library, "../library"),
    ] {
        std::os::unix::fs::symlink(to, tree.join(link)).expect("link");
    }

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(preserved(&source), [kept]);
    assert_eq!(git(&source, &["show", &format!("{kept}:one")]), ".");
}

#[test]
fn a_worktree_its_repository_no_longer_knows_is_set_aside() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    fs::write(Path::new(&dirs[0]).join("draft"), "draft").expect("draft");
    fs::rename(&app, s.base.join("moved")).expect("move");
    s.origin("app");

    release(&s.cfg, "k.a1").expect("release");

    let draft = fs::read_to_string(set_aside(&s, "k.a1")[0].join("draft")).expect("draft");
    assert_eq!(draft, "draft");
}

#[cfg(unix)]
#[test]
fn a_release_keeps_the_commits_of_a_worktree_whose_git_file_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["checkout", "-q", "--detach"]);
    let work = commit(&tree, "work");
    fs::write(tree.join("README"), "edited").expect("edit");
    let dot_git = tree.join(".git");
    fs::set_permissions(&dot_git, fs::Permissions::from_mode(0o000)).expect("chmod");
    if fs::read_to_string(&dot_git).is_ok() {
        return;
    }

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(preserved(&source), [kept]);
    assert!(reaches(&source, kept, &work));
    assert_eq!(git(&source, &["show", &format!("{kept}:README")]), "edited");
    assert!(!s.cfg.root.join("k.a1").exists());
    assert_eq!(set_aside(&s, "k.a1"), Vec::<PathBuf>::new());
}

#[cfg(unix)]
#[test]
fn a_worktree_folder_that_cannot_take_a_git_file_is_set_aside() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let (tree, _) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "draft").expect("draft");
    fs::remove_file(tree.join(".git")).expect("remove");
    fs::set_permissions(&tree, fs::Permissions::from_mode(0o555)).expect("chmod");
    if fs::write(tree.join("probe"), "").is_ok() {
        return;
    }

    release(&s.cfg, "k.a1").expect("release");

    let kept = set_aside(&s, "k.a1");
    assert_eq!(kept.len(), 1);
    assert!(kept[0].join("draft").exists());
    assert!(!s.cfg.root.join("k.a1").exists());
}

#[test]
fn what_is_left_of_a_worktree_without_its_git_folder_is_set_aside() {
    for gitfile_is_left in [true, false] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        fs::create_dir_all(tree.join("target/debug")).expect("build output");
        fs::write(tree.join("target/debug/out"), "binary").expect("build output");
        fs::write(tree.join("draft"), "draft").expect("draft");
        let git_folder = tree.join(git(&tree, &["rev-parse", "--git-dir"]));
        fs::remove_dir_all(git_folder).expect("remove");
        if !gitfile_is_left {
            fs::remove_file(tree.join(".git")).expect("remove");
        }

        release(&s.cfg, "k.a1").expect("release");

        assert!(!s.cfg.root.join("k.a1").exists());
        let kept = set_aside(&s, "k.a1");
        assert_eq!(kept.len(), 1, "{gitfile_is_left}");
        for (file, text) in [("target/debug/out", "binary"), ("draft", "draft")] {
            assert_eq!(fs::read_to_string(kept[0].join(file)).expect(file), text);
        }
        assert!(!git(&source, &["worktree", "list"]).contains("k.a1"));
    }
}

#[test]
fn a_release_keeps_a_repository_made_over_tracked_files() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let folder = tree.join("pkg/inner");
    fs::create_dir_all(&folder).expect("folder");
    commit(&tree, "pkg/inner/a");
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "same files"]);
    git(&folder, &["checkout", "-q", "-b", "side"]);
    let side = commit(&folder, "side");
    git(&folder, &["checkout", "-q", "main"]);
    assert_eq!(git(&tree, &["status", "--porcelain"]), "");

    release(&s.cfg, "k.a1").expect("release");

    assert!(reaches(
        &source,
        "refs/fleet/preserved/k.a1/app+nested/1",
        &side
    ));
}

#[test]
fn a_release_keeps_commits_of_a_submodule_that_left_the_worktree() {
    for leave in [
        &["submodule", "--quiet", "deinit", "-f", "library"][..],
        &["rm", "-q", "-f", "library"][..],
    ] {
        let s = Sandbox::new();
        let (tree, source) = tree_with_submodule(&s);
        let work = commit(&tree.join("library"), "work");
        git(&tree, leave);

        release(&s.cfg, "k.a1").expect("release");

        assert!(
            preserved(&source)
                .iter()
                .any(|name| reaches(&source, name, &work)),
            "{leave:?}"
        );
    }
}

#[test]
fn work_inside_a_worktree_goes_to_the_repository_of_that_worktree() {
    let s = Sandbox::new();
    let (api, web) = (s.origin("api"), s.origin("web"));
    let (dirs, _) = s.made("k.a1", &[url("git+file", &api), url("git+file", &web)]);
    let nested = Path::new(&dirs[1]).join("nested");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    let work = commit(&nested, "work");

    release(&s.cfg, "k.a1").expect("release");

    assert!(preserved(&api).is_empty());
    assert!(reaches(
        &web,
        "refs/fleet/preserved/k.a1/web+nested/1",
        &work
    ));
}

#[test]
fn a_release_keeps_commits_of_a_clone_that_only_a_tag_names() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    git(&tree, &["clone", "-q", &library, "library"]);
    let clone = tree.join("library");
    git(&clone, &["checkout", "-q", "--detach"]);
    let work = commit(&clone, "work");
    git(&clone, &["tag", "-a", "keep", "-m", "keep"]);
    git(&clone, &["checkout", "-q", "main"]);

    release(&s.cfg, "k.a1").expect("release");

    assert!(reaches(
        &source,
        "refs/fleet/preserved/k.a1/app+nested/1",
        &work
    ));
}

#[test]
fn a_discard_removes_a_workspace_whose_source_is_no_repository_now() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    fs::rename(app.join(".git"), s.base.join("moved")).expect("move");

    discard(&s.cfg, "k.a1").expect("discard");

    assert!(!Path::new(&dirs[0]).exists());
}

#[test]
fn a_partial_clone_with_a_file_it_never_fetched_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library");
    s.branch(&library, "feature", "never-fetched");
    git(&library, &["config", "uploadpack.allowFilter", "true"]);
    let from = url("file", &library);
    git(
        &tree,
        &["clone", "-q", "--filter=blob:none", &from, "library"],
    );
    let clone = tree.join("library");
    git(&clone, &["branch", "-q", "local", "origin/feature"]);
    let files = git(&clone, &["rev-parse", "local^{tree}"]);
    let work = git(
        &clone,
        &["commit-tree", &files, "-p", "local", "-m", "work"],
    );
    git(&clone, &["branch", "-q", "-f", "local", &work]);

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    let names = git(&source, &["ls-tree", "--name-only", &format!("{kept}^1")]);
    assert!(names.contains("never-fetched"), "{names}");
}

#[test]
fn a_repository_with_no_working_files_keeps_its_branches_and_worktrees() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library");
    let work = git(&library, &["rev-parse", "HEAD"]);
    let from = library.display().to_string();
    for project in [tree.join("../project"), tree.join("project")] {
        fs::create_dir_all(&project).expect("project");
        git(&project, &["clone", "-q", "--bare", &from, ".bare"]);
        fs::write(project.join(".git"), "gitdir: ./.bare\n").expect(".git");
        git(&project, &["worktree", "add", "-q", "--detach", "tree"]);
        fs::write(project.join("tree/draft"), "draft").expect("draft");
        fs::write(project.join("notes"), "notes").expect("notes");
    }

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1";
    assert!(reaches(&source, &format!("{kept}/project"), &work));
    let drafts = preserved(&source)
        .iter()
        .filter(|name| git(&source, &["ls-tree", "--name-only", name]).contains("draft"))
        .count();
    assert_eq!(drafts, 2, "{:?}", preserved(&source));
    let kept = set_aside(&s, "k.a1");
    for notes in ["notes", "project/notes"] {
        assert!(kept.iter().any(|kept| kept.join(notes).exists()), "{notes}");
    }
}

#[test]
fn files_beside_a_bare_git_folder_are_set_aside() {
    for place in ["../project", "project"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        let project = tree.join(place);
        fs::create_dir(&project).expect("project");
        git(&project, &["init", "-q"]);
        let work = commit(&project, "work");
        git(&project, &["config", "core.bare", "true"]);
        fs::write(project.join("notes"), "notes").expect("notes");

        release(&s.cfg, "k.a1").expect("release");

        let kept = set_aside(&s, "k.a1");
        assert_eq!(kept.len(), 1, "{place}");
        let notes = [kept[0].join("notes"), kept[0].join("project/notes")];
        assert!(notes.iter().any(|notes| notes.exists()), "{place}");
        let refs = preserved(&source);
        assert!(refs.iter().any(|name| reaches(&source, name, &work)));
    }
}

#[cfg(unix)]
#[test]
fn a_hook_runs_in_the_language_of_the_caller() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let app = s.origin("app");
    let said = s.base.join("said");
    let hook = app.join(".git/hooks/post-checkout");
    let script = format!(
        "#!/bin/sh\nprintf %s \"${{LC_ALL-as before}}\" > '{}'\n",
        said.display()
    );
    fs::write(&hook, script).expect("hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod");

    s.made("k.a1", &[url("git+file", &app)]);

    let caller = std::env::var("LC_ALL").unwrap_or("as before".into());
    assert_eq!(fs::read_to_string(said).expect("the hook ran"), caller);
}

#[test]
fn a_release_that_cannot_preserve_one_worktree_moves_nothing() {
    let s = Sandbox::new();
    let (app, web) = (s.origin("app"), s.origin("web"));
    let urls = [url("git+file", &app), url("git+file", &web)];
    let (dirs, _) = s.made("k.a1", &urls);
    for dir in &dirs {
        fs::write(Path::new(dir).join("draft"), "draft").expect("draft");
    }
    fs::remove_dir_all(&app).expect("the project is deleted");
    let lock = web.join(".git/refs/fleet/preserved/k.a1/web.lock");
    fs::create_dir_all(lock.parent().expect("parent")).expect("refs");
    fs::write(&lock, "").expect("lock");

    release(&s.cfg, "k.a1").expect_err("the ref is locked");

    for dir in &dirs {
        assert!(Path::new(dir).join("draft").exists(), "{dir}");
    }
    assert!(s.made("k.a1", &urls).1);
    fs::remove_file(&lock).expect("unlock");
    release(&s.cfg, "k.a1").expect("release");
    assert!(set_aside(&s, "k.a1")[0].join("draft").exists());
    let kept = "refs/fleet/preserved/k.a1/web:draft";
    assert_eq!(git(&web, &["show", kept]), "draft");
}

#[test]
fn a_make_after_a_release_that_stopped_half_way_answers_whole_directories() {
    let s = Sandbox::new();
    let (app, web) = (s.origin("app"), s.origin("web"));
    let urls = [url("git+file", &app), url("git+file", &web)];
    let (dirs, _) = s.made("k.a1", &urls);
    for dir in &dirs {
        fs::write(Path::new(dir).join("draft"), "draft").expect("draft");
    }
    let moved = s.base.join("moved");
    fs::rename(&app, &moved).expect("move");
    let no_folder = s.cfg.root.join(".set-aside");
    fs::write(&no_folder, "").expect("file");
    release(&s.cfg, "k.a1").expect_err("app cannot be moved aside");
    assert!(Path::new(&dirs[0]).join("draft").exists());
    assert!(!Path::new(&dirs[1]).exists());
    fs::remove_file(&no_folder).expect("remove");
    fs::rename(&moved, &app).expect("move back");

    let (dirs, adopted) = s.made("k.a1", &urls);

    assert!(!adopted);
    for (dir, repository, name) in [(&dirs[0], &app, "app"), (&dirs[1], &web, "web")] {
        assert!(Path::new(dir).join("README").exists(), "{dir}");
        let kept = format!("refs/fleet/preserved/k.a1/{name}:draft");
        assert_eq!(git(repository, &["show", &kept]), "draft");
    }
}

#[test]
fn a_folder_named_like_the_nested_work_of_another_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let nested = tree.join("tools");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    let inside = commit(&nested, "inside");
    let library = s.origin("library").display().to_string();
    let mut beside = Vec::new();
    for name in ["app.nested", "app+nested"] {
        git(&tree, &["clone", "-q", &library, &format!("../{name}")]);
        beside.push(commit(&tree.join("..").join(name), name));
    }

    release(&s.cfg, "k.a1").expect("release");

    let kept = |name: &str| format!("refs/fleet/preserved/k.a1/{name}");
    assert!(reaches(&source, &kept("app+nested/1"), &inside));
    assert!(reaches(&source, &kept("app.nested"), &beside[0]));
    assert!(reaches(&source, &kept("app_nested"), &beside[1]));
}

#[test]
fn folders_whose_names_git_cannot_tell_apart_are_preserved_apart() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    for name in ["a b", "a+b", "a_b"] {
        let folder = tree.join("..").join(name);
        git(&tree, &["clone", "-q", &library, &format!("../{name}")]);
        fs::write(folder.join("draft"), name).expect("draft");
    }

    release(&s.cfg, "k.a1").expect("release");

    for (kept, name) in [("a_b", "a b"), ("a_b+2", "a+b"), ("a_b+3", "a_b")] {
        let draft = format!("refs/fleet/preserved/k.a1/{kept}:draft");
        assert_eq!(git(&source, &["show", &draft]), name);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn folders_whose_names_differ_only_in_case_get_refs_that_differ_in_more() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    for name in ["Lib", "lib"] {
        git(&tree, &["clone", "-q", &library, &format!("../{name}")]);
        commit(&tree.join("..").join(name), name);
    }

    release(&s.cfg, "k.a1").expect("release");

    let names = ["Lib", "lib+2"].map(|name| format!("refs/fleet/preserved/k.a1/{name}"));
    assert_eq!(preserved(&source), names);
}

#[test]
fn nested_work_is_preserved_beside_the_ref_an_earlier_release_of_the_key_made() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "first").expect("draft");
    release(&s.cfg, "k.a1").expect("release");
    let kept = "refs/fleet/preserved/k.a1/app";
    let first = git(&source, &["rev-parse", kept]);
    let bare = url("git+file", &s.base.join("app.git"));
    let (dirs, _) = s.made("k.a1", &[bare]);
    let tree = Path::new(&dirs[0]);
    let nested = tree.join("tools");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    let inside = commit(&nested, "inside");

    release(&s.cfg, "k.a1").expect("release again");

    assert!(reaches(&source, kept, &first));
    assert!(reaches(&source, &format!("{kept}+nested/1"), &inside));
}

fn stop_a_release_inside_the_directory(s: &Sandbox, key: &str, app: &Path, dir: &str) {
    let moved = s.base.join("moved");
    fs::rename(app, &moved).expect("move");
    let no_folder = s.cfg.root.join(".set-aside");
    fs::write(&no_folder, "").expect("file");
    release(&s.cfg, key).expect_err("the folder cannot be moved aside");
    fs::remove_file(Path::new(dir).join("README")).expect("the release deleted a file");
    fs::remove_file(&no_folder).expect("remove");
    fs::rename(&moved, app).expect("move back");
}

#[test]
fn a_make_after_a_release_that_stopped_inside_a_directory_makes_the_workspace_afresh() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let urls = [url("git+file", &app)];
    let (dirs, _) = s.made("k.a1", &urls);
    fs::write(Path::new(&dirs[0]).join("draft"), "draft").expect("draft");
    stop_a_release_inside_the_directory(&s, "k.a1", &app, &dirs[0]);

    let (dirs, adopted) = s.made("k.a1", &urls);

    assert!(!adopted);
    assert!(Path::new(&dirs[0]).join("README").exists());
    let kept = "refs/fleet/preserved/k.a1/app:draft";
    assert_eq!(git(&app, &["show", kept]), "draft");
    assert!(s.made("k.a1", &urls).1);
}

#[test]
fn a_workspace_whose_release_stopped_is_not_reported_as_whole() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    stop_a_release_inside_the_directory(&s, "k.a1", &app, &dirs[0]);

    assert_eq!(inspect(&s.cfg, "k.a1"), Ok(None));
    let record = s.cfg.root.join("k.a1/.fleet-workspace.json");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(record).expect("record")).expect("json");
    assert_eq!(record["urls"], serde_json::json!([]));
    assert_eq!(record["trees"][0]["path"], dirs[0].as_str());
}

#[test]
fn a_clone_beside_a_worktree_whose_repository_is_gone_is_set_aside_too() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    let clone = Path::new(&dirs[0]).join("../library");
    let library = s.origin("library").display().to_string();
    git(
        Path::new(&dirs[0]),
        &["clone", "-q", &library, "../library"],
    );
    let work = commit(&clone, "work");
    fs::remove_dir_all(&app).expect("the project is deleted");

    release(&s.cfg, "k.a1").expect("release");

    let kept = set_aside(&s, "k.a1");
    assert_eq!(kept.len(), 2);
    let clone = kept.iter().find(|kept| kept.join("work").exists());
    assert_eq!(git(clone.expect("clone"), &["rev-parse", "HEAD"]), work);
}

#[test]
fn a_release_keeps_the_work_of_a_worktree_without_its_git_file() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["checkout", "-q", "--detach"]);
    let work = commit(&tree, "work");
    fs::write(tree.join("draft"), "draft").expect("draft");
    fs::remove_file(tree.join(".git")).expect("remove");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(preserved(&source), [kept]);
    assert!(reaches(&source, kept, &work));
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
}

#[test]
fn a_release_keeps_the_commits_of_a_worktree_whose_git_file_names_no_folder() {
    for gitfile in ["no folder", "gitdir: ../nowhere\n"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        git(&tree, &["checkout", "-q", "--detach"]);
        let work = commit(&tree, "work");
        fs::write(tree.join("draft"), "draft").expect("draft");
        fs::write(tree.join(".git"), gitfile).expect(".git");

        release(&s.cfg, "k.a1").expect("release");

        let kept = "refs/fleet/preserved/k.a1/app";
        assert_eq!(preserved(&source), [kept], "{gitfile}");
        assert!(reaches(&source, kept, &work));
        assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
        assert_eq!(set_aside(&s, "k.a1"), Vec::<PathBuf>::new());
    }
}

fn repository_around(s: &Sandbox, ignored: &str) -> String {
    git(&s.base, &["init", "-q"]);
    fs::write(s.base.join(".gitignore"), ignored).expect("ignore");
    git(&s.base, &["add", "-f", ".gitignore"]);
    git(&s.base, &["commit", "-q", "-m", "around"]);
    git(&s.base, &["rev-parse", "HEAD"])
}

fn replace_with_an_empty_folder(dot_git: &Path) {
    if dot_git.is_dir() {
        fs::remove_dir_all(dot_git).expect("remove");
    } else {
        fs::remove_file(dot_git).expect("remove");
    }
    fs::create_dir(dot_git).expect("empty folder");
}

#[test]
fn a_worktree_with_an_empty_git_folder_is_set_aside_inside_another_repository() {
    for ignored in ["*\n", ""] {
        let s = Sandbox::new();
        let around = repository_around(&s, ignored);
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        fs::write(tree.join("draft"), "draft").expect("draft");
        replace_with_an_empty_folder(&tree.join(".git"));

        release(&s.cfg, "k.a1").expect("release");

        let kept = set_aside(&s, "k.a1");
        assert_eq!(kept.len(), 1, "{ignored:?}");
        assert!(kept[0].join("draft").exists());
        assert_eq!(preserved(&source), Vec::<String>::new());
        let objects = ["cat-file", "--batch-all-objects", "--batch-check"];
        assert!(!git(&source, &objects).contains(&around));
        let refs = git(&s.base, &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs, "refs/heads/main");
        assert_eq!(git(&s.base, &["rev-parse", "HEAD"]), around);
    }
}

#[test]
fn a_release_writes_nothing_to_the_repository_around_a_damaged_checkout() {
    let s = Sandbox::new();
    repository_around(&s, "*\n");
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    let tree = Path::new(&dirs[0]);
    let library = s.origin("library").display().to_string();
    git(tree, &["clone", "-q", &library, "../library"]);
    commit(&tree.join("../library"), "work");
    replace_with_an_empty_folder(&app.join(".git"));

    release(&s.cfg, "k.a1").expect("release");

    let refs = git(&s.base, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main");
    assert_eq!(set_aside(&s, "k.a1").len(), 2);
}

#[test]
fn a_release_leaves_the_git_file_of_every_other_worktree_alone() {
    let s = Sandbox::new();
    let app = s.origin("app");
    let (own, _) = s.made("k.a1", &[url("git+file", &app)]);
    let (other, _) = s.made("k.a2", &[url("git+file", &app)]);
    let other = Path::new(&other[0]);
    fs::remove_file(other.join(".git")).expect("remove");
    let elsewhere = s.base.join("elsewhere").display().to_string();
    git(other, &["init", "-q", "--separate-git-dir", &elsewhere]);
    let named = fs::read_to_string(other.join(".git")).expect(".git");
    fs::remove_file(Path::new(&own[0]).join(".git")).expect("remove");

    release(&s.cfg, "k.a1").expect("release");

    let after = fs::read_to_string(other.join(".git")).expect(".git");
    assert_eq!(after, named);
}

#[cfg(unix)]
#[test]
fn what_git_cannot_read_is_never_deleted() {
    use std::os::unix::fs::PermissionsExt;
    let allow = |path: &Path, mode| {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    };
    for closed in ["data", "data/file"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        fs::create_dir(tree.join("data")).expect("data");
        fs::write(tree.join("data/file"), "data").expect("file");
        fs::write(tree.join("draft"), "draft").expect("draft");
        allow(&tree.join(closed), 0o000);
        if fs::read_to_string(tree.join("data/file")).is_ok() {
            return;
        }

        let _ = release(&s.cfg, "k.a1");
        allow(&tree.join(closed), 0o700);
        release(&s.cfg, "k.a1").expect("release");

        let kept = set_aside(&s, "k.a1");
        assert_eq!(kept.len(), 1, "{closed}");
        allow(&kept[0].join(closed), 0o700);
        let data = fs::read_to_string(kept[0].join("data/file")).expect("data");
        assert_eq!(data, "data");
        let draft = "refs/fleet/preserved/k.a1/app:draft";
        assert_eq!(git(&source, &["show", draft]), "draft");
    }
}

#[cfg(unix)]
#[test]
fn a_release_does_not_follow_a_link_out_of_the_worktree() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::create_dir_all(tree.join("pkg/inner")).expect("folder");
    commit(&tree, "pkg/inner/a");
    let outside = s.base.join("outside");
    fs::create_dir(&outside).expect("outside");
    let other = s.origin("outside/inner");
    fs::write(other.join("draft"), "draft").expect("draft");
    fs::remove_dir_all(tree.join("pkg")).expect("remove");
    std::os::unix::fs::symlink(&outside, tree.join("pkg")).expect("link");

    release(&s.cfg, "k.a1").expect("release");

    assert_eq!(preserved(&source), ["refs/fleet/preserved/k.a1/app"]);
    assert!(other.join("draft").exists());
}

#[cfg(unix)]
#[test]
fn a_release_leaves_a_folder_behind_a_link_beside_the_worktree() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["worktree", "add", "-q", "../group/other"]);
    let group = s.cfg.root.join("k.a1/group");
    fs::remove_dir_all(&group).expect("remove");
    let other = s.origin("outside/other");
    fs::write(other.join("draft"), "draft").expect("draft");
    std::os::unix::fs::symlink(s.base.join("outside"), &group).expect("link");

    release(&s.cfg, "k.a1").expect("release");

    assert!(other.join("draft").exists());
    assert_eq!(preserved(&source), Vec::<String>::new());
}

#[test]
fn a_release_keeps_the_changes_that_a_stopped_rebase_or_merge_put_away() {
    for stop in [
        &["rebase", "--merge", "--autostash", "side"][..],
        &["rebase", "--apply", "--autostash", "side"][..],
        &["merge", "--autostash", "side"][..],
    ] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        commit(&tree, "notes");
        git(&tree, &["checkout", "-q", "-b", "side"]);
        fs::write(tree.join("README"), "side").expect("README");
        git(&tree, &["commit", "-q", "-a", "-m", "side"]);
        git(&tree, &["checkout", "-q", "k.a1"]);
        fs::write(tree.join("README"), "mine").expect("README");
        git(&tree, &["commit", "-q", "-a", "-m", "mine"]);
        fs::write(tree.join("notes"), "edited").expect("notes");
        let mut command = Command::new("git");
        for var in GIT_LOCATION_ENV {
            command.env_remove(var);
        }
        let stopped = command
            .current_dir(&tree)
            .args(["-c", "user.name=Test", "-c", "user.email=t@example.invalid"])
            .args(stop)
            .output()
            .expect("run git");
        assert!(!stopped.status.success(), "{stop:?} stops on a conflict");
        let on_disk = fs::read_to_string(tree.join("notes")).expect("notes");
        assert_eq!(on_disk, "notes", "{stop:?}");

        release(&s.cfg, "k.a1").expect("release");

        let kept = "refs/fleet/preserved/k.a1/app";
        let held = git(&source, &["log", "--format=%H", kept]);
        assert!(
            held.lines().any(
                |commit| git(&source, &["ls-tree", "-r", commit]).contains("notes")
                    && git(&source, &["show", &format!("{commit}:notes")]) == "edited"
            ),
            "{stop:?}"
        );
    }
}

fn try_git(dir: &Path, args: &[&str]) -> bool {
    let mut command = Command::new("git");
    for var in GIT_LOCATION_ENV {
        command.env_remove(var);
    }
    command
        .current_dir(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.editor=true"])
        .args(args)
        .output()
        .expect("run git")
        .status
        .success()
}

fn stop_on_a_conflict(tree: &Path, stop: &[&str]) {
    git(tree, &["checkout", "-q", "-b", "side"]);
    fs::write(tree.join("README"), "side").expect("README");
    git(tree, &["commit", "-q", "-a", "-m", "side"]);
    git(tree, &["checkout", "-q", "k.a1"]);
    fs::write(tree.join("README"), "mine").expect("README");
    git(tree, &["commit", "-q", "-a", "-m", "mine"]);
    assert!(!try_git(tree, stop), "{stop:?} stops on a conflict");
}

fn stage_work_that_git_ignores(tree: &Path) {
    fs::write(tree.join(".gitignore"), "*.env\nbuild/\n").expect("ignore");
    commit(tree, "edited");
    git(tree, &["add", ".gitignore"]);
    fs::create_dir(tree.join("build")).expect("folder");
    for name in ["test.env", "edited", "removed", "removed.env", "build/out"] {
        fs::write(tree.join(name), "staged").expect("staged");
        git(tree, &["add", "-f", name]);
    }
    fs::write(tree.join("edited"), "on disk").expect("edit");
    fs::write(tree.join("build/out"), "on disk").expect("edit");
    for name in ["removed", "removed.env"] {
        fs::remove_file(tree.join(name)).expect("remove");
    }
    fs::write(tree.join("named.env"), "on disk").expect("file");
    git(tree, &["add", "-f", "-N", "named.env"]);
}

fn assert_staged_work_is_kept(source: &Path, kept: &str) {
    let on_disk = ["test.env", "edited", "build/out", "named.env"];
    for (name, content) in on_disk
        .iter()
        .zip(["staged", "on disk", "on disk", "on disk"])
    {
        let file = format!("{kept}:{name}");
        assert_eq!(git(source, &["show", &file]), content, "{name}");
    }
    let names = git(source, &["ls-tree", "-r", "--name-only", kept]);
    assert!(!names.contains("removed"), "{names}");
    let find = ["log", "--format=%H", "--fixed-strings", "--grep=(staged)"];
    let staged = git(source, &[&find[..], &[kept]].concat());
    for name in ["test.env", "edited", "removed", "removed.env", "build/out"] {
        let file = format!("{staged}:{name}");
        assert_eq!(git(source, &["show", &file]), "staged", "{name}");
    }
}

#[test]
fn a_release_keeps_what_only_the_index_holds() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    stage_work_that_git_ignores(&tree);

    release(&s.cfg, "k.a1").expect("release");

    assert_staged_work_is_kept(&source, "refs/fleet/preserved/k.a1/app");
    assert_eq!(set_aside(&s, "k.a1"), Vec::<PathBuf>::new());
}

#[test]
fn a_release_keeps_what_only_the_index_of_a_nested_repository_holds() {
    let s = Sandbox::new();
    let (tree, source) = tree_with_submodule(&s);
    stage_work_that_git_ignores(&tree.join("library"));
    let clone = s.origin("other").display().to_string();
    git(&tree, &["clone", "-q", &clone, "zoo"]);
    stage_work_that_git_ignores(&tree.join("zoo"));

    release(&s.cfg, "k.a1").expect("release");

    for n in [1, 2] {
        let kept = format!("refs/fleet/preserved/k.a1/app+nested/{n}");
        assert_staged_work_is_kept(&source, &kept);
    }
}

#[test]
fn a_release_keeps_the_index_of_a_repository_without_a_commit() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let nested = tree.join("new");
    fs::create_dir(&nested).expect("folder");
    git(&nested, &["init", "-q"]);
    fs::write(nested.join("draft"), "staged").expect("draft");
    git(&nested, &["add", "draft"]);
    fs::write(nested.join("draft"), "on disk").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app+nested/1";
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "on disk");
    assert_eq!(
        git(&source, &["show", &format!("{kept}^1:draft")]),
        "staged"
    );
}

#[test]
fn a_release_keeps_what_is_staged_beside_a_conflict() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    stop_on_a_conflict(&tree, &["merge", "side"]);
    fs::write(tree.join("other"), "staged").expect("other");
    git(&tree, &["add", "other"]);
    fs::write(tree.join("other"), "on disk").expect("other");
    fs::write(tree.join("README"), "half merged").expect("README");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    for (file, content) in [
        (format!("{kept}:README"), "half merged"),
        (format!("{kept}:other"), "on disk"),
        (format!("{kept}^2:other"), "staged"),
    ] {
        assert_eq!(git(&source, &["show", &file]), content, "{file}");
    }
    assert_eq!(set_aside(&s, "k.a1"), Vec::<PathBuf>::new());
}

#[test]
fn a_worktree_with_a_damaged_index_keeps_its_files() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "draft").expect("draft");
    let index = git(&tree, &["rev-parse", "--git-path", "index"]);
    fs::write(tree.join(index), "no index").expect("index");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app:draft";
    assert_eq!(git(&source, &["show", kept]), "draft");
    assert!(set_aside(&s, "k.a1")[0].join("draft").exists());
}

#[test]
fn a_staged_file_outside_the_folders_of_a_sparse_checkout_is_set_aside_when_it_differs() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::create_dir(tree.join("inside")).expect("folder");
    commit(&tree, "inside/tracked");
    git(&tree, &["sparse-checkout", "set", "inside"]);
    fs::create_dir(tree.join("outside")).expect("folder");
    fs::write(tree.join("outside/draft"), "staged").expect("draft");
    git(&tree, &["add", "--sparse", "outside/draft"]);
    fs::write(tree.join("outside/draft"), "on disk").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let folder = &set_aside(&s, "k.a1")[0];
    let on_disk = fs::read_to_string(folder.join("outside/draft")).expect("draft");
    assert_eq!(on_disk, "on disk");
    let kept = "refs/fleet/preserved/k.a1/app:outside/draft";
    assert_eq!(git(&source, &["show", kept]), "staged");
}

#[test]
fn a_release_that_is_tried_again_keeps_the_staged_work_once() {
    let s = Sandbox::new();
    let (app, web) = (s.origin("app"), s.origin("web"));
    let urls = [url("git+file", &app), url("git+file", &web)];
    let (dirs, _) = s.made("k.a1", &urls);
    stage_work_that_git_ignores(Path::new(&dirs[0]));
    fs::write(Path::new(&dirs[1]).join("draft"), "draft").expect("draft");
    let lock = web.join(".git/refs/fleet/preserved/k.a1/web.lock");
    fs::create_dir_all(lock.parent().expect("parent")).expect("refs");
    fs::write(&lock, "").expect("lock");
    release(&s.cfg, "k.a1").expect_err("the ref is locked");
    let kept = ["rev-parse", "refs/fleet/preserved/k.a1/app"];
    let first = git(&app, &kept);
    std::thread::sleep(std::time::Duration::from_millis(1100));

    release(&s.cfg, "k.a1").expect_err("the ref is still locked");

    assert_eq!(git(&app, &kept), first);
}

#[test]
fn a_release_keeps_the_commits_that_a_stopped_rebase_has_not_replayed() {
    let mut lost = Vec::new();
    for backend in ["--merge", "--apply"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        git(&tree, &["checkout", "-q", "--detach"]);
        fs::write(tree.join("README"), "detached").expect("README");
        git(&tree, &["commit", "-q", "-a", "-m", "first"]);
        let last = commit(&tree, "second");
        git(&tree, &["checkout", "-q", "k.a1"]);
        fs::write(tree.join("README"), "mine").expect("README");
        git(&tree, &["commit", "-q", "-a", "-m", "mine"]);
        git(&tree, &["checkout", "-q", "--detach", &last]);
        assert!(!try_git(&tree, &["rebase", backend, "k.a1"]), "{backend}");

        release(&s.cfg, "k.a1").expect("release");

        if !reaches(&source, "refs/fleet/preserved/k.a1/app", &last) {
            lost.push(backend);
        }
    }
    assert_eq!(lost, Vec::<&str>::new());
}

fn commits_that_no_branch_names(tree: &Path) -> (String, String) {
    git(tree, &["checkout", "-q", "--detach"]);
    fs::write(tree.join("README"), "detached").expect("README");
    git(tree, &["commit", "-q", "-a", "-m", "first"]);
    let first = git(tree, &["rev-parse", "HEAD"]);
    let last = commit(tree, "second");
    git(tree, &["checkout", "-q", "k.a1"]);
    fs::write(tree.join("README"), "mine").expect("README");
    git(tree, &["commit", "-q", "-a", "-m", "mine"]);
    (first, last)
}

#[test]
fn a_release_keeps_the_commits_that_a_stopped_command_works_on() {
    let mut lost = Vec::new();
    for stop in ["merge", "cherry-pick", "cherry-pick of several", "revert"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        let (first, last) = commits_that_no_branch_names(&tree);
        let (args, wanted) = match stop {
            "merge" => (vec!["merge", last.as_str()], &last),
            "cherry-pick" => (vec!["cherry-pick", first.as_str()], &first),
            "revert" => (vec!["revert", "--no-edit", first.as_str()], &first),
            _ => (vec!["cherry-pick", first.as_str(), last.as_str()], &last),
        };
        assert!(!try_git(&tree, &args), "{stop}");

        release(&s.cfg, "k.a1").expect("release");

        if !reaches(&source, "refs/fleet/preserved/k.a1/app", wanted) {
            lost.push(stop);
        }
    }
    assert_eq!(lost, Vec::<&str>::new());
}

#[test]
fn a_release_keeps_the_commits_that_a_bisect_started_from() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let (first, last) = commits_that_no_branch_names(&tree);
    git(&tree, &["checkout", "-q", "--detach", &last]);
    let third = commit(&tree, "third");
    git(&tree, &["bisect", "start", &last, "origin/main"]);
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]), first);

    release(&s.cfg, "k.a1").expect("release");

    assert!(reaches(&source, "refs/fleet/preserved/k.a1/app", &third));
}

#[test]
fn a_release_keeps_the_commits_that_the_refs_of_one_worktree_name() {
    for name in [
        "refs/worktree/mine",
        "refs/rewritten/side",
        "refs/bisect/bad",
    ] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        let (first, last) = commits_that_no_branch_names(&tree);
        git(&tree, &["update-ref", name, &last]);
        git(&tree, &["update-ref", "refs/worktree/earlier", &first]);

        release(&s.cfg, "k.a1").expect("release");

        let kept = "refs/fleet/preserved/k.a1/app";
        assert!(reaches(&source, kept, &last), "{name}");
        let parents = git(&source, &["log", "-1", "--format=%P", kept]);
        assert!(!parents.contains(&first), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_folder_with_a_very_long_name_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    let long = "a".repeat(250);
    let folder = tree.join("..").join(&long);
    git(&tree, &["clone", "-q", &library, &format!("../{long}")]);
    let beside = commit(&folder, "beside");
    git(&folder, &["clone", "-q", &library, "inner"]);
    let inside = commit(&folder.join("inner"), "inside");

    release(&s.cfg, "k.a1").expect("release");

    let kept = format!("refs/fleet/preserved/k.a1/{}", "a".repeat(200));
    assert!(reaches(&source, &kept, &beside));
    assert!(reaches(&source, &format!("{kept}+nested/1"), &inside));
}

fn lock_the_preserved_ref_of(repository: &Path, name: &str) -> PathBuf {
    let refs = repository.join(".git/refs/fleet/preserved/k.a1");
    fs::create_dir_all(&refs).expect("refs");
    let lock = refs.join(format!("{name}.lock"));
    fs::write(&lock, "").expect("lock");
    lock
}

#[test]
fn a_release_that_runs_again_keeps_the_whole_tree_at_the_tip() {
    let s = Sandbox::new();
    let (app, web) = (s.origin("app"), s.origin("web"));
    let urls = [url("git+file", &app), url("git+file", &web)];
    let (dirs, _) = s.made("k.a1", &urls);
    let tree = Path::new(&dirs[0]);
    commit(tree, "edited");
    for name in ["README", "new"] {
        fs::write(tree.join(name), "staged").expect("staged");
        git(tree, &["add", name]);
    }
    fs::write(tree.join("edited"), "on disk").expect("edit");
    fs::write(tree.join("untracked"), "on disk").expect("file");
    fs::write(Path::new(&dirs[1]).join("draft"), "draft").expect("draft");
    let lock = lock_the_preserved_ref_of(&web, "web");
    release(&s.cfg, "k.a1").expect_err("the ref is locked");
    let kept = "refs/fleet/preserved/k.a1/app";
    let first = git(&app, &["rev-parse", kept]);
    for name in ["README", "new", "untracked"] {
        fs::remove_file(tree.join(name)).expect("the release deleted a file");
    }
    fs::remove_file(&lock).expect("unlock");

    release(&s.cfg, "k.a1").expect("release");

    assert_eq!(git(&app, &["rev-parse", kept]), first);
    let names = git(&app, &["ls-tree", "--name-only", kept]);
    assert_eq!(names, "README\nedited\nnew\nuntracked");
}

#[test]
fn a_release_that_runs_again_leaves_the_ref_of_every_nested_repository() {
    let s = Sandbox::new();
    let (app, web) = (s.origin("app"), s.origin("web"));
    let library = s.origin("library");
    commit(&library, "newer");
    let urls = [url("git+file", &app), url("git+file", &web)];
    let (dirs, _) = s.made("k.a1", &urls);
    let tree = Path::new(&dirs[0]);
    let library = url("file", &library);
    git(tree, &["clone", "-q", "--depth", "1", &library, "shallow"]);
    commit(&tree.join("shallow"), "work");
    git(tree, &["init", "-q", "unborn"]);
    fs::write(tree.join("unborn/draft"), "draft").expect("draft");
    git(&tree.join("unborn"), &["add", "draft"]);
    fs::write(Path::new(&dirs[1]).join("draft"), "draft").expect("draft");
    lock_the_preserved_ref_of(&web, "web");
    release(&s.cfg, "k.a1").expect_err("the ref is locked");
    let refs = ["for-each-ref", "refs/fleet/preserved/k.a1/app+nested"];
    let first = git(&app, &refs);
    assert_eq!(first.lines().count(), 2, "{first}");
    std::thread::sleep(std::time::Duration::from_millis(1100));

    release(&s.cfg, "k.a1").expect_err("the ref is still locked");

    assert_eq!(git(&app, &refs), first);
}

#[test]
fn a_head_with_a_date_far_ahead_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "staged").expect("draft");
    git(&tree, &["add", "draft"]);
    let files = git(&tree, &["write-tree"]);
    let mut command = Command::new("git");
    for var in GIT_LOCATION_ENV {
        command.env_remove(var);
    }
    let made = command
        .current_dir(&tree)
        .args(["-c", "user.name=Test", "-c", "user.email=t@example.invalid"])
        .args(["commit-tree", "--no-gpg-sign", "-p", "HEAD", "-m", "later"])
        .arg(files)
        .env("GIT_COMMITTER_DATE", "@4102444800 +0000")
        .output()
        .expect("run git");
    assert!(made.status.success());
    let later = String::from_utf8(made.stdout).expect("commit");
    git(&tree, &["reset", "-q", "--hard", later.trim()]);
    fs::write(tree.join("draft"), "staged again").expect("draft");
    git(&tree, &["add", "draft"]);
    fs::write(tree.join("draft"), "on disk").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "on disk");
    let staged = format!("{kept}^2:draft");
    assert_eq!(git(&source, &["show", &staged]), "staged again");
}

#[test]
fn a_folder_whose_git_file_names_nothing_is_kept_as_files() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let folder = tree.join("library");
    fs::create_dir(&folder).expect("folder");
    commit(&tree, "library/tracked");
    fs::write(folder.join(".git"), "gitdir: ../nowhere\n").expect(".git");
    fs::write(folder.join("draft"), "draft").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let draft = "refs/fleet/preserved/k.a1/app:library/draft";
    assert_eq!(git(&source, &["show", draft]), "draft");
    assert_eq!(set_aside(&s, "k.a1"), Vec::<PathBuf>::new());
}

#[cfg(target_os = "linux")]
#[test]
fn a_repository_in_a_folder_whose_name_is_not_utf_8_is_set_aside() {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9");
    for place in [".", ".."] {
        let s = Sandbox::new();
        let (tree, _) = worktree_of_a_bare(&s, "k.a1");
        let nested = tree.join(place).join(name);
        fs::create_dir(&nested).expect("nested");
        git(&nested, &["init", "-q"]);
        let work = commit(&nested, "work");

        release(&s.cfg, "k.a1").expect("release");

        let kept = &set_aside(&s, "k.a1")[0];
        let nested = if place == "." {
            kept.join(name)
        } else {
            kept.clone()
        };
        assert_eq!(git(&nested, &["rev-parse", "HEAD"]), work);
    }
}

#[test]
fn a_file_outside_the_folders_of_a_sparse_checkout_is_set_aside() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    for folder in ["inside", "outside"] {
        fs::create_dir(tree.join(folder)).expect("folder");
        commit(&tree, &format!("{folder}/tracked"));
    }
    git(&tree, &["sparse-checkout", "set", "inside"]);
    fs::create_dir_all(tree.join("outside")).expect("folder");
    for folder in ["inside", "outside"] {
        fs::write(tree.join(folder).join("draft"), "draft").expect("draft");
    }

    release(&s.cfg, "k.a1").expect("release");

    assert!(set_aside(&s, "k.a1")[0].join("outside/draft").exists());
    let kept = "refs/fleet/preserved/k.a1/app";
    let names = git(&source, &["ls-tree", "-r", "--name-only", kept]);
    for name in ["inside/draft", "outside/tracked"] {
        assert!(names.contains(name), "{names}");
    }
}

#[test]
fn a_worktree_of_another_repository_brings_only_its_own_work() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let other = s.origin("other");
    git(&other, &["checkout", "-q", "-b", "private"]);
    let private = commit(&other, "private");
    fs::write(other.join("README"), "stashed").expect("edit");
    git(&other, &["stash", "-q"]);
    let stash = git(&other, &["rev-parse", "stash"]);
    git(&other, &["checkout", "-q", "main"]);
    let beside = tree.join("../beside");
    let path = beside.display().to_string();
    git(&other, &["worktree", "add", "-q", "--detach", &path]);
    let work = commit(&beside, "work");
    fs::write(beside.join("draft"), "draft").expect("draft");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/beside";
    assert!(reaches(&source, kept, &work));
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
    for elsewhere in [private, stash] {
        assert!(!reaches(&source, kept, &elsewhere));
    }
    assert!(!beside.exists());
}

#[test]
fn a_release_that_runs_again_leaves_the_whole_work_on_the_ref() {
    let s = Sandbox::new();
    let (app, web) = (s.origin("app"), s.origin("web"));
    let urls = [url("git+file", &app), url("git+file", &web)];
    let (dirs, _) = s.made("k.a1", &urls);
    for dir in &dirs {
        fs::write(Path::new(dir).join("draft"), "draft").expect("draft");
    }
    let lock = web.join(".git/refs/fleet/preserved/k.a1/web.lock");
    fs::create_dir_all(lock.parent().expect("parent")).expect("refs");
    fs::write(&lock, "").expect("lock");
    let kept = "refs/fleet/preserved/k.a1/app";
    release(&s.cfg, "k.a1").expect_err("the ref is locked");
    let whole = git(&app, &["rev-parse", kept]);
    for removed in ["draft", "README"] {
        fs::remove_file(Path::new(&dirs[0]).join(removed)).expect("remove");
    }
    release(&s.cfg, "k.a1").expect_err("the ref is locked");
    fs::remove_file(&lock).expect("unlock");

    release(&s.cfg, "k.a1").expect("release");

    assert_eq!(git(&app, &["rev-parse", kept]), whole);
    assert_eq!(git(&app, &["show", &format!("{kept}:draft")]), "draft");
}

#[test]
fn a_worktree_with_a_clone_that_git_cannot_read_is_set_aside() {
    let s = Sandbox::new();
    let (tree, _) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library");
    let from = library.display().to_string();
    git(&tree, &["clone", "-q", "--shared", &from, "library"]);
    fs::write(tree.join("library/draft"), "draft").expect("draft");
    fs::remove_dir_all(&library).expect("the original is deleted");

    release(&s.cfg, "k.a1").expect("release");

    assert!(set_aside(&s, "k.a1")[0].join("library/draft").exists());
}

#[test]
fn a_worktree_with_an_empty_head_is_set_aside() {
    let s = Sandbox::new();
    let (tree, _) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "draft").expect("draft");
    let head = tree.join(git(&tree, &["rev-parse", "--git-path", "HEAD"]));
    fs::write(head, "").expect("HEAD");

    release(&s.cfg, "k.a1").expect("release");

    assert!(set_aside(&s, "k.a1")[0].join("draft").exists());
}

#[test]
fn a_worktree_with_a_damaged_repository_inside_is_set_aside() {
    let s = Sandbox::new();
    let (tree, _) = worktree_of_a_bare(&s, "k.a1");
    let nested = tree.join("tools/nested");
    fs::create_dir_all(&nested).expect("nested");
    git(&nested, &["init", "-q"]);
    let work = commit(&nested, "work");
    let head = nested.join(".git/HEAD");
    let named = fs::read(&head).expect("HEAD");
    fs::write(&head, "").expect("HEAD");

    release(&s.cfg, "k.a1").expect("release");

    let nested = set_aside(&s, "k.a1")[0].join("tools/nested");
    fs::write(nested.join(".git/HEAD"), named).expect("HEAD");
    assert_eq!(git(&nested, &["rev-parse", "HEAD"]), work);
}

#[test]
fn a_release_keeps_an_edit_that_git_is_told_to_skip() {
    for skip in ["--assume-unchanged", "--skip-worktree"] {
        let s = Sandbox::new();
        let (tree, source) = worktree_of_a_bare(&s, "k.a1");
        git(&tree, &["update-index", skip, "README"]);
        fs::write(tree.join("README"), "edited").expect("edit");
        assert_eq!(git(&tree, &["status", "--porcelain"]), "");

        release(&s.cfg, "k.a1").expect("release");

        assert_eq!(preserved(&source), ["refs/fleet/preserved/k.a1/app"]);
        let edited = "refs/fleet/preserved/k.a1/app:README";
        assert_eq!(git(&source, &["show", edited]), "edited", "{skip}");
    }
}

#[test]
fn a_release_keeps_the_work_in_a_worktree_that_git_did_not_finish() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    git(&tree, &["worktree", "add", "-q", "--detach", "../beside"]);
    fs::write(tree.join("../beside/draft"), "draft").expect("draft");
    let lock = ["worktree", "lock", "--reason", "initializing", "../beside"];
    git(&tree, &lock);

    release(&s.cfg, "k.a1").expect("release");

    let draft = "refs/fleet/preserved/k.a1/beside:draft";
    assert_eq!(git(&source, &["show", draft]), "draft");
    assert!(!git(&source, &["worktree", "list"]).contains("k.a1"));
}

#[cfg(unix)]
#[test]
fn a_release_that_cannot_move_a_folder_moves_the_whole_directory_aside() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    let app = s.origin("app");
    let (dirs, _) = s.made("k.a1", &[url("git+file", &app)]);
    fs::write(Path::new(&dirs[0]).join("draft"), "draft").expect("draft");
    fs::remove_dir_all(&app).expect("the project is deleted");
    let whole = s.cfg.root.join("k.a1");
    fs::set_permissions(&whole, fs::Permissions::from_mode(0o555)).expect("chmod");

    release(&s.cfg, "k.a1").expect("release");

    assert!(!whole.exists());
    let kept = &set_aside(&s, "k.a1")[0];
    let draft = [kept.join("app/draft"), kept.join("draft")];
    assert!(draft.iter().any(|draft| draft.exists()), "{kept:?}");
}

#[test]
fn a_folder_whose_name_git_takes_for_no_ref_does_not_hold_the_release() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    let library = s.origin("library").display().to_string();
    for name in ["a..b", "end.lock"] {
        git(&tree, &["clone", "-q", &library, &format!("../{name}")]);
        commit(&tree.join("..").join(name), "work");
    }

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1";
    assert_eq!(
        preserved(&source),
        [format!("{kept}/a.b"), format!("{kept}/end.lock-")]
    );
}

#[test]
fn an_index_that_a_stopped_release_left_does_not_hold_the_next_one() {
    let s = Sandbox::new();
    let (tree, source) = worktree_of_a_bare(&s, "k.a1");
    fs::write(tree.join("draft"), "draft").expect("draft");
    let left = s.cfg.root.join("k.a1/.fleet-preserve.index.lock");
    fs::write(left, "").expect("lock");

    release(&s.cfg, "k.a1").expect("release");

    let kept = "refs/fleet/preserved/k.a1/app";
    assert_eq!(git(&source, &["show", &format!("{kept}:draft")]), "draft");
}

#[cfg(unix)]
fn hook(dir: &Path, name: &str, log: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).expect("hooks folder");
    let file = dir.join(name);
    let script = format!("#!/bin/sh\necho \"$0\" >> '{}'\n", log.display());
    fs::write(&file, script).expect("hook");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[cfg(unix)]
fn ran(log: &Path) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

#[cfg(unix)]
#[test]
fn hooks_in_a_tracked_folder_run_from_the_checkout_and_not_from_the_branch() {
    let sb = Sandbox::new();
    let checkout = sb.origin("app");
    let (own, branch) = (sb.base.join("own.log"), sb.base.join("branch.log"));
    git(&checkout, &["checkout", "-q", "-b", "with-hooks"]);
    for name in [
        "post-checkout",
        "post-index-change",
        "reference-transaction",
    ] {
        hook(&checkout.join(".githooks"), name, &branch);
    }
    git(&checkout, &["add", "-A"]);
    git(&checkout, &["commit", "-q", "-m", "hooks of the branch"]);
    git(&checkout, &["checkout", "-q", "main"]);
    hook(&checkout.join(".githooks"), "post-checkout", &own);
    git(&checkout, &["add", "-A"]);
    git(&checkout, &["commit", "-q", "-m", "hooks of the checkout"]);
    git(&checkout, &["config", "core.hooksPath", ".githooks"]);

    let (dirs, _) = sb.made(
        "t1",
        &[format!("{}#with-hooks", url("git+file", &checkout))],
    );
    fs::write(Path::new(&dirs[0]).join("new"), "work").expect("work");
    release(&sb.cfg, "t1").expect("release");

    assert_eq!(ran(&branch), Vec::<String>::new());
    let expected = checkout.join(".githooks/post-checkout");
    assert_eq!(ran(&own), [expected.display().to_string()]);
}

#[cfg(unix)]
#[test]
fn hooks_in_a_folder_the_checkout_does_not_track_do_not_start_with_a_worktree() {
    let sb = Sandbox::new();
    let checkout = sb.origin("app");
    let log = sb.base.join("hooks.log");
    git(&checkout, &["checkout", "-q", "-b", "with-hooks"]);
    hook(&checkout.join(".husky/_"), "post-checkout", &log);
    git(&checkout, &["add", "-A"]);
    git(&checkout, &["commit", "-q", "-m", "tracks them"]);
    git(&checkout, &["checkout", "-q", "main"]);
    hook(&checkout.join(".husky/_"), "post-checkout", &log);
    git(&checkout, &["config", "core.hooksPath", ".husky/_"]);

    for base in ["main", "with-hooks"] {
        sb.made(base, &[format!("{}#{base}", url("git+file", &checkout))]);
    }

    assert_eq!(ran(&log), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn hooks_in_the_git_folder_still_run() {
    let sb = Sandbox::new();
    let checkout = sb.origin("app");
    let log = sb.base.join("hooks.log");
    hook(&checkout.join(".git/hooks"), "post-checkout", &log);

    sb.made("t1", &[url("git+file", &checkout)]);

    assert_eq!(ran(&log).len(), 1);
}

#[cfg(unix)]
#[test]
fn a_file_monitor_of_the_repository_does_not_start() {
    let sb = Sandbox::new();
    let checkout = sb.origin("app");
    let log = sb.base.join("monitor.log");
    hook(&sb.base, "monitor", &log);
    let monitor = sb.base.join("monitor").display().to_string();
    git(&checkout, &["config", "core.fsmonitor", &monitor]);

    let (dirs, _) = sb.made("t1", &[url("git+file", &checkout)]);
    fs::write(Path::new(&dirs[0]).join("new"), "work").expect("work");
    release(&sb.cfg, "t1").expect("release");

    assert_eq!(ran(&log), Vec::<String>::new());
}

#[test]
fn a_failed_fetch_names_the_remote_without_its_password() {
    let sb = Sandbox::new();
    let answer = sb.make(
        "t1",
        &["git+https://someone:made-up@127.0.0.1:9/repo.git".to_string()],
    );
    let Answer::Failed { why } = answer else {
        panic!("{answer:?}");
    };
    assert!(why.contains("127.0.0.1:9/repo.git"), "{why}");
    assert!(!why.contains("made-up"), "{why}");
}
