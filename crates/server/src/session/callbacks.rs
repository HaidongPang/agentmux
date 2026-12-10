use super::{Backends, Live};
use crate::contract::AnswerInteractionInput;
use agentmux_core::{
    Fault, Identity, Result,
    driver::{AgentBackend, AgentEvent, CallbackId, InteractionReply},
};
use serde_json::{Value, json};
use std::sync::Arc;
use url::Url;
pub(super) struct Callback {
    pub conn: String,
    backend: Arc<dyn AgentBackend>,
    id: CallbackId,
    kind: &'static str,
    question: Value,
}
fn cancelled(kind: &str) -> Value {
    if kind == "permission" {
        json!({"outcome":{"outcome":"cancelled"}})
    } else {
        json!({"action":"cancel"})
    }
}
fn validate_question(kind: &str, p: &Value) -> Result<()> {
    if kind == "permission" {
        if !p["sessionId"].is_string()
            || !p["options"]
                .as_array()
                .is_some_and(|v| !v.is_empty() && v.iter().all(|o| o["optionId"].is_string()))
        {
            return Err(Fault::invalid("invalid permission request"));
        }
        return Ok(());
    }
    if p.get("sessionId").is_some() == p.get("requestId").is_some() {
        return Err(Fault::invalid("elicitation requires exactly one scope"));
    }
    match p["mode"].as_str().unwrap_or("form") {
        "url" => {
            let url = Url::parse(p["url"].as_str().unwrap_or(""))
                .map_err(|_| Fault::invalid("invalid login URL"))?;
            if url.scheme() != "https" {
                return Err(Fault::invalid("external login requires HTTPS"));
            }
        }
        "form" => {
            let schema = &p["requestedSchema"];
            let props = schema["properties"]
                .as_object()
                .ok_or_else(|| Fault::invalid("invalid elicitation form"))?;
            if props.iter().any(|(key, v)| {
                let name = key.to_ascii_lowercase();
                ["password", "secret", "token", "credential", "api_key"]
                    .iter()
                    .any(|k| name.contains(k))
                    || matches!(v["format"].as_str(), Some("password" | "secret"))
                    || v["writeOnly"] == true
                    || !matches!(
                        v["type"].as_str(),
                        Some("string" | "boolean" | "number" | "integer" | "array")
                    )
            }) || schema.to_string().contains("\"$ref\"")
            {
                return Err(Fault::invalid("unsupported or sensitive elicitation form"));
            }
        }
        _ => return Err(Fault::invalid("unsupported elicitation mode")),
    }
    Ok(())
}
impl Backends {
    pub(super) async fn incoming(&self, l: &Arc<Live>, event: AgentEvent) -> Result<()> {
        match event {
            AgentEvent::Interaction {
                id: wire_id,
                kind,
                question: params,
            } => {
                let result: Result<()> = async {
                    validate_question(kind, &params)?;
                    let target = match (
                        l.binding.lock().await.native.clone(),
                        params["sessionId"].as_str(),
                    ) {
                        (Some(root), Some(actual)) if root != actual => self
                            .0
                            .store
                            .bound_session(l.conn.clone(), actual.into())
                            .await?
                            .ok_or_else(|| Fault::invalid("wrong callback session"))?,
                        _ => l.session.clone(),
                    };
                    let mut callbacks = self.0.callbacks.lock().await;
                    let id = self
                        .0
                        .store
                        .ask(
                            target,
                            l.conn.clone(),
                            wire_id.audit_key(),
                            kind.into(),
                            params.clone(),
                        )
                        .await?;
                    callbacks.insert(
                        id,
                        Callback {
                            conn: l.conn.clone(),
                            backend: l.backend.clone(),
                            id: wire_id.clone(),
                            kind,
                            question: params.clone(),
                        },
                    );
                    Ok(())
                }
                .await;
                if let Err(e) = result {
                    return l
                        .backend
                        .answer(wire_id, InteractionReply::Invalid(e.message))
                        .await;
                }
            }
            AgentEvent::InteractionCancelled(id) => {
                let mut callbacks = self.0.callbacks.lock().await;
                if let Some(i) = self
                    .0
                    .store
                    .withdraw(l.conn.clone(), id.audit_key())
                    .await?
                    && let Some(cb) = callbacks.remove(&i)
                {
                    drop(callbacks);
                    let written = cb
                        .backend
                        .answer(cb.id, InteractionReply::Answer(cancelled(cb.kind)))
                        .await
                        .is_ok();
                    self.0.store.settle_answer(i, written).await?;
                }
            }
            AgentEvent::Update {
                session,
                body: update,
            } => {
                let mut binding = l.binding.lock().await;
                if binding.native.as_deref() == Some(session.as_str()) {
                    self.0
                        .store
                        .observe(
                            l.session.clone(),
                            l.conn.clone(),
                            update,
                            l.backend.protocol_version(),
                        )
                        .await?;
                } else if binding.native.is_none() {
                    if binding.early.len() >= 256 {
                        return Err(Fault::internal("too many updates before session/new reply"));
                    }
                    binding.early.push((session, update));
                } else if let Some(target) =
                    self.0.store.bound_session(l.conn.clone(), session).await?
                {
                    self.0
                        .store
                        .observe(target, l.conn.clone(), update, l.backend.protocol_version())
                        .await?;
                }
            }
        }
        Ok(())
    }
    pub async fn answer(&self, v: AnswerInteractionInput, actor: Identity) -> Result<Value> {
        let mut callbacks = self.0.callbacks.lock().await;
        let cb = callbacks
            .get(&v.interaction_id)
            .ok_or_else(|| Fault::conflict("interaction expired or already answered"))?;
        let answer = if cb.kind == "permission" {
            let choice = v
                .option
                .as_deref()
                .ok_or_else(|| Fault::invalid("select an offered option"))?;
            if !cb.question["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["optionId"] == choice)
            {
                return Err(Fault::invalid("unknown permission option"));
            }
            json!({"outcome":{"outcome":"selected","optionId":choice}})
        } else {
            match v.option.as_deref().unwrap_or("accept") {
                action @ ("decline" | "cancel") => json!({"action":action}),
                "accept" if cb.question["mode"] == "url" => json!({"action":"accept"}),
                "accept" => {
                    let data = v.data.unwrap_or_else(|| json!({}));
                    let schema = &cb.question["requestedSchema"];
                    let props = schema["properties"].as_object().unwrap();
                    if !data
                        .as_object()
                        .is_some_and(|map| map.keys().all(|k| props.contains_key(k)))
                        || !jsonschema::validator_for(schema).is_ok_and(|v| v.is_valid(&data))
                    {
                        return Err(Fault::invalid("answer does not match requested form"));
                    }
                    json!({"action":"accept","content":data})
                }
                _ => return Err(Fault::invalid("expected accept, decline, or cancel")),
            }
        };
        self.0
            .store
            .select_answer(v.interaction_id.clone(), answer.clone(), actor)
            .await?;
        let cb = callbacks
            .remove(&v.interaction_id)
            .expect("selected callback");
        drop(callbacks);
        let written = cb
            .backend
            .answer(cb.id, InteractionReply::Answer(answer))
            .await
            .is_ok();
        self.0
            .store
            .settle_answer(v.interaction_id.clone(), written)
            .await?;
        Ok(json!({"interactionId":v.interaction_id,"status":if written{"written"}else{"unknown"}}))
    }
}
