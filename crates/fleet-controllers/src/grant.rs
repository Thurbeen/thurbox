use fleet_api::condition::{ConditionStatus, condition, set_condition};
use fleet_api::grant::{self, Answer, GrantSpec, GrantStatus, Phase, READY, Readiness};
use fleet_api::validate::typed;
use fleet_api::{FieldManager, Millis, Object, Observation, StoreError};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct GrantInput<'a> {
    pub object: &'a Object,
    pub task: Observation<Option<Object>>,
    pub readiness: Observation<Readiness>,
    pub now: Millis,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GrantController;

impl GrantController {
    pub const MANAGER: FieldManager = FieldManager::GrantController;

    pub fn due(obj: &Object) -> bool {
        !obj.is_deleting() && grant::status_of(obj).map_or(true, |st| !st.is_final())
    }

    pub fn reconcile(&self, input: &GrantInput<'_>) -> Result<Option<Value>, StoreError> {
        let obj = input.object;
        let spec: GrantSpec = typed(grant::KIND, &obj.spec)?;
        let before = grant::status_of(obj)?;
        let mut st = before.clone();
        st.observed_generation = obj.metadata.generation;
        step(&mut st, &spec, input);
        if st == before && !obj.status.is_null() {
            return Ok(None);
        }
        serde_json::to_value(st)
            .map(Some)
            .map_err(|e| StoreError::Invalid(format!("Grant status: {e}")))
    }
}

fn step(st: &mut GrantStatus, spec: &GrantSpec, input: &GrantInput<'_>) {
    let answer = spec.decision.as_ref().map(|d| d.answer);
    if answer == Some(Answer::Refused) {
        st.phase = Phase::Refused;
    } else if let Some(by) = spec.ended_by(&input.task, input.now) {
        st.phase = Phase::Ended;
        st.ended_by = Some(by);
        st.ended_at = Some(input.now);
        st.conditions.clear();
    } else if answer == Some(Answer::Allowed) {
        st.phase = Phase::Allowed;
        if waits_with_no_news(st, &input.readiness) {
            return;
        }
        let (status, reason, message) = condition_of(&input.readiness);
        set_condition(
            &mut st.conditions,
            READY,
            status,
            reason,
            message,
            input.object.metadata.generation,
            input.now,
        );
    }
}

fn waits_with_no_news(st: &GrantStatus, seen: &Observation<Readiness>) -> bool {
    matches!(seen, Observation::Unknown { .. })
        && condition(&st.conditions, READY).is_some_and(|c| c.status == ConditionStatus::False)
}

pub fn stopped_waiting(before: &Value, after: &Value) -> Option<Millis> {
    let ready = |status: &Value| {
        let status: GrantStatus = serde_json::from_value(status.clone()).ok()?;
        condition(&status.conditions, READY).cloned()
    };
    let waited = ready(before).filter(|c| c.status == ConditionStatus::False)?;
    ready(after)
        .filter(|c| c.status == ConditionStatus::True)
        .map(|_| waited.last_transition_time)
}

fn condition_of(seen: &Observation<Readiness>) -> (ConditionStatus, &'static str, String) {
    let waits = |reason, message: &str| (ConditionStatus::False, reason, message.to_string());
    match seen {
        Observation::Known(Readiness::Ready) => (ConditionStatus::True, "Ready", String::new()),
        Observation::Known(Readiness::SourceLocked(source)) => waits(
            "SourceLocked",
            &format!(
                "Unlock it with `fleet secret unlock {source}`. Nothing has to be allowed again."
            ),
        ),
        Observation::Known(Readiness::SetupNeeded(why)) => waits("SetupNeeded", why),
        Observation::Known(Readiness::CannotBeUsed(why)) => waits(grant::CANNOT_BE_USED, why),
        Observation::Known(Readiness::SignInNeeded) => waits(
            "SignInNeeded",
            "Sign in to the place that holds the secret. Nothing has to be allowed again.",
        ),
        Observation::Known(Readiness::BrokerDown) => waits(
            "BrokerDown",
            "The broker does not run. `fleet up` starts it.",
        ),
        Observation::Unknown { .. } => (
            ConditionStatus::Unknown,
            "NotReported",
            "Nothing reports whether the secret can be used.".into(),
        ),
    }
}
