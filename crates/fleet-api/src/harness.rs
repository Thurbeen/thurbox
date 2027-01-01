use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use serde::Deserialize;
use unicode_width::UnicodeWidthChar;

mod bundled;

pub const HARNESS_ENV: &str = "FLEET_HARNESS";

pub const USER_DIR: &str = "harnesses";

pub const ASSET_DIR: &str = "harness-assets";

pub const HARNESS_DIR_ENV: &str = "FLEET_HARNESS_DIR";

pub const ASSET_DIR_ENV: &str = "FLEET_ASSET_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Authority {
    Full,
    Partial,
    Session,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Trust {
    LaunchOverride,
    Dialog,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub add_dir: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inbox {
    #[serde(default)]
    pub address: Option<String>,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustSpec {
    #[serde(default)]
    pub mode: Trust,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub settings: Vec<String>,
    #[serde(default)]
    pub changed_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    #[serde(default = "default_prompt_fields")]
    pub prompt: Vec<String>,
    #[serde(default = "default_conversation_fields")]
    pub conversation: Vec<String>,
    #[serde(default)]
    pub paste: Option<String>,
    #[serde(default)]
    pub command_prefix: Option<String>,
}

fn default_prompt_fields() -> Vec<String> {
    vec!["prompt".into(), "input-messages".into()]
}

fn default_conversation_fields() -> Vec<String> {
    vec!["session_id".into(), "thread-id".into()]
}

impl Default for Payload {
    fn default() -> Payload {
        Payload {
            prompt: default_prompt_fields(),
            conversation: default_conversation_fields(),
            paste: None,
            command_prefix: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenSpec {
    #[serde(default)]
    pub rules: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    pub version: u32,
    #[serde(default)]
    pub dir_env: Vec<String>,
    pub dir: String,
    #[serde(default)]
    pub windows: bool,
    #[serde(default)]
    pub files: Vec<OwnedFile>,
    #[serde(default)]
    pub blocks: Vec<OwnedBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedFile {
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedBlock {
    pub path: String,
    pub text: String,
    #[serde(default = "default_comment")]
    pub comment: String,
}

fn default_comment() -> String {
    "#".into()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetrySpec {
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collector {
    pub endpoint: String,
    pub protocol: String,
    pub headers: Option<String>,
}

pub fn names_collector(env: &BTreeMap<String, String>) -> bool {
    env.keys().any(|k| {
        let k = k.to_ascii_uppercase();
        k.contains("OTLP") && k.ends_with("ENDPOINT")
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentTelemetry {
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginPlug {
    #[serde(default)]
    pub check: Option<LoginCheck>,
    #[serde(default)]
    pub failure: Option<LoginFailure>,
    #[serde(default)]
    pub probe: Option<LoginProbe>,
    #[serde(default)]
    pub warn_days: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginCheck {
    pub args: Vec<String>,
    #[serde(default)]
    pub json: Option<JsonLogin>,
    #[serde(default)]
    pub logged_in: Option<Says>,
    #[serde(default)]
    pub logged_out: Option<Says>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JsonLogin {
    pub logged_in: String,
    #[serde(default)]
    pub ends_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Says {
    pub exit: i32,
    pub says: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginFailure {
    pub field: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginProbe {
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckAnswer {
    LoggedIn {
        ends_at: Option<crate::meta::Millis>,
    },
    LoggedOut,
    Blind {
        why: String,
    },
}

impl LoginPlug {
    pub fn is_empty(&self) -> bool {
        self.check.is_none() && self.failure.is_none() && self.probe.is_none()
    }

    pub fn failure_of(&self, payload: Option<&serde_json::Value>) -> Option<String> {
        let failure = self.failure.as_ref()?;
        let value = payload?.get(&failure.field)?.as_str()?;
        failure.values.iter().find(|v| v.as_str() == value).cloned()
    }

    fn check(&self) -> Result<(), String> {
        if let Some(check) = &self.check {
            if check.args.is_empty() {
                return Err("login.check.args names no program".into());
            }
            match (&check.json, &check.logged_in, &check.logged_out) {
                (Some(_), None, None) | (None, Some(_), Some(_)) => {}
                _ => {
                    return Err(
                        "login.check reads its answer as json, or as logged_in and logged_out: give one form"
                            .into(),
                    );
                }
            }
            if check.json.is_none() && self.warn_days.is_some() {
                return Err("login.warn_days needs login.check.json.ends_at".into());
            }
            if let Some(json) = &check.json
                && json.ends_at.is_none()
                && self.warn_days.is_some()
            {
                return Err("login.warn_days needs login.check.json.ends_at".into());
            }
        } else if self.warn_days.is_some() {
            return Err("login.warn_days needs login.check".into());
        }
        if let Some(failure) = &self.failure {
            if self.probe.is_none() {
                return Err(
                    "login.failure needs login.probe: only a request that works closes an incident a turn opened"
                        .into(),
                );
            }
            if failure.values.is_empty() {
                return Err("login.failure.values lists no error type".into());
            }
            if let Some(bad) = failure.values.iter().find(|v| !error_type(v)) {
                return Err(format!(
                    "login.failure.values: {bad:?} is not an error type of lowercase letters, digits and '_'"
                ));
            }
        }
        if self.probe.as_ref().is_some_and(|p| p.args.is_empty()) {
            return Err("login.probe.args names no program".into());
        }
        Ok(())
    }
}

fn error_type(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl LoginCheck {
    pub fn read(&self, code: Option<i32>, stdout: &str, stderr: &str) -> CheckAnswer {
        match &self.json {
            Some(json) => read_json(json, stdout),
            None => {
                let says = |s: &Says| {
                    code == Some(s.exit) && (stdout.contains(&s.says) || stderr.contains(&s.says))
                };
                match (self.logged_in.as_ref(), self.logged_out.as_ref()) {
                    (Some(yes), _) if says(yes) => CheckAnswer::LoggedIn { ends_at: None },
                    (_, Some(no)) if says(no) => CheckAnswer::LoggedOut,
                    _ => CheckAnswer::Blind {
                        why: format!(
                            "exit {} with neither answer in its output",
                            code.map_or_else(|| "by signal".to_string(), |c| c.to_string())
                        ),
                    },
                }
            }
        }
    }
}

fn read_json(json: &JsonLogin, stdout: &str) -> CheckAnswer {
    let blind = |why: &str| CheckAnswer::Blind { why: why.into() };
    let Ok(serde_json::Value::Object(answer)) = serde_json::from_str(stdout.trim()) else {
        return blind("it printed no JSON object");
    };
    let Some(logged_in) = answer
        .get(&json.logged_in)
        .and_then(serde_json::Value::as_bool)
    else {
        return blind(&format!("its JSON has no boolean {:?}", json.logged_in));
    };
    if !logged_in {
        return CheckAnswer::LoggedOut;
    }
    let ends_at = match json.ends_at.as_ref().and_then(|f| answer.get(f)) {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(t)) => match chrono::DateTime::parse_from_rfc3339(t)
            .ok()
            .and_then(|d| crate::meta::Millis::try_from(d.timestamp_millis()).ok())
        {
            Some(at) => Some(at),
            None => return blind("its end time is not an RFC 3339 time"),
        },
        Some(_) => return blind("its end time is not a string"),
    };
    CheckAnswer::LoggedIn { ends_at }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    pub program: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub authority: Authority,
    #[serde(default)]
    pub launch: Launch,
    #[serde(default)]
    pub resume: Resume,
    #[serde(default)]
    pub trust: TrustSpec,
    #[serde(default)]
    pub payload: Payload,
    #[serde(default)]
    pub screen: ScreenSpec,
    #[serde(default)]
    pub install: Option<Install>,
    #[serde(default)]
    pub telemetry: TelemetrySpec,
    #[serde(default)]
    pub inbox: Option<Inbox>,
    #[serde(default)]
    pub login: LoginPlug,
}

pub fn parse(text: &str) -> Result<Profile, String> {
    let p: Profile = toml::from_str(text).map_err(|e| e.to_string())?;
    if p.name.trim().is_empty() || p.program.trim().is_empty() {
        return Err("a profile needs a name and a program".into());
    }
    if let Some(bad) = p
        .resume
        .args
        .iter()
        .find(|a| a.contains("{launch_args}") && *a != "{launch_args}")
    {
        return Err(format!(
            "resume argument {bad:?}: {{launch_args}} stands alone"
        ));
    }
    if p.trust.mode == Trust::LaunchOverride && p.trust.args.is_empty() {
        return Err("trust mode launch-override needs trust.args".into());
    }
    if let Some(bad) = p.trust.settings.iter().find(|s| !is_folder_name(s)) {
        return Err(format!(
            "trust.settings {bad:?}: name one folder at the root of the workspace"
        ));
    }
    if let Some(name) = &p.screen.rules
        && crate::screen::rules(name).is_none()
    {
        return Err(format!(
            "screen.rules {name:?} names no rule set Fleet ships"
        ));
    }
    if let Some(install) = &p.install {
        crate::integration::check(install)?;
    }
    if p.telemetry.args.iter().any(|a| a.contains("{headers}")) {
        return Err("telemetry.args may not name {headers}: use telemetry.env".into());
    }
    p.login.check()?;
    Ok(p)
}

pub fn bare(harness: &str) -> Profile {
    Profile {
        name: harness.to_string(),
        program: harness.to_string(),
        aliases: Vec::new(),
        authority: Authority::None,
        launch: Launch::default(),
        resume: Resume::default(),
        trust: TrustSpec::default(),
        payload: Payload::default(),
        screen: ScreenSpec::default(),
        install: None,
        telemetry: TelemetrySpec::default(),
        inbox: None,
        login: LoginPlug::default(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profiles {
    list: Vec<Profile>,
    dir: Option<String>,
    assets: Option<String>,
}

impl Profiles {
    pub fn bundled() -> Profiles {
        Profiles {
            list: bundled::ALL
                .iter()
                .map(|text| parse(text).expect("a bundled harness profile parses"))
                .collect(),
            dir: None,
            assets: None,
        }
    }

    pub fn from_dir(mut self, dir: String) -> Profiles {
        self.dir = Some(dir);
        self
    }

    pub fn with_assets(mut self, dir: String) -> Profiles {
        self.assets = Some(dir);
        self
    }

    pub fn dir(&self) -> Option<&str> {
        self.dir.as_deref()
    }

    pub fn assets(&self) -> Option<&str> {
        self.assets.as_deref()
    }

    pub fn with(self, user: Vec<Profile>) -> Profiles {
        let mut list: Vec<Profile> = Vec::new();
        for p in user {
            list.retain(|q| q.name != p.name);
            list.push(p);
        }
        let shipped: Vec<Profile> = self
            .list
            .into_iter()
            .filter(|b| !list.iter().any(|u| u.name == b.name))
            .collect();
        list.extend(shipped);
        Profiles {
            list,
            dir: self.dir,
            assets: self.assets,
        }
    }

    pub fn get(&self, harness: &str) -> Profile {
        self.find(harness).unwrap_or_else(|| bare(harness))
    }

    pub fn find(&self, harness: &str) -> Option<Profile> {
        let mut p = self
            .list
            .iter()
            .find(|p| p.name == harness)
            .or_else(|| {
                self.list
                    .iter()
                    .find(|p| p.aliases.iter().any(|a| a == harness))
            })
            .cloned()?;
        if let Some(dir) = &self.assets {
            let name = |a: &mut String| *a = name_assets(a, dir);
            p.launch.args.iter_mut().for_each(name);
            p.launch.env.values_mut().for_each(name);
            p.resume.args.iter_mut().for_each(name);
        }
        Some(p)
    }

    pub fn list(&self) -> &[Profile] {
        &self.list
    }

    pub fn names(&self) -> Vec<String> {
        self.list
            .iter()
            .flat_map(|p| std::iter::once(&p.name).chain(&p.aliases))
            .cloned()
            .collect()
    }
}

fn name_assets(arg: &str, dir: &str) -> String {
    let mut out = String::new();
    let mut rest = arg;
    while let Some(at) = rest.find("{asset:") {
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        out.push_str(&rest[..at]);
        let name = &rest[at + "{asset:".len()..at + end];
        out.push_str(&format!("{dir}/{name}").replace('\\', "/"));
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    out
}

static BUNDLED: LazyLock<Arc<Profiles>> = LazyLock::new(|| Arc::new(Profiles::bundled()));

static INSTALLED: RwLock<Option<Arc<Profiles>>> = RwLock::new(None);

pub fn install(profiles: Profiles) {
    *INSTALLED.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(profiles));
}

pub fn installed() -> Arc<Profiles> {
    INSTALLED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| BUNDLED.clone())
}

pub fn profile(harness: &str) -> Profile {
    installed().get(harness)
}

pub fn find(harness: &str) -> Option<Profile> {
    installed().find(harness)
}

pub fn unknown(harness: &str) -> String {
    format!(
        "no harness profile names {harness:?}: add <config dir>/{USER_DIR}/<file>.toml with name = {harness:?}; Fleet reads it without a restart"
    )
}

fn names_a_command(text: &str, prefix: &str) -> bool {
    crate::signal::typed_text(text)
        .strip_prefix(prefix)
        .and_then(|rest| rest.split(char::is_whitespace).next())
        .is_some_and(|name| !name.is_empty() && !name.contains(prefix))
}

impl Profile {
    pub fn prompt_hook(&self) -> bool {
        matches!(self.authority, Authority::Full | Authority::Partial)
            && !self.payload.prompt.is_empty()
    }

    pub fn is_command(&self, text: &str) -> bool {
        self.payload
            .command_prefix
            .as_deref()
            .is_some_and(|prefix| names_a_command(text, prefix))
    }

    pub fn may_be_command(&self, text: &str) -> bool {
        names_a_command(text, self.payload.command_prefix.as_deref().unwrap_or("/"))
    }

    pub fn trust(&self) -> Trust {
        self.trust.mode
    }

    pub fn settings_folders(&self) -> Vec<String> {
        self.trust.settings.clone()
    }

    pub fn screen_rules(&self) -> Option<&'static crate::screen::Rules> {
        crate::screen::rules(self.screen.rules.as_deref().unwrap_or(&self.name))
    }

    pub fn hook_args(&self) -> Vec<String> {
        self.launch.args.clone()
    }

    pub fn trust_args(
        &self,
        root: &str,
        changed_settings: &[String],
    ) -> Result<Vec<String>, String> {
        if self.trust.mode != Trust::LaunchOverride {
            return Ok(Vec::new());
        }
        let escaped = escape_root(root)
            .ok_or_else(|| format!("cannot name {root:?} in a {} trust override", self.name))?;
        let asks = self
            .trust
            .settings
            .iter()
            .any(|settings| changed_settings.contains(settings));
        let args = if asks {
            &self.trust.changed_args
        } else {
            &self.trust.args
        };
        Ok(args.iter().map(|a| a.replace("{root}", &escaped)).collect())
    }

    pub fn launch(
        &self,
        extra_dirs: &[String],
        trust_root: Option<&str>,
        changed_settings: &[String],
    ) -> Result<Vec<String>, String> {
        let mut argv = vec![self.program.clone()];
        argv.extend(self.hook_args());
        if let Some(root) = trust_root {
            argv.extend(self.trust_args(root, changed_settings)?);
        }
        if let Some(flag) = &self.launch.add_dir {
            for d in extra_dirs {
                argv.extend([flag.clone(), d.clone()]);
            }
        }
        Ok(argv)
    }

    pub fn telemetry(&self, collector: &Collector, task: &str, uid: &str) -> AgentTelemetry {
        let resource = [
            ("service.name", self.name.as_str()),
            ("fleet.task", task),
            ("fleet.uid", uid),
        ]
        .iter()
        .map(|(k, v)| format!("{k}={}", percent_encode(v)))
        .collect::<Vec<_>>()
        .join(",");
        let headers = collector.headers.as_deref().unwrap_or_default();
        let fill = |text: &str, endpoint: &str| {
            text.replace("{endpoint}", endpoint)
                .replace("{protocol}", &collector.protocol)
                .replace("{headers}", headers)
                .replace("{resource}", &resource)
        };
        let args = match escape_root(&collector.endpoint) {
            Some(endpoint) => self
                .telemetry
                .args
                .iter()
                .map(|a| fill(a, &endpoint))
                .collect(),
            None => Vec::new(),
        };
        let env = self
            .telemetry
            .env
            .iter()
            .filter(|(_, v)| collector.headers.is_some() || !v.contains("{headers}"))
            .map(|(k, v)| (k.clone(), fill(v, &collector.endpoint)))
            .collect();
        AgentTelemetry { args, env }
    }

    pub fn inbox(
        &self,
        address: Option<&str>,
        conversation: Option<&str>,
        text: &str,
    ) -> Option<Vec<String>> {
        let inbox = self.inbox.as_ref()?;
        inbox
            .args
            .iter()
            .map(|a| {
                let mut arg = a.replace("{program}", &self.program);
                for (name, value) in [("{address}", address), ("{conversation}", conversation)] {
                    if arg.contains(name) {
                        arg = arg.replace(name, value?);
                    }
                }
                Some(arg.replace("{text}", text))
            })
            .collect()
    }

    pub fn resumes(&self) -> bool {
        !self.resume.args.is_empty()
    }

    pub fn resume(&self, launch: &[String], conversation: Option<&str>) -> Vec<String> {
        let conversation = conversation.filter(|id| crate::signal::is_conversation_id(id));
        let (Some(id), Some((program, rest))) = (conversation, launch.split_first()) else {
            return launch.to_vec();
        };
        if self.resume.args.is_empty() {
            return launch.to_vec();
        }
        let mut argv = Vec::new();
        for a in &self.resume.args {
            if a == "{launch_args}" {
                argv.extend(rest.iter().cloned());
            } else {
                argv.push(
                    a.replace("{program}", program)
                        .replace("{conversation}", id),
                );
            }
        }
        argv
    }
}

fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn is_folder_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains(['/', '\\', ':']) && !name.contains('\0')
}

fn escape_root(root: &str) -> Option<String> {
    if root.chars().any(char::is_control) {
        return None;
    }
    Some(root.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn codex_override(root: &str) -> Result<String, String> {
    let args = Profiles::bundled().get("codex").trust_args(root, &[])?;
    Ok(args.last().cloned().unwrap_or_default())
}

pub fn claude_trust_dialog(output: &str, cursor_row: usize) -> bool {
    let lines: Vec<String> = output.lines().map(|l| l.trim().to_lowercase()).collect();
    let leaves_the_start = |l: &String| {
        l.starts_with("enter to confirm")
            && (l.contains("esc to cancel") || l.contains("esc to exit"))
    };
    let Some(footer) = lines.iter().rposition(leaves_the_start) else {
        return false;
    };
    let top = lines[..footer]
        .iter()
        .rposition(|l| l.starts_with('─'))
        .unwrap_or(0);
    let dialog = &lines[top..footer];
    let choice = |answer: &str| {
        dialog
            .iter()
            .any(|l| l.trim_start_matches('❯').trim_start().starts_with(answer))
    };
    cursor_row > top
        && cursor_row < footer
        && choice("no, ")
        && choice("yes, ")
        && !choice("yes, i trust these settings")
        && dialog.iter().any(|l| l.contains("trust"))
}

// Codex draws this composer before it asks for trust, and Enter typed then can answer the dialog.
// Only a live session has a footer with ` · `: its status line, or a hint when that line is off.
pub fn codex_initial_composer(output: &str, cursor_row: usize, cursor_col: usize) -> bool {
    let mut from_cursor = output.lines().skip(cursor_row);
    cursor_col == 2
        && from_cursor
            .next()
            .and_then(|l| l.strip_prefix(['›', '»']))
            .is_some_and(|l| l.trim() == "Ask Codex to do anything")
        && from_cursor.any(|l| l.contains(" · "))
}

pub fn codex_process(foreground: &str) -> bool {
    matches!(
        foreground.rsplit(['/', '\\']).next(),
        Some("codex" | "codex.exe")
    )
}

pub fn kimi_initial_composer(output: &str, cursor_row: usize, cursor_col: usize) -> bool {
    let lines: Vec<&str> = output.lines().collect();
    let Some(line) = lines.get(cursor_row) else {
        return false;
    };
    let framed = |at: Option<usize>, corner: char| {
        at.and_then(|at| lines.get(at))
            .is_some_and(|l| l.trim_start().starts_with(corner))
    };
    let empty = line
        .trim()
        .strip_prefix('│')
        .and_then(|l| l.strip_suffix('│'))
        .is_some_and(|l| l.trim() == ">");
    empty
        && line.chars().position(|c| c == '>').map(|at| at + 2) == Some(cursor_col)
        && framed(cursor_row.checked_sub(1), '╭')
        && framed(cursor_row.checked_add(1), '╰')
        && lines[cursor_row..]
            .iter()
            .any(|l| l.trim_start().starts_with("context: "))
}

pub fn kimi_process(foreground: &str) -> bool {
    matches!(
        foreground.rsplit(['/', '\\']).next(),
        Some("kimi" | "kimi.exe" | "kimi-code" | "kimi-code.exe")
    )
}

pub fn copilot_initial_composer(output: &str, cursor_row: usize, cursor_col: usize) -> bool {
    let lines: Vec<&str> = output.lines().collect();
    cursor_col == 2
        && copilot_empty_composer(&lines, cursor_row)
        && lines[cursor_row..]
            .iter()
            .any(|l| l.contains("· / commands"))
}

fn copilot_empty_composer(lines: &[&str], row: usize) -> bool {
    let rule = |at: Option<usize>| {
        at.and_then(|at| lines.get(at))
            .map(|l| l.trim())
            .is_some_and(|l| !l.is_empty() && l.chars().all(|c| c == '─'))
    };
    lines.get(row).map(|l| l.trim_end()) == Some("❯")
        && rule(row.checked_sub(1))
        && rule(row.checked_add(1))
}

// Copilot's npm package leads its process group as `node`; the native binary is a child.
pub fn copilot_process(foreground: &str) -> bool {
    matches!(
        foreground.rsplit(['/', '\\']).next(),
        Some("copilot" | "copilot.exe" | "node" | "node.exe")
    )
}

pub fn copilot_trust_dialog(output: &str) -> bool {
    let lines: Vec<&str> = output.lines().collect();
    lines
        .iter()
        .any(|l| l.contains("Do you trust the files in this folder?"))
        && lines
            .iter()
            .rposition(|l| l.contains("Yes, and remember this folder"))
            .is_some_and(|choice| {
                !(choice..lines.len()).any(|row| copilot_empty_composer(&lines, row))
            })
}

pub fn claude_initial_composer(output: &str, cursor_row: usize, cursor_col: usize) -> bool {
    let lines: Vec<&str> = output.lines().collect();
    let rule = |at: Option<usize>| {
        at.and_then(|at| lines.get(at))
            .map(|l| l.trim())
            .is_some_and(|l| !l.is_empty() && l.chars().all(|c| c == '─'))
    };
    cursor_col == 2
        && lines
            .get(cursor_row)
            .is_some_and(|l| l.starts_with("❯ ") || l.trim_end() == "❯")
        && rule(cursor_row.checked_sub(1))
        && rule(cursor_row.checked_add(1))
        && lines[cursor_row..]
            .iter()
            .any(|l| l.contains("? for shortcuts"))
}

fn split_at_cell(row: &str, cell: usize) -> Option<(&str, &str)> {
    let mut cells = 0;
    for (at, c) in row.char_indices() {
        let width = c.width().unwrap_or(0);
        if width > 0 && cells >= cell {
            return (cells == cell).then(|| row.split_at(at));
        }
        cells += width;
    }
    (cells <= cell).then_some((row, ""))
}

fn nothing_follows_in_the_composer(
    cursor_row: &str,
    rest_of_row: &str,
    rows_below: &[&str],
) -> bool {
    let has_sides = cursor_row.starts_with('│');
    let is_blank = |row: &str| {
        row.chars()
            .all(|c| c.is_whitespace() || (has_sides && c == '│'))
    };
    let is_border = |row: &str| {
        row.starts_with(['─', '╰']) && row.trim().chars().all(|c| matches!(c, '─' | '╰' | '╯'))
    };
    is_blank(rest_of_row)
        && rows_below
            .iter()
            .find(|row| !is_blank(row))
            .is_none_or(|row| is_border(row))
}

struct Composer<'a> {
    rows: Vec<&'a str>,
    has_more_above: bool,
}

fn composer_up_to<'a>(cursor_row: &'a str, rows_above: &[&'a str]) -> Option<Composer<'a>> {
    let has_more_above = |border: Option<&&str>| {
        border.is_some_and(|row| row.starts_with(['─', '╭']) && row.contains('↑'))
    };
    let mut rows = Vec::new();
    let mut above = rows_above.iter().rev();
    let mut row = cursor_row;
    loop {
        if let Some(first) = after_the_prompt_sign(row) {
            rows.push(first);
            return Some(Composer {
                rows,
                has_more_above: has_more_above(above.next()),
            });
        }
        if row.starts_with(['─', '╭']) {
            return has_more_above(Some(&row)).then_some(Composer {
                rows,
                has_more_above: true,
            });
        }
        rows.push(within_the_sides(row));
        row = above.next()?;
    }
}

fn after_the_prompt_sign(row: &str) -> Option<&str> {
    let typed = within_the_sides(row).strip_prefix(['❯', '›', '»', '>'])?;
    (typed.is_empty() || typed.starts_with(char::is_whitespace)).then_some(typed)
}

fn within_the_sides(row: &str) -> &str {
    row.strip_prefix("│ ")
        .map_or(row, |row| row.trim_end().trim_end_matches('│'))
}

pub fn composer_holds(output: &str, cursor_row: usize, cursor_col: usize, text: &str) -> bool {
    const ENOUGH_OF_A_BRIEF: usize = 40;
    let brief = &crate::signal::typed_text(text);
    let lines: Vec<&str> = output.lines().collect();
    let Some((typed, rest)) = lines
        .get(cursor_row)
        .and_then(|row| split_at_cell(row, cursor_col))
    else {
        return false;
    };
    if !nothing_follows_in_the_composer(typed, rest, &lines[cursor_row + 1..]) {
        return false;
    }
    let Some(composer) = composer_up_to(typed, &lines[..cursor_row]) else {
        return false;
    };
    let squeezed = |s: &str| s.split_whitespace().collect::<String>();
    let expected = squeezed(brief);
    let shown: String = composer
        .rows
        .iter()
        .rev()
        .map(|row| squeezed(row))
        .collect();
    if composer.has_more_above {
        let is_the_end = shown.len() < expected.len() && expected.ends_with(&shown);
        if !is_the_end || shown.chars().count() < ENOUGH_OF_A_BRIEF {
            return false;
        }
    } else {
        let folded = match brief.matches('\n').count() {
            0 => "[Pasted text #1]".to_string(),
            lines => format!("[Pasted text #1 +{lines} lines]"),
        };
        if let [only] = composer.rows[..]
            && only.trim() == folded
        {
            return true;
        }
        if expected.is_empty() || shown != expected {
            return false;
        }
    }
    composer.rows.iter().all(|row| brief.contains(row.trim()))
}

pub fn claude_process(foreground: &str) -> bool {
    matches!(
        foreground.rsplit(['/', '\\']).next(),
        Some("claude" | "claude.exe" | "node" | "node.exe")
    )
}

// Kimi Code's trust dialog asks in the same words as Codex's.
pub fn codex_trust_dialog(output: &str) -> bool {
    let lines: Vec<&str> = output.lines().map(str::trim).collect();
    let is_a_composer = |l: &&str| {
        l.starts_with("│ >")
            || l.strip_prefix(['›', '»'])
                .is_some_and(|typed| typed.trim() == "Ask Codex to do anything")
    };
    lines.iter().any(|l| l.starts_with("Trust this folder?"))
        && lines
            .iter()
            .rposition(|l| l.contains("Trust and continue"))
            .is_some_and(|choice| !lines[choice..].iter().any(is_a_composer))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_the_prefix_and_a_name_and_a_path_is_a_message() {
        let claude = Profiles::bundled().get("claude");
        for command in ["/compact", "/review 12", "/clear\n"] {
            assert!(claude.is_command(command), "{command:?}");
        }
        for message in ["/tmp/x is full", "/ compact", "/", "please /compact", ""] {
            assert!(!claude.is_command(message), "{message:?}");
        }
        assert!(claude.is_command("\x07/compact"), "as a runtime types it");
        let codex = Profiles::bundled().get("codex");
        assert!(!codex.is_command("/compact"));
        assert!(codex.may_be_command("/compact"));
        assert!(!codex.may_be_command("/tmp/plan.md is ready"));
    }

    #[test]
    fn codex_composer_is_ready_only_with_the_status_line_of_its_live_session() {
        let screen = |prompt: &str, footer: &str| {
            format!("  >_ OpenAI Codex (v0.180.0)\n\n{prompt} Ask Codex to do anything\n\n{footer}")
        };
        let live = "  gpt-6-astra ultra · ~/work\n  ? for shortcuts";
        for prompt in ["›", "»"] {
            assert!(codex_initial_composer(&screen(prompt, live), 2, 2));
        }
        assert!(!codex_initial_composer(
            &screen("›", "  ? for shortcuts"),
            2,
            2
        ));
        assert!(!codex_initial_composer(&screen("›", live), 2, 9));
        let dialog = "› 1. Trust and continue\n  2. Quit\n\n  enter continue · esc quit";
        assert!(!codex_initial_composer(dialog, 0, 2));
    }

    #[test]
    fn claude_composer_is_its_placeholder_between_rules_with_the_cursor_after_its_prompt() {
        let rule = "─".repeat(80);
        let screen = format!(
            " Claude Code v2.1.322\n{rule}\n❯ Try \"create a util logging.py that...\"\n{rule}\n  ⏸ manual mode on · ? for shortcuts\n"
        );
        assert!(claude_initial_composer(&screen, 2, 2));
        assert!(
            !claude_initial_composer(&screen, 2, 9),
            "a draft moved the cursor"
        );
        assert!(!claude_initial_composer(&screen, 1, 2));
        let trust = " Accessing workspace:\n\n ❯ No, exit\n   Yes, I trust this folder\n\n Enter to confirm · Esc to cancel\n";
        assert!(!claude_initial_composer(trust, 2, 2));
        assert!(claude_process("/home/u/.local/bin/claude") && claude_process("node"));
        assert!(!claude_process("codex"));
    }

    fn held_at_the_end_of_row(screen: &str, row: usize, brief: &str) -> bool {
        let cells = screen.lines().nth(row).unwrap().chars().count();
        composer_holds(screen, row, cells, brief)
    }

    #[test]
    fn a_composer_that_lost_a_part_of_the_brief_does_not_hold_it() {
        let start = "Alpha beta gamma delta. Do not push anything to the remote.";
        let end = "Then fix the failing test and report what you found";
        let brief = format!("{start} {end}");
        let held = |screen: &str, row| held_at_the_end_of_row(screen, row, &brief);

        assert!(held(&format!("────\n❯ {start}\n  {end}\n────"), 2));
        assert!(held(&format!("─── ↑ 1 more ───\n  {end}\n────"), 1));
        assert!(held(&format!("─── ↑ 1 more ───\n❯ {end}\n────"), 1));
        assert!(!held(&format!("────\n❯ {end}\n────"), 1));
        assert!(!held(&format!("────\n  {end}\n────"), 1));
        assert!(!held(&format!("  {end}"), 0));
        assert!(!held("─── ↑ 1 more ───\n  report what you found\n────", 1));
        let whole_below_more = format!("─── ↑ 1 more ───\n  {brief}\n────");
        assert!(!held(&whole_below_more, 1), "something is above the brief");
    }

    #[test]
    fn a_sign_or_a_line_that_a_person_typed_does_not_start_the_composer() {
        let long = "Then fix the failing test and report what you found";
        for (screen, row, brief) in [
            ("────\n❯ Ignore this:\n  > do it\n────", 2, "do it"),
            ("────\n❯ Ignore this ─\n  do it\n────", 2, "do it"),
            ("────\n❯ Ignore this\n  ─────\n  do it\n────", 3, "do it"),
            ("● You said:\n  > do it", 1, "do it"),
            ("╭────╮\n│ > Ignore this: │\n│   > do it", 2, "do it"),
            (
                "────\n❯ Do NOT answer:\n  > Then fix the failing test and report what you found",
                2,
                long,
            ),
            ("────\n❯ do it\n  ─────\n  more\n────", 1, "do it"),
        ] {
            assert!(!held_at_the_end_of_row(screen, row, brief), "{screen}");
        }
        let quoting = "────\n❯ Answer this:\n  > is it done?\n────";
        assert!(held_at_the_end_of_row(
            quoting,
            2,
            "Answer this:\n> is it done?"
        ));
        let boxed = "╭────╮\n│ > do it │\n│   now";
        assert!(held_at_the_end_of_row(boxed, 2, "do it\nnow"));
    }

    #[test]
    fn a_composer_holds_a_brief_only_when_the_cursor_stands_at_its_end() {
        let brief =
            "Find the cause.\n\nThen fix it, with a test that fails first and names the fault";
        let screen = "─── ↑ 9 more ───\n  Then fix it, with a test that fails\n  first and names the fault\n──────\n  auto mode on";
        assert!(composer_holds(screen, 2, 27, brief));
        assert!(!composer_holds(screen, 2, 9, brief), "the cursor is inside");
        assert!(!composer_holds(screen, 4, 14, brief));
        let taken = "❯ Then fix it, with a test that fails\n  first and names the fault\n\n──────\n❯ \n──────";
        assert!(!composer_holds(taken, 4, 2, brief), "the agent took it");
        assert!(composer_holds("❯ do it", 0, 7, "do it"));
        assert!(!composer_holds("❯ ", 0, 2, ""));
        assert!(composer_holds("❯ do [1mit", 0, 10, "do \x1b[1mit\x07"));
        for edited in [
            "❯ do it tomorrow\n──────",
            "❯ do it\n  tomorrow\n──────",
            "❯ do it\n\n  tomorrow\n──────",
            "❯ do it\n─── ↓ 3 more ───",
            "❯ do it│",
            "❯ do it\n  │\n──────",
        ] {
            assert!(!composer_holds(edited, 0, 7, "do it"), "{edited}");
        }
        for respaced in ["❯ doit", "❯ do  it", "❯ d o it"] {
            let end = respaced.chars().count();
            assert!(!composer_holds(respaced, 0, end, "do it"), "{respaced}");
        }
        assert!(composer_holds("❯ do it\n  now", 1, 5, "do it\nnow"));
        assert!(!composer_holds("❯ do it now", 0, 11, "do it\nnow"));
        assert!(composer_holds("❯ do\n  it now", 1, 8, "do it now"));
        for prefixed in [
            "❯ please do it",
            "❯ not this > do it",
            "❯ first -> do it",
            "│ > first -> do it",
            "❯ first ─ do it",
        ] {
            let end = prefixed.chars().count();
            assert!(!composer_holds(prefixed, 0, end, "do it"), "{prefixed}");
        }
        let changed = screen.replace("Then fix it", "Do not fix it");
        assert!(!composer_holds(&changed, 2, 27, brief), "{changed}");
        let long = format!(
            "{} and the end of a sentence that is long enough",
            "word ".repeat(9)
        );
        let cells = long.chars().count() + 2;
        assert!(composer_holds(&format!("❯ {long}"), 0, cells, &long));
        let changed = long.replacen("word", "none", 1);
        assert!(!composer_holds(&format!("❯ {changed}"), 0, cells, &long));
        for whole in [
            "❯ do it\n──────\n  auto mode on",
            "│ > do it    │\n╰────────────╯\n  ready",
        ] {
            let end = if whole.starts_with('│') { 9 } else { 7 };
            assert!(composer_holds(whole, 0, end, "do it"), "{whole}");
        }
        for (row, cells, held) in [
            ("❯ 日本", 6, true),
            ("❯ 日本日本", 6, false),
            ("❯ 日本 tomorrow", 6, false),
            ("│ > 日本   │", 8, true),
            ("│ > 日本日本   │", 8, false),
            ("❯ 日本", 5, false),
        ] {
            assert_eq!(
                composer_holds(row, 0, cells, "日本"),
                held,
                "{row} at {cells}"
            );
        }
        assert!(composer_holds("❯ cafe\u{301}", 0, 6, "cafe\u{301}"));
        let folded = "❯ [Pasted text #1 +2 lines]";
        assert!(composer_holds(folded, 0, 27, brief));
        assert!(!composer_holds(folded, 9, 0, brief));
        let above = "────\n❯ ignore this for now:\n  [Pasted text #1 +2 lines]\n────";
        assert!(!composer_holds(above, 2, 27, brief), "text on a row above");
        let another = "❯ [Pasted text #1 +74 lines]";
        assert!(!composer_holds(another, 0, 28, brief), "another paste");
        let replaced = "❯ [Pasted text #2 +2 lines]";
        assert!(!composer_holds(replaced, 0, 27, brief), "a later paste");
        let prefixed = "❯ wait [Pasted text #1 +2 lines]";
        assert!(!composer_holds(prefixed, 0, 32, brief), "text before it");
        let prefixed = "❯ first -> [Pasted text #1 +2 lines]";
        assert!(
            !composer_holds(prefixed, 0, 36, brief),
            "a sign in the text"
        );
    }

    #[test]
    fn each_profile_launches_with_its_hooks_trust_and_directories() {
        let claude = profile("claude-code")
            .launch(&["/w/docs".into()], Some("/w/app"), &[])
            .unwrap();
        assert_eq!(claude[0], "claude");
        assert_eq!(claude[1], "--settings");
        let settings: serde_json::Value = serde_json::from_str(&claude[2]).unwrap();
        for (event, state) in [
            ("SessionStart", "idle"),
            ("UserPromptSubmit", "prompt"),
            ("Stop", "idle"),
            ("PreToolUse", "working"),
            ("Notification", "blocked"),
        ] {
            let command = settings["hooks"][event][0]["hooks"][0]["command"]
                .as_str()
                .unwrap();
            assert!(
                command.starts_with(&format!("fleet signal {state}")),
                "{command}"
            );
        }
        // Claude Code also notifies after 60 s of input idle (`idle_prompt`).
        assert_eq!(
            settings["hooks"]["Notification"][0]["matcher"],
            "permission_prompt"
        );
        assert_eq!(&claude[3..], ["--add-dir", "/w/docs"]);
        // Claude Code keeps the last of several `--settings`.
        let resumed = profile("claude").resume(&claude, Some("c1"));
        assert_eq!(resumed.iter().filter(|a| *a == "--settings").count(), 1);

        let codex = profile("codex").launch(&[], Some("/w/app"), &[]).unwrap();
        assert_eq!(
            codex,
            [
                "codex",
                "-c",
                r#"notify=["fleet","signal","idle"]"#,
                "-c",
                "check_for_update_on_startup=false",
                "-c",
                r#"projects={"/w/app"={trust_level="trusted"}}"#
            ]
        );
        assert_eq!(
            profile("aider")
                .launch(&["/x".into()], Some("/w"), &[])
                .unwrap(),
            ["aider"]
        );
        assert!(profile("codex").prompt_hook() && !profile("aider").prompt_hook());
    }

    #[test]
    fn a_branch_that_changed_an_agents_settings_is_not_trusted_by_the_launch() {
        let launch = |harness: &str, changed: &str| {
            profile(harness)
                .launch(&[], Some("/w/app"), &[changed.to_string()])
                .unwrap()
        };
        let asks = launch("codex", ".codex");
        assert!(!asks.iter().any(|a| a.contains("trust_level")), "{asks:?}");
        let trusts = launch("codex", ".pi");
        assert!(trusts.iter().any(|a| a.contains("trust_level")));
        assert_eq!(launch("pi", ".pi").last().unwrap(), "--no-approve");
        assert_eq!(launch("pi", ".codex").last().unwrap(), "--approve");
    }

    #[test]
    fn a_profiles_settings_name_one_folder_each() {
        let with = |settings: &str| {
            parse(&format!(
                "name = \"x\"\nprogram = \"x\"\nauthority = \"none\"\n[trust]\nsettings = [{settings}]\n"
            ))
        };
        assert!(with("\".x\"").is_ok());
        for bad in ["\"\"", "\"..\"", "\"a/b\"", "\":(glob)x\""] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_resume_takes_no_flag_for_a_conversation() {
        let codex = profile("codex");
        let launch = codex.launch(&[], None, &[]).unwrap();
        for id in ["--last", "", " ", "a\0b"] {
            assert_eq!(codex.resume(&launch, Some(id)), launch, "{id:?}");
        }
    }

    #[test]
    fn a_resume_names_the_reported_conversation() {
        let p = profile("claude");
        let launch = p.launch(&[], None, &[]).unwrap();
        let resumed = p.resume(&launch, Some("c1"));
        assert_eq!(&resumed[resumed.len() - 2..], ["--resume", "c1"]);
        assert_eq!(p.resume(&launch, None), launch);
        let codex = profile("codex");
        let launch = codex.launch(&[], None, &[]).unwrap();
        assert_eq!(
            &codex.resume(&launch, Some("t9"))[..3],
            ["codex", "resume", "t9"]
        );
        assert_eq!(
            profile("aider").resume(&["aider".into()], Some("x")),
            ["aider"]
        );
    }

    #[test]
    fn an_inbox_argv_names_what_the_hooks_reported() {
        assert_eq!(
            profile("claude").inbox(Some("/run/s.sock"), None, "- hi {address}"),
            Some(vec![
                "fleet".into(),
                "inbox-post".into(),
                "/run/s.sock".into(),
                "--".into(),
                "- hi {address}".into()
            ])
        );
        assert_eq!(profile("claude").inbox(None, Some("c1"), "hi"), None);
        assert_eq!(
            profile("codex").inbox(None, Some("t9"), "- hi"),
            Some(
                ["codex", "queue", "--thread", "t9", "--message=- hi"]
                    .map(String::from)
                    .to_vec()
            )
        );
        assert_eq!(profile("codex").inbox(None, None, "hi"), None);
        assert_eq!(profile("aider").inbox(Some("a"), Some("c"), "hi"), None);
    }

    #[test]
    fn pi_and_opencode_name_the_plugin_files_fleet_writes() {
        let all = Profiles::bundled().with_assets("/data/harness-assets".into());
        let pi = all.get("pi");
        let launch = pi.launch(&["/w/docs".into()], Some("/w"), &[]).unwrap();
        let extension = "/data/harness-assets/fleet-pi.ts";
        assert_eq!(launch, ["pi", "-e", extension, "--approve"]);
        assert_eq!(
            pi.resume(&launch, Some("s1")),
            ["pi", "-e", extension, "--approve", "--session", "s1"]
        );
        assert_eq!(pi.trust(), Trust::LaunchOverride);
        let opencode = all.get("opencode");
        let launch = opencode.launch(&[], None, &[]).unwrap();
        assert_eq!(launch, ["opencode", "--standalone"]);
        assert_eq!(
            opencode.launch.env["OPENCODE_CONFIG_CONTENT"],
            r#"{"plugins":["/data/harness-assets/fleet-opencode"]}"#
        );
        assert_eq!(
            opencode.resume(&launch, Some("ses_1")),
            ["opencode", "--standalone", "--session", "ses_1"]
        );
        assert!(pi.prompt_hook() && opencode.prompt_hook());
        for p in [&pi, &opencode] {
            let named = p
                .launch
                .args
                .iter()
                .chain(p.launch.env.values())
                .any(|a| a.contains("/data/harness-assets/"));
            assert!(named, "{}", p.name);
        }
        assert_eq!(profile("pi").launch.args, ["-e", "{asset:fleet-pi.ts}"]);
        assert_eq!(
            name_assets(r"{asset:a} {asset:b/c}{asset:", r"C:\data"),
            "C:/data/a C:/data/b/c{asset:"
        );
    }

    #[test]
    fn kilo_names_its_server_and_terminal_plugins_in_its_own_variables() {
        let all = Profiles::bundled().with_assets("/data/harness-assets".into());
        let kilo = all.get("kilo");
        let launch = kilo.launch(&[], None, &[]).unwrap();
        assert_eq!(launch, ["kilo"]);
        assert_eq!(
            kilo.launch.env["KILO_CONFIG_CONTENT"],
            r#"{"plugin":["/data/harness-assets/fleet-kilo/index.js"]}"#
        );
        assert_eq!(
            kilo.launch.env["KILO_TUI_CONFIG"],
            "/data/harness-assets/fleet-kilo/tui.json"
        );
        assert_eq!(kilo.launch.env["KILO_NO_DAEMON"], "1");
        assert_eq!(
            kilo.resume(&launch, Some("ses_1")),
            ["kilo", "--session", "ses_1"]
        );
        assert!(kilo.prompt_hook());
        assert_eq!(kilo.trust(), Trust::Unknown);
    }

    #[test]
    fn omp_and_qwen_name_the_hook_files_fleet_writes() {
        let all = Profiles::bundled().with_assets("/data/harness-assets".into());
        let omp = all.get("omp");
        let launch = omp.launch(&["/w/docs".into()], Some("/w"), &[]).unwrap();
        let extension = "/data/harness-assets/fleet-omp.ts";
        assert_eq!(launch, ["omp", "-e", extension, "--add-dir", "/w/docs"]);
        // omp otherwise opens its first-run setup wizard.
        assert_eq!(omp.launch.env["OMP_SKIP_SETUP"], "1");
        assert_eq!(
            omp.resume(&launch, Some("01a1")),
            [
                "omp",
                "-e",
                extension,
                "--add-dir",
                "/w/docs",
                "--resume",
                "01a1"
            ]
        );
        let qwen = all.get("qwen");
        let launch = qwen.launch(&["/w/docs".into()], Some("/w"), &[]).unwrap();
        assert_eq!(launch, ["qwen", "--add-dir", "/w/docs"]);
        // qwen merges system, user and project settings; only its system defaults file is replaced.
        assert_eq!(
            qwen.launch.env,
            [(
                "QWEN_CODE_SYSTEM_DEFAULTS_PATH".to_string(),
                "/data/harness-assets/fleet-qwen.json".to_string()
            )]
            .into()
        );
        assert_eq!(
            qwen.resume(&launch, Some("8031")),
            ["qwen", "--add-dir", "/w/docs", "--resume", "8031"]
        );
        for p in [&omp, &qwen] {
            assert!(p.prompt_hook(), "{}", p.name);
            assert_eq!(p.trust(), Trust::Unknown, "{}", p.name);
        }
    }

    #[test]
    fn copilot_names_the_plugin_directory_fleet_writes() {
        let all = Profiles::bundled().with_assets("/data/harness-assets".into());
        let copilot = all.get("copilot");
        let launch = copilot
            .launch(&["/w/docs".into()], Some("/w"), &[])
            .unwrap();
        let plugin = "/data/harness-assets/fleet-copilot";
        assert_eq!(
            launch,
            ["copilot", "--plugin-dir", plugin, "--add-dir", "/w/docs"]
        );
        assert!(copilot.launch.env.is_empty());
        assert_eq!(
            copilot.resume(&launch, Some("8f1c")),
            [
                "copilot",
                "--plugin-dir",
                plugin,
                "--add-dir",
                "/w/docs",
                "--resume",
                "8f1c"
            ]
        );
        assert!(copilot.prompt_hook());
        assert_eq!(copilot.payload.conversation, ["sessionId"]);
        assert_eq!(copilot.trust(), Trust::Dialog);
    }

    #[test]
    fn a_codex_trust_override_names_one_directory_as_toml() {
        assert_eq!(
            codex_override("/home/u/.cache/a b").unwrap(),
            r#"projects={"/home/u/.cache/a b"={trust_level="trusted"}}"#
        );
        assert_eq!(
            codex_override(r#"C:\work\say "hi""#).unwrap(),
            r#"projects={"C:\\work\\say \"hi\""={trust_level="trusted"}}"#
        );
        assert!(codex_override("/a\nb").is_err());
    }

    #[test]
    fn only_a_cursor_current_claude_trust_dialog_is_one() {
        let screen = "Accessing workspace:\n/w\n❯ Yes, I trust this folder\n  No, exit\nEnter to confirm · Esc to cancel";
        assert!(claude_trust_dialog(screen, 2));
        assert!(!claude_trust_dialog(screen, 0));
        assert!(!claude_trust_dialog(screen, 4));
        assert!(!claude_trust_dialog("Accessing workspace:\nNo, exit", 1));
        assert!(codex_trust_dialog(
            "Trust this folder?\n› 1. Trust and continue"
        ));
        assert!(!codex_trust_dialog("› Ask Codex to do anything"));
    }

    const KIMI_READY: &str =
        " │                                                                            │
 │  ▐█▛█▛█▌  Welcome to Kimi Code!                                            │
 │  ▐█████▌  Send /help for help information.                                 │
 │                                                                            │
 │  Directory: /home/u/work                                                   │
 │  Session:                                                                  │
 │  Model:     fake-model                                                     │
 │  Version:   2.5.1                                                          │
 │                                                                            │
 ╰────────────────────────────────────────────────────────────────────────────╯

 ✦ Kimi K3.1 Pro is ready - use the model in a fresh session for the best
                          results
   Standard: Plus/Moderato and above; Highspeed: Pro/Allegretto and above

   No session yet — one will be created on your first message.
   tmux extended-keys is off. Modified Enter keys may not work. Add `set -g
 extended-keys on` to ~/.tmux.conf and restart tmux.

 ╭────────────────────────────────────────────────────────────────────────────╮
 │ >                                                                          │
 ╰────────────────────────────────────────────────────────────────────────────╯
 fake-model thinking  /home/u/work
                                                           context: 0% (0/256k)
";

    const KIMI_TRUST: &str = " ──────────────────────────────────────────────────
  Trust this folder?
  ↑↓ navigate · Enter select · Esc exit

  /home/u/work

  No project integrations or instructions to activate.

  Trust is remembered for this folder, including future project config changes.
  Tool approvals follow your permission settings.

   ❯ Trust and continue
     Exit
 ──────────────────────────────────────────────────
";

    #[test]
    fn only_kimis_empty_composer_under_the_cursor_is_its_initial_composer() {
        assert!(kimi_initial_composer(KIMI_READY, 20, 5));
        assert!(!kimi_initial_composer(KIMI_READY, 20, 4));
        assert!(!kimi_initial_composer(KIMI_READY, 19, 5));
        let typed = KIMI_READY.replace("│ >  ", "│ > R");
        assert!(!kimi_initial_composer(&typed, 20, 5));
        let no_top = KIMI_READY.replace(" ╭─", " ──");
        assert!(!kimi_initial_composer(&no_top, 20, 5));
        let no_bottom: String = KIMI_READY
            .lines()
            .enumerate()
            .map(|(row, l)| match row {
                21 => format!("{}\n", l.replace('╰', "─")),
                _ => format!("{l}\n"),
            })
            .collect();
        assert!(!kimi_initial_composer(&no_bottom, 20, 5));
        let no_footer = KIMI_READY.replace("context:", "ctx");
        assert!(!kimi_initial_composer(&no_footer, 20, 5));
        assert!(!kimi_initial_composer(KIMI_TRUST, 11, 5));
        assert!(!kimi_initial_composer("", 0, 5));
        assert!(codex_trust_dialog(KIMI_TRUST));
        assert!(!codex_trust_dialog(KIMI_READY));
        assert!(!codex_trust_dialog(&format!("{KIMI_TRUST}{KIMI_READY}")));
        assert!(codex_trust_dialog(&format!("{KIMI_READY}{KIMI_TRUST}")));
        assert!(kimi_process("kimi-code"));
        assert!(kimi_process("/usr/bin/kimi"));
        assert!(!kimi_process("codex"));
    }

    const COPILOT_READY: &str = " [Current]  Sessions   Issues   Pull requests   Gists

  ╭─╮╭─╮
  ╰─╯╰─╯  Copilot v1.0.105 uses AI.
  █ ▘▝ █  Check for mistakes.
   ▔▔▔▔

 ● Tip: /app
   └ Prefer a visual workspace? Try out the GitHub Copilot desktop app
      https://github.com/features/ai/github-app 

 ! Model \"fake-model\" is not in the built-in catalog. Using defaults for:
   prompt tokens (COPILOT_PROVIDER_MAX_PROMPT_TOKENS), output tokens
   (COPILOT_PROVIDER_MAX_OUTPUT_TOKENS). Run  copilot help providers  for
   configuration details.

 ● MCP Servers reloaded: 0 servers connected


 ~/work
────────────────────────────────────────────────────────────────────────────────
❯
────────────────────────────────────────────────────────────────────────────────
 ← open sidebar · Interactive · Manual Approval · / commands         fake-model
";

    const COPILOT_TRUST: &str = " [Current]  Sessions   Issues   Pull requests   Gists

                                                                               ┃
╭──────────────────────────────────────────────────────────────────────────────╮
│ Confirm folder trust                                                         │
│ ──────────────────────────────────────────────────────────────────────────── │
│ ╭──────────────────────────────────────────────────────────────────────────╮ │
│ │ /home/u/work                                                             │ │
│ ╰──────────────────────────────────────────────────────────────────────────╯ │
│                                                                              │
│ Copilot can read files in this folder and, with your permission, edit them   │
│ or run code and shell commands. It will remember your permissions for the    │
│ rest of this session.                                                        │
│                                                                              │
│ Do you trust the files in this folder?                                       │
│                                                                              │
│ ❯ 1. Yes                                                                     │
│   2. Yes, and remember this folder for future sessions                       │
│   3. No (Esc)                                                                │
│                                                                              │
│ ↑/↓ to navigate · enter to select · esc to cancel                            │
╰──────────────────────────────────────────────────────────────────────────────╯
";

    #[test]
    fn only_copilots_empty_composer_under_the_cursor_is_its_initial_composer() {
        assert!(copilot_initial_composer(COPILOT_READY, 21, 2));
        assert!(!copilot_initial_composer(COPILOT_READY, 21, 3));
        assert!(!copilot_initial_composer(COPILOT_READY, 20, 2));
        let typed = COPILOT_READY.replace("\n❯\n", "\n❯ Run it\n");
        assert!(!copilot_initial_composer(&typed, 21, 2));
        for rule in [20, 22] {
            let no_rule: String = COPILOT_READY
                .lines()
                .enumerate()
                .map(|(row, l)| {
                    if row == rule {
                        "\n".into()
                    } else {
                        format!("{l}\n")
                    }
                })
                .collect();
            assert!(!copilot_initial_composer(&no_rule, 21, 2), "{rule}");
        }
        let no_footer = COPILOT_READY.replace("/ commands", "commands");
        assert!(!copilot_initial_composer(&no_footer, 21, 2));
        assert!(!copilot_initial_composer(COPILOT_TRUST, 18, 2));
        assert!(!copilot_initial_composer("", 0, 2));
        assert!(copilot_trust_dialog(COPILOT_TRUST));
        assert!(!copilot_trust_dialog(COPILOT_READY));
        assert!(!codex_trust_dialog(COPILOT_TRUST));
        assert!(copilot_process("copilot"));
        assert!(copilot_process("node"));
        assert!(copilot_process("/usr/bin/copilot"));
        assert!(!copilot_process("codex"));
    }

    fn collector(headers: Option<&str>) -> Collector {
        Collector {
            endpoint: "http://c:4318".into(),
            protocol: "http/protobuf".into(),
            headers: headers.map(str::to_string),
        }
    }

    #[test]
    fn each_profile_renders_its_own_telemetry_for_fleets_collector() {
        let c = collector(Some("authorization=Bearer s"));
        let render = |h: &str| profile(h).telemetry(&c, "t1", "u-1");
        let resource = |h: &str| format!("service.name={h},fleet.task=t1,fleet.uid=u-1");
        let env = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let claude = render("claude-code");
        assert!(claude.args.is_empty());
        assert_eq!(
            claude.env,
            env(&[
                ("CLAUDE_CODE_ENABLE_TELEMETRY", "1"),
                ("OTEL_METRICS_EXPORTER", "otlp"),
                ("OTEL_LOGS_EXPORTER", "otlp"),
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://c:4318"),
                ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer s"),
                ("OTEL_SERVICE_NAME", "claude"),
                ("OTEL_RESOURCE_ATTRIBUTES", &resource("claude")),
            ])
        );

        let codex = render("codex");
        assert_eq!(
            codex.args,
            [
                "-c",
                r#"otel.exporter={otlp-http={endpoint="http://c:4318/v1/logs",protocol="binary"}}"#,
                "-c",
                r#"otel.trace_exporter={otlp-http={endpoint="http://c:4318/v1/traces",protocol="binary"}}"#,
                "-c",
                r#"otel.metrics_exporter={otlp-http={endpoint="http://c:4318/v1/metrics",protocol="binary"}}"#,
            ]
        );
        assert_eq!(
            codex.env,
            env(&[("OTEL_RESOURCE_ATTRIBUTES", &resource("codex"))])
        );

        assert_eq!(
            render("opencode"),
            AgentTelemetry {
                args: Vec::new(),
                env: env(&[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://c:4318"),
                    ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer s"),
                    ("OTEL_RESOURCE_ATTRIBUTES", &resource("opencode")),
                ])
            }
        );
        assert_eq!(
            render("omp").env,
            env(&[
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://c:4318"),
                ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer s"),
                ("OTEL_SERVICE_NAME", "omp"),
                ("OTEL_RESOURCE_ATTRIBUTES", &resource("omp")),
            ])
        );
        // qwen logs prompts by default once its telemetry is on.
        assert_eq!(
            render("qwen").env,
            env(&[
                ("QWEN_TELEMETRY_ENABLED", "true"),
                ("QWEN_TELEMETRY_OTLP_ENDPOINT", "http://c:4318"),
                ("QWEN_TELEMETRY_OTLP_PROTOCOL", "http"),
                ("QWEN_TELEMETRY_LOG_PROMPTS", "false"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer s"),
                ("OTEL_SERVICE_NAME", "qwen"),
                ("OTEL_RESOURCE_ATTRIBUTES", &resource("qwen")),
            ])
        );
        assert_eq!(
            render("copilot").env,
            env(&[
                ("COPILOT_OTEL_ENABLED", "true"),
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://c:4318"),
                ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf"),
                ("OTEL_EXPORTER_OTLP_HEADERS", "authorization=Bearer s"),
                ("OTEL_SERVICE_NAME", "copilot"),
                ("OTEL_RESOURCE_ATTRIBUTES", &resource("copilot")),
            ])
        );
        for none in ["pi", "kilo", "kimi", "aider"] {
            assert_eq!(render(none), AgentTelemetry::default(), "{none}");
        }
        for p in Profiles::bundled().list() {
            let t = p.telemetry(&c, "t1", "u-1");
            for k in t.env.keys() {
                assert!(
                    !k.contains("LOG_USER_PROMPTS")
                        && !k.contains("CAPTURE")
                        && !k.starts_with("OTEL_LOG_")
                        && k != "TRACEPARENT",
                    "{}: {k}",
                    p.name
                );
            }
        }
    }

    #[test]
    fn an_otlp_endpoint_in_any_case_names_a_collector() {
        let env = |k: &str| BTreeMap::from([(k.to_string(), "http://x".to_string())]);
        for k in [
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            "otel_exporter_otlp_traces_endpoint",
            "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
            "QWEN_TELEMETRY_OTLP_ENDPOINT",
        ] {
            assert!(names_collector(&env(k)), "{k}");
        }
        for k in [
            "OTEL_EXPORTER_OTLP_HEADERS",
            "OTEL_SERVICE_NAME",
            "ENDPOINT",
        ] {
            assert!(!names_collector(&env(k)), "{k}");
        }
    }

    #[test]
    fn telemetry_without_headers_leaves_the_header_variable_out_and_encodes_the_resource() {
        let claude = profile("claude").telemetry(&collector(None), "a,b=c", "u 1");
        assert!(!claude.env.contains_key("OTEL_EXPORTER_OTLP_HEADERS"));
        assert_eq!(
            claude.env["OTEL_RESOURCE_ATTRIBUTES"],
            "service.name=claude,fleet.task=a%2Cb%3Dc,fleet.uid=u%201"
        );
        let quoted = Collector {
            endpoint: r#"http://c/"x""#.into(),
            ..collector(None)
        };
        assert!(
            profile("codex").telemetry(&quoted, "t", "u").args[1]
                .contains(r#"endpoint="http://c/\"x\"/v1/logs""#)
        );
        let base = "name = \"x\"\nprogram = \"x\"\nauthority = \"none\"\n";
        assert!(parse(&format!("{base}[telemetry]\nargs = [\"h={{headers}}\"]\n")).is_err());
        assert!(
            parse(&format!(
                "{base}[telemetry]\nenv = {{ H = \"{{headers}}\" }}\n"
            ))
            .is_ok()
        );
    }

    #[test]
    fn each_bundled_profile_parses_and_lists_its_names() {
        let all = Profiles::bundled();
        assert_eq!(
            all.names(),
            [
                "claude",
                "claude-code",
                "codex",
                "pi",
                "opencode",
                "kilo",
                "omp",
                "qwen",
                "copilot",
                "kimi"
            ]
        );
        assert_eq!(all.get("claude-code").name, "claude");
        assert_eq!(all.get("aider"), bare("aider"));
        assert!(profile("claude").prompt_hook());
        assert_eq!(profile("codex").trust(), Trust::LaunchOverride);
        assert_eq!(profile("claude").trust(), Trust::Dialog);
        assert_eq!(profile("aider").trust(), Trust::Unknown);
    }

    #[test]
    fn a_user_profile_replaces_the_bundled_one_of_its_name_or_adds_a_harness() {
        let stub = parse(
            r#"
name = "stub"
program = "stub-agent"
authority = "full"
[launch]
args = ["--hooks"]
env = { STUB_HOOKS = "on" }
[resume]
args = ["{program}", "--session={conversation}", "{launch_args}"]
[payload]
conversation = ["sessionID"]
"#,
        )
        .unwrap();
        let codex =
            parse("name = \"codex\"\nprogram = \"my-codex\"\nauthority = \"none\"\n").unwrap();
        let all = Profiles::bundled().with(vec![stub, codex]);
        let stub = all.get("stub");
        let launch = stub.launch(&["/x".into()], Some("/w"), &[]).unwrap();
        assert_eq!(launch, ["stub-agent", "--hooks"]);
        assert_eq!(stub.launch.env["STUB_HOOKS"], "on");
        assert_eq!(
            stub.resume(&launch, Some("s1")),
            ["stub-agent", "--session=s1", "--hooks"]
        );
        assert_eq!(stub.payload.prompt, Payload::default().prompt);
        assert_eq!(stub.payload.conversation, ["sessionID"]);
        let codex = all.get("codex");
        assert_eq!(codex.program, "my-codex");
        assert!(!codex.prompt_hook());
        assert_eq!(codex.resume(&["my-codex".into()], Some("t")), ["my-codex"]);
        assert_eq!(all.get("claude").program, "claude");
    }

    #[test]
    fn a_profile_with_an_unknown_table_or_a_misplaced_launch_args_is_refused() {
        let base = "name = \"x\"\nprogram = \"x\"\nauthority = \"full\"\n";
        assert!(parse(base).is_ok());
        assert!(parse(&format!("{base}[install]\nversion = 1\n")).is_err());
        assert!(parse(&format!("{base}[install]\nversion = 1\ndir = \"~/.x\"\n")).is_err());
        let file = "[[install.files]]\npath = \"a\"\ntext = \"t\"\n";
        let install = |version: u32, path: &str| {
            format!(
                "{base}[install]\nversion = {version}\ndir = \"~/.x\"\n{}",
                file.replace("\"a\"", &format!("{path:?}"))
            )
        };
        assert!(parse(&install(1, "hooks/fleet.json")).is_ok());
        assert!(parse(&install(0, "a")).is_err(), "a version starts at 1");
        assert!(parse(&install(1, "../a")).is_err());
        assert!(parse(&install(1, "/etc/a")).is_err());
        assert!(parse(&format!("{base}[screen]\nmanifest = \"x\"\n")).is_err());
        assert!(parse(&format!("{base}[screen]\nrules = \"no-such-set\"\n")).is_err());
        assert!(parse(&format!("{base}[resume]\nargs = [\"a{{launch_args}}\"]\n")).is_err());
        assert!(parse(&format!("{base}[trust]\nmode = \"launch-override\"\n")).is_err());
        assert!(parse("name = \"\"\nprogram = \"x\"\nauthority = \"full\"\n").is_err());
        assert!(
            parse("name = \"x\"\nprogram = \"x\"\n").is_err(),
            "authority is required"
        );
    }
}
