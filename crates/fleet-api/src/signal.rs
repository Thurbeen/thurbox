use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::harness::Payload;
use crate::meta::Millis;
use crate::observation::Observation;
use crate::runtime::Activity;
use crate::secret_text::{SecretText, refuse_new};
use crate::session::SessionRef;
use crate::store::StoreError;

pub const SIGNAL_FILE_ENV: &str = "FLEET_SIGNAL_FILE";

pub const TASK_ENV: &str = "FLEET_TASK";

pub const TASK_UID_ENV: &str = "FLEET_TASK_UID";

pub fn acts_for_a_task() -> (String, String) {
    (TASK_ENV.into(), "fleet".into())
}

pub const MAX_LINE: usize = 4096;

pub const MAX_DOING_CHARS: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Working,
    Blocked,
    Idle,
    Prompt,
    Started,
}

impl State {
    pub fn parse(word: &str) -> Option<State> {
        match word {
            "working" => Some(State::Working),
            "blocked" => Some(State::Blocked),
            "idle" => Some(State::Idle),
            "prompt" => Some(State::Prompt),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signal {
    pub at: Millis,
    pub state: State,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

impl Signal {
    pub fn from_hook(at: Millis, state: State, payload: Option<&serde_json::Value>) -> Signal {
        Signal::from_hook_with(at, state, payload, &Payload::default())
    }

    pub fn from_hook_with(
        at: Millis,
        state: State,
        payload: Option<&serde_json::Value>,
        fields: &Payload,
    ) -> Signal {
        let mut prompts = Vec::new();
        let mut report = |text: &str| {
            prompts.push(prompt_digest(text));
            let Some(tag) = fields.paste.as_deref() else {
                return;
            };
            if let Some(inside) = inside_tag(text, tag) {
                prompts.push(prompt_digest(inside));
            }
            if has_tag(text, tag) {
                prompts.push(loose_prompt_digest(text, tag));
            }
        };
        if let Some(p) = payload {
            for name in &fields.prompt {
                match &p[name] {
                    serde_json::Value::String(text) => report(text),
                    // Codex's `input-messages` are strings; Kimi's prompt is a list of `{"text": ...}` parts.
                    serde_json::Value::Array(list) => {
                        list.iter()
                            .filter_map(|m| m.as_str().or_else(|| m["text"].as_str()))
                            .for_each(&mut report);
                    }
                    _ => {}
                }
            }
        }
        let conversation = fields
            .conversation
            .iter()
            .find_map(|n| payload.and_then(|p| p[n].as_str()).map(str::to_string));
        let listed = |name: &str| {
            payload
                .and_then(|p| p[name].as_array())
                .into_iter()
                .flatten()
        };
        let works_on = listed("background_tasks").any(|task| !only_watches_an_artifact(task))
            || listed("session_crons").next().is_some();
        let state = if state == State::Idle && works_on {
            State::Working
        } else if state == State::Blocked
            && payload.and_then(|p| p["notification_type"].as_str()) == Some("idle_prompt")
        {
            // Claude Code notifies after 60 s of input idle, which needs no one.
            State::Idle
        } else {
            state
        };
        Signal {
            at,
            state,
            prompts,
            conversation: conversation.filter(|c| is_conversation_id(c)),
            seq: None,
            inbox: None,
            login: None,
        }
    }

    pub fn with_login_failure(
        mut self,
        plug: &crate::harness::LoginPlug,
        payload: Option<&serde_json::Value>,
    ) -> Signal {
        if self.state == State::Blocked {
            self.login = plug.failure_of(payload);
        }
        self
    }
}

// Claude Code arms one such task per Artifact it publishes, and only this description tells it from a Monitor.
const CLAUDE_ARTIFACT_WATCH: &str = "live updates for artifact ";

fn only_watches_an_artifact(background_task: &serde_json::Value) -> bool {
    background_task["type"] == "monitor"
        && background_task["command"].is_null()
        && background_task["description"]
            .as_str()
            .is_some_and(|d| d.starts_with(CLAUDE_ARTIFACT_WATCH))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginFailed {
    pub error: String,
    pub at: Millis,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Doing {
    pub text: String,
    pub at: Millis,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoingLine {
    pub doing: String,
    pub seq: u64,
}

pub fn doing_text(said: &str) -> Result<String, StoreError> {
    let text = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let refused = |why: &str| Err(StoreError::Invalid(format!("the line {why}")));
    if text.is_empty() {
        return refused("is empty");
    }
    if text.chars().any(|c| c.is_control() || reorders_text(c)) {
        return refused("holds a control character");
    }
    if text.chars().count() > MAX_DOING_CHARS {
        return refused(&format!(
            "is too long: use at most {MAX_DOING_CHARS} characters"
        ));
    }
    let checked = serde_json::Value::String(text.clone());
    refuse_new(SecretText::Refuse, "the line", &checked, None)?;
    Ok(text)
}

fn reorders_text(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub fn is_conversation_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.starts_with('-') && !id.contains('\0')
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reported {
    pub state: Option<State>,
    pub prompts: BTreeMap<String, Millis>,
    pub prompt_seqs: BTreeMap<String, u64>,
    pub conversation: Option<String>,
    pub inbox: Option<String>,
    pub login: Option<LoginFailed>,
    pub doing: Option<DoingLine>,
}

impl Reported {
    pub fn fold(text: &str) -> Reported {
        let mut r = Reported::default();
        r.fold_more(text);
        r
    }

    pub fn fold_more(&mut self, text: &str) {
        let r = self;
        for line in text.lines() {
            let Ok(s) = serde_json::from_str::<Signal>(line) else {
                if let Ok(said) = serde_json::from_str::<DoingLine>(line) {
                    r.doing = Some(said);
                }
                continue;
            };
            r.state = Some(s.state);
            r.login = s.login.map(|error| LoginFailed { error, at: s.at });
            for digest in s.prompts {
                if let Some(seq) = s.seq {
                    let latest = r.prompt_seqs.entry(digest.clone()).or_default();
                    *latest = (*latest).max(seq);
                }
                let at = r.prompts.entry(digest).or_default();
                *at = (*at).max(s.at);
            }
            if let Some(id) = s.conversation.filter(|id| is_conversation_id(id)) {
                r.conversation = Some(id);
            }
            if s.state == State::Started || s.inbox.is_some() {
                r.inbox = s.inbox;
            }
        }
    }

    pub fn fold_restarted(before: &str, after: &str) -> Reported {
        let mut r = Reported::fold(&format!("{before}\n{after}"));
        let since = Reported::fold(after);
        r.state = Some(since.state.unwrap_or(State::Started));
        r.inbox = since.inbox;
        r.login = since.login;
        r
    }

    pub fn activity(&self) -> Option<Activity> {
        match self.state? {
            State::Idle => Some(Activity::Idle),
            State::Working | State::Blocked | State::Prompt => Some(Activity::Active),
            State::Started => None,
        }
    }

    pub fn stopped_by_login(&self) -> Option<&LoginFailed> {
        self.login
            .as_ref()
            .filter(|_| self.state == Some(State::Blocked))
    }

    pub fn reported(&self) -> bool {
        self.state.is_some_and(|s| s != State::Started)
    }

    pub fn prompted(&self, text: &str) -> bool {
        self.prompts.contains_key(&prompt_digest(text))
    }

    pub fn prompted_since(&self, digest: &str, since: Millis) -> bool {
        self.prompts.get(digest).is_some_and(|at| *at >= since)
    }
}

// A terminal may change a prompt's line endings and surrounding whitespace.
pub fn prompt_digest(text: &str) -> String {
    let normal = typed_text(text).replace("\r\n", "\n").replace('\r', "\n");
    fnv(0xcbf2_9ce4_8422_2325, normal.trim().bytes())
}

pub fn typed_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

pub fn types_nothing(text: &str) -> bool {
    typed_text(text).trim().is_empty()
}

// Claude Code 2.1.327 wraps only the tail of a long paste and may change blank lines at the split.
pub fn loose_prompt_digest(text: &str, tag: &str) -> String {
    let text = typed_text(text);
    let mut kept = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some((at, len)) = next_tag(rest, tag) {
        kept.push_str(&rest[..at]);
        rest = &rest[at + len..];
    }
    kept.push_str(rest);
    fnv(
        0x6c6f_6f73_6570_726f,
        kept.bytes().filter(|b| !b.is_ascii_whitespace()),
    )
}

fn fnv(basis: u64, bytes: impl Iterator<Item = u8>) -> String {
    let mut hash = basis;
    for b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn has_tag(text: &str, tag: &str) -> bool {
    next_tag(text, tag).is_some()
}

fn next_tag(text: &str, tag: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(lt) = text[from..].find('<').map(|i| from + i) {
        let after = &text[lt + 1..];
        let name = after.strip_prefix('/').unwrap_or(after);
        if let Some(r) = name.strip_prefix(tag).filter(|r| r.starts_with([' ', '>']))
            && let Some(gt) = r.find('>')
        {
            let end = text.len() - r.len() + gt + 1;
            return Some((lt, end - lt));
        }
        from = lt + 1;
    }
    None
}

fn inside_tag<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let named = |t: &'a str| t.strip_prefix(tag).filter(|r| r.starts_with([' ', '>']));
    let open = named(text.trim().strip_prefix('<')?)?;
    let body = &open[open.find('>')? + 1..];
    let close = body.rfind("</")?;
    let end = named(&body[close + 2..])?;
    (end.find('>')? == end.len() - 1).then(|| &body[..close])
}

pub trait Signals {
    fn file(&self, host: &str, key: &str) -> Option<String>;
    fn read(&self, session: &SessionRef) -> Observation<Reported>;
    fn written(&self, _session: &SessionRef) -> Option<u64> {
        None
    }
    fn remove(&self, _session: &SessionRef) -> Result<(), String> {
        Ok(())
    }
    fn outbox(
        &self,
        _session: &SessionRef,
        _from: u64,
    ) -> Observation<Option<crate::event::OutboxRead>> {
        Observation::unknown("this signal port reads no outbox")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_prompt_digest_reads_a_text_as_a_runtime_types_it() {
        let sent = "a\x1b[31m\tb\r\x07\nc\u{9b}\rd";
        let typed = "a[31m\tb\r\nc\rd";
        assert_eq!(typed_text(sent), typed);
        assert_eq!(prompt_digest(sent), prompt_digest(typed));
        assert_eq!(
            loose_prompt_digest(sent, "paste"),
            loose_prompt_digest(typed, "paste")
        );
        assert_ne!(prompt_digest("a\tb"), prompt_digest("ab"));
    }

    #[test]
    fn a_prompt_digest_reads_each_line_ending_as_one_line_break() {
        assert_eq!(prompt_digest("10%\r20%"), prompt_digest("10%\n20%"));
        assert_eq!(prompt_digest("a\r\nb"), prompt_digest("a\nb"));
        assert_ne!(prompt_digest("a\r\rb"), prompt_digest("a\nb"));
    }

    #[test]
    fn a_reported_conversation_that_is_a_flag_leaves_the_last_one() {
        let line = |id: &str| {
            format!(
                "{}\n",
                json!({"at": 1, "state": "idle", "conversation": id})
            )
        };
        let reported = Reported::fold(&(line("session-1") + &line("--last")));
        assert_eq!(reported.conversation.as_deref(), Some("session-1"));
    }

    #[test]
    fn a_restart_drops_the_inbox_the_previous_process_reported() {
        let before = format!(
            "{}\n",
            json!({"at": 1, "state": "idle", "inbox": "/old.sock"})
        );
        assert_eq!(Reported::fold(&before).inbox.as_deref(), Some("/old.sock"));
        assert_eq!(Reported::fold_restarted(&before, "").inbox, None);
        let marked = format!("{before}{}\n", json!({"at": 2, "state": "started"}));
        assert_eq!(Reported::fold(&marked).inbox, None);
        let after = format!(
            "{}\n",
            json!({"at": 3, "state": "idle", "inbox": "/new.sock"})
        );
        assert_eq!(
            Reported::fold_restarted(&before, &after).inbox.as_deref(),
            Some("/new.sock")
        );
    }

    #[test]
    fn a_restart_hides_the_states_reported_before_it() {
        let before = format!(
            "{}\n",
            json!({"at": 900, "state": "idle", "conversation": "c1"})
        );
        let r = Reported::fold_restarted(&before, "");
        assert_eq!(r.state, Some(State::Started));
        assert!(!r.reported());
        assert_eq!(r.conversation.as_deref(), Some("c1"));
        let after = format!("{}\n", json!({"at": 1, "state": "working"}));
        let r = Reported::fold_restarted(&before, &after);
        assert_eq!(r.state, Some(State::Working));
        assert_eq!(r.conversation.as_deref(), Some("c1"));
    }

    #[test]
    fn the_last_state_wins_and_every_prompt_is_kept() {
        let lines = [
            json!({"at": 1, "state": "prompt", "prompts": [prompt_digest("do it")], "conversation": "c1"}),
            json!({"at": 2, "state": "working"}),
            json!({"at": 3, "state": "idle"}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let r = Reported::fold(&format!("{text}{{\"at\": 4, \"sta"));
        assert_eq!(r.state, Some(State::Idle));
        assert_eq!(r.activity(), Some(Activity::Idle));
        assert!(r.prompted("do it\r\n"));
        assert!(!r.prompted("do something else"));
        assert_eq!(r.conversation.as_deref(), Some("c1"));
        assert_eq!(Reported::fold("").activity(), None);
    }

    #[test]
    fn a_hook_payload_names_its_prompts_and_conversation() {
        let claude = json!({"prompt": "brief", "session_id": "abc"});
        let s = Signal::from_hook(1, State::Prompt, Some(&claude));
        assert_eq!(s.prompts, vec![prompt_digest("brief")]);
        assert_eq!(s.conversation.as_deref(), Some("abc"));
        let codex = json!({"type": "agent-turn-complete", "thread-id": "t9",
                           "input-messages": ["one", "two"]});
        let s = Signal::from_hook(1, State::Idle, Some(&codex));
        assert_eq!(s.prompts.len(), 2);
        assert_eq!(s.conversation.as_deref(), Some("t9"));
        let kimi = json!({"prompt": [{"type": "text", "text": "brief"}, {"type": "image"}],
                          "session_id": "session_1"});
        let s = Signal::from_hook(1, State::Prompt, Some(&kimi));
        assert_eq!(s.prompts, vec![prompt_digest("brief")]);
        assert!(
            Signal::from_hook(1, State::Working, None)
                .prompts
                .is_empty()
        );
    }

    #[test]
    fn a_profiles_payload_fields_name_its_prompts_and_conversation() {
        let fields = Payload {
            prompt: vec!["user_message".into()],
            conversation: vec!["sessionID".into()],
            paste: None,
            command_prefix: None,
        };
        let hook = json!({"user_message": "brief", "sessionID": "o1", "session_id": "no"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&hook), &fields);
        assert_eq!(s.prompts, vec![prompt_digest("brief")]);
        assert_eq!(s.conversation.as_deref(), Some("o1"));
        let claude = json!({"prompt": "brief", "session_id": "abc"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&claude), &fields);
        assert!(s.prompts.is_empty() && s.conversation.is_none());
    }

    #[test]
    fn a_wrapped_paste_is_also_reported_as_the_text_inside_it() {
        let fields = Payload {
            paste: Some("pasted_content".into()),
            ..Payload::default()
        };
        let brief = "Find it.\n\nFix it.";
        let wrapped =
            format!("\n\n<pasted_content id=\"ab12\">\n{brief}\n</pasted_content id=\"ab12\">\n");
        let claude = json!({"prompt": wrapped, "session_id": "abc"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&claude), &fields);
        assert_eq!(
            s.prompts,
            vec![
                prompt_digest(&wrapped),
                prompt_digest(brief),
                loose_prompt_digest(brief, "pasted_content"),
            ]
        );
        let typed = json!({"prompt": "a <pasted_contents> b", "session_id": "abc"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&typed), &fields);
        assert_eq!(s.prompts, vec![prompt_digest("a <pasted_contents> b")]);
        let s = Signal::from_hook(1, State::Prompt, Some(&claude));
        assert_eq!(s.prompts, vec![prompt_digest(&wrapped)]);
    }

    #[test]
    fn a_tag_inside_the_paste_is_part_of_the_text() {
        let fields = Payload {
            paste: Some("pasted_content".into()),
            ..Payload::default()
        };
        let brief = "Why does <pasted_content id=\"x\">a</pasted_content id=\"x\"> break?";
        let wrapped =
            format!("<pasted_content id=\"ab12\">\n{brief}\n</pasted_content id=\"ab12\">");
        let claude = json!({"prompt": wrapped, "session_id": "abc"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&claude), &fields);
        assert!(s.prompts.contains(&prompt_digest(brief)), "{:?}", s.prompts);
    }

    #[test]
    fn a_brief_split_around_a_paste_is_reported_loosely() {
        let fields = Payload {
            paste: Some("pasted_content".into()),
            ..Payload::default()
        };
        let brief = "Steps:\n- **A lookup in production**\n- **A fix**";
        let split = "Steps:\n-\n\n<pasted_content id=\"df13\">\n**A lookup in production**\n- **A fix**\n</pasted_content id=\"df13\">\n";
        let claude = json!({"prompt": split, "session_id": "abc"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&claude), &fields);
        assert!(
            !s.prompts.contains(&prompt_digest(brief)),
            "{:?}",
            s.prompts
        );
        assert!(
            s.prompts
                .contains(&loose_prompt_digest(brief, "pasted_content")),
            "{:?}",
            s.prompts
        );
    }

    #[test]
    fn a_loose_digest_drops_only_the_profiles_wrappers_and_whitespace() {
        let tag = "pasted_content";
        let loose = |t: &str| loose_prompt_digest(t, tag);
        assert_eq!(loose("a b\n\tc"), loose("abc"));
        assert_eq!(
            loose("a<pasted_content id=\"1\">b</pasted_content id=\"1\">"),
            loose("ab")
        );
        assert_eq!(loose("a<pasted_content>b</pasted_content>"), loose("ab"));
        assert_ne!(loose("a<pasted_contents>b"), loose("ab"));
        assert_ne!(loose("a<other>b"), loose("ab"));
        assert_ne!(
            loose("a<pasted_content b"),
            loose("ab"),
            "an open tag never closed"
        );
        assert_ne!(loose("ab"), prompt_digest("ab"));
    }

    #[test]
    fn a_prompt_with_no_wrapper_is_not_reported_loosely() {
        let fields = Payload {
            paste: Some("pasted_content".into()),
            ..Payload::default()
        };
        let typed = json!({"prompt": "first\nline", "session_id": "abc"});
        let s = Signal::from_hook_with(1, State::Prompt, Some(&typed), &fields);
        assert_eq!(s.prompts, vec![prompt_digest("first\nline")]);
    }
}
