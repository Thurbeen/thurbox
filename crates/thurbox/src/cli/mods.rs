use std::path::{Path, PathBuf};

use clap::Subcommand;
use serde_json::{json, Value};

use super::output::CommandOutput;

const STARTER: &str = include_str!("../../../../examples/lua/mod.lua");

const STARTER_ORDER: &str = "90";

#[derive(Subcommand, Debug)]
pub enum Action {
    #[command(about = "Print the interface directory in force, and which rule chose it")]
    Dir,
    #[command(about = "Write a starter mod into that directory")]
    New {
        #[arg(help = "Mod name — one path segment, no separators (e.g. `notes`)")]
        name: String,
    },
    #[command(about = "Load the interface the way the TUI does and report what failed")]
    Check,
    #[command(
        about = "List every file of the interface: where it came from, and whether it draws"
    )]
    List,
    #[command(about = "Install a mod from a source, recording it in `mods.toml`")]
    Install {
        #[arg(help = "A bare name from the examples in the repo, a URL, or a filesystem path")]
        src: String,
        #[arg(
            help = "Where the pane lands — or, for a package declaring several panes, which of their destinations the entry is keyed on; those are not moved. Required for a single `.lua` source, which proposes no destination of its own"
        )]
        #[arg(long = "as", value_name = "FILE")]
        as_file: Option<String>,
        #[arg(help = "The version to install, and to keep installing")]
        #[arg(long)]
        pin: Option<String>,
    },
    #[command(about = "Bring the interface into agreement with `mods.toml`")]
    Sync,
    #[command(about = "Advance an entry, or every entry, to what its source carries now")]
    Update {
        #[arg(help = "The entry to advance. Omit for all of them")]
        name: Option<String>,
    },
    #[command(about = "Remove an installed mod, its spec entry and its record")]
    Remove {
        #[arg(help = "The entry's name, or the file it delivered")]
        name: String,
    },
    #[command(about = "List the example mods a bare name resolves to")]
    Available,
    #[command(
        about = "Show what installed mods tell your agent: each recipe, and the topics mods provide and accept"
    )]
    Guide {
        #[arg(help = "One entry, whose recipe is printed whole. Omit for every entry")]
        name: Option<String>,
    },
    #[command(about = "List every event a mod can subscribe to, with its payload fields")]
    Events,
}

pub fn run(action: Action) -> Result<CommandOutput, String> {
    match action {
        Action::Dir => dir(),
        Action::New { name } => new(&name),
        Action::Check => check(),
        Action::List => list(),
        Action::Install { src, as_file, pin } => install(&src, as_file.as_deref(), pin.as_deref()),
        Action::Sync => sync(),
        Action::Update { name } => update(name.as_deref()),
        Action::Remove { name } => remove(&name),
        Action::Available => available(),
        Action::Events => events(),
        Action::Guide { name } => guide(name.as_deref()),
    }
}

fn events() -> Result<CommandOutput, String> {
    let specs = crate::kernel::events::KERNEL_EVENTS;
    let mut rows: Vec<Vec<String>> = specs
        .iter()
        .map(|spec| {
            vec![
                spec.name.to_string(),
                spec.fields.join(", "),
                spec.when.to_string(),
            ]
        })
        .collect();
    rows.push(vec![
        format!("{}<name>", crate::kernel::events::USER_PREFIX),
        "source, plus whatever the emitter passed".to_string(),
        "a mod ran command(\"emit\", { text = \"<name>\", … })".to_string(),
    ]);
    let table = super::output::table(&["event", "payload", "fires when"], &rows);
    Ok(CommandOutput::new(
        json!({
            "events": specs
                .iter()
                .map(|spec| json!({ "name": spec.name, "fields": spec.fields, "when": spec.when }))
                .collect::<Vec<_>>(),
            "user_prefix": crate::kernel::events::USER_PREFIX,
        }),
        table,
    ))
}

fn resolve() -> Result<(PathBuf, crate::kernel::bundled::Chosen), String> {
    let (dir, chosen, _report) = crate::kernel::bundled::resolve(false)?;
    Ok((dir, chosen))
}

fn dir() -> Result<CommandOutput, String> {
    let (dir, chosen) = resolve()?;
    let mods = dir.join(crate::session::mod_spec::MODS_DIR);
    let human = format!(
        "{}\n  mods  {}\n  chosen   {} ({})",
        dir.display(),
        mods.display(),
        chosen.as_str(),
        chosen.reason()
    );
    Ok(CommandOutput::new(
        json!({
            "dir": dir.display().to_string(),
            "mods_dir": mods.display().to_string(),
            "plugins_dir": mods.display().to_string(),
            "chosen": chosen.as_str(),
            "reason": chosen.reason(),
            "exists": dir.is_dir(),
        }),
        human,
    ))
}

fn check_name(name: &str) -> Result<(), String> {
    crate::paths::validate_safe_name(name)
        .map_err(|e| format!("{e} — a mod name is one segment, like `notes`"))
}

fn new(name: &str) -> Result<CommandOutput, String> {
    check_name(name)?;
    let (dir, chosen) = resolve()?;

    let delivered = if dir.join("lib").is_dir() {
        false
    } else {
        let report = crate::kernel::bundled::materialize(&dir);
        if !report.errors.is_empty() {
            return Err(format!(
                "could not set up {}: {}",
                dir.display(),
                report.errors.join("; ")
            ));
        }
        true
    };

    let mods = dir.join(crate::session::mod_spec::MODS_DIR);
    std::fs::create_dir_all(&mods).map_err(|e| format!("{}: {e}", mods.display()))?;

    let file = mods.join(format!("{STARTER_ORDER}_{name}.lua"));
    if file.exists() {
        return Err(format!("already exists: {}", file.display()));
    }
    let body = STARTER.replace("example", name);
    crate::paths::write_atomically(&file, body).map_err(|e| format!("{}: {e}", file.display()))?;

    let mut human = format!(
        "wrote {}\n  edit it, then `thurbox-cli mod check`\n  ({} — {})",
        file.display(),
        chosen.as_str(),
        chosen.reason()
    );
    if delivered {
        human.push_str("\n  (set up the interface here first — it had no lib/)");
    }
    human.push_str(
        "\n  to share it: a repository with a mod.toml, and a RECIPE.md for the agent \
         that installs it:\n    https://github.com/Thurbeen/thurbox/blob/main/docs/thurbox/mods.md#a-recipe-for-the-users-agent",
    );
    Ok(CommandOutput::new(
        json!({
            "created": file.display().to_string(),
            "name": name,
            "dir": dir.display().to_string(),
            "delivered_interface": delivered,
            "summary": format!("created {}", file.display()),
        }),
        human,
    ))
}

fn host_at(dir: &std::path::Path) -> crate::kernel::host::LuaHost {
    let mut host = crate::kernel::host::LuaHost::new(dir);
    let disabled: Vec<String> = crate::kernel::registry::Registry::load()
        .disabled()
        .filter_map(|absolute| crate::kernel::bundled::relative_to(dir, absolute))
        .collect();
    if !disabled.is_empty() {
        host.set_disabled(disabled);
        host.reload();
    }
    host
}

fn file_of(host: &crate::kernel::host::LuaHost, mod_name: &str) -> String {
    let files: Vec<&str> = host
        .mods
        .iter()
        .filter(|loaded| loaded.name == mod_name)
        .map(|loaded| loaded.path.as_str())
        .collect();
    match files.is_empty() {
        true => mod_name.to_string(),
        false => files.join(", "),
    }
}

fn check() -> Result<CommandOutput, String> {
    let (dir, chosen) = resolve()?;
    if !dir.is_dir() {
        return Err(format!(
            "no interface at {} ({}) — run the TUI once, or set THURBOX_UI_DIR",
            dir.display(),
            chosen.as_str()
        ));
    }
    let host = host_at(&dir);
    let loaded_names: Vec<String> = host.mods.iter().map(|loaded| loaded.name.clone()).collect();

    if let Some(error) = host.error.clone() {
        let human = format!("{}\n  ✗ {error}", dir.display());
        return Ok(CommandOutput::failed(
            json!({
                "dir": dir.display().to_string(),
                "ok": false,
                "error": error,
                "loaded": loaded_names,
            }),
            human,
            "the interface did not load",
        ));
    }

    let loads = if loaded_names.is_empty() {
        format!("{}\n  ✓ loads — no panes", dir.display())
    } else {
        format!("{}\n  ✓ loads — {}", dir.display(), loaded_names.join(", "))
    };

    let reference = crate::kernel::layout::REFERENCE;
    let size = format!("{}x{}", reference.width, reference.height);
    let unplaced = match host.unplaced_slots(reference) {
        Ok(slots) => slots,
        Err(error) => {
            let human = format!("{loads}\n  ✗ {error}");
            return Ok(CommandOutput::failed(
                json!({
                    "dir": dir.display().to_string(),
                    "ok": false,
                    "error": error,
                    "loaded": loaded_names,
                    "checked_at": size,
                }),
                human,
                "the arrangement did not resolve",
            ));
        }
    };

    if !unplaced.is_empty() {
        let mut lines = vec![loads];
        let mut rows = Vec::new();
        for slot in &unplaced {
            let files: Vec<&str> = host
                .mods
                .iter()
                .filter(|loaded| &loaded.slot == slot)
                .map(|loaded| loaded.path.as_str())
                .collect();
            lines.push(format!(
                "  ✗ {} — loaded, but nothing places slot {slot:?}\n      {}",
                files.join(", "),
                layout_fix(&host, slot)
            ));
            rows.push(json!({ "slot": slot, "files": files }));
        }
        lines.push(format!("  (checked at {size})"));
        return Ok(CommandOutput::failed(
            json!({
                "dir": dir.display().to_string(),
                "ok": false,
                "loaded": loaded_names,
                "unplaced": rows,
                "checked_at": size,
            }),
            lines.join("\n"),
            "a mod loaded but nothing places it",
        ));
    }

    let mut warnings = Vec::new();
    let sources = crate::kernel::bundled::sources(&dir);
    let registry = declared(&host);
    let catalog = registry.action_catalog();
    let owns_an_action = |name: &str| catalog.iter().any(|entry| entry.owner == name);
    for (index, loaded) in host.mods.iter().enumerate() {
        if let Some(reason) = host.undiscoverable(index) {
            warnings.push(json!({ "file": loaded.path, "warning": reason }));
        }
        for binding in &loaded.bindings {
            if crate::kernel::registry::protected_action(&binding.action) {
                warnings.push(json!({
                    "file": loaded.path,
                    "warning": format!("{} is reserved for the kernel", binding.action),
                    "action": binding.action,
                }));
            }
        }
        if matches!(
            sources.get(&loaded.path),
            Some(crate::kernel::bundled::Source::Bundled)
        ) {
            continue;
        }
        let advertised_any = owns_an_action(&loaded.name);
        for handler in host.raw_gesture_handlers(index) {
            if handler == "on_key" || handler == "on_scroll" || advertised_any {
                continue;
            }
            warnings.push(json!({
                "file": loaded.path,
                "warning": format!("{handler} handles gestures that are not advertised as catalog actions; declare semantic actions or addressed input equivalents"),
                "handler": handler,
            }));
        }
    }
    for loaded in &host.mods {
        for action in loaded
            .bindings
            .iter()
            .map(|entry| entry.action.as_str())
            .chain(loaded.commands.iter().map(|entry| entry.action.as_str()))
        {
            if let Some(owner) = catalog
                .iter()
                .find(|entry| entry.name == action)
                .map(|entry| entry.owner.as_str())
            {
                if owner != loaded.name {
                    warnings.push(json!({
                        "file": loaded.path,
                        "warning": format!("{action} is owned by {owner}; this declaration cannot be advertised"),
                        "action": action,
                    }));
                }
            }
        }
    }
    let advertised: std::collections::BTreeSet<&str> =
        catalog.iter().map(|entry| entry.name.as_str()).collect();
    let menu = regex::Regex::new(r#"label\s*=\s*"[^"]+"\s*,\s*action\s*=\s*"([a-z][a-z0-9_.]*)""#)
        .expect("menu pattern");
    let clicked = regex::Regex::new(r#"action:([a-z][a-z0-9_.]*)"#).expect("click pattern");
    let concatenated =
        regex::Regex::new(r#"role\s*=\s*['"]action:['"]\s*\.\.\s*([A-Za-z_][A-Za-z0-9_]*)"#)
            .expect("concatenated click pattern");
    let quoted = regex::Regex::new(r#"['"]([^'"]+)['"]"#).expect("string pattern");
    let literal_values =
        regex::Regex::new(r#"^\s*['"][^'"]+['"](?:\s*,\s*['"][^'"]+['"])*\s*(?:--.*)?$"#)
            .expect("literal assignments");
    for (index, loaded) in host.mods.iter().enumerate() {
        let Ok(source) = std::fs::read_to_string(dir.join(&loaded.path)) else {
            continue;
        };
        if !matches!(
            sources.get(&loaded.path),
            Some(crate::kernel::bundled::Source::Bundled)
        ) {
            for missing in mouse_baseline(&source, loaded, &host.raw_gesture_handlers(index)) {
                warnings.push(json!({ "file": loaded.path, "warning": missing }));
            }
        }
        let mut constants = std::collections::BTreeMap::new();
        for line in source.lines() {
            let Some((names, values)) = line
                .trim()
                .strip_prefix("local ")
                .and_then(|s| s.split_once('='))
            else {
                continue;
            };
            if !literal_values.is_match(values) {
                continue;
            }
            let names: Vec<_> = names.split(',').map(str::trim).collect();
            let values: Vec<_> = quoted
                .captures_iter(values)
                .map(|row| row[1].to_string())
                .collect();
            if names.len() == values.len() {
                constants.extend(names.into_iter().zip(values));
            }
        }
        let mut used: Vec<String> = menu
            .captures_iter(&source)
            .chain(clicked.captures_iter(&source))
            .map(|hit| hit[1].to_string())
            .collect();
        for hit in concatenated.captures_iter(&source) {
            let variable = &hit[1];
            if let Some(name) = constants.get(variable) {
                used.push(name.clone());
            } else {
                warnings.push(json!({
                    "file": loaded.path,
                    "warning": format!("constructed click action {variable} cannot be advertised; declare a constant action name"),
                }));
            }
        }
        for name in used {
            if name.contains('.') && !advertised.contains(name.as_str()) {
                warnings.push(json!({
                    "file": loaded.path,
                    "warning": format!("{name} is used by a menu or clickable node but has no catalog action"),
                    "action": name,
                }));
            }
        }
    }
    let mut dropped = Vec::new();
    for loaded in &host.mods {
        for (pill, reason) in crate::kernel::bands::dropped(&loaded.pills, &registry) {
            dropped.push(json!({
                "file": loaded.path,
                "label": pill.label,
                "action": pill.action,
                "reason": reason.as_str(),
                "detail": reason.explain(&pill.action),
            }));
        }
    }

    for conflict in registry.conflicts() {
        warnings.push(json!({
            "file": file_of(&host, &conflict.shadowed_mod),
            "warning": conflict.message(),
            "chord": conflict.chord,
            "shadowed_by": file_of(&host, &conflict.kept_mod),
        }));
    }
    let mut human = loads;
    for warning in &warnings {
        human.push_str(&format!(
            "\n  ! {} — {}",
            warning["file"].as_str().unwrap_or_default(),
            warning["warning"].as_str().unwrap_or_default()
        ));
        if let Some(other) = warning["shadowed_by"].as_str() {
            human.push_str(&format!(" (declared in {other})"));
        }
    }
    for pill in &dropped {
        human.push_str(&format!(
            "\n  ! {} — pill {} is not drawn: {}",
            pill["file"].as_str().unwrap_or_default(),
            pill["label"],
            pill["detail"].as_str().unwrap_or_default()
        ));
    }

    Ok(CommandOutput::new(
        json!({
            "dir": dir.display().to_string(),
            "ok": true,
            "loaded": loaded_names,
            "warnings": warnings,
            "dropped_pills": dropped,
            "checked_at": size,
        }),
        human,
    ))
}

const LIST_CALLS: [&str; 2] = ["ui.list(", "ui.cursor("];
const HOVER_SOURCES: [&str; 4] = ["ui.list(", "thurbox.hover", "lib.hover", "hover_style"];

static ITEM_IDENTITY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"[{,]\s*id\s*=\s*[A-Za-z_][A-Za-z0-9_]*\.id\b").expect("item id pattern")
});

fn mouse_baseline(
    source: &str,
    loaded: &crate::kernel::host::Mod,
    handlers: &[&str],
) -> Vec<&'static str> {
    if !LIST_CALLS.iter().any(|call| source.contains(call)) && !ITEM_IDENTITY.is_match(source) {
        return Vec::new();
    }
    let mut missing = Vec::new();
    if !handlers.contains(&"on_click") {
        missing.push(
            "draws a list but has no on_click, so a click on a row does nothing: select the row on a click, open it when hit.clicks == 2",
        );
    }
    let wheel_moves_it = handlers.contains(&"on_scroll")
        || handlers.contains(&"on_key")
        || ["up", "down"].iter().all(|direction| {
            loaded
                .bindings
                .iter()
                .any(|binding| binding.default_chord == *direction)
        });
    if !wheel_moves_it {
        missing.push(
            "draws a list the wheel cannot move: declare up/down keys, which the wheel arrives as, or an on_scroll",
        );
    }
    if !HOVER_SOURCES.iter().any(|hover| source.contains(hover)) {
        missing.push(
            "draws a list with no hover highlight: draw it with ui.list, or light the row thurbox.hover names (lib/hover.lua)",
        );
    }
    missing
}

fn declared(host: &crate::kernel::host::LuaHost) -> crate::kernel::registry::Registry {
    let mut registry = crate::kernel::registry::Registry::load();
    crate::kernel::declare_interface(&mut registry, host);
    registry
}

fn list() -> Result<CommandOutput, String> {
    let (dir, _chosen) = resolve()?;
    let host = crate::kernel::host::LuaHost::new(&dir);
    let sources = crate::kernel::bundled::sources(&dir);
    let registry = crate::kernel::registry::Registry::load();
    let managed: std::collections::BTreeMap<String, String> =
        crate::kernel::packages::read_spec(&dir)
            .map(|spec| {
                spec.mods
                    .iter()
                    .map(|entry| {
                        (
                            entry.file.clone(),
                            crate::kernel::packages::mod_name(&dir, entry),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
    let placed = host
        .placed_slots(crate::kernel::layout::REFERENCE)
        .unwrap_or_default()
        .into_iter()
        .collect();
    let rows = crate::kernel::inventory::rows(
        &host.mods,
        &sources,
        &Default::default(),
        &placed,
        host.error.as_deref(),
        &|path| registry.is_disabled(&dir.join(path).to_string_lossy()),
    );

    let table = super::output::table(
        &["file", "kind", "source", "state"],
        &rows
            .iter()
            .map(|row| {
                vec![
                    row.path.clone(),
                    row.kind.as_str().to_string(),
                    row.source.as_str().to_string(),
                    row.state.as_str().to_string(),
                ]
            })
            .collect::<Vec<_>>(),
    );
    let json_rows: Vec<_> = rows
        .iter()
        .map(|row| {
            json!({
                "file": row.path,
                "name": row.name,
                "kind": row.kind.as_str(),
                "source": row.source.as_str(),
                "installed_from": row.source.installed_from(),
                "entry": managed.get(&row.path),
                "state": row.state.as_str(),
                "capabilities": row
                    .capabilities
                    .iter()
                    .map(|capability| capability.as_str())
                    .collect::<Vec<_>>(),
                "error": row.error,
            })
        })
        .collect();
    Ok(CommandOutput::new(
        json!({ "dir": dir.display().to_string(), "files": json_rows }),
        format!("{}\n{table}", dir.display()),
    ))
}

fn install_dir() -> Result<PathBuf, String> {
    let (dir, chosen, _report) = crate::kernel::bundled::resolve(true)?;
    if !dir.join("lib").is_dir() {
        let report = crate::kernel::bundled::materialize(&dir);
        if !report.errors.is_empty() {
            return Err(format!(
                "could not set up {} ({}): {}",
                dir.display(),
                chosen.as_str(),
                report.errors.join("; ")
            ));
        }
    }
    Ok(dir)
}

fn layout_fix(host: &crate::kernel::host::LuaHost, slot: &str) -> String {
    let is_strip = host
        .mods
        .iter()
        .any(|loaded| loaded.slot == slot && loaded.strip);
    if is_strip {
        "it is a strip, and this layout.lua has no strips loop — add it before the message \
         band: for _, strip in ipairs(ctx.strips or {}) do children[#children + 1] = \
         { slot = strip.slot, len = strip.len } end"
            .to_string()
    } else {
        format!("add it to layout.lua's children: {{ slot = {slot:?} }}")
    }
}

fn placement_hint(host: &crate::kernel::host::LuaHost, file: &str) -> Option<String> {
    let index = host
        .mods
        .iter()
        .position(|loaded| with_slashes(&loaded.path) == file)?;
    let loaded = &host.mods[index];
    if loaded.floats || loaded.decorates.is_some() {
        return None;
    }
    let unplaced = host
        .unplaced_slots(crate::kernel::layout::REFERENCE)
        .unwrap_or_default();
    if unplaced.contains(&loaded.slot) {
        return Some(format!(
            "nothing places slot {slot:?} yet — {}",
            layout_fix(host, &loaded.slot),
            slot = loaded.slot
        ));
    }
    if host.undiscoverable(index).is_some() {
        return Some(format!(
            "it shares the {slot:?} slot, so it is not shown by default, and ctrl+h/ctrl+l \
             pass it over — give it a key of its own, or declare a pill so the action \
             band offers it",
            slot = loaded.slot
        ));
    }
    None
}

#[derive(Default)]
struct PaneCapabilities {
    held: Vec<crate::kernel::host::Capability>,
    not_loaded: Vec<String>,
}

impl PaneCapabilities {
    fn of(host: &crate::kernel::host::LuaHost, files: &[String]) -> Self {
        let mut found = Self::default();
        for file in files {
            if !crate::session::mod_spec::is_pane(file) {
                continue;
            }
            let loaded = host
                .mods
                .iter()
                .find(|loaded| with_slashes(&loaded.path) == *file);
            match loaded {
                Some(loaded) => found.held.extend(loaded.capabilities.iter().copied()),
                None => found.not_loaded.push(file.clone()),
            }
        }
        found.held.sort_unstable();
        found.held.dedup();
        found
    }

    fn lines(&self) -> Vec<String> {
        let what: Vec<&str> = self.held.iter().map(|one| one.describe()).collect();
        let known = (!what.is_empty()).then(|| format!("it {}", what.join("; ")));
        let unknown = self.not_loaded.iter().map(|pane| {
            format!("what {pane} may do is not known: it is turned off, or it did not load")
        });
        known.into_iter().chain(unknown).collect()
    }

    fn names(&self) -> Vec<&'static str> {
        self.held.iter().map(|one| one.as_str()).collect()
    }
}

fn with_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn delivered_panes(dir: &Path, file: &str) -> Vec<String> {
    let mut panes = vec![with_slashes(file)];
    if let Ok(lock) = crate::kernel::packages::read_lock(dir) {
        if let Some(entry) = lock.entry(file) {
            let delivered = entry.files.keys().map(|path| with_slashes(path));
            let others: Vec<String> = delivered
                .filter(|path| *path != panes[0] && !path.starts_with("lib/"))
                .collect();
            panes.extend(others);
        }
    }
    panes
}

fn install(src: &str, as_file: Option<&str>, pin: Option<&str>) -> Result<CommandOutput, String> {
    let dir = install_dir()?;
    let report = crate::kernel::packages::install(&dir, src, as_file, pin)?;

    let panes = delivered_panes(&dir, &report.file);
    let host = host_at(&dir);
    let per_pane: Vec<Option<String>> = panes
        .iter()
        .map(|pane| placement_hint(&host, pane))
        .collect();
    let hint = per_pane.first().cloned().flatten();
    let hints: Vec<String> = per_pane.into_iter().flatten().collect();
    let repository = crate::kernel::packages::is_repository(&report.src);
    let mut human = format!(
        "{} {} from {} ({})",
        report.outcome.as_str(),
        report.file,
        report.src,
        report.version
    );
    if panes.len() > 1 {
        human.push_str(&format!(
            "\n  and {}, from the same package",
            panes[1..].join(", ")
        ));
    }
    let capabilities = PaneCapabilities::of(&host, &panes);
    for line in capabilities.lines() {
        human.push_str(&format!("\n  {line}"));
    }
    if repository {
        human.push_str("\n  a working copy of that repository is now in your interface directory");
    }
    for hint in &hints {
        human.push_str(&format!("\n  {hint}"));
    }
    let legacy_manifest = report.legacy_manifest.then(|| {
        format!(
            "read the package's {}: it has no {} yet",
            crate::session::PackageManifest::LEGACY_FILE,
            crate::session::PackageManifest::FILE
        )
    });
    if let Some(note) = &legacy_manifest {
        human.push_str(&format!("\n  {note}"));
    }
    let agent = crate::kernel::packages::read_lock(&dir)
        .ok()
        .and_then(|lock| agent_view(&dir, &lock, &report.file, true));
    for line in agent.iter().flat_map(|agent| agent_lines(&dir, agent)) {
        human.push_str(&format!("\n  {line}"));
    }
    human.push_str("\n  `thurbox-cli mod check` to confirm it loads and draws");
    Ok(CommandOutput::new(
        json!({
            "dir": dir.display().to_string(),
            "legacy_manifest": legacy_manifest,
            "file": report.file,
            "name": report.name,
            "src": report.src,
            "version": report.version,
            "outcome": report.outcome.as_str(),
            "repository": repository,
            "panes": panes,
            "capabilities": capabilities.names(),
            "capabilities_unknown": capabilities.not_loaded,
            "placement_hint": hint,
            "placement_hints": hints,
            "agent": agent,
            "summary": format!("{} {}", report.outcome.as_str(), report.file),
        }),
        human,
    ))
}

fn entry_name(dir: &Path, entry: &crate::session::LockEntry) -> String {
    crate::kernel::packages::mod_name(
        dir,
        &crate::session::ModEntry {
            src: entry.src.clone(),
            file: entry.file.clone(),
            pin: None,
        },
    )
}

fn agent_view(
    dir: &Path,
    lock: &crate::session::ModLock,
    file: &str,
    with_text: bool,
) -> Option<Value> {
    let entry = lock.entry(file)?;
    let agent = entry.agent.as_ref()?;
    let others: Vec<(String, &crate::session::AgentManifest)> = lock
        .mods
        .iter()
        .filter(|other| other.file != file)
        .filter_map(|other| Some((entry_name(dir, other), other.agent.as_ref()?)))
        .collect();
    let holding = |topic: &str, side: fn(&crate::session::AgentManifest) -> &Vec<String>| {
        others
            .iter()
            .filter(|(_, other)| side(other).iter().any(|t| t == topic))
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>()
    };
    let matches: Vec<Value> = agent
        .topics()
        .into_iter()
        .map(|topic| {
            json!({
                "topic": topic,
                "provided_by": holding(topic, |a| &a.provides),
                "accepted_by": holding(topic, |a| &a.accepts),
            })
        })
        .collect();
    let text = agent
        .recipe
        .as_ref()
        .filter(|_| with_text)
        .and_then(|recipe| std::fs::read_to_string(dir.join(recipe)).ok())
        .map(|text| text.replace("\r\n", "\n"));
    Some(json!({
        "name": entry_name(dir, entry),
        "recipe": agent.recipe,
        "text": text,
        "provides": agent.provides,
        "accepts": agent.accepts,
        "matches": matches,
    }))
}

fn agent_lines(dir: &Path, agent: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(recipe) = agent["recipe"].as_str() {
        lines.push(format!(
            "recipe  {} — what this mod needs and offers, for your agent",
            dir.join(recipe).display()
        ));
    }
    for row in agent["matches"].as_array().into_iter().flatten() {
        let names = |key: &str| {
            row[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (provided, accepted) = (names("provided_by"), names("accepted_by"));
        if !provided.is_empty() {
            lines.push(format!(
                "topic {}: provided by {provided}",
                row["topic"].as_str().unwrap_or_default()
            ));
        }
        if !accepted.is_empty() {
            lines.push(format!(
                "topic {}: accepted by {accepted}",
                row["topic"].as_str().unwrap_or_default()
            ));
        }
    }
    lines
}

fn guide(name: Option<&str>) -> Result<CommandOutput, String> {
    let (dir, _chosen) = resolve()?;
    let lock = crate::kernel::packages::read_lock(&dir)?;
    let entries: Vec<&crate::session::LockEntry> = match name {
        Some(name) => {
            let spec = crate::kernel::packages::read_spec(&dir)?;
            let key = crate::kernel::packages::entry_key(&dir, name)?;
            let entry = spec.find(&key).ok_or_else(|| {
                format!(
                    "{name} is not listed in {}",
                    crate::session::mod_spec::SPEC_FILE
                )
            })?;
            lock.entry(&entry.file).into_iter().collect()
        }
        None => lock.mods.iter().collect(),
    };
    let views: Vec<Value> = entries
        .iter()
        .filter_map(|entry| agent_view(&dir, &lock, &entry.file, name.is_some()))
        .collect();

    let human = if views.is_empty() {
        format!(
            "{}\n  no installed mod declares an [agent] table",
            dir.display()
        )
    } else {
        let mut blocks = vec![dir.display().to_string()];
        for view in &views {
            let words = |key: &str| {
                view[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            blocks.push(format!(
                "{}  provides [{}]  accepts [{}]",
                view["name"].as_str().unwrap_or_default(),
                words("provides"),
                words("accepts")
            ));
            for line in agent_lines(&dir, view) {
                blocks.push(format!("  {line}"));
            }
            if let Some(text) = view["text"].as_str() {
                blocks.push(String::new());
                blocks.push(text.trim_end().to_string());
            }
        }
        blocks.join("\n")
    };
    Ok(CommandOutput::new(
        json!({ "dir": dir.display().to_string(), "mods": views }),
        human,
    ))
}

fn entry_rows(
    dir: &Path,
    reports: &[crate::kernel::packages::EntryReport],
) -> (Vec<String>, Vec<Value>) {
    let host = host_at(dir);
    let lock = crate::kernel::packages::read_lock(dir).unwrap_or_default();
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    for report in reports {
        let moved = match &report.from {
            Some(from) => format!(" ({from} → {})", report.version),
            None if report.version.is_empty() => String::new(),
            None => format!(" ({})", report.version),
        };
        lines.push(format!(
            "  {:<9} {}{moved}",
            report.outcome.as_str(),
            report.file
        ));
        let agent = agent_view(dir, &lock, &report.file, false);
        let capabilities = if report.outcome == crate::kernel::packages::Outcome::Removed {
            PaneCapabilities::default()
        } else {
            PaneCapabilities::of(&host, &delivered_panes(dir, &report.file))
        };
        if report.outcome.changed() {
            let about_agent = agent.iter().flat_map(|agent| agent_lines(dir, agent));
            for line in capabilities.lines().into_iter().chain(about_agent) {
                lines.push(format!("            {line}"));
            }
        }
        rows.push(json!({
            "file": report.file,
            "name": report.name,
            "src": report.src,
            "version": report.version,
            "from": report.from,
            "outcome": report.outcome.as_str(),
            "capabilities": capabilities.names(),
            "capabilities_unknown": capabilities.not_loaded,
            "agent": agent,
        }));
    }
    (lines, rows)
}

fn sync() -> Result<CommandOutput, String> {
    let dir = install_dir()?;
    let reports = crate::kernel::packages::sync(&dir)?;
    let (lines, rows) = entry_rows(&dir, &reports);
    let changed = reports.iter().any(|report| report.outcome.changed());

    let human = if reports.is_empty() {
        format!("{}\n  nothing installed", dir.display())
    } else {
        format!("{}\n{}", dir.display(), lines.join("\n"))
    };
    Ok(CommandOutput::new(
        json!({
            "dir": dir.display().to_string(),
            "changed": changed,
            "entries": rows,
        }),
        human,
    ))
}

fn update(name: Option<&str>) -> Result<CommandOutput, String> {
    let dir = install_dir()?;
    let reports = crate::kernel::packages::update(&dir, name)?;
    let (lines, rows) = entry_rows(&dir, &reports);

    let human = if reports.is_empty() {
        format!("{}\n  nothing installed", dir.display())
    } else if reports.iter().any(|report| report.from.is_some()) {
        format!("{}\n{}", dir.display(), lines.join("\n"))
    } else {
        format!("{}\n{}\n  already current", dir.display(), lines.join("\n"))
    };
    Ok(CommandOutput::new(
        json!({
            "dir": dir.display().to_string(),
            "moved": reports.iter().filter(|report| report.from.is_some()).count(),
            "entries": rows,
        }),
        human,
    ))
}

fn remove(name: &str) -> Result<CommandOutput, String> {
    let (dir, _chosen) = resolve()?;
    let agent = crate::kernel::packages::read_spec(&dir)
        .ok()
        .and_then(|spec| {
            let key = crate::kernel::packages::entry_key(&dir, name).ok()?;
            spec.find(&key).map(|entry| entry.file.clone())
        })
        .and_then(|file| {
            let lock = crate::kernel::packages::read_lock(&dir).ok()?;
            agent_view(&dir, &lock, &file, true)
        });
    let report = crate::kernel::packages::remove(&dir, name)?;
    let mut human = format!("removed {} ({})", report.file, report.src);
    if let Some(agent) = &agent {
        let provided: Vec<&str> = agent["provides"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for row in agent["matches"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["topic"].as_str().is_some_and(|t| provided.contains(&t)))
        {
            let accepted: Vec<&str> = row["accepted_by"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !accepted.is_empty() {
                human.push_str(&format!(
                    "\n  topic {}: accepted by {} — check what was filled from this mod",
                    row["topic"].as_str().unwrap_or_default(),
                    accepted.join(", ")
                ));
            }
        }
        if let Some(text) = agent["text"].as_str() {
            human.push_str("\n  its recipe, printed because its files are gone:\n\n");
            human.push_str(text.trim_end());
        }
    }
    Ok(CommandOutput::new(
        json!({
            "dir": dir.display().to_string(),
            "file": report.file,
            "name": report.name,
            "src": report.src,
            "outcome": report.outcome.as_str(),
            "agent": agent,
            "summary": format!("removed {}", report.file),
        }),
        human,
    ))
}

fn available() -> Result<CommandOutput, String> {
    let mods = crate::kernel::packages::EXAMPLE_MODS;
    let table = super::output::table(
        &["name", "description"],
        &mods
            .iter()
            .map(|(name, description)| vec![(*name).to_string(), (*description).to_string()])
            .collect::<Vec<_>>(),
    );
    Ok(CommandOutput::new(
        json!({
            "plugins": mods
                .iter()
                .map(|(name, description)| json!({ "name": name, "description": description }))
                .collect::<Vec<_>>(),
        }),
        table,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_pane_of_a_windows_install_is_listed_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lock = r"
            [[mod]]
            src = 'clock'
            file = 'mods\90_clock.lua'
            resolved = ''
            version = ''
            files = { 'mods\90_clock.lua' = '1', 'mods\91_notes.lua' = '2', 'lib\time.lua' = '3' }
        ";
        std::fs::write(dir.path().join("mods.lock"), lock).expect("write");

        let panes = delivered_panes(dir.path(), r"mods\90_clock.lua");

        assert_eq!(panes, ["mods/90_clock.lua", "mods/91_notes.lua"]);
    }

    #[test]
    fn a_pane_of_a_working_copy_is_found_when_its_path_has_both_separators() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("mods")).expect("mkdir");
        let file = r"rail/mods\56_rail.lua";
        let pane = dir.path().join(file);
        std::fs::create_dir_all(pane.parent().expect("parent")).expect("mkdir");
        std::fs::write(
            &pane,
            r#"return {
                 name = "rail", slot = "rail", capabilities = { "run" },
                 render = function() return { text = "" } end,
               }"#,
        )
        .expect("write");
        let spec = format!("[[mod]]\nsrc = 'rail'\nfile = '{file}'\n");
        std::fs::write(dir.path().join("mods.toml"), spec).expect("write");
        let host = crate::kernel::host::LuaHost::new(dir.path());

        let found = PaneCapabilities::of(&host, &delivered_panes(dir.path(), file));

        assert_eq!(found.names(), ["run"]);
        assert!(found.not_loaded.is_empty(), "{:?}", found.not_loaded);
    }

    #[test]
    fn check_refuses_a_subscription_to_an_unknown_event() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mods = dir.path().join("mods");
        std::fs::create_dir_all(&mods).expect("mkdir");
        std::fs::write(
            mods.join("10_typo.lua"),
            r#"return {
                 name = "typo", slot = "center",
                 events = { "sesion.status" },
                 on_event = function() end,
                 render = function() return { text = "" } end,
               }"#,
        )
        .expect("write");
        // nextest runs each test in its own process, so this env var reaches nothing else.
        std::env::set_var("THURBOX_UI_DIR", dir.path());
        let output = check().expect("check runs");
        std::env::remove_var("THURBOX_UI_DIR");
        assert!(
            output.failure.is_some(),
            "an unknown subscription must fail the check"
        );
        let error = output.json["error"].as_str().unwrap_or_default();
        assert!(error.contains("sesion.status"), "{error}");
        assert!(error.contains("session.status"), "{error}");
    }

    #[test]
    fn the_starter_declares_what_a_mod_needs() {
        assert!(STARTER.contains("render = function"));
        assert!(STARTER.contains("name = \"example\""));
        assert!(STARTER.contains("keys = {"));
    }

    #[test]
    fn a_name_that_is_not_one_segment_is_refused() {
        for bad in ["../escape", "a/b", "", "."] {
            assert!(check_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(check_name("notes").is_ok());
    }

    #[test]
    fn the_starter_answers_to_the_name_it_was_given() {
        let body = STARTER.replace("example", "notes");
        assert!(body.contains("name = \"notes\""));
        assert!(body.contains("notes.open"));
        assert!(!body.contains("example"), "no stale name is left behind");
    }

    #[test]
    fn a_starter_is_named_to_load_after_the_bundled_panes() {
        // Windows joins path components with a backslash.
        let file = std::path::Path::new("mods").join(format!("{STARTER_ORDER}_notes.lua"));
        assert_eq!(file.parent().and_then(|p| p.to_str()), Some("mods"));
        assert_eq!(
            file.file_name().and_then(|n| n.to_str()),
            Some("90_notes.lua")
        );
    }
}
