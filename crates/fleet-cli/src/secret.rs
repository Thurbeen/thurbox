use std::collections::BTreeSet;
use std::io::{IsTerminal, Read};

use fleet_api::secret::{self, SecretSpec};
use fleet_api::secret_text::SecretText;
use fleet_api::validate::typed;
use fleet_api::{API_VERSION, Object, Observation, Store, StoreError};
use fleet_broker::{BrokerError, Client, KEYRING, SaveItem};
use fleet_manager::{apply, refuse_new_secrets};
use serde_json::json;
use zeroize::Zeroizing;

use crate::grant::only_a_person;
use crate::{Failure, SecretCommand, fail, print_json};

const ITEMS_OF_FLEET: &str = "fleet";

pub fn cmd_secret(
    store: &dyn Store,
    broker: &Client,
    command: SecretCommand,
) -> Result<(), Failure> {
    match command {
        SecretCommand::Add { name, label } => add(store, broker, &name, label),
        SecretCommand::Sources { json } => sources(broker, json),
        SecretCommand::Unlock { source } => {
            only_a_person("fleet secret unlock")?;
            broker.unlock(&source).map_err(failure)?;
            println!("{source} is open; what waited for it goes on");
            Ok(())
        }
    }
}

fn add(
    store: &dyn Store,
    broker: &Client,
    name: &str,
    label: Option<String>,
) -> Result<(), Failure> {
    only_a_person("fleet secret add")?;
    let stored = match store.get(secret::KIND, name) {
        Observation::Known(stored) => stored,
        Observation::Unknown { why } => return Err(StoreError::Unknown(why).into()),
    };
    let labels = stored.as_ref().map(|s| s.metadata.labels.clone());
    let owners = stored.as_ref().map(|s| s.metadata.owner_references.clone());
    let before: Option<SecretSpec> = stored.map(|s| typed(secret::KIND, &s.spec)).transpose()?;
    if let Some(before) = before.as_ref().filter(|s| s.source != KEYRING) {
        return Err(fail(format!(
            "Secret/{name} is kept in {}; change its value there, or choose another name",
            before.source
        )));
    }
    let item = before
        .as_ref()
        .map_or_else(|| format!("{ITEMS_OF_FLEET}/{name}"), |s| s.item.clone());
    let label = label
        .or(before.map(|s| s.label))
        .unwrap_or_else(|| name.to_string());
    let mut made: Object = serde_json::from_value(json!({
        "apiVersion": API_VERSION,
        "kind": secret::KIND,
        "metadata": {"name": name},
        "spec": {"label": label, "source": KEYRING, "item": item},
    }))
    .map_err(|e| fail(e.to_string()))?;
    made.metadata.labels = labels.unwrap_or_default();
    made.metadata.owner_references = owners.unwrap_or_default();
    refuse_new_secrets(store, &made, name, SecretText::Refuse)?;
    store.validate(&made)?;
    let value = typed_value(name)?;
    broker
        .save(SaveItem {
            source: KEYRING.into(),
            item: item.clone(),
            label,
            value: value.to_string(),
        })
        .map_err(failure)?;
    let (no_ready_policies, create_only) = (BTreeSet::new(), false);
    apply(
        store,
        made,
        &no_ready_policies,
        create_only,
        SecretText::Refuse,
    )?;
    println!("Secret/{name} is in your keyring as {item}; Fleet keeps the name only");
    Ok(())
}

fn typed_value(name: &str) -> Result<Zeroizing<String>, Failure> {
    let read = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(format!("Value of {name} (not shown): "))
    } else {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).map(|_| text)
    };
    let text = Zeroizing::new(read.map_err(|e| fail(format!("could not read the value: {e}")))?);
    Ok(Zeroizing::new(
        text.trim_end_matches(['\r', '\n']).to_string(),
    ))
}

fn sources(broker: &Client, json_out: bool) -> Result<(), Failure> {
    let sources = broker.sources().map_err(failure)?;
    if json_out {
        print_json(&json!(sources));
        return Ok(());
    }
    for source in sources {
        let message = source.message.map_or(String::new(), |m| format!("  {m}"));
        println!("{}  {}{message}", source.source, source.state.words());
    }
    Ok(())
}

pub fn failure(error: BrokerError) -> Failure {
    fail(error.to_string())
}
