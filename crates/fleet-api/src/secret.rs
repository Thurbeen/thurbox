use serde::{Deserialize, Serialize};

pub const KIND: &str = "Secret";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretSpec {
    pub label: String,
    pub source: String,
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

impl SecretSpec {
    pub fn validate(&self) -> Result<(), String> {
        let texts = [
            ("label", Some(&self.label)),
            ("source", Some(&self.source)),
            ("item", Some(&self.item)),
            ("field", self.field.as_ref()),
        ];
        for (name, text) in texts {
            if text.is_some_and(|t| t.trim().is_empty() || t.contains(char::is_control)) {
                return Err(format!("spec.{name} must be one line of text"));
            }
        }
        Ok(())
    }
}
