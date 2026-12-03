use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::condition::Condition;
use crate::meta::Millis;
use crate::observation::Observation;
use crate::plan::{EffectOutcome, Intent, Receipt};
use crate::signal::LoginFailed;

pub const KIND: &str = "Login";

pub const CHECK_EVERY_MS: Millis = 300_000;

pub const PROBE_EVERY_MS: Millis = 300_000;

pub const CHECK_TIMEOUT_MS: Millis = 10_000;

pub const PROBE_TIMEOUT_MS: Millis = 120_000;

pub const BLIND_RUNS: u32 = 3;

pub const REOPEN_WITHIN_MS: Millis = 3_600_000;

pub const POST_RETRY_MS: Millis = 30_000;

pub const POST_RETRY_MAX_MS: Millis = 900_000;

pub const POSTS_KEPT: usize = 16;

pub const DAY_MS: Millis = 86_400_000;

pub fn login_name(harness: &str, host: &str) -> String {
    let part = |text: &str| -> String {
        text.chars()
            .map(|c| {
                let c = c.to_ascii_lowercase();
                if c.is_ascii_lowercase() || c.is_ascii_digit() {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string()
    };
    let (h, p) = (part(harness), part(host));
    let lossless = h == harness && p == host;
    let mut name = format!("{h}.{p}");
    name.truncate(if lossless { 253 } else { 244 });
    let name = name.trim_matches(['-', '.']).to_string();
    if lossless {
        return name;
    }
    let tag = crate::signal::prompt_digest(&format!("{harness}\n{host}"));
    format!("{name}-{}", &tag[..tag.len().min(8)])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginSpec {
    pub harness: String,
    pub host: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    LoggedIn,
    LoggedOut,
    Blind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Checked {
    pub at: Millis,
    pub answer: Answer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Blind {
    pub since: Millis,
    pub runs: u32,
    #[serde(default)]
    pub told: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", deny_unknown_fields)]
pub enum Reason {
    TurnFailed { error: String, task: String },
    LoggedOut,
    Expired { at: Millis },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Incident {
    pub id: u64,
    pub opened_at: Millis,
    pub reason: Reason,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Closed {
    pub id: u64,
    pub at: Millis,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Post {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<Intent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<crate::gateway::ConversationRef>,
    pub queued_at: Millis,
}

impl Post {
    pub fn delivered(&self) -> bool {
        self.message.is_some()
    }

    pub fn settle(&mut self) {
        let Some(Receipt {
            outcome: Observation::Known(outcome),
            ..
        }) = &self.receipt
        else {
            return;
        };
        match outcome {
            EffectOutcome::Posted { message, .. } => {
                self.message = Some(message.clone());
                self.intent = None;
            }
            EffectOutcome::Opened {
                conversation,
                message,
                ..
            } => {
                self.message = Some(message.clone());
                self.thread = Some(conversation.clone());
                self.intent = None;
            }
            _ => {}
        }
    }

    pub fn retry_at(&self) -> Millis {
        let from = self
            .receipt
            .as_ref()
            .map(|r| r.at)
            .or(self.intent.as_ref().map(|i| i.at))
            .unwrap_or(self.queued_at);
        let wait = 1u64
            .checked_shl(self.attempts.saturating_sub(1))
            .map_or(POST_RETRY_MAX_MS, |f| POST_RETRY_MS.saturating_mul(f))
            .min(POST_RETRY_MAX_MS);
        from.saturating_add(wait)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blind: Option<Blind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probed_at: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proven_at: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incident: Option<Incident>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<Closed>,
    #[serde(default)]
    pub incidents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warned_for: Option<Millis>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub posts: BTreeMap<String, Post>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before: Option<Millis>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginView {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Incident>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proven_at: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<u64>,
}

impl LoginView {
    pub fn of(name: &str, status: &LoginStatus) -> LoginView {
        LoginView {
            name: name.to_string(),
            open: status.incident.clone(),
            proven_at: status.proven_at,
            closed: status.closed.as_ref().map(|c| c.id),
        }
    }

    pub fn works_again_since(&self, failed: &LoginFailed) -> Option<u64> {
        if self.open.is_some() {
            return None;
        }
        self.proven_at.filter(|at| *at > failed.at).and(self.closed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskUse {
    pub name: String,
    pub failed: Option<LoginFailed>,
}

pub fn when(at: Millis) -> String {
    i64::try_from(at)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("{at} ms after the epoch"),
            |d| d.format("%Y-%m-%d %H:%M UTC").to_string(),
        )
}

fn login_of(harness: &str, host: &str) -> String {
    format!("The {harness} login on {host}")
}

pub fn reason_text(reason: &Reason) -> String {
    match reason {
        Reason::TurnFailed { error, task } => {
            format!("a turn of Task {task} ended on the error {error}")
        }
        Reason::LoggedOut => "the login check finds no stored login".into(),
        Reason::Expired { at } => format!("the login ended at {}", when(*at)),
    }
}

pub fn alert_text(harness: &str, host: &str, reason: &Reason) -> String {
    format!(
        "{} no longer works: {}. Fleet holds new {harness} sessions there, and the Tasks it \
         stopped show attention. Log in again on {host}. Fleet checks the login every few \
         minutes and replies here once a request works.",
        login_of(harness, host),
        reason_text(reason)
    )
}

pub fn recovered_text(harness: &str, host: &str, tasks: &[String]) -> String {
    let stopped = if tasks.is_empty() {
        "It stopped no Task.".to_string()
    } else {
        format!(
            "Fleet sends each Task it stopped a note to continue: {}.",
            tasks.join(", ")
        )
    };
    format!(
        "{} works again, and Fleet no longer holds {harness} sessions there. {stopped}",
        login_of(harness, host)
    )
}

pub fn warning_text(harness: &str, host: &str, ends_at: Millis) -> String {
    format!(
        "{} ends by {} at the latest, possibly some days before. Log in again on {host} before \
         then: {harness} sessions there stop working when it ends.",
        login_of(harness, host),
        when(ends_at)
    )
}

pub fn blind_text(harness: &str, host: &str, runs: u32) -> String {
    format!(
        "The login check of {harness} on {host} is blind: its answer could not be read {runs} \
         times in a row. Fleet cannot warn before the login ends. A turn that fails on the \
         login still opens an incident."
    )
}

pub fn sees_text(harness: &str, host: &str) -> String {
    format!("The login check of {harness} on {host} reads its answer again.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_is_named_after_its_harness_and_place() {
        assert_eq!(login_name("claude", "local"), "claude.local");
        assert!(login_name("claude", "mux/Vega_1").starts_with("claude.mux-vega-1-"));
        assert_ne!(
            login_name("claude", "mux/a.b"),
            login_name("claude", "mux/a-b"),
            "two places never share a Login"
        );
        assert_ne!(
            login_name("claude", "mux/a-b"),
            login_name("claude", "mux-a-b")
        );
        assert_eq!(login_name("claude", "mux-a-b"), "claude.mux-a-b");
        assert!(crate::validate::validate_name(&login_name("codex", "a/b")).is_ok());
    }

    #[test]
    fn a_login_works_again_only_when_proven_after_the_failure_and_closed() {
        let failed = LoginFailed {
            error: "authentication_failed".into(),
            at: 100,
        };
        let mut view = LoginView {
            name: "claude.local".into(),
            open: None,
            proven_at: Some(50),
            closed: Some(1),
        };
        assert_eq!(view.works_again_since(&failed), None);
        view.proven_at = Some(200);
        assert_eq!(view.works_again_since(&failed), Some(1));
        view.open = Some(Incident {
            id: 2,
            opened_at: 300,
            reason: Reason::LoggedOut,
            tasks: Vec::new(),
        });
        assert_eq!(view.works_again_since(&failed), None);
    }

    #[test]
    fn a_failed_post_waits_longer_each_time_up_to_a_cap() {
        let mut post = Post {
            text: "t".into(),
            reply_to: None,
            intent: None,
            receipt: None,
            attempts: 1,
            message: None,
            thread: None,
            queued_at: 0,
        };
        assert_eq!(post.retry_at(), POST_RETRY_MS);
        post.attempts = 3;
        assert_eq!(post.retry_at(), 4 * POST_RETRY_MS);
        post.attempts = 40;
        assert_eq!(post.retry_at(), POST_RETRY_MAX_MS);
    }

    #[test]
    fn every_text_names_only_fleet_words_the_harness_the_place_and_task_names() {
        let alert = alert_text(
            "claude",
            "local",
            &Reason::TurnFailed {
                error: "authentication_failed".into(),
                task: "fix-login".into(),
            },
        );
        assert!(alert.contains("fix-login") && alert.contains("authentication_failed"));
        assert!(recovered_text("claude", "local", &["a".into(), "b".into()]).contains("a, b"));
        assert!(
            warning_text("claude", "local", 1_798_761_600_000).contains("2027-01-01 00:00 UTC")
        );
    }
}
