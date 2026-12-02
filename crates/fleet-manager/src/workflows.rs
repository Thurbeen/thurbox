use fleet_api::board::FLEET;
use fleet_api::event::{ControllerSource, Publish, Source};
use fleet_api::plan::{Action, CREATE_ACTION, EffectOutcome, Receipt};
use fleet_api::task;
use fleet_api::workflow::{self, WorkflowStatus};
use fleet_api::{LeaseToken, Millis, Object, Observation, StoreError};
use fleet_controllers::{WorkflowController, WorkflowInput};

use crate::outbox::refused;
use crate::owned_tasks::{Owner, retire_outcome};
use crate::{Manager, RunReport, Step, telemetry};

const OWNER: Owner<'static> = Owner {
    kind: workflow::KIND,
    uid_label: workflow::UID_LABEL,
    manager: WorkflowController::MANAGER,
};

impl Manager<'_> {
    pub(crate) fn sweep_workflows(
        &self,
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<bool, StoreError> {
        let workflows = match self.store.list(workflow::KIND) {
            Observation::Known(w) => w,
            Observation::Unknown { why } => {
                report.unknowns.push(format!("list Workflow: {why}"));
                return Ok(false);
            }
        };
        let due: Vec<&Object> = workflows
            .iter()
            .filter(|w| WorkflowController::due(w))
            .collect();
        if due.is_empty() {
            return Ok(false);
        }
        let tasks: Vec<Object> = match self.store.list(task::KIND) {
            Observation::Known(t) => t
                .into_iter()
                .filter(|t| t.metadata.labels.contains_key(workflow::UID_LABEL))
                .collect(),
            Observation::Unknown { why } => {
                report.unknowns.push(format!("list Task: {why}"));
                return Ok(false);
            }
        };
        let mut busy = false;
        for obj in due {
            *lease = self.store.renew_lease(lease, ttl)?;
            let step = telemetry::reconcile(
                "WorkflowController",
                obj,
                || self.clock.now(),
                || self.reconcile_workflow(obj, &tasks, lease, ttl, report),
            );
            busy |= self.tally(step, &obj.key(), report)?;
        }
        Ok(busy)
    }

    fn reconcile_workflow(
        &self,
        obj: &Object,
        tasks: &[Object],
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<Step, StoreError> {
        let input = WorkflowInput {
            object: obj,
            tasks: tasks
                .iter()
                .filter(|t| t.metadata.labels.get(workflow::UID_LABEL) == Some(&obj.metadata.uid))
                .collect(),
            now: self.clock.now(),
        };
        let plan = WorkflowController.reconcile(&input)?;
        let mut step = Step::default();
        let mut current = obj.clone();
        if let Some(status) = plan.status {
            match self.store.update_status(
                workflow::KIND,
                &obj.metadata.name,
                status,
                obj.metadata.resource_version,
                WorkflowController::MANAGER,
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
                self.write_workflow_receipt(&current, &create.key, CREATE_ACTION, outcome, lease)?;
            step.wrote += 1;
        }
        for effect in &plan.effects {
            *lease = self.store.renew_lease(lease, ttl)?;
            let Action::RetireWorkflowTask { name, uid } = &effect.action else {
                continue;
            };
            let outcome = telemetry::effect(obj, effect, || {
                retire_outcome(
                    name,
                    self.store.retire_workflow_task(
                        name,
                        uid,
                        &obj.metadata.uid,
                        WorkflowController::MANAGER,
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
            current = self.write_workflow_receipt(
                &current,
                &effect.key,
                effect.action.name(),
                outcome,
                lease,
            )?;
            step.wrote += 1;
        }
        if let Some(published) = self.publish_workflow_events(&current, lease, ttl, report)? {
            current = published;
            step.wrote += 1;
        }
        if let Some(finalizer) = plan.remove_finalizer {
            self.store.remove_finalizer(
                workflow::KIND,
                &obj.metadata.name,
                &finalizer,
                current.metadata.resource_version,
                WorkflowController::MANAGER,
                lease,
            )?;
            step.wrote += 1;
        }
        Ok(step)
    }

    fn publish_workflow_events(
        &self,
        current: &Object,
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<Option<Object>, StoreError> {
        let st = workflow_status(current)?;
        if st.pending_events.is_empty() {
            return Ok(None);
        }
        *lease = self.store.renew_lease(lease, ttl)?;
        let source = Source::Controller(ControllerSource::of(&WorkflowController::MANAGER));
        let mut sent: Vec<Publish> = Vec::new();
        for publish in st.pending_events {
            match self.store.append_events(
                FLEET,
                &source,
                vec![publish.clone()],
                WorkflowController::MANAGER,
                Some(lease),
            ) {
                Ok(_) => sent.push(publish),
                Err(e) if refused(&e) => sent.push(publish),
                Err(e @ (StoreError::LeaseLost(_) | StoreError::Full(_))) => return Err(e),
                Err(e) => {
                    report
                        .unknowns
                        .push(format!("{} Board/{FLEET}: {e}", current.key()));
                    break;
                }
            }
        }
        if sent.is_empty() {
            return Ok(None);
        }
        self.update_owner_status(
            current,
            &OWNER,
            lease,
            "pending events write",
            |st: &mut WorkflowStatus| {
                st.pending_events.retain(|p| !sent.contains(p));
                Ok(())
            },
        )
        .map(Some)
    }

    fn write_workflow_receipt(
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
        self.update_owner_status(current, &OWNER, lease, &write, |st: &mut WorkflowStatus| {
            let record = st
                .effects
                .get_mut(key)
                .ok_or_else(|| format!("no effect record holds the intent {key}"))?;
            record.receipt = Some(receipt.clone());
            Ok(())
        })
    }
}

fn workflow_status(obj: &Object) -> Result<WorkflowStatus, StoreError> {
    if obj.status.is_null() {
        return Ok(WorkflowStatus::default());
    }
    serde_json::from_value(obj.status.clone())
        .map_err(|e| StoreError::Invalid(format!("{}: Workflow status: {e}", obj.key())))
}
