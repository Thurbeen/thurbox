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

fn git(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CEILING_DIRECTORIES")
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn quota_repository(root: &Path) -> PathBuf {
    let repo = root.join("src").join("thurbox-quota");
    std::fs::create_dir_all(repo.join("mods")).expect("mkdir");
    std::fs::write(
        repo.join("mod.toml"),
        "name = \"quota\"\n\
         pane = { source = \"mods/71_quota.lua\", path = \"mods/71_quota.lua\" }\n\
         [agent]\n\
         recipe = \"RECIPE.md\"\n\
         accepts = [\"accounts\"]\n",
    )
    .expect("manifest");
    std::fs::write(repo.join("mods/71_quota.lua"), pane("quota")).expect("pane");
    std::fs::write(repo.join("RECIPE.md"), recipe("quota")).expect("recipe");
    git(&repo, &["init", "--initial-branch=main"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-m", "seed"]);
    repo
}

fn install(src: String) -> Value {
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
    let provider = install(accounts_package(home.path()).display().to_string());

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
    let accepter = install(format!("git+{}", repo.display()));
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
    install(accounts_package(home.path()).display().to_string());
    install(format!("git+{}", quota_repository(home.path()).display()));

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
}

#[test]
fn removing_a_mod_shows_its_recipe_after_its_files_are_gone() {
    let home = tempfile::tempdir().expect("tempdir");
    let ui = interface(home.path());
    install(accounts_package(home.path()).display().to_string());
    install(format!("git+{}", quota_repository(home.path()).display()));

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
    install(accounts_package(home.path()).display().to_string());
    install(format!("git+{}", quota_repository(home.path()).display()));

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
    install(format!("git+{}", repo.display()));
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

    let installed = install(dir.display().to_string());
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
