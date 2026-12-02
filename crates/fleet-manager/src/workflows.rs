use fleet_api::board::FLEET;
use fleet_api::event::{ControllerSource, Publish, Source};
use fleet_api::plan::{Action, CREATE_ACTION, EffectOutcome, Receipt};
use fleet_api::task;
use fleet_api::workflow::{self, WorkflowStatus};
use fleet_api::{LeaseToken, Millis, Object, Observation, StoreError};
use fleet_controllers::{WorkflowController, WorkflowInput};

use crate::outbox::refused;
use crate::{Manager, RunReport, Step, telemetry};

const STATUS_WRITE_TRIES: u32 = 16;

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
                self.create_node_task(&create.object, &obj.metadata.uid, lease)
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
                self.retire_node_task(name, uid, &obj.metadata.uid, lease)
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

    fn create_node_task(
        &self,
        obj: &Object,
        workflow_uid: &str,
        lease: &LeaseToken,
    ) -> Observation<EffectOutcome> {
        match self
            .store
            .create_fenced(obj.clone(), WorkflowController::MANAGER, lease)
        {
            Ok(o) => Observation::Known(EffectOutcome::Created {
                uid: o.metadata.uid,
                adopted: false,
            }),
            Err(StoreError::AlreadyExists(_)) => {
                match self.store.get(&obj.kind, &obj.metadata.name) {
                    Observation::Known(Some(existing))
                        if existing
                            .metadata
                            .labels
                            .get(workflow::UID_LABEL)
                            .map(String::as_str)
                            == Some(workflow_uid) =>
                    {
                        Observation::Known(EffectOutcome::Created {
                            uid: existing.metadata.uid,
                            adopted: true,
                        })
                    }
                    Observation::Known(Some(existing)) => {
                        Observation::Known(EffectOutcome::Failed {
                            why: format!(
                                "{} exists and was not created for this Workflow",
                                existing.key()
                            ),
                        })
                    }
                    Observation::Known(None) => Observation::unknown(format!(
                        "{} was there and is gone; look again",
                        obj.key()
                    )),
                    Observation::Unknown { why } => Observation::unknown(why),
                }
            }
            Err(StoreError::LeaseLost(why)) => Observation::unknown(format!("lease lost: {why}")),
            Err(StoreError::Unknown(why)) => Observation::unknown(why),
            Err(e @ StoreError::Full(_)) => Observation::unknown(e.to_string()),
            Err(e) => Observation::Known(EffectOutcome::Failed { why: e.to_string() }),
        }
    }

    fn retire_node_task(
        &self,
        name: &str,
        uid: &str,
        workflow_uid: &str,
        lease: &LeaseToken,
    ) -> Observation<EffectOutcome> {
        match self.store.retire_workflow_task(
            name,
            uid,
            workflow_uid,
            WorkflowController::MANAGER,
            lease,
        ) {
            Ok(_) | Err(StoreError::NotFound(_)) => Observation::Known(EffectOutcome::Deleted),
            Err(StoreError::Conflict { .. }) => Observation::Known(EffectOutcome::Failed {
                why: format!("Task/{name} under that name is another Task now"),
            }),
            Err(StoreError::LeaseLost(why)) => Observation::unknown(format!("lease lost: {why}")),
            Err(StoreError::Unknown(why)) => Observation::unknown(why),
            Err(e @ StoreError::Full(_)) => Observation::unknown(e.to_string()),
            Err(e) => Observation::Known(EffectOutcome::Failed { why: e.to_string() }),
        }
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
        self.update_workflow_status(current, lease, |st| {
            st.pending_events.retain(|p| !sent.contains(p));
            Ok(())
        })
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
        self.update_workflow_status(current, lease, |st| {
            let record = st.effects.get_mut(key).ok_or_else(|| {
                StoreError::Invalid(format!("no effect record holds the intent {key}"))
            })?;
            record.receipt = Some(receipt.clone());
            Ok(())
        })
    }

    fn update_workflow_status(
        &self,
        current: &Object,
        lease: &LeaseToken,
        change: impl Fn(&mut WorkflowStatus) -> Result<(), StoreError>,
    ) -> Result<Object, StoreError> {
        let mut obj = current.clone();
        for _ in 0..STATUS_WRITE_TRIES {
            let mut st = workflow_status(&obj)?;
            change(&mut st).map_err(|e| StoreError::Invalid(format!("{}: {e}", obj.key())))?;
            let value =
                serde_json::to_value(&st).map_err(|e| StoreError::Invalid(e.to_string()))?;
            match self.store.update_status(
                workflow::KIND,
                &obj.metadata.name,
                value,
                obj.metadata.resource_version,
                WorkflowController::MANAGER,
                Some(lease),
            ) {
                Ok(o) => return Ok(o),
                Err(StoreError::Conflict { .. }) => {
                    obj = match self.store.get(workflow::KIND, &obj.metadata.name) {
                        Observation::Known(Some(o)) if o.metadata.uid == current.metadata.uid => o,
                        Observation::Known(_) => return Err(StoreError::NotFound(obj.key())),
                        Observation::Unknown { why } => return Err(StoreError::Unknown(why)),
                    };
                }
                Err(e) => return Err(e),
            }
        }
        Err(StoreError::Busy(format!(
            "{}: status write kept conflicting",
            obj.key()
        )))
    }
}

fn workflow_status(obj: &Object) -> Result<WorkflowStatus, StoreError> {
    serde_json::from_value(obj.status.clone())
        .map_err(|e| StoreError::Invalid(format!("{}: Workflow status: {e}", obj.key())))
}
