use std::collections::BTreeMap;

use fleet_api::gateway::ConversationRef;
use fleet_api::login::{self, CHECK_TIMEOUT_MS, LoginView, PROBE_TIMEOUT_MS, TaskUse};
use fleet_api::plan::{Action, Receipt};
use fleet_api::task;
use fleet_api::{LeaseToken, Millis, Object, Observation, StoreError};
use fleet_controllers::{Ask, Destination, LoginController, LoginInput, LoginObservations};
use serde_json::{Value, json};

use crate::{Manager, RunReport, Step};

pub(crate) type Uses = BTreeMap<(String, String), Vec<TaskUse>>;

pub(crate) fn login_of(obj: &Object) -> Option<(String, String)> {
    let execution = &obj.status["execution"];
    let harness = execution["harness"]
        .as_str()
        .or_else(|| obj.spec["harness"].as_str())?;
    let profile = fleet_api::harness::profile(harness);
    if profile.login.is_empty() {
        return None;
    }
    let host = execution["host"]
        .as_str()
        .map_or_else(|| task::effective_host(&obj.spec, None), str::to_string);
    Some((profile.name, host))
}

pub(crate) fn uses(tasks: &[Object]) -> Uses {
    let mut uses = Uses::new();
    for obj in tasks.iter().filter(|t| !t.is_deleting()) {
        let Some(pair) = login_of(obj) else {
            continue;
        };
        let failed = serde_json::from_value(obj.status["loginFailed"].clone()).ok();
        uses.entry(pair).or_default().push(TaskUse {
            name: obj.metadata.name.clone(),
            failed,
        });
    }
    uses
}

impl Manager<'_> {
    pub(crate) fn login_view(&self, obj: &Object) -> Option<Observation<LoginView>> {
        let (harness, host) = login_of(obj)?;
        let name = login::login_name(&harness, &host);
        Some(match self.store.get(login::KIND, &name) {
            Observation::Known(Some(o)) => match fleet_controllers::login::decode(&o) {
                Ok((spec, st)) if spec.harness == harness && spec.host == host => {
                    Observation::Known(LoginView::of(&name, &st))
                }
                Ok((spec, _)) => Observation::unknown(format!(
                    "Login {name} watches {} on {}, not {harness} on {host}",
                    spec.harness, spec.host
                )),
                Err(e) => Observation::unknown(e.to_string()),
            },
            Observation::Known(None) => Observation::Known(LoginView {
                name,
                open: None,
                proven_at: None,
                closed: None,
            }),
            Observation::Unknown { why } => Observation::Unknown { why },
        })
    }

    fn login_destination(&self) -> Option<Destination> {
        let gateway = self.gateway.as_ref()?;
        let defaults = gateway.config.defaults();
        let questions = defaults
            .questions
            .as_ref()
            .and_then(|q| defaults.routes.get(q))
            .and_then(|route| {
                Some(Destination {
                    account: route.account.clone(),
                    route: defaults.questions.clone()?,
                    channel: ConversationRef {
                        platform: defaults.platforms.get(&route.account)?.clone(),
                        chat: route.first_channel()?.to_string(),
                        thread: None,
                    },
                })
            });
        questions.or_else(|| {
            defaults.logs.map(|logs| Destination {
                account: logs.account,
                route: "logs".into(),
                channel: logs.channel,
            })
        })
    }

    pub(crate) fn sweep_logins(
        &self,
        tasks: &[Object],
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<bool, StoreError> {
        let uses = uses(tasks);
        let mut busy = false;
        for (harness, host) in uses.keys() {
            match self.ensure_login(harness, host, lease, ttl) {
                Ok(created) => busy |= created,
                Err(e @ (StoreError::LeaseLost(_) | StoreError::Full(_))) => return Err(e),
                Err(e) => {
                    let problem = format!("Login {harness} on {host}: {e}");
                    if !report.errors.contains(&problem) {
                        report.errors.push(problem);
                    }
                }
            }
        }
        let objects = match self.store.list(login::KIND) {
            Observation::Known(l) => l,
            Observation::Unknown { why } => {
                report.unknowns.push(format!("list Login: {why}"));
                return Ok(busy);
            }
        };
        let now = self.clock.now();
        for obj in &objects {
            let Ok((spec, _)) = fleet_controllers::login::decode(obj) else {
                continue;
            };
            let used = uses
                .get(&(spec.harness.clone(), spec.host.clone()))
                .cloned()
                .unwrap_or_default();
            if !LoginController::due_with(obj, now, &used) {
                continue;
            }
            *lease = self.store.renew_lease(lease, ttl)?;
            let step = crate::telemetry::reconcile(
                "LoginController",
                obj,
                || self.clock.now(),
                || self.reconcile_login(obj, used.clone(), lease, ttl, report),
            );
            busy |= self.tally(step, &obj.key(), report)?;
        }
        Ok(busy)
    }

    pub(crate) fn check_login_first(
        &self,
        task: &Object,
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<(), StoreError> {
        if task.is_deleting() || task.status["session"].is_object() {
            return Ok(());
        }
        let Some((harness, host)) = login_of(task) else {
            return Ok(());
        };
        let name = login::login_name(&harness, &host);
        let unchecked = match self.store.get(login::KIND, &name) {
            Observation::Known(Some(o)) => fleet_controllers::login::decode(&o)
                .is_ok_and(|(_, st)| st.checked.is_none() && st.not_before.is_none()),
            Observation::Known(None) => true,
            Observation::Unknown { .. } => false,
        };
        if !unchecked {
            return Ok(());
        }
        let checked = self
            .ensure_login(&harness, &host, lease, ttl)
            .and_then(|_| {
                let Observation::Known(Some(obj)) = self.store.get(login::KIND, &name) else {
                    return Ok(());
                };
                let used = uses(std::slice::from_ref(task))
                    .remove(&(harness.clone(), host.clone()))
                    .unwrap_or_default();
                self.reconcile_login(&obj, used, lease, ttl, report)
                    .map(|_| ())
            });
        match checked {
            Err(e @ (StoreError::LeaseLost(_) | StoreError::Full(_))) => Err(e),
            Err(e) => {
                report
                    .errors
                    .push(format!("Login {harness} on {host}: {e}"));
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    fn ensure_login(
        &self,
        harness: &str,
        host: &str,
        lease: &mut LeaseToken,
        ttl: Millis,
    ) -> Result<bool, StoreError> {
        let name = login::login_name(harness, host);
        match self.store.get(login::KIND, &name) {
            Observation::Known(Some(o)) => {
                let (spec, _) = fleet_controllers::login::decode(&o)?;
                if spec.harness != harness || spec.host != host {
                    return Err(StoreError::Invalid(format!(
                        "Login {name} already watches {} on {}",
                        spec.harness, spec.host
                    )));
                }
                Ok(false)
            }
            Observation::Known(None) => {
                let manifest = Object {
                    api_version: fleet_api::API_VERSION.to_string(),
                    kind: login::KIND.to_string(),
                    metadata: fleet_api::ObjectMeta {
                        name,
                        ..fleet_api::ObjectMeta::default()
                    },
                    spec: json!({"harness": harness, "host": host}),
                    status: Value::Null,
                };
                self.store.validate(&manifest)?;
                *lease = self.store.renew_lease(lease, ttl)?;
                match self
                    .store
                    .create_fenced(manifest, LoginController::MANAGER, lease)
                {
                    Ok(_) => Ok(true),
                    Err(StoreError::AlreadyExists(_)) => Ok(false),
                    Err(e) => Err(e),
                }
            }
            Observation::Unknown { why } => Err(StoreError::Unknown(why)),
        }
    }

    fn reconcile_login(
        &self,
        obj: &Object,
        used: Vec<TaskUse>,
        lease: &mut LeaseToken,
        ttl: Millis,
        report: &mut RunReport,
    ) -> Result<Step, StoreError> {
        let (spec, _) = fleet_controllers::login::decode(obj)?;
        let plug = fleet_api::harness::profile(&spec.harness).login;
        let mut input = LoginInput {
            object: obj,
            plug: plug.clone(),
            tasks: Observation::Known(used),
            destination: self.login_destination(),
            observations: LoginObservations::default(),
            now: self.clock.now(),
        };
        let ctl = LoginController;
        for _ in 0..3 {
            let asks = ctl.asks(&input)?;
            if asks.is_empty() {
                break;
            }
            for ask in asks {
                let (argv, timeout) = match ask {
                    Ask::Check => match &plug.check {
                        Some(c) => (c.args.clone(), CHECK_TIMEOUT_MS),
                        None => continue,
                    },
                    Ask::Probe => match &plug.probe {
                        Some(p) => (p.args.clone(), PROBE_TIMEOUT_MS),
                        None => continue,
                    },
                };
                *lease = self.store.renew_lease(lease, ttl)?;
                let ran = self.runtime.run(&spec.host, &argv, timeout);
                if let Some(why) = ran.why() {
                    report
                        .unknowns
                        .push(format!("{} {ask:?}: {why}", obj.key()));
                }
                match ask {
                    Ask::Check => input.observations.check = Some(ran),
                    Ask::Probe => input.observations.probe = Some(ran),
                }
            }
        }
        input.now = self.clock.now();
        let plan = ctl.reconcile(&input)?;
        let by = LoginController::MANAGER;
        let name = &obj.metadata.name;
        let mut step = Step::default();
        let mut current = obj.clone();
        if let Some(status) = plan.status {
            match self.store.update_status(
                login::KIND,
                name,
                status,
                current.metadata.resource_version,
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
        for effect in plan.effects {
            let Some(gateway) = &self.gateway else {
                continue;
            };
            *lease = self.store.renew_lease(lease, ttl)?;
            let outcome = match &effect.action {
                Action::Post {
                    account,
                    conversation,
                    text,
                } => gateway.port.post(account, conversation, text, &effect.key),
                Action::Open {
                    account,
                    channel,
                    text,
                    ..
                } => gateway.port.open(account, channel, text, &effect.key),
                _ => continue,
            };
            step.effects += 1;
            let receipt = Receipt {
                action: effect.action.name().to_string(),
                at: self.clock.now(),
                outcome,
            };
            current = self.write_login_receipt(&current, &effect.key, receipt, lease)?;
            step.wrote += 1;
        }
        if plan.delete {
            *lease = self.store.renew_lease(lease, ttl)?;
            match self.store.delete_fenced(
                login::KIND,
                name,
                &obj.metadata.uid,
                current.metadata.resource_version,
                by,
                lease,
            ) {
                Ok(_) => step.wrote += 1,
                Err(StoreError::Conflict { .. }) => step.conflict = true,
                Err(e) => return Err(e),
            }
        }
        Ok(step)
    }

    fn write_login_receipt(
        &self,
        obj: &Object,
        key: &str,
        receipt: Receipt,
        lease: &LeaseToken,
    ) -> Result<Object, StoreError> {
        let mut current = obj.clone();
        for _ in 0..crate::verbs::CAS_TRIES {
            let (_, mut st) = fleet_controllers::login::decode(&current)?;
            let Some(post) = st.posts.get_mut(key) else {
                return Err(StoreError::Invalid(format!(
                    "{} holds no intent for {key}",
                    obj.key()
                )));
            };
            post.receipt = Some(receipt.clone());
            post.settle();
            let status = serde_json::to_value(&st)
                .map_err(|e| StoreError::Invalid(format!("Login status: {e}")))?;
            match self.store.update_status(
                login::KIND,
                &current.metadata.name,
                status,
                current.metadata.resource_version,
                LoginController::MANAGER,
                Some(lease),
            ) {
                Ok(o) => return Ok(o),
                Err(StoreError::Conflict { .. }) => {
                    current = match self.store.get(login::KIND, &current.metadata.name) {
                        Observation::Known(Some(o)) => o,
                        Observation::Known(None) => {
                            return Err(StoreError::NotFound(obj.key()));
                        }
                        Observation::Unknown { why } => return Err(StoreError::Unknown(why)),
                    };
                }
                Err(e) => return Err(e),
            }
        }
        Err(StoreError::Busy(format!(
            "{} receipt kept conflicting",
            obj.key()
        )))
    }
}
