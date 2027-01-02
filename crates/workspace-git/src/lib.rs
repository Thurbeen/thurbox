use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(unix)]
mod mount;

#[cfg(unix)]
use mount::{is_a_mount_point, may_hold_a_mount};

#[cfg(not(unix))]
fn may_hold_a_mount(_path: &Path) -> bool {
    false
}

#[cfg(not(unix))]
fn is_a_mount_point(_path: &Path) -> bool {
    false
}

#[cfg(unix)]
mod temp;

#[cfg(unix)]
pub use temp::{find_temp, make_temp};

pub const SCHEMES: &[&str] = &["git+https", "git+ssh", "git+file", "file"];

pub const DEFAULT_PRESERVE_DAYS: u64 = 30;

const NO_HOOKS: &str = "/dev/null";
const RECORD: &str = ".fleet-workspace.json";

const KEY_SOURCES: &str = ".fleet-sources";

const CHECKOUTS: &str = ".checkouts";

const SAME_DATE: &str = "@0 +0000";
const LONGEST_REF_NAME: usize = 200;
const SET_ASIDE: &str = ".set-aside";

const PRESERVED: &str = "refs/fleet/preserved";

const FETCH_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

const MAX_KEY: usize = 128;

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

#[derive(Debug, Clone)]
pub struct Config {
    pub root: PathBuf,
    pub temp_root: PathBuf,
    pub preserve_days: u64,
}

impl Config {
    pub fn new(root: PathBuf) -> Config {
        Config {
            temp_root: root.join(".tmp"),
            root,
            preserve_days: DEFAULT_PRESERVE_DAYS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    Made { dirs: Vec<String>, adopted: bool },
    Unsupported { url: String },
    Failed { why: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    Dir(PathBuf),
    Git {
        remote: String,
        name: String,
        branch: Option<String>,
        base: Option<String>,
        local: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    urls: Vec<String>,
    dirs: Vec<String>,
    trees: Vec<Tree>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    releasing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tree {
    name: String,
    source: String,
    path: String,
}

pub fn make(cfg: &Config, key: &str, urls: &[String]) -> Result<Answer, String> {
    match make_workspace(cfg, key, urls) {
        Ok(Answer::Failed { why }) => Ok(Answer::Failed {
            why: without_passwords(&why),
        }),
        Ok(Answer::Unsupported { url }) => Ok(Answer::Unsupported {
            url: without_passwords(&url),
        }),
        Err(why) => Err(without_passwords(&why)),
        made => made,
    }
}

fn without_passwords(text: &str) -> String {
    let mut parts = text.split("://");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let is_http = out.ends_with("http") || out.ends_with("https");
        let end = part
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(part.len());
        let (authority, rest) = part.split_at(end);
        out.push_str("://");
        match authority.rsplit_once('@') {
            Some((_, host)) if is_http => out.push_str(host),
            Some((login, host)) => {
                let user = login.split(':').next().unwrap_or_default();
                out.push_str(&format!("{user}@{host}"));
            }
            None => out.push_str(authority),
        }
        out.push_str(rest);
    }
    out
}

fn make_workspace(cfg: &Config, key: &str, urls: &[String]) -> Result<Answer, String> {
    if let Err(why) = check_key(key) {
        return Ok(Answer::Failed { why });
    }
    let mut requests = Vec::with_capacity(urls.len());
    for url in urls {
        match parse(url) {
            Parsed::Ok(r) => requests.push(r),
            Parsed::Unsupported => return Ok(Answer::Unsupported { url: url.clone() }),
            Parsed::Bad(why) => return Ok(Answer::Failed { why }),
        }
    }
    dedupe_names(&mut requests);
    let dir = cfg.root.join(key);
    if let Some(record) = read_record(&dir)? {
        if !record.releasing && record.urls != urls {
            return Ok(Answer::Failed {
                why: format!("key {key} already holds a workspace of other URLs"),
            });
        }
        let is_whole = !record.releasing
            && record
                .trees
                .iter()
                .all(|tree| Path::new(&tree.path).is_dir());
        if is_whole {
            return Ok(Answer::Made {
                dirs: record.dirs,
                adopted: true,
            });
        }
        release_workspace(cfg, key)?;
    }
    rollback(cfg, key)?;
    prune(cfg);
    let mut trees = Vec::new();
    let mut dirs = Vec::with_capacity(requests.len());
    for request in &requests {
        let made = match request {
            Request::Dir(path) => Ok(path.display().to_string()),
            Request::Git {
                remote,
                name,
                branch,
                base,
                local,
            } => worktree(
                cfg,
                key,
                remote,
                *local,
                name,
                branch.as_deref(),
                base.as_deref(),
            )
            .map(|tree| {
                let path = tree.path.clone();
                trees.push(tree);
                path
            }),
        };
        match made {
            Ok(path) => dirs.push(path),
            Err(why) => {
                rollback(cfg, key)?;
                return Ok(Answer::Failed { why });
            }
        }
    }
    let record = Record {
        urls: urls.to_vec(),
        dirs: dirs.clone(),
        trees,
        releasing: false,
    };
    if let Err(why) = write_record(&dir, &record) {
        rollback(cfg, key)?;
        return Ok(Answer::Failed { why });
    }
    Ok(Answer::Made {
        dirs,
        adopted: false,
    })
}

pub fn release(cfg: &Config, key: &str) -> Result<(), String> {
    check_key(key)?;
    release_workspace(cfg, key).map_err(|why| without_passwords(&why))?;
    #[cfg(unix)]
    temp::release_temp(cfg, key);
    Ok(())
}

fn release_workspace(cfg: &Config, key: &str) -> Result<(), String> {
    let dir = cfg.root.join(key);
    let mut sources = listed_paths(&dir.join(KEY_SOURCES));
    for tree in read_record(&dir)?.into_iter().flat_map(|r| r.trees) {
        sources.push(PathBuf::from(tree.source));
    }
    remove_workspace(cfg, key, sources, Work::Preserved)
}

pub fn discard(cfg: &Config, key: &str) -> Result<(), String> {
    check_key(key)?;
    rollback(cfg, key).map_err(|why| without_passwords(&why))?;
    #[cfg(unix)]
    temp::release_temp(cfg, key);
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub urls: Vec<String>,
    pub dirs: Vec<String>,
}

pub fn inspect(cfg: &Config, key: &str) -> Result<Option<Workspace>, String> {
    check_key(key)?;
    Ok(read_record(&cfg.root.join(key))?
        .filter(|r| !r.releasing)
        .map(|r| Workspace {
            urls: r.urls,
            dirs: r.dirs,
        }))
}

fn remove_dir(dir: &Path) -> Result<(), String> {
    if may_hold_a_mount(dir) {
        return Err(format!("{} holds a mount", dir.display()));
    }
    let mut result = fs::remove_dir_all(dir);
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
    {
        grant_owner_write_without_following_links(dir);
        result = fs::remove_dir_all(dir);
    }
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", dir.display())),
    }
}

fn grant_owner_write_without_following_links(dir: &Path) {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mut permissions = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    let _ = fs::set_permissions(dir, permissions);
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        grant_owner_write_without_following_links(&entry.path());
    }
}

fn read_record(dir: &Path) -> Result<Option<Record>, String> {
    let path = dir.join(RECORD);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("cannot read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn write_record(dir: &Path, record: &Record) -> Result<(), String> {
    use std::io::Write;
    let path = dir.join(RECORD);
    let partial = dir.join(format!("{RECORD}.partial"));
    let write = || {
        fs::create_dir_all(dir)?;
        let mut file = fs::File::create(&partial)?;
        file.write_all(&serde_json::to_vec_pretty(record)?)?;
        file.sync_all()?;
        fs::rename(&partial, &path)
    };
    write().map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn record_the_release(dir: &Path) -> Result<(), String> {
    let trees = read_record(dir)?.map(|r| r.trees).unwrap_or_default();
    let releasing = Record {
        urls: Vec::new(),
        dirs: Vec::new(),
        trees,
        releasing: true,
    };
    write_record(dir, &releasing)
}

fn rollback(cfg: &Config, key: &str) -> Result<(), String> {
    let sources = listed_paths(&cfg.root.join(key).join(KEY_SOURCES));
    remove_workspace(cfg, key, sources, Work::Dropped)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Preserved,
    Dropped,
}

fn remove_workspace(
    cfg: &Config,
    key: &str,
    mut sources: Vec<PathBuf>,
    work: Work,
) -> Result<(), String> {
    let dir = cfg.root.join(key);
    if !dir.exists() {
        return Ok(());
    }
    if is_a_mount_point(&dir) {
        return Err(format!(
            "{} is a mount point, or its mounts cannot be read: unmount it to release the workspace",
            dir.display()
        ));
    }
    sources.sort();
    sources.dedup();
    sources
        .retain(|source| is_repository_folder(source) && git_answers_for(source).unwrap_or(true));
    let mut locks = Vec::with_capacity(sources.len());
    let mut worktrees = Vec::new();
    for source in &sources {
        locks.push(lock_repository(cfg, source)?);
        let below = match worktrees_below(source, &dir) {
            Err(_) if work == Work::Dropped => Vec::new(),
            below => below?,
        };
        worktrees.extend(below.into_iter().map(|path| (source, path)));
    }
    match work {
        Work::Dropped => {
            for (source, path) in &worktrees {
                if !may_hold_a_mount(path) {
                    remove_worktree(source, path)?;
                }
            }
            for folder in folders_in(&dir)? {
                if !may_hold_a_mount(&folder) {
                    remove_dir(&folder)?;
                } else if set_aside(cfg, key, &folder).is_err() {
                    set_aside(cfg, key, &dir)?;
                    break;
                }
            }
        }
        Work::Preserved => {
            let kept = preserve(&dir, key, &sources)?;
            if record_the_release(&dir).is_ok() {
                remove_kept_and_set_aside_the_rest(cfg, key, &worktrees, &kept)?;
            } else {
                set_aside(cfg, key, &dir)?;
            }
        }
    }
    for source in &sources {
        let _ = git(source, &["worktree", "prune"], &[]);
    }
    if may_hold_a_mount(&dir) {
        return set_aside(cfg, key, &dir);
    }
    remove_dir(&dir)
}

fn remove_kept_and_set_aside_the_rest(
    cfg: &Config,
    key: &str,
    worktrees: &[(&PathBuf, PathBuf)],
    kept: &[PathBuf],
) -> Result<(), String> {
    for (source, path) in worktrees {
        if kept.contains(path) {
            let _ = remove_worktree(source, path);
        }
    }
    let dir = cfg.root.join(key);
    for folder in folders_in(&dir)? {
        let is_removed = kept.contains(&folder) && remove_dir(&folder).is_ok();
        if !is_removed && set_aside(cfg, key, &folder).is_err() {
            return set_aside(cfg, key, &dir);
        }
    }
    Ok(())
}

fn set_aside(cfg: &Config, key: &str, folder: &Path) -> Result<(), String> {
    if fs::remove_dir(folder).is_ok() {
        return Ok(());
    }
    let kept = cfg.root.join(SET_ASIDE).join(key);
    fs::create_dir_all(&kept).map_err(|e| format!("cannot make {}: {e}", kept.display()))?;
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let to = kept.join(format!("{name}.{}", unix_now()));
    fs::rename(folder, &to)
        .or_else(|refused| {
            if may_hold_a_mount(folder) {
                return Err(refused);
            }
            grant_owner_write_without_following_links(folder);
            fs::rename(folder, &to)
        })
        .map_err(|e| format!("cannot move {} to {}: {e}", folder.display(), to.display()))
}

fn prune_set_aside(cfg: &Config, now: u64, keep: u64) {
    for key in folders_in(&cfg.root.join(SET_ASIDE)).unwrap_or_default() {
        for folder in folders_in(&key).unwrap_or_default() {
            let since = folder
                .extension()
                .and_then(|e| e.to_str()?.parse::<u64>().ok());
            if since.is_some_and(|since| now.saturating_sub(since) >= keep) {
                let _ = remove_dir(&folder);
            }
        }
        let _ = fs::remove_dir(&key);
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn worktrees_below(repository: &Path, dir: &Path) -> Result<Vec<PathBuf>, String> {
    let real = plain(
        dir.canonicalize()
            .map_err(|e| format!("cannot read {}: {e}", dir.display()))?,
    );
    let listed = git(
        repository,
        &["worktree", "list", "--porcelain"],
        &[("LC_ALL", "C")],
    )?;
    let paths = listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(Path::new);
    let below = paths.filter_map(|path| {
        path.strip_prefix(&real)
            .or_else(|_| path.strip_prefix(dir))
            .ok()
            .map(|below| dir.join(below))
    });
    Ok(below.filter(|path| !leads_out_of(&real, path)).collect())
}

fn leads_out_of(real_dir: &Path, path: &Path) -> bool {
    path.canonicalize()
        .is_ok_and(|real| !plain(real).starts_with(real_dir))
}

fn folders_in(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let unreadable = |e: std::io::Error| format!("cannot read {}: {e}", dir.display());
    let mut folders = Vec::new();
    for entry in fs::read_dir(dir).map_err(unreadable)? {
        let path = entry.map_err(unreadable)?.path();
        if is_folder(&path) {
            folders.push(path);
        }
    }
    Ok(folders)
}

fn is_worktree(path: &Path) -> bool {
    named_git_folder(path).is_some()
}

fn named_git_folder(path: &Path) -> Option<PathBuf> {
    let dot_git = path.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let gitfile = fs::read_to_string(&dot_git).ok()?;
    let named = path.join(gitfile.trim_end().strip_prefix("gitdir: ")?);
    named.exists().then_some(named)
}

fn git_answers_for(path: &Path) -> Result<bool, String> {
    let named = named_git_folder(path).unwrap_or(path.to_path_buf());
    let named = named
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", named.display()))?;
    Ok(git_dir(path)? == named)
}

fn is_repository_folder(path: &Path) -> bool {
    is_worktree(path) || path.join("HEAD").is_file()
}

fn remove_worktree(source: &Path, path: &Path) -> Result<(), String> {
    if !is_worktree(path) || may_hold_a_mount(path) {
        return remove_dir(path);
    }
    git_remove_worktree(source, path)
        .map(|_| ())
        .or_else(|first| {
            remove_dir(path).map_err(|second| format!("{first}; removing what is left: {second}"))
        })
}

fn git_remove_worktree(source: &Path, path: &Path) -> Result<String, String> {
    let path = path.display().to_string();
    git(
        source,
        &["worktree", "remove", "--force", "--force", &path],
        &[],
    )
}

fn sources(cfg: &Config) -> Vec<PathBuf> {
    fs::read_dir(cfg.root.join(".sources"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

fn listed_paths(file: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for line in fs::read_to_string(file).unwrap_or_default().lines() {
        let path = PathBuf::from(line);
        if !line.is_empty() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

fn list_path(file: &Path, path: &Path) -> Result<(), String> {
    use std::io::Write;
    if listed_paths(file).iter().any(|p| p == path) {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .and_then(|mut f| writeln!(f, "{}", path.display()))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))
}

fn main_checkout(repo: &Path, common: &str) -> Result<PathBuf, String> {
    let joined = repo.join(common);
    let common = joined
        .canonicalize()
        .map(plain)
        .map_err(|e| format!("cannot read {}: {e}", joined.display()))?;
    if common.file_name().is_some_and(|n| n == ".git") {
        common
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("{} has no parent directory", common.display()))
    } else {
        Ok(common)
    }
}

fn plain(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => path,
    }
}

fn checkout(remote: &str) -> Result<Option<PathBuf>, String> {
    let path = PathBuf::from(remote);
    if !path.is_dir() {
        return Ok(None);
    }
    let bare = git(&path, &["rev-parse", "--is-bare-repository"], &[])
        .map_err(|why| format!("{remote} is no git repository: {why}"))?;
    if bare != "false" {
        return Ok(None);
    }
    let common = git(&path, &["rev-parse", "--git-common-dir"], &[])
        .map_err(|why| format!("cannot find the checkout {remote} belongs to: {why}"))?;
    main_checkout(&path, &common)
        .map(Some)
        .map_err(|why| format!("cannot find the checkout {remote} belongs to: {why}"))
}

fn preserve(dir: &Path, key: &str, sources: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let Some(first) = sources.first() else {
        return Ok(Vec::new());
    };
    let real = dir
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut search = Search {
        dir,
        found: Vec::new(),
        not_kept: BTreeSet::new(),
        removed: vec![real],
    };
    let mut linked = Vec::new();
    for source in sources {
        linked.extend(search.worktrees_of(source)?);
    }
    let mut roots = folders_in(dir)?;
    roots.retain(|folder| folder.to_str().is_some() && is_repository(folder).unwrap_or(false));
    roots.sort();
    linked.retain(|path| !roots.contains(path));
    roots.append(&mut linked);
    for root in &roots {
        let home = Home {
            folder: root.clone(),
            source: source_of(sources, root)
                .ok()
                .flatten()
                .unwrap_or(first)
                .clone(),
        };
        search.look_in(root, &home);
    }
    let Search {
        found,
        mut not_kept,
        ..
    } = search;
    let mut names = RefNames::default();
    for repository in &found {
        let top = repository.home.folder.as_path();
        let name = if repository.path == top {
            names.of_folder(top)
        } else {
            names.of_nested_work(top)
        };
        let kept_as = format!("{PRESERVED}/{key}/{name}");
        match repository.keep(dir, key, sources, &kept_as) {
            Ok(Files::Kept) => {}
            Ok(Files::Missed) | Err(Failure::Reading) => {
                not_kept.insert(top.to_path_buf());
            }
            Err(Failure::Writing(why)) => return Err(why),
        }
    }
    roots.retain(|root| !not_kept.iter().any(|folder| root.starts_with(folder)));
    Ok(roots)
}

#[derive(Default)]
struct RefNames<'a> {
    of_folders: BTreeMap<&'a Path, String>,
    lowercase: BTreeSet<String>,
    nested: BTreeMap<&'a Path, usize>,
}

impl<'a> RefNames<'a> {
    fn of_folder(&mut self, folder: &'a Path) -> String {
        if let Some(name) = self.of_folders.get(folder) {
            return name.clone();
        }
        let plain = ref_name(&folder.file_name().unwrap_or_default().to_string_lossy());
        let mut name = plain.clone();
        let mut n = 1;
        while !self.lowercase.insert(name.to_lowercase()) {
            n += 1;
            name = format!("{plain}+{n}");
        }
        self.of_folders.insert(folder, name.clone());
        name
    }

    fn of_nested_work(&mut self, folder: &'a Path) -> String {
        let name = self.of_folder(folder);
        let n = self.nested.entry(folder).or_default();
        *n += 1;
        format!("{name}+nested/{n}")
    }
}

fn ref_name(folder: &str) -> String {
    let mut name = repo_name(folder);
    while name.contains("..") {
        name = name.replace("..", ".");
    }
    name.truncate(LONGEST_REF_NAME);
    if name.ends_with('.') || name.ends_with(".lock") {
        name.push('-');
    }
    name
}

#[derive(Clone)]
struct Home {
    folder: PathBuf,
    source: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Files {
    Kept,
    Missed,
}

enum Failure {
    Reading,
    Writing(String),
}

impl From<String> for Failure {
    fn from(_: String) -> Failure {
        Failure::Reading
    }
}

struct Repository {
    path: PathBuf,
    stays: bool,
    home: Home,
    is_changed: bool,
    nested: Vec<String>,
}

fn source_of<'a>(sources: &'a [PathBuf], tree: &Path) -> Result<Option<&'a PathBuf>, String> {
    let own = common_dir(tree)?;
    for source in sources {
        if common_dir(source)? == own {
            return Ok(Some(source));
        }
    }
    Ok(None)
}

struct Search<'a> {
    dir: &'a Path,
    found: Vec<Repository>,
    not_kept: BTreeSet<PathBuf>,
    removed: Vec<PathBuf>,
}

impl Search<'_> {
    fn top_folder(&self, path: &Path) -> Option<PathBuf> {
        let below = path.strip_prefix(self.dir).ok()?;
        below.iter().next().map(|top| self.dir.join(top))
    }

    fn worktrees_of(&mut self, repository: &Path) -> Result<Vec<PathBuf>, String> {
        let mut worktrees = worktrees_below(repository, self.dir)?;
        let entries = common_dir(repository)?.join("worktrees");
        worktrees.retain(|path| {
            let is_connected = is_worktree(path) || reconnect(path, &entries, self.dir);
            if !is_connected && is_folder(path) {
                self.not_kept.extend(self.top_folder(path));
            }
            is_connected
        });
        Ok(worktrees)
    }

    fn look_in(&mut self, path: &Path, home: &Home) {
        if self.found.iter().any(|known| known.path == path) {
            return;
        }
        let mut home = home.clone();
        if let Some(top) = self.top_folder(path) {
            home.folder = top;
        }
        if self.read(path, &home).is_err() {
            self.not_kept.insert(home.folder);
        }
    }

    fn read(&mut self, path: &Path, home: &Home) -> Result<(), String> {
        if !git_answers_for(path)? {
            return Err(format!("{} holds no whole repository", path.display()));
        }
        let (own, common) = (git_dir(path)?, common_dir(path)?);
        if own != common {
            self.removed.push(own.clone());
        }
        let is_removed = |git_dir: &Path| self.removed.iter().any(|d| git_dir.starts_with(d));
        let (own_goes, stays) = (is_removed(&own), !is_removed(&common));
        let (is_changed, folders) = if has_working_files(path)? {
            changes_and_folders(path).unwrap_or_else(|_| {
                self.not_kept.insert(home.folder.clone());
                (true, BTreeSet::new())
            })
        } else {
            if path.join(".git").exists() {
                self.not_kept.insert(home.folder.clone());
            }
            (false, BTreeSet::new())
        };
        let real = path.canonicalize().map(plain).unwrap_or(path.into());
        let mut nested = Vec::new();
        for name in folders {
            let folder = path.join(&name);
            if !is_folder(&folder) || !is_worktree(&folder) || leads_out_of(&real, &folder) {
                continue;
            }
            if is_repository(&folder).unwrap_or(false) {
                nested.push(name);
            } else {
                self.not_kept.insert(home.folder.clone());
            }
        }
        let mut others: Vec<PathBuf> = nested.iter().map(|name| path.join(name)).collect();
        self.found.push(Repository {
            path: path.to_path_buf(),
            stays,
            home: home.clone(),
            is_changed,
            nested,
        });
        others.extend(self.worktrees_of(path)?);
        if own_goes {
            others.extend(submodule_repositories(path)?);
        }
        for repository in &others {
            self.look_in(repository, home);
        }
        Ok(())
    }
}

fn reconnect(worktree: &Path, entries: &Path, key_dir: &Path) -> bool {
    let dot_git = worktree.join(".git");
    let Ok(real) = worktree.canonicalize() else {
        return false;
    };
    if fs::symlink_metadata(&dot_git).is_ok_and(|meta| !meta.is_file()) {
        return false;
    }
    let names_the_worktree = |entry: &PathBuf| {
        fs::read_to_string(entry.join("gitdir")).is_ok_and(|named| {
            let named = entry.join(named.trim_end());
            let folder = named.parent().and_then(|dir| dir.canonicalize().ok());
            folder.is_some_and(|folder| folder == real)
        })
    };
    let entries = folders_in(entries).unwrap_or_default();
    let Some(entry) = entries.into_iter().find(names_the_worktree) else {
        return false;
    };
    let gitfile = format!("gitdir: {}\n", plain(entry).display());
    let unfinished = key_dir.join(".fleet-gitfile");
    let _ = fs::remove_file(&unfinished);
    let written = fs::write(&unfinished, gitfile).and_then(|()| fs::rename(&unfinished, &dot_git));
    if written.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    written.is_ok() && is_worktree(worktree)
}

fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn is_repository(path: &Path) -> Result<bool, String> {
    Ok(is_worktree(path) && git(path, &["rev-parse", "--show-cdup"], &[])?.is_empty())
}

fn has_working_files(repository: &Path) -> Result<bool, String> {
    git(repository, &["rev-parse", "--is-inside-work-tree"], &[]).map(|answer| answer == "true")
}

fn changes_and_folders(tree: &Path) -> Result<(bool, BTreeSet<String>), String> {
    let status = git_bytes(
        tree,
        &[
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ],
        &[],
    )?;
    let index = git_bytes(
        tree,
        &["ls-files", "-v", "--stage", "-z", "--", ":(top)"],
        &[],
    )?;
    let is_sparse = is_sparse(tree);
    let mut is_changed = !status.is_empty();
    let mut folders: BTreeSet<&[u8]> = BTreeSet::new();
    for entry in status.split(|byte| *byte == 0) {
        let Some(path) = entry.get(3..) else {
            continue;
        };
        let folder = path.strip_suffix(b"/");
        folders.extend(folder);
        add_parents(&mut folders, folder.unwrap_or(path));
    }
    for line in index.split(|byte| *byte == 0) {
        let Some(tab) = line.iter().position(|byte| *byte == b'\t') else {
            continue;
        };
        let path = &line[tab + 1..];
        is_changed |= match line[0] {
            b'h' | b's' => true,
            b'S' => !is_sparse,
            _ => false,
        };
        if line[2..].starts_with(b"160000 ") {
            folders.insert(path);
        }
        add_parents(&mut folders, path);
    }
    let names = folders.into_iter().map(|name| {
        String::from_utf8(name.to_vec())
            .map_err(|e| format!("a folder in {} has no readable name: {e}", tree.display()))
    });
    Ok((is_changed, names.collect::<Result<_, _>>()?))
}

fn add_parents<'a>(folders: &mut BTreeSet<&'a [u8]>, mut path: &'a [u8]) {
    while let Some(slash) = path.iter().rposition(|byte| *byte == b'/') {
        path = &path[..slash];
        if !folders.insert(path) {
            break;
        }
    }
}

fn submodule_repositories(tree: &Path) -> Result<Vec<PathBuf>, String> {
    let real = |path: &Path| path.canonicalize().map(plain).ok();
    let modules = tree.join(git(tree, &["rev-parse", "--git-path", "modules"], &[])?);
    let mut places = Vec::new();
    for repository in repositories_in(&modules)? {
        let config = repository.join("config").display().to_string();
        let setting = |args: &[&str]| {
            let in_file = [&["config", "--file", config.as_str()][..], args].concat();
            git(tree, &in_file, &[])
        };
        let checkout = setting(&["core.worktree"])
            .ok()
            .map(|path| repository.join(path))
            .filter(|checkout| checkout.join(".git").exists());
        let inside = checkout.as_deref().and_then(|checkout| {
            let below = real(checkout)?
                .strip_prefix(real(tree)?)
                .ok()?
                .to_path_buf();
            Some(tree.join(below))
        });
        if checkout.is_none() {
            let _ = setting(&["--unset", "core.worktree"]);
        }
        places.push(inside.unwrap_or(repository));
    }
    Ok(places)
}

fn repositories_in(modules: &Path) -> Result<Vec<PathBuf>, String> {
    if !is_folder(modules) {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for folder in folders_in(modules)? {
        if folder.join("HEAD").is_file() {
            found.push(folder);
        } else {
            found.extend(repositories_in(&folder)?);
        }
    }
    Ok(found)
}

impl Repository {
    fn keep(
        &self,
        dir: &Path,
        key: &str,
        sources: &[PathBuf],
        kept_as: &str,
    ) -> Result<Files, Failure> {
        let tree = &self.path;
        let shared = source_of(sources, tree)?;
        let commits = unkept_commits(tree, self.stays)?;
        if !self.is_changed && commits.is_empty() {
            return Ok(Files::Kept);
        }
        let source = shared.unwrap_or(&self.home.source);
        let message = format!(
            "fleet: work preserved when {key} was released, from {}",
            tree.strip_prefix(dir).unwrap_or(tree).display()
        );
        let unborn: Vec<&String> = self
            .nested
            .iter()
            .filter(|path| verify(&tree.join(path), "HEAD").is_none())
            .collect();
        let index = dir.join(".fleet-preserve.index");
        remove_index(&index);
        let has_history = shared.is_some() || has_whole_history(tree)?;
        let commit = commit_everything(tree, &index, &unborn, &commits, has_history, &message);
        remove_index(&index);
        if shared.is_some() {
            let (commit, files) = commit.map_err(Failure::Writing)?;
            keep_commit(source, &commit, kept_as, &message).map_err(Failure::Writing)?;
            return Ok(files);
        }
        let (commit, files) = commit?;
        git(
            source,
            &[
                "-c",
                "protocol.version=2",
                "fetch",
                "-q",
                "--no-tags",
                "--no-write-fetch-head",
                &tree.display().to_string(),
                &commit,
            ],
            &[("GIT_NO_LAZY_FETCH", "0")],
        )?;
        keep_commit(source, &commit, kept_as, &message).map_err(Failure::Writing)?;
        Ok(files)
    }
}

fn keep_commit(source: &Path, commit: &str, kept_as: &str, message: &str) -> Result<(), String> {
    let commit = match verify(source, kept_as) {
        Some(earlier) if only_lacks_files_of(source, commit, &earlier) => return Ok(()),
        Some(earlier) => commit_tree(
            source,
            &format!("{commit}^{{tree}}"),
            &[commit.to_string(), earlier],
            message,
        )?,
        None => commit.to_string(),
    };
    git(source, &["update-ref", kept_as, &commit], &[]).map(|_| ())
}

fn only_lacks_files_of(source: &Path, commit: &str, earlier: &str) -> bool {
    let added_or_changed = ["diff-tree", "-r", "--diff-filter=d", "--quiet"];
    let added_or_changed = [&added_or_changed[..], &[earlier, commit]].concat();
    let new_commits = ["rev-list", "--max-count=2", commit, "--not", earlier];
    git(source, &added_or_changed, &[]).is_ok()
        && git(source, &new_commits, &[]).is_ok_and(|new| new == commit)
}

fn has_whole_history(tree: &Path) -> Result<bool, String> {
    let is_shallow = git(tree, &["rev-parse", "--is-shallow-repository"], &[])? == "true";
    let promised = ["config", "--get-regexp", r"^remote\..*\.promisor$"];
    Ok(!is_shallow && git(tree, &promised, &[]).is_err())
}

fn common_dir(repository: &Path) -> Result<PathBuf, String> {
    named_dir(repository, "--git-common-dir")
}

fn git_dir(repository: &Path) -> Result<PathBuf, String> {
    named_dir(repository, "--git-dir")
}

fn named_dir(repository: &Path, name: &str) -> Result<PathBuf, String> {
    let joined = repository.join(git(repository, &["rev-parse", name], &[])?);
    joined
        .canonicalize()
        .map_err(|e| format!("cannot read {}: {e}", joined.display()))
}

fn unkept_commits(tree: &Path, stays: bool) -> Result<Vec<String>, String> {
    let mut tips = commits_of_stopped_commands(tree)?;
    if stays {
        if git(tree, &["symbolic-ref", "-q", "HEAD"], &[]).is_err() {
            tips.extend(verify(tree, "HEAD"));
        }
    } else {
        tips.extend(verify(tree, "HEAD"));
        let branches = ["for-each-ref", "--format=%(objectname)", "refs/heads"];
        let named = git(tree, &branches, &[])?;
        let stashed = match verify(tree, "refs/stash") {
            Some(_) => git(tree, &["rev-list", "-g", "refs/stash"], &[])?,
            None => String::new(),
        };
        for tip in named.lines().chain(stashed.lines()) {
            if !tips.iter().any(|known| known == tip) {
                tips.push(tip.to_string());
            }
        }
    }
    let kept_by: &[&str] = if stays {
        &["--branches", "--tags", "--remotes"]
    } else {
        &["--remotes"]
    };
    let mut unkept = Vec::new();
    for tip in tips {
        let mut args = vec!["rev-list", "--max-count=1", &tip, "--not"];
        args.extend(kept_by);
        if !git(tree, &args, &[])?.is_empty() {
            unkept.push(tip);
        }
    }
    if !stays {
        for commit in tagged_here(tree)? {
            if !unkept.contains(&commit) {
                unkept.push(commit);
            }
        }
    }
    Ok(unkept)
}

fn commits_of_stopped_commands(tree: &Path) -> Result<Vec<String>, String> {
    let git_dir = git_dir(tree)?;
    let mut commits = Vec::new();
    for name in ["MERGE_AUTOSTASH", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        commits.extend(verify(tree, name));
    }
    for name in [
        "rebase-merge/autostash",
        "rebase-merge/orig-head",
        "rebase-apply/autostash",
        "rebase-apply/orig-head",
        "BISECT_START",
        "MERGE_HEAD",
    ] {
        let named = fs::read_to_string(git_dir.join(name)).unwrap_or_default();
        commits.extend(named.lines().filter_map(|commit| verify(tree, commit)));
    }
    let own_refs = [
        "for-each-ref",
        "--format=%(refname)",
        "refs/bisect",
        "refs/rewritten",
        "refs/worktree",
    ];
    let own_refs = git(tree, &own_refs, &[])?;
    let mut others: Vec<String> = own_refs.lines().filter_map(|r| verify(tree, r)).collect();
    let to_pick = fs::read_to_string(git_dir.join("sequencer/todo")).unwrap_or_default();
    let to_pick = to_pick.lines().filter(|line| !line.starts_with('#'));
    others.extend(to_pick.filter_map(|line| line.split(' ').nth(1).map(String::from)));
    if !others.is_empty() {
        let mut latest = vec!["merge-base", "--independent"];
        latest.extend(others.iter().map(String::as_str));
        commits.extend(git(tree, &latest, &[])?.lines().map(String::from));
    }
    Ok(commits)
}

fn tagged_here(tree: &Path) -> Result<Vec<String>, String> {
    let tagged = [
        "rev-list",
        "--simplify-by-decoration",
        "--tags",
        "--not",
        "--remotes",
    ];
    let mut tagged: Vec<String> = git(tree, &tagged, &[])?.lines().map(String::from).collect();
    if let Ok(visited) = git(tree, &["rev-list", "--no-walk", "--reflog"], &[]) {
        let visited: HashSet<&str> = visited.lines().collect();
        tagged.retain(|commit| visited.contains(commit.as_str()));
    }
    Ok(tagged)
}

fn commit_everything(
    tree: &Path,
    index: &Path,
    unborn: &[&String],
    commits: &[String],
    has_history: bool,
    message: &str,
) -> Result<(String, Files), String> {
    let index_name = index.display().to_string();
    let env = [("GIT_INDEX_FILE", index_name.as_str())];
    let head = verify(tree, "HEAD");
    let mut taken_in = Files::Kept;
    let mut staged = None;
    let files = if has_working_files(tree)? {
        git(
            tree,
            &["read-tree", head.as_deref().unwrap_or("--empty")],
            &env,
        )?;
        let listed = git_bytes(tree, &["ls-files", "--stage", "-z", "--", ":(top)"], &[]);
        let entries = listed.as_deref().map(entries_of).map_err(String::clone);
        let is_tracked = entries
            .as_ref()
            .is_ok_and(|entries| put_in_index(tree, entries, &env).is_ok());
        if !is_tracked {
            taken_in = Files::Missed;
        }
        let left_out: Vec<String> = unborn
            .iter()
            .map(|path| format!(":(top,exclude,literal){path}"))
            .collect();
        let mut add = vec!["add", "-A", "--ignore-errors", "--", ":(top)"];
        add.extend(left_out.iter().map(String::as_str));
        if git(tree, &add, &env).is_err() {
            taken_in = Files::Missed;
        }
        if is_sparse(tree) && !has_every_file_on_disk(tree, &env) {
            taken_in = Files::Missed;
        }
        let files = git(tree, &["write-tree"], &env)?;
        remove_index(index);
        match entries.and_then(|entries| staged_files(tree, index, &entries, head.as_deref())) {
            Ok(tree) => staged = tree,
            Err(_) => taken_in = Files::Missed,
        }
        files
    } else {
        let tip = commits.first().map_or("HEAD", String::as_str);
        format!("{tip}^{{tree}}")
    };
    let mut parents: Vec<String> = Vec::new();
    if has_history {
        parents.extend(head);
    }
    if let Some(staged) = staged {
        let message = format!("{message} (staged)");
        let commit = commit_tree_at(tree, &staged, &parents, &message, Some(SAME_DATE))?;
        parents.push(commit);
    }
    for commit in commits {
        let parent = if has_history {
            commit.clone()
        } else {
            let files = format!("{commit}^{{tree}}");
            commit_tree_at(tree, &files, &[], message, Some(SAME_DATE))?
        };
        if !parents.contains(&parent) {
            parents.push(parent);
        }
    }
    let commit = commit_tree(tree, &files, &parents, message)?;
    Ok((commit, taken_in))
}

fn remove_index(index: &Path) {
    let _ = fs::remove_file(index);
    let _ = fs::remove_file(index.with_extension("index.lock"));
}

fn entries_of(listed: &[u8]) -> Vec<&[u8]> {
    let entries = listed.split(|byte| *byte == 0);
    entries.filter(|entry| !entry.is_empty()).collect()
}

fn stage_of(entry: &[u8]) -> Option<usize> {
    let tab = entry.iter().position(|byte| *byte == b'\t')?;
    tab.checked_sub(1)
}

fn put_in_index(tree: &Path, entries: &[&[u8]], env: &[(&str, &str)]) -> Result<(), String> {
    let mut merged = Vec::new();
    for entry in entries {
        let start = merged.len();
        merged.extend_from_slice(entry);
        if let Some(stage) = stage_of(entry) {
            merged[start + stage] = b'0';
        }
        merged.push(0);
    }
    let put = ["update-index", "-z", "--replace", "--index-info"];
    git_fed(tree, &put, env, &merged).map(|_| ())
}

fn is_sparse(tree: &Path) -> bool {
    let sparse = ["config", "--type=bool", "--get", "core.sparseCheckout"];
    git(tree, &sparse, &[]).is_ok_and(|answer| answer == "true")
}

fn has_every_file_on_disk(tree: &Path, env: &[(&str, &str)]) -> bool {
    let compare = [
        "diff",
        "--quiet",
        "--no-ext-diff",
        "--ignore-submodules=all",
        "--diff-filter=d",
    ];
    git(tree, &compare, env).is_ok()
}

fn staged_files(
    tree: &Path,
    copy: &Path,
    entries: &[&[u8]],
    head: Option<&str>,
) -> Result<Option<String>, String> {
    let index = tree.join(git(tree, &["rev-parse", "--git-path", "index"], &[])?);
    if !index.exists() {
        return Ok(None);
    }
    fs::copy(&index, copy).map_err(|e| format!("cannot copy {}: {e}", index.display()))?;
    let copy = copy.display().to_string();
    let env = [("GIT_INDEX_FILE", copy.as_str())];
    let mut unmerged = entries.to_vec();
    unmerged.retain(|entry| stage_of(entry).is_some_and(|stage| entry[stage] != b'0'));
    if !unmerged.is_empty() {
        put_in_index(tree, &unmerged, &env)?;
    }
    let staged = git(tree, &["write-tree"], &env)?;
    let adds_nothing = head.is_some_and(|head| {
        let added_or_changed = ["diff-tree", "-r", "--diff-filter=d", "--quiet"];
        let to_head = [head, staged.as_str(), "--ignore-submodules=none"];
        git(tree, &[&added_or_changed[..], &to_head].concat(), &[]).is_ok()
    });
    Ok((!adds_nothing).then_some(staged))
}

fn commit_tree(
    repository: &Path,
    files: &str,
    parents: &[String],
    message: &str,
) -> Result<String, String> {
    commit_tree_at(repository, files, parents, message, None)
}

fn commit_tree_at(
    repository: &Path,
    files: &str,
    parents: &[String],
    message: &str,
    date: Option<&str>,
) -> Result<String, String> {
    let mut args = vec!["commit-tree", "--no-gpg-sign", files, "-m", message];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    let mut env = vec![
        ("GIT_AUTHOR_NAME", "Fleet"),
        ("GIT_AUTHOR_EMAIL", "fleet@localhost"),
        ("GIT_COMMITTER_NAME", "Fleet"),
        ("GIT_COMMITTER_EMAIL", "fleet@localhost"),
    ];
    if let Some(date) = date {
        env.extend([("GIT_AUTHOR_DATE", date), ("GIT_COMMITTER_DATE", date)]);
    }
    git(repository, &args, &env)
}

fn worktree(
    cfg: &Config,
    key: &str,
    remote: &str,
    local: bool,
    name: &str,
    branch: Option<&str>,
    base: Option<&str>,
) -> Result<Tree, String> {
    let checkout = if local { checkout(remote)? } else { None };
    let source = match &checkout {
        Some(dir) => dir.clone(),
        None => source_dir(cfg, remote),
    };
    let _lock = lock_repository(cfg, &source)?;
    let key_dir = cfg.root.join(key);
    fs::create_dir_all(&key_dir).map_err(|e| format!("cannot make {}: {e}", key_dir.display()))?;
    if checkout.is_some() {
        list_path(&cfg.root.join(CHECKOUTS), &source)?;
        fetch_upstream(&source, FETCH_DEADLINE);
    } else {
        fill_source(&source, remote)?;
    }
    list_path(&key_dir.join(KEY_SOURCES), &source)?;
    let _ = git(&source, &["worktree", "prune"], &[]);
    let path = key_dir.join(name);
    let path_s = path.display().to_string();
    let wanted = branch.unwrap_or(key);
    git(&source, &["check-ref-format", "--branch", wanted], &[])
        .map_err(|_| format!("{wanted:?} is not a branch name"))?;
    let local = format!("refs/heads/{wanted}");
    let remote_branch = format!("refs/remotes/origin/{wanted}");
    if branch.is_some() && has_ref(&source, &local) {
        if checked_out(&source, wanted)? {
            let free = free_branch(&source, wanted)?;
            git(
                &source,
                &["worktree", "add", "-q", "-b", &free, &path_s, &local],
                &[],
            )?;
        } else {
            git(&source, &["worktree", "add", "-q", &path_s, wanted], &[])?;
        }
    } else if branch.is_some() && has_ref(&source, &remote_branch) {
        git(
            &source,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                wanted,
                &path_s,
                &remote_branch,
            ],
            &[],
        )?;
    } else {
        let named = checkout.as_ref().map(|_| Path::new(remote));
        let start = resolve_base(&source, named, key, name, base)?;
        let new = if has_ref(&source, &local) {
            free_branch(&source, wanted)?
        } else {
            wanted.to_string()
        };
        git(
            &source,
            &["worktree", "add", "-q", "-b", &new, &path_s, &start],
            &[],
        )?;
    }
    Ok(Tree {
        name: name.to_string(),
        source: source.display().to_string(),
        path: path_s,
    })
}

fn fetch_upstream(checkout: &Path, deadline: std::time::Duration) {
    let secs = deadline.as_secs().max(1).to_string();
    let _ = git(
        checkout,
        &[
            "-c",
            "remote.origin.followRemoteHEAD=always",
            "fetch",
            "-q",
            "origin",
        ],
        &[
            ("GIT_HTTP_LOW_SPEED_LIMIT", "1"),
            ("GIT_HTTP_LOW_SPEED_TIME", &secs),
        ],
    );
}

fn resolve_base(
    source: &Path,
    named: Option<&Path>,
    key: &str,
    name: &str,
    base: Option<&str>,
) -> Result<String, String> {
    let is_checkout = named.is_some();
    let Some(base) = base else {
        let default = ["HEAD", "main", "master"]
            .iter()
            .find_map(|branch| verify(source, &format!("refs/remotes/origin/{branch}")));
        let default = default.or_else(|| named.and_then(|dir| verify(dir, "HEAD")));
        return default.ok_or_else(|| "the repository has no default branch".to_string());
    };
    let remote = format!("refs/remotes/origin/{base}");
    let local = format!("refs/heads/{base}");
    let tag = format!("refs/tags/{base}");
    let mut candidates = if is_checkout {
        vec![local, tag, remote]
    } else {
        vec![remote, tag, local]
    };
    if base.starts_with("origin/") {
        candidates.insert(0, format!("refs/remotes/{base}"));
    }
    candidates.push(base.to_string());
    for candidate in candidates {
        if let Some(commit) = verify(source, &candidate) {
            return Ok(commit);
        }
    }
    if base.starts_with("refs/") {
        let into = format!("refs/fleet/base/{key}/{name}");
        git(
            source,
            &["fetch", "-q", "origin", &format!("+{base}:{into}")],
            &[],
        )
        .map_err(|why| format!("cannot fetch {base}: {why}"))?;
        return verify(source, &into).ok_or_else(|| format!("{base} names no commit"));
    }
    Err(format!("{base} names no branch, tag or commit"))
}

fn verify(source: &Path, rev: &str) -> Option<String> {
    git(
        source,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
        &[],
    )
    .ok()
    .filter(|s| !s.is_empty())
}

fn has_ref(source: &Path, name: &str) -> bool {
    git(source, &["show-ref", "--verify", "--quiet", name], &[]).is_ok()
}

fn checked_out(source: &Path, branch: &str) -> Result<bool, String> {
    let listed = git(source, &["worktree", "list", "--porcelain"], &[])?;
    let line = format!("branch refs/heads/{branch}");
    Ok(listed.lines().any(|l| l == line))
}

fn free_branch(source: &Path, branch: &str) -> Result<String, String> {
    (2..1000)
        .map(|n| format!("{branch}-{n}"))
        .find(|b| !has_ref(source, &format!("refs/heads/{b}")))
        .ok_or_else(|| format!("no free branch name after {branch}"))
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn source_dir(cfg: &Config, remote: &str) -> PathBuf {
    cfg.root
        .join(".sources")
        .join(format!("{}.git", digest(remote)))
}

fn lock_file(cfg: &Config, repository: &Path) -> Result<fs::File, String> {
    let dir = cfg.root.join(".sources");
    fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let path = dir.join(format!(
        "{}.lock",
        digest(&repository.display().to_string())
    ));
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))
}

fn lock_repository(cfg: &Config, repository: &Path) -> Result<fs::File, String> {
    let file = lock_file(cfg, repository)?;
    file.lock()
        .map_err(|e| format!("cannot lock {}: {e}", repository.display()))?;
    Ok(file)
}

fn try_lock_repository(cfg: &Config, repository: &Path) -> Option<fs::File> {
    let file = lock_file(cfg, repository).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

fn fill_source(dir: &Path, remote: &str) -> Result<(), String> {
    let fresh = !dir.join("HEAD").is_file();
    let made = (|| {
        if fresh {
            fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
            git(dir, &["init", "-q", "--bare"], &[])?;
            git(dir, &["remote", "add", "origin", remote], &[])?;
        }
        git(dir, &["fetch", "-q", "--tags", "origin"], &[])
            .map_err(|why| format!("cannot fetch {remote}: {why}"))
    })();
    if let Err(why) = made {
        if fresh {
            let _ = remove_dir(dir);
        }
        return Err(why);
    }
    let _ = git(dir, &["remote", "set-head", "origin", "--auto"], &[]);
    Ok(())
}

fn prune(cfg: &Config) {
    let now = unix_now();
    let keep = cfg.preserve_days.saturating_mul(86_400);
    prune_set_aside(cfg, now, keep);
    let prune_preserved = |repository: &Path| {
        let preserved = git(
            repository,
            &[
                "for-each-ref",
                "--format=%(refname) %(committerdate:unix)",
                PRESERVED,
            ],
            &[],
        )
        .unwrap_or_default();
        for line in preserved.lines() {
            let Some((name, when)) = line.rsplit_once(' ') else {
                continue;
            };
            let when: u64 = when.parse().unwrap_or(now);
            if now.saturating_sub(when) >= keep {
                let _ = git(repository, &["update-ref", "-d", name], &[]);
            }
        }
    };
    for checkout in listed_paths(&cfg.root.join(CHECKOUTS)) {
        if !checkout.is_dir() {
            continue;
        }
        let Some(_lock) = try_lock_repository(cfg, &checkout) else {
            continue;
        };
        prune_preserved(&checkout);
    }
    for source in sources(cfg) {
        let Some(_lock) = try_lock_repository(cfg, &source) else {
            continue;
        };
        prune_preserved(&source);
        let Ok(listed) = git(&source, &["worktree", "list", "--porcelain"], &[]) else {
            continue;
        };
        let heads = git(
            &source,
            &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
            &[],
        )
        .unwrap_or_default();
        for branch in heads.lines() {
            if listed
                .lines()
                .any(|l| l == format!("branch refs/heads/{branch}"))
            {
                continue;
            }
            let held = git(
                &source,
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "--contains",
                    &format!("refs/heads/{branch}"),
                    "refs/remotes/origin",
                ],
                &[],
            )
            .unwrap_or_default();
            if !held.is_empty() {
                let _ = git(&source, &["branch", "-q", "-D", branch], &[]);
            }
        }
    }
}

fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    git_bytes(dir, args, env).map(|out| String::from_utf8_lossy(&out).trim().to_string())
}

fn git_bytes(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    git_fed(dir, args, env, &[])
}

fn git_fed(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    input: &[u8],
) -> Result<Vec<u8>, String> {
    let mut cmd = git_command(dir);
    if let Some(hooks) = hooks_of_the_checkout(dir) {
        cmd.arg("-c").arg(format!("core.hooksPath={hooks}"));
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    if reaches_remote(args) && !own_ssh_command(dir) {
        cmd.env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=10 -o ServerAliveCountMax=3",
        );
    }
    if std::env::var_os("GIT_HTTP_LOW_SPEED_TIME").is_none() {
        cmd.env("GIT_HTTP_LOW_SPEED_LIMIT", "1").env(
            "GIT_HTTP_LOW_SPEED_TIME",
            FETCH_DEADLINE.as_secs().to_string(),
        );
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.args(args);
    let out = if input.is_empty() {
        cmd.output()
    } else {
        output_fed(&mut cmd, input)
    };
    let out = out.map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "git {}: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn output_fed(cmd: &mut Command, input: &[u8]) -> std::io::Result<Output> {
    use std::io::Write;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let sent = child.stdin.take().map(|mut stdin| stdin.write_all(input));
    let out = child.wait_with_output()?;
    if out.status.success() {
        sent.transpose()?;
    }
    Ok(out)
}

fn git_command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for var in GIT_LOCATION_ENV {
        cmd.env_remove(var);
    }
    cmd.current_dir(dir).args(["-c", "core.fsmonitor=false"]);
    cmd
}

fn printed(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git_command(dir).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn hooks_of_the_checkout(dir: &Path) -> Option<String> {
    let configured = printed(dir, &["config", "--get", "--type=path", "core.hooksPath"])?;
    if Path::new(&configured).is_absolute() {
        return None;
    }
    let tracked = || {
        let listed = printed(dir, &["worktree", "list", "--porcelain"])?;
        let checkout = Path::new(listed.lines().next()?.strip_prefix("worktree ")?);
        printed(checkout, &["ls-files", "--", &configured])?;
        Some(checkout.join(&configured).display().to_string())
    };
    Some(tracked().unwrap_or_else(|| NO_HOOKS.to_string()))
}

fn reaches_remote(args: &[&str]) -> bool {
    args.iter()
        .any(|arg| matches!(*arg, "fetch" | "set-head" | "clone" | "ls-remote"))
}

fn own_ssh_command(dir: &Path) -> bool {
    if std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some() {
        return true;
    }
    printed(dir, &["config", "--get", "core.sshCommand"]).is_some()
}

fn check_key(key: &str) -> Result<(), String> {
    if key.is_empty()
        || key.len() > MAX_KEY
        || key.starts_with('.')
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return Err(format!(
            "key {key:?}: use 1 to {MAX_KEY} ASCII letters, digits, '.', '-' or '_', not starting with '.'"
        ));
    }
    Ok(())
}

enum Parsed {
    Ok(Request),
    Unsupported,
    Bad(String),
}

fn parse(url: &str) -> Parsed {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Parsed::Bad(format!("{url} is not an absolute URL"));
    };
    if !SCHEMES.contains(&scheme) {
        return Parsed::Unsupported;
    }
    let (rest, fragment) = match rest.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (rest, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((r, q)) => (r, Some(q)),
        None => (rest, None),
    };
    if scheme == "file" {
        if query.is_some() || fragment.is_some() {
            return Parsed::Bad(format!("{url}: a file:// URL takes no query or fragment"));
        }
        let path = PathBuf::from(local_path(&decode(rest)));
        if !path.is_absolute() {
            return Parsed::Bad(format!("{url} names no absolute path"));
        }
        if !path.is_dir() {
            return Parsed::Bad(format!("{url}: {} is not a directory", path.display()));
        }
        return Parsed::Ok(Request::Dir(path));
    }
    let transport = scheme.trim_start_matches("git+");
    let remote = if transport == "file" {
        // git clones a local path, a non-bare checkout included.
        local_path(&decode(rest))
    } else {
        format!("{transport}://{rest}")
    };
    let mut branch = None;
    if let Some(query) = query {
        for pair in query.split('&').filter(|p| !p.is_empty()) {
            match pair.split_once('=') {
                Some(("branch", value)) if !value.is_empty() => branch = Some(decode(value)),
                _ => return Parsed::Bad(format!("{url}: unknown query {pair:?}")),
            }
        }
    }
    Parsed::Ok(Request::Git {
        name: repo_name(rest),
        remote,
        branch,
        base: fragment.filter(|f| !f.is_empty()).map(decode),
        local: transport == "file",
    })
}

fn repo_name(path: &str) -> String {
    let last = path
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or_default();
    let last = decode(last);
    let last = last.strip_suffix(".git").unwrap_or(&last);
    let name: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let name = name.trim_start_matches('.');
    if name.is_empty() {
        "repo".into()
    } else {
        name.into()
    }
}

fn dedupe_names(requests: &mut [Request]) {
    let mut seen: Vec<String> = Vec::new();
    for request in requests.iter_mut() {
        if let Request::Git { name, .. } = request {
            let mut candidate = name.clone();
            let mut n = 2;
            while seen.contains(&candidate) {
                candidate = format!("{name}-{n}");
                n += 1;
            }
            seen.push(candidate.clone());
            *name = candidate;
        }
    }
}

fn local_path(path: &str) -> String {
    if cfg!(windows) {
        windows_path(path)
    } else {
        path.to_string()
    }
}

fn windows_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let drive =
        bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':';
    let path = if drive { &path[1..] } else { path };
    path.replace('/', "\\")
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = bytes.get(i + 1..i + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_names_an_address_without_its_password() {
        for (text, want) in [
            (
                "cannot fetch https://u:p@h/r.git: no",
                "cannot fetch https://h/r.git: no",
            ),
            ("fatal: 'https://token@h/r'", "fatal: 'https://h/r'"),
            ("fatal: 'https://token@h'", "fatal: 'https://h'"),
            ("https://u:p'q@h/r", "https://h/r"),
            ("ssh://git:p@h:22/r", "ssh://git@h:22/r"),
            ("ssh://git@h/r", "ssh://git@h/r"),
            (
                "https://h/a@b and http://u:p@q@i",
                "https://h/a@b and http://i",
            ),
            ("no address", "no address"),
        ] {
            assert_eq!(without_passwords(text), want);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fetch_keeps_the_checkouts_own_ssh_command() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).expect("mkdir");
        git(&repo, &["init", "-q"], &[]).expect("init");
        let marker = dir.path().join("used");
        let wrapper = dir.path().join("ssh-wrapper");
        fs::write(
            &wrapper,
            format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
        )
        .expect("wrapper");
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).expect("chmod");
        git(
            &repo,
            &["remote", "add", "origin", "ssh://example.invalid/repo.git"],
            &[],
        )
        .expect("origin");
        git(
            &repo,
            &[
                "config",
                "core.sshCommand",
                wrapper.to_str().expect("utf-8"),
            ],
            &[],
        )
        .expect("sshCommand");

        fetch_upstream(&repo, std::time::Duration::from_secs(1));

        assert!(marker.exists(), "the configured ssh command was not run");
    }

    #[test]
    fn a_fetch_from_an_origin_that_never_answers_gives_up() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let dir = tempfile::tempdir().expect("tempdir");
        git(dir.path(), &["init", "-q"], &[]).expect("init");
        let url = format!("http://127.0.0.1:{port}/repo.git");
        git(dir.path(), &["remote", "add", "origin", &url], &[]).expect("origin");

        let started = std::time::Instant::now();
        fetch_upstream(dir.path(), std::time::Duration::from_secs(1));

        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "gave up after {:?}",
            started.elapsed()
        );
        drop(silent);
    }

    #[test]
    fn a_windows_drive_path_is_read_from_its_url_spelling() {
        assert_eq!(windows_path("/C:/Users/me/app"), "C:\\Users\\me\\app");
        assert_eq!(windows_path("C:/x"), "C:\\x");
        assert_eq!(windows_path("/srv/app"), "\\srv\\app");
    }

    #[test]
    fn a_git_url_names_its_remote_branch_and_base() {
        let Parsed::Ok(r) = parse("git+ssh://git@host/org/repo.git?branch=feat-x#main") else {
            panic!("parsed");
        };
        assert_eq!(
            r,
            Request::Git {
                remote: "ssh://git@host/org/repo.git".into(),
                name: "repo".into(),
                branch: Some("feat-x".into()),
                base: Some("main".into()),
                local: false,
            }
        );
        assert!(matches!(parse("s3://bucket/x"), Parsed::Unsupported));
        assert!(matches!(parse("relative/path"), Parsed::Bad(_)));
        assert!(matches!(parse("git+https://h/r?depth=1"), Parsed::Bad(_)));
        assert_eq!(decode("a%20b%2"), "a b%2");
    }

    #[test]
    fn two_urls_of_one_name_get_their_own_directories() {
        let mut requests = vec![
            Request::Git {
                remote: "a".into(),
                name: "app".into(),
                branch: None,
                base: None,
                local: false,
            },
            Request::Git {
                remote: "b".into(),
                name: "app".into(),
                branch: None,
                base: None,
                local: false,
            },
        ];
        dedupe_names(&mut requests);
        assert!(matches!(&requests[1], Request::Git { name, .. } if name == "app-2"));
    }
    #[test]
    fn a_relative_common_dir_resolves_to_the_main_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("sub")).unwrap();
        let top = main_checkout(&repo, ".git").unwrap();
        let below = main_checkout(&repo.join("sub"), "../.git").unwrap();
        let canonical = repo.canonicalize().unwrap();
        assert_eq!(top.canonicalize().unwrap(), canonical);
        assert_eq!(top, below, "one checkout, one identity");
        let absolute =
            main_checkout(&repo.join("sub"), &repo.join(".git").display().to_string()).unwrap();
        assert_eq!(absolute, top, "an absolute answer names it the same way");
    }
    #[test]
    fn a_verbatim_path_reads_back_as_git_reads_it() {
        assert_eq!(
            plain(PathBuf::from(r"\\?\C:\Users\me\app")),
            PathBuf::from(r"C:\Users\me\app")
        );
        assert_eq!(
            plain(PathBuf::from(r"\\?\UNC\server\share\app")),
            PathBuf::from(r"\\server\share\app")
        );
        assert_eq!(plain(PathBuf::from("/srv/app")), PathBuf::from("/srv/app"));
    }
}
