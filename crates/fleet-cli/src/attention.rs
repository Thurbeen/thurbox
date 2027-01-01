use std::collections::BTreeMap;
use std::io::Write;
use std::time::Duration;

use fleet_api::attention::{Attention, Change, Item, advance, attention, changes};
use fleet_api::{Clock, Observation, Store, StoreError};
use fleet_store::SystemClock;
use serde_json::{Value, json};

use crate::{Failure, fail, print_json, warn};

pub fn cmd_attention(
    store: &dyn Store,
    json_out: bool,
    watch: bool,
    poll_ms: u64,
) -> Result<(), Failure> {
    if !watch {
        let now = read(store).map_err(Failure::from)?;
        if json_out {
            print_json(&serde_json::to_value(&now.items).map_err(|e| fail(e.to_string()))?);
        } else {
            for item in &now.items {
                println!("{}", line(item));
            }
        }
        return Ok(());
    }
    let mut seen: BTreeMap<String, Item> = BTreeMap::new();
    let mut synced = false;
    let mut last: Option<Attention> = None;
    let mut out = std::io::stdout().lock();
    loop {
        match read(store) {
            Ok(now) if last.as_ref() != Some(&now) => {
                last = Some(now);
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Ok(now) => {
                let mut events: Vec<Value> = changes(&seen, &now)
                    .into_iter()
                    .map(|c| event(&c))
                    .collect();
                if !synced {
                    events.push(json!({"type": "synced"}));
                    synced = true;
                }
                seen = advance(&seen, &now);
                for e in events {
                    let text = if json_out {
                        e.to_string()
                    } else {
                        event_line(&e)
                    };
                    if writeln!(out, "{text}").and_then(|()| out.flush()).is_err() {
                        return Ok(());
                    }
                }
            }
            Err(why) => {
                last = None;
                warn(&format!(
                    "could not read the store; nothing raised or cleared: {why}"
                ));
            }
        }
        std::thread::sleep(Duration::from_millis(poll_ms));
    }
}

fn read(store: &dyn Store) -> Result<Attention, StoreError> {
    let list = |kind: &str| match store.list(kind) {
        Observation::Known(objects) => Ok(objects),
        Observation::Unknown { why } => Err(StoreError::Unknown(why)),
    };
    let tasks = list(fleet_api::task::KIND)?;
    let change_requests = list(fleet_api::change_request::KIND)?;
    let grants = list(fleet_api::grant::KIND)?;
    Ok(attention(
        &tasks,
        &change_requests,
        &grants,
        SystemClock.now(),
    ))
}

fn event(change: &Change) -> Value {
    match change {
        Change::Raised(item) => json!({"type": "raised", "id": item.id, "item": item}),
        Change::Cleared(id) => json!({"type": "cleared", "id": id}),
    }
}

fn line(item: &Item) -> String {
    let mut wheres = item.act.commands.clone();
    wheres.extend(item.act.urls.iter().cloned());
    printable(&format!(
        "{}  {}  {}",
        item.id,
        item.summary,
        wheres.join(" | ")
    ))
    .replace('\n', "\n    ")
}

pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        if c.is_control() && !matches!(c, '\n' | '\t') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn event_line(e: &Value) -> String {
    match e["type"].as_str() {
        Some("raised") => match serde_json::from_value::<Item>(e["item"].clone()) {
            Ok(item) => format!("raised {}", line(&item)),
            Err(_) => printable(&format!("raised {}", e["id"].as_str().unwrap_or("?"))),
        },
        Some("cleared") => printable(&format!("cleared {}", e["id"].as_str().unwrap_or("?"))),
        _ => "synced".to_string(),
    }
}
