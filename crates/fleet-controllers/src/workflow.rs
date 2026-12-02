use fleet_api::condition::{ConditionStatus, set_condition, settle_transitions};
use fleet_api::meta::{API_VERSION, Millis, Object, ObjectMeta};
use fleet_api::plan::{
    Action, CREATE_ACTION, Create, Effect, EffectOutcome, Intent, Plan, Receipt,
};
use fleet_api::result::{Outcome, TaskResult};
use fleet_api::store::FieldManager;
use fleet_api::task;
use fleet_api::validate::typed;
use fleet_api::workflow::{
    self, EffectRecord, FINALIZER, MAX_CREATE_ATTEMPTS, NAME_LABEL, Needed, Node, NodePhase,
    NodeStatus, Phase, UID_LABEL, When, WorkflowSpec, WorkflowStatus,
};
use fleet_api::{Observation, StoreError};

pub const RETIRE_ACTION: &str = "retireWorkflowTask";

#[derive(Debug, Clone)]
pub struct WorkflowInput<'a> {
    pub object: &'a Object,
    pub tasks: Vec<&'a Object>,
    pub now: Millis,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkflowController;

pub mod conditions {
    pub const NEEDS_ATTENTION: &str = "NeedsAttention";
}
use conditions::*;

impl WorkflowController {
    pub const KIND: &'static str = workflow::KIND;
    pub const MANAGER: FieldManager = FieldManager::WorkflowController;

    pub fn due(obj: &Object) -> bool {
        if obj.status.is_null() || obj.is_deleting() {
            return true;
        }
        let Ok(st) = serde_json::from_value::<WorkflowStatus>(obj.status.clone()) else {
            return true;
        };
        st.observed_generation != obj.metadata.generation
            || !st.pending_events.is_empty()
            || !st.is_settled()
    }

    pub fn reconcile(&self, input: &WorkflowInput<'_>) -> Result<Plan, StoreError> {
        let obj = input.object;
        let spec: WorkflowSpec = typed(workflow::KIND, &obj.spec)?;
        let before: WorkflowStatus = if obj.status.is_null() {
            WorkflowStatus::default()
        } else {
            serde_json::from_value(obj.status.clone())
                .map_err(|e| StoreError::Invalid(format!("{}: Workflow status: {e}", obj.key())))?
        };
        let mut pass = Pass {
            input,
            spec: &spec,
            st: before.clone(),
            creates: Vec::new(),
            effects: Vec::new(),
        };
        let remove_finalizer = if obj.is_deleting() {
            pass.retire_all()
        } else {
            pass.advance(&before);
            None
        };
        settle_transitions(&mut pass.st.conditions, &before.conditions);
        let status = (pass.st != before)
            .then(|| serde_json::to_value(&pass.st))
            .transpose()
            .map_err(|e| StoreError::Invalid(format!("Workflow status: {e}")))?;
        Ok(Plan {
            status,
            creates: pass.creates,
            effects: pass.effects,
            remove_finalizer,
            ..Plan::default()
        })
    }
}

struct Pass<'a, 'b> {
    input: &'a WorkflowInput<'b>,
    spec: &'a WorkflowSpec,
    st: WorkflowStatus,
    creates: Vec<Create>,
    effects: Vec<Effect>,
}

impl Pass<'_, '_> {
    fn meta(&self) -> &ObjectMeta {
        &self.input.object.metadata
    }

    fn intent(&self, action: &str) -> Intent {
        Intent {
            action: action.to_string(),
            at: self.input.now,
            generation: self.meta().generation,
        }
    }

    fn owned(&self) -> impl Iterator<Item = &Object> {
        let uid = self.meta().uid.clone();
        self.input
            .tasks
            .iter()
            .copied()
            .filter(move |t| t.metadata.labels.get(UID_LABEL) == Some(&uid))
    }

    fn task(&self, name: &str) -> Option<&Object> {
        self.owned().find(|t| t.metadata.name == name)
    }

    fn retire_all(&mut self) -> Option<String> {
        let left: Vec<(String, String, bool)> = self
            .owned()
            .map(|t| {
                (
                    t.metadata.name.clone(),
                    t.metadata.uid.clone(),
                    t.is_deleting(),
                )
            })
            .collect();
        if left.is_empty() {
            return self
                .meta()
                .finalizers
                .iter()
                .any(|f| f == FINALIZER)
                .then(|| FINALIZER.to_string());
        }
        for (name, uid, deleting) in left {
            if deleting {
                continue;
            }
            let key = workflow::retire_key(&uid);
            let intent = self.intent(RETIRE_ACTION);
            let record = self
                .st
                .effects
                .entry(key.clone())
                .or_insert_with(|| EffectRecord {
                    intent: intent.clone(),
                    receipt: None,
                    attempts: 0,
                    task: name.clone(),
                    unknowns: 0,
                });
            record.intent = intent;
            record.receipt = None;
            record.attempts += 1;
            self.effects.push(Effect {
                key,
                action: Action::RetireWorkflowTask { name, uid },
            });
        }
        None
    }

    fn advance(&mut self, before: &WorkflowStatus) {
        self.st.observed_generation = self.meta().generation;
        let spec = self.spec;
        for node in &spec.nodes {
            self.st.nodes.entry(node.id.clone()).or_default();
        }
        self.settle_creates();
        self.observe_nodes();
        self.skip_and_start();
        self.flush_creates();
        self.attention();
        self.st.phase = self.phase();
        self.queue_events(before);
    }

    fn settle_creates(&mut self) {
        let open: Vec<(String, String)> = self
            .st
            .effects
            .iter()
            .filter(|(_, r)| r.intent.action == CREATE_ACTION && !created(r))
            .map(|(k, r)| (k.clone(), r.task.clone()))
            .collect();
        for (key, name) in open {
            if let Some(uid) = self.task(&name).map(|t| t.metadata.uid.clone()) {
                self.receipt(&key, EffectOutcome::Created { uid, adopted: true });
            }
        }
    }

    fn observe_nodes(&mut self) {
        let workflow = self.meta().name.clone();
        let spec = self.spec;
        for node in &spec.nodes {
            let name = workflow::task_name(&workflow, &node.id);
            let found = self
                .task(&name)
                .map(|t| (t.metadata.uid.clone(), result_of(t)));
            let receipt_uid = self
                .st
                .effects
                .get(&workflow::create_key(&node.id))
                .and_then(created_uid);
            let refused = self
                .st
                .effects
                .get(&workflow::create_key(&node.id))
                .and_then(given_up);
            let ns = self.st.nodes.entry(node.id.clone()).or_default();
            if ns.phase.is_settled() {
                continue;
            }
            match found {
                Some((uid, result)) => {
                    ns.task = Some(name);
                    ns.uid = Some(uid);
                    ns.phase = NodePhase::Running;
                    if let Some(r) = result {
                        ns.outcome = Some(r.outcome);
                        ns.phase = if r.outcome == Outcome::Shipped {
                            NodePhase::Succeeded
                        } else {
                            NodePhase::Failed
                        };
                    }
                }
                None if ns.phase == NodePhase::Running => {
                    if let Some(why) = refused {
                        ns.phase = NodePhase::Failed;
                        ns.reason = Some(format!("CreateFailed: {why}"));
                    } else if ns.uid.is_some() || receipt_uid.is_some() {
                        ns.uid = ns.uid.take().or(receipt_uid);
                        ns.phase = NodePhase::Failed;
                        ns.reason = Some("TaskGone".into());
                    }
                }
                None => {}
            }
        }
    }

    fn skip_and_start(&mut self) {
        let spec = self.spec;
        let mut ready = Vec::new();
        let mut changed = true;
        while changed {
            changed = false;
            ready.clear();
            for node in &spec.nodes {
                if self.phase_of(&node.id) != NodePhase::Waiting {
                    continue;
                }
                match self.readiness(node) {
                    Readiness::Blocked => {}
                    Readiness::Ready => ready.push(node),
                    Readiness::Skip(reason) => {
                        let ns = self.st.nodes.entry(node.id.clone()).or_default();
                        ns.phase = NodePhase::Skipped;
                        ns.reason = Some(reason);
                        changed = true;
                    }
                }
            }
        }
        let running = self
            .st
            .nodes
            .values()
            .filter(|n| n.phase == NodePhase::Running)
            .count();
        let places = spec.running_limit().saturating_sub(running);
        for node in ready.into_iter().take(places) {
            self.start(node);
        }
    }

    fn phase_of(&self, id: &str) -> NodePhase {
        self.st.nodes.get(id).map(|n| n.phase).unwrap_or_default()
    }

    fn readiness(&self, node: &Node) -> Readiness {
        if node.needs.iter().any(|n| !self.phase_of(n).is_settled()) {
            return Readiness::Blocked;
        }
        if node.when == When::Succeeded
            && let Some(need) = node
                .needs
                .iter()
                .find(|n| self.phase_of(n) != NodePhase::Succeeded)
        {
            return Readiness::Skip(format!("need {need:?} is {:?}", self.phase_of(need)));
        }
        Readiness::Ready
    }

    fn start(&mut self, node: &Node) {
        let name = workflow::task_name(&self.meta().name, &node.id);
        let key = workflow::create_key(&node.id);
        let intent = self.intent(CREATE_ACTION);
        self.st.effects.entry(key).or_insert_with(|| EffectRecord {
            intent,
            receipt: None,
            attempts: 0,
            task: name.clone(),
            unknowns: 0,
        });
        let ns = self.st.nodes.entry(node.id.clone()).or_default();
        ns.phase = NodePhase::Running;
        ns.task = Some(name);
    }

    fn flush_creates(&mut self) {
        let spec = self.spec;
        for node in &spec.nodes {
            if self.phase_of(&node.id) != NodePhase::Running {
                continue;
            }
            let key = workflow::create_key(&node.id);
            let Some(record) = self.st.effects.get(&key) else {
                continue;
            };
            if self.task(&record.task).is_some() || created(record) || given_up(record).is_some() {
                continue;
            }
            let object = self.task_object(node, &record.task);
            let intent = self.intent(CREATE_ACTION);
            if let Some(record) = self.st.effects.get_mut(&key) {
                let refused = matches!(
                    record.receipt.as_ref().map(|r| &r.outcome),
                    Some(Observation::Known(_))
                );
                record.unknowns = if refused { 0 } else { record.doubt() };
                record.intent = intent;
                record.receipt = None;
                record.attempts += 1;
            }
            self.creates.push(Create {
                key,
                object,
                exclusive: None,
            });
        }
    }

    fn task_object(&self, node: &Node, name: &str) -> Object {
        let meta = self.meta();
        let mut labels = self.spec.template.metadata.labels.clone();
        labels.insert(NAME_LABEL.to_string(), meta.name.clone());
        labels.insert(UID_LABEL.to_string(), meta.uid.clone());
        let mut spec = self.spec.node_task_spec(node);
        let needed: Vec<Needed> = node.needs.iter().map(|n| self.needed(n)).collect();
        if !needed.is_empty() {
            let brief = spec["brief"].as_str().unwrap_or_default();
            spec["brief"] = workflow::brief_with_needs(brief, &needed).into();
        }
        Object {
            api_version: API_VERSION.to_string(),
            kind: task::KIND.to_string(),
            metadata: ObjectMeta {
                name: name.to_string(),
                labels,
                ..ObjectMeta::default()
            },
            spec,
            status: serde_json::Value::Null,
        }
    }

    fn needed(&self, id: &str) -> Needed {
        let ns = self.st.nodes.get(id).cloned().unwrap_or_default();
        let result = ns
            .task
            .as_deref()
            .and_then(|name| self.task(name))
            .and_then(result_of);
        Needed {
            node: id.to_string(),
            task: ns.task,
            outcome: ns.outcome,
            reason: ns.reason,
            summary: result
                .as_ref()
                .map(|r| r.summary.clone())
                .unwrap_or_default(),
            outputs: result.map(|r| r.outputs).unwrap_or_default(),
        }
    }

    fn attention(&mut self) {
        let doubtful: Vec<String> = self
            .st
            .effects
            .values()
            .filter(|r| {
                r.intent.action == CREATE_ACTION && !created(r) && r.doubt() >= MAX_CREATE_ATTEMPTS
            })
            .map(|r| r.task.clone())
            .collect();
        let (generation, now) = (self.meta().generation, self.input.now);
        if !doubtful.is_empty() {
            set_condition(
                &mut self.st.conditions,
                NEEDS_ATTENTION,
                ConditionStatus::True,
                "CreateUnknown",
                format!(
                    "the store could not say whether Task {} was created; it is tried again",
                    doubtful.join(", ")
                ),
                generation,
                now,
            );
        } else if self
            .st
            .conditions
            .iter()
            .any(|c| c.type_ == NEEDS_ATTENTION && c.status == ConditionStatus::True)
        {
            set_condition(
                &mut self.st.conditions,
                NEEDS_ATTENTION,
                ConditionStatus::False,
                "Resolved",
                "",
                generation,
                now,
            );
        }
    }

    fn phase(&self) -> Phase {
        let nodes: Vec<&NodeStatus> = self.st.nodes.values().collect();
        if nodes.iter().all(|n| n.phase == NodePhase::Succeeded) {
            Phase::Succeeded
        } else if nodes.iter().all(|n| n.phase.is_settled()) {
            Phase::Failed
        } else if nodes.iter().all(|n| n.phase == NodePhase::Waiting) {
            Phase::Pending
        } else {
            Phase::Running
        }
    }

    fn queue_events(&mut self, before: &WorkflowStatus) {
        let (name, uid) = (self.meta().name.clone(), self.meta().uid.clone());
        if self.st.phase != before.phase {
            self.st.pending_events.push(workflow::phase_event(
                &name,
                &uid,
                before.phase,
                self.st.phase,
            ));
        }
        let spec = self.spec;
        for node in &spec.nodes {
            let from = before
                .nodes
                .get(&node.id)
                .map(|n| n.phase)
                .unwrap_or_default();
            let Some(to) = self.st.nodes.get(&node.id) else {
                continue;
            };
            if to.phase != from {
                let event = workflow::node_event(&name, &uid, &node.id, from, to);
                self.st.pending_events.push(event);
            }
        }
    }

    fn receipt(&mut self, key: &str, outcome: EffectOutcome) {
        let now = self.input.now;
        if let Some(record) = self.st.effects.get_mut(key) {
            record.receipt = Some(Receipt {
                action: record.intent.action.clone(),
                at: now,
                outcome: Observation::Known(outcome),
            });
        }
    }
}

enum Readiness {
    Blocked,
    Ready,
    Skip(String),
}

fn result_of(task: &Object) -> Option<TaskResult> {
    serde_json::from_value(task.status.get("result")?.clone()).ok()
}

fn created(record: &EffectRecord) -> bool {
    created_uid(record).is_some()
}

fn created_uid(record: &EffectRecord) -> Option<String> {
    match record.receipt.as_ref().map(|r| &r.outcome) {
        Some(Observation::Known(EffectOutcome::Created { uid, .. })) => Some(uid.clone()),
        _ => None,
    }
}

fn given_up(record: &EffectRecord) -> Option<String> {
    match record.receipt.as_ref().map(|r| &r.outcome) {
        Some(Observation::Known(EffectOutcome::Failed { why }))
            if record.attempts >= MAX_CREATE_ATTEMPTS =>
        {
            Some(why.clone())
        }
        _ => None,
    }
}
