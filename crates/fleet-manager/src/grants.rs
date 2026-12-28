use fleet_api::grant;
use fleet_api::task;
use fleet_api::{LeaseToken, Millis, Object, Observation, StoreError};
use fleet_controllers::{GrantController, GrantInput};

use crate::{Manager, RunReport, Step, telemetry};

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
        for obj in grants.iter().filter(|g| GrantController::due(g)) {
            let task = self.task_of_grant(obj);
            let now = self.clock.now();
            let in_use = grant::is_in_use(obj, &task, now);
            if in_use && self.broker.is_some() {
                *lease = self.store.renew_lease(lease, ttl)?;
            }
            let input = GrantInput {
                object: obj,
                task,
                readiness: self.readiness_of(obj, in_use),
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
