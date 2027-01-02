use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::change_request::{ChangeRequestStatus, Phase};
use crate::condition::{Condition, ConditionStatus, condition};
use crate::follow::{ChangeEntry, declared_changes, marked_by};
use crate::forge::{ChangeState, Checks, ReviewDecision, ReviewState};
use crate::grant::{self, GrantSpec, Phase as GrantPhase};
use crate::meta::{Millis, Object};
use crate::observation::Observation;
use crate::result::Outcome;
use crate::session::{AgentState, SessionState};
use crate::talk::{PARENT_LABEL, PARENT_UID_LABEL};
use crate::task::TaskStatus;

pub const NEEDS_ATTENTION: &str = "NeedsAttention";
pub const REACHABLE: &str = "Reachable";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ItemKind {
    Blocked,
    Question,
    Outcome,
    Repair,
    Review,
    Checks,
    Merge,
    Access,
    Unlock,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Act {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub task: String,
    pub kind: ItemKind,
    pub summary: String,
    pub act: Act,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Millis>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attention {
    pub items: Vec<Item>,
    pub held: Vec<String>,
}

impl Attention {
    pub fn holds(&self, id: &str) -> bool {
        self.held
            .iter()
            .any(|h| h == id || (h.ends_with('/') && id.starts_with(h.as_str())))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Raised(Item),
    Cleared(String),
}

pub fn attention(
    tasks: &[Object],
    change_requests: &[Object],
    grants: &[Object],
    now: Millis,
) -> Attention {
    let changes: BTreeMap<&str, &Object> = change_requests
        .iter()
        .map(|o| (o.metadata.name.as_str(), o))
        .collect();
    let live: Vec<(&str, &str)> = tasks
        .iter()
        .filter(|t| !t.is_deleting())
        .map(|t| (t.metadata.name.as_str(), t.metadata.uid.as_str()))
        .collect();
    let mut out = Attention::default();
    for task in tasks.iter().filter(|t| !t.is_deleting()) {
        let name = task.metadata.name.as_str();
        match serde_json::from_value::<TaskStatus>(status_or_empty(&task.status)) {
            Ok(st) => Facts {
                task,
                name,
                st: &st,
                changes: &changes,
                live: &live,
                grants,
                now,
                out: &mut out,
            }
            .collect(),
            Err(_) => out.held.push(format!("task/{name}/")),
        }
    }
    out.items.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn changes(before: &BTreeMap<String, Item>, now: &Attention) -> Vec<Change> {
    let mut out: Vec<Change> = before
        .keys()
        .filter(|id| !now.holds(id) && !now.items.iter().any(|i| &i.id == *id))
        .map(|id| Change::Cleared(id.clone()))
        .collect();
    out.extend(
        now.items
            .iter()
            .filter(|i| !before.contains_key(&i.id))
            .cloned()
            .map(Change::Raised),
    );
    out
}

pub fn advance(before: &BTreeMap<String, Item>, now: &Attention) -> BTreeMap<String, Item> {
    let mut next: BTreeMap<String, Item> = before
        .iter()
        .filter(|(id, _)| now.holds(id))
        .map(|(id, i)| (id.clone(), i.clone()))
        .collect();
    next.extend(now.items.iter().map(|i| (i.id.clone(), i.clone())));
    next
}

fn approved(cr: &ChangeRequestStatus) -> bool {
    match cr.review_decision.as_ref().map(|d| d.value) {
        Some(ReviewDecision::Approved) => true,
        Some(ReviewDecision::None) => {
            cr.reviews.iter().any(|r| r.state == ReviewState::Approved)
                && !cr
                    .reviews
                    .iter()
                    .any(|r| r.state == ReviewState::ChangesRequested)
        }
        _ => false,
    }
}

fn status_or_empty(status: &Value) -> Value {
    if status.is_null() {
        Value::Object(Default::default())
    } else {
        status.clone()
    }
}

struct Facts<'a> {
    task: &'a Object,
    name: &'a str,
    st: &'a TaskStatus,
    changes: &'a BTreeMap<&'a str, &'a Object>,
    live: &'a [(&'a str, &'a str)],
    grants: &'a [Object],
    now: Millis,
    out: &'a mut Attention,
}

enum Worker {
    Working,
    Blocked,
    Idle,
    Absent,
    Unknown,
}

enum Busy {
    Yes,
    No,
    Unknown,
}

impl Facts<'_> {
    fn id(&self, rest: &str) -> String {
        format!("task/{}/{rest}", self.name)
    }

    fn raise(
        &mut self,
        rest: &str,
        kind: ItemKind,
        summary: String,
        act: Act,
        since: Option<Millis>,
    ) {
        self.out.items.push(Item {
            id: self.id(rest),
            task: self.name.to_string(),
            kind,
            summary,
            act,
            since,
        });
    }

    fn hold(&mut self, rest: &str) {
        let id = self.id(rest);
        self.out.held.push(id);
    }

    fn commands(&self, verbs: &[&str]) -> Act {
        Act {
            commands: verbs
                .iter()
                .map(|v| v.replacen("TASK", self.name, 1))
                .collect(),
            urls: Vec::new(),
        }
    }

    fn collect(mut self) {
        self.blocked();
        self.questions();
        self.outcome();
        self.repairs("Task", &self.st.conditions.clone());
        if let Some(forge) = &self.st.forge {
            self.repairs("Forge", &forge.conditions.clone());
        }
        self.change_requests();
        self.grants();
    }

    fn grants(&mut self) {
        for object in self.grants.iter().filter(|g| !g.is_deleting()) {
            if object.spec["task"]["uid"] != *self.task.metadata.uid {
                continue;
            }
            let Ok(spec) = serde_json::from_value::<GrantSpec>(object.spec.clone()) else {
                continue;
            };
            let grant = object.metadata.name.as_str();
            match grant::status_of(object) {
                Ok(st) => self.grant(grant, &spec, &st),
                Err(_) => {
                    self.hold(&format!("Access/{grant}"));
                    self.hold(&format!("Unlock/{grant}"));
                }
            }
        }
    }

    fn grant(&mut self, name: &str, spec: &GrantSpec, st: &grant::GrantStatus) {
        let task = Observation::Known(Some(self.task.clone()));
        let over = st.is_final() || spec.ended_by(&task, self.now).is_some();
        if over || spec.task_has_ended(&task).is_none() {
            return;
        }
        if spec.decision.is_none() {
            let which = if spec.needs_a_secret() {
                " --secret NAME"
            } else {
                ""
            };
            let act = self.commands(&[
                &format!("fleet grant allow {name}{which}"),
                &format!("fleet grant refuse {name}"),
            ]);
            let mut summary = format!(
                "The worker asks for access to {}: {}. {}",
                spec.service, spec.scope, spec.reason
            );
            if let Some(rights) = spec.rights() {
                summary = format!("{summary} {rights}");
            }
            let rest = format!("Access/{name}");
            return self.raise(&rest, ItemKind::Access, summary, act, None);
        }
        let Some(ready) = condition(&st.conditions, grant::READY)
            .filter(|ready| ready.reason != grant::CANNOT_BE_USED)
        else {
            return;
        };
        let rest = format!("Unlock/{name}");
        match ready.status {
            ConditionStatus::False if st.phase == GrantPhase::Allowed => {
                let act = self.commands(&[&format!("fleet status grant {name}")]);
                let summary = format!("Access to {} waits. {}", spec.service, ready.message);
                let since = Some(ready.last_transition_time);
                self.raise(&rest, ItemKind::Unlock, summary, act, since);
            }
            ConditionStatus::Unknown => self.hold(&rest),
            _ => {}
        }
    }

    fn worker(&self) -> Worker {
        match self.st.agent_state {
            Some(AgentState::Working) => Worker::Working,
            Some(AgentState::Attention) => Worker::Blocked,
            Some(AgentState::Idle) => Worker::Idle,
            Some(AgentState::Unknown) => Worker::Unknown,
            None if self.st.session.is_none()
                || matches!(
                    self.st.session_state,
                    Some(SessionState::Lost | SessionState::Gone)
                ) =>
            {
                Worker::Absent
            }
            None => Worker::Unknown,
        }
    }

    fn parent_will_act(&self) -> bool {
        let labels = &self.task.metadata.labels;
        let Some(parent) = labels.get(PARENT_LABEL) else {
            return false;
        };
        let uid = labels.get(PARENT_UID_LABEL);
        self.live
            .iter()
            .any(|(name, live_uid)| name == parent && uid.is_none_or(|u| u == live_uid))
    }

    fn blocked(&mut self) {
        match self.worker() {
            Worker::Blocked => {
                let act = self.commands(&["fleet status task TASK"]);
                let since = self.st.activity.as_ref().map(|a| a.at);
                self.raise(
                    "Blocked",
                    ItemKind::Blocked,
                    format!(
                        "The agent waits on a permission or on input: open the terminal of \
                         Task {}, for example in thurbox, and answer it there.",
                        self.name
                    ),
                    act,
                    since,
                );
            }
            Worker::Unknown => self.hold("Blocked"),
            _ => {}
        }
    }

    fn questions(&mut self) {
        if self.parent_will_act() {
            return;
        }
        let open: Vec<(String, String)> =
            crate::talk::open_questions(&self.st.declared, &self.st.answered)
                .map(|(_, id, question)| {
                    let text = question.get("text").and_then(Value::as_str);
                    (id.to_string(), text.unwrap_or_default().to_string())
                })
                .collect();
        let mut seen = Vec::new();
        for (id, text) in open {
            if seen.contains(&id) {
                continue;
            }
            let act = if crate::talk::fits_in_a_command(&id) {
                self.commands(&[&format!("fleet send TASK --answers {id}")])
            } else {
                self.commands(&["fleet get task TASK"])
            };
            self.raise(
                &format!("Question/{id}"),
                ItemKind::Question,
                text,
                act,
                None,
            );
            seen.push(id);
        }
    }

    fn outcome(&mut self) {
        if self.parent_will_act() {
            return;
        }
        let Some(result) = &self.st.result else {
            return;
        };
        if !matches!(result.outcome, Outcome::Stuck | Outcome::Failed) {
            return;
        }
        let delivered = self.st.brief.as_ref().map_or(0, |b| b.generation);
        if result.generation < delivered {
            return;
        }
        let word = if result.outcome == Outcome::Stuck {
            "stuck"
        } else {
            "failed"
        };
        let summary = if result.summary.is_empty() {
            format!("The worker recorded {word}.")
        } else {
            format!("The worker recorded {word}: {}", result.summary)
        };
        let act = self.commands(&[
            "fleet amend TASK",
            "fleet restart TASK",
            "fleet delete task TASK",
        ]);
        self.raise(
            &format!("Outcome/{}", result.generation),
            ItemKind::Outcome,
            summary,
            act,
            None,
        );
    }

    fn repairs(&mut self, source: &str, conditions: &[Condition]) {
        let Some(c) = condition(conditions, NEEDS_ATTENTION) else {
            return;
        };
        match c.status {
            ConditionStatus::True => {
                let act = self.repair_act(source, &c.reason);
                let summary = if c.message.is_empty() {
                    c.reason.clone()
                } else {
                    format!("{}: {}", c.reason, c.message)
                };
                self.raise(
                    &format!("Repair/{source}/{}", c.reason),
                    ItemKind::Repair,
                    summary,
                    act,
                    Some(c.last_transition_time),
                );
            }
            ConditionStatus::Unknown => self.hold(&format!("Repair/{source}/")),
            ConditionStatus::False => {}
        }
    }

    fn repair_act(&self, source: &str, reason: &str) -> Act {
        let given_up = self.st.inbox.iter().find(|e| {
            self.st
                .delivery_attempts
                .get(&e.key)
                .is_some_and(|a| a.failed)
        });
        match (source, reason, given_up) {
            ("Task", "DeliveryUnconfirmed" | "DeliveryFailed" | "DeliveryQueued", Some(e)) => {
                let key = crate::event::shell_quote(&e.key);
                self.commands(&[
                    &format!("fleet send TASK --retry {key}"),
                    &format!("fleet send TASK --drop {key}"),
                ])
            }
            (
                "Task",
                "Stalled" | "WorkerGone" | "SessionLost" | "CannotResume" | "BriefNotTaken"
                | "RestartFailed" | "RestartUnconfirmed",
                _,
            ) => self.commands(&["fleet restart TASK", "fleet status task TASK"]),
            _ => self.commands(&["fleet status task TASK"]),
        }
    }

    fn change_requests(&mut self) {
        let forge = self.st.forge.clone().unwrap_or_default();
        for d in declared_changes(&self.st.declared) {
            let entry = forge.changes.get(&d.name);
            let object = self.changes.get(d.name.as_str()).copied();
            let st = object.and_then(|o| {
                serde_json::from_value::<ChangeRequestStatus>(status_or_empty(&o.status)).ok()
            });
            match (entry, object, st) {
                (Some(entry), Some(object), Some(st)) if entry.uid == object.metadata.uid => {
                    let url = object.spec["url"]
                        .as_str()
                        .map(str::to_string)
                        .or(d.url.clone());
                    self.change(&d.name, entry, &st, url);
                }
                _ => {
                    for kind in ["Review", "Checks", "Merge"] {
                        self.hold(&format!("{kind}/{}", d.name));
                    }
                }
            }
        }
    }

    fn change(
        &mut self,
        name: &str,
        entry: &ChangeEntry,
        cr: &ChangeRequestStatus,
        url: Option<String>,
    ) {
        let rest = |kind: &str| format!("{kind}/{name}");
        if cr.phase != Phase::Watching {
            return;
        }
        if condition(&cr.conditions, REACHABLE).is_some_and(|c| c.status != ConditionStatus::True) {
            for kind in ["Review", "Checks", "Merge"] {
                self.hold(&rest(kind));
            }
            return;
        }
        let Some(state) = cr.state.as_ref().map(|s| s.value) else {
            for kind in ["Review", "Checks", "Merge"] {
                self.hold(&rest(kind));
            }
            return;
        };
        if !matches!(state, ChangeState::Open | ChangeState::Draft) {
            return;
        }
        let Some(branches) = &cr.branches else {
            for kind in ["Review", "Checks", "Merge"] {
                self.hold(&rest(kind));
            }
            return;
        };
        if !branches.targets_default() {
            return;
        }
        let urls: Vec<String> = url.into_iter().collect();
        self.checks(&rest("Checks"), &entry.uid, entry.cursor, cr, &urls);
        if state != ChangeState::Open {
            return;
        }
        let approved = approved(cr);
        let busy = self.busy(cr, entry.fleet_login.as_deref());
        let act = Act {
            commands: Vec::new(),
            urls: urls.clone(),
        };
        if !approved {
            match busy {
                Busy::No => self.raise(
                    &rest("Review"),
                    ItemKind::Review,
                    "The change is ready and waits on a review.".into(),
                    act,
                    None,
                ),
                Busy::Unknown => self.hold(&rest("Review")),
                Busy::Yes => {}
            }
            return;
        }
        let passed = cr.head.as_ref().is_some_and(|h| h.checks == Checks::Passed);
        let mergeable = cr.mergeable.as_ref().and_then(|m| m.value);
        match (passed, mergeable, busy) {
            (true, Some(true), Busy::No) => self.raise(
                &rest("Merge"),
                ItemKind::Merge,
                "The change is approved, its checks passed, and it can merge.".into(),
                act,
                None,
            ),
            (true, None, _) | (true, Some(true), Busy::Unknown) => self.hold(&rest("Merge")),
            _ => {}
        }
    }

    fn checks(
        &mut self,
        rest: &str,
        uid: &str,
        cursor: u64,
        cr: &ChangeRequestStatus,
        urls: &[String],
    ) {
        let Some(head) = cr.head.as_ref().filter(|h| h.checks == Checks::Failed) else {
            return;
        };
        let reached = cursor >= head.seq && !self.undelivered_about(uid);
        if !reached {
            return;
        }
        match self.worker() {
            Worker::Idle | Worker::Absent => {}
            Worker::Unknown => return self.hold(rest),
            Worker::Working | Worker::Blocked => return,
        }
        let names: Vec<&str> = head.failing.iter().map(|f| f.name.as_str()).collect();
        let summary = if names.is_empty() {
            format!("Checks failed on {}.", head.id)
        } else {
            format!("Checks failed on {}: {}.", head.id, names.join(", "))
        };
        let mut all = urls.to_vec();
        all.extend(head.failing.iter().filter_map(|f| f.url.clone()));
        self.raise(
            rest,
            ItemKind::Checks,
            summary,
            Act {
                commands: Vec::new(),
                urls: all,
            },
            Some(head.first_seen_at),
        );
    }

    fn undelivered_about(&self, uid: &str) -> bool {
        self.st.inbox.iter().any(|e| {
            e.about.as_ref().is_some_and(|a| a.uid == uid)
                && !self
                    .st
                    .delivery_attempts
                    .get(&e.key)
                    .is_some_and(|a| a.failed)
        })
    }

    fn undelivered(&self) -> bool {
        self.st.inbox.iter().any(|e| {
            !self
                .st
                .delivery_attempts
                .get(&e.key)
                .is_some_and(|a| a.failed)
        })
    }

    fn busy(&self, cr: &ChangeRequestStatus, fleet_login: Option<&str>) -> Busy {
        let threads = self.threads_wait_on_worker(cr, fleet_login);
        if self.undelivered() || matches!(threads, Busy::Yes) {
            return Busy::Yes;
        }
        match (self.worker(), threads) {
            (Worker::Working, _) => Busy::Yes,
            (Worker::Unknown, _) | (_, Busy::Unknown) => Busy::Unknown,
            (Worker::Idle | Worker::Blocked | Worker::Absent, _) => Busy::No,
        }
    }

    fn threads_wait_on_worker(&self, cr: &ChangeRequestStatus, fleet_login: Option<&str>) -> Busy {
        let worker = self.task.metadata.uid.as_str();
        let mut last: BTreeMap<&str, (Millis, bool, bool)> = BTreeMap::new();
        for n in &cr.notes {
            let Some(thread) = n.thread.as_deref() else {
                continue;
            };
            let unresolved = n.resolved == Some(false);
            let by_worker = marked_by(&n.body) == Some(worker)
                && fleet_login.is_none_or(|login| login == n.author);
            if last.get(thread).is_none_or(|(t, _, _)| n.at >= *t) {
                last.insert(thread, (n.at, unresolved, by_worker));
            }
        }
        if last
            .values()
            .any(|(_, unresolved, by_worker)| *unresolved && !*by_worker)
        {
            return Busy::Yes;
        }
        let seen_unresolved = last
            .values()
            .filter(|(_, unresolved, _)| *unresolved)
            .count();
        let unresolved = cr.threads.map_or(0, |t| t.unresolved);
        if (seen_unresolved as u64) < unresolved {
            Busy::Unknown
        } else {
            Busy::No
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn attention(tasks: &[Object], change_requests: &[Object]) -> Attention {
        super::attention(tasks, change_requests, &[], 0)
    }

    const URL: &str = "https://forge.test/acme/widgets/pull/7";

    fn task(name: &str, status: Value) -> Object {
        serde_json::from_value(json!({
            "apiVersion": "fleet/v1alpha1", "kind": "Task",
            "metadata": {"name": name, "uid": "u1"},
            "spec": {}, "status": status
        }))
        .unwrap()
    }

    fn change(status: Value) -> Object {
        serde_json::from_value(json!({
            "apiVersion": "fleet/v1alpha1", "kind": "ChangeRequest",
            "metadata": {"name": "cr", "uid": "c1"},
            "spec": {"url": URL}, "status": status
        }))
        .unwrap()
    }

    fn ready_change() -> Value {
        json!({
            "revision": 3,
            "state": {"value": "open", "seq": 1},
            "head": {"id": "h1", "checks": "passed", "seq": 2, "firstSeenAt": 5},
            "reviewDecision": {"value": "approved", "seq": 3},
            "mergeable": {"value": true, "reason": null},
            "branches": {"base": "main", "default": "main"}
        })
    }

    fn following(agent: &str) -> Value {
        json!({
            "agentState": agent,
            "declared": [{"kind": "ChangeRequest", "url": URL, "name": "cr"}],
            "forge": {"changes": {"cr": {"uid": "c1", "cursor": 3}}}
        })
    }

    fn ids(a: &Attention) -> Vec<&str> {
        a.items.iter().map(|i| i.id.as_str()).collect()
    }

    fn with(mut base: Value, patch: Value) -> Value {
        for (k, v) in patch.as_object().unwrap() {
            base[k] = v.clone();
        }
        base
    }

    #[test]
    fn each_item_of_the_table_is_raised_by_its_facts() {
        let cases: Vec<(&str, Object, Vec<Object>, Vec<&str>)> = vec![
            (
                "blocked",
                task("t", json!({"agentState": "attention"})),
                vec![],
                vec!["task/t/Blocked"],
            ),
            (
                "working",
                task("t", json!({"agentState": "working"})),
                vec![],
                vec![],
            ),
            (
                "question",
                task(
                    "t",
                    json!({"declared": [{"kind": "Question", "id": "q1", "text": "?"}]}),
                ),
                vec![],
                vec!["task/t/Question/q1"],
            ),
            (
                "answered",
                task(
                    "t",
                    json!({
                        "declared": [{"kind": "Question", "id": "q1", "text": "?"}],
                        "answered": {"q1": {"key": "k", "from": "cli/me", "at": 1}}
                    }),
                ),
                vec![],
                vec![],
            ),
            (
                "closed and replaced",
                task(
                    "t",
                    json!({"declared": [
                        {"kind": "Question", "id": "q1", "text": "?"},
                        {"kind": "QuestionClosed", "id": "x1", "question": "q1",
                         "reason": "too broad", "replacedBy": "q2"},
                        {"kind": "Question", "id": "q2", "text": "??"}
                    ]}),
                ),
                vec![],
                vec!["task/t/Question/q2"],
            ),
            (
                "stuck",
                task(
                    "t",
                    json!({"brief": {"key": "b", "generation": 2},
                    "result": {"outcome": "stuck", "generation": 2}}),
                ),
                vec![],
                vec!["task/t/Outcome/2"],
            ),
            (
                "failed",
                task(
                    "t",
                    json!({"result": {"outcome": "failed", "generation": 1}}),
                ),
                vec![],
                vec!["task/t/Outcome/1"],
            ),
            (
                "an older generation's result",
                task(
                    "t",
                    json!({"brief": {"key": "b", "generation": 3},
                    "result": {"outcome": "stuck", "generation": 2}}),
                ),
                vec![],
                vec![],
            ),
            (
                "shipped",
                task(
                    "t",
                    json!({"result": {"outcome": "shipped", "generation": 1}}),
                ),
                vec![],
                vec![],
            ),
            (
                "task repair",
                task(
                    "t",
                    json!({"conditions": [{"type": "NeedsAttention", "status": "True",
                    "reason": "WorkerGone", "lastTransitionTime": 1, "observedGeneration": 1}]}),
                ),
                vec![],
                vec!["task/t/Repair/Task/WorkerGone"],
            ),
            (
                "forge repair",
                task(
                    "t",
                    json!({"forge": {"conditions": [{"type": "NeedsAttention",
                    "status": "True", "reason": "RelayGap", "lastTransitionTime": 1,
                    "observedGeneration": 1}]}}),
                ),
                vec![],
                vec!["task/t/Repair/Forge/RelayGap"],
            ),
            (
                "merge",
                task("t", following("idle")),
                vec![change(ready_change())],
                vec!["task/t/Merge/cr"],
            ),
            (
                "merge, worker busy",
                task("t", following("working")),
                vec![change(ready_change())],
                vec![],
            ),
            (
                "review",
                task("t", following("idle")),
                vec![change(with(
                    ready_change(),
                    json!({"reviewDecision": {"value": "none", "seq": 3}}),
                ))],
                vec!["task/t/Review/cr"],
            ),
            (
                "a draft waits on no review",
                task("t", following("idle")),
                vec![change(with(
                    ready_change(),
                    json!({"state": {"value": "draft", "seq": 1},
                    "reviewDecision": {"value": "none", "seq": 3}}),
                ))],
                vec![],
            ),
            (
                "checks on a draft",
                task("t", following("idle")),
                vec![change(with(
                    ready_change(),
                    json!({"state": {"value": "draft", "seq": 1},
                    "head": {"id": "h1", "checks": "failed", "seq": 2, "firstSeenAt": 5,
                        "failing": [{"name": "test", "url": "https://ci/1"}]}}),
                ))],
                vec!["task/t/Checks/cr"],
            ),
            (
                "checks not relayed yet",
                task(
                    "t",
                    with(
                        following("idle"),
                        json!({"forge": {"changes": {"cr": {"uid": "c1", "cursor": 1}}}}),
                    ),
                ),
                vec![change(with(
                    ready_change(),
                    json!({"state": {"value": "draft", "seq": 1},
                    "head": {"id": "h1", "checks": "failed", "seq": 2, "firstSeenAt": 5}}),
                ))],
                vec![],
            ),
            (
                "stacked",
                task("t", following("idle")),
                vec![change(with(
                    ready_change(),
                    json!({"branches": {"base": "feature", "default": "main"}}),
                ))],
                vec![],
            ),
            (
                "merged",
                task("t", following("idle")),
                vec![change(with(
                    ready_change(),
                    json!({"state": {"value": "merged", "seq": 4}}),
                ))],
                vec![],
            ),
        ];
        for (what, t, crs, want) in cases {
            assert_eq!(ids(&attention(&[t], &crs)), want, "{what}");
        }
    }

    #[test]
    fn every_item_names_where_to_act() {
        let t = task(
            "t",
            json!({
                "agentState": "attention",
                "declared": [{"kind": "Question", "id": "q1", "text": "?"}],
                "result": {"outcome": "stuck", "generation": 1},
                "conditions": [{"type": "NeedsAttention", "status": "True", "reason": "Odd",
                    "lastTransitionTime": 1, "observedGeneration": 1}]
            }),
        );
        let a = attention(&[t], &[]);
        assert_eq!(a.items.len(), 4);
        for i in &a.items {
            assert!(
                !i.act.commands.is_empty() || !i.act.urls.is_empty(),
                "{i:?}"
            );
        }
        let blocked = a
            .items
            .iter()
            .find(|i| i.kind == ItemKind::Blocked)
            .unwrap();
        assert_eq!(blocked.act.commands, vec!["fleet status task t"]);
    }

    #[test]
    fn a_given_up_entry_names_the_retry_for_its_key() {
        let t = task(
            "t",
            json!({
                "inbox": [{"key": "k1", "from": "cli/me", "text": "hi", "queuedAt": 1}],
                "deliveryAttempts": {"k1": {"failed": true}},
                "conditions": [{"type": "NeedsAttention", "status": "True", "reason": "DeliveryFailed",
                    "lastTransitionTime": 1, "observedGeneration": 1}]
            }),
        );
        let a = attention(&[t], &[]);
        assert_eq!(
            a.items[0].act.commands,
            vec!["fleet send t --retry k1", "fleet send t --drop k1"]
        );
    }

    #[test]
    fn a_command_names_an_id_and_a_key_as_they_are() {
        let declared = json!({"declared": [
            {"kind": "Question", "id": "TASK-12", "text": "?"},
            {"kind": "Question", "id": "", "text": "no id"}
        ]});
        let a = attention(&[task("t", declared)], &[]);
        assert_eq!(ids(&a), vec!["task/t/Question/TASK-12"]);
        assert_eq!(
            a.items[0].act.commands,
            vec!["fleet send t --answers TASK-12"]
        );

        let key = "plugin/chat/TASK 1";
        let given_up = json!({
            "inbox": [{"key": key, "from": "plugin/chat", "text": "hi", "queuedAt": 1}],
            "deliveryAttempts": {key: {"failed": true}},
            "conditions": [{"type": "NeedsAttention", "status": "True", "reason": "DeliveryFailed",
                "lastTransitionTime": 1, "observedGeneration": 1}]
        });
        let a = attention(&[task("t", given_up)], &[]);
        assert_eq!(
            a.items[0].act.commands,
            vec![
                "fleet send t --retry 'plugin/chat/TASK 1'",
                "fleet send t --drop 'plugin/chat/TASK 1'"
            ]
        );
    }

    #[test]
    fn an_unknown_observation_raises_nothing_and_holds_the_item() {
        let unknown_agent = attention(&[task("t", json!({"agentState": "unknown"}))], &[]);
        assert!(unknown_agent.items.is_empty());
        assert!(unknown_agent.holds("task/t/Blocked"));

        let unmirrored = attention(&[task("t", following("idle"))], &[]);
        assert!(unmirrored.items.is_empty());
        assert!(unmirrored.holds("task/t/Merge/cr"));

        let no_branches = attention(
            &[task("t", following("idle"))],
            &[change(with(ready_change(), json!({"branches": null})))],
        );
        assert!(no_branches.items.is_empty());
        assert!(no_branches.holds("task/t/Review/cr"));

        let computing = attention(
            &[task("t", following("idle"))],
            &[change(with(
                ready_change(),
                json!({"mergeable": {"value": null, "reason": null}}),
            ))],
        );
        assert!(computing.items.is_empty());
        assert!(computing.holds("task/t/Merge/cr"));

        let unreadable = attention(&[task("t", json!({"phase": 7}))], &[]);
        assert!(unreadable.holds("task/t/Anything"));
    }

    #[test]
    fn a_watcher_raises_once_per_id_and_clears_only_known_absence() {
        let blocked = attention(&[task("t", json!({"agentState": "attention"}))], &[]);
        let first = changes(&BTreeMap::new(), &blocked);
        assert!(matches!(&first[..], [Change::Raised(i)] if i.id == "task/t/Blocked"));
        let seen = advance(&BTreeMap::new(), &blocked);
        assert!(
            changes(&seen, &blocked).is_empty(),
            "no second notice for one id"
        );

        let unknown = attention(&[task("t", json!({"agentState": "unknown"}))], &[]);
        assert!(
            changes(&seen, &unknown).is_empty(),
            "unknown clears nothing"
        );
        let seen = advance(&seen, &unknown);
        assert!(seen.contains_key("task/t/Blocked"));

        let working = attention(&[task("t", json!({"agentState": "working"}))], &[]);
        assert_eq!(
            changes(&seen, &working),
            vec![Change::Cleared("task/t/Blocked".into())]
        );
        assert!(advance(&seen, &working).is_empty());
    }

    #[test]
    fn a_thread_waiting_on_the_worker_keeps_it_busy() {
        let thread = |body: &str| {
            json!([{"id": "n1", "seq": 1, "kind": "inline", "author": "ann", "thread": "th1",
                "resolved": false, "at": 1, "url": "", "body": "please rename"},
                {"id": "n2", "seq": 2, "kind": "inline", "author": "bot", "thread": "th1",
                "resolved": false, "at": 2, "url": "", "body": body}])
        };
        let replied = with(
            ready_change(),
            json!({"notes": thread("done\n<!-- fleet:worker u1 -->")}),
        );
        assert_eq!(
            ids(&attention(
                &[task("t", following("idle"))],
                &[change(replied)]
            )),
            vec!["task/t/Merge/cr"]
        );
        let mut followed = following("idle");
        for entry in followed["forge"]["changes"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            entry["fleetLogin"] = json!("fleet-bot");
        }
        let copied = with(
            ready_change(),
            json!({"notes": thread("done\n<!-- fleet:worker u1 -->")}),
        );
        assert!(
            attention(&[task("t", followed)], &[change(copied)])
                .items
                .is_empty(),
            "the mark counts only in a note Fleet's login wrote"
        );
        let waiting = with(ready_change(), json!({"notes": thread("and this too")}));
        assert!(
            attention(&[task("t", following("idle"))], &[change(waiting)])
                .items
                .is_empty()
        );
    }
}

#[cfg(test)]
mod worker_parent_and_review_edges {
    use super::*;
    use serde_json::json;

    fn attention(tasks: &[Object], change_requests: &[Object]) -> Attention {
        super::attention(tasks, change_requests, &[], 0)
    }

    const URL: &str = "https://forge.test/acme/widgets/pull/7";

    fn object(
        kind: &str,
        name: &str,
        uid: &str,
        labels: Value,
        spec: Value,
        status: Value,
    ) -> Object {
        serde_json::from_value(json!({
            "apiVersion": "fleet/v1alpha1", "kind": kind,
            "metadata": {"name": name, "uid": uid, "labels": labels},
            "spec": spec, "status": status
        }))
        .unwrap()
    }

    fn task(name: &str, status: Value) -> Object {
        object("Task", name, "u1", json!({}), json!({}), status)
    }

    fn change(name: &str, uid: &str, status: Value) -> Object {
        object(
            "ChangeRequest",
            name,
            uid,
            json!({}),
            json!({"url": URL}),
            status,
        )
    }

    fn open(decision: &str, reviews: Value) -> Value {
        json!({
            "state": {"value": "open", "seq": 1},
            "head": {"id": "h1", "checks": "passed", "seq": 1, "firstSeenAt": 1},
            "reviewDecision": {"value": decision, "seq": 1},
            "mergeable": {"value": true, "reason": null},
            "reviews": reviews,
            "branches": {"base": "main", "default": "main"}
        })
    }

    fn following(extra: Value) -> Value {
        let mut st = json!({
            "declared": [{"kind": "ChangeRequest", "url": URL, "name": "cr"}],
            "forge": {"changes": {"cr": {"uid": "c1", "cursor": 1}}}
        });
        for (k, v) in extra.as_object().unwrap() {
            st[k] = v.clone();
        }
        st
    }

    fn ids(a: &Attention) -> Vec<&str> {
        a.items.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn an_approving_review_approves_where_the_forge_requires_none() {
        let approved = json!([{"id": "r1", "author": "ann", "state": "approved", "head": "h1"}]);
        let t = task("t", following(json!({"agentState": "idle"})));
        assert_eq!(
            ids(&attention(
                std::slice::from_ref(&t),
                &[change("cr", "c1", open("none", approved))]
            )),
            vec!["task/t/Merge/cr"]
        );
        let disputed = json!([
            {"id": "r1", "author": "ann", "state": "approved", "head": "h1"},
            {"id": "r2", "author": "bob", "state": "changes-requested", "head": "h1"}
        ]);
        assert_eq!(
            ids(&attention(
                &[t],
                &[change("cr", "c1", open("none", disputed))]
            )),
            vec!["task/t/Review/cr"]
        );
    }

    #[test]
    fn a_gone_session_is_a_worker_that_will_not_act() {
        for st in [
            json!({"sessionState": "Gone"}),
            json!({"sessionState": "Lost"}),
            json!({}),
        ] {
            let a = attention(
                &[task("t", following(st.clone()))],
                &[change("cr", "c1", open("approved", json!([])))],
            );
            assert_eq!(ids(&a), vec!["task/t/Merge/cr"], "{st}");
            assert!(!a.holds("task/t/Blocked"), "{st}");
        }
        let starting = attention(
            &[task(
                "t",
                following(json!({"sessionState": "Running",
                    "session": {"id": "s1", "host": "local", "key": "k1"}})),
            )],
            &[change("cr", "c1", open("approved", json!([])))],
        );
        assert!(starting.items.is_empty());
        assert!(starting.holds("task/t/Merge/cr"));
        assert!(starting.holds("task/t/Blocked"));
    }

    #[test]
    fn a_childs_outcome_goes_to_a_parent_that_exists() {
        let parent = object("Task", "p", "up", json!({}), json!({}), json!({}));
        let child = |status: Value| {
            object(
                "Task",
                "c",
                "uc",
                json!({"gateway.fleet.dev/parent": "p", "gateway.fleet.dev/parent-uid": "up"}),
                json!({}),
                status,
            )
        };
        let stuck = json!({"sessionState": "Gone",
            "result": {"outcome": "stuck", "generation": 1},
            "declared": [{"kind": "Question", "id": "q1", "text": "?"}]});
        assert!(
            attention(&[parent, child(stuck.clone())], &[])
                .items
                .is_empty()
        );
        assert_eq!(
            ids(&attention(&[child(stuck)], &[])),
            vec!["task/c/Outcome/1", "task/c/Question/q1"],
            "an orphan's parent will not act"
        );
    }

    #[test]
    fn a_held_change_holds_no_other_change() {
        let t = task(
            "t",
            json!({
                "agentState": "idle",
                "declared": [
                    {"kind": "ChangeRequest", "url": URL, "name": "cr"},
                    {"kind": "ChangeRequest", "url": URL, "name": "cr-2"}
                ],
                "forge": {"changes": {"cr": {"uid": "c1", "cursor": 1}, "cr-2": {"uid": "c2", "cursor": 1}}}
            }),
        );
        let a = attention(&[t], &[change("cr-2", "c2", open("approved", json!([])))]);
        assert!(a.holds("task/t/Merge/cr"));
        assert!(!a.holds("task/t/Merge/cr-2"));
    }

    fn idle() -> Object {
        task("t", following(json!({"agentState": "idle"})))
    }

    fn with(mut base: Value, patch: Value) -> Value {
        for (k, v) in patch.as_object().unwrap() {
            base[k] = v.clone();
        }
        base
    }

    #[test]
    fn a_forge_that_does_not_answer_holds_the_change() {
        let timed_out = with(
            open("approved", json!([])),
            json!({"conditions": [{"type": "Reachable", "status": "Unknown", "reason": "Timeout",
                "lastTransitionTime": 1, "observedGeneration": 1}]}),
        );
        let a = attention(&[idle()], &[change("cr", "c1", timed_out)]);
        assert!(a.items.is_empty());
        assert!(a.holds("task/t/Merge/cr"));
    }

    #[test]
    fn a_change_proven_gone_raises_nothing() {
        let gone = with(open("approved", json!([])), json!({"phase": "Settled"}));
        let a = attention(&[idle()], &[change("cr", "c1", gone)]);
        assert!(a.items.is_empty());
        assert!(!a.holds("task/t/Merge/cr"));
    }

    #[test]
    fn an_unresolved_thread_past_the_note_cap_holds_review_and_merge() {
        let hidden = with(
            open("approved", json!([])),
            json!({"threads": {"unresolved": 1}, "droppedBefore": 40}),
        );
        let a = attention(&[idle()], &[change("cr", "c1", hidden)]);
        assert!(a.items.is_empty());
        assert!(a.holds("task/t/Merge/cr"));
    }
}
