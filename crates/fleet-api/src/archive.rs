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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    New,
    Already,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archived {
    pub written: Written,
    pub not_pruned: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archiving {
    Off,
    KeepForever,
    KeepFor(Millis),
}

impl Archiving {
    pub fn from_max_age_days(days: u32) -> Archiving {
        match days {
            0 => Archiving::KeepForever,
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

pub const NAME_BYTES_IN_FILE: usize = 200;

pub fn name_in_file(name: &str) -> &str {
    let mut end = name.len().min(NAME_BYTES_IN_FILE);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

pub fn file_name(name: &str, uid: &str) -> String {
    format!("{}.{uid}.json.zst", name_in_file(name))
}
