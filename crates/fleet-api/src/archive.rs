use serde::{Deserialize, Serialize};

use crate::event::Event;
use crate::meta::{Millis, Object};

pub const DEFAULT_MAX_AGE_DAYS: u32 = 365;

pub const DAY_MS: Millis = 86_400_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub archived_at: Millis,
    pub task: Object,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub uid: String,
    pub month: String,
    pub file: String,
    pub archived_at: Millis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    New,
    Already,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archiving {
    Off,
    KeepFor(Millis),
}

impl Archiving {
    pub fn from_max_age_days(days: u32) -> Archiving {
        match days {
            0 => Archiving::Off,
            d => Archiving::KeepFor(Millis::from(d).saturating_mul(DAY_MS)),
        }
    }
}

impl Default for Archiving {
    fn default() -> Archiving {
        Archiving::from_max_age_days(DEFAULT_MAX_AGE_DAYS)
    }
}

pub fn month_of(millis: Millis) -> String {
    let secs = i64::try_from(millis / 1000).unwrap_or(i64::MAX);
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_default()
        .format("%Y-%m")
        .to_string()
}

pub fn file_name(name: &str, uid: &str) -> String {
    format!("{name}.{uid}.json.zst")
}
