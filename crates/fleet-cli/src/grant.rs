use std::collections::BTreeMap;

use fleet_api::condition::{ConditionStatus, condition};
use fleet_api::grant::{self, GrantSpec, Phase, Readiness, TaskRef, date_of, parse_until};
use fleet_api::signal::{TASK_ENV, TASK_UID_ENV};
use fleet_api::validate::typed;
use fleet_api::{Millis, Object, Observation, Store, StoreError, secret};
use fleet_broker::{BrokerError, Client, Use, UseLog, UseOutcome};
use fleet_manager::{
    AccessRequest, allow_grant, ask_grant, check_reporter, end_grant, refuse_grant,
};
use fleet_store::SystemClock;
use serde_json::json;

use crate::{Failure, GrantCommand, current_user, exit, fail, inside_a_task, print_json};

pub fn name_of(command: &GrantCommand) -> Option<&String> {
    match command {
        GrantCommand::Allow { grant, .. }
        | GrantCommand::Refuse { grant, .. }
        | GrantCommand::Use { grant, .. }
        | GrantCommand::Log { grant, .. }
        | GrantCommand::End { grant } => Some(grant),
        GrantCommand::Ask { .. } | GrantCommand::List { .. } => None,
    }
}

pub fn only_a_person_writes(kind: &str, command: &str) -> Result<(), Failure> {
    if [grant::KIND, secret::KIND].contains(&kind) {
        only_a_person(&format!("{command} of a {kind}"))?;
    }
    Ok(())
}

pub fn cmd_grant(store: &dyn Store, broker: &Client, command: GrantCommand) -> Result<(), Failure> {
    match command {
        GrantCommand::Ask {
            service,
            scope,
            reason,
            until,
            json,
        } => {
            let request = AccessRequest {
                task: this_task()?,
                service,
                scope,
                reason,
                until: until.map(|t| parse_until(&t)).transpose().map_err(fail)?,
            };
            let made = ask_grant(store, &SystemClock, request)?;
            let spec: GrantSpec = typed(grant::KIND, &made.spec)?;
            let name = &made.metadata.name;
            let phase = grant::phase_now(&spec, &grant::status_of(&made)?);
            if json {
                print_json(&json!({"name": name, "phase": phase, "asked": spec.asked()}));
            } else if phase == grant::Phase::Allowed {
                println!("Grant/{name} is allowed already. {}", spec.how_to_use(name));
            } else {
                println!("Grant/{name} asked; end your turn, and the answer comes to your inbox");
            }
        }
        GrantCommand::Allow { grant, secret } => {
            only_a_person("fleet grant allow")?;
            let done = allow_grant(store, &SystemClock, &grant, &current_user(), secret)?;
            let spec: GrantSpec = typed(grant::KIND, &done.spec)?;
            let rights = spec.rights().map_or(String::new(), |r| format!(" {r}"));
            println!("{}: {}.{rights}", spec.service, spec.scope);
            println!("Grant/{grant} allowed; {}", how_it_stands(broker, &grant));
        }
        GrantCommand::Refuse {
            grant,
            reason,
            secrets,
        } => {
            only_a_person("fleet grant refuse")?;
            let policy = secrets.policy()?;
            refuse_grant(store, &SystemClock, &grant, &current_user(), reason, policy)?;
            println!("Grant/{grant} refused");
        }
        GrantCommand::End { grant } => {
            only_a_person("fleet grant end")?;
            end_grant(store, &SystemClock, &grant, &current_user())?;
            println!("Grant/{grant} ended");
        }
        GrantCommand::Use { grant, argv } => return use_grant(store, broker, &grant, &argv),
        GrantCommand::Log { grant, json } => return log(store, broker, &grant, json),
        GrantCommand::List { all, json } => return list(store, broker, all, json),
    }
    Ok(())
}

fn how_it_stands(broker: &Client, grant: &str) -> String {
    match broker.settled_readiness(grant) {
        Ok(Readiness::Ready) => "the worker can use it now".into(),
        Ok(Readiness::SourceLocked(source)) => format!(
            "it waits: {source} is locked. Open it with `fleet secret unlock {source}`; nothing has to be allowed again"
        ),
        Ok(Readiness::SignInNeeded) => "it waits for a sign-in".into(),
        Ok(Readiness::SetupNeeded(why)) => {
            format!("it cannot be used yet: {why}. Nothing has to be allowed again")
        }
        Ok(Readiness::CannotBeUsed(why)) => format!("it cannot be used: {why}"),
        Ok(Readiness::BrokerDown) | Err(BrokerError::Down) => {
            "it waits for the broker, which `fleet up` starts".into()
        }
        Err(e) => format!("could not tell whether it can be used: {e}"),
    }
}

fn what_to_do_next(store: &dyn Store, grant: &str) -> &'static str {
    let waits = match store.get(grant::KIND, grant) {
        Observation::Known(Some(grant)) => is_of_this_task(&grant) && a_message_comes(&grant),
        _ => false,
    };
    if waits {
        "nothing was run. End your turn: a message comes when the Grant can be used"
    } else {
        "nothing was run. If the reason can pass, try again in a moment"
    }
}

fn is_of_this_task(grant: &Object) -> bool {
    std::env::var(TASK_UID_ENV).is_ok_and(|uid| grant.spec["task"]["uid"] == uid)
}

fn a_message_comes(grant: &Object) -> bool {
    let (Ok(spec), Ok(status)) = (
        typed::<GrantSpec>(grant::KIND, &grant.spec),
        grant::status_of(grant),
    ) else {
        return false;
    };
    let answered = spec.decision.is_some();
    let ready = condition(&status.conditions, grant::READY);
    match status.phase {
        Phase::Asked => !answered,
        Phase::Allowed => ready.is_some_and(|c| {
            c.status == ConditionStatus::False && c.reason != grant::CANNOT_BE_USED
        }),
        Phase::Refused | Phase::Ended => false,
    }
}

fn use_grant(
    store: &dyn Store,
    broker: &Client,
    grant: &str,
    argv: &[String],
) -> Result<(), Failure> {
    let opened = broker.open(grant).map_err(|e| Failure {
        code: exit::ERROR,
        message: e.to_string(),
        hint: Some(what_to_do_next(store, grant).into()),
    })?;
    let mut spec = fleet_exec::Spec::new(&argv[0], std::time::Duration::ZERO).args(&argv[1..]);
    spec.env.extend(opened.env.clone());
    for spellings in [["NO_PROXY", "no_proxy"], ["no_proxy", "NO_PROXY"]] {
        let of_the_service = spellings.iter().find_map(|name| opened.env.get(*name));
        let hosts = of_the_service
            .cloned()
            .or_else(|| spellings.iter().find_map(|name| std::env::var(name).ok()))
            .unwrap_or_default();
        spec.env
            .push((spellings[0].into(), with_this_machine(&hosts)));
    }
    let code = fleet_exec::in_the_foreground(&spec)
        .map_err(|e| fail(format!("could not start {}: {e}", argv[0])))?;
    drop(opened);
    match code {
        0 => Ok(()),
        code => Err(Failure::code_of_the_command(code)),
    }
}

fn read_uses(broker: &Client) -> Result<Vec<Use>, Failure> {
    UseLog::read(broker.dir()).map_err(|e| fail(format!("could not read the log of uses: {e}")))
}

fn log(store: &dyn Store, broker: &Client, grant: &str, json_out: bool) -> Result<(), Failure> {
    let uid = match store.get(grant::KIND, grant) {
        Observation::Known(Some(found)) => found.metadata.uid,
        Observation::Known(None) => {
            return Err(StoreError::NotFound(format!("Grant/{grant}")).into());
        }
        Observation::Unknown { why } => return Err(StoreError::Unknown(why).into()),
    };
    let mut uses = read_uses(broker)?;
    uses.retain(|u| u.grant_uid.as_ref() == Some(&uid));
    if json_out {
        print_json(&json!(uses));
        return Ok(());
    }
    for used in uses {
        let request: Vec<String> = [
            used.method,
            used.host.map(|h| h + &used.path.unwrap_or_default()),
        ]
        .into_iter()
        .flatten()
        .collect();
        let task = used.task.or(used.caller_uid).unwrap_or_default();
        println!(
            "{}  {:?}  {task}  {}{}",
            date_of(used.at),
            used.outcome,
            request.join(" "),
            used.why.map_or(String::new(), |why| format!("  {why}"))
        );
    }
    Ok(())
}

fn last_uses(broker: &Client) -> Result<BTreeMap<String, Millis>, Failure> {
    let allowed = read_uses(broker)?
        .into_iter()
        .filter(|u| u.outcome == UseOutcome::Allowed);
    Ok(allowed.filter_map(|u| Some((u.grant_uid?, u.at))).collect())
}

fn list(store: &dyn Store, broker: &Client, all: bool, json_out: bool) -> Result<(), Failure> {
    let grants = match store.list(grant::KIND) {
        Observation::Known(grants) => grants,
        Observation::Unknown { why } => return Err(StoreError::Unknown(why).into()),
    };
    let mut shown = Vec::new();
    for obj in grants {
        let spec: GrantSpec = typed(grant::KIND, &obj.spec)?;
        let phase = grant::phase_now(&spec, &grant::status_of(&obj)?);
        if all || !phase.is_final() {
            shown.push((obj, spec, phase));
        }
    }
    if json_out {
        let objects: Vec<&Object> = shown.iter().map(|(obj, _, _)| obj).collect();
        print_json(&json!(objects));
        return Ok(());
    }
    let last_uses = last_uses(broker)?;
    for (obj, spec, phase) in shown {
        let used = last_uses
            .get(&obj.metadata.uid)
            .map_or("no use in the log".into(), |at| {
                format!("last use {}", date_of(*at))
            });
        println!(
            "{}  {phase:?}  Task/{}  {}  {}  {used}",
            obj.metadata.name, spec.task.name, spec.service, spec.scope
        );
    }
    Ok(())
}

pub fn calling_task() -> Option<TaskRef> {
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    Some(TaskRef {
        name: var(TASK_ENV)?,
        uid: var(TASK_UID_ENV)?,
        generation: 0,
    })
}

fn this_task() -> Result<TaskRef, Failure> {
    calling_task().ok_or_else(|| Failure {
        code: exit::ERROR,
        message: "fleet grant ask works only inside a Task: a Grant belongs to the Task that asks"
            .into(),
        hint: Some(
            "a session that started under an older Fleet gets its names with `fleet restart TASK`"
                .into(),
        ),
    })
}

pub fn only_a_related_task_reports(store: &dyn Store, task: &str) -> Result<(), Failure> {
    match calling_task() {
        Some(reporter) => Ok(check_reporter(store, &reporter, task)?),
        None => Ok(()),
    }
}

pub fn only_a_person(what: &str) -> Result<(), Failure> {
    if !inside_a_task() {
        return Ok(());
    }
    Err(Failure {
        code: exit::ERROR,
        message: format!("{what} is refused inside a Task"),
        hint: Some("a person runs it, in a terminal outside the Task".into()),
    })
}

fn with_this_machine(hosts_without_proxy: &str) -> String {
    match hosts_without_proxy.trim() {
        "" => "127.0.0.1".into(),
        "*" => "*".into(),
        hosts => format!("{hosts},127.0.0.1"),
    }
}
