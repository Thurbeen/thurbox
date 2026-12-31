use std::collections::BTreeMap;

use fleet_api::grant::Readiness;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Readiness { grant: String, patience_ms: u64 },
    Use { grant: String },
    Save(Save),
    Sources,
    Unlock { source: String },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Save {
    pub source: String,
    pub item: String,
    pub label: String,
    pub value: String,
}

impl std::fmt::Debug for Save {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Save")
            .field("source", &self.source)
            .field("item", &self.item)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Readiness(Readiness),
    Unknown(String),
    Opened(BTreeMap<String, String>),
    Sources(Vec<SourceReport>),
    Done,
    Refused(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceReport {
    pub source: String,
    pub state: SourceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceState {
    Ready,
    Locked,
    NeedsYou,
    NotSetUp,
    Unknown,
}

impl SourceState {
    pub fn words(self) -> &'static str {
        match self {
            SourceState::Ready => "ready",
            SourceState::Locked => "locked",
            SourceState::NeedsYou => "needs you",
            SourceState::NotSetUp => "not set up",
            SourceState::Unknown => "could not tell",
        }
    }
}
