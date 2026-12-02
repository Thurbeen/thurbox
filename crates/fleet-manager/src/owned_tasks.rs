use fleet_api::plan::EffectOutcome;
use fleet_api::store::FieldManager;
use fleet_api::{DeleteOutcome, LeaseToken, Object, Observation, StoreError};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Manager;

const STATUS_WRITE_TRIES: u32 = 16;

pub(crate) struct Owner<'a> {
    pub kind: &'a str,
    pub uid_label: &'a str,
    pub manager: FieldManager,
}

impl Manager<'_> {
    pub(crate) fn create_owned_task(
        &self,
        task: &Object,
        owner: &Owner<'_>,
        owner_uid: &str,
        lease: &LeaseToken,
    ) -> Observation<EffectOutcome> {
        match self
            .store
            .create_fenced(task.clone(), owner.manager.clone(), lease)
        {
            Ok(o) => Observation::Known(EffectOutcome::Created {
                uid: o.metadata.uid,
                adopted: false,
            }),
            Err(StoreError::AlreadyExists(_)) => {
                match self.store.get(&task.kind, &task.metadata.name) {
                    Observation::Known(Some(existing))
                        if existing
                            .metadata
                            .labels
                            .get(owner.uid_label)
                            .map(String::as_str)
                            == Some(owner_uid) =>
                    {
                        Observation::Known(EffectOutcome::Created {
                            uid: existing.metadata.uid,
                            adopted: true,
                        })
                    }
                    Observation::Known(Some(existing)) => {
                        Observation::Known(EffectOutcome::Failed {
                            why: format!(
                                "{} exists and was not created for this {}",
                                existing.key(),
                                owner.kind
                            ),
                        })
                    }
                    Observation::Known(None) => Observation::unknown(format!(
                        "{} was there and is gone; look again",
                        task.key()
                    )),
                    Observation::Unknown { why } => Observation::unknown(why),
                }
            }
            Err(e) => store_failure(e),
        }
    }

    pub(crate) fn update_owner_status<S: Serialize + DeserializeOwned>(
        &self,
        current: &Object,
        owner: &Owner<'_>,
        lease: &LeaseToken,
        write: &str,
        change: impl Fn(&mut S) -> Result<(), String>,
    ) -> Result<Object, StoreError> {
        let mut obj = current.clone();
        for _ in 0..STATUS_WRITE_TRIES {
            let mut st: S = serde_json::from_value(obj.status.clone()).map_err(|e| {
                StoreError::Invalid(format!("{}: {} status: {e}", obj.key(), owner.kind))
            })?;
            change(&mut st).map_err(|e| StoreError::Invalid(format!("{}: {e}", obj.key())))?;
            let value =
                serde_json::to_value(&st).map_err(|e| StoreError::Invalid(e.to_string()))?;
            match self.store.update_status(
                owner.kind,
                &obj.metadata.name,
                value,
                obj.metadata.resource_version,
                owner.manager.clone(),
                Some(lease),
            ) {
                Ok(o) => return Ok(o),
                Err(StoreError::Conflict { .. }) => {
                    obj = match self.store.get(owner.kind, &obj.metadata.name) {
                        Observation::Known(Some(o)) if o.metadata.uid == current.metadata.uid => o,
                        Observation::Known(_) => return Err(StoreError::NotFound(obj.key())),
                        Observation::Unknown { why } => return Err(StoreError::Unknown(why)),
                    };
                }
                Err(e) => return Err(e),
            }
        }
        Err(StoreError::Busy(format!(
            "{}: {write} kept conflicting",
            obj.key()
        )))
    }
}

pub(crate) fn retire_outcome(
    name: &str,
    result: Result<DeleteOutcome, StoreError>,
) -> Observation<EffectOutcome> {
    match result {
        Ok(_) | Err(StoreError::NotFound(_)) => Observation::Known(EffectOutcome::Deleted),
        Err(StoreError::Conflict { .. }) => Observation::Known(EffectOutcome::Failed {
            why: format!("Task/{name} under that name is another Task now"),
        }),
        Err(e) => store_failure(e),
    }
}

fn store_failure(e: StoreError) -> Observation<EffectOutcome> {
    match e {
        StoreError::LeaseLost(why) => Observation::unknown(format!("lease lost: {why}")),
        StoreError::Unknown(why) => Observation::unknown(why),
        e @ StoreError::Full(_) => Observation::unknown(e.to_string()),
        e => Observation::Known(EffectOutcome::Failed { why: e.to_string() }),
    }
}
