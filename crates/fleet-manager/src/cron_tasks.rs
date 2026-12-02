use fleet_api::cron_task::{self, CronTaskStatus};
use fleet_api::plan::{Action, CREATE_ACTION, EffectOutcome, Receipt};
use fleet_api::task;
use fleet_api::{LeaseToken, Millis, Object, Observation, StoreError};
use fleet_controllers::{CronTaskController, CronTaskInput};

use crate::owned_tasks::{Owner, retire_outcome};
use crate::{Manager, RunReport, Step, telemetry};

const OWNER: Owner<'static> = Owner {
    kind: cron_task::KIND,
    uid_label: cron_task::UID_LABEL,
    manager: CronTaskController::MANAGER,
};

impl Manager<'_> {
    pub(crate) fn sweep_cron_tasks(
        &self,
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<bool, StoreError> {
        let cron_tasks = match self.store.list(cron_task::KIND) {
            Observation::Known(c) => c,
            Observation::Unknown { why } => {
                report.unknowns.push(format!("list CronTask: {why}"));
                return Ok(false);
            }
        };
        if cron_tasks.is_empty() {
            return Ok(false);
        }
        let tasks = match self.store.list(task::KIND) {
            Observation::Known(t) => t,
            Observation::Unknown { why } => {
                report.unknowns.push(format!("list Task: {why}"));
                return Ok(false);
            }
        };
        let now = self.clock.now();
        let due: Vec<&Object> = cron_tasks
            .iter()
            .filter(|c| CronTaskController::due(c, &owned(c, &tasks), now))
            .collect();
        let mut busy = false;
        for obj in due {
            *lease = self.store.renew_lease(lease, ttl)?;
            let step = telemetry::reconcile(
                "CronTaskController",
                obj,
                || self.clock.now(),
                || self.reconcile_cron_task(obj, &tasks, lease, ttl, report),
            );
            busy |= self.tally(step, &obj.key(), report)?;
        }
        Ok(busy)
    }

    fn reconcile_cron_task(
        &self,
        obj: &Object,
        tasks: &[Object],
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<Step, StoreError> {
        let input = CronTaskInput {
            object: obj,
            tasks: owned(obj, tasks),
            now: self.clock.now(),
        };
        let plan = CronTaskController.reconcile(&input)?;
        let by = CronTaskController::MANAGER;
        let mut step = Step::default();
        let mut current = obj.clone();
        if let Some(status) = plan.status {
            match self.store.update_status(
                cron_task::KIND,
                &obj.metadata.name,
                status,
                obj.metadata.resource_version,
                by.clone(),
                Some(&*lease),
            ) {
                Ok(o) => {
                    current = o;
                    step.wrote += 1;
                }
                Err(StoreError::Conflict { .. }) => {
                    step.conflict = true;
                    return Ok(step);
                }
                Err(e) => return Err(e),
            }
        }
        for effect in &plan.effects {
            *lease = self.store.renew_lease(lease, ttl)?;
            let Action::RetireScheduled { name, uid, running } = &effect.action else {
                continue;
            };
            let outcome = telemetry::effect(obj, effect, || {
                retire_outcome(
                    name,
                    self.store.retire_scheduled_task(
                        name,
                        uid,
                        &obj.metadata.uid,
                        *running,
                        CronTaskController::MANAGER,
                        lease,
                    ),
                )
            });
            if let Observation::Unknown { why } = &outcome {
                report
                    .unknowns
                    .push(format!("{} {}: {why}", obj.key(), effect.action.name()));
            }
            step.effects += 1;
            current = self.write_cron_task_receipt(
                &current,
                &effect.key,
                effect.action.name(),
                outcome,
                lease,
            )?;
            step.wrote += 1;
        }
        for create in &plan.creates {
            *lease = self.store.renew_lease(lease, ttl)?;
            let outcome = telemetry::effect_named(obj, CREATE_ACTION, || {
                self.create_owned_task(&create.object, &OWNER, &obj.metadata.uid, lease)
            });
            if let Observation::Unknown { why } = &outcome {
                report
                    .unknowns
                    .push(format!("{} {CREATE_ACTION}: {why}", obj.key()));
            }
            step.effects += 1;
            current =
                self.write_cron_task_receipt(&current, &create.key, CREATE_ACTION, outcome, lease)?;
            step.wrote += 1;
        }
        Ok(step)
    }

    fn write_cron_task_receipt(
        &self,
        current: &Object,
        key: &str,
        action: &str,
        outcome: Observation<EffectOutcome>,
        lease: &LeaseToken,
    ) -> Result<Object, StoreError> {
        let receipt = Receipt {
            action: action.to_string(),
            at: self.clock.now(),
            outcome,
        };
        let write = format!("receipt for {key}");
        self.update_owner_status(current, &OWNER, lease, &write, |st: &mut CronTaskStatus| {
            let record = st
                .effects
                .get_mut(key)
                .ok_or_else(|| format!("no effect record holds the intent {key}"))?;
            record.receipt = Some(receipt.clone());
            Ok(())
        })
    }
}

fn owned<'a>(parent: &Object, tasks: &'a [Object]) -> Vec<&'a Object> {
    tasks
        .iter()
        .filter(|t| t.metadata.labels.get(cron_task::UID_LABEL) == Some(&parent.metadata.uid))
        .collect()
}
