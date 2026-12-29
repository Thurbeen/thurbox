use fleet_api::grant;
use fleet_api::task;
use fleet_api::{LeaseToken, Millis, Object, Observation, StoreError};
use fleet_controllers::{GrantController, GrantInput, stopped_waiting};

use crate::grant_verbs::{Teller, tell};
use crate::{Manager, RunReport, Step, telemetry};

const HANGS_AFTER_MS: Millis = 500;

impl Manager<'_> {
    pub(crate) fn sweep_grants(
        &self,
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<bool, StoreError> {
        let grants = match self.store.list(grant::KIND) {
            Observation::Known(grants) => grants,
            Observation::Unknown { why } => {
                report.unknowns.push(format!("list Grant: {why}"));
                return Ok(false);
            }
        };
        let mut busy = false;
        let mut broker_hangs = false;
        for obj in grants.iter().filter(|g| GrantController::due(g)) {
            let task = self.task_of_grant(obj);
            let now = self.clock.now();
            let in_use = grant::is_in_use(obj, &task, now);
            if in_use && self.broker.is_some() {
                *lease = self.store.renew_lease(lease, ttl)?;
            }
            let readiness = self.readiness_of(obj, in_use && !broker_hangs);
            broker_hangs |= matches!(readiness, Observation::Unknown { .. })
                && self.clock.now().saturating_sub(now) >= HANGS_AFTER_MS;
            let input = GrantInput {
                object: obj,
                task,
                readiness,
                now,
            };
            let status = match GrantController.reconcile(&input) {
                Ok(None) => continue,
                Ok(Some(status)) => status,
                Err(e) => {
                    report.errors.push(format!("{}: {e}", obj.key()));
                    continue;
                }
            };
            *lease = self.store.renew_lease(lease, ttl)?;
            if let Some(since) = stopped_waiting(&obj.status, &status)
                && let Err(e) = self.tell_that_it_can_be_used(obj, since, lease)
            {
                report.errors.push(format!("{}: {e}", obj.key()));
                continue;
            }
            let step = telemetry::reconcile(
                "GrantController",
                obj,
                || self.clock.now(),
                || self.write_grant_status(obj, status.clone(), lease),
            );
            busy |= self.tally(step, &obj.key(), report)?;
        }
        Ok(busy)
    }

    fn tell_that_it_can_be_used(
        &self,
        grant: &Object,
        waited_since: Millis,
        lease: &LeaseToken,
    ) -> Result<(), StoreError> {
        let name = &grant.metadata.name;
        let text = format!(
            "Grant {name} can be used now: run a command with `fleet grant use {name} -- COMMAND`."
        );
        let what = format!("ready-{waited_since}");
        tell(
            self.store,
            self.clock,
            grant,
            &what,
            Teller::Controller(lease),
            text,
        )
    }

    fn task_of_grant(&self, obj: &Object) -> Observation<Option<Object>> {
        match obj.spec["task"]["name"].as_str() {
            Some(name) => self.store.get(task::KIND, name),
            None => Observation::Unknown {
                why: "the Grant names no Task".into(),
            },
        }
    }

    fn readiness_of(&self, obj: &Object, in_use: bool) -> Observation<grant::Readiness> {
        match self.broker {
            Some(broker) if in_use => broker.readiness(obj),
            _ => Observation::Unknown {
                why: "no broker was asked".into(),
            },
        }
    }

    fn write_grant_status(
        &self,
        obj: &Object,
        status: serde_json::Value,
        lease: &LeaseToken,
    ) -> Result<Step, StoreError> {
        let mut step = Step::default();
        match self.store.update_status(
            grant::KIND,
            &obj.metadata.name,
            status,
            obj.metadata.resource_version,
            GrantController::MANAGER,
            Some(lease),
        ) {
            Ok(_) => step.wrote += 1,
            Err(StoreError::Conflict { .. } | StoreError::NotFound(_)) => step.conflict = true,
            Err(e) => return Err(e),
        }
        Ok(step)
    }
}
