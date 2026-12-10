//! The normalized project event accepted from callers and source adapters.
use crate::{Fault, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectEvent {
    pub source: String,
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub subject: String,
    pub time: Option<String>,
    #[serde(default)]
    pub data: Value,
}

impl ProjectEvent {
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("source", &self.source),
            ("id", &self.id),
            ("type", &self.event_type),
            ("subject", &self.subject),
        ] {
            if value.trim().is_empty() || value.chars().count() > 255 {
                return Err(Fault::invalid(format!(
                    "event {name} must contain 1 to 255 characters"
                )));
            }
        }
        Ok(())
    }
}
