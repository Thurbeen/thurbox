use serde::{Deserialize, Serialize};

use crate::condition::Condition;
use crate::meta::{Millis, Object};
use crate::observation::Observation;
use crate::store::StoreError;
use crate::task;
use crate::validate::parse;

pub const KIND: &str = "Grant";
pub const READY: &str = "Ready";
pub const CANNOT_BE_USED: &str = "CannotBeUsed";
pub const GITHUB: &str = "github";
pub const GRANT_SOURCE_PREFIX: &str = "grant/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantSpec {
    pub task: TaskRef,
    pub service: String,
    pub scope: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_back: Option<TakenBack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskRef {
    pub name: String,
    pub uid: String,
    #[serde(default)]
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decision {
    pub answer: Answer,
    pub by: String,
    pub at: Millis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Allowed,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TakenBack {
    pub by: String,
    pub at: Millis,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Asked,
    Allowed,
    Refused,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EndedBy {
    Person,
    Date,
    Task,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantStatus {
    #[serde(default)]
    pub phase: Phase,
    #[serde(default)]
    pub observed_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<EndedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<Millis>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Readiness {
    Ready,
    SourceLocked(String),
    SignInNeeded,
    SetupNeeded(String),
    CannotBeUsed(String),
    BrokerDown,
}

pub trait Broker {
    fn readiness(&self, grant: &Object) -> Observation<Readiness>;
    fn operation_bound(&self) -> Millis;
}

impl Phase {
    pub fn is_final(self) -> bool {
        matches!(self, Phase::Refused | Phase::Ended)
    }
}

impl GrantStatus {
    pub fn is_final(&self) -> bool {
        self.phase.is_final()
    }
}

impl GrantSpec {
    pub fn validate(&self) -> Result<(), String> {
        validate_service(&self.service).map_err(|e| format!("spec.service: {e}"))?;
        for (field, text) in [("scope", &self.scope), ("reason", &self.reason)] {
            if text.trim().is_empty() || text.len() > 1000 || text.contains(char::is_control) {
                return Err(format!(
                    "spec.{field} must be one line of at most 1000 bytes"
                ));
            }
        }
        if self.service == GITHUB && !is_one_repository(&self.scope) {
            return Err(
                "spec.scope: a github Grant names one repository, such as acme/shop; ask once for each repository"
                    .into(),
            );
        }
        if self.task.name.is_empty() || self.task.uid.is_empty() {
            return Err("spec.task names a Task and its uid".into());
        }
        let allowed = self.decision.as_ref().map(|d| d.answer) == Some(Answer::Allowed);
        if self.taken_back.is_some() && !allowed {
            return Err("spec.takenBack: only an allowed Grant is taken back".into());
        }
        if !allowed && self.decision.as_ref().is_some_and(|d| d.secret.is_some()) {
            return Err("spec.decision.secret: a refused Grant names no Secret".into());
        }
        Ok(())
    }

    pub fn needs_a_secret(&self) -> bool {
        self.service != GITHUB
    }

    pub fn how_to_use(&self, name: &str) -> String {
        if self.needs_a_secret() {
            format!(
                "Run a command with it: `fleet grant use {name} -- COMMAND`. The broker adds the secret to the command's requests; you never see it."
            )
        } else {
            "It records the answer only: the broker cannot sign in to GitHub yet, so it hands out no access.".into()
        }
    }

    pub fn rights(&self) -> Option<&'static str> {
        (self.service == GITHUB).then_some(
            "It can read and write the repository's contents and pull requests, merging included.",
        )
    }

    pub fn asks_the_same_as(&self, other: &GrantSpec) -> bool {
        let same_scope = if self.service == GITHUB {
            self.scope.eq_ignore_ascii_case(&other.scope)
        } else {
            self.scope == other.scope
        };
        same_scope
            && self.task.uid == other.task.uid
            && self.service == other.service
            && self.reason == other.reason
            && self.until == other.until
    }

    pub fn asked(&self) -> GrantSpec {
        GrantSpec {
            decision: None,
            taken_back: None,
            ..self.clone()
        }
    }

    pub fn may_become(&self, next: &GrantSpec) -> Result<(), String> {
        if self.asked() != next.asked() {
            return Err("what a Grant asks for never changes; the worker asks again".into());
        }
        if self.decision.is_some() && self.decision != next.decision {
            return Err("a Grant is answered once; the worker asks again".into());
        }
        if self.taken_back.is_some() && self.taken_back != next.taken_back {
            return Err("a Grant that was taken back stays so; the worker asks again".into());
        }
        Ok(())
    }

    pub fn ended_by(&self, task: &Observation<Option<Object>>, now: Millis) -> Option<EndedBy> {
        if self.taken_back.is_some() {
            Some(EndedBy::Person)
        } else if self.until.is_some_and(|until| until <= now) {
            Some(EndedBy::Date)
        } else if self.task_has_ended(task) == Some(true) {
            Some(EndedBy::Task)
        } else {
            None
        }
    }

    pub fn task_has_ended(&self, task: &Observation<Option<Object>>) -> Option<bool> {
        match task {
            Observation::Known(Some(t)) if t.metadata.uid != self.task.uid || t.is_deleting() => {
                Some(true)
            }
            Observation::Known(Some(t)) => {
                let st = task_status(t)?;
                let has_result = st
                    .result
                    .is_some_and(|r| r.generation >= self.task.generation);
                Some(has_result || st.phase == task::Phase::Releasing)
            }
            Observation::Known(None) => Some(true),
            Observation::Unknown { .. } => None,
        }
    }
}

pub fn validate_service(name: &str) -> Result<(), String> {
    let slug = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if name.is_empty()
        || name.len() > 40
        || !name.chars().all(slug)
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return Err("use 1-40 lowercase letters, digits or '-', such as github".into());
    }
    Ok(())
}

fn is_one_repository(scope: &str) -> bool {
    let named = |part: &str| {
        !part.is_empty()
            && !matches!(part, "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    scope
        .split_once('/')
        .is_some_and(|(owner, name)| named(owner) && named(name) && !name.ends_with(".git"))
}

pub fn phase_now(spec: &GrantSpec, status: &GrantStatus) -> Phase {
    let answer = spec.decision.as_ref().map(|d| d.answer);
    match answer {
        _ if status.is_final() => status.phase,
        _ if spec.taken_back.is_some() => Phase::Ended,
        Some(Answer::Refused) => Phase::Refused,
        Some(Answer::Allowed) => Phase::Allowed,
        None => Phase::Asked,
    }
}

pub fn is_in_use(grant: &Object, task: &Observation<Option<Object>>, now: Millis) -> bool {
    let Ok(spec) = serde_json::from_value::<GrantSpec>(grant.spec.clone()) else {
        return false;
    };
    let allowed = spec.decision.as_ref().map(|d| d.answer) == Some(Answer::Allowed);
    allowed && spec.ended_by(task, now).is_none()
}

pub fn status_of(grant: &Object) -> Result<GrantStatus, StoreError> {
    if grant.status.is_null() {
        return Ok(GrantStatus::default());
    }
    parse("Grant status", &grant.status).map_err(StoreError::Invalid)
}

pub fn is_concluded(task: &Object) -> bool {
    task_status(task).is_some_and(|st| st.phase == task::Phase::Concluded)
}

pub fn brief_generation(task: &Object) -> u64 {
    task_status(task)
        .and_then(|st| st.brief)
        .map_or(0, |brief| brief.generation)
}

fn task_status(task: &Object) -> Option<task::TaskStatus> {
    if task.status.is_null() {
        return Some(task::TaskStatus::default());
    }
    serde_json::from_value(task.status.clone()).ok()
}

pub fn allows(
    spec: &GrantSpec,
    status: &GrantStatus,
    caller_uid: &str,
    task: &Observation<Option<Object>>,
    now: Millis,
) -> Result<(), String> {
    if spec.task.uid != caller_uid {
        return Err("the Grant belongs to another Task".into());
    }
    match spec.decision.as_ref().map(|d| d.answer) {
        None => return Err("no person allowed it yet".into()),
        Some(Answer::Refused) => return Err("a person refused it".into()),
        Some(Answer::Allowed) => {}
    }
    if status.phase == Phase::Ended || spec.ended_by(task, now).is_some() {
        return Err("the Grant has ended".into());
    }
    if spec.task_has_ended(task).is_none() {
        return Err("could not tell whether the Task still runs".into());
    }
    Ok(())
}

pub fn date_of(at: Millis) -> String {
    i64::try_from(at)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || at.to_string(),
            |t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        )
}

pub fn parse_until(text: &str) -> Result<Millis, String> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .and_then(|t| Millis::try_from(t.timestamp_millis()).ok())
        .ok_or_else(|| format!("{text:?}: use a date such as 2030-01-31T18:00:00Z"))
}
