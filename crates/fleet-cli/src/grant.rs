use fleet_api::grant::{self, GrantSpec, TaskRef, parse_until};
use fleet_api::signal::{TASK_ENV, TASK_UID_ENV};
use fleet_api::validate::typed;
use fleet_api::{Object, Observation, Store, StoreError, secret};
use fleet_manager::{AccessRequest, allow_grant, ask_grant, end_grant, refuse_grant};
use fleet_store::SystemClock;
use serde_json::json;

use crate::{Failure, GrantCommand, current_user, exit, fail, inside_a_task, print_json};

pub fn name_of(command: &GrantCommand) -> Option<&String> {
    match command {
        GrantCommand::Allow { grant, .. }
        | GrantCommand::Refuse { grant, .. }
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

pub fn cmd_grant(store: &dyn Store, command: GrantCommand) -> Result<(), Failure> {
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
                println!(
                    "Grant/{name} is allowed already; this Fleet has no broker yet, so it hands out no secret"
                );
            } else {
                println!("Grant/{name} asked; end your turn, and the answer comes to your inbox");
            }
        }
        GrantCommand::Allow { grant, secret } => {
            only_a_person("fleet grant allow")?;
            let done = allow_grant(store, &SystemClock, &grant, &current_user(), secret)?;
            let spec: GrantSpec = typed(grant::KIND, &done.spec)?;
            println!(
                "{}: {}. {}",
                spec.service,
                spec.scope,
                spec.rights().unwrap_or_default()
            );
            println!(
                "Grant/{grant} allowed; this Fleet has no broker yet, so it hands out no secret"
            );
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
        GrantCommand::List { all, json } => return list(store, all, json),
    }
    Ok(())
}

fn list(store: &dyn Store, all: bool, json_out: bool) -> Result<(), Failure> {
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
    for (obj, spec, phase) in shown {
        println!(
            "{}  {phase:?}  Task/{}  {}  {}",
            obj.metadata.name, spec.task.name, spec.service, spec.scope
        );
    }
    Ok(())
}

fn this_task() -> Result<TaskRef, Failure> {
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    match (var(TASK_ENV), var(TASK_UID_ENV)) {
        (Some(name), Some(uid)) => Ok(TaskRef {
            name,
            uid,
            generation: 0,
        }),
        _ => Err(Failure {
            code: exit::ERROR,
            message: "fleet grant ask works only inside a Task: a Grant belongs to the Task that asks"
                .into(),
            hint: Some("a session that started under an older Fleet gets its names with `fleet restart TASK`".into()),
        }),
    }
}

fn only_a_person(what: &str) -> Result<(), Failure> {
    if !inside_a_task() {
        return Ok(());
    }
    Err(Failure {
        code: exit::ERROR,
        message: format!("{what} is refused inside a Task"),
        hint: Some("a person runs it, in a terminal outside the Task".into()),
    })
}
