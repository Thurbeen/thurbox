use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::agent::fetch::{compare_versions, is_dev_version, major_version};

pub const RELEASE_LINE: u64 = 3;

pub const MIGRATION_NOTES_URL: &str =
    "https://github.com/Thurbeen/thurbox/blob/main/docs/thurbox/releasing.md#v2-and-v3";

pub(crate) const RELEASES_URL: &str =
    "https://api.github.com/repos/Thurbeen/thurbox/releases?per_page=100";

const CACHE_TTL_SECS: u64 = 24 * 60 * 60;

const STARTUP_WAIT_SECS: u64 = 12 * 60 * 60;

const URGENT_TITLE_MARK: &str = "(urgent)";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Releases {
    pub line: Option<String>,
    pub ready_at_startup: Option<String>,
    pub next_major: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedCheck {
    latest: String,
    #[serde(default)]
    ready_at_startup: Option<String>,
    checked_at: u64,
}

pub fn decide_update(current: &str, latest: &str) -> Option<UpdateStatus> {
    let current = current.trim();
    let latest = latest.trim().trim_start_matches('v');
    if current.is_empty() || latest.is_empty() {
        return None;
    }
    if is_dev_version(current) {
        return None;
    }
    if compare_versions(latest, current) == std::cmp::Ordering::Greater {
        Some(UpdateStatus {
            current: current.to_string(),
            latest: latest.to_string(),
        })
    } else {
        None
    }
}

pub fn current_version() -> &'static str {
    crate::agent::fetch::binary_version()
}

fn cache_path() -> Option<PathBuf> {
    crate::paths::log_directory().map(|d| d.join("version-check.json"))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_cache() -> Option<CachedCheck> {
    let path = cache_path()?;
    let raw = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_cache(releases: &Releases) {
    let Some(path) = cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let entry = CachedCheck {
        latest: releases.line.clone().unwrap_or_default(),
        ready_at_startup: releases.ready_at_startup.clone(),
        checked_at: now_secs(),
    };
    if let Ok(json) = serde_json::to_string(&entry) {
        let _ = std::fs::write(&path, json);
    }
}

pub fn cache_is_stale() -> bool {
    match read_cache() {
        Some(c) => now_secs().saturating_sub(c.checked_at) >= CACHE_TTL_SECS,
        None => true,
    }
}

pub fn read_cached_status(auto_update: bool) -> Option<UpdateStatus> {
    announced_status(&cached_releases()?, auto_update)
}

fn cached_releases() -> Option<Releases> {
    let cached = read_cache()?;
    Some(Releases {
        line: Some(cached.latest),
        ready_at_startup: cached.ready_at_startup,
        next_major: None,
    })
}

pub fn announced_status(releases: &Releases, auto_update: bool) -> Option<UpdateStatus> {
    status_for(current_version(), releases, auto_update)
}

fn status_for(current: &str, releases: &Releases, auto_update: bool) -> Option<UpdateStatus> {
    let announced = if auto_update {
        &releases.ready_at_startup
    } else {
        &releases.line
    };
    let announced = announced.as_deref()?;
    if major_version(announced) != Some(RELEASE_LINE) {
        return None;
    }
    decide_update(current, announced)
}

fn is_ready_at_startup(release: &serde_json::Value, now: u64) -> bool {
    let text = |k: &str| release.get(k).and_then(|v| v.as_str()).unwrap_or_default();
    let published = chrono::DateTime::parse_from_rfc3339(text("published_at"))
        .ok()
        .and_then(|at| u64::try_from(at.timestamp()).ok());
    text("name").trim_end().ends_with(URGENT_TITLE_MARK)
        || published.is_some_and(|at| now.saturating_sub(at) >= STARTUP_WAIT_SECS)
}

fn keep_newer(slot: &mut Option<String>, version: &str) {
    let newer = slot
        .as_deref()
        .is_none_or(|have| compare_versions(version, have) == std::cmp::Ordering::Greater);
    if newer {
        *slot = Some(version.to_string());
    }
}

fn parse_releases(body: &str, now: u64) -> Option<Releases> {
    let list: Vec<serde_json::Value> = serde_json::from_str(body).ok()?;
    let mut releases = Releases::default();
    for release in &list {
        let flag = |k: &str| release.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        if flag("draft") || flag("prerelease") {
            continue;
        }
        let Some(tag) = release.get("tag_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let version = tag.trim().trim_start_matches('v');
        match major_version(version) {
            Some(m) if m == RELEASE_LINE => {
                keep_newer(&mut releases.line, version);
                if is_ready_at_startup(release, now) {
                    keep_newer(&mut releases.ready_at_startup, version);
                }
            }
            Some(m) if m > RELEASE_LINE => keep_newer(&mut releases.next_major, version),
            _ => {}
        }
    }
    Some(releases)
}

pub fn fetch_releases(url: &str) -> Result<Releases, String> {
    let body = crate::agent::fetch::http_get(url)?;
    parse_releases(&body, now_secs())
        .ok_or_else(|| "could not parse the GitHub release list".to_string())
}

pub fn refresh_cache() -> Result<(Releases, Option<UpdateStatus>), String> {
    let releases = fetch_releases(RELEASES_URL)?;
    let line = releases.line.clone().unwrap_or_default();
    write_cache(&releases);
    let status = decide_update(current_version(), &line);
    Ok((releases, status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_release_is_reported() {
        let s = decide_update("0.113.0", "0.114.0").expect("update");
        assert_eq!(s.current, "0.113.0");
        assert_eq!(s.latest, "0.114.0");
    }

    #[test]
    fn strips_leading_v_on_latest() {
        let s = decide_update("0.113.0", "v0.114.0").expect("update");
        assert_eq!(s.latest, "0.114.0");
    }

    #[test]
    fn same_or_older_release_reports_nothing() {
        assert!(decide_update("0.114.0", "0.114.0").is_none());
        assert!(decide_update("0.114.0", "0.113.0").is_none());
    }

    #[test]
    fn dev_build_never_reports_update() {
        assert!(decide_update("0.0.0-dev", "9.9.9").is_none());
        assert!(decide_update("0.0.0", "9.9.9").is_none());
    }

    #[test]
    fn empty_inputs_report_nothing() {
        assert!(decide_update("", "1.0.0").is_none());
        assert!(decide_update("1.0.0", "").is_none());
        assert!(decide_update("1.0.0", "   ").is_none());
    }

    fn release(tag: &str) -> serde_json::Value {
        serde_json::json!({"tag_name": tag, "draft": false, "prerelease": false})
    }

    #[test]
    fn the_line_and_the_next_major_are_picked_apart() {
        let body = serde_json::json!([
            release("v4.1.0"),
            release("v3.0.2"),
            release("v4.0.0"),
            release("v3.0.1"),
            release("v2.84.0"),
        ])
        .to_string();
        let r = parse_releases(&body, 0).unwrap();
        assert_eq!(r.line.as_deref(), Some("3.0.2"));
        assert_eq!(r.next_major.as_deref(), Some("4.1.0"));
    }

    #[test]
    fn the_newest_on_the_line_wins_whatever_the_list_order() {
        let body = serde_json::json!([release("v3.9.1"), release("v3.10.0")]).to_string();
        let r = parse_releases(&body, 0).unwrap();
        assert_eq!(r.line.as_deref(), Some("3.10.0"));
        assert_eq!(r.next_major, None);
    }

    #[test]
    fn drafts_and_prereleases_are_not_offered() {
        let body = serde_json::json!([
            {"tag_name": "v3.99.0", "draft": true, "prerelease": false},
            {"tag_name": "v4.0.0-rc1", "draft": false, "prerelease": true},
            release("v3.0.1"),
        ])
        .to_string();
        let r = parse_releases(&body, 0).unwrap();
        assert_eq!(r.line.as_deref(), Some("3.0.1"));
        assert_eq!(r.next_major, None);
    }

    fn ready_at_startup(releases: &[(&str, &str, &str)]) -> Option<String> {
        let list: Vec<_> = releases
            .iter()
            .map(|(tag, name, published)| {
                serde_json::json!({
                    "tag_name": tag, "name": name, "published_at": published,
                    "draft": false, "prerelease": false,
                })
            })
            .collect();
        let noon = chrono::DateTime::parse_from_rfc3339("2026-12-30T12:00:00Z").unwrap();
        parse_releases(
            &serde_json::json!(list).to_string(),
            noon.timestamp() as u64,
        )
        .unwrap()
        .ready_at_startup
    }

    #[test]
    fn a_startup_takes_the_newest_release_that_is_half_a_day_old() {
        let releases = [
            ("v3.0.4", "thurbox v3.0.4", "2026-12-30T11:00:00Z"),
            ("v3.0.3", "thurbox v3.0.3", "2026-12-30T00:00:01Z"),
            ("v3.0.2", "thurbox v3.0.2", "2026-12-30T00:00:00Z"),
            ("v3.0.1", "thurbox v3.0.1", "2026-12-01T00:00:00Z"),
        ];
        assert_eq!(ready_at_startup(&releases).as_deref(), Some("3.0.2"));
    }

    fn offer(line: &str, ready_at_startup: Option<&str>) -> Releases {
        Releases {
            line: Some(line.into()),
            ready_at_startup: ready_at_startup.map(Into::into),
            next_major: None,
        }
    }

    fn latest(releases: &Releases, auto_update: bool) -> Option<String> {
        status_for("3.0.1", releases, auto_update).map(|status| status.latest)
    }

    #[test]
    fn a_release_that_still_waits_is_announced_only_without_auto_update() {
        assert_eq!(
            latest(&offer("3.0.4", Some("3.0.2")), true).as_deref(),
            Some("3.0.2")
        );
        assert_eq!(latest(&offer("3.0.4", None), true), None);
        assert_eq!(
            latest(&offer("3.0.4", Some("3.0.2")), false).as_deref(),
            Some("3.0.4")
        );
    }

    #[test]
    fn a_startup_takes_a_release_marked_urgent_at_once() {
        let releases = [
            ("v3.0.3", "thurbox v3.0.3", "2026-12-30T11:59:00Z"),
            ("v3.0.2", "thurbox v3.0.2 (urgent)", "2026-12-30T11:00:00Z"),
            ("v3.0.1", "thurbox v3.0.1", "2026-12-01T00:00:00Z"),
        ];
        assert_eq!(ready_at_startup(&releases).as_deref(), Some("3.0.2"));
    }

    #[test]
    fn a_release_with_no_readable_or_a_future_date_waits() {
        for published in ["", "yesterday", "2027-01-30T12:00:00Z"] {
            let releases = [("v3.0.1", "thurbox v3.0.1", published)];
            assert_eq!(ready_at_startup(&releases), None, "{published}");
        }
    }

    #[test]
    fn a_body_that_is_not_a_list_is_an_error() {
        assert!(parse_releases(r#"{"message":"Not Found"}"#, 0).is_none());
        assert!(parse_releases("not json", 0).is_none());
        assert_eq!(parse_releases("[]", 0), Some(Releases::default()));
    }

    #[test]
    fn a_cache_from_before_the_line_rule_never_offers_another_major() {
        assert_eq!(latest(&offer("4.0.0", None), false), None);
        assert_eq!(
            latest(&offer("3.0.2", None), false).as_deref(),
            Some("3.0.2")
        );
    }

    #[test]
    fn cache_round_trips_and_drives_status() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _guard = crate::paths::TestPathGuard::new(tmp.path());

        assert!(cache_is_stale());
        assert!(read_cached_status(false).is_none());

        write_cache(&offer("3.0.4", Some("3.0.2")));
        assert!(!cache_is_stale(), "just-written cache is fresh");
        let cached = cached_releases().expect("cache present");
        assert_eq!(latest(&cached, true).as_deref(), Some("3.0.2"));
        assert_eq!(latest(&cached, false).as_deref(), Some("3.0.4"));
    }

    #[test]
    fn cache_older_than_ttl_is_stale() {
        let tmp = tempfile::TempDir::new().unwrap();
        let _guard = crate::paths::TestPathGuard::new(tmp.path());

        let path = cache_path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let entry = CachedCheck {
            latest: "9.9.9".into(),
            ready_at_startup: None,
            checked_at: 0,
        };
        std::fs::write(&path, serde_json::to_string(&entry).unwrap()).unwrap();

        assert!(cache_is_stale(), "an epoch-stamped cache is past the TTL");
    }
}
