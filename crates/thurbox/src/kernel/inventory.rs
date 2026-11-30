use std::collections::{BTreeMap, HashSet};

use super::bundled::Source;
use super::host::{Capability, Mod};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pane,
    Module,
    Arrangement,
    Doc,
    Manifest,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Pane => "pane",
            Kind::Module => "module",
            Kind::Arrangement => "arrangement",
            Kind::Doc => "doc",
            Kind::Manifest => "manifest",
        }
    }

    fn of(relative: &str) -> Self {
        if relative == "layout.lua" {
            Kind::Arrangement
        } else if relative == crate::session::mod_spec::SPEC_FILE {
            Kind::Manifest
        } else if relative.ends_with(".md") {
            Kind::Doc
        } else if relative.starts_with("lib/") {
            Kind::Module
        } else {
            Kind::Pane
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Visible,
    Hidden,
    OnDemand,
    Unplaced,
    Failed,
    Removed,
    Disabled,
    Present,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Visible => "visible",
            State::Hidden => "hidden",
            State::OnDemand => "on demand",
            State::Unplaced => "unplaced",
            State::Failed => "failed",
            State::Removed => "removed",
            State::Disabled => "disabled",
            State::Present => "present",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub name: String,
    pub kind: Kind,
    pub slot: String,
    pub source: Source,
    pub state: State,
    pub error: Option<String>,
    pub capabilities: Vec<Capability>,
}

pub fn rows(
    mods: &[Mod],
    sources: &BTreeMap<String, Source>,
    visible: &HashSet<usize>,
    placed: &HashSet<String>,
    error: Option<&str>,
    disabled: &dyn Fn(&str) -> bool,
) -> Vec<Row> {
    let mut out = Vec::with_capacity(sources.len());
    for (path, source) in sources {
        let kind = Kind::of(path);
        let loaded = mods
            .iter()
            .enumerate()
            .find(|(_, found)| found.path == *path);

        let state = match (source, loaded) {
            (Source::Removed, _) => State::Removed,
            _ if disabled(path) => State::Disabled,
            (_, Some((_, found))) if found.decorates.is_some() => State::Present,
            (_, Some((index, found))) => {
                if visible.contains(&index) {
                    State::Visible
                } else if found.floats {
                    State::OnDemand
                } else if placed.contains(&found.slot) {
                    State::Hidden
                } else {
                    State::Unplaced
                }
            }
            (_, None) if kind == Kind::Pane => State::Failed,
            (_, None) => State::Present,
        };

        let error = error
            .filter(|error| blames(error, path))
            .map(ToString::to_string);

        out.push(Row {
            name: loaded
                .map(|(_, found)| found.name.clone())
                .unwrap_or_else(|| file_name(path).to_string()),
            path: path.clone(),
            kind,
            slot: loaded
                .map(|(_, found)| found.slot.clone())
                .filter(|_| kind == Kind::Pane)
                .unwrap_or_default(),
            source: source.clone(),
            state,
            error,
            capabilities: loaded
                .map(|(_, found)| found.capabilities.clone())
                .unwrap_or_default(),
        });
    }
    out
}

fn blames(error: &str, path: &str) -> bool {
    let name = file_name(path);
    let stem = name.strip_suffix(".lua").unwrap_or(name);
    error.starts_with(&format!("{name}:")) || error.starts_with(&format!("{stem}:"))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources(pairs: &[(&str, Source)]) -> BTreeMap<String, Source> {
        pairs
            .iter()
            .map(|(path, source)| ((*path).to_string(), source.clone()))
            .collect()
    }

    #[test]
    fn a_pane_on_disk_that_did_not_load_is_a_failure_with_its_error() {
        let rows = rows(
            &[],
            &sources(&[("mods/50_mine.lua", Source::User)]),
            &HashSet::new(),
            &HashSet::new(),
            Some("50_mine: attempt to index a nil value"),
            &|_| false,
        );
        assert_eq!(rows[0].state, State::Failed);
        assert!(rows[0].error.is_some());
    }

    #[test]
    fn an_error_naming_another_file_is_not_pinned_on_this_one() {
        let rows = rows(
            &[],
            &sources(&[("lib/theme.lua", Source::Bundled)]),
            &HashSet::new(),
            &HashSet::new(),
            Some("50_mine: attempt to index a nil value"),
            &|_| false,
        );
        assert_eq!(rows[0].state, State::Present);
        assert_eq!(rows[0].error, None);
    }

    #[test]
    fn a_removed_file_is_listed_though_nothing_loaded_it() {
        let rows = rows(
            &[],
            &sources(&[("mods/10_sessions.lua", Source::Removed)]),
            &HashSet::new(),
            &HashSet::new(),
            None,
            &|_| false,
        );
        assert_eq!(rows[0].state, State::Removed);
        assert_eq!(rows[0].source, Source::Removed);
    }

    #[test]
    fn the_arrangement_and_the_modules_are_listed_as_what_they_are() {
        let rows = rows(
            &[],
            &sources(&[
                ("layout.lua", Source::Edited),
                ("lib/theme.lua", Source::Bundled),
            ]),
            &HashSet::new(),
            &HashSet::new(),
            None,
            &|_| false,
        );
        assert_eq!(rows[0].kind, Kind::Arrangement);
        assert_eq!(rows[0].source, Source::Edited);
        assert_eq!(rows[1].kind, Kind::Module);
        assert!(rows.iter().all(|row| row.slot.is_empty()));
    }
}
