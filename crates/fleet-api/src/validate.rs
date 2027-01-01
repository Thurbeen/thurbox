use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::board::{self, BoardSpec};
use crate::change_request::{self, ChangeRequestSpec};
use crate::config::{ENV_PROVIDER, EnvProviderSpec, EnvSource, TASK_CONFIG, TaskConfigSpec};
use crate::conversation::{self, ConversationSpec};
use crate::cron_task::{self, CronTaskSpec};
use crate::gateway::ConversationRef;
use crate::grant::{self, GrantSpec};
use crate::kinds::is_served;
use crate::listener::{self, ListenerSpec};
use crate::meta::{API_VERSION, Object};
use crate::secret::{self, SecretSpec};
use crate::store::StoreError;
use crate::task::{self, TaskSpec};
use crate::workflow::{self, WorkflowSpec};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_DEPTH: usize = 64;

pub fn check_depth(value: &Value) -> Result<(), String> {
    fn fits(value: &Value, levels: usize) -> bool {
        match value {
            Value::Array(items) => levels > 0 && items.iter().all(|v| fits(v, levels - 1)),
            Value::Object(map) => levels > 0 && map.values().all(|v| fits(v, levels - 1)),
            _ => true,
        }
    }
    if fits(value, MAX_DEPTH) {
        Ok(())
    } else {
        Err(format!("nested more than {MAX_DEPTH} levels deep"))
    }
}

pub fn validate_name(name: &str) -> Result<(), StoreError> {
    let ok_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.';
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if name.is_empty()
        || name.len() > 253
        || !name.chars().all(ok_char)
        || !edge(name.chars().next())
        || !edge(name.chars().last())
        || name.contains("..")
    {
        return Err(StoreError::Invalid(format!(
            "name {name:?}: use 1-253 lowercase letters, digits, '-' or '.', starting and ending with a letter or digit"
        )));
    }
    Ok(())
}

pub fn validate_kind(kind: &str) -> Result<(), StoreError> {
    if is_served(kind) {
        Ok(())
    } else {
        Err(StoreError::Invalid(format!("unknown kind {kind:?}")))
    }
}

pub fn validate_object(obj: &Object) -> Result<(), StoreError> {
    if obj.api_version != API_VERSION {
        return Err(StoreError::Invalid(format!(
            "apiVersion {:?} is not served; this build reads and writes {API_VERSION}",
            obj.api_version
        )));
    }
    validate_kind(&obj.kind)?;
    validate_name(&obj.metadata.name)?;
    if obj.kind == cron_task::KIND && obj.metadata.name.len() > 240 {
        return Err(StoreError::Invalid(format!(
            "name {:?}: a CronTask's name is at most 240 characters, so its Tasks' names fit",
            obj.metadata.name
        )));
    }
    for o in &obj.metadata.owner_references {
        validate_name(&o.name)?;
    }
    validate_spec(&obj.kind, &obj.spec)?;
    if obj.kind == workflow::KIND {
        validate_workflow_task_names(&obj.metadata.name, &obj.spec)?;
    }
    Ok(())
}

fn validate_workflow_task_names(name: &str, spec: &Value) -> Result<(), StoreError> {
    let s: WorkflowSpec = typed(workflow::KIND, spec)?;
    for node in &s.nodes {
        validate_name(&workflow::task_name(name, &node.id)).map_err(|e| {
            StoreError::Invalid(format!(
                "node {:?}: its Task's name does not fit: {e}",
                node.id
            ))
        })?;
    }
    Ok(())
}

pub fn validate_spec(kind: &str, spec: &Value) -> Result<(), StoreError> {
    validate_kind(kind)?;
    match kind {
        TASK_CONFIG => {
            let s: TaskConfigSpec = typed(kind, spec)?;
            validate_execution(s.harness.as_deref(), s.host.as_deref(), s.model.as_deref())?;
            validate_pause_after(s.pause_after_ms)?;
            validate_env(&s.env)?;
            for r in &s.env_from {
                validate_name(&r.name)?;
            }
            return Ok(());
        }
        ENV_PROVIDER => {
            let s: EnvProviderSpec = typed(kind, spec)?;
            validate_env(&s.data)?;
            if s.sources.len() > 32 {
                return Err(StoreError::Invalid("too many environment sources".into()));
            }
            for source in s.sources {
                match source {
                    EnvSource::File { path } => validate_absolute(&path)?,
                    EnvSource::Command {
                        program,
                        args,
                        cwd,
                        timeout_ms,
                    } => {
                        validate_absolute(&program)?;
                        validate_absolute(&cwd)?;
                        if !(1..=15_000).contains(&timeout_ms)
                            || args.iter().any(|a| a.contains('\0'))
                        {
                            return Err(StoreError::Invalid(
                                "invalid environment command timeout or arguments".into(),
                            ));
                        }
                    }
                }
            }
            return Ok(());
        }
        change_request::KIND => return validate_change_request_spec(spec),
        conversation::KIND => return validate_conversation_spec(spec),
        listener::KIND => {
            let s: ListenerSpec = typed(kind, spec)?;
            return validate_name(&s.account);
        }
        crate::login::KIND => {
            let s: crate::login::LoginSpec = typed(kind, spec)?;
            if s.harness.is_empty() || s.host.is_empty() {
                return Err(StoreError::Invalid(
                    "a Login names its harness and its place".into(),
                ));
            }
            return Ok(());
        }
        cron_task::KIND => return validate_cron_task_spec(spec),
        workflow::KIND => return validate_workflow_spec(spec),
        grant::KIND => {
            let s: GrantSpec = typed(kind, spec)?;
            return s.validate().map_err(StoreError::Invalid);
        }
        secret::KIND => {
            let s: SecretSpec = typed(kind, spec)?;
            return s.validate().map_err(StoreError::Invalid);
        }
        board::KIND => {
            let s: BoardSpec = typed(kind, spec)?;
            return s.validate().map_err(StoreError::Invalid);
        }
        _ => {}
    }
    let s: TaskSpec = typed(kind, spec)?;
    if let Some(r) = &s.config_ref {
        validate_name(&r.name)?;
    }
    validate_env(&s.env)?;
    validate_pause_after(s.pause_after_ms)?;
    crate::subscription::validate(&s.subscriptions).map_err(StoreError::Invalid)?;
    validate_execution(
        if spec.as_object().is_some_and(|m| m.contains_key("harness")) {
            Some(&s.harness)
        } else {
            None
        },
        Some(&s.host),
        s.model.as_deref(),
    )?;
    if s.host.trim().is_empty() {
        return Err(StoreError::Invalid("spec.host must not be empty".into()));
    }
    if !s.brief.is_empty() && s.brief.trim().is_empty() {
        return Err(StoreError::Invalid(
            "spec.brief is blank: leave it out for an interactive Task".into(),
        ));
    }
    validate_workspace(&s.workspace)
        .map_err(|e| StoreError::Invalid(format!("spec.workspace{e}")))?;
    validate_amendments(&s)?;
    if s.resume_conversation
        .as_ref()
        .is_some_and(|id| !crate::signal::is_conversation_id(id))
    {
        return Err(StoreError::Invalid(
            "invalid spec.resumeConversation: empty, flag-shaped or NUL".into(),
        ));
    }
    for (field, value) in [("spec.harness", &s.harness), ("spec.host", &s.host)] {
        if value.starts_with('-') {
            return Err(StoreError::Invalid(format!(
                "{field} must not start with '-'"
            )));
        }
    }
    Ok(())
}

pub fn validate_amendments(s: &TaskSpec) -> Result<(), StoreError> {
    let mut declared: BTreeSet<&str> = s.outputs.keys().map(String::as_str).collect();
    if s.is_interactive() && !s.amendments.is_empty() {
        return Err(StoreError::Invalid(
            "an interactive Task has no brief to amend: fleet send reaches its session".into(),
        ));
    }
    let mut generation = 1;
    for (i, a) in s.amendments.iter().enumerate() {
        let at = format!("spec.amendments[{i}]");
        if a.text.trim().is_empty() {
            return Err(StoreError::Invalid(format!("{at}.text must not be empty")));
        }
        if a.from.trim().is_empty() {
            return Err(StoreError::Invalid(format!("{at}.from must not be empty")));
        }
        if a.generation <= generation {
            return Err(StoreError::Invalid(format!(
                "{at}.generation {} must be above {generation}",
                a.generation
            )));
        }
        generation = a.generation;
        for name in a.outputs.keys() {
            if !declared.insert(name) {
                return Err(StoreError::Invalid(format!(
                    "{at}: output {name:?} is already declared; an output is never retyped or dropped"
                )));
            }
        }
    }
    Ok(())
}

fn validate_cron_task_spec(spec: &Value) -> Result<(), StoreError> {
    let s: CronTaskSpec = typed(cron_task::KIND, spec)?;
    cron_task::Schedule::parse(&s.schedule).map_err(StoreError::Invalid)?;
    if s.history_limit
        .is_some_and(|n| n > cron_task::MAX_HISTORY_LIMIT)
    {
        return Err(StoreError::Invalid(format!(
            "spec.historyLimit: at most {}",
            cron_task::MAX_HISTORY_LIMIT
        )));
    }
    if s.starting_deadline_seconds == Some(0) {
        return Err(StoreError::Invalid(
            "spec.startingDeadlineSeconds: leave it out, or give at least 1".into(),
        ));
    }
    for label in s.template.metadata.labels.keys() {
        if is_controller_label(label) {
            return Err(StoreError::Invalid(format!(
                "spec.template.metadata.labels: {label} is set only by a controller"
            )));
        }
    }
    if s.template.spec["amendments"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
    {
        return Err(StoreError::Invalid(
            "spec.template.spec.amendments: a template has no amendments; `fleet amend` adds them to one Task".into(),
        ));
    }
    refuse_resume_conversation("spec.template.spec", &s.template.spec)?;
    validate_spec(task::KIND, &s.template.spec)
        .map_err(|e| StoreError::Invalid(format!("spec.template.spec: {e}")))
}

fn is_controller_label(label: &str) -> bool {
    cron_task::is_controller_label(label)
        || conversation::is_controller_label(label)
        || workflow::is_controller_label(label)
}

fn validate_workflow_spec(spec: &Value) -> Result<(), StoreError> {
    let s: WorkflowSpec = typed(workflow::KIND, spec)?;
    if s.parallelism == Some(0) {
        return Err(StoreError::Invalid(
            "spec.parallelism: leave it out, or give at least 1".into(),
        ));
    }
    s.check_graph().map_err(StoreError::Invalid)?;
    for label in s.template.metadata.labels.keys() {
        if is_controller_label(label) {
            return Err(StoreError::Invalid(format!(
                "spec.template.metadata.labels: {label} is set only by a controller"
            )));
        }
    }
    if !s.template.spec.is_object() {
        return Err(StoreError::Invalid(
            "spec.template.spec: a map of Task spec fields".into(),
        ));
    }
    refuse_amendments("spec.template.spec", &s.template.spec)?;
    for node in &s.nodes {
        let at = format!("spec.nodes[{:?}].spec", node.id);
        if !node.spec.is_object() {
            return Err(StoreError::Invalid(format!(
                "{at}: a map of Task spec fields"
            )));
        }
        refuse_amendments(&at, &node.spec)?;
        let merged = s.node_task_spec(node);
        validate_spec(task::KIND, &merged)
            .map_err(|e| StoreError::Invalid(format!("{at} over spec.template.spec: {e}")))?;
        if !node.needs.is_empty() && merged["brief"].as_str().is_none_or(str::is_empty) {
            return Err(StoreError::Invalid(format!(
                "node {:?} has needs but no brief: give it a brief, in its spec or in spec.template.spec",
                node.id
            )));
        }
    }
    Ok(())
}

fn refuse_amendments(at: &str, spec: &Value) -> Result<(), StoreError> {
    if spec["amendments"].as_array().is_some_and(|a| !a.is_empty()) {
        return Err(StoreError::Invalid(format!(
            "{at}.amendments: a Workflow names no amendments; `fleet amend` adds them to one Task"
        )));
    }
    refuse_resume_conversation(at, spec)
}

fn refuse_resume_conversation(at: &str, spec: &Value) -> Result<(), StoreError> {
    if spec.get("resumeConversation").is_some() {
        return Err(StoreError::Invalid(format!(
            "{at}.resumeConversation: a template makes many Tasks, and a conversation belongs to one"
        )));
    }
    Ok(())
}

pub fn validate_spec_update(kind: &str, old: &Value, new: &Value) -> Result<(), StoreError> {
    validate_spec(kind, new)?;
    if kind == change_request::KIND {
        let a: ChangeRequestSpec = typed(kind, old)?;
        let b: ChangeRequestSpec = typed(kind, new)?;
        if a != b {
            return Err(StoreError::Invalid(
                "ChangeRequest spec is immutable; a different change is a different ChangeRequest"
                    .into(),
            ));
        }
        return Ok(());
    }
    if kind == workflow::KIND {
        let a: WorkflowSpec = typed(kind, old)?;
        let b: WorkflowSpec = typed(kind, new)?;
        if a != b {
            return Err(StoreError::Invalid(
                "Workflow spec is immutable; a different graph is a different Workflow".into(),
            ));
        }
        return Ok(());
    }
    if kind == grant::KIND {
        let a: GrantSpec = typed(kind, old)?;
        let b: GrantSpec = typed(kind, new)?;
        return a.may_become(&b).map_err(StoreError::Invalid);
    }
    if kind == conversation::KIND || kind == listener::KIND || kind == crate::login::KIND {
        if old != new {
            return Err(StoreError::Invalid(format!(
                "{kind} spec is immutable; a different thread, account or login is a different {kind}"
            )));
        }
        return Ok(());
    }
    if kind != task::KIND {
        return Ok(());
    }
    let mut a: TaskSpec = typed(kind, old)?;
    let b: TaskSpec = typed(kind, new)?;
    for field in ["harness", "host", "model"] {
        if old.get(field).is_some() != new.get(field).is_some() {
            return Err(StoreError::Invalid(
                "Task execution field presence is immutable".into(),
            ));
        }
    }
    if a.amendments != b.amendments {
        return Err(StoreError::Invalid(
            "Task spec.amendments only grows, through fleet amend; it never changes in a spec update"
                .into(),
        ));
    }
    a.dispatch = b.dispatch;
    a.keep_alive = b.keep_alive;
    a.forge = b.forge.clone();
    a.subscriptions = b.subscriptions.clone();
    if a != b {
        return Err(StoreError::Invalid(
            "Task spec is immutable except spec.dispatch, spec.keepAlive, spec.forge and spec.subscriptions; fleet amend adds to the brief, and a different brief is a new Task"
                .into(),
        ));
    }
    Ok(())
}

pub fn validate_new_briefs(kind: &str, old: &Value, new: &Value) -> Result<(), StoreError> {
    let known = briefs(kind, old);
    for (at, brief) in briefs(kind, new) {
        let is_new = !known.iter().any(|(_, b)| *b == brief);
        if is_new && !brief.is_empty() && crate::signal::types_nothing(brief) {
            return Err(StoreError::Invalid(format!(
                "{at} is blank: leave it out for an interactive Task"
            )));
        }
    }
    Ok(())
}

fn briefs<'a>(kind: &str, spec: &'a Value) -> Vec<(String, &'a str)> {
    let mut specs = match kind {
        task::KIND => vec![("spec".to_string(), spec)],
        cron_task::KIND | workflow::KIND => {
            vec![("spec.template.spec".to_string(), &spec["template"]["spec"])]
        }
        _ => Vec::new(),
    };
    if kind == workflow::KIND {
        let nodes = spec["nodes"].as_array().into_iter().flatten();
        specs.extend(
            nodes
                .enumerate()
                .map(|(i, node)| (format!("spec.nodes[{i}].spec"), &node["spec"])),
        );
    }
    specs
        .into_iter()
        .filter_map(|(at, spec)| Some((format!("{at}.brief"), spec["brief"].as_str()?)))
        .collect()
}

pub fn typed<T: DeserializeOwned>(kind: &str, spec: &Value) -> Result<T, StoreError> {
    parse(&format!("{kind} spec"), spec).map_err(StoreError::Invalid)
}

pub fn parse<T: DeserializeOwned>(what: &str, value: &Value) -> Result<T, String> {
    serde_path_to_error::deserialize(value.clone()).map_err(|e| {
        let path = e.path().to_string();
        let at = if path == "." {
            String::new()
        } else {
            format!(" at {path}")
        };
        format!("{what}{at}: {}", without_value(e.inner()))
    })
}

fn without_value(e: &serde_json::Error) -> String {
    let text = e.to_string();
    let names_a_key = [
        "unknown field",
        "missing field",
        "duplicate field",
        "invalid length",
    ]
    .iter()
    .any(|kept| text.starts_with(kept));
    match text.rfind(", expected ") {
        Some(at) if !names_a_key => text[at + 2..].to_string(),
        _ => text,
    }
}

pub fn validate_status(kind: &str, status: &Value) -> Result<(), StoreError> {
    if status.is_null() {
        return Ok(());
    }
    validate_kind(kind)?;
    match kind {
        task::KIND => {
            let st: task::TaskStatus = parse("Task status", status).map_err(StoreError::Invalid)?;
            crate::follow::validate_declared(&st.declared)
                .map_err(|why| StoreError::Invalid(format!("Task status: {why}")))
        }
        change_request::KIND => {
            parse::<change_request::ChangeRequestStatus>("ChangeRequest status", status)
                .map(|_| ())
                .map_err(StoreError::Invalid)
        }
        conversation::KIND => {
            parse::<conversation::ConversationStatus>("Conversation status", status)
                .map(|_| ())
                .map_err(StoreError::Invalid)
        }
        listener::KIND => parse::<listener::ListenerStatus>("Listener status", status)
            .map(|_| ())
            .map_err(StoreError::Invalid),
        crate::login::KIND => parse::<crate::login::LoginStatus>("Login status", status)
            .map(|_| ())
            .map_err(StoreError::Invalid),
        cron_task::KIND => parse::<cron_task::CronTaskStatus>("CronTask status", status)
            .map(|_| ())
            .map_err(StoreError::Invalid),
        board::KIND => parse::<board::BoardStatus>("Board status", status)
            .map(|_| ())
            .map_err(StoreError::Invalid),
        grant::KIND => parse::<grant::GrantStatus>("Grant status", status)
            .map(|_| ())
            .map_err(StoreError::Invalid),
        workflow::KIND => parse::<workflow::WorkflowStatus>("Workflow status", status)
            .map(|_| ())
            .map_err(StoreError::Invalid),
        _ => Err(StoreError::Invalid(
            "passive configuration has no status".into(),
        )),
    }
}

fn validate_change_request_spec(spec: &Value) -> Result<(), StoreError> {
    let s: ChangeRequestSpec = typed(change_request::KIND, spec)?;
    let url = s.url.trim();
    let host = url
        .split_once("://")
        .map(|(scheme, rest)| (scheme, rest.split(['/', '?', '#']).next().unwrap_or("")))
        .filter(|(scheme, host)| {
            matches!(*scheme, "https" | "http") && !host.is_empty() && !host.contains('@')
        });
    if host.is_none() || url.contains(char::is_whitespace) || url.contains('\0') {
        return Err(StoreError::Invalid(
            "spec.url must be an http(s) URL naming a forge host".into(),
        ));
    }
    if s.poll_ms == Some(0) {
        return Err(StoreError::Invalid("spec.pollMs must be at least 1".into()));
    }
    Ok(())
}

fn validate_conversation_spec(spec: &Value) -> Result<(), StoreError> {
    let s: ConversationSpec = typed(conversation::KIND, spec)?;
    validate_name(&s.account).map_err(|e| StoreError::Invalid(format!("spec.account: {e}")))?;
    validate_name(&s.route).map_err(|e| StoreError::Invalid(format!("spec.route: {e}")))?;
    if ConversationRef::split(&s.address).is_none() || s.address.contains('\0') {
        return Err(StoreError::Invalid(format!(
            "spec.address {:?} is not <platform>:<chat>[:<thread>]",
            s.address
        )));
    }
    if s.poll_ms == Some(0) {
        return Err(StoreError::Invalid("spec.pollMs must be at least 1".into()));
    }
    Ok(())
}

pub fn validate_pause_after(ms: Option<crate::Millis>) -> Result<(), StoreError> {
    if ms == Some(0) {
        return Err(StoreError::Invalid(
            "pauseAfterMs must be at least 1".into(),
        ));
    }
    Ok(())
}

pub fn validate_execution(
    harness: Option<&str>,
    host: Option<&str>,
    model: Option<&str>,
) -> Result<(), StoreError> {
    for (field, value) in [("harness", harness), ("host", host), ("model", model)]
        .into_iter()
        .filter_map(|(f, v)| v.map(|v| (f, v)))
    {
        if value.trim().is_empty() || value.starts_with('-') || value.contains('\0') {
            return Err(StoreError::Invalid(format!(
                "invalid {field}: empty, flag-shaped or NUL"
            )));
        }
    }
    Ok(())
}

pub fn validate_workspace(workspace: &task::Workspace) -> Result<(), String> {
    for (i, url) in workspace.urls().iter().enumerate() {
        if task::url_scheme(url).is_none() || url.chars().any(|c| c.is_whitespace() || c == '\0') {
            return Err(format!(
                "[{i}] {url:?} is not an absolute URL: a workspace is a list of absolute URLs, `<scheme>://…`"
            ));
        }
    }
    Ok(())
}

pub fn validate_env(env: &BTreeMap<String, String>) -> Result<(), StoreError> {
    let mut names = BTreeSet::new();
    let mut bytes = 0;
    for (k, v) in env {
        let mut chars = k.chars();
        if !chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            || v.contains('\0')
            || !names.insert(k.to_ascii_uppercase())
        {
            return Err(StoreError::Invalid(
                "invalid environment key, NUL value or case collision".into(),
            ));
        }
        bytes += k.len() + v.len();
    }
    if bytes > crate::config::SOURCE_CAP {
        return Err(StoreError::Invalid("environment exceeds 64 KiB".into()));
    }
    Ok(())
}

fn validate_absolute(path: &str) -> Result<(), StoreError> {
    if !is_absolute_path(path) {
        return Err(StoreError::Invalid(
            "environment source paths must be absolute".into(),
        ));
    }
    Ok(())
}

pub fn is_absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    !path.contains('\0')
        && (path.starts_with('/')
            || (bytes.len() > 2
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::Workspace;

    #[test]
    fn a_spec_that_does_not_parse_names_the_path_and_never_the_value() {
        let spec = serde_json::json!({
            "brief": "b",
            "harness": "claude",
            "workspace": [],
            "env": "TOKEN=env-secret-1",
        });
        let why = typed::<crate::task::TaskSpec>("Task", &spec)
            .unwrap_err()
            .to_string();
        assert!(why.contains("Task spec at env: expected a map"), "{why}");
        assert!(!why.contains("env-secret-1"), "{why}");
        let spec = serde_json::json!({"brief": "b", "colour": "red"});
        let why = typed::<crate::task::TaskSpec>("Task", &spec)
            .unwrap_err()
            .to_string();
        assert!(why.contains("unknown field `colour`"), "{why}");
    }

    #[test]
    fn a_workspace_names_something_usable() {
        assert!(validate_workspace(&Workspace::at("/w")).is_ok());
        assert!(validate_workspace(&Workspace::default()).is_ok());
        assert!(
            validate_workspace(&Workspace::of([
                "git+https://example.invalid/app.git#main",
                "git+ssh://git@example.invalid/lib.git?branch=x",
            ]))
            .is_ok()
        );
        for refused in ["/w", "w", "C:/w", "file://", "git+https://a b/c", "x://\0"] {
            let err = validate_workspace(&Workspace::of([refused])).unwrap_err();
            assert!(err.contains("a list of absolute URLs"), "{refused}: {err}");
        }
    }

    #[test]
    fn a_conversation_to_resume_is_an_id_and_belongs_to_one_task() {
        let task_with = |id: &str| serde_json::json!({"harness": "claude-code", "workspace": [], "resumeConversation": id});
        assert!(validate_spec(task::KIND, &task_with("c-1")).is_ok());
        for refused in ["", " ", "-p", "c\0"] {
            let err = validate_spec(task::KIND, &task_with(refused)).unwrap_err();
            assert!(
                err.to_string().contains("spec.resumeConversation"),
                "{refused:?}: {err}"
            );
        }
        let cron = serde_json::json!({
            "schedule": "0 3 * * *",
            "template": {"spec": task_with("c-1")}
        });
        let err = validate_spec(cron_task::KIND, &cron).unwrap_err();
        assert!(err.to_string().contains("resumeConversation"), "{err}");
    }

    fn amended(amendments: serde_json::Value) -> Value {
        serde_json::json!({
            "harness": "claude-code", "brief": "b", "workspace": ["file:///w"],
            "outputs": {"prUrl": {"type": "string"}},
            "amendments": amendments
        })
    }

    #[test]
    fn amendments_say_something_in_generation_order_with_new_outputs() {
        let one = serde_json::json!({"text": "t", "from": "cli/a", "at": 1, "generation": 2});
        assert!(validate_spec(task::KIND, &amended(serde_json::json!([one]))).is_ok());
        for (bad, want) in [
            (
                serde_json::json!([{"text": " ", "from": "cli/a", "at": 1, "generation": 2}]),
                "text",
            ),
            (
                serde_json::json!([{"text": "t", "from": "", "at": 1, "generation": 2}]),
                "from",
            ),
            (
                serde_json::json!([{"text": "t", "from": "cli/a", "at": 1, "generation": 1}]),
                "above 1",
            ),
            (
                serde_json::json!([one, {"text": "t", "from": "cli/a", "at": 1, "generation": 2}]),
                "above 2",
            ),
            (
                serde_json::json!([{"text": "t", "from": "cli/a", "at": 1, "generation": 2,
                "outputs": {"prUrl": {"type": "integer"}}}]),
                "already declared",
            ),
            (
                serde_json::json!([
                    {"text": "t", "from": "cli/a", "at": 1, "generation": 2, "outputs": {"x": {"type": "string"}}},
                    {"text": "t", "from": "cli/a", "at": 1, "generation": 3, "outputs": {"x": {"type": "string"}}}
                ]),
                "already declared",
            ),
        ] {
            let err = validate_spec(task::KIND, &amended(bad.clone()))
                .unwrap_err()
                .to_string();
            assert!(err.contains(want), "{bad}: {err}");
        }
    }

    #[test]
    fn a_spec_update_never_changes_amendments() {
        let one = serde_json::json!({"text": "t", "from": "cli/a", "at": 1, "generation": 2});
        let two = serde_json::json!({"text": "u", "from": "cli/a", "at": 2, "generation": 3});
        let old = amended(serde_json::json!([one]));
        for new in [
            amended(serde_json::json!([])),
            amended(serde_json::json!([{"text": "x", "from": "cli/a", "at": 1, "generation": 2}])),
            amended(serde_json::json!([one, two])),
        ] {
            let err = validate_spec_update(task::KIND, &old, &new)
                .unwrap_err()
                .to_string();
            assert!(err.contains("fleet amend"), "{err}");
        }
        let mut dispatched = old.clone();
        dispatched["dispatch"] = serde_json::json!(true);
        assert!(validate_spec_update(task::KIND, &old, &dispatched).is_ok());
    }

    #[test]
    fn a_new_brief_holds_a_text_that_a_runtime_types_and_a_known_one_may_stay() {
        let spec = |kind: &str, brief: &str| match kind {
            task::KIND => serde_json::json!({ "brief": brief }),
            cron_task::KIND => serde_json::json!({ "template": { "spec": { "brief": brief } } }),
            _ => serde_json::json!({
                "template": { "spec": {} },
                "nodes": [{ "spec": { "brief": "Go." } }, { "spec": { "brief": brief } }],
            }),
        };
        for (kind, says) in [
            (task::KIND, "spec.brief is blank"),
            (cron_task::KIND, "spec.template.spec.brief is blank"),
            (workflow::KIND, "spec.nodes[1].spec.brief is blank"),
        ] {
            let blank = spec(kind, "\u{7}");
            let refused = validate_new_briefs(kind, &Value::Null, &blank).unwrap_err();
            assert!(refused.to_string().contains(says), "{refused}");
            assert!(validate_new_briefs(kind, &blank, &blank).is_ok());
            for fine in ["Go.", ""] {
                assert!(validate_new_briefs(kind, &Value::Null, &spec(kind, fine)).is_ok());
            }
        }
    }
}
