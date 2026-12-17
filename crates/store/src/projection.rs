//! Materialize ACP partial updates while preserving their original events.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};

pub(super) fn entity(update: &Value) -> Option<(&'static str, String)> {
    let kind = update["sessionUpdate"].as_str()?;
    let field = |name: &str| update[name].as_str();
    let (class, key) = match kind {
        "state_update" => ("foreground", Some("state")),
        "user_message"
        | "agent_message"
        | "agent_thought"
        | "session_message"
        | "agent_message_chunk"
        | "user_message_chunk"
        | "agent_thought_chunk"
        | "session_message_chunk" => ("message", field("messageId")),
        "tool_call" | "tool_call_update" | "tool_call_content_chunk" => {
            ("tool", field("toolCallId"))
        }
        "terminal_update" | "terminal_output_chunk" => ("terminal", field("terminalId")),
        "subagent_update" => ("child", field("sessionId")),
        "plan_update" => (
            "plan",
            update.pointer("/plan/planId").and_then(Value::as_str),
        ),
        "plan_removed" => ("plan", field("planId")),
        "plan" => ("plan", Some("plan")),
        "usage_update" => ("usage", Some("usage")),
        "session_info_update" => ("info", Some("info")),
        "config_option_update" => ("config", Some("config")),
        "available_commands_update" => ("commands", Some("commands")),
        _ => return None,
    };
    Some((class, key?.into()))
}
/// ACP metadata is a top-level patch. A null member removes just that key.
fn metadata(previous: &mut Value, new: &Value) {
    if new.is_null() {
        previous.as_object_mut().unwrap().remove("_meta");
        return;
    }
    if let Some(entries) = new.as_object() {
        let mut merged = previous
            .get_mut("_meta")
            .and_then(Value::as_object_mut)
            .map(std::mem::take)
            .unwrap_or_default();
        for (k, v) in entries {
            if v.is_null() {
                merged.remove(k);
            } else {
                merged.insert(k.clone(), v.clone());
            }
        }
        previous["_meta"] = Value::Object(merged);
    }
}
pub(super) fn project(mut previous: Value, update: &Value) -> Value {
    let kind = update["sessionUpdate"].as_str().unwrap_or("");
    if kind == "state_update" {
        return update.clone();
    }
    if !previous.is_object() {
        previous = Value::Object(Map::new());
    }
    for (k, v) in update.as_object().into_iter().flatten() {
        match k.as_str() {
            "_meta" => metadata(&mut previous, v),
            "content" if kind.ends_with("_chunk") => {
                if !previous["content"].is_array() {
                    previous["content"] = json!([]);
                }
                previous["content"].as_array_mut().unwrap().push(v.clone());
            }
            "data" if kind == "terminal_output_chunk" => {
                let prior = previous
                    .pointer("/output/data")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if let (Ok(mut data), Some(Ok(chunk))) = (
                    STANDARD.decode(prior),
                    v.as_str().map(|s| STANDARD.decode(s)),
                ) {
                    data.extend(chunk);
                    previous["output"] = json!({"data":STANDARD.encode(data)});
                }
            }
            _ => previous[k] = v.clone(),
        }
    }
    if let Some(family) = kind.strip_suffix("_chunk") {
        previous["sessionUpdate"] = json!(family);
    }
    previous
}
