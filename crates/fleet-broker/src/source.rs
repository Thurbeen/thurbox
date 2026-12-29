use std::fmt;

use zeroize::Zeroizing;

use crate::SHORTEST_VALUE;
use crate::wire::{SourceReport, SourceState};

#[derive(Clone)]
pub struct Value(Zeroizing<String>);

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Value(..)")
    }
}

impl Value {
    pub fn new(text: Zeroizing<String>) -> Result<Value, String> {
        if text.len() < SHORTEST_VALUE {
            return Err(format!(
                "a secret needs at least {SHORTEST_VALUE} characters: the broker could not tell a shorter one from other text in an answer"
            ));
        }
        if !text.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(
                "the secret holds a space, a line break or a character that a header cannot carry"
                    .into(),
            );
        }
        Ok(Value(text))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    Locked,
    Setup(String),
    Unknown(String),
}

pub trait Source: Send + Sync {
    fn name(&self) -> &'static str;
    fn state(&self) -> (SourceState, Option<String>);
    fn read(&self, item: &str, field: Option<&str>) -> Result<Value, SourceError>;
    fn save(&self, item: &str, label: &str, value: &Value) -> Result<(), SourceError>;
    fn unlock(&self) -> Result<(), SourceError>;

    fn report(&self) -> SourceReport {
        let (state, message) = self.state();
        SourceReport {
            source: self.name().into(),
            state,
            message,
        }
    }

    fn explain(&self, error: SourceError) -> String {
        let name = self.name();
        match error {
            SourceError::Locked => {
                format!("{name} is locked; a person opens it with `fleet secret unlock {name}`")
            }
            SourceError::Setup(why) => why,
            SourceError::Unknown(why) => format!("{name} gave no answer: {why}"),
        }
    }
}
