use std::collections::HashMap;

use secret_service::blocking::{Collection, Item, SecretService};
use secret_service::{EncryptionType, Error};
use zeroize::Zeroizing;

use crate::KEYRING;
use crate::source::{Source, SourceError, Value};
use crate::wire::SourceState;

const CONTENT_TYPE: &str = "text/plain";
const NO_KEYRING: &str = "this session has no keyring: no program answers as the Secret Service. Install and start one, such as GNOME Keyring, KWallet or KeePassXC";
const NO_COLLECTION: &str =
    "the keyring has no default collection. Open your keyring program once and make one";

#[derive(Debug)]
pub struct Keyring;

fn failed(error: Error) -> SourceError {
    match error {
        Error::Locked | Error::Prompt => SourceError::Locked,
        Error::Unavailable => SourceError::Setup(NO_KEYRING.into()),
        Error::NoResult => SourceError::Setup(NO_COLLECTION.into()),
        other if nobody_answers(&other) => SourceError::Setup(NO_KEYRING.into()),
        other => SourceError::Unknown(other.to_string()),
    }
}

fn nobody_answers(error: &Error) -> bool {
    let text = error.to_string();
    text.contains("ServiceUnknown") || text.contains("NameHasNoOwner")
}

fn connect<'a>() -> Result<SecretService<'a>, SourceError> {
    SecretService::connect(EncryptionType::Dh).map_err(failed)
}

fn attributes(item: &str) -> Result<HashMap<&str, &str>, SourceError> {
    match item.split_once('/') {
        Some((service, user)) if !service.is_empty() && !user.is_empty() => {
            Ok(HashMap::from([("service", service), ("username", user)]))
        }
        _ => Err(SourceError::Setup(format!(
            "{item}: an item of the keyring is SERVICE/USERNAME, such as fleet/shop-token"
        ))),
    }
}

fn open_collection<'a>(service: &'a SecretService<'a>) -> Result<Collection<'a>, SourceError> {
    let collection = service.get_default_collection().map_err(failed)?;
    if collection.is_locked().map_err(failed)? {
        return Err(SourceError::Locked);
    }
    Ok(collection)
}

fn find<'a>(service: &'a SecretService<'a>, item: &str) -> Result<Option<Item<'a>>, SourceError> {
    let mut found = service.search_items(attributes(item)?).map_err(failed)?;
    if found.unlocked.len() > 1 {
        return Err(SourceError::Setup(format!(
            "the keyring has several items {item}; keep one"
        )));
    }
    if found.unlocked.is_empty() && !found.locked.is_empty() {
        open_collection(service)?;
        return Err(SourceError::Setup(format!(
            "{item} is in a locked collection that is not the default one. Unlock that collection in your keyring program"
        )));
    }
    Ok(found.unlocked.pop())
}

impl Source for Keyring {
    fn name(&self) -> &'static str {
        KEYRING
    }

    fn state(&self) -> (SourceState, Option<String>) {
        let opened = connect().and_then(|service| open_collection(&service).map(|_| ()));
        match opened {
            Ok(()) => (SourceState::Ready, None),
            Err(SourceError::Locked) => (SourceState::Locked, None),
            Err(SourceError::Setup(why)) => (SourceState::NotSetUp, Some(why)),
            Err(SourceError::Unknown(why)) => (SourceState::Unknown, Some(why)),
        }
    }

    fn read(&self, item: &str, _field: Option<&str>) -> Result<Value, SourceError> {
        let service = connect()?;
        let found = find(&service, item)?
            .ok_or_else(|| SourceError::Setup(format!("the keyring has no item {item}")))?;
        let bytes = Zeroizing::new(found.get_secret().map_err(failed)?);
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| SourceError::Setup(format!("{item} is not text")))?;
        Value::new(Zeroizing::new(text.trim_end().to_string()))
            .map_err(|why| SourceError::Setup(format!("{item}: {why}")))
    }

    fn save(&self, item: &str, label: &str, value: &Value) -> Result<(), SourceError> {
        let service = connect()?;
        if let Some(old) = find(&service, item)? {
            old.set_label(label).map_err(failed)?;
            return old
                .set_secret(value.expose().as_bytes(), CONTENT_TYPE)
                .map_err(failed);
        }
        let replace_an_old_value = true;
        open_collection(&service)?
            .create_item(
                label,
                attributes(item)?,
                value.expose().as_bytes(),
                replace_an_old_value,
                CONTENT_TYPE,
            )
            .map(|_| ())
            .map_err(failed)
    }

    fn unlock(&self) -> Result<(), SourceError> {
        let service = connect()?;
        let collection = service.get_default_collection().map_err(failed)?;
        collection.unlock().map_err(failed)?;
        if collection.is_locked().map_err(failed)? {
            return Err(SourceError::Locked);
        }
        Ok(())
    }
}
