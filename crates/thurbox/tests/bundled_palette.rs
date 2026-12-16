use std::path::{Path, PathBuf};

use ratatui::backend::TestBackend;
use ratatui::Terminal;

use thurbox::cli::mods::{run, Action};
use thurbox::kernel::command::Command;
use thurbox::kernel::host::{KeyPress, LuaHost, Published, RenderContext};
use thurbox::kernel::paint::{render, PlaceholderSurfaces};
use thurbox::kernel::registry::Registry;
use thurbox::kernel::snapshot::{SessionRow, Snapshot};
use thurbox::kernel::theme::Themes;
use thurbox::session::SessionState;

const PALETTE: &str = "palette";
const OPEN_CHORD: &str = "ctrl+p";

fn interface(home: &Path) -> PathBuf {
    let ui = home.join("ui");
    std::fs::create_dir_all(&ui).expect("mkdir");
    std::env::set_var("THURBOX_UI_DIR", &ui);
    std::env::set_var("THURBOX_CONFIG_DIR", home.join("config"));
    thurbox::kernel::bundled::materialize(&ui);
    ui
}

fn row(name: &str, repo: &str, status: &str) -> SessionRow {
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
        doing: None,
        keep_alive: false,
        recovery: None,
        status_source: None,
    }
}

fn paused(name: &str, repo: &str) -> SessionRow {
    SessionRow {
        status: SessionState::Stopped,
        stopped: true,
        state_why: Some("stopped · outside Fleet".to_string()),
        ..row(name, repo, "idle")
    }
}

fn session_id(name: &str) -> String {
    row(name, "any", "idle").id
}

fn sessions() -> Snapshot {
    Snapshot {
        sessions: vec![
            row("rate-limit", "api", "working"),
            row("auth-refactor", "api", "blocked"),
            row("docs-sweep", "website", "idle"),
            paused("old-spike", "website"),
        ],
        taken_at_ms: 1_700_000_000_000,
        ..Snapshot::default()
    }
}

fn registry(host: &LuaHost) -> Registry {
    let mut registry = Registry::default();
    thurbox::kernel::declare_interface(&mut registry, host);
    registry
}

fn publish(host: &LuaHost, snapshot: &Snapshot) {
    publish_themed(host, snapshot, None);
}

fn publish_themed(host: &LuaHost, snapshot: &Snapshot, theme: Option<&str>) {
    publish_with(host, snapshot, theme, None, None);
}

fn publish_with(
    host: &LuaHost,
    snapshot: &Snapshot,
    theme: Option<&str>,
    hovered: Option<&thurbox::kernel::node::Identity>,
    search: Option<&thurbox::kernel::search::Answer>,
) {
    publish_reporting(host, snapshot, theme, hovered, search, &Default::default());
}

fn publish_reporting(
    host: &LuaHost,
    snapshot: &Snapshot,
    theme: Option<&str>,
    hovered: Option<&thurbox::kernel::node::Identity>,
    search: Option<&thurbox::kernel::search::Answer>,
    meta: &std::collections::HashMap<String, thurbox::kernel::terminal::AgentMeta>,
) {
    let themes = Themes::load(theme);
    let diffs = thurbox::kernel::diff::DiffStore::new();
    let repos = thurbox::kernel::repos::RepoStore::new();
    host.publish(&Published {
        epoch: thurbox::kernel::host::Epoch::always_fresh(),
        snapshot,
        attach_errors: &Default::default(),
        starts: &Default::default(),
        inflight: &[],
        themes: &themes,
        registry: &registry(host),
        diffs: &diffs,
        links: &Default::default(),
        search,
        meta,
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
        hovered,
        printing: &Default::default(),
    })
    .expect("publish");
}

fn chord(text: &str) -> KeyPress {
    let mut key = KeyPress::default();
    for part in text.split('+') {
        match part {
            "ctrl" => key.ctrl = true,
            "alt" => key.alt = true,
            "shift" => key.shift = true,
            name => {
                key.name = name.to_string();
                let mut chars = name.chars();
                key.ch = match (chars.next(), chars.next()) {
                    (Some(c), None) => Some(c),
                    _ => None,
                };
            }
        }
    }
    key
}

fn palette_index(host: &LuaHost) -> usize {
    host.index_of(PALETTE).expect("the palette loaded")
}

fn open(host: &LuaHost) {
    let binding = registry(host)
        .resolve(&chord(OPEN_CHORD), None)
        .cloned()
        .unwrap_or_else(|| panic!("{OPEN_CHORD} reaches nothing"));
    assert_eq!(
        (binding.owner.as_str(), binding.action.as_str()),
        ("kernel", "palette.open"),
        "{OPEN_CHORD} is the kernel's palette chord"
    );
    assert_eq!(
        host.palette_provider(),
        Some(palette_index(host)),
        "the kernel routes {OPEN_CHORD} to the bundled palette"
    );
    assert!(host
        .on_action(palette_index(host), &binding.action)
        .expect("action"));
}

fn press_while_open(host: &LuaHost, text: &str) {
    let index = palette_index(host);
    let key = chord(text);
    if let Some(binding) = registry(host).resolve(&key, Some(PALETTE)).cloned() {
        if host.on_action(index, &binding.action).expect("action") {
            return;
        }
    }
    host.on_key(index, &key).expect("key");
}

fn type_text(host: &LuaHost, text: &str) {
    for c in text.chars() {
        press_while_open(host, &c.to_string());
    }
}

fn frame(host: &LuaHost) -> String {
    frame_at(host, 110, 30)
}

fn frame_at(host: &LuaHost, width: u16, height: u16) -> String {
    let rendered = host
        .render(
            palette_index(host),
            RenderContext {
                width,
                height,
                focused: false,
                elapsed: 1.0,
                frame: 1,
            },
        )
        .expect("the palette renders");
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|f| render(f, f.area(), &rendered.node, &PlaceholderSurfaces))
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
        .collect::<Vec<_>>()
        .join("\n")
}

fn themes_asked(host: &LuaHost) -> Vec<(String, bool)> {
    host.drain_commands()
        .into_iter()
        .filter_map(|command| match command {
            Command::Theme { name, preview } => Some((name, preview)),
            _ => None,
        })
        .collect()
}

fn previewed(name: &str) -> (String, bool) {
    (name.to_string(), true)
}

#[test]
fn the_palette_opens_on_recent_items_and_acts_on_a_session_without_opening_it() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    assert!(host.error.is_none(), "{:?}", host.error);
    publish(&host, &sessions());

    assert!(
        !frame(&host).contains("RECENT"),
        "the palette draws before it is asked"
    );

    open(&host);
    let float = host
        .render(
            palette_index(&host),
            RenderContext {
                width: 110,
                height: 30,
                focused: false,
                elapsed: 1.0,
                frame: 1,
            },
        )
        .expect("the palette renders")
        .float
        .expect("the open palette floats");
    assert!(
        float.dim && float.shadow,
        "the palette dims the screen and casts a shadow: {float:?}"
    );
    let recent = frame(&host);
    assert!(recent.contains("❯ Jump, run or switch"), "{recent}");
    assert!(recent.contains("RECENT"), "{recent}");
    assert!(recent.contains("auth-refactor"), "{recent}");
    assert!(recent.contains("needs you"), "{recent}");
    assert!(recent.contains("SUGGESTED"), "{recent}");

    type_text(&host, "auth");
    let found = frame(&host);
    assert!(found.contains("SESSIONS"), "{found}");
    assert!(found.contains("auth-refactor"), "{found}");
    assert!(!found.contains("docs-sweep"), "{found}");
    assert!(found.contains("feat/auth-refactor"), "the preview: {found}");
    assert_eq!(
        host.shared_string("want_content").as_deref(),
        Some("auth"),
        "a query of three characters asks the content search"
    );

    press_while_open(&host, "tab");
    let acts = frame(&host);
    assert!(acts.contains("Act on auth-refactor"), "{acts}");
    for label in ["Rename", "Pause", "Delete"] {
        assert!(acts.contains(label), "{label} missing: {acts}");
    }
    assert!(
        !acts.contains("Start"),
        "a running session offers Start: {acts}"
    );

    host.drain_commands();
    press_while_open(&host, "down");
    press_while_open(&host, "enter");
    let issued = host.drain_commands();
    assert!(
        issued.iter().any(|command| matches!(
            command,
            Command::ActionTarget { action, argument, value, .. }
                if action == "sessions.rename"
                    && argument == "session_id"
                    && *value == session_id("auth-refactor")
        )),
        "rename is not addressed to auth-refactor: {issued:?}"
    );
    assert_eq!(
        host.shared_string("want_content"),
        None,
        "closing puts the content search request back"
    );
    assert!(!frame(&host).contains("RECENT"), "running an act closes");

    open(&host);
    type_text(&host, "old-spike");
    press_while_open(&host, "tab");
    let stopped = frame(&host);
    assert!(stopped.contains("Start"), "{stopped}");
    assert!(!stopped.contains("Pause"), "{stopped}");

    press_while_open(&host, "esc");
    press_while_open(&host, "esc");
    assert!(!frame(&host).contains("RECENT"), "esc closes the palette");
}

#[test]
fn the_preview_shows_the_workers_own_line_before_its_terminal_title() {
    let home = tempfile::tempdir().expect("tempdir");
    let host = LuaHost::new(interface(home.path()));
    let mut snapshot = sessions();
    let mut meta = std::collections::HashMap::new();
    for name in ["auth-refactor", "docs-sweep"] {
        meta.insert(
            session_id(name),
            thurbox::kernel::terminal::AgentMeta {
                activity: Some(format!("title of {name}")),
                ..Default::default()
            },
        );
    }
    snapshot.sessions[1].doing = Some(thurbox::kernel::snapshot::Doing {
        text: "Writing the failing test".to_string(),
        since_ms: None,
    });
    publish_reporting(&host, &snapshot, None, None, None, &meta);
    open(&host);

    type_text(&host, "auth");
    let said = frame(&host);
    assert!(said.contains("Writing the failing test"), "{said}");
    assert!(!said.contains("title of auth-refactor"), "{said}");

    for _ in "auth".chars() {
        press_while_open(&host, "backspace");
    }
    type_text(&host, "docs");
    let silent = frame(&host);
    assert!(silent.contains("title of docs-sweep"), "{silent}");
}

#[test]
fn a_session_fleet_restores_is_offered_as_restoring_not_failed() {
    let home = tempfile::tempdir().expect("home");
    let host = LuaHost::new(interface(home.path()));
    let mut lost = row("docs-site", "webapp", "idle");
    lost.status = SessionState::Failed;
    lost.state_why = Some("lost · window gone".to_string());
    lost.recovery = Some(thurbox::kernel::snapshot::Recovery::Restoring);
    publish(
        &host,
        &Snapshot {
            sessions: vec![lost],
            ..Snapshot::default()
        },
    );
    open(&host);
    type_text(&host, "docs");
    let frame = frame(&host);
    assert!(frame.contains("restoring…"), "{frame}");
    for alarm in ["✗", "failed", "lost"] {
        assert!(!frame.contains(alarm), "{alarm}: {frame}");
    }
}

#[test]
fn a_hash_previews_themes_without_saving_and_only_enter_keeps_one() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());
    host.drain_commands();

    open(&host);
    type_text(&host, "#");
    assert_eq!(
        themes_asked(&host),
        vec![],
        "a bare # opens on the current theme and changes nothing"
    );

    type_text(&host, "tokyo");
    let listed = frame(&host);
    assert!(listed.contains("Tokyo Night"), "{listed}");
    assert!(listed.contains("scope: themes"), "{listed}");
    assert_eq!(themes_asked(&host).last(), Some(&previewed("tokyo-night")));

    press_while_open(&host, "down");
    assert_eq!(themes_asked(&host), vec![previewed("tokyo-night-day")]);

    press_while_open(&host, "esc");
    assert_eq!(themes_asked(&host), vec![previewed("default")]);

    open(&host);
    type_text(&host, "#tokyo");
    host.drain_commands();
    press_while_open(&host, "enter");
    assert_eq!(
        themes_asked(&host),
        vec![("tokyo-night".to_string(), false)],
        "enter keeps the theme, and is the one command that saves it"
    );
}

#[test]
fn enter_keeps_the_previewed_theme_after_the_preview_becomes_current() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());
    open(&host);
    type_text(&host, "#");
    press_while_open(&host, "down");
    let (second, _) = themes_asked(&host)
        .pop()
        .expect("down previews the next theme");

    publish_themed(&host, &sessions(), Some(&second));
    press_while_open(&host, "enter");
    assert_eq!(
        themes_asked(&host),
        vec![(second, false)],
        "the row under the cursor stays the theme it previewed"
    );
}

#[test]
fn local_sorts_first_among_hosts_whatever_their_names() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    let places = [
        "mike", "alpha", "zulu", "bravo", "yankee", "charlie", "xray",
    ];
    let mut snapshot = Snapshot {
        sessions: places
            .iter()
            .map(|place| {
                let mut session = row(&format!("on-{place}"), "api", "idle");
                session.place = Some(format!("{place}/box"));
                session
            })
            .collect(),
        ..sessions()
    };
    snapshot.sessions.push(row("at-home", "api", "idle"));
    publish(&host, &snapshot);

    open(&host);
    type_text(&host, "@");
    let grouped = frame(&host);
    let headings: Vec<&str> = grouped
        .lines()
        .filter_map(|line| line.split_once("│  @ "))
        .filter_map(|(_, rest)| rest.split_whitespace().next())
        .collect();
    assert_eq!(
        headings,
        [
            "local",
            "alpha/box",
            "bravo/box",
            "charlie/box",
            "mike/box",
            "xray/box",
            "yankee/box",
            "zulu/box"
        ],
        "{grouped}"
    );
}

#[test]
fn an_at_sign_groups_sessions_by_the_place_they_run_on() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    let mut snapshot = sessions();
    snapshot.sessions[2].place = Some("remote/build".to_string());
    publish(&host, &snapshot);

    open(&host);
    type_text(&host, "@");
    let grouped = frame(&host);
    assert!(grouped.contains("@ local"), "{grouped}");
    assert!(grouped.contains("@ remote/build"), "{grouped}");
    assert!(grouped.contains("scope: hosts"), "{grouped}");

    type_text(&host, "remote");
    let narrowed = frame(&host);
    assert!(narrowed.contains("docs-sweep"), "{narrowed}");
    assert!(!narrowed.contains("rate-limit"), "{narrowed}");
}

fn band_edges(host: &LuaHost) -> Vec<u16> {
    let (width, height) = (110, 30);
    let rendered = host
        .render(
            palette_index(host),
            RenderContext {
                width,
                height,
                focused: false,
                elapsed: 1.0,
                frame: 1,
            },
        )
        .expect("the palette renders");
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|f| render(f, f.area(), &rendered.node, &PlaceholderSurfaces))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let (start, y) = (0..height)
        .find_map(|y| {
            (0..width)
                .find(|&x| buffer[(x, y)].symbol() == "▌")
                .map(|x| (x, y))
        })
        .expect("a selected row");
    let mut edges = Vec::new();
    let mut last = buffer[(start + 1, y)].bg;
    for x in start + 2..width {
        let cell = &buffer[(x, y)];
        if cell.symbol() == "│" {
            break;
        }
        if cell.bg != last {
            edges.push(x);
            last = cell.bg;
        }
    }
    edges
}

fn selected_band_edges(name: &str) -> Vec<u16> {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    let snapshot = Snapshot {
        sessions: vec![row(name, "api", "idle")],
        ..sessions()
    };
    publish_themed(&host, &snapshot, Some("tokyo-night"));
    open(&host);
    type_text(&host, "name");
    band_edges(&host)
}

#[test]
fn the_selection_band_spans_the_same_columns_for_wide_names() {
    let plain = selected_band_edges("plain-name");
    assert!(!plain.is_empty(), "the band is a gradient");
    let wide = selected_band_edges("日本語-name");
    assert_eq!(
        wide[wide.len().saturating_sub(plain.len())..],
        plain[..],
        "{wide:?}"
    );
}

#[test]
fn a_users_palette_mod_takes_ctrl_p_from_the_bundled_one() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    std::fs::write(
        ui.join("mods/80_my_palette.lua"),
        r#"return {
  name = "my_palette", slot = "float", order = 80, floats = true, palette = true,
  on_action = function(action) return action == "palette.open" end,
  render = function() return { type = "text", text = "" } end,
}"#,
    )
    .expect("a user's palette");
    let host = LuaHost::new(&ui);
    assert!(host.error.is_none(), "{:?}", host.error);
    assert_eq!(
        host.palette_provider(),
        host.index_of("my_palette"),
        "the palette loaded last wins"
    );
}

#[test]
fn a_narrow_window_still_shows_the_query() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());

    open(&host);
    type_text(&host, "auth");
    let narrow = frame_at(&host, 40, 20);
    assert!(
        narrow
            .lines()
            .any(|line| line.contains("auth") && line.contains('❯')),
        "{narrow}"
    );
    let wide = frame(&host);
    assert!(
        wide.contains("# themes"),
        "the chips stay when there is room: {wide}"
    );
}

#[test]
fn paste_from_the_keys_view_issues_a_command_the_palette_may_run() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());

    open(&host);
    type_text(&host, "?kernel.paste");
    host.drain_commands();
    press_while_open(&host, "enter");
    let issued = host.drain_commands();
    assert!(
        issued.iter().any(|command| matches!(
            command,
            Command::Action { action, .. } if action == "kernel.paste"
        )),
        "{issued:?}"
    );
    let granted = &host.mods[palette_index(&host)].capabilities;
    for command in &issued {
        if let Some(needed) = command.requires() {
            assert!(
                granted.contains(&needed),
                "{command:?} needs {needed:?}, the palette declares {granted:?}"
            );
        }
    }
}

#[test]
fn the_keys_view_lists_every_declared_key_by_group_and_runs_one_on_enter() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());

    open(&host);
    type_text(&host, "?");
    let sheet = frame(&host);
    assert!(sheet.contains("scope: keys"), "{sheet}");
    assert!(
        sheet.contains("  sessions"),
        "keys are grouped by the mod that owns them: {sheet}"
    );
    assert!(
        sheet.contains("j down ctrl+j"),
        "every chord of one action: {sheet}"
    );

    type_text(&host, "rename");
    let narrowed = frame(&host);
    assert!(
        narrowed.contains("  sessions"),
        "the heading names the mod that owns the key: {narrowed}"
    );
    assert!(narrowed.contains("Rename session"), "{narrowed}");
    assert!(
        narrowed.contains("ctrl+e"),
        "the chord beside it: {narrowed}"
    );
    assert!(!narrowed.contains("Next session"), "{narrowed}");

    host.drain_commands();
    press_while_open(&host, "enter");
    let issued = host.drain_commands();
    assert!(
        issued.iter().any(|command| matches!(
            command,
            Command::Action { action, .. } if action == "sessions.rename"
        )),
        "enter runs the key's action: {issued:?}"
    );
    assert!(
        !frame(&host).contains("scope: keys"),
        "running a key closes"
    );

    let declared = host
        .commands()
        .into_iter()
        .any(|command| command.action == "palette.keys");
    assert!(declared, "the keys view is an action a keymap can bind");
    assert!(host
        .on_action(palette_index(&host), "palette.keys")
        .expect("action"));
    let direct = frame(&host);
    assert!(direct.contains("scope: keys"), "{direct}");
}

fn targets(host: &LuaHost) -> Vec<(String, String)> {
    let (width, height) = (110, 30);
    let rendered = host
        .render(
            palette_index(host),
            RenderContext {
                width,
                height,
                focused: false,
                elapsed: 1.0,
                frame: 1,
            },
        )
        .expect("the palette renders");
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    let mut hits = Vec::new();
    terminal
        .draw(|f| {
            thurbox::kernel::paint::render_recording(
                f,
                f.area(),
                &rendered.node,
                &PlaceholderSurfaces,
                &mut hits,
            )
        })
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    hits.into_iter()
        .filter_map(|hit| {
            let id = hit.identity.id?;
            let text = (hit.rect.x..hit.rect.x + hit.rect.width)
                .map(|x| buffer[(x, hit.rect.y)].symbol().to_string())
                .collect::<String>();
            Some((id, text))
        })
        .collect()
}

fn target_showing(host: &LuaHost, shown: &str) -> String {
    let all = targets(host);
    all.iter()
        .find(|(_, text)| text.contains(shown))
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| panic!("nothing clickable shows {shown:?}: {all:?}"))
}

fn click(host: &LuaHost, id: &str, clicks: u8) {
    let hit = thurbox::kernel::host::Click {
        id: Some(id.to_string()),
        clicks,
        ..Default::default()
    };
    assert!(
        host.on_click(palette_index(host), &hit).expect("click"),
        "the palette ignored a click on {id}"
    );
}

#[test]
fn a_click_selects_a_row_and_a_double_click_runs_it() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());
    open(&host);
    type_text(&host, "s");

    let row = target_showing(&host, "docs-sweep");
    click(&host, &row, 1);
    assert!(
        selected_row(&frame(&host)).contains("docs-sweep"),
        "{}",
        frame(&host)
    );

    host.drain_commands();
    click(&host, &row, 2);
    let issued = format!("{:?}", host.drain_commands());
    assert!(issued.contains("sessions.open"), "{issued}");
    assert!(
        !frame(&host).contains("Command palette"),
        "running a row closes"
    );
}

#[test]
fn a_click_selects_the_row_it_was_drawn_for_after_the_list_changes() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());
    open(&host);
    type_text(&host, "s");
    let drawn = target_showing(&host, "docs-sweep");

    let mut grown = sessions();
    grown.sessions.insert(0, row("s", "api", "idle"));
    grown.sessions.insert(0, row("ss", "api", "idle"));
    publish(&host, &grown);
    click(&host, &drawn, 1);
    assert!(
        selected_row(&frame(&host)).contains("docs-sweep"),
        "{}",
        frame(&host)
    );
}

#[test]
fn a_click_on_a_shell_hit_selects_the_shell_hit_not_the_agent_one() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    let hit = |shell: bool, text: &str| thurbox::kernel::search::Hit {
        session: session_id("docs-sweep"),
        shell,
        text: text.into(),
        ranges: vec![(0, 4)],
        back: 0,
        scroll: 0,
        row: 0,
        exact: true,
        score: 3,
    };
    let answer = thurbox::kernel::search::Answer {
        request: thurbox::kernel::search::Request {
            query: "qzxw".into(),
            sessions: None,
        },
        hits: vec![hit(false, "qzxw agent line"), hit(true, "qzxw shell line")],
        total: 2,
        ..Default::default()
    };
    publish(&host, &sessions());
    open(&host);
    type_text(&host, "qzxw");
    publish_with(&host, &sessions(), None, None, Some(&answer));

    click(&host, &target_showing(&host, "shell line"), 1);
    assert!(
        selected_row(&frame(&host)).contains("shell line"),
        "{}",
        frame(&host)
    );
}

#[test]
fn a_click_on_a_scope_chip_switches_to_that_scope() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());
    open(&host);

    click(&host, &target_showing(&host, "# themes"), 1);
    assert!(frame(&host).contains("scope: themes"), "{}", frame(&host));
}

#[test]
fn a_hovered_row_is_lit_apart_from_the_selection() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish_themed(&host, &sessions(), Some("tokyo-night"));
    open(&host);
    type_text(&host, "s");
    let (row, text) = targets(&host)
        .into_iter()
        .find(|(id, text)| id.starts_with("row:") && !text.contains('▌'))
        .expect("an unselected row");
    let name = text.split_whitespace().nth(1).expect("a name").to_string();
    let plain = row_bg(&host, &name);

    let identity = thurbox::kernel::node::Identity {
        id: Some(row),
        ..Default::default()
    };
    publish_with(
        &host,
        &sessions(),
        Some("tokyo-night"),
        Some(&identity),
        None,
    );
    assert_ne!(row_bg(&host, &name), plain, "{}", frame(&host));
    assert!(
        !selected_row(&frame(&host)).contains(&name),
        "hover does not move the selection"
    );
}

fn row_bg(host: &LuaHost, shown: &str) -> ratatui::style::Color {
    let (width, height) = (110, 30);
    let rendered = host
        .render(
            palette_index(host),
            RenderContext {
                width,
                height,
                focused: false,
                elapsed: 1.0,
                frame: 1,
            },
        )
        .expect("the palette renders");
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("terminal");
    terminal
        .draw(|f| render(f, f.area(), &rendered.node, &PlaceholderSurfaces))
        .expect("draw");
    let buffer = terminal.backend().buffer().clone();
    let y = (0..height)
        .find(|&y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
                .contains(shown)
        })
        .expect("the row is drawn");
    let x = (0..width)
        .find(|&x| shown.starts_with(buffer[(x, y)].symbol()))
        .expect("the row's text");
    buffer[(x, y)].bg
}

fn selected_row(frame: &str) -> String {
    frame
        .lines()
        .find(|line| line.contains('▌'))
        .unwrap_or_default()
        .to_string()
}

#[test]
fn up_on_the_first_row_wraps_to_the_last_and_down_wraps_back() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    publish(&host, &sessions());

    open(&host);
    let first = selected_row(&frame(&host));
    press_while_open(&host, "up");
    let last = selected_row(&frame(&host));
    assert_ne!(first, last, "up on the first row moves to the last");
    press_while_open(&host, "down");
    assert_eq!(
        selected_row(&frame(&host)),
        first,
        "down on the last row moves to the first"
    );
}

#[test]
fn the_shipped_interface_routes_ctrl_p_to_its_palette_and_mod_check_is_clean() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let host = LuaHost::new(&ui);
    assert!(host.error.is_none(), "{:?}", host.error);
    assert_eq!(host.palette_provider(), Some(palette_index(&host)));

    let checked = run(Action::Check).expect("check runs");
    assert_eq!(checked.json["ok"], true, "{:?}", checked.json);
    let ours: Vec<_> = checked.json["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .filter(|warning| warning.to_string().contains("66_palette"))
        .collect();
    assert!(ours.is_empty(), "the palette warns: {ours:?}");

    let global: Vec<_> = registry(&host)
        .bindings()
        .iter()
        .filter(|binding| binding.owner == PALETTE && binding.scope.as_str() == "global")
        .map(|binding| binding.chord.clone())
        .collect();
    assert!(
        global.is_empty(),
        "the palette claims a global chord: {global:?}"
    );
}
