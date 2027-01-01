use serde::Serialize;

use crate::harness::Profiles;
use crate::integration::{Ledger, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Ok,
    Info,
    Warn,
    Fail,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub area: &'static str,
    pub name: String,
    pub level: Level,
    pub detail: String,
    pub hint: Option<String>,
}

pub fn integration(agent: &str, state: State) -> Check {
    let (level, hint) = match state {
        State::Current | State::NotNeeded | State::Unsupported => (Level::Ok, None),
        State::UnsupportedPlatform => (Level::Info, None),
        State::AgentMissing => (
            Level::Info,
            Some(format!(
                "start {agent} once, then run fleet integration install {agent}"
            )),
        ),
        State::NotInstalled => (
            Level::Info,
            Some(format!("fleet integration install {agent}")),
        ),
        State::Outdated => (
            Level::Warn,
            Some(format!("fleet integration install {agent}")),
        ),
        State::Modified => (
            Level::Warn,
            Some(format!(
                "fleet integration uninstall {agent}, then fleet integration install {agent}; when uninstall cannot find the block's boundary lines, remove the block by hand first"
            )),
        ),
    };
    Check {
        area: "integration",
        name: agent.to_string(),
        level,
        detail: state.as_str().to_string(),
        hint,
    }
}

pub fn left_behind(ledger: &Ledger, profiles: &Profiles) -> Vec<Check> {
    ledger
        .integrations
        .iter()
        .filter(|(agent, _)| {
            !profiles
                .list()
                .iter()
                .any(|p| &p.name == *agent && p.install.is_some())
        })
        .map(|(agent, entry)| Check {
            area: "integration",
            name: agent.clone(),
            level: Level::Warn,
            detail: format!(
                "left behind: no harness profile installs it; its files are in {}",
                entry.dir
            ),
            hint: Some(format!("fleet integration uninstall {agent}")),
        })
        .collect()
}

pub fn integration_unknown(agent: &str, why: &str) -> Check {
    Check {
        area: "integration",
        name: agent.to_string(),
        level: Level::Fail,
        detail: why.to_string(),
        hint: Some("check the data directory's permissions and integrations.json".into()),
    }
}

pub fn board(name: &str, found: Result<bool, String>) -> Check {
    let check = |level, detail: String, hint: Option<&str>| Check {
        area: "store",
        name: format!("board {name}"),
        level,
        detail,
        hint: hint.map(str::to_string),
    };
    match found {
        Ok(true) => check(Level::Ok, "present".into(), None),
        Ok(false) => check(
            Level::Fail,
            "missing: every event for it is refused".into(),
            Some("fleet init, or restart fleet up"),
        ),
        Err(why) => check(Level::Warn, format!("unknown: {why}"), None),
    }
}

pub fn unreadable_record(key: &str, path: &str, why: &str, denied: bool) -> Check {
    let move_out = |before: &str, after: &str| {
        format!(
            "if a newer Fleet wrote it, run that version; else stop fleet up, {before}move that \
             file out of the store and keep it, then start fleet up{after}"
        )
    };
    let is_record = path.ends_with(".json");
    let hint = match key.split_once('/') {
        _ if denied => Some(
            "correct the owner or the mode of that path, or of a folder above it, so that Fleet \
             can open it"
                .into(),
        ),
        None => None,
        Some((crate::board::KIND, name)) if is_record => Some(move_out(
            &format!("copy the folder boards/{name} with its events out of the store, "),
            "",
        )),
        Some((crate::task::KIND, _)) if is_record => Some(move_out(
            "",
            "; the Task is then absent, and its session keeps running",
        )),
        Some(_) => Some(move_out("", "")),
    };
    Check {
        area: "store",
        name: key.to_string(),
        level: Level::Fail,
        detail: format!("{path} cannot be read: {why}"),
        hint,
    }
}

pub fn records_unknown(why: &str) -> Check {
    Check {
        area: "store",
        name: "records".into(),
        level: Level::Warn,
        detail: format!("unknown: {why}"),
        hint: None,
    }
}

pub fn curl_config(account: &str, path: &str) -> Check {
    Check {
        area: "gateway",
        name: account.to_string(),
        level: Level::Warn,
        detail: format!("every account on this machine can read {path}, which holds the token"),
        hint: Some(format!("chmod o-rwx {path}")),
    }
}

pub const FREE_SPACE_FLOOR: u64 = 256 * 1024 * 1024;

pub fn free_space(dir: &str, free: Result<u64, String>) -> Check {
    let check = |level, detail, hint| Check {
        area: "store",
        name: "free space".to_string(),
        level,
        detail,
        hint,
    };
    let mib = |bytes: u64| bytes / (1024 * 1024);
    match free {
        Ok(bytes) if bytes >= FREE_SPACE_FLOOR => check(
            Level::Ok,
            format!("{} MiB free for {dir}", mib(bytes)),
            None,
        ),
        Ok(bytes) => check(
            Level::Warn,
            format!(
                "{} MiB free for {dir}, below {} MiB",
                mib(bytes),
                mib(FREE_SPACE_FLOOR)
            ),
            Some("free space on that disk: the manager pauses when the store cannot write".into()),
        ),
        Err(why) => check(
            Level::Warn,
            format!("the free space for {dir} is unknown: {why}"),
            None,
        ),
    }
}

pub fn harness(name: &str, program: &str, found: Option<&str>) -> Check {
    match found {
        Some(path) => Check {
            area: "harness",
            name: name.to_string(),
            level: Level::Ok,
            detail: path.to_string(),
            hint: None,
        },
        None => Check {
            area: "harness",
            name: name.to_string(),
            level: Level::Info,
            detail: format!("{program} is not on PATH"),
            hint: Some(format!("install {program} to run {name} sessions")),
        },
    }
}

pub fn runtime(host: &str, runtime: &str, answer: Result<(), String>) -> Check {
    match answer {
        Ok(()) => Check {
            area: "runtime",
            name: host.to_string(),
            level: Level::Ok,
            detail: format!("runtime {runtime} answers"),
            hint: None,
        },
        Err(why) => Check {
            area: "runtime",
            name: host.to_string(),
            level: Level::Fail,
            detail: why,
            hint: Some(format!(
                "install the program [runtimes.{runtime}] names, or fix it; fleet runtime check -- <program> tests it"
            )),
        },
    }
}

pub fn telemetry(described: Result<String, String>) -> Check {
    match described {
        Ok(detail) => Check {
            area: "telemetry",
            name: "export".to_string(),
            level: Level::Ok,
            detail,
            hint: None,
        },
        Err(why) => Check {
            area: "telemetry",
            name: "export".to_string(),
            level: Level::Warn,
            detail: format!("off: {why}"),
            hint: Some(
                "fix [telemetry] in the config file or the OTEL_* variables; docs/observability.md"
                    .into(),
            ),
        },
    }
}

pub fn fake_runtime(kind: &str, has_dir: bool) -> Check {
    let (level, detail, hint) = match (kind, has_dir) {
        ("fake", true) => (Level::Ok, "the fake runtime serves every host".into(), None),
        ("fake", false) => (
            Level::Fail,
            "runtime.dir is required for the fake runtime".into(),
            Some("set dir in [runtime]".into()),
        ),
        (other, _) => (
            Level::Fail,
            format!("unknown runtime kind {other:?}"),
            Some("[runtime] is the fake; a real runtime is a program under [runtimes]".into()),
        ),
    };
    Check {
        area: "runtime",
        name: "fake".into(),
        level,
        detail,
        hint,
    }
}

pub fn no_runtime() -> Check {
    Check {
        area: "runtime",
        name: "none".into(),
        level: Level::Fail,
        detail: "no runtime configured".into(),
        hint: Some("run fleet init, or add [runtimes.mux] to the config".into()),
    }
}

pub fn no_local_place(why: &str) -> Check {
    Check {
        area: "runtime",
        name: "local".into(),
        level: Level::Warn,
        detail: why.to_string(),
        hint: Some("a Task names one of the places `fleet runtime places` lists".into()),
    }
}

pub fn skew(cli: &str, manager: Option<&str>, runtimes: &[(String, String)]) -> Vec<String> {
    manager
        .filter(|v| *v != cli)
        .map(|v| format!("manager {v} is not cli {cli}"))
        .into_iter()
        .chain(
            runtimes
                .iter()
                .filter(|(_, v)| v != cli)
                .map(|(name, v)| format!("runtime {name} {v} is not cli {cli}")),
        )
        .collect()
}

pub fn versions(
    cli: &str,
    manager: Result<Option<&str>, String>,
    supervised: bool,
    runtimes: &[(String, Option<String>)],
) -> Check {
    let known = |v: Option<&str>| v.unwrap_or("unknown").to_string();
    let detail = std::iter::once(format!("cli {cli}"))
        .chain(match &manager {
            Ok(None) => None,
            Ok(Some(v)) => Some(format!("manager {v}")),
            Err(why) => Some(format!("manager unknown ({why})")),
        })
        .chain(
            runtimes
                .iter()
                .map(|(name, v)| format!("runtime {name} {}", known(v.as_deref()))),
        )
        .collect::<Vec<_>>()
        .join(", ");
    let hint = match manager {
        Ok(Some(v)) if v != cli && supervised => {
            Some(format!("fleet service restart --expect {cli}"))
        }
        Ok(Some(v)) if v != cli => Some("stop its fleet up and run it again".to_string()),
        Err(_) => Some("fleet version --json says why the manager is unknown".to_string()),
        _ if runtimes.iter().any(|(_, v)| v.as_deref() != Some(cli)) => Some(format!(
            "run the runtime-mux released with fleet {cli}: the one beside fleet, or name it in [runtimes.<name>] program"
        )),
        _ => None,
    };
    Check {
        area: "version",
        name: "fleet".to_string(),
        level: if hint.is_some() {
            Level::Warn
        } else {
            Level::Ok
        },
        detail,
        hint,
    }
}

pub fn stale_service(unit: &str, default: bool, why: &str) -> Check {
    let name = if default {
        String::new()
    } else {
        format!(" --name {unit}")
    };
    Check {
        area: "service",
        name: unit.to_string(),
        level: Level::Warn,
        detail: format!("{why}; the processes it started keep that until they restart"),
        hint: Some(format!(
            "fleet service install{name}, fleet service stop, restart this store's runtime-mux tmux server, on the socket RUNTIME_MUX_SOCKET names or else runtime-mux (it ends the sessions; Fleet starts them again), then fleet service start"
        )),
    }
}

pub fn failed(checks: &[Check]) -> usize {
    checks.iter().filter(|c| c.level == Level::Fail).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outdated_and_modified_warn_and_name_their_fix() {
        let outdated = integration("kimi", State::Outdated);
        assert_eq!(outdated.level, Level::Warn);
        assert_eq!(
            outdated.hint.as_deref(),
            Some("fleet integration install kimi")
        );
        let modified = integration("kimi", State::Modified);
        assert_eq!(modified.level, Level::Warn);
        assert!(modified.hint.unwrap().contains("uninstall kimi"));
        assert!(fake_runtime("fake", true).level == Level::Ok);
        assert!(fake_runtime("fake", false).level == Level::Fail);
        assert!(fake_runtime("other", true).level == Level::Fail);
        assert_eq!(integration("kimi", State::Current).level, Level::Ok);
        assert_eq!(integration("kimi", State::NotInstalled).level, Level::Info);
    }

    #[test]
    fn an_entry_no_profile_installs_is_left_behind() {
        let entry = |dir: &str| crate::integration::Entry {
            version: 1,
            dir: dir.into(),
            files: Vec::new(),
            blocks: Vec::new(),
            dirs: Vec::new(),
        };
        let mut ledger = Ledger::default();
        ledger
            .integrations
            .insert("gone".into(), entry("/home/u/.gone"));
        let installs = Profiles::bundled()
            .list()
            .iter()
            .find(|p| p.install.is_some())
            .expect("a bundled profile with [install]")
            .name
            .clone();
        ledger
            .integrations
            .insert(installs, entry("/home/u/.agent"));
        let checks = left_behind(&ledger, &Profiles::bundled());
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert_eq!(checks[0].name, "gone");
        assert_eq!(checks[0].level, Level::Warn);
        assert!(checks[0].detail.contains("/home/u/.gone"));
        assert_eq!(
            checks[0].hint.as_deref(),
            Some("fleet integration uninstall gone")
        );
    }

    #[test]
    fn a_missing_harness_is_information_and_a_dead_runtime_fails() {
        assert_eq!(harness("codex", "codex", None).level, Level::Info);
        assert_eq!(
            harness("codex", "codex", Some("/usr/bin/codex")).level,
            Level::Ok
        );
        let checks = [
            harness("codex", "codex", None),
            integration("kimi", State::Outdated),
            runtime("local", "mux", Err("not found".into())),
        ];
        assert_eq!(failed(&checks), 1);
    }

    #[test]
    fn a_disk_below_the_floor_warns_and_one_above_it_is_ok() {
        let above = free_space("/data", Ok(FREE_SPACE_FLOOR));
        assert_eq!(above.level, Level::Ok, "{above:?}");
        let below = free_space("/data", Ok(FREE_SPACE_FLOOR - 1));
        assert_eq!(below.level, Level::Warn, "{below:?}");
        assert!(below.detail.contains("below 256 MiB"), "{below:?}");
        assert_eq!(free_space("/data", Err("gone".into())).level, Level::Warn);
        assert_eq!(failed(&[below]), 0, "a warning never fails doctor");
    }
}
