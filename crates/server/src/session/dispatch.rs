use super::{Backends, Live};
use crate::contract::CreateSessionSubmissionInput;
use agentmux_core::{
    Control, Fault, Identity, Result,
    driver::{PreparedInput, RequestError},
};
use serde_json::{Value, json};
use std::sync::Arc;

impl Backends {
    pub async fn validate_input(&self, input: &CreateSessionSubmissionInput) -> Result<()> {
        if let Ok(live) = self.live(&input.session_id).await {
            live.backend
                .validate_input(&input.session_id, &input.content)?;
        }
        Ok(())
    }
    pub async fn send(&self, input: CreateSessionSubmissionInput, op: String) -> Result<()> {
        let l = self.live(&input.session_id).await?;
        let native = l
            .binding
            .lock()
            .await
            .native
            .clone()
            .ok_or_else(|| Fault::conflict("session is opening"))?;
        let prepared = match l
            .backend
            .prepare_input(&native, &input.content, &input.request_key)
        {
            Ok(prepared) => prepared,
            Err(error) => {
                self.0
                    .store
                    .finish(op, "rejected", json!({"reason":error.message}))
                    .await?;
                return Err(error);
            }
        };
        if let PreparedInput::Receipt(prompt) = prepared {
            // Registration survives a client disconnect; the daemon owns dispatch.
            let this = self.clone();
            tokio::spawn(async move {
                let result = this.exchange(&l, Some(op.clone()), prompt).await;
                let Ok(exchange) = result else { return };
                let (phase, status, result) = match exchange.reply {
                    Ok(Some(value)) => ("replied", "accepted", value),
                    Err(RequestError::Rejected(error)) => ("rejected", "rejected", error),
                    Ok(None) => (
                        "replied",
                        "unknown",
                        json!({"reason":"no messageId in prompt reply"}),
                    ),
                    Err(RequestError::Lost) => {
                        ("unknown", "unknown", json!({"reason":"prompt reply lost"}))
                    }
                };
                if let Err(e) = this
                    .0
                    .store
                    .settle_operation(op, exchange.attempt, phase, status, result)
                    .await
                {
                    tracing::error!(error=%e,"could not record prompt result");
                }
            });
        } else {
            self.journal_worker(l, native);
        }
        Ok(())
    }
    pub(super) fn journal_worker(&self, l: Arc<Live>, native: String) {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                let id = l.backend.reserve_request_id();
                let head = {
                    let _guard = l.control.lock().await;
                    this.0
                        .store
                        .take_legacy(l.session.clone(), l.conn.clone(), id.to_string())
                        .await
                };
                let Ok(Some(head)) = head else { break };
                l.backend.start_turn();
                let state = |v: &str| json!({"sessionUpdate":"state_update","state":v});
                let _ = this
                    .0
                    .store
                    .observe(
                        l.session.clone(),
                        l.conn.clone(),
                        state("running"),
                        l.backend.protocol_version(),
                    )
                    .await;
                let reason = l.backend.run_queued_input(id, &native, &head.content).await;
                if this
                    .0
                    .store
                    .settled_legacy(l.session.clone(), head.ordinal, reason.clone())
                    .await
                    .is_err()
                {
                    break;
                }
                let Some(reason) = reason else { break };
                let mut idle = state("idle");
                idle["stopReason"] = json!(reason);
                let _ = this
                    .0
                    .store
                    .observe(
                        l.session.clone(),
                        l.conn.clone(),
                        idle,
                        l.backend.protocol_version(),
                    )
                    .await;
            }
        });
    }
    pub async fn control(
        &self,
        s: String,
        target: Control,
        kind: &'static str,
        actor: Identity,
    ) -> Result<Value> {
        let (l, native) = match self.0.store.child_target(s.clone()).await? {
            Some((root, native, true)) if kind == "cancel" => (self.live(&root).await?, native),
            Some(_) => return Err(Fault::conflict("child did not advertise this control")),
            None => {
                let l = self.live(&s).await?;
                let native = l
                    .binding
                    .lock()
                    .await
                    .native
                    .clone()
                    .ok_or_else(|| Fault::conflict("session is opening"))?;
                (l, native)
            }
        };
        if l.conn != target.connection_id {
            return Err(Fault::conflict("connection changed; refresh the session"));
        }
        let guard = l.control.lock().await;
        let remote_close = if kind == "close" {
            l.backend.close(&native)
        } else {
            None
        };
        let close_rpc_id = remote_close.as_ref().map(|call| call.id);
        let (operation, attempt) = self
            .0
            .store
            .claim_control(s.clone(), kind, target, actor, close_rpc_id)
            .await?;
        if kind == "cancel" {
            let sent = l.backend.cancel(&native).await.is_ok();
            drop(guard);
            self.0
                .store
                .settle_operation(
                    operation.clone(),
                    attempt,
                    if sent { "written" } else { "unknown" },
                    if sent { "sent" } else { "unknown" },
                    json!({"notificationWritten":sent}),
                )
                .await?;
        } else {
            drop(guard);
            if let Some(call) = remote_close {
                let reply = call.send().await;
                if let Err(error) = reply {
                    let (status, body) = match error {
                        RequestError::Lost => ("unknown", json!({"reason":"close reply lost"})),
                        RequestError::Rejected(e) => ("rejected", e),
                    };
                    self.0
                        .store
                        .refuse_close(s, l.conn.clone(), operation.clone(), attempt, status, body)
                        .await?;
                    return self.0.store.operation(operation).await;
                }
                self.0
                    .store
                    .close_session(s, l.conn.clone(), operation.clone(), attempt, "replied")
                    .await?;
                l.backend.stop().await;
            } else {
                l.backend.stop().await;
                self.0
                    .store
                    .close_session(
                        s,
                        l.conn.clone(),
                        operation.clone(),
                        attempt,
                        "process_exited",
                    )
                    .await?;
            }
        }
        self.0.store.operation(operation).await
    }
}
