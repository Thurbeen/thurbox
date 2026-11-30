#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::json;
use support::Env;

struct Service {
    env: Env,
    calls: PathBuf,
}

impl Service {
    fn new(name: &str) -> Service {
        let mut env = Env::new(name);
        let bin = env.root.join("service-bin");
        fs::create_dir_all(&bin).unwrap();
        let calls = env.root.join("systemctl-calls");
        let systemctl = bin.join("systemctl");
        fs::write(
            &systemctl,
            format!(
                "#!/bin/sh\n\
                 echo \"$*\" >> '{calls}'\n\
                 case \"$2\" in\n\
                 status) echo \"$3 - Fleet manager\"; exit 3 ;;\n\
                 show) if [ -f '{root}/unit-state' ]; then while read -r l; do echo \"$l\"; done < '{root}/unit-state'; else echo ActiveState=active; fi ;;\n\
                 try-restart)\n\
                   if [ -f '{root}/comes-back' ]; then read -r v < '{root}/comes-back'; printf '{{\"pid\":1,\"boot\":null,\"version\":\"%s\",\"exe\":\"/f\",\"config\":\"/c\",\"startedAt\":99999999999999,\"state\":\"serving\"}}' \"$v\" > '{data}/manager.json'; fi\n\
                   if [ -f '{root}/refuses' ]; then printf 'ActiveState=failed\\nResult=exit-code\\nExecMainStatus=78\\n' > '{root}/unit-state'; fi ;;\n\
                 esac\n",
                calls = calls.display(),
                root = env.root.display(),
                data = env.data.display(),
            ),
        )
        .unwrap();
        fs::set_permissions(&systemctl, fs::Permissions::from_mode(0o755)).unwrap();
        env.only_on_path(&bin);
        Service { env, calls }
    }

    fn units(&self) -> PathBuf {
        self.env.root.join(".config/systemd/user")
    }

    fn unit(&self, name: &str) -> String {
        fs::read_to_string(self.units().join(name)).unwrap()
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.calls)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn supervisor(&self) -> serde_json::Value {
        self.env.fleet(&["version", "--json"]).ok().json()["manager"]["supervisor"].clone()
    }
}

#[test]
fn install_writes_the_one_unit_and_version_names_it() {
    let s = Service::new("service-install");
    assert_eq!(s.supervisor(), json!(null));

    s.env.fleet(&["service", "install", "--now"]).ok();

    let unit = s.unit("fleet.service");
    let config = std::path::absolute(&s.env.config)
        .unwrap()
        .display()
        .to_string();
    let exe = fs::canonicalize(env!("CARGO_BIN_EXE_fleet"))
        .unwrap()
        .display()
        .to_string();
    for line in [
        "Type=notify".to_string(),
        format!("Environment=\"FLEET_CONFIG={config}\""),
        format!("ExecStart=\"{exe}\" --config ${{FLEET_CONFIG}} up"),
        "Restart=on-failure".into(),
        "RestartSec=2s".into(),
        "RestartSteps=6".into(),
        "RestartMaxDelaySec=2min".into(),
        "RestartPreventExitStatus=78".into(),
        "TimeoutStartSec=infinity".into(),
        "TimeoutStopSec=30s".into(),
        "KillMode=mixed".into(),
        "WantedBy=default.target".into(),
    ] {
        assert!(
            unit.lines().any(|l| l == line),
            "unit lacks {line:?}:\n{unit}"
        );
    }
    assert_eq!(
        s.calls(),
        [
            "--user daemon-reload",
            "--user enable --now --no-block fleet.service"
        ]
    );
    assert_eq!(
        s.supervisor(),
        json!({"kind": "systemd", "unit": "fleet.service"})
    );
}

#[test]
fn install_adopts_a_unit_by_name_and_keeps_its_drop_ins() {
    let s = Service::new("service-adopt");
    fs::create_dir_all(s.units().join("engine.service.d")).unwrap();
    fs::write(
        s.units().join("engine.service"),
        "[Service]\nExecStart=/somewhere/fleet up\nRestartSec=15\n",
    )
    .unwrap();
    let drop_in = s.units().join("engine.service.d/path.conf");
    fs::write(&drop_in, "[Service]\nEnvironment=PATH=/opt/agents\n").unwrap();

    s.env
        .fleet(&["service", "install", "--name", "engine"])
        .ok();

    let unit = s.unit("engine.service");
    assert!(unit.contains("RestartSec=2s\n"), "{unit}");
    assert!(!unit.contains("RestartSec=15"), "{unit}");
    assert_eq!(
        fs::read_to_string(&drop_in).unwrap(),
        "[Service]\nEnvironment=PATH=/opt/agents\n"
    );
    assert_eq!(
        s.calls(),
        ["--user daemon-reload", "--user enable engine.service"]
    );
    assert_eq!(
        s.supervisor(),
        json!({"kind": "systemd", "unit": "engine.service"})
    );
}

#[test]
fn install_refuses_a_second_unit_for_the_same_store() {
    let s = Service::new("service-second");
    s.env.fleet(&["service", "install"]).ok();

    s.env
        .fleet(&["service", "install", "--name", "other"])
        .code(5)
        .stderr_has("fleet.service");

    assert!(!s.units().join("other.service").exists());
    s.env.fleet(&["service", "install"]).ok();
}

#[test]
fn install_refuses_to_take_over_another_store_s_unit() {
    let s = Service::new("service-foreign");
    fs::create_dir_all(s.units()).unwrap();
    let foreign = "[Unit]\nX-Fleet-Store=/elsewhere/store\n\n[Service]\nExecStart=fleet up\n";
    fs::write(s.units().join("fleet.service"), foreign).unwrap();

    s.env
        .fleet(&["service", "install"])
        .code(5)
        .stderr_has("/elsewhere/store");

    assert_eq!(s.unit("fleet.service"), foreign);
    assert!(s.calls().is_empty());
}

#[test]
fn the_verbs_drive_the_store_s_unit_and_uninstall_removes_it() {
    let s = Service::new("service-verbs");
    s.env
        .fleet(&["service", "install", "--name", "engine"])
        .ok();
    fs::create_dir_all(s.units().join("engine.service.d")).unwrap();
    fs::write(s.units().join("engine.service.d/x.conf"), "[Service]\n").unwrap();
    fs::remove_file(&s.calls).unwrap();

    s.env.fleet(&["service", "start"]).ok();
    s.env.fleet(&["service", "restart"]).ok();
    s.env.fleet(&["service", "stop"]).ok();
    s.env
        .fleet(&["service", "status"])
        .code(3)
        .stdout_has("engine.service - Fleet manager");
    s.env.fleet(&["service", "uninstall"]).ok();

    assert_eq!(
        s.calls(),
        [
            "--user start --no-block engine.service",
            "--user restart --no-block engine.service",
            "--user stop engine.service",
            "--user status engine.service --no-pager",
            "--user disable --now engine.service",
            "--user daemon-reload",
        ]
    );
    assert!(!s.units().join("engine.service").exists());
    assert!(s.units().join("engine.service.d/x.conf").exists());
    assert_eq!(s.supervisor(), json!(null));
    s.env
        .fleet(&["service", "start"])
        .code(3)
        .stderr_has("fleet service install");
}

fn installed(name: &str) -> Service {
    let s = Service::new(name);
    s.env.fleet(&["service", "install"]).ok();
    fs::create_dir_all(&s.env.data).unwrap();
    fs::remove_file(&s.calls).unwrap();
    s
}

#[test]
fn restart_expect_waits_for_the_new_version_to_serve() {
    let s = installed("service-expect");
    fs::write(s.env.root.join("comes-back"), "9.9.9\n").unwrap();

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "10"])
        .ok()
        .stdout_has("fleet.service serves 9.9.9");

    let calls = s.calls();
    assert!(
        calls.contains(&"--user try-restart --no-block fleet.service".to_string()),
        "{calls:?}"
    );
}

#[test]
fn restart_expect_reports_a_manager_that_refuses_to_start() {
    let s = installed("service-expect-refuses");
    fs::write(s.env.root.join("refuses"), "").unwrap();

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "10"])
        .code(1)
        .stderr_has("exit-code, status 78");
}

#[test]
fn restart_expect_times_out_when_the_version_never_serves() {
    let s = installed("service-expect-timeout");
    fs::write(s.env.root.join("comes-back"), "9.9.8\n").unwrap();

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "1"])
        .code(7)
        .stderr_has("9.9.8");
}

#[test]
fn restart_expect_ignores_a_manager_that_started_before_the_restart() {
    let s = installed("service-expect-stale");
    fs::write(
        s.env.data.join("manager.json"),
        r#"{"pid":1,"boot":null,"version":"9.9.9","exe":"/f","config":"/c","startedAt":1,"state":"serving"}"#,
    )
    .unwrap();

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "1"])
        .code(7);
}

#[test]
fn restart_expect_leaves_a_stopped_unit_stopped() {
    let s = installed("service-expect-stopped");
    fs::write(s.env.root.join("unit-state"), "ActiveState=inactive\n").unwrap();

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9"])
        .ok()
        .stdout_has("not running");

    assert!(
        !s.calls().iter().any(|c| c.contains("restart")),
        "{:?}",
        s.calls()
    );
}

fn hand_written(name: &str, unit: &str, service: &str) -> Service {
    let s = Service::new(name);
    fs::create_dir_all(s.units()).unwrap();
    fs::create_dir_all(&s.env.data).unwrap();
    let config = s.env.config.display().to_string();
    fs::write(s.units().join(unit), service.replace("{config}", &config)).unwrap();
    s
}

#[test]
fn restart_expect_restarts_a_hand_written_unit_that_serves_the_store() {
    let s = hand_written(
        "service-hand-written",
        "fleet-up.service",
        "[Service]\nEnvironment=\"FLEET_CONFIG={config}\"\nExecStart=/opt/fleet/bin/fleet up\n",
    );
    fs::write(s.env.root.join("comes-back"), "9.9.9\n").unwrap();

    assert_eq!(
        s.supervisor(),
        json!({"kind": "systemd", "unit": "fleet-up.service"})
    );
    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "10"])
        .ok()
        .stdout_has("fleet-up.service serves 9.9.9");
    assert!(
        s.calls()
            .contains(&"--user try-restart --no-block fleet-up.service".to_string()),
        "{:?}",
        s.calls()
    );
}

#[test]
fn a_hand_written_unit_names_its_config_on_the_command_line_or_in_a_drop_in() {
    let s = hand_written(
        "service-hand-written-flag",
        "manager.service",
        "[Service]\nExecStart=\"/opt/fleet/bin/fleet\" --config {config} up\n",
    );
    assert_eq!(
        s.supervisor(),
        json!({"kind": "systemd", "unit": "manager.service"})
    );

    let s = hand_written(
        "service-hand-written-drop-in",
        "manager.service",
        "[Service]\nExecStart=/opt/fleet/bin/fleet --config ${FLEET_CONFIG} up\n",
    );
    fs::create_dir_all(s.units().join("manager.service.d")).unwrap();
    fs::write(
        s.units().join("manager.service.d/config.conf"),
        format!(
            "[Service]\nEnvironment=FLEET_CONFIG={}\n",
            s.env.config.display()
        ),
    )
    .unwrap();
    assert_eq!(
        s.supervisor(),
        json!({"kind": "systemd", "unit": "manager.service"})
    );
}

#[test]
fn a_hand_written_unit_of_another_store_is_left_alone() {
    let s = hand_written(
        "service-hand-written-other",
        "fleet-up.service",
        "[Service]\nEnvironment=\"FLEET_CONFIG=/elsewhere/config.toml\"\nExecStart=/opt/fleet/bin/fleet up\n",
    );
    assert_eq!(s.supervisor(), json!(null));
    s.env
        .fleet(&["service", "restart"])
        .code(3)
        .stderr_has("no unit runs this store");
    assert!(s.calls().is_empty(), "{:?}", s.calls());
}

#[test]
fn uninstall_never_removes_a_hand_written_unit() {
    let s = hand_written(
        "service-hand-written-kept",
        "fleet-up.service",
        "[Service]\nEnvironment=\"FLEET_CONFIG={config}\"\nExecStart=/opt/fleet/bin/fleet up\n",
    );
    s.env
        .fleet(&["service", "uninstall"])
        .code(3)
        .stderr_has("no unit runs this store");
    assert!(s.units().join("fleet-up.service").exists());
}

#[test]
fn a_unit_whose_config_cannot_be_resolved_is_never_taken_for_the_default_store() {
    let mut s = Service::new("service-unresolved");
    let default_config = s.env.root.join(".config/fleet/config.toml");
    fs::create_dir_all(default_config.parent().unwrap()).unwrap();
    fs::write(&default_config, "version = 1\n").unwrap();
    s.env.config = default_config;
    fs::create_dir_all(s.units()).unwrap();
    for (unit, text) in [
        (
            "missing.service",
            "[Service]\nEnvironment=FLEET_CONFIG=/nowhere/config.toml\nExecStart=/opt/fleet up\n",
        ),
        (
            "specifier.service",
            "[Service]\nEnvironment=FLEET_CONFIG=%h/.config/fleet/work.toml\nExecStart=/opt/fleet up\n",
        ),
        (
            "from-file.service",
            "[Service]\nEnvironmentFile=/etc/fleet.env\nExecStart=/opt/fleet up\n",
        ),
        ("fleet@.service", "[Service]\nExecStart=/opt/fleet up\n"),
        (
            "own-home.service",
            "[Service]\nEnvironment=XDG_CONFIG_HOME=/elsewhere\nExecStart=/opt/fleet up\n",
        ),
        (
            "env-file-wins.service",
            "[Service]\nEnvironment=FLEET_CONFIG={config}\nEnvironmentFile=/etc/fleet.env\nExecStart=/opt/fleet up\n",
        ),
        (
            "relative.service",
            "[Service]\nWorkingDirectory=/elsewhere\nExecStart=/opt/fleet --config {relative} up\n",
        ),
    ] {
        let text = text
            .replace("{config}", &s.env.config.display().to_string())
            .replace("{relative}", &relative_to_cwd(&s.env.config));
        fs::write(s.units().join(unit), text).unwrap();
    }
    assert_eq!(s.supervisor(), json!(null));
    s.env.fleet(&["service", "restart"]).code(3);
    assert!(s.calls().is_empty(), "{:?}", s.calls());
}

#[test]
fn a_hand_written_unit_may_quote_with_single_quotes_and_continue_lines() {
    let s = hand_written(
        "service-hand-written-syntax",
        "manager.service",
        "[Service]\nEnvironment=FLEET_CONFIG=/elsewhere.toml\nEnvironment=\nExecStart=/opt/fleet/bin/fleet \\\n  --config '{config}' \\\n  up\n",
    );
    assert_eq!(
        s.supervisor(),
        json!({"kind": "systemd", "unit": "manager.service"})
    );
}

fn relative_to_cwd(path: &std::path::Path) -> String {
    let cwd = std::env::current_dir().unwrap();
    let up = "../".repeat(cwd.components().count() - 1);
    format!("{up}{}", path.strip_prefix("/").unwrap().display())
}

fn serving_from_this_process(s: &Service, version: &str) -> fs::File {
    let lock = fs::File::create(s.env.data.join("manager.lock")).unwrap();
    lock.lock().unwrap();
    fs::write(
        s.env.data.join("manager.json"),
        format!(
            r#"{{"pid":{},"boot":null,"version":"{version}","exe":"/f","config":"/c","startedAt":1,"state":"serving"}}"#,
            std::process::id()
        ),
    )
    .unwrap();
    lock
}

#[test]
fn install_refuses_while_a_unit_it_cannot_read_serves_the_store() {
    let s = hand_written(
        "service-hand-written-serving",
        "fleet-up.service",
        "[Service]\nEnvironment=\"HOME=/home/someone\"\nExecStart=/opt/fleet/bin/fleet --config {config} up\n",
    );
    fs::create_dir_all(s.units().join("fleet-up.service.d")).unwrap();
    fs::write(
        s.units().join("fleet-up.service.d/env.conf"),
        "[Service]\nEnvironmentFile=-%t/some.env\n",
    )
    .unwrap();
    let _held = serving_from_this_process(&s, "3.31.0");

    s.env
        .fleet(&["service", "install", "--now"])
        .code(5)
        .stderr_has(&format!("pid {}", std::process::id()));

    assert!(!s.units().join("fleet.service").exists());
    assert!(s.calls().is_empty(), "{:?}", s.calls());
}

#[test]
fn restart_expect_fails_fast_when_a_manager_outside_the_unit_holds_the_store() {
    let s = installed("service-expect-held-elsewhere");
    let _held = serving_from_this_process(&s, "3.31.0");

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "20"])
        .code(5)
        .stderr_has(&format!("pid {}", std::process::id()));
}

#[test]
fn restart_expect_never_credits_the_unit_with_a_manager_outside_it() {
    let s = installed("service-expect-served-elsewhere");
    let _held = serving_from_this_process(&s, "9.9.9");
    let record = s.env.data.join("manager.json");
    let text = fs::read_to_string(&record).unwrap();
    fs::write(
        &record,
        text.replace("\"startedAt\":1", "\"startedAt\":99999999999999"),
    )
    .unwrap();

    s.env
        .fleet(&["service", "restart", "--expect", "9.9.9", "--timeout", "20"])
        .code(5)
        .stderr_has(&format!("pid {}", std::process::id()));
}
