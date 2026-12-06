use ratatui::backend::TestBackend;
use ratatui::style::Modifier;
use ratatui::Terminal;

use thurbox::cli::mods::{run, Action};
use thurbox::kernel::command::Command;
use thurbox::kernel::host::{Click, LuaHost, Published, RenderContext};
use thurbox::kernel::node::Identity;
use thurbox::kernel::paint::{render_recording, Hit, PlaceholderSurfaces};
use thurbox::kernel::registry::Registry;
use thurbox::kernel::snapshot::{SessionRow, Snapshot};
use thurbox::kernel::theme::Themes;
use thurbox::session::SessionState;

const WIDTH: u16 = 40;
const HEIGHT: u16 = 10;

fn row(name: &str) -> SessionRow {
    SessionRow {
        id: format!("{name}-0000-0000-0000-000000000000"),
        name: name.into(),
        agent: "claude".into(),
        status: SessionState::Idle,
        cwd: None,
        repo: None,
        repos: Vec::new(),
        branch: None,
        base_branch: None,
        backend: "local:tmux".into(),
        backend_id: Some("%1".into()),
        remote_host: None,
        place: None,
        agent_session_id: None,
        parent_id: None,
        display_order: None,
        worktree_count: 0,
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
        status_source: None,
    }
}

fn id_of(name: &str) -> String {
    row(name).id
}

fn sessions() -> Snapshot {
    Snapshot {
        sessions: vec![row("alpha"), row("beta"), row("gamma")],
        ..Snapshot::default()
    }
}

fn registry_of(host: &LuaHost) -> Registry {
    let mut registry = Registry::default();
    let (bindings, settings) = host.declarations();
    registry.declare(bindings, settings);
    registry.declare_commands(host.commands());
    registry
}

fn publish(host: &LuaHost, hovered: Option<&Identity>) {
    let themes = Themes::load(None);
    let registry = registry_of(host);
    let diffs = thurbox::kernel::diff::DiffStore::new();
    let repos = thurbox::kernel::repos::RepoStore::new();
    host.publish(&Published {
        epoch: thurbox::kernel::host::Epoch::always_fresh(),
        snapshot: &sessions(),
        attach_errors: &Default::default(),
        starts: &Default::default(),
        inflight: &[],
        themes: &themes,
        registry: &registry,
        diffs: &diffs,
        links: &Default::default(),
        search: None,
        meta: &Default::default(),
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

struct Starter {
    _home: tempfile::TempDir,
    host: LuaHost,
    index: usize,
}

fn starter() -> Starter {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = home.path().join("ui");
    std::fs::create_dir_all(&ui).expect("mkdir");
    std::env::set_var("THURBOX_CONFIG_DIR", home.path());
    std::env::set_var("THURBOX_UI_DIR", &ui);
    run(Action::New {
        name: "notes".into(),
    })
    .expect("mod new");
    let host = LuaHost::new(ui);
    assert!(host.error.is_none(), "{:?}", host.error);
    let index = host.index_of("notes").expect("the starter loads");
    publish(&host, None);
    Starter {
        _home: home,
        host,
        index,
    }
}

fn paint(starter: &Starter) -> (Vec<Hit>, ratatui::buffer::Buffer) {
    let node = starter
        .host
        .render(
            starter.index,
            RenderContext {
                width: WIDTH,
                height: HEIGHT,
                focused: true,
                elapsed: 0.0,
                frame: 0,
            },
        )
        .expect("render")
        .node;
    let mut hits = Vec::new();
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).expect("terminal");
    terminal
        .draw(|frame| render_recording(frame, frame.area(), &node, &PlaceholderSurfaces, &mut hits))
        .expect("draw");
    (hits, terminal.backend().buffer().clone())
}

fn hit_for<'a>(hits: &'a [Hit], id: &str) -> &'a Hit {
    hits.iter()
        .find(|hit| hit.identity.id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("no click target for {id}: {hits:?}"))
}

fn is_selected(hits: &[Hit], id: &str) -> bool {
    hit_for(hits, id)
        .identity
        .classes
        .iter()
        .any(|class| class == "selected")
}

fn row_look(buffer: &ratatui::buffer::Buffer, hit: &Hit) -> (ratatui::style::Color, bool) {
    let cell = &buffer[(hit.rect.x + 2, hit.rect.y)];
    (cell.bg, cell.modifier.contains(Modifier::BOLD))
}

fn click(id: &str, clicks: u8) -> Click {
    Click {
        id: Some(id.into()),
        classes: vec!["row".into()],
        role: Some("row".into()),
        w: WIDTH - 2,
        h: 1,
        clicks,
        ..Click::default()
    }
}

fn focus_commands(host: &LuaHost) -> usize {
    host.drain_commands()
        .iter()
        .filter(|command| matches!(command, Command::Focus { .. }))
        .count()
}

#[test]
fn a_new_mod_checks_clean() {
    let _starter = starter();
    let report = run(Action::Check).expect("check").json;
    assert_eq!(report["ok"], true, "{report}");
    let own: Vec<_> = report["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .chain(report["dropped_pills"].as_array().expect("pills"))
        .filter(|warning| warning["file"] == "mods/90_notes.lua")
        .collect();
    assert!(own.is_empty(), "the starter draws no warning: {own:?}");
}

#[test]
fn the_row_under_the_pointer_is_lit_apart_from_the_selection() {
    let starter = starter();
    let beta = id_of("beta");
    publish(
        &starter.host,
        Some(&Identity {
            id: Some(beta.clone()),
            classes: vec!["row".into()],
            role: Some("row".into()),
        }),
    );
    let (hits, buffer) = paint(&starter);
    let selected = row_look(&buffer, hit_for(&hits, &id_of("alpha")));
    let hovered = row_look(&buffer, hit_for(&hits, &beta));
    let resting = row_look(&buffer, hit_for(&hits, &id_of("gamma")));
    assert!(is_selected(&hits, &id_of("alpha")), "{hits:?}");
    assert_ne!(hovered, resting, "the hovered row is lit");
    assert_ne!(hovered, selected, "and does not look selected");
}

#[test]
fn a_click_selects_the_row_and_only_a_double_click_opens_it() {
    let starter = starter();
    paint(&starter);
    starter.host.drain_commands();
    let gamma = id_of("gamma");

    assert!(starter
        .host
        .on_click(starter.index, &click(&gamma, 1))
        .expect("click"));
    assert_eq!(
        focus_commands(&starter.host),
        0,
        "a single click only selects"
    );
    let (hits, _) = paint(&starter);
    assert!(is_selected(&hits, &gamma), "{hits:?}");

    assert!(starter
        .host
        .on_click(starter.index, &click(&gamma, 2))
        .expect("double click"));
    assert_eq!(focus_commands(&starter.host), 1, "a double-click opens");
}

#[test]
fn the_wheel_and_the_keys_move_the_selection_through_declared_actions() {
    let starter = starter();
    paint(&starter);
    assert!(
        !starter
            .host
            .on_scroll(starter.index, &Default::default())
            .expect("scroll"),
        "the pane declines the tick, so the kernel turns it into up/down"
    );
    let registry = registry_of(&starter.host);
    for (chord, action) in [("up", "notes.previous"), ("down", "notes.next")] {
        assert!(
            registry
                .bindings()
                .iter()
                .any(|binding| binding.default_chord == chord && binding.action == action),
            "{chord} is bound to {action}"
        );
    }
    assert!(starter
        .host
        .on_action(starter.index, "notes.next")
        .expect("next"));
    let (hits, _) = paint(&starter);
    assert!(is_selected(&hits, &id_of("beta")), "{hits:?}");
}

#[test]
fn the_open_button_is_a_click_target_for_a_declared_action() {
    let starter = starter();
    let (hits, _) = paint(&starter);
    assert!(
        hits.iter()
            .any(|hit| hit.identity.role.as_deref() == Some("action:notes.open")),
        "{hits:?}"
    );
    let catalog = registry_of(&starter.host).action_catalog();
    assert!(
        catalog.iter().any(|entry| entry.name == "notes.open"),
        "the button's action is in the palette's catalog"
    );
}
