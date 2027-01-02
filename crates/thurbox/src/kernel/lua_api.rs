pub const API: u32 = 6;

pub const META_PREFIX: &str = crate::session::PUBLISHED_META_PREFIX;

pub const META_VALUE_CHARS: usize = 256;

pub const META_KEY_CHARS: usize = 64;

pub const META_KEYS: usize = 32;

pub fn clean_meta_value(value: &str) -> String {
    value
        .chars()
        .filter(|c| !is_hidden(*c))
        .take(META_VALUE_CHARS)
        .collect()
}

const INVISIBLE_META_RANGES: &[(char, char)] = &[
    ('\u{00ad}', '\u{00ad}'),
    ('\u{061c}', '\u{061c}'),
    ('\u{180e}', '\u{180e}'),
    ('\u{200b}', '\u{200f}'),
    ('\u{202a}', '\u{202e}'),
    ('\u{2060}', '\u{2064}'),
    ('\u{2066}', '\u{2069}'),
    ('\u{feff}', '\u{feff}'),
    ('\u{fff9}', '\u{fffb}'),
    ('\u{e0001}', '\u{e0001}'),
    ('\u{e0020}', '\u{e007f}'),
    ('\u{115f}', '\u{1160}'),
    ('\u{3164}', '\u{3164}'),
    ('\u{ffa0}', '\u{ffa0}'),
    ('\u{1bca0}', '\u{1bca3}'),
    ('\u{1d173}', '\u{1d17a}'),
];

pub fn invisible_meta_key_chars() -> String {
    INVISIBLE_META_RANGES
        .iter()
        .flat_map(|&(start, end)| (start as u32..=end as u32).filter_map(char::from_u32))
        .collect()
}

fn is_hidden(c: char) -> bool {
    c.is_control()
        || INVISIBLE_META_RANGES
            .iter()
            .any(|&(start, end)| (start..=end).contains(&c))
}

pub fn is_published_meta_key(key: &str) -> bool {
    key.len() > META_PREFIX.len()
        && key.starts_with(META_PREFIX)
        && key.chars().count() <= META_KEY_CHARS
        && !key.chars().any(is_hidden)
}

pub struct Class {
    pub name: &'static str,
    pub doc: &'static [&'static str],
    pub exact: bool,
    pub fields: &'static [Field],
}

pub struct Field {
    pub name: &'static str,
    pub ty: Ty,
    pub optional: bool,
    pub doc: &'static str,
}

pub enum Ty {
    Leaf(&'static str),
    Record(&'static Class),
    List(&'static Class),
    Map(&'static Class),
    MapOfLists(&'static Class),
    OwnKeys(&'static Class),
    Roles,
}

pub struct Alias {
    pub name: &'static str,
    pub doc: &'static [&'static str],
    pub values: Option<&'static [&'static str]>,
}

pub enum Item {
    Alias(&'static Alias),
    Class(&'static Class),
}

const fn field(name: &'static str, ty: Ty) -> Field {
    Field {
        name,
        ty,
        optional: false,
        doc: "",
    }
}

const fn leaf(name: &'static str, ty: &'static str) -> Field {
    field(name, Ty::Leaf(ty))
}

impl Field {
    const fn opt(mut self) -> Self {
        self.optional = true;
        self
    }

    const fn doc(mut self, doc: &'static str) -> Self {
        self.doc = doc;
        self
    }
}

pub fn roles() -> Vec<&'static str> {
    let palette = crate::theme::ThemePreset::all()[0].palette();
    crate::kernel::theme::palette_roles(&palette)
        .into_keys()
        .collect()
}

pub static ROLE: Alias = Alias {
    name: "thurbox.Role",
    doc: &[],
    values: None,
};

pub static STATUS: Alias = Alias {
    name: "thurbox.Status",
    doc: &[
        "A session's derived status, as `SessionState::as_str` spells it.",
        "`lib/theme.lua` has a glyph and a role for `working`, `blocked`,",
        "`background`, `done`, `idle`, `unreachable`, `running`, `uncovered`,",
        "`unreported` and `failed`, and falls back to `idle` only for `stopped` —",
        "which is at rest by definition. `failed` is a launch that died before its",
        "agent reported anything (a failed agents.toml `setup`, or an early",
        "exit). `background` is a turn at rest whose sub-work is still running,",
        "so it is not finished. The three silences are drawn apart",
        "from `idle` on purpose: `running` is \"an agent holds the pane and said",
        "nothing\", `uncovered` is \"wired to report nothing\" and `unreported` is",
        "\"can report, has not yet\". None of them is the agent saying it is at",
        "rest.",
    ],
    values: Some(&[
        "working",
        "blocked",
        "background",
        "done",
        "idle",
        "unreachable",
        "stopped",
        "failed",
        "running",
        "uncovered",
        "unreported",
    ]),
};

pub static STATUS_SOURCE: Alias = Alias {
    name: "thurbox.StatusSource",
    doc: &[
        "Where a Fleet session's status came from: `hook` is the agent's own",
        "report, `screen` a screen rule Fleet read it with, and `none` neither,",
        "so the status is unknown.",
    ],
    values: Some(&["hook", "screen", "none"]),
};

pub static GIT_STATS: Class = Class {
    name: "thurbox.GitStats",
    doc: &[
        "Uncommitted work in a session's tree. Absent until it has been measured,",
        "which a mod must be able to tell apart from a clean tree.",
    ],
    exact: true,
    fields: &[
        leaf("files", "integer"),
        leaf("insertions", "integer"),
        leaf("deletions", "integer"),
        leaf("untracked", "integer"),
        leaf("dirty", "boolean"),
        leaf("ahead", "integer"),
        leaf("behind", "integer"),
        leaf("merged", "boolean")
            .opt()
            .doc("Absent when nobody could say."),
    ],
};

pub static SESSION: Class = Class {
    name: "thurbox.Session",
    doc: &[],
    exact: true,
    fields: &[
        leaf("id", "string")
            .doc("`<fleet>:<task>` for a Fleet session: two Fleets can each hold a Task of one name."),
        leaf("name", "string"),
        leaf("fleet", "string")
            .opt()
            .doc("The Fleet the session's Task belongs to, as `settings.toml` names it."),
        leaf("key", "string").opt().doc(
            "The address a driver gave the session (`session create --key`); opaque, and unchanged by a rename.",
        ),
        leaf("agent", "string").doc("What the row was created as."),
        leaf("reports_as", "string")
            .opt()
            .doc("What a driver declared this session runs (`session reports-as`)."),
        leaf("detected_agent", "string")
            .opt()
            .doc("The registered agent observed in the pane, when it is not `agent`."),
        leaf("status", "thurbox.Status"),
        leaf("status_source", "thurbox.StatusSource").opt().doc(
            "Where a Fleet session's status came from; absent for a status Fleet's agent state did not decide.",
        ),
        leaf("status_rule", "string")
            .opt()
            .doc("The screen rule, `<set>/<rule id>`, of a `screen` status."),
        leaf("status_since_ms", "integer")
            .opt()
            .doc("When Fleet first saw this status from this source, in ms since the epoch."),
        leaf("deleting_since_ms", "integer").opt().doc(
            "When Fleet marked this session for deletion, in ms since the epoch. Present only on a deletion that has run past the time a teardown takes: one that has not is not listed.",
        ),
        leaf("deleting_why", "string")
            .opt()
            .doc("Why Fleet has not finished that deletion: its `Released` condition."),
        leaf("state_why", "string").opt().doc(
            "Why a Fleet session is stopped, lost or gone, or stalled: `paused · idle`, `paused · on request`, `paused · resuming`, `stopped · outside Fleet`, `lost · window gone`, `lost · revive failed`, `lost · cannot resume`, `gone · session ended`, `stalled · <reason>`.",
        ),
        leaf("keep_alive", "boolean").doc(
            "Whether Fleet keeps the session from being paused when idle: its Task's `spec.keepAlive`. A person can still pause it.",
        ),
        leaf(
            "recovery",
            "\"restoring\"|\"waiting\"|\"at_rest\"|\"stuck\"|\"failed\"|\"needs_you\"|\"held\"|\"failing\"|\"harness_unknown\"|\"cannot_resume\"|\"ended\"",
        )
        .opt()
        .doc(
            "What Fleet does about a session whose agent's window is gone, as after a reboot: `restoring`, it brings it back by itself; `waiting`, it will once its manager runs and can read its Tasks; `at_rest`, the work is finished and a start, a view or a message brings the agent back; `stuck` and `failed`, the same, but its result has that outcome; `needs_you`, the same, but Fleet asks for attention; `held`, its Task is held; `failing`, the revives keep failing; `harness_unknown`, Fleet has no profile for its harness; `cannot_resume`, its agent cannot resume its conversation; `ended`, the session is gone for good. Absent for every other session.",
        ),
        leaf("backend", "string"),
        leaf("repo", "string").opt(),
        leaf("branch", "string").opt(),
        leaf("base_branch", "string")
            .opt()
            .doc("What a diff is taken against."),
        leaf("host", "string").opt(),
        leaf("place", "string").opt().doc(
            "The place the session's Task runs on, as its Fleet names it: `local` or `<runtime>/<place>`, the Task's own or its TaskConfig's. Nil until Fleet has resolved a Task that names none.",
        ),
        leaf("parent", "string").opt(),
        leaf("cwd", "string").opt(),
        leaf("worktrees", "integer"),
        leaf("repos", "string[]"),
        leaf("activity", "string")
            .opt()
            .doc("What the agent said about itself."),
        leaf("doing", "string")
            .opt()
            .doc("What a Fleet session's worker does now: the line it last gave `fleet signal doing`."),
        leaf("doing_since_ms", "integer")
            .opt()
            .doc("When Fleet first read that line, in ms since the epoch."),
        leaf("notification", "string").opt(),
        leaf("meta", "table<string, string>").opt().doc(
            "The session's `ui.*` meta keys, by full key (`meta[\"ui.note\"]`). Untrusted text anyone with the CLI can write: one line, control and invisible characters stripped, at most 256 characters, 32 keys. Absent when it has none.",
        ),
        leaf("display_order", "integer"),
        field("git", Ty::Record(&GIT_STATS)).opt(),
        leaf("attach_error", "string")
            .opt()
            .doc("Why this session's terminal is not live."),
        leaf("starting", "boolean").doc(
            "Whether the session is starting: a start this interface sent, or a resume Fleet runs, still waiting for the session's terminal to attach.",
        ),
        leaf("start_error", "string")
            .opt()
            .doc("Why the last start this interface sent did not bring the session's terminal back."),
    ],
};

pub static REPO: Class = Class {
    name: "thurbox.Repo",
    doc: &[],
    exact: true,
    fields: &[leaf("path", "string"), leaf("name", "string")],
};

pub static PRESENCE: Alias = Alias {
    name: "thurbox.Presence",
    doc: &[],
    values: Some(&["present", "missing", "unknown"]),
};

pub static AGENT: Class = Class {
    name: "thurbox.Agent",
    doc: &[],
    exact: true,
    fields: &[leaf("name", "string").doc("A harness Fleet has a profile for.")],
};

pub static HOST: Class = Class {
    name: "thurbox.Host",
    doc: &["A place a Fleet defines: where its sessions can run."],
    exact: true,
    fields: &[
        leaf("name", "string"),
        leaf("detail", "string"),
        leaf("backend", "string"),
        leaf("ready", "boolean")
            .opt()
            .doc("Whether the place's runtime can run a session now. Nil when it did not say."),
        leaf("why", "string")
            .opt()
            .doc("Why the place is not ready."),
        leaf("here", "boolean")
            .doc("Whether the place is the machine its Fleet runs on: a runtime's `local` place."),
    ],
};

pub static FLEET: Class = Class {
    name: "thurbox.Fleet",
    doc: &["A Fleet `settings.toml` lists: where sessions are managed."],
    exact: true,
    fields: &[
        leaf("name", "string"),
        leaf("transport", "string")
            .doc("How it is reached: `local Fleet`, `ssh <destination>` or `wsl <distro>`."),
        leaf("remote", "boolean")
            .doc("It runs on another machine: its places are read there, through it."),
        leaf(
            "state",
            "\"connecting\"|\"up\"|\"down\"|\"unreachable\"|\"unknown\"|\"incompatible\"",
        )
        .doc("`up` while its manager holds the lease, `down` when none does."),
        leaf("why", "string").opt().doc("Why it is not up."),
        leaf("home", "string")
            .opt()
            .doc("A remote Fleet's home directory on its machine, once it has said. Nil for a local Fleet."),
        field("agents", Ty::List(&AGENT))
            .opt()
            .doc("Nil until this Fleet has said which harnesses it has."),
        field("places", Ty::List(&HOST))
            .opt()
            .doc("Every place this Fleet defines, `local` first. Nil until it answers."),
    ],
};

pub static IN_FLIGHT: Class = Class {
    name: "thurbox.InFlight",
    doc: &["A command this interface accepted but has not finished."],
    exact: true,
    fields: &[
        leaf("id", "integer"),
        leaf("kind", "string"),
        leaf("session", "string"),
        leaf("phase", "string"),
        leaf("subject", "string")
            .opt()
            .doc("A `create`'s repository name, or a `bookmark` write's path as issued."),
        leaf("host", "string")
            .opt()
            .doc("The machine a creation will land on; nil for this one."),
        leaf("error", "string").opt(),
    ],
};

pub static SEARCH_HIT: Class = Class {
    name: "thurbox.SearchHit",
    doc: &["One line a content search found, in a session's agent pane or its shell."],
    exact: true,
    fields: &[
        leaf("session", "string"),
        leaf("shell", "boolean").doc("Found in the companion shell rather than the agent."),
        leaf("text", "string").doc("The line, trimmed and windowed around the match."),
        leaf("positions", "integer[]").doc(
            "1-based character indices of `text` that matched — what `lib.fuzzy.spans` lights.",
        ),
        leaf("back", "integer").doc("Rows between the line and the bottom of its terminal."),
        leaf("scroll", "integer")
            .doc("The scrollback offset that puts the line on screen; 0 when it already is."),
        leaf("row", "integer")
            .doc("The screen row, from the top, the line is on once scrolled to `scroll`."),
        leaf("exact", "boolean").doc(
            "Every term matched as a substring, phrase or regex — none only as a subsequence.",
        ),
        leaf("score", "integer").doc("Higher is better; hits arrive already ranked."),
    ],
};

pub static SEARCH_ANSWER: Class = Class {
    name: "thurbox.SearchAnswer",
    doc: &["A finished content search (`kernel::search::Answer`)."],
    exact: true,
    fields: &[
        leaf("query", "string").doc("The `store.want_content` it answers."),
        leaf("within", "string")
            .opt()
            .doc("The `store[\"want_content.sessions\"]` it was limited to, if any."),
        field("hits", Ty::List(&SEARCH_HIT)).doc("Best first, at most 200 (50 per session)."),
        leaf("total", "integer").doc("Matching lines found, before the cap."),
        leaf("sessions", "integer").doc("Sessions whose terminals were read."),
        leaf("lines", "integer").doc("Lines searched."),
        leaf("ms", "number").doc("Time the worker took."),
        leaf("error", "string")
            .opt()
            .doc("Why the query could not run — an invalid regex."),
    ],
};

pub static DIFF_FILE: Class = Class {
    name: "thurbox.DiffFile",
    doc: &[],
    exact: true,
    fields: &[
        leaf("path", "string"),
        leaf("added", "integer"),
        leaf("removed", "integer"),
        leaf("status", "string"),
        leaf("old_path", "string").opt(),
    ],
};

pub static DIFF: Class = Class {
    name: "thurbox.Diff",
    doc: &["A session's diff. Branch on `state`."],
    exact: true,
    fields: &[
        leaf("state", "\"pending\"|\"ready\"|\"failed\""),
        leaf("error", "string").opt(),
        leaf("truncated", "boolean").opt(),
        leaf("raw_bytes", "integer").opt(),
        leaf("untracked_omitted", "integer").opt(),
        field("files", Ty::List(&DIFF_FILE)).opt(),
        leaf("body", "string[]").opt(),
    ],
};

pub static LINK: Class = Class {
    name: "thurbox.Link",
    doc: &["A link found in a session's terminal, at the cell it starts on."],
    exact: true,
    fields: &[
        leaf("url", "string"),
        leaf("row", "integer"),
        leaf("col", "integer"),
    ],
};

pub static RUN: Class = Class {
    name: "thurbox.Run",
    doc: &[
        "An answer to a program this mod asked to run. Branch on `state`: a",
        "program that has not answered is not one that answered with nothing.",
    ],
    exact: true,
    fields: &[
        leaf("state", "\"pending\"|\"done\"|\"failed\""),
        leaf("error", "string").opt(),
        leaf("stdout", "string").opt(),
        leaf("stderr", "string").opt(),
        leaf("status", "integer").opt(),
        leaf("truncated", "boolean").opt(),
        leaf("timed_out", "boolean").opt(),
        leaf("ok", "boolean").opt(),
    ],
};

pub static FEATURES: Class = Class {
    name: "thurbox.Features",
    doc: &[],
    exact: true,
    fields: &[
        leaf("shell_pane", "boolean"),
        leaf("perf_hud", "boolean"),
        leaf("mouse", "boolean"),
        leaf("notifications", "boolean"),
        leaf("version_check", "boolean"),
        leaf("auto_update", "boolean"),
    ],
};

pub static SETTINGS: Class = Class {
    name: "thurbox.Settings",
    doc: &[
        "The settings in force. Read your own switch and decline to draw when it is",
        "off — the kernel gates only what it owns.",
    ],
    exact: true,
    fields: &[
        field("features", Ty::Record(&FEATURES)),
        leaf("two_panel_min_cols", "integer"),
        leaf("scrollback_lines", "integer"),
    ],
};

pub static BOOKMARK_ROW: Class = Class {
    name: "thurbox.BookmarkRow",
    doc: &[],
    exact: true,
    fields: &[
        leaf("path", "string"),
        leaf("name", "string"),
        leaf("parent", "string").opt(),
        leaf("label", "string").opt(),
        leaf("is_parent", "boolean"),
        leaf("offered", "boolean"),
        leaf("is_git", "boolean").opt(),
    ],
};

pub static BOOKMARKS: Class = Class {
    name: "thurbox.Bookmarks",
    doc: &["Remembered repositories, served only while `store.want_bookmarks` asks."],
    exact: true,
    fields: &[
        leaf("host", "string"),
        leaf("loading", "boolean"),
        field("rows", Ty::List(&BOOKMARK_ROW)),
    ],
};

pub static BROWSE_ENTRY: Class = Class {
    name: "thurbox.BrowseEntry",
    doc: &[],
    exact: true,
    fields: &[leaf("name", "string"), leaf("is_git", "boolean")],
};

pub static BROWSE: Class = Class {
    name: "thurbox.Browse",
    doc: &["A directory listing, served only while `store.want_browse` asks."],
    exact: true,
    fields: &[
        leaf("host", "string"),
        leaf("dir", "string"),
        leaf("home", "string").opt().doc(
            "The home `host`'s runtime named when its `~` was listed: a typed `~` there is this. Nil until it has been listed.",
        ),
        leaf("loading", "boolean"),
        leaf("error", "string").opt(),
        field("entries", Ty::List(&BROWSE_ENTRY)),
    ],
};

pub static REPO_BRANCHES: Class = Class {
    name: "thurbox.RepoBranches",
    doc: &[
        "A repository's branches on this machine, its `origin` fetched first, served only while `store.want_branches` names it.",
    ],
    exact: true,
    fields: &[
        leaf("repo", "string"),
        leaf("loading", "boolean"),
        leaf("is_git", "boolean").doc("False when the directory is no git repository."),
        leaf("error", "string")
            .opt()
            .doc("Why a git repository's branches could not be read; its worktree choices stay offered."),
        leaf("fetch_error", "string")
            .opt()
            .doc("Why fetching `origin` failed: the branches are the refs already there."),
        leaf("default", "string")
            .opt()
            .doc("The branch a new worktree starts from by default: the upstream's, `origin/<default>`, when there is an `origin`."),
        leaf("names", "string[]").doc("The local branches, then the `origin/*` ones."),
        field("worktrees", Ty::List(&EXISTING_WORKTREE))
            .doc("The worktrees the repository already has besides its own checkout."),
    ],
};

pub static EXISTING_WORKTREE: Class = Class {
    name: "thurbox.ExistingWorktree",
    doc: &["A worktree a repository already has, which a session can open as it is."],
    exact: true,
    fields: &[
        leaf("path", "string"),
        leaf("branch", "string")
            .opt()
            .doc("Its branch; absent when its HEAD is detached."),
    ],
};

pub static SYSTEM_METRICS: Class = Class {
    name: "thurbox.SystemMetrics",
    doc: &[],
    exact: true,
    fields: &[
        leaf("cpu_percent", "number"),
        leaf("memory_used", "integer"),
        leaf("memory_total", "integer"),
    ],
};

pub static AGENT_METRICS: Class = Class {
    name: "thurbox.AgentMetrics",
    doc: &[
        "What an agent reported about its own turn, from its statusline. Every field",
        "is absent rather than zero when the agent did not report it, so a panel",
        "renders the rows it has — `publish.rs`'s `agent_metrics_table` drops a nil.",
        "The counts arrive as Lua numbers rather than integers: they cross as `f64`.",
    ],
    exact: true,
    fields: &[
        leaf("model", "string").opt().doc("The display name."),
        leaf("model_id", "string").opt(),
        leaf("cli_version", "string").opt(),
        leaf("cost_usd", "number").opt(),
        leaf("duration_ms", "number").opt(),
        leaf("api_duration_ms", "number").opt(),
        leaf("lines_added", "number").opt(),
        leaf("lines_removed", "number").opt(),
        leaf("input_tokens", "number").opt(),
        leaf("output_tokens", "number").opt(),
        leaf("context_window", "number").opt(),
        leaf("context_used_percent", "number").opt(),
        leaf("current_input_tokens", "number").opt(),
        leaf("current_output_tokens", "number").opt(),
        leaf("cache_creation_tokens", "number").opt(),
        leaf("cache_read_tokens", "number").opt(),
    ],
};

pub static SESSION_METRICS: Class = Class {
    name: "thurbox.SessionMetrics",
    doc: &[],
    exact: false,
    fields: &[
        leaf("cpu_percent", "number").opt(),
        leaf("memory_bytes", "integer").opt(),
        field("agent", Ty::Record(&AGENT_METRICS)).opt(),
    ],
};

pub static METRICS: Class = Class {
    name: "thurbox.Metrics",
    doc: &[],
    exact: true,
    fields: &[
        field("system", Ty::Record(&SYSTEM_METRICS)),
        field("sessions", Ty::Map(&SESSION_METRICS)),
    ],
};

pub static PLATFORM: Class = Class {
    name: "thurbox.Platform",
    doc: &["The machine this is running on, from the values the binary was built for."],
    exact: true,
    fields: &[leaf("os", "string"), leaf("arch", "string")],
};

pub static KEYBOARD: Class = Class {
    name: "thurbox.Keyboard",
    doc: &[
        "Whether a key's release reaches a binding declared `release = true`:",
        "`unsupported` (no kitty keyboard protocol, not Windows — only presses",
        "arrive), `negotiated` (asked for and accepted, none seen yet) or `reported`",
        "(one has arrived this run).",
    ],
    exact: true,
    fields: &[leaf(
        "releases",
        "\"unsupported\"|\"negotiated\"|\"reported\"",
    )],
};

pub static HOVER: Class = Class {
    name: "thurbox.Hover",
    doc: &[
        "What the pointer is over, as whichever of the two the affordance was marked",
        "with. Empty when nothing is hovered.",
    ],
    exact: true,
    fields: &[leaf("id", "string").opt(), leaf("role", "string").opt()],
};

pub static THEME_CHOICE: Class = Class {
    name: "thurbox.ThemeChoice",
    doc: &[],
    exact: true,
    fields: &[
        leaf("name", "string"),
        leaf("display_name", "string"),
        leaf("light", "boolean"),
        leaf("custom", "boolean"),
    ],
};

pub static THEME_SNAPSHOT: Class = Class {
    name: "thurbox.ThemeSnapshot",
    doc: &[],
    exact: true,
    fields: &[
        leaf("name", "string"),
        field("roles", Ty::Roles),
        leaf("nerd_font", "boolean"),
        field("choices", Ty::List(&THEME_CHOICE)),
    ],
};

pub static REGISTRY_KEY: Class = Class {
    name: "thurbox.RegistryKey",
    doc: &[],
    exact: true,
    fields: &[
        leaf("mod", "string"),
        leaf("plugin", "string").doc("Deprecated: the same name as `mod`."),
        leaf("action", "string"),
        leaf("key", "string"),
        leaf("default_key", "string"),
        leaf("desc", "string"),
        leaf("scope", "\"global\"|\"plugin\""),
        leaf("rebound", "boolean"),
        leaf("group", "string"),
    ],
};

pub static REGISTRY_COMMAND: Class = Class {
    name: "thurbox.RegistryCommand",
    doc: &["A chord-less action a mod declares in `commands`, for the palette."],
    exact: true,
    fields: &[
        leaf("mod", "string"),
        leaf("plugin", "string").doc("Deprecated: the same name as `mod`."),
        leaf("action", "string"),
        leaf("desc", "string"),
    ],
};

pub static REGISTRY_ACTION: Class = Class {
    name: "thurbox.RegistryAction",
    doc: &["One action anything can run: the kernel's, a key's or a command's, as the palette lists them."],
    exact: true,
    fields: &[
        leaf("mod", "string").doc("The owner: a mod's name, or `kernel`."),
        leaf("action", "string"),
        leaf("desc", "string"),
        leaf("chords", "string[]").doc("Every chord bound to it, in the order help lists them; empty for a command."),
        leaf("scope", "string"),
        leaf("available", "boolean"),
        leaf("required", "string[]").doc("The arguments it cannot run without."),
    ],
};

pub static REGISTRY_SETTING: Class = Class {
    name: "thurbox.RegistrySetting",
    doc: &[],
    exact: true,
    fields: &[
        leaf("mod", "string"),
        leaf("plugin", "string").doc("Deprecated: the same name as `mod`."),
        leaf("id", "string"),
        leaf("desc", "string"),
        leaf("type", "string"),
        leaf("value", "boolean|number|string"),
        leaf("default", "boolean|number|string"),
        leaf("choices", "string[]")
            .opt()
            .doc("Present only when the setting declared them."),
    ],
};

pub static REGISTRY_SNAPSHOT: Class = Class {
    name: "thurbox.RegistrySnapshot",
    doc: &["What every mod declared, so help and settings render from it."],
    exact: true,
    fields: &[
        field("keys", Ty::List(&REGISTRY_KEY)),
        field("commands", Ty::List(&REGISTRY_COMMAND)),
        field("actions", Ty::List(&REGISTRY_ACTION)),
        field("settings", Ty::List(&REGISTRY_SETTING)),
        leaf("sections", "string[]").doc("The order help renders its sections in."),
    ],
};

pub static MOD_ROW: Class = Class {
    name: "thurbox.ModRow",
    doc: &["One of the interface's own files: where it came from, and whether it runs."],
    exact: true,
    fields: &[
        leaf("path", "string"),
        leaf("name", "string"),
        leaf("kind", "string"),
        leaf("slot", "string"),
        leaf("source", "string"),
        leaf("state", "string"),
        leaf("error", "string").opt(),
    ],
};

pub static CHROME: Class = Class {
    name: "thurbox.Chrome",
    doc: &["What the arrangement needs to know about the bands, and no more."],
    exact: true,
    fields: &[leaf("status_rows", "integer")],
};

pub static GRANTED: Class = Class {
    name: "thurbox.Granted",
    doc: &[
        "Capabilities THIS mod holds: the ones it declares. A loaded mod holds",
        "them all. Absent, like `thurbox.runs`, for a mod that declares no capability.",
    ],
    exact: true,
    fields: &[
        leaf("run", "boolean").opt(),
        leaf("program", "boolean").opt(),
        leaf("sessions", "boolean").opt().doc(
            "Verbs that drive an agent, clone a repository or lose something for good are applied (docs/thurbox/mods.md).",
        ),
        leaf("files", "boolean").opt().doc("`files` is present."),
    ],
};

pub static API_ROOT: Class = Class {
    name: "thurbox.Api",
    doc: &[
        "Everything readable. Rebuilt each publish; a group whose inputs did not move",
        "is handed back as the same table, which is what `lib/theme.lua` memoizes on.",
    ],
    exact: true,
    fields: &[
        leaf("api", "integer").doc(
            "The mod API contract number. It moves only when a field is removed or changes meaning; declare `requires_api` to need a newer one.",
        ),
        field("sessions", Ty::List(&SESSION)),
        field("repos", Ty::List(&REPO)),
        field("agents", Ty::List(&AGENT))
            .opt()
            .doc("Nil until Fleet has said which harnesses it has."),
        field("settings", Ty::Record(&SETTINGS)),
        field("bookmarks", Ty::Record(&BOOKMARKS)),
        field("browse", Ty::Record(&BROWSE)),
        field("repo_branches", Ty::Record(&REPO_BRANCHES)),
        field("hosts", Ty::List(&HOST)).opt().doc(
            "Every place the Fleet in force defines, `local` first (its `backend` is empty) when Fleet defines it. Nil until Fleet answers.",
        ),
        field("fleets", Ty::List(&FLEET)).doc(
            "Every Fleet `settings.toml` lists, by name, each with its own agents and places.",
        ),
        field("commands", Ty::List(&IN_FLIGHT)),
        field("diffs", Ty::Map(&DIFF)),
        field("links", Ty::MapOfLists(&LINK)).doc(
            "Keyed by SURFACE, not by session: a session's companion shell is `<id>#shell` and has links of its own.",
        ),
        field("search", Ty::Record(&SEARCH_ANSWER)).opt().doc(
            "The content search's answer, while `store.want_content` asks. Nil until one lands.",
        ),
        leaf("printing", "table<string, boolean>").doc(
            "Sessions whose pane is producing output right now, keyed by id. The evidence `running` animates on — see `ui.status`.",
        ),
        field("runs", Ty::OwnKeys(&RUN)).doc("Answers to THIS mod's runs."),
        field("granted", Ty::Record(&GRANTED)),
        field("metrics", Ty::Record(&METRICS)),
        field("platform", Ty::Record(&PLATFORM)),
        field("keyboard", Ty::Record(&KEYBOARD)),
        leaf("version", "string"),
        leaf("reloads", "integer"),
        leaf("can_open_links", "boolean"),
        leaf("taken_at_ms", "integer").doc("When these rows were read."),
        leaf("error", "string").opt(),
        leaf("focus", "string").doc("Which pane holds focus, by name."),
        leaf("selection", "string")
            .doc("The mouse text selection, empty when nothing is selected."),
        field("hover", Ty::Record(&HOVER)),
        field("mods", Ty::List(&MOD_ROW)),
        field("plugins", Ty::List(&MOD_ROW)).doc("Deprecated: the same list as `mods`."),
        leaf("ui_dir", "string"),
        field("chrome", Ty::Record(&CHROME)),
        field("theme", Ty::Record(&THEME_SNAPSHOT)),
        field("registry", Ty::Record(&REGISTRY_SNAPSHOT)),
    ],
};

pub static ITEMS: &[Item] = &[
    Item::Alias(&ROLE),
    Item::Alias(&STATUS),
    Item::Alias(&STATUS_SOURCE),
    Item::Class(&GIT_STATS),
    Item::Class(&SESSION),
    Item::Class(&REPO),
    Item::Alias(&PRESENCE),
    Item::Class(&AGENT),
    Item::Class(&HOST),
    Item::Class(&FLEET),
    Item::Class(&IN_FLIGHT),
    Item::Class(&SEARCH_HIT),
    Item::Class(&SEARCH_ANSWER),
    Item::Class(&DIFF_FILE),
    Item::Class(&DIFF),
    Item::Class(&LINK),
    Item::Class(&RUN),
    Item::Class(&FEATURES),
    Item::Class(&SETTINGS),
    Item::Class(&BOOKMARK_ROW),
    Item::Class(&BOOKMARKS),
    Item::Class(&BROWSE_ENTRY),
    Item::Class(&BROWSE),
    Item::Class(&EXISTING_WORKTREE),
    Item::Class(&REPO_BRANCHES),
    Item::Class(&SYSTEM_METRICS),
    Item::Class(&AGENT_METRICS),
    Item::Class(&SESSION_METRICS),
    Item::Class(&METRICS),
    Item::Class(&PLATFORM),
    Item::Class(&KEYBOARD),
    Item::Class(&HOVER),
    Item::Class(&THEME_CHOICE),
    Item::Class(&THEME_SNAPSHOT),
    Item::Class(&REGISTRY_KEY),
    Item::Class(&REGISTRY_COMMAND),
    Item::Class(&REGISTRY_ACTION),
    Item::Class(&REGISTRY_SETTING),
    Item::Class(&REGISTRY_SNAPSHOT),
    Item::Class(&MOD_ROW),
    Item::Class(&CHROME),
    Item::Class(&GRANTED),
    Item::Class(&API_ROOT),
];

pub const BEGIN: &str = "BEGIN GENERATED by src/kernel/lua_api.rs: edit there, then `just lua-api`";
pub const END: &str = "END GENERATED";

impl Ty {
    fn luals(&self) -> String {
        match self {
            Ty::Leaf(ty) => (*ty).to_string(),
            Ty::Record(class) => class.name.to_string(),
            Ty::List(class) => format!("{}[]", class.name),
            Ty::Map(class) | Ty::OwnKeys(class) => format!("table<string, {}>", class.name),
            Ty::MapOfLists(class) => format!("table<string, {}[]>", class.name),
            Ty::Roles => "table<thurbox.Role, thurbox.Color>".to_string(),
        }
    }
}

fn doc_lines(out: &mut String, doc: &[&str]) {
    for line in doc {
        out.push_str("--- ");
        out.push_str(line);
        out.push('\n');
    }
}

pub fn declarations() -> String {
    let mut out = String::new();
    for (index, item) in ITEMS.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match item {
            Item::Alias(alias) => {
                doc_lines(&mut out, alias.doc);
                out.push_str(&format!("---@alias {}\n", alias.name));
                let values = alias.values.map(<[_]>::to_vec).unwrap_or_else(roles);
                for value in values {
                    out.push_str(&format!("---| \"{value}\"\n"));
                }
            }
            Item::Class(class) => {
                doc_lines(&mut out, class.doc);
                let exact = if class.exact { "(exact) " } else { "" };
                out.push_str(&format!("---@class {exact}{}\n", class.name));
                for field in class.fields {
                    let optional = if field.optional { "?" } else { "" };
                    let doc = if field.doc.is_empty() {
                        String::new()
                    } else {
                        format!(" {}", field.doc)
                    };
                    out.push_str(&format!(
                        "---@field {}{optional} {}{doc}\n",
                        field.name,
                        field.ty.luals()
                    ));
                }
            }
        }
    }
    out.push_str("thurbox = {}\n");
    out
}

pub fn selene_paths() -> Vec<String> {
    let mut paths = Vec::new();
    walk_paths("thurbox", &API_ROOT, &mut paths, true);
    paths
}

fn probe_paths() -> Vec<String> {
    let mut paths = Vec::new();
    walk_paths("thurbox", &API_ROOT, &mut paths, false);
    paths
}

fn walk_paths(prefix: &str, class: &Class, out: &mut Vec<String>, wildcard: bool) {
    for field in class.fields {
        let path = format!("{prefix}.{}", field.name);
        match &field.ty {
            Ty::Record(inner) => walk_paths(&path, inner, out, wildcard),
            Ty::Roles => out.extend(roles().into_iter().map(|role| format!("{path}.{role}"))),
            Ty::OwnKeys(_) if wildcard => {
                let (one, two) = (format!("{path}.*"), format!("{path}.*.*"));
                out.extend([path, one, two]);
            }
            Ty::OwnKeys(inner) => {
                out.push(format!("{path}.cpu"));
                out.push(format!("{path}.cpu.{}", inner.fields[0].name));
            }
            Ty::Leaf(_) | Ty::List(_) | Ty::Map(_) | Ty::MapOfLists(_) => out.push(path),
        }
    }
}

pub fn selene_globals() -> String {
    let mut out = String::new();
    for path in selene_paths() {
        out.push_str(&format!("  {path}:\n    property: read-only\n"));
    }
    out
}

pub fn std_probe() -> String {
    let mut out = String::new();
    out.push_str(&format!("-- {BEGIN}\n"));
    out.push_str(
        "--\n\
         -- A pane that reads EVERY path `thurbox.yml` declares on `thurbox`, each as a\n\
         -- plain dotted path, and must lint CLEAN: a table declared as a bare property\n\
         -- rejects exactly the expression `docs/thurbox/mods.md` tells an author to write,\n\
         -- and nothing in `ui/` would notice (issue #1133). `typos/` holds the other\n\
         -- direction. It ends with the stdlib names no bundled pane happens to name.\n\
         return {\n  name = \"std_reads\",\n  render = function()\n    local read = {\n",
    );
    for path in probe_paths() {
        out.push_str(&format!("      tostring({path}),\n"));
    }
    out.push_str(
        "      _VERSION,\n\
         \x20     tostring(math.acos(0)),\n\
         \x20     tostring(math.asin(1)),\n\
         \x20     tostring(math.atan(1, 1)),\n\
         \x20     tostring(math.deg(1)),\n\
         \x20     tostring(math.rad(90)),\n\
         \x20   }\n\
         \x20   return { text = table.concat(read, \" \") }\n\
         \x20 end,\n\
         }\n",
    );
    out.push_str(&format!("-- {END}\n"));
    out
}

pub fn splice(text: &str, comment: &str, body: &str) -> Option<String> {
    let text = &text.replace("\r\n", "\n");
    let begin = format!("{comment}{BEGIN}\n");
    let end = format!("{comment}{END}\n");
    let start = text.find(&begin)? + begin.len();
    let stop = start + text[start..].find(&end)?;
    Some(format!("{}{body}{}", &text[..start], &text[stop..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_meta_value_is_one_capped_line() {
        assert_eq!(
            clean_meta_value("waiting\non CI\u{1b}[31m"),
            "waitingon CI[31m"
        );
        assert_eq!(
            clean_meta_value("ab\u{202e}c\u{200b}d\u{200d}e\u{2066}f\u{feff}g"),
            "abcdefg",
            "bidi overrides, zero-width characters, isolates and a BOM are stripped"
        );
        assert_eq!(
            clean_meta_value("a\u{061c}b\u{00ad}c\u{180e}d\u{fff9}e\u{e0001}f\u{e0041}g"),
            "abcdefg",
            "letter marks, soft hyphens, annotation and tag characters are stripped"
        );
        assert_eq!(
            clean_meta_value("a\u{3164}b\u{1bca0}c"),
            "abc",
            "characters that draw as nothing are stripped"
        );
        let long = "é".repeat(META_VALUE_CHARS + 10);
        assert_eq!(clean_meta_value(&long).chars().count(), META_VALUE_CHARS);
    }

    #[test]
    fn only_ui_keys_are_published() {
        assert!(is_published_meta_key("ui.note"));
        assert!(!is_published_meta_key("ui."));
        assert!(!is_published_meta_key("fm.lease"));
        assert!(!is_published_meta_key("thurbox.codex_conversation_id"));
        assert!(!is_published_meta_key("ui.\nnote"));
        assert!(
            !is_published_meta_key("ui.\u{202e}eton"),
            "a key is drawn too"
        );
        assert!(!is_published_meta_key(&format!(
            "ui.{}",
            "k".repeat(META_KEY_CHARS)
        )));
    }

    #[test]
    fn splice_replaces_only_the_region() {
        let text = format!("a\n-- {BEGIN}\nold\n-- {END}\nb\n");
        assert_eq!(
            splice(&text, "-- ", "new\n").unwrap(),
            format!("a\n-- {BEGIN}\nnew\n-- {END}\nb\n")
        );
        assert!(splice("no markers\n", "-- ", "x").is_none());
    }

    #[test]
    fn splice_finds_the_region_in_a_crlf_checkout() {
        // What a Windows checkout with `core.autocrlf` hands the drift test.
        let text = format!("a\r\n-- {BEGIN}\r\nold\r\n-- {END}\r\nb\r\n");
        assert_eq!(
            splice(&text, "-- ", "new\n").as_deref(),
            Some(format!("a\n-- {BEGIN}\nnew\n-- {END}\nb\n").as_str())
        );
    }
}
