use std::io::Read;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Value, json};
use workspace_git::{Config, DEFAULT_PRESERVE_DAYS, discard, inspect, make, release};
#[cfg(unix)]
use workspace_git::{find_temp, make_temp};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Make {
    root: PathBuf,
    key: String,
    urls: Vec<String>,
    preserve_days: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keyed {
    root: PathBuf,
    key: String,
}

#[cfg(unix)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Temp {
    root: PathBuf,
    key: String,
    make: bool,
}

fn unknown(why: impl std::fmt::Display) -> Value {
    json!({ "unknown": { "why": why.to_string() } })
}

fn parse<T: for<'de> Deserialize<'de>>(
    request: &[u8],
    root: fn(&T) -> &PathBuf,
) -> Result<T, Value> {
    let r: T = serde_json::from_slice(request).map_err(|e| unknown(format!("bad request: {e}")))?;
    if !root(&r).is_absolute() {
        return Err(unknown(format!(
            "root {} is not an absolute path",
            root(&r).display()
        )));
    }
    Ok(r)
}

fn config(root: PathBuf) -> Config {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
    };
    let state =
        absolute("XDG_STATE_HOME").or_else(|| absolute("HOME").map(|h| h.join(".local/state")));
    let beside_the_workspaces = Config::new(root);
    match state {
        Some(state) => Config {
            temp_root: state.join("fleet/t"),
            ..beside_the_workspaces
        },
        None => beside_the_workspaces,
    }
}

#[cfg(unix)]
fn temp(request: &[u8]) -> Value {
    let r = match parse::<Temp>(request, |r| &r.root) {
        Ok(r) => r,
        Err(answer) => return answer,
    };
    let cfg = config(r.root);
    let found = match r.make {
        true => make_temp(&cfg, &r.key).map(Some),
        false => find_temp(&cfg, &r.key),
    };
    match found {
        Ok(Some(dir)) => json!({ "temp": { "dir": dir.to_string_lossy() } }),
        Ok(None) => json!("none"),
        Err(why) => unknown(why),
    }
}

#[cfg(not(unix))]
fn temp(_request: &[u8]) -> Value {
    unknown("temp is for Unix places")
}

fn answer(verb: &str, request: &[u8]) -> Value {
    if verb == "make" {
        let r = match parse::<Make>(request, |r| &r.root) {
            Ok(r) => r,
            Err(answer) => return answer,
        };
        let cfg = Config {
            preserve_days: r.preserve_days.unwrap_or(DEFAULT_PRESERVE_DAYS),
            ..config(r.root)
        };
        return match make(&cfg, &r.key, &r.urls) {
            Ok(answer) => serde_json::to_value(answer).unwrap_or_else(unknown),
            Err(why) => unknown(why),
        };
    }
    if verb == "temp" {
        return temp(request);
    }
    if !matches!(verb, "release" | "discard" | "inspect") {
        return unknown(format!(
            "unknown verb {verb:?}: use make, release, discard, inspect or temp"
        ));
    }
    let r = match parse::<Keyed>(request, |r| &r.root) {
        Ok(r) => r,
        Err(answer) => return answer,
    };
    let cfg = config(r.root);
    let done = match verb {
        "release" => release(&cfg, &r.key).map(|()| json!("released")),
        "discard" => discard(&cfg, &r.key).map(|()| json!("discarded")),
        _ => inspect(&cfg, &r.key).map(|found| match found {
            Some(w) => json!({ "workspace": { "urls": w.urls, "dirs": w.dirs } }),
            None => json!("none"),
        }),
    };
    done.unwrap_or_else(unknown)
}

fn main() {
    let verb = std::env::args().nth(1).unwrap_or_default();
    let telemetry = otel_env::init(
        "workspace-git",
        env!("CARGO_PKG_VERSION"),
        &[],
        otel_env::Logs::Off,
    )
    .unwrap_or_else(|why| {
        eprintln!("warning: telemetry is off: {why}");
        otel_env::Telemetry::default()
    });
    let out = {
        let root = otel_env::root(
            "workspace-git",
            format!("workspace-git {verb}"),
            vec![otel_env::KeyValue::new("workspace.verb", verb.clone())],
        );
        let mut request = Vec::new();
        let out = match std::io::stdin().read_to_end(&mut request) {
            Ok(_) => answer(&verb, &request),
            Err(e) => unknown(format!("cannot read the request: {e}")),
        };
        if out.get("unknown").is_some() {
            root.fail("unknown".into());
        }
        out
    };
    println!("{out}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    telemetry.shutdown_within(otel_env::CALL_SHUTDOWN_BOUND);
}
