use fleet_api::condition::{ConditionStatus, set_condition, settle_transitions};
use fleet_api::gateway::ConversationRef;
use fleet_api::harness::{CheckAnswer, LoginPlug};
use fleet_api::login::{
    self, Answer, BLIND_RUNS, Blind, CHECK_EVERY_MS, Checked, Closed, DAY_MS, Incident, LoginSpec,
    LoginStatus, POSTS_KEPT, PROBE_EVERY_MS, Post, REOPEN_WITHIN_MS, Reason, TaskUse,
};
use fleet_api::meta::{Millis, Object};
use fleet_api::plan::{Action, Effect, Intent, Plan, effect_key};
use fleet_api::runtime::Ran;
use fleet_api::store::FieldManager;
use fleet_api::validate::typed;
use fleet_api::{Observation, StoreError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub account: String,
    pub route: String,
    pub channel: ConversationRef,
}

#[derive(Debug, Clone)]
pub struct LoginInput<'a> {
    pub object: &'a Object,
    pub plug: LoginPlug,
    pub tasks: Observation<Vec<TaskUse>>,
    pub destination: Option<Destination>,
    pub observations: LoginObservations,
    pub now: Millis,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoginObservations {
    pub check: Option<Observation<Ran>>,
    pub probe: Option<Observation<Ran>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Check,
    Probe,
}

pub const UNKNOWN_RETRY_MS: Millis = 30_000;

pub const POST_ATTEMPTS_BEFORE_ATTENTION: u32 = 3;

#[derive(Debug, Clone, Copy, Default)]
pub struct LoginController;

pub mod conditions {
    pub const LOGGED_IN: &str = "LoggedIn";
    pub const WORKS: &str = "Works";
    pub const NOTIFIED: &str = "Notified";
}
use conditions::*;

impl LoginController {
    pub const KIND: &'static str = login::KIND;
    pub const MANAGER: FieldManager = FieldManager::LoginController;

    pub fn due(object: &Object, now: Millis) -> bool {
        if object.is_deleting() {
            return false;
        }
        match decode(object) {
            Ok((_, st)) => st.not_before.is_none_or(|t| t <= now),
            Err(_) => true,
        }
    }

    pub fn due_with(object: &Object, now: Millis, tasks: &[TaskUse]) -> bool {
        if LoginController::due(object, now) {
            return true;
        }
        let Ok((_, st)) = decode(object) else {
            return true;
        };
        let proven = st.proven_at.unwrap_or(0);
        tasks.iter().any(|t| {
            t.failed.as_ref().is_some_and(|f| f.at > proven)
                && !st
                    .incident
                    .as_ref()
                    .is_some_and(|i| i.tasks.contains(&t.name))
        })
    }

    pub fn asks(&self, input: &LoginInput<'_>) -> Result<Vec<Ask>, StoreError> {
        if input.object.is_deleting() {
            return Ok(Vec::new());
        }
        let (_, st) = decode(input.object)?;
        let now = input.now;
        if input.plug.check.is_some()
            && input.observations.check.is_none()
            && st
                .checked
                .as_ref()
                .is_none_or(|c| now.saturating_sub(c.at) >= CHECK_EVERY_MS)
        {
            return Ok(vec![Ask::Check]);
        }
        let latest = match &input.observations.check {
            Some(Observation::Known(ran)) => {
                input.plug.check.as_ref().map(|check| answer_of(check, ran))
            }
            _ => None,
        };
        let logged_out = match latest {
            Some(CheckAnswer::LoggedOut) => true,
            Some(CheckAnswer::LoggedIn {
                ends_at: Some(ends_at),
            }) => ends_at <= now,
            Some(_) => false,
            None => st.checked.as_ref().is_some_and(|c| {
                c.answer == Answer::LoggedOut || c.ends_at.is_some_and(|e| e <= now)
            }),
        };
        let probe_due = st
            .probed_at
            .is_none_or(|at| now.saturating_sub(at) >= PROBE_EVERY_MS);
        if input.plug.probe.is_some()
            && input.observations.probe.is_none()
            && st.incident.is_some()
            && !logged_out
            && probe_due
        {
            return Ok(vec![Ask::Probe]);
        }
        Ok(Vec::new())
    }

    pub fn reconcile(&self, input: &LoginInput<'_>) -> Result<Plan, StoreError> {
        if input.object.is_deleting() {
            return Ok(Plan::default());
        }
        let (spec, before) = decode(input.object)?;
        let mut pass = Pass {
            input,
            spec: &spec,
            st: before.clone(),
            effects: Vec::new(),
        };
        pass.settle_posts();
        pass.read_check();
        pass.read_failures();
        pass.read_probe();
        pass.close_on_check_alone();
        pass.post_next();
        pass.prune_posts();
        pass.set_conditions();
        pass.schedule();
        settle_transitions(&mut pass.st.conditions, &before.conditions);
        let delete = pass.retired();
        let status = if pass.st == before {
            None
        } else {
            Some(
                serde_json::to_value(&pass.st)
                    .map_err(|e| StoreError::Invalid(format!("Login status: {e}")))?,
            )
        };
        Ok(Plan {
            status,
            effects: pass.effects,
            delete,
            ..Plan::default()
        })
    }
}

pub fn decode(object: &Object) -> Result<(LoginSpec, LoginStatus), StoreError> {
    let spec: LoginSpec = typed(login::KIND, &object.spec)?;
    let status = if object.status.is_null() {
        LoginStatus::default()
    } else {
        serde_json::from_value(object.status.clone())
            .map_err(|e| StoreError::Invalid(format!("Login status: {e}")))?
    };
    Ok((spec, status))
}

fn answer_of(check: &fleet_api::harness::LoginCheck, ran: &Ran) -> CheckAnswer {
    match ran {
        Ran::Exited {
            code,
            stdout,
            stderr,
        } => check.read(*code, stdout, stderr),
        Ran::TimedOut => CheckAnswer::Blind {
            why: "it timed out".into(),
        },
        Ran::Failed { why } => CheckAnswer::Blind {
            why: format!("it could not run: {why}"),
        },
    }
}

struct Pass<'a, 'b> {
    input: &'a LoginInput<'b>,
    spec: &'a LoginSpec,
    st: LoginStatus,
    effects: Vec<Effect>,
}

impl Pass<'_, '_> {
    fn now(&self) -> Millis {
        self.input.now
    }

    fn key(&self, what: &str) -> String {
        let meta = &self.input.object.metadata;
        format!(
            "{}/{what}",
            effect_key(login::KIND, &meta.name, &meta.uid, "post", None)
        )
    }

    fn cond(&mut self, t: &str, s: ConditionStatus, reason: &str, message: impl Into<String>) {
        let (generation, now) = (self.input.object.metadata.generation, self.now());
        set_condition(
            &mut self.st.conditions,
            t,
            s,
            reason,
            message,
            generation,
            now,
        );
    }

    fn queue(&mut self, what: &str, text: String, reply_to: Option<String>) {
        if self.input.destination.is_none() {
            return;
        }
        let key = self.key(what);
        if self.st.posts.contains_key(&key) {
            return;
        }
        let queued_at = self.now();
        self.st.posts.insert(
            key,
            Post {
                text,
                reply_to,
                intent: None,
                receipt: None,
                attempts: 0,
                message: None,
                thread: None,
                queued_at,
            },
        );
    }

    fn settle_posts(&mut self) {
        self.st.posts.values_mut().for_each(Post::settle);
    }

    fn read_check(&mut self) {
        let (Some(check), Some(observed)) =
            (&self.input.plug.check, &self.input.observations.check)
        else {
            return;
        };
        let Observation::Known(ran) = observed else {
            return;
        };
        let answer = answer_of(check, ran);
        let now = self.now();
        let (harness, host) = (self.spec.harness.clone(), self.spec.host.clone());
        match answer {
            CheckAnswer::Blind { why } => {
                self.st.checked = Some(Checked {
                    at: now,
                    answer: Answer::Blind,
                    ends_at: None,
                    why: Some(why),
                });
                let blind = self.st.blind.get_or_insert(Blind {
                    since: now,
                    runs: 0,
                    told: false,
                });
                blind.runs += 1;
                if blind.runs >= BLIND_RUNS && !blind.told {
                    blind.told = true;
                    let (since, runs) = (blind.since, blind.runs);
                    self.queue(
                        &format!("blind/{since}"),
                        login::blind_text(&harness, &host, runs),
                        None,
                    );
                }
            }
            readable => {
                if let Some(blind) = self.st.blind.take()
                    && blind.told
                {
                    self.queue(
                        &format!("sees/{}", blind.since),
                        login::sees_text(&harness, &host),
                        None,
                    );
                }
                match readable {
                    CheckAnswer::LoggedOut => {
                        self.st.checked = Some(Checked {
                            at: now,
                            answer: Answer::LoggedOut,
                            ends_at: None,
                            why: None,
                        });
                        self.open(Reason::LoggedOut, None);
                    }
                    CheckAnswer::LoggedIn { ends_at } => {
                        self.st.checked = Some(Checked {
                            at: now,
                            answer: Answer::LoggedIn,
                            ends_at,
                            why: None,
                        });
                        match ends_at {
                            Some(at) if at <= now => self.open(Reason::Expired { at }, None),
                            Some(at) => self.warn(at),
                            None => {}
                        }
                    }
                    CheckAnswer::Blind { .. } => {}
                }
            }
        }
    }

    fn warn(&mut self, ends_at: Millis) {
        let Some(days) = self.input.plug.warn_days else {
            return;
        };
        let near = ends_at.saturating_sub(self.now()) <= Millis::from(days) * DAY_MS;
        if !near || self.st.incident.is_some() || self.st.warned_for == Some(ends_at) {
            return;
        }
        self.st.warned_for = Some(ends_at);
        let text = login::warning_text(&self.spec.harness, &self.spec.host, ends_at);
        self.queue(&format!("warning/{ends_at}"), text, None);
    }

    fn read_failures(&mut self) {
        let Observation::Known(tasks) = &self.input.tasks else {
            return;
        };
        let proven = self.st.proven_at.unwrap_or(0);
        let mut failed: Vec<(&String, &fleet_api::signal::LoginFailed)> = tasks
            .iter()
            .filter_map(|t| Some((&t.name, t.failed.as_ref()?)))
            .filter(|(_, f)| f.at > proven)
            .collect();
        failed.sort_by_key(|(name, f)| (f.at, (*name).clone()));
        for (name, f) in failed {
            self.open(
                Reason::TurnFailed {
                    error: f.error.clone(),
                    task: name.clone(),
                },
                Some(name.clone()),
            );
        }
    }

    fn open(&mut self, reason: Reason, task: Option<String>) {
        let now = self.now();
        if let Some(incident) = &mut self.st.incident {
            if let Some(task) = task
                && !incident.tasks.contains(&task)
            {
                incident.tasks.push(task);
                incident.tasks.sort();
            }
            return;
        }
        let recent = self
            .st
            .closed
            .take()
            .filter(|c| now.saturating_sub(c.at) < REOPEN_WITHIN_MS);
        let (id, mut tasks) = match recent {
            Some(c) => (c.id, c.tasks),
            None => {
                self.st.incidents += 1;
                (self.st.incidents, Vec::new())
            }
        };
        if let Some(task) = task
            && !tasks.contains(&task)
        {
            tasks.push(task);
            tasks.sort();
        }
        let text = login::alert_text(&self.spec.harness, &self.spec.host, &reason);
        self.st.incident = Some(Incident {
            id,
            opened_at: now,
            reason,
            tasks,
        });
        self.queue(&format!("alert/{id}"), text, None);
    }

    fn read_probe(&mut self) {
        let Some(Observation::Known(ran)) = &self.input.observations.probe else {
            return;
        };
        self.st.probed_at = Some(self.now());
        if matches!(ran, Ran::Exited { code: Some(0), .. }) {
            self.close();
        } else {
            let why = match ran {
                Ran::Exited { code, .. } => format!(
                    "the recovery request exited {}",
                    code.map_or_else(|| "by signal".to_string(), |c| c.to_string())
                ),
                Ran::TimedOut => "the recovery request timed out".into(),
                Ran::Failed { why } => format!("the recovery request could not run: {why}"),
            };
            self.cond(WORKS, ConditionStatus::False, "RequestFailed", why);
        }
    }

    fn close_on_check_alone(&mut self) {
        if self.input.plug.probe.is_some() || self.st.incident.is_none() {
            return;
        }
        let now = self.now();
        let fresh = matches!(
            &self.st.checked,
            Some(Checked { at, answer: Answer::LoggedIn, ends_at, .. })
                if *at == now && ends_at.is_none_or(|e| e > now)
        );
        if fresh {
            self.close();
        }
    }

    fn close(&mut self) {
        let now = self.now();
        self.st.proven_at = Some(now);
        let Some(incident) = self.st.incident.take() else {
            return;
        };
        let text = login::recovered_text(&self.spec.harness, &self.spec.host, &incident.tasks);
        let reply_to = Some(self.key(&format!("alert/{}", incident.id)));
        self.queue(&format!("recovered/{}", incident.id), text, reply_to);
        self.st.closed = Some(Closed {
            id: incident.id,
            at: now,
            tasks: incident.tasks,
        });
    }

    fn next_post(&self) -> Option<String> {
        self.st
            .posts
            .iter()
            .filter(|(_, p)| !p.delivered())
            .min_by_key(|(key, p)| (p.queued_at, (*key).clone()))
            .map(|(key, _)| key.clone())
    }

    fn post_next(&mut self) {
        let Some(destination) = self.input.destination.clone() else {
            return;
        };
        let Some(key) = self.next_post() else {
            return;
        };
        let now = self.now();
        let post = &self.st.posts[&key];
        let waiting = post.intent.is_some() && post.retry_at() > now;
        if waiting {
            return;
        }
        let thread = post
            .reply_to
            .as_ref()
            .and_then(|k| self.st.posts.get(k))
            .and_then(|p| p.thread.clone());
        let generation = self.input.object.metadata.generation;
        let Some(post) = self.st.posts.get_mut(&key) else {
            return;
        };
        post.attempts += 1;
        post.receipt = None;
        post.intent = Some(Intent {
            action: "post".into(),
            at: now,
            generation,
        });
        let text = post.text.clone();
        let action = match thread {
            Some(conversation) => Action::Post {
                account: destination.account,
                conversation,
                text,
            },
            None => Action::Open {
                account: destination.account,
                route: destination.route,
                channel: destination.channel,
                text,
            },
        };
        self.effects.push(Effect { key, action });
    }

    fn logged_out(&self) -> bool {
        let now = self.now();
        self.st
            .checked
            .as_ref()
            .is_some_and(|c| c.answer == Answer::LoggedOut || c.ends_at.is_some_and(|e| e <= now))
    }

    fn prune_posts(&mut self) {
        let mut kept: Vec<String> = self
            .st
            .posts
            .values()
            .filter_map(|p| p.reply_to.clone())
            .collect();
        for id in [
            self.st.incident.as_ref().map(|i| i.id),
            self.st.closed.as_ref().map(|c| c.id),
        ]
        .into_iter()
        .flatten()
        {
            kept.push(self.key(&format!("alert/{id}")));
            kept.push(self.key(&format!("recovered/{id}")));
        }
        while self.st.posts.len() > POSTS_KEPT {
            let oldest = self
                .st
                .posts
                .iter()
                .filter(|(key, p)| p.delivered() && !kept.contains(key))
                .min_by_key(|(key, p)| (p.queued_at, (*key).clone()))
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    self.st.posts.remove(&key);
                }
                None => break,
            }
        }
    }

    fn set_conditions(&mut self) {
        match self.st.checked.clone() {
            Some(Checked {
                answer: Answer::LoggedIn,
                ends_at,
                ..
            }) => {
                let message = ends_at.map_or_else(String::new, |at| {
                    format!("the login ends by {} at the latest", login::when(at))
                });
                self.cond(LOGGED_IN, ConditionStatus::True, "Stored", message);
            }
            Some(Checked {
                answer: Answer::LoggedOut,
                ..
            }) => self.cond(LOGGED_IN, ConditionStatus::False, "NotStored", ""),
            Some(Checked { why, .. }) => {
                let runs = self.st.blind.as_ref().map_or(0, |b| b.runs);
                self.cond(
                    LOGGED_IN,
                    ConditionStatus::Unknown,
                    "CheckBlind",
                    format!(
                        "{} ({runs} runs in a row)",
                        why.unwrap_or_else(|| "unreadable".into())
                    ),
                );
            }
            None => {}
        }
        match self.st.incident.clone() {
            Some(incident) => {
                let reason = match incident.reason {
                    Reason::TurnFailed { .. } => "TurnFailed",
                    Reason::LoggedOut => "LoggedOut",
                    Reason::Expired { .. } => "Expired",
                };
                let held =
                    fleet_api::condition::condition(&self.st.conditions, WORKS).is_some_and(|c| {
                        c.status == ConditionStatus::False && c.reason == "RequestFailed"
                    });
                if !held || self.input.observations.probe.is_none() {
                    self.cond(
                        WORKS,
                        ConditionStatus::False,
                        reason,
                        format!(
                            "incident {}: {}",
                            incident.id,
                            login::reason_text(&incident.reason)
                        ),
                    );
                }
            }
            None if self.st.proven_at.is_some() => {
                self.cond(WORKS, ConditionStatus::True, "Proven", "");
            }
            None => {}
        }
        let failing = self
            .st
            .posts
            .values()
            .any(|p| !p.delivered() && p.attempts >= POST_ATTEMPTS_BEFORE_ATTENTION);
        if self.input.destination.is_none() {
            if self.st.incident.is_some() {
                self.cond(
                    NOTIFIED,
                    ConditionStatus::False,
                    "NoDestination",
                    "no [gateway] questions route or logs channel to post to",
                );
            }
        } else if failing {
            self.cond(
                NOTIFIED,
                ConditionStatus::False,
                "PostFailing",
                "a post failed; Fleet retries it",
            );
        } else if self.st.posts.values().any(|p| !p.delivered()) {
            self.cond(
                NOTIFIED,
                ConditionStatus::Unknown,
                "Posting",
                "a post is not delivered yet",
            );
        } else if !self.st.posts.is_empty() {
            self.cond(NOTIFIED, ConditionStatus::True, "Posted", "");
        }
    }

    fn schedule(&mut self) {
        let now = self.now();
        let mut next: Vec<Millis> = Vec::new();
        if self.input.plug.check.is_some() {
            let unknown = matches!(
                self.input.observations.check,
                Some(Observation::Unknown { .. })
            );
            next.push(match (&self.st.checked, unknown) {
                (_, true) | (None, _) => now + UNKNOWN_RETRY_MS,
                (Some(c), false) => c.at + CHECK_EVERY_MS,
            });
        }
        if self.st.incident.is_some() && self.input.plug.probe.is_some() && !self.logged_out() {
            let unknown = matches!(
                self.input.observations.probe,
                Some(Observation::Unknown { .. })
            );
            next.push(match (self.st.probed_at, unknown) {
                (_, true) => now + UNKNOWN_RETRY_MS,
                (None, false) => now,
                (Some(at), false) => at + PROBE_EVERY_MS,
            });
        }
        if let Some(key) = self.next_post()
            && self.input.destination.is_some()
        {
            next.push(self.st.posts[&key].retry_at());
        }
        self.st.not_before = next.into_iter().min().map(|t| t.max(now + 1));
    }

    fn retired(&self) -> bool {
        let unused = matches!(&self.input.tasks, Observation::Known(t) if t.is_empty());
        unused && self.st.incident.is_none() && self.st.posts.values().all(Post::delivered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleet_api::harness::Profiles;
    use fleet_api::plan::{EffectOutcome, Receipt};
    use fleet_api::signal::LoginFailed;
    use serde_json::json;

    fn object(status: &LoginStatus) -> Object {
        serde_json::from_value(json!({
            "apiVersion": "fleet/v1alpha1",
            "kind": "Login",
            "metadata": {
                "name": "claude.local", "uid": "u1", "generation": 1,
                "resourceVersion": 1
            },
            "spec": {"harness": "claude", "host": "local"},
            "status": status,
        }))
        .unwrap()
    }

    fn input<'a>(obj: &'a Object, now: Millis) -> LoginInput<'a> {
        LoginInput {
            object: obj,
            plug: Profiles::bundled().get("claude").login,
            tasks: Observation::Known(Vec::new()),
            destination: Some(Destination {
                account: "slack".into(),
                route: "eng".into(),
                channel: ConversationRef {
                    platform: "slack".into(),
                    chat: "C1".into(),
                    thread: None,
                },
            }),
            observations: LoginObservations::default(),
            now,
        }
    }

    fn exited(code: i32, stdout: &str) -> Observation<Ran> {
        Observation::Known(Ran::Exited {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    fn run(input: &LoginInput<'_>) -> (LoginStatus, Plan) {
        let plan = LoginController.reconcile(input).unwrap();
        let status = plan.status.clone().map_or_else(
            || decode(input.object).unwrap().1,
            |s| serde_json::from_value(s).unwrap(),
        );
        (status, plan)
    }

    fn deliver(st: &mut LoginStatus, plan: &Plan, message: &str, at: Millis) {
        for effect in &plan.effects {
            st.posts.get_mut(&effect.key).unwrap().receipt = Some(Receipt {
                action: "post".into(),
                at,
                outcome: Observation::Known(EffectOutcome::Opened {
                    conversation: ConversationRef {
                        platform: "slack".into(),
                        chat: "C1".into(),
                        thread: Some(message.into()),
                    },
                    message: message.into(),
                    at,
                }),
            });
        }
    }

    fn failed_task(name: &str, at: Millis) -> TaskUse {
        TaskUse {
            name: name.into(),
            failed: Some(LoginFailed {
                error: "authentication_failed".into(),
                at,
            }),
        }
    }

    #[test]
    fn a_fresh_login_asks_for_its_check_first() {
        let obj = object(&LoginStatus::default());
        assert_eq!(
            LoginController.asks(&input(&obj, 10)).unwrap(),
            vec![Ask::Check]
        );
    }

    #[test]
    fn several_turn_failures_open_one_incident_and_post_one_alert() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.observations.check = Some(exited(0, r#"{"loggedIn":true}"#));
        i.tasks = Observation::Known(vec![
            failed_task("a", 900),
            failed_task("b", 950),
            TaskUse {
                name: "c".into(),
                failed: None,
            },
        ]);
        let (st, plan) = run(&i);
        let incident = st.incident.clone().unwrap();
        assert_eq!(incident.id, 1);
        assert_eq!(incident.tasks, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(plan.effects.len(), 1);
        let Action::Open { text, .. } = &plan.effects[0].action else {
            panic!("an opened thread")
        };
        assert!(text.contains("authentication_failed") && text.contains("Task a"));
        let obj = object(&st);
        let mut again = input(&obj, 2_000);
        again.tasks = Observation::Known(vec![failed_task("a", 900), failed_task("d", 1_900)]);
        let (st, plan) = run(&again);
        assert!(plan.effects.is_empty(), "the alert waits for its receipt");
        assert_eq!(st.incident.unwrap().tasks, vec!["a", "b", "d"]);
    }

    #[test]
    fn only_a_request_that_works_closes_and_the_recovery_replies_in_the_alert_thread() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.observations.check = Some(exited(1, r#"{"loggedIn":false}"#));
        let (mut st, plan) = run(&i);
        assert_eq!(st.incident.as_ref().unwrap().reason, Reason::LoggedOut);
        deliver(&mut st, &plan, "1700.1", 1_001);

        let obj = object(&st);
        let mut i = input(&obj, 1_000 + CHECK_EVERY_MS);
        assert_eq!(LoginController.asks(&i).unwrap(), vec![Ask::Check]);
        i.observations.check = Some(exited(0, r#"{"loggedIn":true}"#));
        assert_eq!(LoginController.asks(&i).unwrap(), vec![Ask::Probe]);
        i.observations.probe = Some(exited(1, "{}"));
        let (st, plan) = run(&i);
        assert!(st.incident.is_some(), "a failed request never closes");
        assert!(plan.effects.is_empty());

        let obj = object(&st);
        let mut i = input(&obj, 1_000 + CHECK_EVERY_MS + PROBE_EVERY_MS);
        i.observations.check = Some(exited(0, r#"{"loggedIn":true}"#));
        i.observations.probe = Some(exited(0, "{}"));
        let (st, plan) = run(&i);
        assert!(st.incident.is_none());
        assert_eq!(st.closed.as_ref().unwrap().id, 1);
        let Action::Post {
            conversation, text, ..
        } = &plan.effects[0].action
        else {
            panic!("a post")
        };
        assert_eq!(conversation.thread.as_deref(), Some("1700.1"));
        assert!(text.contains("works again"));
    }

    #[test]
    fn a_rate_limited_probe_never_opens_an_incident() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.observations.check = Some(exited(0, r#"{"loggedIn":true}"#));
        i.observations.probe = Some(exited(1, "{}"));
        let (st, plan) = run(&i);
        assert!(st.incident.is_none() && plan.effects.is_empty());
    }

    #[test]
    fn output_that_is_not_json_is_blind_and_tells_people_once() {
        let mut st = LoginStatus::default();
        let mut posts = 0;
        for n in 0..5u64 {
            let obj = object(&st);
            let mut i = input(&obj, 1_000 + n * CHECK_EVERY_MS);
            i.observations.check = Some(exited(1, "Updating claude…"));
            let (next, plan) = run(&i);
            assert!(next.incident.is_none(), "a blind check opens nothing");
            posts += plan.effects.len();
            st = next;
            let effects = plan.effects.clone();
            deliver(
                &mut st,
                &Plan {
                    effects,
                    ..Plan::default()
                },
                "m",
                1,
            );
        }
        assert_eq!(posts, 1);
        let obj = object(&st);
        let mut i = input(&obj, 1_000 + 5 * CHECK_EVERY_MS);
        i.observations.check = Some(exited(0, r#"{"loggedIn":true}"#));
        let (st, plan) = run(&i);
        assert!(st.blind.is_none());
        let Action::Open { text, .. } = &plan.effects[0].action else {
            panic!("an opened thread")
        };
        assert!(text.contains("reads its answer again"));
    }

    #[test]
    fn a_login_near_its_end_warns_once_per_end_time() {
        let now = 1_000;
        let ends = now + 3 * DAY_MS;
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, now);
        assert_eq!(ends, 259_201_000);
        let answer = r#"{"loggedIn":true,"loginExpiresAt":"1970-01-04T00:00:01Z"}"#;
        i.observations.check = Some(exited(0, answer));
        let (mut st, plan) = run(&i);
        assert_eq!(plan.effects.len(), 1);
        deliver(&mut st, &plan, "w", now);
        let obj = object(&st);
        let mut i = input(&obj, now + CHECK_EVERY_MS);
        i.observations.check = Some(exited(0, answer));
        let (_, plan) = run(&i);
        assert!(plan.effects.is_empty());
    }

    #[test]
    fn a_login_past_its_end_opens_an_incident() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 10 * DAY_MS);
        let answer = r#"{"loggedIn":true,"loginExpiresAt":"1970-01-02T00:00:00.000Z"}"#;
        i.observations.check = Some(exited(0, answer));
        let (st, _) = run(&i);
        assert_eq!(st.incident.unwrap().reason, Reason::Expired { at: DAY_MS });
    }

    #[test]
    fn a_probe_is_scheduled_only_when_it_can_run_and_an_unknown_one_waits() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.destination = None;
        i.observations.check = Some(exited(1, r#"{"loggedIn":false}"#));
        let (mut st, _) = run(&i);
        assert!(st.incident.is_some());
        assert_eq!(
            st.not_before,
            Some(1_000 + CHECK_EVERY_MS),
            "a logged-out login waits for its next check, not a probe"
        );

        st.checked = Some(Checked {
            at: 2_000,
            answer: Answer::LoggedIn,
            ends_at: None,
            why: None,
        });
        let obj = object(&st);
        let mut i = input(&obj, 2_000);
        i.observations.probe = Some(Observation::unknown("the runtime did not answer"));
        let (st, _) = run(&i);
        assert_eq!(st.not_before, Some(2_000 + UNKNOWN_RETRY_MS));
    }

    #[test]
    fn pruning_keeps_the_alert_a_recovery_replies_to() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.observations.check = Some(exited(1, r#"{"loggedIn":false}"#));
        let (mut st, plan) = run(&i);
        deliver(&mut st, &plan, "alert", 1_001);
        let alert = plan.effects[0].key.clone();
        for n in 0..(POSTS_KEPT as u64 + 4) {
            let mut post = st.posts[&alert].clone();
            post.queued_at = 2_000 + n;
            st.posts.insert(format!("{alert}-old/{n}"), post);
        }
        let obj = object(&st);
        let (st, _) = run(&input(&obj, 3_000));
        assert!(st.posts.len() <= POSTS_KEPT);
        assert!(
            st.posts.contains_key(&alert),
            "the open incident's alert is kept"
        );
    }

    #[test]
    fn a_post_not_delivered_yet_is_not_reported_as_posted() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.observations.check = Some(exited(1, r#"{"loggedIn":false}"#));
        let (mut st, plan) = run(&i);
        st.posts.get_mut(&plan.effects[0].key).unwrap().receipt = Some(Receipt {
            action: "post".into(),
            at: 1_001,
            outcome: Observation::Known(EffectOutcome::Failed {
                why: "channel_not_found".into(),
            }),
        });
        let obj = object(&st);
        let (st, _) = run(&input(&obj, 1_002));
        let notified = fleet_api::condition::condition(&st.conditions, NOTIFIED).unwrap();
        assert_eq!(notified.status, ConditionStatus::Unknown);
        assert_eq!(notified.reason, "Posting");
    }

    #[test]
    fn a_failed_post_is_retried_after_a_wait() {
        let obj = object(&LoginStatus::default());
        let mut i = input(&obj, 1_000);
        i.observations.check = Some(exited(1, r#"{"loggedIn":false}"#));
        let (mut st, plan) = run(&i);
        let key = plan.effects[0].key.clone();
        st.posts.get_mut(&key).unwrap().receipt = Some(Receipt {
            action: "post".into(),
            at: 1_001,
            outcome: Observation::Known(EffectOutcome::Failed {
                why: "channel_not_found".into(),
            }),
        });
        let obj = object(&st);
        let (_, plan) = run(&input(&obj, 1_002));
        assert!(plan.effects.is_empty());
        let (st, plan) = run(&input(&obj, 1_001 + login::POST_RETRY_MS));
        assert_eq!(plan.effects.len(), 1);
        assert_eq!(st.posts[&key].attempts, 2);
    }

    #[test]
    fn a_failure_soon_after_recovery_reopens_the_same_incident_without_a_new_alert() {
        let mut st = LoginStatus {
            closed: Some(Closed {
                id: 4,
                at: 1_000,
                tasks: vec!["a".into()],
            }),
            proven_at: Some(1_000),
            incidents: 4,
            ..LoginStatus::default()
        };
        st.checked = Some(Checked {
            at: 2_000,
            answer: Answer::LoggedIn,
            ends_at: None,
            why: None,
        });
        let alert = format!(
            "{}/alert/4",
            effect_key(login::KIND, "claude.local", "u1", "post", None)
        );
        st.posts.insert(
            alert,
            Post {
                text: "t".into(),
                reply_to: None,
                intent: None,
                receipt: None,
                attempts: 1,
                message: Some("m".into()),
                thread: None,
                queued_at: 500,
            },
        );
        let obj = object(&st);
        let mut i = input(&obj, 2_000);
        i.tasks = Observation::Known(vec![failed_task("a", 1_500)]);
        let (st, plan) = run(&i);
        assert_eq!(st.incident.unwrap().id, 4);
        assert!(plan.effects.is_empty());
    }

    #[test]
    fn a_login_no_task_uses_is_retired_once_quiet() {
        let obj = object(&LoginStatus::default());
        let plan = LoginController.reconcile(&input(&obj, 5)).unwrap();
        assert!(plan.delete);
    }
}
