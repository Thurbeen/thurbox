use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::inbox::InboxEntry;
use crate::meta::Millis;
use crate::talk::{DECLARED_COMMENT, declared_id};

pub const DECLARED_ARTIFACT: &str = "Artifact";

pub const MAX_THREADS: usize = 200;

pub const MAX_THREAD_MESSAGES: usize = 50;

pub const MAX_THREAD_TEXT: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadState {
    Open,
    Replied,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadMessage {
    pub key: String,
    pub from: String,
    pub at: Millis,
    pub text: String,
    pub declared: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Thread {
    pub artifact: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    pub state: ThreadState,
    pub messages: Vec<ThreadMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadNote {
    pub id: String,
    pub artifact: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadTarget {
    About {
        artifact: String,
        revision: Option<u64>,
        anchor: Option<String>,
    },
    Thread(String),
}

impl ThreadTarget {
    pub fn about(spec: &str, anchor: Option<String>) -> Result<Self, String> {
        let (artifact, revision) = match spec.rsplit_once('@') {
            Some((id, rev)) => {
                let rev = rev
                    .parse::<u64>()
                    .map_err(|_| format!("--about {spec:?}: the revision after '@' is a number"))?;
                (id, Some(rev))
            }
            None => (spec, None),
        };
        if artifact.trim().is_empty() {
            return Err(format!("--about {spec:?}: names no Artifact"));
        }
        Ok(Self::About {
            artifact: artifact.to_string(),
            revision,
            anchor: anchor.filter(|a| !a.trim().is_empty()),
        })
    }
}

fn kind_of(item: &Value) -> Option<&str> {
    item.get("kind").and_then(Value::as_str)
}

fn is_artifact(item: &Value, id: &str) -> bool {
    kind_of(item) == Some(DECLARED_ARTIFACT) && declared_id(item) == Some(id)
}

fn revision_of(item: &Value) -> Option<u64> {
    item.get("revision").and_then(Value::as_u64)
}

pub fn revisions(declared: &[Value], id: &str) -> Vec<u64> {
    declared
        .iter()
        .filter(|item| is_artifact(item, id))
        .filter_map(revision_of)
        .collect()
}

pub fn current_revision(declared: &[Value], id: &str) -> Option<u64> {
    revisions(declared, id).into_iter().max()
}

fn addressed(item: &Value) -> Vec<&str> {
    item.get("addresses")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn replied_thread(item: &Value) -> Option<&str> {
    (kind_of(item) == Some(DECLARED_COMMENT))
        .then(|| item.get("thread").and_then(Value::as_str))
        .flatten()
}

pub fn check_declaration(
    declared: &[Value],
    threads: &BTreeMap<String, Thread>,
    item: &Value,
) -> Result<(), String> {
    let named: Vec<&str> = match kind_of(item) {
        Some(DECLARED_ARTIFACT) => {
            check_artifact(declared, item)?;
            let listed = item.get("addresses").is_none_or(|ids| {
                ids.as_array()
                    .is_some_and(|ids| ids.iter().all(Value::is_string))
            });
            if !listed {
                return Err("`addresses` is a list of thread ids".into());
            }
            addressed(item)
        }
        Some(DECLARED_COMMENT) => {
            if item.get("thread").is_some_and(|id| !id.is_string()) {
                return Err("`thread` is a thread id, a string".into());
            }
            replied_thread(item).into_iter().collect()
        }
        _ => Vec::new(),
    };
    match named.into_iter().find(|id| !threads.contains_key(*id)) {
        Some(id) => Err(format!("no thread {id} is open on this Task")),
        None => Ok(()),
    }
}

fn check_artifact(declared: &[Value], item: &Value) -> Result<(), String> {
    let Some(id) = declared_id(item) else {
        return Err("an Artifact needs a string `id`".into());
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if !id.chars().all(plain) {
        return Err(format!(
            "Artifact {id:?}: an id holds only letters, digits, '.', '_' and '-'"
        ));
    }
    let labelled = match item.get("type") {
        None => true,
        Some(t) => t
            .as_str()
            .is_some_and(|t| !t.is_empty() && !t.contains(char::is_whitespace)),
    };
    if !labelled {
        return Err(format!(
            "Artifact {id}: `type` is a string without white space"
        ));
    }
    let rendered = match item.get("renders") {
        None => true,
        Some(renders) => renders.as_array().is_some_and(|views| {
            views.iter().all(|view| {
                view.get("url")
                    .and_then(Value::as_str)
                    .is_some_and(|url| !url.trim().is_empty())
            })
        }),
    };
    if !rendered {
        return Err(format!(
            "Artifact {id}: `renders` is a list of objects, each with a string `url`"
        ));
    }
    let titled = item
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.trim().is_empty());
    if !titled {
        return Err(format!("Artifact {id}: needs a string `title`"));
    }
    let Some(revision) = revision_of(item).filter(|r| *r >= 1) else {
        return Err(format!(
            "Artifact {id}: needs a `revision`, a whole number from 1"
        ));
    };
    match current_revision(declared, id) {
        Some(last) if revision <= last => Err(format!(
            "Artifact {id}: revision {revision} is not higher than {last}, the last one declared"
        )),
        _ => Ok(()),
    }
}

pub fn note_for(
    declared: &[Value],
    threads: &BTreeMap<String, Thread>,
    target: &ThreadTarget,
    text: &str,
) -> Result<ThreadNote, String> {
    match target {
        ThreadTarget::Thread(id) => {
            let thread = threads
                .get(id)
                .ok_or_else(|| format!("no thread {id} is open on this Task"))?;
            Ok(ThreadNote {
                id: id.clone(),
                artifact: thread.artifact.clone(),
                revision: thread.revision,
                anchor: None,
                text: text.to_string(),
            })
        }
        ThreadTarget::About {
            artifact,
            revision,
            anchor,
        } => {
            let declared_revisions = revisions(declared, artifact);
            let Some(current) = declared_revisions.iter().copied().max() else {
                return Err(format!("no declared Artifact has the id {artifact:?}"));
            };
            let revision = revision.unwrap_or(current);
            if !declared_revisions.contains(&revision) {
                return Err(format!(
                    "Artifact {artifact} has no revision {revision}; its current one is {current}"
                ));
            }
            Ok(ThreadNote {
                id: format!("t-{}", threads.len() + 1),
                artifact: artifact.clone(),
                revision,
                anchor: anchor.clone(),
                text: text.to_string(),
            })
        }
    }
}

pub fn thread_text(task: &str, note: &ThreadNote) -> String {
    let ThreadNote {
        id,
        artifact,
        revision,
        anchor,
        text,
    } = note;
    let mut out = format!("Thread {id} on Artifact {artifact} (revision {revision}).\n");
    if let Some(anchor) = anchor {
        out.push_str("Anchor:\n");
        for line in anchor.lines() {
            out.push_str(&format!("> {line}\n"));
        }
    }
    out.push_str(&format!(
        "\n{text}\n\nReply with: fleet declare {task} --json '{{\"kind\":\"Comment\",\"id\":\"re-{id}-N\",\"thread\":\"{id}\",\"text\":\"…\"}}' (add \"resolves\":true when it is settled)."
    ));
    out
}

pub fn record(
    threads: &mut BTreeMap<String, Thread>,
    declared: &[Value],
    entry: &InboxEntry,
) -> Result<(), String> {
    let Some(note) = &entry.thread else {
        return Ok(());
    };
    for (what, text) in [
        ("message", Some(&note.text)),
        ("anchor", note.anchor.as_ref()),
    ] {
        let len = text.map_or(0, String::len);
        if len > MAX_THREAD_TEXT {
            return Err(format!(
                "thread {}: the {what} is {len} bytes, more than {MAX_THREAD_TEXT}",
                note.id
            ));
        }
    }
    let message = ThreadMessage {
        key: entry.key.clone(),
        from: entry.from.clone(),
        at: entry.queued_at,
        text: note.text.clone(),
        declared: declared.len() as u64,
    };
    if let Some(thread) = threads.get_mut(&note.id) {
        if thread.artifact != note.artifact {
            return Err(format!(
                "thread {} is on Artifact {}, not {}",
                note.id, thread.artifact, note.artifact
            ));
        }
        if thread.messages.len() >= MAX_THREAD_MESSAGES {
            return Err(format!(
                "thread {} holds {MAX_THREAD_MESSAGES} messages; open another with --about",
                note.id
            ));
        }
        thread.messages.push(message);
        thread.state = ThreadState::Open;
        return Ok(());
    }
    if !revisions(declared, &note.artifact).contains(&note.revision) {
        return Err(format!(
            "no declared Artifact has the id {:?} at revision {}",
            note.artifact, note.revision
        ));
    }
    if threads.len() >= MAX_THREADS {
        return Err(format!(
            "this Task holds {MAX_THREADS} threads; continue one with --thread"
        ));
    }
    let next = format!("t-{}", threads.len() + 1);
    if note.id != next {
        return Err(format!(
            "thread {}: the next thread of this Task is {next}",
            note.id
        ));
    }
    threads.insert(
        next,
        Thread {
            artifact: note.artifact.clone(),
            revision: note.revision,
            anchor: note.anchor.clone(),
            state: ThreadState::Open,
            messages: vec![message],
        },
    );
    Ok(())
}

pub fn settle(threads: &mut BTreeMap<String, Thread>, declared: &[Value]) {
    for (id, thread) in threads {
        let Some(last) = thread.messages.last() else {
            thread.state = ThreadState::Resolved;
            continue;
        };
        thread.state = declared
            .iter()
            .skip(last.declared as usize)
            .filter_map(|item| reply_to(item, id))
            .max()
            .unwrap_or(ThreadState::Open);
    }
}

pub fn forget(threads: &mut BTreeMap<String, Thread>, key: &str) {
    for thread in threads.values_mut() {
        thread.messages.retain(|m| m.key != key);
    }
}

pub fn rekey(threads: &mut BTreeMap<String, Thread>, key: &str, copy: &str) {
    for message in threads.values_mut().flat_map(|t| t.messages.iter_mut()) {
        if message.key == key {
            message.key = copy.to_string();
        }
    }
}

fn reply_to(item: &Value, id: &str) -> Option<ThreadState> {
    if kind_of(item) == Some(DECLARED_ARTIFACT) && addressed(item).contains(&id) {
        return Some(ThreadState::Resolved);
    }
    if replied_thread(item) != Some(id) {
        return None;
    }
    match item.get("resolves").and_then(Value::as_bool) {
        Some(true) => Some(ThreadState::Resolved),
        _ => Some(ThreadState::Replied),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn artifact(revision: u64) -> Value {
        json!({"kind": "Artifact", "id": "design", "title": "Design", "revision": revision})
    }

    fn entry(key: &str, note: ThreadNote) -> InboxEntry {
        InboxEntry {
            key: key.into(),
            from: "cli/sam".into(),
            text: "composed".into(),
            about: None,
            answers: Vec::new(),
            amends: None,
            notice: None,
            thread: Some(note),
            queued_at: 7,
        }
    }

    fn opened(declared: &[Value]) -> BTreeMap<String, Thread> {
        let mut threads = BTreeMap::new();
        let target = ThreadTarget::about("design", None).unwrap();
        let note = note_for(declared, &threads, &target, "Why?").unwrap();
        record(&mut threads, declared, &entry("k1", note)).unwrap();
        threads
    }

    #[test]
    fn about_reads_an_optional_revision_after_the_last_at_sign() {
        assert_eq!(
            ThreadTarget::about("design@3", Some("  ".into())),
            Ok(ThreadTarget::About {
                artifact: "design".into(),
                revision: Some(3),
                anchor: None
            })
        );
        assert!(ThreadTarget::about("design@new", None).is_err());
        assert!(ThreadTarget::about("@2", None).is_err());
    }

    #[test]
    fn a_thread_names_a_declared_revision_and_defaults_to_the_current_one() {
        let declared = vec![artifact(1), artifact(3)];
        let threads = BTreeMap::new();
        let about = |spec: &str| {
            note_for(
                &declared,
                &threads,
                &ThreadTarget::about(spec, None).unwrap(),
                "x",
            )
        };
        assert_eq!(about("design").unwrap().revision, 3);
        assert_eq!(about("design@1").unwrap().revision, 1);
        assert!(about("design@2").unwrap_err().contains("no revision 2"));
        assert!(about("plan").unwrap_err().contains("no declared Artifact"));
    }

    #[test]
    fn a_thread_is_open_until_a_declaration_after_its_last_message_replies() {
        let mut declared = vec![artifact(1)];
        let mut threads = opened(&declared);
        settle(&mut threads, &declared);
        assert_eq!(threads["t-1"].state, ThreadState::Open);

        declared.push(json!({"kind": "Comment", "id": "c1", "thread": "t-1", "text": "Because."}));
        settle(&mut threads, &declared);
        assert_eq!(threads["t-1"].state, ThreadState::Replied);

        let again = note_for(
            &declared,
            &threads,
            &ThreadTarget::Thread("t-1".into()),
            "And?",
        )
        .unwrap();
        record(&mut threads, &declared, &entry("k2", again)).unwrap();
        settle(&mut threads, &declared);
        assert_eq!(threads["t-1"].state, ThreadState::Open, "an earlier reply");

        declared.push(json!({"kind": "Artifact", "id": "design", "title": "Design", "revision": 2, "addresses": ["t-1"]}));
        settle(&mut threads, &declared);
        assert_eq!(threads["t-1"].state, ThreadState::Resolved);
    }

    #[test]
    fn a_resolving_reply_wins_over_a_plain_one() {
        let mut declared = vec![artifact(1)];
        let mut threads = opened(&declared);
        declared.push(json!({"kind": "Comment", "id": "c1", "thread": "t-1", "text": "Done.", "resolves": true}));
        declared.push(json!({"kind": "Comment", "id": "c2", "thread": "t-1", "text": "Also."}));
        settle(&mut threads, &declared);
        assert_eq!(threads["t-1"].state, ThreadState::Resolved);
    }

    #[test]
    fn a_declaration_names_only_threads_that_exist_and_a_higher_revision() {
        let declared = vec![artifact(2)];
        let threads = opened(&declared);
        let check = |item: Value| check_declaration(&declared, &threads, &item);
        assert!(check(artifact(3)).is_ok());
        assert!(
            check(artifact(2))
                .unwrap_err()
                .contains("not higher than 2")
        );
        assert!(check(json!({"kind": "Artifact", "id": "design", "revision": 3})).is_err());
        assert!(check(json!({"kind": "Comment", "id": "c", "thread": "t-1"})).is_ok());
        assert!(check(json!({"kind": "Comment", "id": "c", "thread": "t-2"})).is_err());
        assert!(check(json!({"kind": "Note", "thread": "t-2"})).is_ok());
    }

    #[test]
    fn a_thread_id_is_the_next_one_and_its_bounds_hold() {
        let declared = vec![artifact(1)];
        let mut threads = opened(&declared);
        let skipped = ThreadNote {
            id: "t-5".into(),
            artifact: "design".into(),
            revision: 1,
            anchor: None,
            text: "x".into(),
        };
        assert!(record(&mut threads, &declared, &entry("k", skipped.clone())).is_err());
        let long = ThreadNote {
            id: "t-1".into(),
            text: "x".repeat(MAX_THREAD_TEXT + 1),
            ..skipped
        };
        assert!(record(&mut threads, &declared, &entry("k", long)).is_err());
    }

    #[test]
    fn an_artifact_id_and_its_renders_are_well_formed() {
        let threads = BTreeMap::new();
        let check = |item: Value| check_declaration(&[], &threads, &item);
        let with = |key: &str, value: Value| {
            let mut item = artifact(1);
            item[key] = value;
            item
        };
        assert!(
            check(with("id", json!("api@v2")))
                .unwrap_err()
                .contains("letters")
        );
        assert!(check(with("id", json!("my design"))).is_err());
        assert!(check(with("id", json!("design's"))).is_err());
        assert!(check(with("id", json!("a;$(b)"))).is_err());
        assert!(check(with("id", json!("api-v2.1_final"))).is_ok());
        assert!(
            check(with("addresses", json!("t-1")))
                .unwrap_err()
                .contains("addresses")
        );
        assert!(check(with("addresses", json!([1]))).is_err());
        assert!(
            check(json!({"kind": "Comment", "id": "c", "thread": 1}))
                .unwrap_err()
                .contains("thread")
        );
        assert!(check(with("type", json!("de sign"))).is_err());
        assert!(check(with("type", json!("design"))).is_ok());
        assert!(check(with("renders", json!("https://x"))).is_err());
        assert!(check(with("renders", json!(["https://x"]))).is_err());
        assert!(check(with("renders", json!([{"renderer": "file"}]))).is_err());
        assert!(check(with("renders", json!([{"renderer": "page", "url": ""}]))).is_err());
        assert!(
            check(with(
                "renders",
                json!([{"renderer": "page", "url": "https://x"}])
            ))
            .is_ok()
        );
        assert!(check(with("renders", json!([]))).is_ok());
    }

    #[test]
    fn an_anchor_is_bounded_like_a_message() {
        let declared = vec![artifact(1)];
        let mut threads = BTreeMap::new();
        let long = ThreadNote {
            id: "t-1".into(),
            artifact: "design".into(),
            revision: 1,
            anchor: Some("x".repeat(MAX_THREAD_TEXT + 1)),
            text: "x".into(),
        };
        let err = record(&mut threads, &declared, &entry("k", long)).unwrap_err();
        assert!(err.contains("anchor"), "{err}");
    }

    #[test]
    fn a_dropped_entry_leaves_its_thread_and_a_retried_one_keeps_it_under_the_new_key() {
        let mut declared = vec![artifact(1)];
        let mut threads = opened(&declared);
        declared.push(json!({"kind": "Comment", "id": "c1", "thread": "t-1", "text": "Because."}));
        let again = note_for(
            &declared,
            &threads,
            &ThreadTarget::Thread("t-1".into()),
            "And?",
        );
        record(&mut threads, &declared, &entry("k2", again.unwrap())).unwrap();

        rekey(&mut threads, "k2", "k2-copy");
        assert_eq!(threads["t-1"].messages[1].key, "k2-copy");

        forget(&mut threads, "k2-copy");
        settle(&mut threads, &declared);
        assert_eq!(threads["t-1"].messages.len(), 1);
        assert_eq!(
            threads["t-1"].state,
            ThreadState::Replied,
            "the earlier reply stands"
        );

        forget(&mut threads, "k1");
        settle(&mut threads, &declared);
        assert!(threads["t-1"].messages.is_empty());
        assert_eq!(
            threads["t-1"].state,
            ThreadState::Resolved,
            "nothing is owed"
        );
        let next = note_for(
            &declared,
            &threads,
            &ThreadTarget::about("design", None).unwrap(),
            "x",
        );
        assert_eq!(next.unwrap().id, "t-2", "an emptied thread keeps its id");
    }

    #[test]
    fn the_delivered_text_names_the_thread_the_anchor_and_the_reply() {
        let note = ThreadNote {
            id: "t-2".into(),
            artifact: "design".into(),
            revision: 4,
            anchor: Some("line one\nline two".into()),
            text: "Why?".into(),
        };
        let text = thread_text("t1", &note);
        assert!(text.starts_with("Thread t-2 on Artifact design (revision 4).\nAnchor:\n> line one\n> line two\n\nWhy?\n\nReply with: fleet declare t1 --json"), "{text}");
        assert!(text.contains(r#""thread":"t-2""#));
    }
}
