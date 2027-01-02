use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::condition::Condition;
use crate::conversation::EffectRecord;
use crate::meta::Millis;
use crate::plan::effect_key;
use crate::quote::on_one_line;
use crate::store::FieldManager;

pub const PARENT_LABEL: &str = "gateway.fleet.dev/parent";
pub const PARENT_UID_LABEL: &str = "gateway.fleet.dev/parent-uid";
pub const ROUTE_LABEL: &str = "gateway.fleet.dev/route";

pub const DECLARED_QUESTION: &str = "Question";
pub const DECLARED_QUESTION_CLOSED: &str = "QuestionClosed";
pub const DECLARED_COMMENT: &str = "Comment";
pub const DECLARED_DRAFT: &str = "Draft";

pub const ENTRY_CAP: usize = 64 * 1024;

pub const MAX_CHILDREN: usize = 200;

pub const POSTS_CAP: usize = 100;

pub const GATEWAY_SOURCE_PREFIX: &str = "gateway/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TieState {
    Opening,
    Opened,
    Waiting,
    Tied,
    Abandoned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConversationTie {
    pub name: String,
    pub uid: String,
    pub state: TieState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildEntry {
    pub uid: String,
    #[serde(default)]
    pub seen: u64,
    #[serde(default)]
    pub declared: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answered: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostedQuestion {
    pub conversation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    pub at: Millis,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GatewayStatus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ConversationTie>,
    #[serde(default)]
    pub seen: u64,
    #[serde(default)]
    pub cursor: u64,
    #[serde(default)]
    pub declared: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub logged: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub changes: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ready: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub announced: BTreeMap<String, Millis>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub children: BTreeMap<String, ChildEntry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub posts: BTreeMap<String, EffectRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posted: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub questions: BTreeMap<String, PostedQuestion>,
    #[serde(default)]
    pub gaps: u64,
    #[serde(default, skip_serializing_if = "ReactionStatus::is_empty")]
    pub reactions: ReactionStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Queued,
    Working,
    Replied,
}

impl Mark {
    pub fn as_str(self) -> &'static str {
        match self {
            Mark::Queued => "queued",
            Mark::Working => "working",
            Mark::Replied => "replied",
        }
    }

    fn parse(word: &str) -> Option<Mark> {
        match word {
            "queued" => Some(Mark::Queued),
            "working" => Some(Mark::Working),
            "replied" => Some(Mark::Replied),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReactionStatus {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub marks: BTreeMap<String, Mark>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub replies: std::collections::BTreeSet<String>,
}

impl ReactionStatus {
    pub fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.replies.is_empty()
    }
}

pub fn react_suffix(message: &str, mark: Mark, on: bool) -> String {
    let on = if on { "on" } else { "off" };
    format!("react/{message}/{}/{on}", mark.as_str())
}

pub fn react_parse(rest: &str) -> Option<(String, Mark, bool)> {
    let mut parts = rest.rsplitn(3, '/');
    let on = match parts.next()? {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    let mark = Mark::parse(parts.next()?)?;
    let message = parts.next().filter(|m| !m.is_empty())?;
    Some((message.to_string(), mark, on))
}

pub fn react_key(name: &str, uid: &str, message: &str, mark: Mark, on: bool) -> String {
    post_key(name, uid, &react_suffix(message, mark, on))
}

pub fn react_of(name: &str, uid: &str, key: &str) -> Option<(String, Mark, bool)> {
    react_parse(key.strip_prefix(&post_key(name, uid, "react/"))?)
}

impl GatewayStatus {
    pub fn is_empty(&self) -> bool {
        *self == GatewayStatus::default()
    }

    pub fn is_tied(&self) -> bool {
        self.conversation
            .as_ref()
            .is_some_and(|c| c.state == TieState::Tied)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Answer {
    pub key: String,
    pub from: String,
    pub at: Millis,
}

pub fn relay_key(name: &str, uid: &str, conversation_uid: &str, revision: u64) -> String {
    let base = effect_key(crate::task::KIND, name, uid, "gateway", None);
    format!("{base}/{conversation_uid}/{revision}")
}

pub fn child_key(name: &str, uid: &str, child_uid: &str, item: &str) -> String {
    let base = effect_key(crate::task::KIND, name, uid, "gateway", None);
    format!("{base}/child/{child_uid}/{item}")
}

pub fn post_key(name: &str, uid: &str, item: &str) -> String {
    let base = effect_key(crate::task::KIND, name, uid, "gateway", None);
    format!("{base}/{item}")
}

pub fn declared_id(item: &Value) -> Option<&str> {
    item.get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
}

pub fn fits_in_a_command(id: &str) -> bool {
    !id.starts_with('-') && id.chars().all(crate::artifact::is_plain_id_char)
}

pub fn gateway_reads(item: &Value) -> bool {
    match item.get("kind").and_then(Value::as_str) {
        Some(
            DECLARED_QUESTION
            | DECLARED_QUESTION_CLOSED
            | DECLARED_COMMENT
            | DECLARED_DRAFT
            | crate::artifact::DECLARED_ARTIFACT,
        ) => declared_id(item).is_some(),
        Some(crate::follow::DECLARED_CHANGE_REQUEST) => {
            item.get("name").and_then(Value::as_str).is_some()
        }
        _ => false,
    }
}

pub fn question_id(item: &Value) -> Option<&str> {
    (item.get("kind").and_then(Value::as_str) == Some(DECLARED_QUESTION))
        .then(|| declared_id(item))
        .flatten()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closing<'a> {
    pub question: &'a str,
    pub reason: &'a str,
    pub replaced_by: Option<&'a str>,
}

impl<'a> Closing<'a> {
    pub fn of(item: &'a Value) -> Option<Closing<'a>> {
        if item.get("kind").and_then(Value::as_str) != Some(DECLARED_QUESTION_CLOSED) {
            return None;
        }
        Some(Closing {
            question: filled(item, "question")?,
            reason: filled(item, "reason")?,
            replaced_by: filled(item, "replacedBy"),
        })
    }

    pub fn why(&self) -> String {
        let reason = on_one_line(self.reason);
        match self.replaced_by {
            Some(id) => format!("{reason} (replaced by {})", on_one_line(id)),
            None => reason,
        }
    }
}

fn filled<'a>(item: &'a Value, field: &str) -> Option<&'a str> {
    item.get(field)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

pub fn closing_of<'a>(declared: &'a [Value], question: &str) -> Option<Closing<'a>> {
    declared
        .iter()
        .filter_map(Closing::of)
        .find(|closing| closing.question == question)
}

pub fn closing_of_declared<'a>(declared: &'a [Value], item: &Value) -> Option<Closing<'a>> {
    closing_of(declared, question_id(item)?)
}

pub fn is_settled(declared: &[Value], answered: &BTreeMap<String, Answer>, question: &str) -> bool {
    answered.contains_key(question) || closing_of(declared, question).is_some()
}

pub fn open_questions<'a>(
    declared: &'a [Value],
    answered: &'a BTreeMap<String, Answer>,
) -> impl Iterator<Item = (usize, &'a str, &'a Value)> {
    declared
        .iter()
        .enumerate()
        .filter_map(|(i, item)| Some((i, question_id(item)?, item)))
        .filter(|(_, id, _)| !is_settled(declared, answered, id))
}

pub fn check_questions(
    declared: &[Value],
    answered: &BTreeMap<String, Answer>,
    item: &Value,
) -> Result<(), String> {
    if let Some(closing) = closing_of_declared(declared, item) {
        return Err(format!(
            "the Question {:?} is closed: {}; declare the new text under a new id",
            closing.question,
            closing.why()
        ));
    }
    if item.get("kind").and_then(Value::as_str) != Some(DECLARED_QUESTION_CLOSED) {
        return Ok(());
    }
    if declared_id(item).is_none() {
        return Err("a QuestionClosed needs a string `id` of its own".into());
    }
    let Some(question) = filled(item, "question") else {
        return Err("a QuestionClosed needs `question`, the id of a declared Question".into());
    };
    if filled(item, "reason").is_none() {
        return Err("a QuestionClosed needs a `reason`, a string that is not blank".into());
    }
    if item.get("replacedBy").is_some() {
        match filled(item, "replacedBy") {
            None => return Err("`replacedBy` is the id of another Question, a string".into()),
            Some(id) if id == question => {
                return Err(format!(
                    "the Question {question:?} cannot replace itself: declare the new text under a new id"
                ));
            }
            Some(_) => {}
        }
    }
    if !declared
        .iter()
        .any(|item| question_id(item) == Some(question))
    {
        return Err(format!("no declared Question has the id {question:?}"));
    }
    if let Some(answer) = answered.get(question) {
        return Err(format!(
            "the Question {question:?} is already answered, by {}; it cannot be closed",
            answer.from
        ));
    }
    match closing_of(declared, question) {
        Some(closing) => Err(format!(
            "the Question {question:?} is already closed: {}",
            closing.why()
        )),
        None => Ok(()),
    }
}

pub fn check_answers(declared: &[Value], answers: &[String]) -> Result<(), String> {
    for id in answers {
        if id.trim().is_empty() {
            return Err("answers: an empty id names no Question".into());
        }
        if !declared
            .iter()
            .any(|item| question_id(item) == Some(id.as_str()))
        {
            return Err(format!("answers: no declared Question has the id {id:?}"));
        }
        if let Some(closing) = closing_of(declared, id) {
            return Err(format!(
                "answers: the Question {id:?} is closed: {}",
                closing.why()
            ));
        }
    }
    Ok(())
}

pub fn parent_of(labels: &BTreeMap<String, String>) -> Result<Option<(String, String)>, String> {
    match (labels.get(PARENT_LABEL), labels.get(PARENT_UID_LABEL)) {
        (None, None) => Ok(None),
        (Some(_), None) => Err(format!(
            "the label {PARENT_LABEL} needs {PARENT_UID_LABEL} beside it"
        )),
        (None, Some(_)) => Err(format!(
            "the label {PARENT_UID_LABEL} needs {PARENT_LABEL} beside it"
        )),
        (Some(name), Some(uid)) => {
            crate::validate::validate_name(name)
                .map_err(|e| format!("the label {PARENT_LABEL}: {e}"))?;
            if uid.trim().is_empty() {
                return Err(format!("the label {PARENT_UID_LABEL} is empty"));
            }
            Ok(Some((name.clone(), uid.clone())))
        }
    }
}

pub fn check_parent_unchanged(
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
) -> Result<(), String> {
    for label in [PARENT_LABEL, PARENT_UID_LABEL] {
        if old.get(label) != new.get(label) {
            return Err(format!(
                "the label {label} is set when a Task is created and never changes"
            ));
        }
    }
    Ok(())
}

pub fn may_name_parent(
    by: &FieldManager,
    plugin_access: Option<crate::plugin::TaskAccess>,
    parent: &crate::meta::Object,
) -> bool {
    match by {
        FieldManager::Apply => true,
        FieldManager::Plugin(name) => match plugin_access {
            Some(crate::plugin::TaskAccess::Any) => true,
            _ => parent.metadata.labels.get(crate::plugin::CREATOR) == Some(name),
        },
        _ => false,
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{Object, ObjectMeta};
    use crate::plugin::TaskAccess;
    use serde_json::json;

    #[test]
    fn the_keys_name_the_task_the_mirror_and_the_item() {
        assert_eq!(relay_key("t", "u7", "c3", 9), "task/t/u7/gateway/c3/9");
        assert_eq!(
            child_key("t", "u7", "k1", "result/2"),
            "task/t/u7/gateway/child/k1/result/2"
        );
        assert_eq!(
            child_key("t", "u7", "k1", "0"),
            "task/t/u7/gateway/child/k1/0"
        );
        assert_eq!(
            post_key("t", "u7", "change/cr1/4"),
            "task/t/u7/gateway/change/cr1/4"
        );
    }

    #[test]
    fn an_empty_status_is_not_stored_and_the_shape_is_the_pages() {
        let st = GatewayStatus::default();
        assert!(st.is_empty());
        assert!(!st.is_tied());
        assert_eq!(
            serde_json::to_value(&st).unwrap(),
            json!({"seen": 0, "cursor": 0, "declared": 0, "gaps": 0})
        );
        let tied = GatewayStatus {
            conversation: Some(ConversationTie {
                name: "conv-1".into(),
                uid: "c1".into(),
                state: TieState::Tied,
            }),
            ..GatewayStatus::default()
        };
        assert!(tied.is_tied() && !tied.is_empty());
        assert_eq!(
            serde_json::to_value(&tied).unwrap()["conversation"],
            json!({"name": "conv-1", "uid": "c1", "state": "tied"})
        );
        assert_eq!(
            serde_json::to_value(TieState::Abandoned).unwrap(),
            "abandoned"
        );
        let a: Answer =
            serde_json::from_value(json!({"key": "k", "from": "cli/a", "at": 1})).unwrap();
        assert_eq!(a.key, "k");
    }

    #[test]
    fn answers_must_name_declared_questions() {
        let declared = vec![
            json!({"kind": "Question", "id": "q1", "text": "?"}),
            json!({"kind": "Comment", "id": "c1", "text": "."}),
            json!({"kind": "Question", "text": "no id"}),
        ];
        assert!(check_answers(&declared, &["q1".into()]).is_ok());
        assert!(check_answers(&declared, &[]).is_ok());
        assert!(
            check_answers(&declared, &["c1".into()]).is_err(),
            "a Comment"
        );
        assert!(check_answers(&declared, &["q2".into()]).is_err());
        assert!(check_answers(&declared, &[" ".into()]).is_err());
        assert!(gateway_reads(&declared[0]) && gateway_reads(&declared[1]));
        assert!(!gateway_reads(&declared[2]), "an item without an id");
        assert!(gateway_reads(
            &json!({"kind": "ChangeRequest", "url": "u", "name": "cr-1"})
        ));
        assert!(!gateway_reads(&json!({"kind": "Note", "text": "x"})));
        assert!(gateway_reads(
            &json!({"kind": "Draft", "id": "d1", "title": "t", "url": "u"})
        ));
    }

    #[test]
    fn a_question_is_open_until_it_is_answered_or_closed() {
        let declared = vec![
            json!({"kind": "Question", "id": "q1", "text": "Closed?"}),
            json!({"kind": "Question", "id": "q2", "text": "Answered?"}),
            json!({"kind": "QuestionClosed", "id": "x1", "question": "q1",
                   "reason": "the plan\nchanged", "replacedBy": "q3"}),
            json!({"kind": "Question", "id": "q3", "text": "Open?"}),
            json!({"kind": "QuestionClosed", "id": "x2", "question": "q3"}),
        ];
        let answer = Answer {
            key: "k".into(),
            from: "cli/a".into(),
            at: 1,
        };
        let answered = BTreeMap::from([("q2".to_string(), answer)]);
        let open: Vec<(usize, &str)> = open_questions(&declared, &answered)
            .map(|(i, id, _)| (i, id))
            .collect();
        assert_eq!(open, vec![(3, "q3")], "a close without a reason is none");
        assert!(gateway_reads(&declared[2]));
        assert!(check_answers(&declared, &["q3".into()]).is_ok());
        assert_eq!(
            check_answers(&declared, &["q1".into()]).unwrap_err(),
            "answers: the Question \"q1\" is closed: the plan changed (replaced by q3)"
        );
    }

    #[test]
    fn a_close_names_an_open_question_a_reason_and_another_id() {
        let declared = vec![
            json!({"kind": "Question", "id": "q1", "text": "?"}),
            json!({"kind": "Question", "id": "q2", "text": "?"}),
            json!({"kind": "Question", "id": "q3", "text": "?"}),
            json!({"kind": "Comment", "id": "c1", "text": "."}),
            json!({"kind": "QuestionClosed", "id": "x3", "question": "q3", "reason": "moot"}),
        ];
        let answer = Answer {
            key: "k".into(),
            from: "cli/a".into(),
            at: 1,
        };
        let answered = BTreeMap::from([("q2".to_string(), answer)]);
        let check = |fields: Value| {
            let mut item =
                json!({"kind": "QuestionClosed", "id": "x1", "question": "q1", "reason": "moot"});
            for (field, value) in fields.as_object().unwrap() {
                item[field] = value.clone();
            }
            check_questions(&declared, &answered, &item)
        };
        assert_eq!(check(json!({})), Ok(()));
        assert_eq!(check(json!({"replacedBy": "q9"})), Ok(()), "declared later");
        for (fields, why) in [
            (json!({"id": " "}), "needs a string `id`"),
            (json!({"question": null}), "needs `question`"),
            (json!({"question": "q9"}), "no declared Question"),
            (json!({"question": "c1"}), "no declared Question"),
            (json!({"reason": " \n"}), "needs a `reason`"),
            (json!({"replacedBy": "q1"}), "cannot replace itself"),
            (json!({"replacedBy": 2}), "`replacedBy` is the id"),
            (json!({"question": "q2"}), "already answered, by cli/a"),
            (json!({"question": "q3"}), "already closed: moot"),
        ] {
            let got = check(fields.clone()).unwrap_err();
            assert!(got.contains(why), "{fields}: {got}");
        }
        let question = |id: &str| json!({"kind": "Question", "id": id, "text": "New?"});
        let again = check_questions(&declared, &answered, &question("q3")).unwrap_err();
        assert!(
            again.contains("is closed: moot; declare the new text"),
            "{again}"
        );
        assert_eq!(
            check_questions(&declared, &answered, &question("q4")),
            Ok(())
        );
        let other = json!({"kind": "Comment", "question": "q9"});
        assert_eq!(check_questions(&declared, &answered, &other), Ok(()));
    }

    #[test]
    fn the_parent_labels_come_together_and_never_change() {
        let mut labels = BTreeMap::new();
        assert_eq!(parent_of(&labels), Ok(None));
        labels.insert(PARENT_LABEL.to_string(), "p".to_string());
        assert!(parent_of(&labels).unwrap_err().contains(PARENT_UID_LABEL));
        labels.insert(PARENT_UID_LABEL.to_string(), "u1".to_string());
        assert_eq!(
            parent_of(&labels),
            Ok(Some(("p".to_string(), "u1".to_string())))
        );
        let mut bad = labels.clone();
        bad.insert(PARENT_LABEL.to_string(), "Not A Name".into());
        assert!(parent_of(&bad).is_err());
        let mut only_uid = BTreeMap::new();
        only_uid.insert(PARENT_UID_LABEL.to_string(), "u1".to_string());
        assert!(parent_of(&only_uid).is_err());
        let mut empty_uid = labels.clone();
        empty_uid.insert(PARENT_UID_LABEL.to_string(), " ".into());
        assert!(parent_of(&empty_uid).is_err());
        assert!(check_parent_unchanged(&labels, &labels).is_ok());
        assert!(check_parent_unchanged(&labels, &BTreeMap::new()).is_err());
        let mut moved = labels.clone();
        moved.insert(PARENT_LABEL.to_string(), "q".into());
        assert!(check_parent_unchanged(&labels, &moved).is_err());
        let mut other = BTreeMap::new();
        other.insert("topic".to_string(), "x".to_string());
        assert!(check_parent_unchanged(&BTreeMap::new(), &other).is_ok());
    }

    #[test]
    fn only_a_writer_that_may_append_to_the_parents_inbox_may_name_it() {
        let parent = |creator: Option<&str>| Object {
            api_version: crate::meta::API_VERSION.into(),
            kind: crate::task::KIND.into(),
            metadata: ObjectMeta {
                name: "p".into(),
                labels: creator
                    .map(|c| BTreeMap::from([(crate::plugin::CREATOR.to_string(), c.to_string())]))
                    .unwrap_or_default(),
                ..ObjectMeta::default()
            },
            spec: json!({}),
            status: Value::Null,
        };
        let issues = FieldManager::Plugin("issues".into());
        assert!(may_name_parent(&FieldManager::Apply, None, &parent(None)));
        assert!(may_name_parent(
            &issues,
            Some(TaskAccess::Any),
            &parent(None)
        ));
        assert!(!may_name_parent(
            &issues,
            Some(TaskAccess::Own),
            &parent(None)
        ));
        assert!(!may_name_parent(&issues, None, &parent(Some("other"))));
        assert!(may_name_parent(
            &issues,
            Some(TaskAccess::Own),
            &parent(Some("issues"))
        ));
        assert!(!may_name_parent(&FieldManager::Cli, None, &parent(None)));
        assert!(!may_name_parent(
            &FieldManager::Listener("a".into()),
            None,
            &parent(None)
        ));
    }
}
