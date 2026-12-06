use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use ratatui::backend::TestBackend;
use ratatui::Terminal;

use thurbox::cli::mods::{run, Action};
use thurbox::kernel::host::{KeyPress, LuaHost, Published, RenderContext};
use thurbox::kernel::layout::SlotMode;
use thurbox::kernel::paint::{render, PlaceholderSurfaces};
use thurbox::kernel::registry::Registry;
use thurbox::kernel::snapshot::{SessionRow, Snapshot, StatusSource};
use thurbox::kernel::theme::Themes;
use thurbox::session::SessionState;

const CARDS: &str = "status-cards";

fn example() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/panes/status-cards")
}

fn interface(dir: &Path) -> PathBuf {
    let ui = dir.join("ui");
    std::fs::create_dir_all(&ui).expect("mkdir");
    std::env::set_var("THURBOX_UI_DIR", &ui);
    thurbox::kernel::bundled::materialize(&ui);
    ui
}

fn files_under(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("read_dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path.strip_prefix(root).expect("under root").to_path_buf();
                files.insert(relative, std::fs::read(&path).expect("read"));
            }
        }
    }
    files
}

fn registry(host: &LuaHost) -> Registry {
    let mut registry = Registry::default();
    let (mut bindings, settings) = host.declarations();
    bindings.extend(thurbox::kernel::modals::bindings());
    registry.declare(bindings, settings);
    registry
}

fn publish(host: &LuaHost, snapshot: &Snapshot) {
    let mut themes = Themes::load(None);
    themes.preview("default").expect("the default preset");
    let diffs = thurbox::kernel::diff::DiffStore::new();
    let repos = thurbox::kernel::repos::RepoStore::new();
    host.publish(&Published {
        epoch: thurbox::kernel::host::Epoch::always_fresh(),
        snapshot,
        attach_errors: &HashMap::new(),
        starts: &Default::default(),
        inflight: &[],
        themes: &themes,
        registry: &registry(host),
        diffs: &diffs,
        links: &Default::default(),
        search: None,
        meta: &HashMap::new(),
        metrics: &Default::default(),
        status_rows: 0,
        can_open: true,
        inventory: &[],
        ui_dir: "ui",
        settings: &Default::default(),
        repos: &repos,
        wants: &Default::default(),
        focus: None,
        selection: None,
        hovered: None,
        printing: &Default::default(),
    })
    .expect("publish");
}

const TAKEN_AT_MS: i64 = 1_700_000_000_000;

fn row(name: &str, repo: &str, status: &str, minutes_in_state: i64) -> SessionRow {
    SessionRow {
        id: format!("{name}-0000-0000-0000-000000000000"),
        name: name.to_string(),
        agent: "claude".to_string(),
        status: SessionState::from_hook_state(status).expect("a hook state"),
        cwd: Some(PathBuf::from(format!("/src/{repo}"))),
        repo: Some(repo.to_string()),
        repos: vec![repo.to_string()],
        branch: Some(format!("feat/{name}")),
        base_branch: None,
        backend: "local:tmux".to_string(),
        backend_id: Some("%1".to_string()),
        agent_session_id: None,
        remote_host: None,
        place: None,
        parent_id: None,
        display_order: None,
        worktree_count: 1,
        git: None,
        stopped: false,
        hook_state: None,
        key: None,
        reports_as: None,
        detected_agent: None,
        shell_backend_id: None,
        member_dirs: Vec::new(),
        meta: Default::default(),
        deleting: None,
        state_why: None,
        keep_alive: false,
        status_source: Some(StatusSource {
            source: "hook".to_string(),
            rule: None,
            since_ms: Some(TAKEN_AT_MS - minutes_in_state * 60_000),
        }),
    }
}

fn snapshot(rows: Vec<SessionRow>) -> Snapshot {
    Snapshot {
        sessions: rows,
        taken_at_ms: TAKEN_AT_MS,
        ..Snapshot::default()
    }
}

fn fleet() -> Vec<SessionRow> {
    vec![
        row("rate-limit", "api-server", "working", 12),
        row("auth-refactor", "api-server", "idle", 4),
        row("flaky-e2e", "web-app", "done", 1),
        row("docs-sweep", "thurbox", "idle", 120),
    ]
}

fn paint(host: &LuaHost, width: u16, height: u16) -> Vec<String> {
    let index = host.index_of(CARDS).expect("the cards are loaded");
    let node = host
        .render(
            index,
            RenderContext {
                width,
                height,
                focused: true,
                elapsed: 1.0,
                frame: 1,
            },
        )
        .expect("the cards render")
        .node;
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|frame| render(frame, frame.area(), &node, &PlaceholderSurfaces))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

fn press(host: &LuaHost, ch: char) {
    let key = KeyPress {
        name: ch.to_string(),
        ch: Some(ch),
        ..KeyPress::default()
    };
    let registry = registry(host);
    let binding = registry
        .resolve(&key, Some(CARDS))
        .unwrap_or_else(|| panic!("{ch} is bound while the cards hold focus"));
    let owner = host.index_of(&binding.owner).expect("owner");
    assert!(host.on_action(owner, &binding.action).expect("action"));
}

#[track_caller]
fn assert_frame(actual: &[String], expected: &[&str]) {
    if actual
        .iter()
        .map(String::as_str)
        .eq(expected.iter().copied())
    {
        return;
    }
    let literal = actual
        .iter()
        .map(|line| format!("    {line:?},"))
        .collect::<Vec<_>>()
        .join("\n");
    panic!("frame differs from the expected literal.\nactual, as a literal:\n[\n{literal}\n]");
}

#[test]
fn installed_cards_take_the_session_column_and_remove_gives_back_the_shipped_interface() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let shipped = files_under(&ui);

    let installed = run(Action::Install {
        src: example().display().to_string(),
        as_file: None,
        pin: None,
    })
    .expect("install runs");
    assert!(installed.failure.is_none(), "{:?}", installed.json);

    let checked = run(Action::Check).expect("check runs");
    assert!(checked.failure.is_none(), "{:?}", checked.json);
    assert!(
        checked.json["loaded"].to_string().contains(CARDS),
        "{:?}",
        checked.json
    );
    let warnings = checked.json["warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ours: Vec<_> = warnings
        .iter()
        .filter(|warning| warning.to_string().contains("05_status-cards.lua"))
        .filter(|warning| warning["handler"] != "on_click")
        .collect();
    assert!(ours.is_empty(), "the cards draw a warning: {ours:?}");

    let host = LuaHost::new(&ui);
    assert!(host.error.is_none(), "{:?}", host.error);
    assert_eq!(host.slot_mode("sessions"), SlotMode::Switch);
    assert_eq!(host.switch_default("sessions"), host.index_of(CARDS));
    assert!(host.index_of("sessions").is_some(), "the tree stays loaded");

    publish(&host, &snapshot(fleet()));
    assert_frame(
        &paint(&host, 34, 22),
        &[
            "┏ ▸ Sessions ━━━━━━━━━━━━━ cards ┓",
            "┃ WORKING · 1 ────────────────── ┃",
            "┃▌ ⠇ rate-limit              12m ┃",
            "┃▌   api-server · feat/rate-lim… ┃",
            "┃▌   working                     ┃",
            "┃                                ┃",
            "┃ READY FOR REVIEW · 1 ───────── ┃",
            "┃  ● flaky-e2e                1m ┃",
            "┃    web-app · feat/flaky-e2e    ┃",
            "┃    done                        ┃",
            "┃                                ┃",
            "┃ IDLE · 2 ───────────────────── ┃",
            "┃  ○ auth-refactor            4m ┃",
            "┃    api-server · feat/auth-ref… ┃",
            "┃    idle                        ┃",
            "┃                                ┃",
            "┃  ○ docs-sweep               2h ┃",
            "┃    thurbox · feat/docs-sweep   ┃",
            "┃    idle                        ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛",
        ],
    );

    press(&host, 'v');
    assert_frame(
        &paint(&host, 34, 22),
        &[
            "┏ ▸ Sessions ━━━━━━━━━━━ compact ┓",
            "┃ WORKING · 1 ────────────────── ┃",
            "┃▌ ⠇ rate-limit              12m ┃",
            "┃                                ┃",
            "┃ READY FOR REVIEW · 1 ───────── ┃",
            "┃  ● flaky-e2e                1m ┃",
            "┃                                ┃",
            "┃ IDLE · 2 ───────────────────── ┃",
            "┃  ○ auth-refactor            4m ┃",
            "┃  ○ docs-sweep               2h ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┃                                ┃",
            "┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛",
        ],
    );
    press(&host, 'v');
    press(&host, 'j');
    press(&host, 'j');

    let mut moved = fleet();
    moved[1] = row("auth-refactor", "api-server", "blocked", 0);
    publish(&host, &snapshot(moved));
    assert_frame(
        &paint(&host, 34, 22),
        &[
            "┏ ▸ Sessions ━━━━━━━━━━━━━ cards ┓",
            "┃ NEEDS YOU · 1 ──────────────── ┃",
            "┃▌ ◆ auth-refactor            0s ┃",
            "┃▌   api-server · feat/auth-ref… ┃",
            "┃▌   blocked                     ┃",
            "┃                                ┃",
            "┃ WORKING · 1 ────────────────── ┃",
            "┃  ⠇ rate-limit              12m ┃",
            "┃    api-server · feat/rate-lim… ┃",
            "┃    working                     ┃",
            "┃                                ┃",
            "┃ READY FOR REVIEW · 1 ───────── ┃",
            "┃  ● flaky-e2e                1m ┃",
            "┃    web-app · feat/flaky-e2e    ┃",
            "┃    done                        ┃",
            "┃                                ┃",
            "┃ IDLE · 1 ───────────────────── ┃",
            "┃  ○ docs-sweep               2h ┃",
            "┃    thurbox · feat/docs-sweep   ┃",
            "┃    idle                        ┃",
            "┃                                ┃",
            "┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛",
        ],
    );

    let removed = run(Action::Remove {
        name: CARDS.to_string(),
    })
    .expect("remove runs");
    assert!(removed.failure.is_none(), "{:?}", removed.json);
    let after: BTreeMap<_, _> = files_under(&ui)
        .into_iter()
        .filter(|(path, _)| !path.starts_with("mods.toml") && !path.starts_with("mods.lock"))
        .collect();
    assert_eq!(
        after.keys().collect::<Vec<_>>(),
        shipped.keys().collect::<Vec<_>>(),
        "remove leaves exactly the shipped files"
    );
    assert_eq!(after, shipped);
}

#[test]
fn the_shipped_interface_keeps_the_tree_alone_in_the_session_column() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    assert!(host.error.is_none(), "{:?}", host.error);
    assert_eq!(host.slot_mode("sessions"), SlotMode::Stack);
    assert_eq!(
        host.in_slot("sessions"),
        [host.index_of("sessions").expect("tree")]
    );
    assert!(host.index_of(CARDS).is_none());
}
