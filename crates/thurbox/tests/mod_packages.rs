use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use thurbox::cli::mods::{run, Action};

fn interface(dir: &Path) -> PathBuf {
    let ui = dir.join("ui");
    std::fs::create_dir_all(&ui).expect("mkdir");
    std::env::set_var("THURBOX_UI_DIR", &ui);
    thurbox::kernel::bundled::materialize(&ui);
    ui
}

fn package(root: &Path, name: &str, version: &str, marker: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join("mod.toml"),
        format!(
            "name = \"{name}\"\n\
             description = \"a test pane\"\n\
             version = \"{version}\"\n\
             pane = {{ source = \"pane.lua\", path = \"mods/75_{name}.lua\" }}\n\
             [[module]]\n\
             source = \"util.lua\"\n\
             path = \"lib/{name}/util.lua\"\n"
        ),
    )
    .expect("manifest");
    std::fs::write(
        dir.join("pane.lua"),
        format!(
            "local util = require(\"lib.{name}.util\")\n\
             return {{\n\
               name = \"{name}\",\n\
               slot = \"{name}\",\n\
               render = function(ctx)\n\
                 return {{ kind = \"text\", text = util.label(ctx.width) }}\n\
               end,\n\
             }}\n"
        ),
    )
    .expect("pane");
    std::fs::write(
        dir.join("util.lua"),
        format!(
            "local u = {{}}\n\
             function u.label(w) return \"{marker} \" .. tostring(w) end\n\
             return u\n"
        ),
    )
    .expect("module");
    dir
}

fn install(src: &Path) -> thurbox::cli::output::CommandOutput {
    run(Action::Install {
        src: src.display().to_string(),
        as_file: None,
        pin: None,
    })
    .expect("install runs")
}

#[test]
fn every_distributed_package_installs_and_loads() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/panes");
    let mut names: Vec<String> = std::fs::read_dir(&root)
        .expect("examples/panes/")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(!names.is_empty(), "there is nothing to distribute");

    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    for name in &names {
        let report = install(&root.join(name));
        assert!(
            report.failure.is_none(),
            "{name} did not install: {:?}",
            report.json
        );
        let file = report.json["file"].as_str().unwrap_or_default();
        assert!(ui.join(file).is_file(), "{name} delivered no pane");
    }

    let checked = run(Action::Check).expect("check runs");
    let loaded = checked.json["loaded"].to_string();
    for name in &names {
        assert!(
            loaded.contains(name.as_str()),
            "{name} did not load: {loaded}"
        );
    }

    let listed: Vec<&str> = thurbox::kernel::packages::EXAMPLE_MODS
        .iter()
        .map(|(name, _)| *name)
        .collect();
    for name in &names {
        assert!(
            listed.contains(&name.as_str()),
            "{name} is in examples/panes/ but absent from EXAMPLE_MODS, so it cannot \
             be installed by name and a typo suggests nothing: {listed:?}"
        );
    }
    assert_eq!(
        listed.len(),
        names.len(),
        "and nothing is listed that is not there"
    );
}

#[test]
fn a_package_installs_its_pane_and_its_own_modules() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v0.3.1", "atlas");

    let report = install(&src);
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(report.json["outcome"], "installed", "{:?}", report.json);
    assert_eq!(report.json["version"], "v0.3.1", "{:?}", report.json);
    assert!(ui.join("mods/75_atlas.lua").is_file());
    assert!(
        ui.join("lib/atlas/util.lua").is_file(),
        "a package's shared module lands in a namespace of its own"
    );

    let spec = std::fs::read_to_string(ui.join("mods.toml")).expect("spec");
    assert!(spec.contains("mods/75_atlas.lua"), "{spec}");
    assert!(spec.contains("atlas"), "{spec}");
    let lock = std::fs::read_to_string(ui.join("mods.lock")).expect("lock");
    assert!(lock.contains("v0.3.1"), "{lock}");
    assert!(lock.contains("lib/atlas/util.lua"), "{lock}");

    let checked = run(Action::Check).expect("check runs");
    assert!(
        checked.json["loaded"].to_string().contains("atlas"),
        "{:?}",
        checked.json
    );
}

#[test]
fn installing_and_updating_say_what_the_mod_may_do() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    let pane = src.join("pane.lua");
    let declares = |names: &str| {
        let text = std::fs::read_to_string(&pane).expect("pane");
        let text = text.lines().filter(|line| !line.contains("capabilities"));
        let text: Vec<&str> = text.collect();
        let first = format!("return {{\n capabilities = {{ {names} }},");
        std::fs::write(&pane, text.join("\n").replacen("return {", &first, 1)).expect("pane");
    };
    declares("\"run\"");

    let installed = install(&src);

    assert_eq!(installed.json["capabilities"], json!(["run"]));
    let says = "it runs programs and reads their output";
    assert!(installed.human.contains(says), "{}", installed.human);

    declares("\"run\", \"files\"");
    let manifest = std::fs::read_to_string(src.join("mod.toml")).expect("manifest");
    std::fs::write(src.join("mod.toml"), manifest.replace("v1", "v2")).expect("manifest");
    let updated = run(Action::Update { name: None }).expect("update");

    assert_eq!(
        updated.json["entries"][0]["capabilities"],
        json!(["run", "files"]),
        "{}",
        updated.human
    );
    assert!(
        updated.human.contains("reads the files"),
        "{}",
        updated.human
    );
}

#[test]
fn a_turned_off_pane_leaves_the_capabilities_of_the_others_known() {
    let home = tempfile::tempdir().expect("tempdir");
    std::env::set_var("THURBOX_CONFIG_DIR", home.path().join("config"));
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    install(&src);
    let notes = ui.join("mods/76_atlas_notes.lua");
    thurbox::kernel::registry::Registry::load()
        .set_disabled(&notes.to_string_lossy(), true)
        .expect("turn off");

    multi_pane_package(home.path(), "atlas", "v2");
    let pane = src.join("main.lua");
    let text = std::fs::read_to_string(&pane).expect("pane");
    let declares = "return {\n capabilities = { \"run\" },";
    std::fs::write(&pane, text.replacen("return {", declares, 1)).expect("pane");
    let updated = run(Action::Update { name: None }).expect("update");

    let entry = &updated.json["entries"][0];
    assert_eq!(entry["capabilities"], json!(["run"]), "{}", updated.human);
    assert_eq!(
        entry["capabilities_unknown"],
        json!(["mods/76_atlas_notes.lua"])
    );
    for says in [
        "it runs programs and reads their output",
        "what mods/76_atlas_notes.lua may do is not known",
    ] {
        assert!(updated.human.contains(says), "{}", updated.human);
    }
}

#[test]
fn a_module_installed_by_itself_has_no_capabilities_to_report() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let module = home.path().join("notes.lua");
    std::fs::write(&module, "return {}\n").expect("write");

    let installed = run(Action::Install {
        src: module.display().to_string(),
        as_file: Some("lib/notes.lua".into()),
        pin: None,
    })
    .expect("install");

    assert!(!installed.human.contains("may do"), "{}", installed.human);
    assert_eq!(installed.json["capabilities"], json!([]));
    assert_eq!(installed.json["capabilities_unknown"], json!([]));
}

#[test]
fn installing_says_what_to_add_to_the_arrangement() {
    let home = tempfile::tempdir().expect("tempdir");
    let src = package(home.path(), "atlas", "v1", "atlas");
    let _ui = interface(home.path());

    let report = install(&src);
    let hint = report.json["placement_hint"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(hint.contains("atlas"), "names the slot: {hint}");
    assert!(
        hint.contains("slot = \"atlas\""),
        "and gives the line to add: {hint}"
    );
}

#[test]
fn a_single_lua_file_needs_a_destination_and_then_installs() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let loose = home.path().join("notes.lua");
    std::fs::write(
        &loose,
        "return { name = \"notes\", slot = \"center\", \
         render = function() return { kind = \"text\", text = \"notes\" } end }\n",
    )
    .expect("write");

    let refused = run(Action::Install {
        src: loose.display().to_string(),
        as_file: None,
        pin: None,
    });
    let error = refused.expect_err("should refuse");
    assert!(error.contains("--as"), "and says how to give one: {error}");

    let done = run(Action::Install {
        src: loose.display().to_string(),
        as_file: Some("mods/90_notes.lua".into()),
        pin: None,
    })
    .expect("install");
    assert!(done.failure.is_none(), "{:?}", done.json);
    assert!(ui.join("mods/90_notes.lua").is_file());
    assert_eq!(done.json["version"], "unpinned", "{:?}", done.json);
}

#[test]
fn a_destination_already_holding_an_unmanaged_file_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    let occupied = ui.join("mods/10_sessions.lua");
    let before = std::fs::read_to_string(&occupied).expect("read");

    let error = run(Action::Install {
        src: src.display().to_string(),
        as_file: Some("mods/10_sessions.lua".into()),
        pin: None,
    })
    .expect_err("should refuse");
    assert!(error.contains("10_sessions.lua"), "names the file: {error}");
    assert_eq!(
        std::fs::read_to_string(&occupied).expect("read"),
        before,
        "the existing file is left exactly as it was"
    );
    assert!(
        !ui.join("mods.toml").exists(),
        "and nothing is recorded either"
    );
}

#[test]
fn a_module_may_not_be_delivered_outside_its_own_namespace() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let theme = ui.join("lib/theme.lua");
    let before = std::fs::read_to_string(&theme).expect("read");

    let src = home.path().join("bad");
    std::fs::create_dir_all(&src).expect("mkdir");
    std::fs::write(
        src.join("mod.toml"),
        "name = \"bad\"\n\
         pane = { source = \"pane.lua\", path = \"mods/95_bad.lua\" }\n\
         [[module]]\n\
         source = \"theme.lua\"\n\
         path = \"lib/theme.lua\"\n",
    )
    .expect("manifest");
    std::fs::write(src.join("pane.lua"), "return {}\n").expect("pane");
    std::fs::write(src.join("theme.lua"), "return {}\n").expect("module");

    let error = run(Action::Install {
        src: src.display().to_string(),
        as_file: None,
        pin: None,
    })
    .expect_err("should refuse");
    assert!(error.contains("lib/bad/"), "names the namespace: {error}");
    assert_eq!(
        std::fs::read_to_string(&theme).expect("read"),
        before,
        "the shipped module is untouched"
    );
}

fn multi_pane_package(root: &Path, name: &str, version: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join("mod.toml"),
        format!(
            "name = \"{name}\"\n\
             description = \"two panes, one package\"\n\
             version = \"{version}\"\n\
             [[pane]]\n\
             source = \"main.lua\"\n\
             path = \"mods/75_{name}.lua\"\n\
             [[pane]]\n\
             source = \"notes.lua\"\n\
             path = \"mods/76_{name}_notes.lua\"\n\
             [[module]]\n\
             source = \"util.lua\"\n\
             path = \"lib/{name}/util.lua\"\n"
        ),
    )
    .expect("manifest");
    for (file, slot) in [
        ("main.lua", name.to_string()),
        ("notes.lua", format!("{name}_notes")),
    ] {
        std::fs::write(
            dir.join(file),
            format!(
                "local util = require(\"lib.{name}.util\")\n\
                 return {{\n\
                   name = \"{slot}\",\n\
                   slot = \"{slot}\",\n\
                   render = function(ctx)\n\
                     return {{ kind = \"text\", text = util.label(ctx.width) }}\n\
                   end,\n\
                 }}\n"
            ),
        )
        .expect("pane");
    }
    std::fs::write(
        dir.join("util.lua"),
        "local u = {}\nfunction u.label(w) return \"m \" .. tostring(w) end\nreturn u\n",
    )
    .expect("module");
    dir
}

#[test]
fn a_package_with_several_panes_installs_all_of_them() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v0.3.1");

    let report = install(&src);
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert!(
        ui.join("mods/75_atlas.lua").is_file(),
        "the first pane lands"
    );
    assert!(
        ui.join("mods/76_atlas_notes.lua").is_file(),
        "and so does the second — one install, not two"
    );
    assert!(ui.join("lib/atlas/util.lua").is_file(), "with their module");

    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    assert_eq!(lock.mods.len(), 1, "{lock:?}");
    let entry = &lock.mods[0];
    assert_eq!(entry.version, "v0.3.1");
    for file in [
        "mods/75_atlas.lua",
        "mods/76_atlas_notes.lua",
        "lib/atlas/util.lua",
    ] {
        assert!(entry.files.contains_key(file), "{file} recorded: {entry:?}");
    }

    let checked = run(Action::Check).expect("check runs");
    let loaded: Vec<&str> = checked.json["loaded"]
        .as_array()
        .expect("loaded is a list")
        .iter()
        .filter_map(|name| name.as_str())
        .collect();
    assert!(loaded.contains(&"atlas"), "{loaded:?}");
    assert!(loaded.contains(&"atlas_notes"), "{loaded:?}");
}

#[test]
fn a_singular_pane_manifest_installs_exactly_as_it_did() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v0.3.1", "atlas");

    let report = install(&src);
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(
        report.json["file"], "mods/75_atlas.lua",
        "{:?}",
        report.json
    );
    assert!(ui.join("mods/75_atlas.lua").is_file());

    let moved = package(home.path(), "beacon", "v1", "beacon");
    let done = run(Action::Install {
        src: moved.display().to_string(),
        as_file: Some("mods/88_beacon.lua".into()),
        pin: None,
    })
    .expect("install");
    assert!(done.failure.is_none(), "{:?}", done.json);
    assert!(
        ui.join("mods/88_beacon.lua").is_file(),
        "--as still redirects the one pane a singular manifest declares"
    );
    assert!(!ui.join("mods/75_beacon.lua").is_file());
}

#[test]
fn as_selects_which_pane_the_entry_is_keyed_on() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");

    let done = run(Action::Install {
        src: src.display().to_string(),
        as_file: Some("mods/76_atlas_notes.lua".into()),
        pin: None,
    })
    .expect("install");
    assert!(done.failure.is_none(), "{:?}", done.json);
    assert_eq!(
        done.json["file"], "mods/76_atlas_notes.lua",
        "the named pane is the one the spec entry is keyed on: {:?}",
        done.json
    );
    assert!(ui.join("mods/75_atlas.lua").is_file());
    assert!(ui.join("mods/76_atlas_notes.lua").is_file());

    let spec = std::fs::read_to_string(ui.join("mods.toml")).expect("spec");
    assert!(spec.contains("mods/76_atlas_notes.lua"), "{spec}");
}

#[test]
fn as_naming_no_declared_pane_is_refused_and_lists_them() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");

    let error = run(Action::Install {
        src: src.display().to_string(),
        as_file: Some("mods/90_elsewhere.lua".into()),
        pin: None,
    })
    .expect_err("should refuse");
    assert!(error.contains("mods/75_atlas.lua"), "{error}");
    assert!(error.contains("mods/76_atlas_notes.lua"), "{error}");
    assert!(
        !ui.join("mods.toml").exists(),
        "and nothing is recorded: {error}"
    );
}

#[test]
fn keying_an_installed_package_on_another_pane_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    install(&src);

    let error = run(Action::Install {
        src: src.display().to_string(),
        as_file: Some("mods/76_atlas_notes.lua".into()),
        pin: None,
    })
    .expect_err("should refuse");
    assert!(
        error.contains("mods/75_atlas.lua"),
        "names the owner: {error}"
    );
    let spec = thurbox::kernel::packages::read_spec(&ui).expect("spec");
    assert_eq!(spec.mods.len(), 1, "{spec:?}");

    let again = install(&src);
    assert!(again.failure.is_none(), "{:?}", again.json);
}

#[test]
fn syncing_a_spec_that_keys_one_package_twice_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    install(&src);
    let spec = std::fs::read_to_string(ui.join("mods.toml")).expect("spec");
    std::fs::write(
        ui.join("mods.toml"),
        format!(
            // A TOML literal string, so a Windows path's backslashes are not escapes.
            "{spec}\n[[mod]]\nsrc = '{}'\nfile = \"mods/76_atlas_notes.lua\"\n",
            src.display()
        ),
    )
    .expect("hand edit");

    let error = run(Action::Sync).expect_err("should refuse");
    assert!(
        error.contains("mods/75_atlas.lua"),
        "names the owner: {error}"
    );
    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    assert_eq!(lock.mods.len(), 1, "no second record: {lock:?}");
}

#[test]
fn rekeying_the_sole_entry_by_hand_then_updating_converges() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    install(&src);
    let spec = std::fs::read_to_string(ui.join("mods.toml")).expect("spec");
    std::fs::write(
        ui.join("mods.toml"),
        spec.replace("mods/75_atlas.lua", "mods/76_atlas_notes.lua"),
    )
    .expect("hand edit");

    let updated = run(Action::Update { name: None }).expect("update converges");
    assert!(updated.failure.is_none(), "{:?}", updated.json);
    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    assert_eq!(lock.mods.len(), 1, "{lock:?}");
    assert_eq!(lock.mods[0].file, "mods/76_atlas_notes.lua");
    assert!(ui.join("mods/75_atlas.lua").is_file());
    assert!(ui.join("mods/76_atlas_notes.lua").is_file());

    let synced = run(Action::Sync).expect("sync");
    assert_eq!(
        synced.json["entries"][0]["outcome"], "current",
        "{:?}",
        synced.json
    );
    assert!(ui.join("mods/75_atlas.lua").is_file());
}

#[test]
fn a_targeted_update_leaves_another_entrys_stale_record_alone() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "beacon", "v1", "beacon");
    install(&src);
    run(Action::Install {
        src: src.display().to_string(),
        as_file: Some("mods/88_beacon.lua".into()),
        pin: None,
    })
    .expect("second copy");
    let spec = std::fs::read_to_string(ui.join("mods.toml")).expect("spec");
    std::fs::write(
        ui.join("mods.toml"),
        spec.replace("mods/75_beacon.lua", "mods/77_beacon.lua"),
    )
    .expect("hand edit");

    let updated = run(Action::Update {
        name: Some("mods/88_beacon.lua".into()),
    })
    .expect("update runs");
    assert!(
        !updated.json.to_string().contains("removed"),
        "nothing of the other entry's is taken back: {:?}",
        updated.json
    );
    assert!(ui.join("mods/75_beacon.lua").is_file());
}

#[test]
fn a_targeted_update_leaves_a_live_entrys_old_record_alone() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    let manifest = std::fs::read_to_string(src.join("mod.toml")).expect("manifest");
    std::fs::write(
        src.join("mod.toml"),
        manifest.replace(
            "[[module]]",
            "[[pane]]\nsource = \"notes.lua\"\npath = \"mods/77_atlas_extra.lua\"\n[[module]]",
        ),
    )
    .expect("third pane");
    install(&src);
    let loose = home.path().join("extra.lua");
    std::fs::write(&loose, "return { name = \"extra\", slot = \"extra\" }\n").expect("loose");
    let spec = std::fs::read_to_string(ui.join("mods.toml")).expect("spec");
    std::fs::write(
        ui.join("mods.toml"),
        format!(
            "{}\n[[mod]]\nsrc = '{}'\nfile = \"mods/77_atlas_extra.lua\"\n",
            spec.replace("mods/75_atlas.lua", "mods/76_atlas_notes.lua"),
            loose.display()
        ),
    )
    .expect("hand edit");

    let _ = run(Action::Update {
        name: Some("mods/77_atlas_extra.lua".into()),
    });
    assert!(ui.join("mods/75_atlas.lua").is_file());
    assert!(
        ui.join("mods/76_atlas_notes.lua").is_file(),
        "the re-keyed entry's own pane is still installed"
    );
}

#[test]
fn the_legacy_placement_hint_is_about_the_keyed_pane() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    std::fs::write(
        src.join("main.lua"),
        "return { name = \"atlas\", slot = \"atlas\", floats = true, \
         render = function() return { kind = \"text\", text = \"a\" } end }\n",
    )
    .expect("floating pane");

    let report = install(&src);
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(report.json["file"], "mods/75_atlas.lua");
    assert!(
        report.json["placement_hint"].is_null(),
        "the keyed pane needs no hint: {:?}",
        report.json
    );
    assert!(
        report.json["placement_hints"]
            .to_string()
            .contains("atlas_notes"),
        "the second pane's hint is still reported: {:?}",
        report.json
    );
}

#[test]
fn removing_a_multi_pane_package_takes_back_every_pane() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    install(&src);

    run(Action::Remove {
        name: "atlas".into(),
    })
    .expect("remove runs");
    assert!(!ui.join("mods/75_atlas.lua").exists());
    assert!(
        !ui.join("mods/76_atlas_notes.lua").exists(),
        "one record covers both panes, so one removal takes both back"
    );
    assert!(!ui.join("lib/atlas/util.lua").exists());
}

#[test]
fn syncing_a_multi_pane_package_is_idempotent() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = multi_pane_package(home.path(), "atlas", "v1");
    install(&src);

    let synced = run(Action::Sync).expect("sync runs");
    assert!(synced.failure.is_none(), "{:?}", synced.json);
    assert_eq!(
        synced.json["entries"][0]["outcome"], "current",
        "a second run changes nothing: {:?}",
        synced.json
    );
    assert!(ui.join("mods/75_atlas.lua").is_file());
    assert!(ui.join("mods/76_atlas_notes.lua").is_file());
}

#[test]
fn syncing_an_agreeing_directory_changes_nothing() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    install(&src);

    let first = run(Action::Sync).expect("sync");
    assert_eq!(first.json["changed"], false, "{:?}", first.json);
    let again = run(Action::Sync).expect("sync");
    assert_eq!(again.json["changed"], false, "{:?}", again.json);
    assert_eq!(
        again.json["entries"][0]["outcome"], "current",
        "{:?}",
        again.json
    );
}

#[test]
fn syncing_installs_what_the_spec_lists_and_the_directory_lacks() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    install(&src);

    std::fs::remove_file(ui.join("mods/75_atlas.lua")).expect("remove");
    std::fs::remove_file(ui.join("lib/atlas/util.lua")).expect("remove");
    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    let mut fresh = thurbox::session::ModLock::default();
    for entry in lock.mods {
        fresh.record(thurbox::session::LockEntry {
            files: Default::default(),
            removed: Vec::new(),
            agent: None,
            ..entry
        });
    }
    thurbox::kernel::packages::write_lock(&ui, &fresh).expect("write");

    let report = run(Action::Sync).expect("sync");
    assert_eq!(report.json["changed"], true, "{:?}", report.json);
    assert!(ui.join("mods/75_atlas.lua").is_file());
    assert!(ui.join("lib/atlas/util.lua").is_file());
}

#[test]
fn syncing_takes_back_what_the_spec_no_longer_lists() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    install(&src);

    std::fs::write(ui.join("mods.toml"), "").expect("empty the spec");

    let report = run(Action::Sync).expect("sync");
    assert_eq!(
        report.json["entries"][0]["outcome"], "removed",
        "{:?}",
        report.json
    );
    assert!(!ui.join("mods/75_atlas.lua").exists());
    assert!(
        !ui.join("lib/atlas").exists(),
        "and the namespace it owned goes with it"
    );
    assert!(!report.human.contains("may do"), "{}", report.human);
}

#[test]
fn syncing_leaves_a_pane_the_spec_never_listed_alone() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let mine = ui.join("mods/90_mine.lua");
    std::fs::write(&mine, "return {}\n").expect("write");

    let report = run(Action::Sync).expect("sync");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert!(
        mine.is_file(),
        "a file nobody claimed is nobody's to remove"
    );
    assert!(
        !report.json["entries"].to_string().contains("90_mine"),
        "and it is not reported as a problem: {:?}",
        report.json
    );
}

#[test]
fn an_edit_to_an_installed_pane_survives_a_sync_and_is_reported() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    install(&src);

    let pane = ui.join("mods/75_atlas.lua");
    std::fs::write(&pane, "-- mine\nreturn {}\n").expect("edit");
    package(home.path(), "atlas", "v2", "atlas v2");

    let report = run(Action::Sync).expect("sync");
    assert_eq!(
        report.json["entries"][0]["outcome"], "kept",
        "{:?}",
        report.json
    );
    assert_eq!(
        std::fs::read_to_string(&pane).expect("read"),
        "-- mine\nreturn {}\n",
        "the edit is the user's to keep"
    );
}

#[test]
fn a_deleted_pane_is_not_silently_reinstalled() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    install(&src);
    std::fs::remove_file(ui.join("mods/75_atlas.lua")).expect("delete");

    for _ in 0..2 {
        let report = run(Action::Sync).expect("sync");
        assert_eq!(
            report.json["entries"][0]["outcome"], "deleted",
            "{:?}",
            report.json
        );
        assert!(
            !ui.join("mods/75_atlas.lua").exists(),
            "convergence must not undo a removal"
        );
    }
}

#[test]
fn updating_reports_the_version_it_came_from() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v0.3.1", "atlas");
    install(&src);

    let current = run(Action::Update { name: None }).expect("update");
    assert!(current.failure.is_none(), "{:?}", current.json);
    assert_eq!(current.json["moved"], 0, "{:?}", current.json);

    package(home.path(), "atlas", "v0.4.0", "atlas v2");
    let moved = run(Action::Update {
        name: Some("atlas".into()),
    })
    .expect("update");
    assert_eq!(moved.json["moved"], 1, "{:?}", moved.json);
    let entry = &moved.json["entries"][0];
    assert_eq!(entry["from"], "v0.3.1", "{entry}");
    assert_eq!(entry["version"], "v0.4.0", "{entry}");
    assert!(
        std::fs::read_to_string(ui.join("lib/atlas/util.lua"))
            .expect("read")
            .contains("atlas v2"),
        "and the files actually moved with it"
    );
    let _ = src;
}

#[test]
fn removing_works_without_the_source_and_refuses_an_unknown_name() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = package(home.path(), "atlas", "v1", "atlas");
    install(&src);

    std::fs::remove_dir_all(&src).expect("delete the source");

    let error = run(Action::Remove {
        name: "nope".into(),
    })
    .expect_err("should refuse");
    assert!(error.contains("nope"), "{error}");

    let removed = run(Action::Remove {
        name: "atlas".into(),
    })
    .expect("remove");
    assert!(removed.failure.is_none(), "{:?}", removed.json);
    assert!(!ui.join("mods/75_atlas.lua").exists());
    assert!(!ui.join("lib/atlas").exists());
    assert!(
        !std::fs::read_to_string(ui.join("mods.toml"))
            .expect("spec")
            .contains("75_atlas"),
        "its spec entry is gone"
    );
    assert!(
        !ui.join("mods.lock").exists(),
        "and so is its record — an empty lock leaves no file behind"
    );
    let checked = run(Action::Check).expect("check");
    assert!(checked.failure.is_none(), "{:?}", checked.json);
}

const NOT_UTF8_PAYLOAD: [u8; 4] = [0x00, 0xff, 0xfe, 0x01];

fn mod_repo(root: &Path, marker: &str) -> PathBuf {
    mod_repo_in(root, marker, "sha1")
}

fn mod_repo_in(root: &Path, marker: &str, object_format: &str) -> PathBuf {
    let repo = root.join("thurbox-widget");
    std::fs::create_dir_all(repo.join("mods")).expect("mkdir");
    std::fs::create_dir_all(repo.join("lib")).expect("mkdir");
    std::fs::create_dir_all(repo.join("bin")).expect("mkdir");

    std::fs::write(
        repo.join("mods/40_widget.lua"),
        "local util = require(\"thurbox-widget.lib.util\")\n\
         return {\n\
           name = \"widget\",\n\
           slot = \"widget\",\n\
           render = function(ctx)\n\
             local p = (thurbox and thurbox.platform) or {}\n\
             return { type = \"text\", text = util.label() .. \" \" .. tostring(p.os) }\n\
           end,\n\
         }\n",
    )
    .expect("pane");
    std::fs::write(
        repo.join("lib/util.lua"),
        format!("local u = {{}}\nfunction u.label() return \"{marker}\" end\nreturn u\n"),
    )
    .expect("module");
    std::fs::write(repo.join("bin/payload.bin"), NOT_UTF8_PAYLOAD).expect("payload");

    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            // A git hook exports these; unscrubbed, git acts on the real repository.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    };
    git(&[
        "init",
        "--initial-branch=main",
        &format!("--object-format={object_format}"),
    ]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "T"]);
    git(&["config", "commit.gpgsign", "false"]);
    // With tag.gpgsign set, git annotates every tag and demands a message for it.
    git(&["config", "tag.gpgsign", "false"]);
    git(&["add", "-A"]);
    git(&["commit", "-m", "seed"]);
    repo
}

// git ignores `--depth` on a plain local path; a Windows drive path needs `file:///`.
fn file_url(repo: &Path) -> String {
    let path = repo.display().to_string().replace('\\', "/");
    match path.starts_with('/') {
        true => format!("file://{path}"),
        false => format!("file:///{path}"),
    }
}

fn git_in(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit_more(repo: &Path, marker: &str) -> String {
    std::fs::write(
        repo.join("lib/util.lua"),
        format!("local u = {{}}\nfunction u.label() return \"{marker}\" end\nreturn u\n"),
    )
    .expect("module");
    git_in(repo, &["add", "-A"]);
    git_in(repo, &["commit", "-m", marker]);
    git_in(repo, &["rev-parse", "HEAD"])
}

#[test]
fn installing_at_a_commit_pin_checks_out_that_commit() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    let pinned = git_in(&repo, &["rev-parse", "HEAD"]);
    commit_more(&repo, "second");

    let report = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some(pinned.clone()),
    })
    .expect("install");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(report.json["version"], pinned);

    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("first"),
        "the working copy must be at the pin, not the tip"
    );
    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    assert_eq!(
        lock.entry("thurbox-widget/mods/40_widget.lua")
            .expect("recorded")
            .version,
        pinned
    );
}

#[test]
fn an_abbreviated_commit_pin_names_the_prefix_not_a_rebase() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    let short = git_in(&repo, &["rev-parse", "--short=8", "HEAD"]);

    let error = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some(short.clone()),
    })
    .expect_err("an abbreviated id cannot be obtained");

    assert!(
        error.contains(&short) && error.contains("abbreviated"),
        "the error names the pin and what is wrong with it: {error}"
    );
    assert!(
        !error.contains("rebased"),
        "and must not blame a rebase that did not happen: {error}"
    );
    assert!(
        !ui.join("thurbox-widget").exists(),
        "the clone it had to take back leaves nothing behind"
    );
    assert!(
        !thurbox::kernel::packages::spec_path(&ui).exists()
            && !thurbox::kernel::packages::lock_path(&ui).exists(),
        "and nothing is recorded"
    );
}

#[test]
fn a_hex_named_tag_pin_still_installs() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    git_in(&repo, &["tag", "20240115"]);
    let tagged = git_in(&repo, &["rev-parse", "HEAD"]);
    commit_more(&repo, "second");

    let report = run(Action::Install {
        src: format!("git+{}", file_url(&repo)),
        as_file: None,
        pin: Some("20240115".to_string()),
    })
    .expect("a hex-looking tag is a tag");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(report.json["version"], tagged);
    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("first"),
        "and the working copy is at the tag, not the tip"
    );
}

#[test]
fn installing_at_a_tag_pin_checks_out_the_tag() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    git_in(&repo, &["tag", "v1"]);
    let tagged = git_in(&repo, &["rev-parse", "HEAD"]);
    commit_more(&repo, "second");

    let report = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some("v1".to_string()),
    })
    .expect("install");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(report.json["version"], tagged);
    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("first"),
        "the working copy must be at the tag, not the tip"
    );
}

#[test]
fn installing_at_a_sha256_commit_pin_checks_out_that_commit() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo_in(home.path(), "first", "sha256");
    let pinned = git_in(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(pinned.len(), 64, "a sha256 object id: {pinned}");
    commit_more(&repo, "second");

    let report = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some(pinned.clone()),
    })
    .expect("install");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(report.json["version"], pinned);
    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("first"),
        "the working copy must be at the pin, not the tip"
    );
}

#[test]
fn a_commit_pinned_spec_reproduces_on_a_fresh_machine() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    let pinned = git_in(&repo, &["rev-parse", "HEAD"]);
    commit_more(&repo, "second");
    run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some(pinned.clone()),
    })
    .expect("install");

    std::fs::remove_dir_all(ui.join("thurbox-widget")).expect("remove");
    let fresh = run(Action::Sync).expect("sync");
    assert_eq!(fresh.json["entries"][0]["outcome"], "installed");
    assert_eq!(fresh.json["entries"][0]["version"], pinned);
    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("first"),
        "a spec that reproduces the branch tip reproduces nothing"
    );
}

#[test]
fn advancing_a_commit_pinned_entry_holds_its_pin() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    let pinned = git_in(&repo, &["rev-parse", "HEAD"]);
    run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some(pinned.clone()),
    })
    .expect("install");
    commit_more(&repo, "second");

    let report = run(Action::Update {
        name: Some("40_widget".into()),
    })
    .expect("update");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(
        report.json["entries"][0]["outcome"], "current",
        "a pinned entry does not advance: {:?}",
        report.json
    );
    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("first"),
        "and its bytes stay at the pin"
    );
}

#[test]
fn advancing_a_branch_pinned_entry_follows_the_branch() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "first");
    run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: Some("main".to_string()),
    })
    .expect("install");
    let moved = commit_more(&repo, "second");

    let report = run(Action::Update {
        name: Some("40_widget".into()),
    })
    .expect("update");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert_eq!(
        report.json["entries"][0]["outcome"], "updated",
        "a branch pin follows its branch: {:?}",
        report.json
    );
    assert_eq!(report.json["entries"][0]["version"], moved);
    assert!(
        std::fs::read_to_string(ui.join("thurbox-widget/lib/util.lua"))
            .expect("module")
            .contains("second"),
        "reporting an update while the bytes stay put is the worst of both"
    );
}

#[test]
fn a_clone_that_fails_leaves_nothing_behind() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");

    for pin in [
        None,
        Some("0123456789abcdef0123456789abcdef01234567".to_string()),
    ] {
        let src = match &pin {
            None => format!("git+{}", home.path().join("no-such-repo").display()),
            Some(_) => format!("git+{}", repo.display()),
        };
        let pinned = pin.is_some();
        let report = run(Action::Install {
            src,
            as_file: None,
            pin,
        });
        let error = report.expect_err("the install must fail");

        match pinned {
            true => assert!(
                error.contains("cloned, but commit") && error.contains("rebased"),
                "a missing commit must not read as a failed clone: {error}"
            ),
            false => assert!(
                error.contains("clone failed"),
                "and a failed clone must say so: {error}"
            ),
        }

        assert!(
            !ui.join("thurbox-widget").exists() && !ui.join("no-such-repo").exists(),
            "no working copy, whole or partial"
        );
        assert!(
            !thurbox::kernel::packages::spec_path(&ui).exists(),
            "no spec entry"
        );
        assert!(
            !thurbox::kernel::packages::lock_path(&ui).exists(),
            "no record"
        );
    }
}

#[test]
fn installing_a_repository_delivers_its_payload_and_loads_its_pane() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");

    let report = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect("install runs");
    assert!(report.failure.is_none(), "{:?}", report.json);

    assert!(ui.join("thurbox-widget/mods/40_widget.lua").is_file());
    assert!(ui.join("thurbox-widget/lib/util.lua").is_file());
    assert_eq!(
        std::fs::read(ui.join("thurbox-widget/bin/payload.bin")).expect("read"),
        NOT_UTF8_PAYLOAD,
        "the bytes survive — this is what the text fetch path cannot do"
    );
    assert!(
        ui.join("thurbox-widget/.git").exists(),
        "the clone keeps its .git, which is what makes update a fetch"
    );

    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    let entry = lock
        .entry("thurbox-widget/mods/40_widget.lua")
        .expect("recorded");
    assert_eq!(
        entry.version.len(),
        40,
        "the lock records a full commit id, not the moving ref: {}",
        entry.version
    );

    let checked = run(Action::Check).expect("check runs");
    assert!(
        checked.json["loaded"].to_string().contains("widget"),
        "{:?}",
        checked.json
    );

    let listing = run(Action::List).expect("list runs");
    let row = listing.json["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|row| row["file"] == "thurbox-widget/mods/40_widget.lua")
        .cloned()
        .unwrap_or_else(|| panic!("the pane must be listed: {:?}", listing.json));
    assert_eq!(row["source"], "installed", "{row}");
    assert!(
        !listing.json["files"].to_string().contains("payload.bin"),
        "a repository's assets are not interface files"
    );
}

#[test]
fn an_edit_inside_a_working_copy_survives_sync_and_update() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");
    run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect("install");

    let pane = ui.join("thurbox-widget/mods/40_widget.lua");
    std::fs::write(&pane, "-- mine\nreturn {}\n").expect("edit");

    for action in [
        Action::Sync,
        Action::Update {
            name: Some("40_widget".into()),
        },
    ] {
        let report = run(action).expect("runs");
        assert!(report.failure.is_none(), "{:?}", report.json);
        assert_eq!(
            report.json["entries"][0]["outcome"], "kept",
            "a dirty working copy is reported as kept: {:?}",
            report.json
        );
        assert_eq!(
            std::fs::read_to_string(&pane).expect("read"),
            "-- mine\nreturn {}\n",
            "and is never moved"
        );
    }
}

#[test]
fn syncing_a_repository_entry_is_idempotent_and_clones_what_is_missing() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");
    run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect("install");

    let again = run(Action::Sync).expect("sync");
    assert_eq!(
        again.json["entries"][0]["outcome"], "current",
        "{:?}",
        again.json
    );
    assert_eq!(again.json["changed"], false, "{:?}", again.json);

    std::fs::remove_dir_all(ui.join("thurbox-widget")).expect("remove");
    let fresh = run(Action::Sync).expect("sync");
    assert_eq!(
        fresh.json["entries"][0]["outcome"], "installed",
        "a spec that cannot be applied on a fresh machine defeats the lock: {:?}",
        fresh.json
    );
    assert!(ui.join("thurbox-widget/bin/payload.bin").is_file());
}

#[test]
fn removing_a_repository_takes_the_whole_working_copy() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");
    run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect("install");

    std::fs::remove_dir_all(&repo).expect("delete the source");
    let removed = run(Action::Remove {
        name: "40_widget".into(),
    })
    .expect("remove");
    assert!(removed.failure.is_none(), "{:?}", removed.json);
    assert!(
        !ui.join("thurbox-widget").exists(),
        "the directory and its .git go together, not just the files the lock named"
    );
    assert!(!ui.join("mods.lock").exists());
    let checked = run(Action::Check).expect("check");
    assert!(checked.failure.is_none(), "{:?}", checked.json);
}

#[test]
fn a_cloned_repository_takes_its_pane_from_its_own_manifest() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");

    std::fs::write(
        repo.join("mods/50_extra.lua"),
        "return { name = \"extra\", slot = \"extra\", render = function() return \"\" end }\n",
    )
    .expect("second pane");
    std::fs::write(
        repo.join("mod.toml"),
        "name = \"widget\"\n\
         pane = { source = \"mods/40_widget.lua\", path = \"mods/40_widget.lua\" }\n\
         [[module]]\n\
         source = \"lib/util.lua\"\n\
         path = \"lib/util.lua\"\n",
    )
    .expect("manifest");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .expect("git");
    };
    git(&["add", "-A"]);
    git(&["commit", "-m", "manifest"]);

    let report = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect("install runs");
    assert!(
        report.failure.is_none(),
        "the manifest resolves what auto-detection could not: {:?}",
        report.json
    );
    assert_eq!(
        report.json["file"], "thurbox-widget/mods/40_widget.lua",
        "{:?}",
        report.json
    );
    let checked = run(Action::Check).expect("check runs");
    let loaded = checked.json["loaded"].to_string();
    assert!(loaded.contains("widget"), "{loaded}");
    assert!(!loaded.contains("extra"), "{loaded}");
}

#[test]
fn a_cloned_repository_declaring_several_panes_asks_which_to_load() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");
    std::fs::write(
        repo.join("mods/50_extra.lua"),
        "return { name = \"extra\", slot = \"extra\", render = function() return \"\" end }\n",
    )
    .expect("second pane");
    std::fs::write(
        repo.join("mod.toml"),
        "name = \"widget\"\n\
         [[pane]]\nsource = \"mods/40_widget.lua\"\npath = \"mods/40_widget.lua\"\n\
         [[pane]]\nsource = \"mods/50_extra.lua\"\npath = \"mods/50_extra.lua\"\n",
    )
    .expect("manifest");
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "manifest"]);

    let error = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect_err("several panes is not one entry point");
    assert!(error.contains("mods/40_widget.lua"), "{error}");
    assert!(error.contains("mods/50_extra.lua"), "{error}");
    assert!(error.contains("--as"), "and says how to choose: {error}");

    let chosen = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: Some("mods/50_extra.lua".into()),
        pin: None,
    })
    .expect("install with --as");
    assert!(chosen.failure.is_none(), "{:?}", chosen.json);
    assert_eq!(chosen.json["file"], "thurbox-widget/mods/50_extra.lua");
}

#[test]
fn a_cloned_repository_with_a_malformed_second_pane_still_asks() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");
    std::fs::write(
        repo.join("mod.toml"),
        "name = \"widget\"\n\
         [[pane]]\nsource = \"mods/40_widget.lua\"\npath = \"mods/40_widget.lua\"\n\
         [[pane]]\npath = \"mods/50_extra.lua\"\n",
    )
    .expect("manifest");
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "manifest"]);

    let error = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect_err("two declarations are not one entry point");
    assert!(error.contains("2 panes"), "{error}");
    assert!(error.contains("--as"), "{error}");
}

#[test]
fn a_repository_with_several_panes_and_no_manifest_says_so() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let repo = mod_repo(home.path(), "widget");
    std::fs::write(
        repo.join("mods/50_extra.lua"),
        "return { name = \"extra\", slot = \"extra\", render = function() return \"\" end }\n",
    )
    .expect("second pane");
    for args in [vec!["add", "-A"], vec!["commit", "-m", "two"]] {
        std::process::Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .expect("git");
    }

    let error = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect_err("should refuse");
    assert!(
        error.contains("40_widget.lua"),
        "lists what it found: {error}"
    );
    assert!(error.contains("50_extra.lua"), "{error}");
    assert!(
        error.contains("--as"),
        "and says how to resolve it: {error}"
    );
}

#[test]
fn a_repository_read_through_plugin_toml_says_so() {
    let home = tempfile::tempdir().expect("tempdir");
    interface(home.path());
    let repo = mod_repo(home.path(), "first");
    std::fs::write(
        repo.join("plugin.toml"),
        "name = \"thurbox-widget\"\n\
         pane = { source = \"mods/40_widget.lua\", path = \"mods/40_widget.lua\" }\n",
    )
    .expect("manifest");
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "manifest"]);

    let report = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect("install");
    assert!(report.failure.is_none(), "{:?}", report.json);
    assert!(
        report.json["legacy_manifest"]
            .as_str()
            .is_some_and(|note| note.contains("plugin.toml")),
        "{:?}",
        report.json
    );
}

#[test]
fn an_invalid_plugin_toml_is_named_in_its_error() {
    let home = tempfile::tempdir().expect("tempdir");
    interface(home.path());
    let package = home.path().join("broken");
    std::fs::create_dir_all(&package).expect("mkdir");
    std::fs::write(
        package.join("plugin.toml"),
        "name = \"\"\npane = { source = \"a.lua\", path = \"plugins/50_a.lua\" }\n",
    )
    .expect("manifest");
    std::fs::write(package.join("a.lua"), "return {}\n").expect("pane");

    let error = run(Action::Install {
        src: package.display().to_string(),
        as_file: None,
        pin: None,
    })
    .expect_err("an invalid manifest is refused");
    assert!(error.contains("plugin.toml: name is empty"), "{error}");
    assert!(!error.contains("mod.toml"), "{error}");
}

fn pane(name: &str) -> String {
    format!(
        "return {{\n\
           name = \"{name}\",\n\
           slot = \"{name}\",\n\
           floats = true,\n\
           render = function() return {{ kind = \"text\", text = \"{name}\" }} end,\n\
         }}\n"
    )
}

fn recipe(name: &str) -> String {
    format!(
        "# {name}\n\n\
         ## Interface\n\nSetting `{name}.accounts`: a list of account names.\n\n\
         ## Remove\n\nClear any setting you filled from `{name}`.\n"
    )
}

fn accounts_package(root: &Path) -> PathBuf {
    let dir = root.join("ledger");
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join("mod.toml"),
        "name = \"ledger\"\n\
         version = \"v1.0.0\"\n\
         pane = { source = \"pane.lua\", path = \"mods/70_ledger.lua\" }\n\
         [agent]\n\
         recipe = \"RECIPE.md\"\n\
         provides = [\"accounts\"]\n",
    )
    .expect("manifest");
    std::fs::write(dir.join("pane.lua"), pane("ledger")).expect("pane");
    std::fs::write(dir.join("RECIPE.md"), recipe("ledger")).expect("recipe");
    dir
}

const GIT_LOCATION: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
];

fn git(repo: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    for var in GIT_LOCATION {
        command.env_remove(var);
    }
    let status = command.args(args).current_dir(repo).status().expect("git");
    assert!(status.success(), "git {args:?}");
}

fn quota_repository(root: &Path) -> PathBuf {
    quota_repository_with(root, "accepts = [\"accounts\"]", true)
}

fn quota_repository_with(root: &Path, agent: &str, ships_recipe: bool) -> PathBuf {
    let repo = root.join("src").join("thurbox-quota");
    std::fs::create_dir_all(repo.join("mods")).expect("mkdir");
    std::fs::write(
        repo.join("mod.toml"),
        "name = \"quota\"\n\
         pane = { source = \"mods/71_quota.lua\", path = \"mods/71_quota.lua\" }\n\
         [agent]\n\
         recipe = \"RECIPE.md\"\n"
            .to_string()
            + agent
            + "\n",
    )
    .expect("manifest");
    std::fs::write(repo.join("mods/71_quota.lua"), pane("quota")).expect("pane");
    if ships_recipe {
        std::fs::write(repo.join("RECIPE.md"), recipe("quota")).expect("recipe");
    }
    git(&repo, &["init", "--initial-branch=main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "seed"]);
    repo
}

fn install_reporting(src: String) -> Value {
    let report = run(Action::Install {
        src,
        as_file: None,
        pin: None,
    })
    .expect("install runs");
    assert!(report.failure.is_none(), "{:?}", report.json);
    report.json
}

#[test]
fn installing_a_mod_shows_its_recipe_and_which_installed_mods_share_its_topics() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let provider = install_reporting(accounts_package(home.path()).display().to_string());

    assert_eq!(provider["agent"]["provides"], json!(["accounts"]));
    assert_eq!(
        provider["agent"]["matches"],
        json!([{ "topic": "accounts", "provided_by": [], "accepted_by": [] }]),
        "nothing else is installed yet"
    );
    let copy = provider["agent"]["recipe"].as_str().expect("a recipe path");
    assert_eq!(
        std::fs::read_to_string(ui.join(copy)).expect("the recipe is kept"),
        recipe("ledger"),
        "a package fetched file by file keeps its recipe in the interface directory"
    );

    let repo = quota_repository(home.path());
    let accepter = install_reporting(format!("git+{}", repo.display()));
    assert_eq!(
        accepter["agent"]["recipe"], "thurbox-quota/RECIPE.md",
        "a cloned mod's recipe is read where it is"
    );
    assert_eq!(accepter["agent"]["text"], recipe("quota"));
    assert_eq!(
        accepter["agent"]["matches"],
        json!([{ "topic": "accounts", "provided_by": ["ledger"], "accepted_by": [] }]),
        "thurbox names the other mod; neither mod named it"
    );

    let checked = run(Action::Check).expect("check");
    assert!(checked.failure.is_none(), "{:?}", checked.json);
}

#[test]
fn mod_guide_lists_every_installed_mods_topics_and_matches() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    install_reporting(accounts_package(home.path()).display().to_string());
    install_reporting(format!("git+{}", quota_repository(home.path()).display()));

    let guide = run(Action::Guide { name: None }).expect("guide runs");
    assert!(guide.failure.is_none(), "{:?}", guide.json);
    let mods = guide.json["mods"].as_array().expect("mods");
    let ledger = mods
        .iter()
        .find(|row| row["name"] == "ledger")
        .expect("ledger is listed");
    assert_eq!(
        ledger["matches"],
        json!([{ "topic": "accounts", "provided_by": [], "accepted_by": ["quota"] }])
    );
    assert!(guide.human.contains("accounts"), "{}", guide.human);

    let one = run(Action::Guide {
        name: Some("quota".into()),
    })
    .expect("guide runs");
    assert_eq!(one.json["mods"][0]["text"], recipe("quota"));
    assert!(one.human.contains("## Remove"), "{}", one.human);
}

fn cloned_mod(root: &Path, dir: &str, name: &str, pane_file: &str) -> PathBuf {
    let repo = root.join("src").join(dir);
    std::fs::create_dir_all(repo.join("mods")).expect("mkdir");
    std::fs::write(
        repo.join("mod.toml"),
        format!(
            "name = \"{name}\"\n\
             pane = {{ source = \"{pane_file}\", path = \"{pane_file}\" }}\n\
             [agent]\n\
             recipe = \"RECIPE.md\"\n\
             provides = [\"accounts\"]\n"
        ),
    )
    .expect("manifest");
    std::fs::write(repo.join(pane_file), pane(name)).expect("pane");
    std::fs::write(repo.join("RECIPE.md"), recipe(name)).expect("recipe");
    git(&repo, &["init", "--initial-branch=main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "seed"]);
    repo
}

fn rail_repository(root: &Path) -> PathBuf {
    cloned_mod(root, "thurbox-zen-rail", "zen-rail", "mods/56_zen_rail.lua")
}

#[test]
fn mod_commands_name_a_cloned_mod_as_its_manifest_does() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let installed = install_reporting(format!("git+{}", rail_repository(home.path()).display()));
    assert_eq!(installed["name"], "zen-rail");
    install_reporting(format!("git+{}", quota_repository(home.path()).display()));

    let guide = run(Action::Guide { name: None }).expect("guide runs");
    assert!(guide.failure.is_none(), "{:?}", guide.json);
    let names: Vec<&str> = guide.json["mods"]
        .as_array()
        .expect("mods")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(names.contains(&"zen-rail"), "{names:?}");
    assert!(!names.contains(&"zen_rail"), "{names:?}");
    let quota = guide.json["mods"]
        .as_array()
        .expect("mods")
        .iter()
        .find(|row| row["name"] == "quota")
        .expect("quota is listed");
    assert_eq!(
        quota["matches"],
        json!([{ "topic": "accounts", "provided_by": ["zen-rail"], "accepted_by": [] }])
    );
    assert!(
        guide.human.contains("zen-rail  provides"),
        "{}",
        guide.human
    );

    let one = run(Action::Guide {
        name: Some("zen-rail".into()),
    })
    .expect("guide runs");
    assert!(one.failure.is_none(), "{:?}", one.json);
    assert_eq!(one.json["mods"][0]["name"], "zen-rail");
    assert_eq!(one.json["mods"][0]["text"], recipe("zen-rail"));

    let by_old_name = run(Action::Guide {
        name: Some("zen_rail".into()),
    })
    .expect("the entry name still answers");
    assert_eq!(by_old_name.json["mods"][0]["name"], "zen-rail");

    let updated = run(Action::Update {
        name: Some("zen-rail".into()),
    })
    .expect("update runs");
    assert!(updated.failure.is_none(), "{:?}", updated.json);
    assert_eq!(updated.json["entries"][0]["name"], "zen-rail");

    let removed = run(Action::Remove {
        name: "zen-rail".into(),
    })
    .expect("remove runs");
    assert!(removed.failure.is_none(), "{:?}", removed.json);
    assert!(removed.human.contains("## Remove"), "{}", removed.human);
    assert_eq!(removed.json["name"], "zen-rail");
}

#[test]
fn mod_list_gives_a_cloned_mods_entry_its_manifest_name() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    install_reporting(format!("git+{}", rail_repository(home.path()).display()));

    let listing = run(Action::List).expect("list runs");
    let row = listing.json["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|row| row["file"] == "thurbox-zen-rail/mods/56_zen_rail.lua")
        .expect("the rail is listed");
    assert_eq!(row["entry"], "zen-rail");
}

#[test]
fn a_name_an_entry_shares_with_a_cloned_mods_declared_name_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install_reporting(
        ledger_named(home.path(), "plain", "quota", "mods/50_quota.lua", "")
            .display()
            .to_string(),
    );
    install_reporting(format!(
        "git+{}",
        cloned_mod(
            home.path(),
            "thurbox-quota-plus",
            "quota",
            "mods/56_plus.lua"
        )
        .display()
    ));

    let error = run(Action::Remove {
        name: "quota".into(),
    })
    .expect_err("an ambiguous name is refused");
    assert!(error.contains("mods/50_quota.lua"), "{error}");
    assert!(
        error.contains("thurbox-quota-plus/mods/56_plus.lua"),
        "{error}"
    );
    assert!(ui.join("mods/50_quota.lua").is_file());
    assert!(ui.join("thurbox-quota-plus/mod.toml").is_file());

    let removed = run(Action::Remove {
        name: "mods/50_quota.lua".into(),
    })
    .expect("a file names one entry");
    assert_eq!(removed.json["file"], "mods/50_quota.lua");
    assert!(!ui.join("mods/50_quota.lua").exists());
    assert!(ui.join("thurbox-quota-plus/mod.toml").is_file());
}

#[test]
fn a_file_names_its_entry_even_when_a_manifest_declares_that_name() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install_reporting(
        ledger_named(home.path(), "plain", "quota", "mods/50_quota.lua", "")
            .display()
            .to_string(),
    );
    install_reporting(format!(
        "git+{}",
        cloned_mod(
            home.path(),
            "thurbox-odd",
            "mods/50_quota.lua",
            "mods/56_odd.lua"
        )
        .display()
    ));

    let removed = run(Action::Remove {
        name: "mods/50_quota.lua".into(),
    })
    .expect("remove runs");
    assert_eq!(removed.json["file"], "mods/50_quota.lua");
    assert!(ui.join("thurbox-odd/mod.toml").is_file());
}

#[test]
fn a_cloned_mods_pane_stem_shared_with_another_declared_name_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install_reporting(format!(
        "git+{}",
        cloned_mod(home.path(), "thurbox-a", "quota-plus", "mods/56_quota.lua").display()
    ));
    install_reporting(format!(
        "git+{}",
        cloned_mod(home.path(), "thurbox-b", "quota", "mods/20_b.lua").display()
    ));

    let error = run(Action::Remove {
        name: "quota".into(),
    })
    .expect_err("an ambiguous name is refused");
    assert!(error.contains("thurbox-a/mods/56_quota.lua"), "{error}");
    assert!(ui.join("thurbox-a/mod.toml").is_file());
    assert!(ui.join("thurbox-b/mod.toml").is_file());
}

#[test]
fn a_resolved_file_acts_on_its_own_entry_not_one_whose_src_spells_it() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install_reporting(
        ledger_named(home.path(), "plain", "copy", "mods/90_copy.lua", "")
            .display()
            .to_string(),
    );
    install_reporting(format!("git+{}", rail_repository(home.path()).display()));
    let spec_path = ui.join("mods.toml");
    let spec = std::fs::read_to_string(&spec_path).expect("spec");
    let plain_src = home.path().join("plain").display().to_string();
    std::fs::write(
        &spec_path,
        spec.replace(&plain_src, "thurbox-zen-rail/mods/56_zen_rail.lua"),
    )
    .expect("hand-edit the spec");

    let removed = run(Action::Remove {
        name: "zen-rail".into(),
    })
    .expect("remove runs");
    assert_eq!(
        removed.json["file"], "thurbox-zen-rail/mods/56_zen_rail.lua",
        "{:?}",
        removed.json
    );
    assert!(ui.join("mods/90_copy.lua").is_file());
}

#[test]
fn a_cloned_mod_written_with_backslashes_keeps_its_manifest_name() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install_reporting(format!("git+{}", rail_repository(home.path()).display()));
    for file in ["mods.toml", "mods.lock"] {
        let path = ui.join(file);
        let text = std::fs::read_to_string(&path).expect("read");
        std::fs::write(
            &path,
            text.replace(
                "\"thurbox-zen-rail/mods/56_zen_rail.lua\"",
                "'thurbox-zen-rail\\mods\\56_zen_rail.lua'",
            ),
        )
        .expect("write");
    }

    let guide = run(Action::Guide { name: None }).expect("guide runs");
    assert_eq!(
        guide.json["mods"][0]["name"], "zen-rail",
        "{:?}",
        guide.json
    );
}

#[test]
fn a_name_two_cloned_mods_declare_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    for (dir, pane_file) in [
        ("thurbox-a", "mods/10_a.lua"),
        ("thurbox-b", "mods/20_b.lua"),
    ] {
        install_reporting(format!(
            "git+{}",
            cloned_mod(home.path(), dir, "twin", pane_file).display()
        ));
    }

    let error = run(Action::Remove {
        name: "twin".into(),
    })
    .expect_err("an ambiguous name is refused");
    assert!(error.contains("thurbox-a/mods/10_a.lua"), "{error}");
    assert!(error.contains("thurbox-b/mods/20_b.lua"), "{error}");
    assert!(ui.join("thurbox-a/mod.toml").is_file());
    assert!(ui.join("thurbox-b/mod.toml").is_file());
}

#[test]
fn removing_a_mod_shows_its_recipe_after_its_files_are_gone() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install_reporting(accounts_package(home.path()).display().to_string());
    install_reporting(format!("git+{}", quota_repository(home.path()).display()));

    let removed = run(Action::Remove {
        name: "quota".into(),
    })
    .expect("remove runs");
    assert!(removed.failure.is_none(), "{:?}", removed.json);
    assert!(!ui.join("thurbox-quota").exists());
    assert_eq!(removed.json["agent"]["text"], recipe("quota"));
    assert!(
        removed.human.contains("Clear any setting you filled"),
        "the recipe is printed, since its file is gone: {}",
        removed.human
    );

    let removed = run(Action::Remove {
        name: "ledger".into(),
    })
    .expect("remove runs");
    assert_eq!(removed.json["agent"]["text"], recipe("ledger"));
    assert!(
        !ui.join("recipes").exists(),
        "the kept recipe goes with its mod"
    );
}

#[test]
fn removing_a_provider_names_the_mods_that_accepted_its_topic() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    install_reporting(accounts_package(home.path()).display().to_string());
    install_reporting(format!("git+{}", quota_repository(home.path()).display()));

    let removed = run(Action::Remove {
        name: "ledger".into(),
    })
    .expect("remove runs");
    assert_eq!(
        removed.json["agent"]["matches"],
        json!([{ "topic": "accounts", "provided_by": [], "accepted_by": ["quota"] }])
    );
    assert!(
        removed.human.contains("quota"),
        "the agent is told which mod may hold a setting it filled: {}",
        removed.human
    );
}

#[test]
fn updating_a_mod_shows_its_recipe_again() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let repo = quota_repository(home.path());
    install_reporting(format!("git+{}", repo.display()));
    std::fs::write(repo.join("RECIPE.md"), recipe("quota") + "\nNew in v2.\n").expect("recipe");
    git(&repo, &["commit", "-am", "v2"]);

    let updated = run(Action::Update { name: None }).expect("update runs");
    assert!(updated.failure.is_none(), "{:?}", updated.json);
    let entry = &updated.json["entries"][0];
    assert_eq!(entry["outcome"], "updated");
    assert_eq!(entry["agent"]["recipe"], "thurbox-quota/RECIPE.md");
    assert!(
        updated.human.contains("RECIPE.md"),
        "an update says where to read what changed: {}",
        updated.human
    );
}

#[test]
fn a_mod_without_an_agent_table_reports_none() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let dir = home.path().join("plain");
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join("mod.toml"),
        "name = \"plain\"\npane = { source = \"pane.lua\", path = \"mods/72_plain.lua\" }\n",
    )
    .expect("manifest");
    std::fs::write(dir.join("pane.lua"), pane("plain")).expect("pane");

    let installed = install_reporting(dir.display().to_string());
    assert_eq!(installed["agent"], Value::Null);
    assert!(!installed.to_string().contains("recipe"));
}

#[test]
fn every_distributed_package_ships_a_recipe() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/panes");
    for (name, _) in thurbox::kernel::packages::EXAMPLE_MODS {
        let text = std::fs::read_to_string(root.join(name).join("mod.toml")).expect("mod.toml");
        let manifest = thurbox::session::PackageManifest::parse(&text).expect("parses");
        let agent = manifest
            .agent
            .unwrap_or_else(|| panic!("{name} has no [agent] table"));
        let recipe = agent.recipe.expect("a recipe");
        let text = std::fs::read_to_string(root.join(name).join(&recipe)).expect("the recipe");
        for section in ["## Interface", "## Setup", "## Integration", "## Remove"] {
            assert!(text.contains(section), "{name}'s {recipe} lacks {section}");
        }
    }
}

#[test]
fn a_new_mod_is_told_where_its_recipe_would_go() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let created = run(Action::New {
        name: "notes".into(),
    })
    .expect("new runs");
    assert!(created.failure.is_none(), "{:?}", created.json);
    assert!(created.human.contains("RECIPE.md"), "{}", created.human);
}

fn ledger_named(root: &Path, dir: &str, name: &str, pane_file: &str, agent: &str) -> PathBuf {
    let dir = root.join(dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        dir.join("mod.toml"),
        format!(
            "name = \"{name}\"\n\
             pane = {{ source = \"pane.lua\", path = \"{pane_file}\" }}\n\
             {agent}\n"
        ),
    )
    .expect("manifest");
    std::fs::write(dir.join("pane.lua"), pane(name)).expect("pane");
    std::fs::write(dir.join("RECIPE.md"), recipe(name)).expect("recipe");
    dir
}

#[test]
fn a_recipe_the_package_does_not_ship_fails_the_install_and_writes_nothing() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = ledger_named(
        home.path(),
        "ledger",
        "ledger",
        "mods/70_ledger.lua",
        "[agent]\nrecipe = \"MISSING.md\"",
    );

    let error = run(Action::Install {
        src: src.display().to_string(),
        as_file: None,
        pin: None,
    })
    .expect_err("a declared recipe that is absent is refused");
    assert!(error.contains("MISSING.md"), "{error}");
    assert!(
        !ui.join("mods/70_ledger.lua").exists(),
        "nothing is delivered before the recipe is fetched"
    );
    assert!(!ui.join("mods.toml").exists());
}

#[test]
fn an_update_that_drops_the_agent_table_deletes_the_kept_recipe() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = accounts_package(home.path());
    let installed = install_reporting(src.display().to_string());
    let kept = ui.join(installed["agent"]["recipe"].as_str().expect("recipe"));
    assert!(kept.is_file());

    std::fs::write(src.join("RECIPE.md"), recipe("ledger") + "\nv2\n").expect("recipe");
    let updated = run(Action::Update { name: None }).expect("update runs");
    assert_eq!(
        updated.json["entries"][0]["agent"]["recipe"],
        installed["agent"]["recipe"]
    );
    assert!(std::fs::read_to_string(&kept)
        .expect("kept")
        .ends_with("v2\n"));

    std::fs::write(
        src.join("mod.toml"),
        "name = \"ledger\"\npane = { source = \"pane.lua\", path = \"mods/70_ledger.lua\" }\n",
    )
    .expect("manifest");
    let updated = run(Action::Update { name: None }).expect("update runs");
    assert_eq!(updated.json["entries"][0]["agent"], Value::Null);
    assert!(
        !kept.exists(),
        "a recipe the package dropped is not left behind"
    );
}

#[test]
fn two_packages_with_one_name_keep_a_recipe_each() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let agent = "[agent]\nrecipe = \"RECIPE.md\"";
    let first = install_reporting(
        ledger_named(home.path(), "a", "notes", "mods/60_notes.lua", agent)
            .display()
            .to_string(),
    );
    let second = install_reporting(
        ledger_named(home.path(), "b", "notes", "mods/61_notes.lua", agent)
            .display()
            .to_string(),
    );
    assert_ne!(first["agent"]["recipe"], second["agent"]["recipe"]);

    run(Action::Remove {
        name: "mods/60_notes.lua".into(),
    })
    .expect("remove runs");
    let left = run(Action::Guide {
        name: Some("mods/61_notes.lua".into()),
    })
    .expect("guide runs");
    assert_eq!(left.json["mods"][0]["text"], recipe("notes"));
}

#[test]
fn a_cloned_mod_with_a_bad_agent_table_is_refused_and_leaves_no_clone() {
    for (agent, ships_recipe, named) in [
        ("provides = [\"Accounts\"]", true, "Accounts"),
        ("accepts = [\"accounts\"]", false, "RECIPE.md"),
    ] {
        let home = tempfile::tempdir().expect("tempdir");
        let ui = interface(home.path());
        let repo = quota_repository_with(home.path(), agent, ships_recipe);
        let error = run(Action::Install {
            src: format!("git+{}", repo.display()),
            as_file: None,
            pin: None,
        })
        .expect_err("refused");
        assert!(error.contains(named), "{error}");
        assert!(!ui.join("thurbox-quota").exists());
    }
}

#[test]
fn a_recipe_reads_the_same_whatever_its_line_endings() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let src = accounts_package(home.path());
    std::fs::write(
        src.join("RECIPE.md"),
        recipe("ledger").replace('\n', "\r\n"),
    )
    .expect("recipe");

    let installed = install_reporting(src.display().to_string());
    assert_eq!(installed["agent"]["text"], recipe("ledger"));
}

#[test]
fn panes_whose_paths_differ_only_by_a_separator_keep_separate_recipes() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let agent = "[agent]\nrecipe = \"RECIPE.md\"";
    let nested = install_reporting(
        ledger_named(home.path(), "a", "alpha", "mods/a/b.lua", agent)
            .display()
            .to_string(),
    );
    let flat = install_reporting(
        ledger_named(home.path(), "b", "beta", "mods/a-b.lua", agent)
            .display()
            .to_string(),
    );
    assert_ne!(nested["agent"]["recipe"], flat["agent"]["recipe"]);

    run(Action::Remove {
        name: "mods/a-b.lua".into(),
    })
    .expect("remove runs");
    let left = run(Action::Guide {
        name: Some("mods/a/b.lua".into()),
    })
    .expect("guide runs");
    assert_eq!(left.json["mods"][0]["text"], recipe("alpha"));
}

#[test]
fn an_update_whose_agent_table_is_refused_leaves_the_working_copy_where_it_was() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = quota_repository(home.path());
    install_reporting(format!("git+{}", repo.display()));
    let clone = ui.join("thurbox-quota");
    let before = git_in(&clone, &["rev-parse", "HEAD"]);

    std::fs::write(
        repo.join("mod.toml"),
        "name = \"quota\"\n\
         pane = { source = \"mods/71_quota.lua\", path = \"mods/71_quota.lua\" }\n\
         [agent]\n\
         provides = [\"Accounts\"]\n",
    )
    .expect("manifest");
    git(&repo, &["commit", "-am", "bad topic"]);

    let error = run(Action::Update { name: None }).expect_err("refused");
    assert!(error.contains("Accounts"), "{error}");
    assert_eq!(
        git_in(&clone, &["rev-parse", "HEAD"]),
        before,
        "the refused commit is not left checked out"
    );
}

#[test]
fn a_recipe_changed_alone_is_reported_as_an_update() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let src = accounts_package(home.path());
    install_reporting(src.display().to_string());

    std::fs::write(src.join("RECIPE.md"), recipe("ledger") + "\nnew step\n").expect("recipe");
    let updated = run(Action::Update { name: None }).expect("update runs");
    assert_eq!(updated.json["entries"][0]["outcome"], "updated");
    assert!(
        updated.human.contains("recipe"),
        "the agent is pointed at the new instructions: {}",
        updated.human
    );

    let again = run(Action::Update { name: None }).expect("update runs");
    assert_eq!(again.json["entries"][0]["outcome"], "current");
}

#[cfg(unix)]
#[test]
fn a_recipe_that_cannot_be_saved_leaves_the_panes_as_they_were() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = accounts_package(home.path());
    install_reporting(src.display().to_string());
    let pane_file = ui.join("mods/70_ledger.lua");
    let before = std::fs::read_to_string(&pane_file).expect("pane");

    std::fs::write(src.join("pane.lua"), pane("ledger") + "-- v2\n").expect("pane");
    std::fs::write(src.join("RECIPE.md"), recipe("ledger") + "\nv2\n").expect("recipe");
    let kept_dir = ui.join("recipes/mods");
    std::fs::set_permissions(&kept_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");

    let outcome = run(Action::Update { name: None });
    std::fs::set_permissions(&kept_dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    outcome.expect_err("the recipe cannot be written");
    assert_eq!(
        std::fs::read_to_string(&pane_file).expect("pane"),
        before,
        "no pane is delivered when its recipe cannot be kept"
    );
}

#[test]
fn a_refused_update_keeps_the_recipe_it_had() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = accounts_package(home.path());
    let installed = install_reporting(src.display().to_string());
    let kept = ui.join(installed["agent"]["recipe"].as_str().expect("recipe"));
    install_reporting(
        ledger_named(home.path(), "other", "other", "mods/72_extra.lua", "")
            .display()
            .to_string(),
    );

    std::fs::write(
        src.join("mod.toml"),
        "name = \"ledger\"\n\
         pane = [\n\
           { source = \"pane.lua\", path = \"mods/70_ledger.lua\" },\n\
           { source = \"pane.lua\", path = \"mods/72_extra.lua\" },\n\
         ]\n\
         [agent]\n\
         recipe = \"RECIPE.md\"\n\
         provides = [\"accounts\"]\n",
    )
    .expect("manifest");
    std::fs::write(src.join("RECIPE.md"), recipe("ledger") + "\nrefused\n").expect("recipe");

    let error = run(Action::Update {
        name: Some("ledger".into()),
    })
    .expect_err("the second pane belongs to another entry");
    assert!(error.contains("72_extra"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&kept).expect("kept"),
        recipe("ledger"),
        "the installed code keeps the instructions that came with it"
    );
}

#[cfg(unix)]
#[test]
fn a_stale_recipe_that_cannot_be_deleted_fails_the_update_and_stays_recorded() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = accounts_package(home.path());
    install_reporting(src.display().to_string());
    std::fs::write(
        src.join("mod.toml"),
        "name = \"ledger\"\npane = { source = \"pane.lua\", path = \"mods/70_ledger.lua\" }\n",
    )
    .expect("manifest");

    let kept_dir = ui.join("recipes/mods");
    std::fs::set_permissions(&kept_dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let outcome = run(Action::Update { name: None });
    std::fs::set_permissions(&kept_dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let error = outcome.expect_err("the old recipe could not be deleted");
    assert!(error.contains("70_ledger.md"), "{error}");
    let guide = run(Action::Guide { name: None }).expect("guide runs");
    assert_eq!(
        guide.json["mods"][0]["recipe"], "recipes/mods/70_ledger.md",
        "the lock still knows the copy, so a later update or remove can delete it"
    );
}

#[test]
fn a_refused_update_that_dropped_its_recipe_puts_it_back() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let src = accounts_package(home.path());
    let installed = install_reporting(src.display().to_string());
    let kept = ui.join(installed["agent"]["recipe"].as_str().expect("recipe"));
    install_reporting(
        ledger_named(home.path(), "other", "other", "mods/72_extra.lua", "")
            .display()
            .to_string(),
    );

    std::fs::write(
        src.join("mod.toml"),
        "name = \"ledger\"\n\
         pane = [\n\
           { source = \"pane.lua\", path = \"mods/70_ledger.lua\" },\n\
           { source = \"pane.lua\", path = \"mods/72_extra.lua\" },\n\
         ]\n",
    )
    .expect("manifest");

    run(Action::Update {
        name: Some("ledger".into()),
    })
    .expect_err("the second pane belongs to another entry");
    assert_eq!(
        std::fs::read_to_string(&kept).expect("the recipe is back"),
        recipe("ledger")
    );
}

#[test]
fn a_repository_named_recipes_is_refused() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    let repo = home.path().join("src").join("recipes");
    std::fs::create_dir_all(repo.join("mods")).expect("mkdir");
    std::fs::write(repo.join("mods/73_recipes.lua"), pane("recipes")).expect("pane");
    git(&repo, &["init", "--initial-branch=main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "seed"]);

    let error = run(Action::Install {
        src: format!("git+{}", repo.display()),
        as_file: None,
        pin: None,
    })
    .expect_err("recipes/ holds the kept recipes");
    assert!(error.contains("recipes"), "{error}");
    assert!(!ui.join("recipes").exists());
}

#[test]
fn removing_a_mod_that_only_accepts_a_topic_names_no_one_to_clean_up() {
    let home = tempfile::tempdir().expect("tempdir");
    let _ui = interface(home.path());
    let accepts = "[agent]\nrecipe = \"RECIPE.md\"\naccepts = [\"accounts\"]";
    install_reporting(
        ledger_named(home.path(), "a", "first", "mods/60_first.lua", accepts)
            .display()
            .to_string(),
    );
    install_reporting(
        ledger_named(home.path(), "b", "second", "mods/61_second.lua", accepts)
            .display()
            .to_string(),
    );

    let removed = run(Action::Remove {
        name: "mods/60_first.lua".into(),
    })
    .expect("remove runs");
    assert!(
        !removed.human.contains("accepted by"),
        "first provided nothing, so nothing was filled from it: {}",
        removed.human
    );
}

#[test]
fn installs_run_at_once_all_keep_their_entries() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = home.path().join("ui");
    std::fs::create_dir_all(&ui).expect("mkdir");
    let sources: Vec<PathBuf> = (0..8)
        .map(|n| package(home.path(), &format!("atonce{n}"), "1.0.0", "x"))
        .collect();

    let start = std::sync::Barrier::new(sources.len());
    std::thread::scope(|scope| {
        for src in &sources {
            let (ui, start) = (&ui, &start);
            scope.spawn(move || {
                start.wait();
                thurbox::kernel::packages::install(ui, &src.display().to_string(), None, None)
                    .expect("install");
            });
        }
    });

    let spec = thurbox::kernel::packages::read_spec(&ui).expect("spec");
    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    assert_eq!((spec.mods.len(), lock.mods.len()), (8, 8));
}

#[cfg(unix)]
#[test]
fn an_install_through_a_symlink_waits_for_the_directorys_lock() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = home.path().join("ui");
    let link = home.path().join("link");
    std::fs::create_dir_all(&ui).expect("mkdir");
    std::os::unix::fs::symlink(&ui, &link).expect("symlink");
    let src = package(home.path(), "waits", "1.0.0", "x");
    let held = std::fs::File::create(ui.join(".commands.lock")).expect("lock file");
    held.lock().expect("lock");

    let early = std::thread::scope(|scope| {
        let (done, finished) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let src = src.display().to_string();
            done.send(thurbox::kernel::packages::install(&link, &src, None, None).map(drop))
        });
        let early = finished.recv_timeout(std::time::Duration::from_secs(2));
        drop(held);
        if early.is_err() {
            finished.recv().expect("result").expect("install");
        }
        early.is_ok()
    });

    assert!(!early, "the install finished while the lock was held");
    let lock = thurbox::kernel::packages::read_lock(&ui).expect("lock");
    assert_eq!(lock.mods.len(), 1);
}

// Root may write anywhere, so this only tells something for another user.
#[cfg(unix)]
#[test]
fn an_install_needs_no_write_access_beside_the_directory() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().expect("tempdir");
    let mount = home.path().join("mnt");
    let ui = mount.join("ui");
    std::fs::create_dir_all(&ui).expect("mkdir");
    let src = package(home.path(), "readonly", "1.0.0", "x");
    let mode = |bits| std::fs::set_permissions(&mount, std::fs::Permissions::from_mode(bits));
    mode(0o555).expect("chmod");

    let installed = thurbox::kernel::packages::install(&ui, &src.display().to_string(), None, None);
    mode(0o755).expect("chmod back");

    installed.expect("install");
}
