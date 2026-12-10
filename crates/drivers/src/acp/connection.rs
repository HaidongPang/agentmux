use super::{Peer, backend};
use agentmux_core::{
    Fault, Result,
    driver::{
        AgentBackend, AgentEvent, CallbackId, InputDelivery, InteractionReply, PreparedCall,
        PreparedInput, Reply, Resume, StdioServer,
    },
};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct AcpConnection {
    pub(super) protocol: Box<dyn backend::SessionProtocol>,
    pub(super) peer: Peer,
}

fn callback_id(value: &Value) -> Result<CallbackId> {
    match value {
        Value::String(id) => Ok(CallbackId::String(id.clone())),
        Value::Number(id) if id.is_i64() || id.is_u64() => Ok(CallbackId::Number(id.clone())),
        _ => Err(Fault::invalid("invalid RPC id")),
    }
}

impl AcpConnection {
    fn prepare<T>(
        &self,
        request: backend::Request,
        decode: impl FnOnce(Value) -> T + Send + 'static,
    ) -> PreparedCall<T> {
        let peer = self.peer.clone();
        let id = peer.next_id();
        PreparedCall::new(id, request.method, async move {
            peer.request(id, request.method, request.params)
                .await
                .map(decode)
        })
    }

    pub(super) async fn event(&self, frame: Value) -> Result<Option<AgentEvent>> {
        let method = frame["method"].as_str().unwrap_or("");
        let params = &frame["params"];
        if let Some(wire) = frame.get("id") {
            let Some(kind) = self.protocol.interaction(method) else {
                self.peer
                    .answer(
                        wire.clone(),
                        Err(json!({"code":-32601,"message":"Unsupported client method"})),
                    )
                    .await?;
                return Ok(None);
            };
            let id = match callback_id(wire) {
                Ok(id) => id,
                Err(error) => {
                    self.peer
                        .answer(
                            wire.clone(),
                            Err(json!({"code":-32602,"message":error.message})),
                        )
                        .await?;
                    return Ok(None);
                }
            };
            return Ok(Some(AgentEvent::Interaction {
                id,
                kind,
                question: params.clone(),
            }));
        }
        match method {
            "$/cancel_request" => Ok(Some(AgentEvent::InteractionCancelled(callback_id(
                &params["requestId"],
            )?))),
            "session/update" => {
                Ok(self
                    .protocol
                    .update(params)?
                    .map(|update| AgentEvent::Update {
                        session: update.session.into(),
                        body: update.body,
                    }))
            }
            _ => Ok(None),
        }
    }
}

#[async_trait]
impl AgentBackend for AcpConnection {
    fn protocol_version(&self) -> u8 {
        self.protocol.protocol_version()
    }

    fn initialized(&self) -> &Value {
        self.protocol.initialized()
    }

    fn input_delivery(&self) -> InputDelivery {
        self.protocol.input_delivery()
    }

    fn supports_stdio_mcp(&self) -> bool {
        self.protocol.supports_stdio_mcp()
    }

    fn login(&self, method: &str) -> Result<PreparedCall<()>> {
        Ok(self.prepare(self.protocol.login(method)?, |_| ()))
    }

    fn open(&self, cwd: &Path, tools: Option<&StdioServer>) -> PreparedCall<Option<String>> {
        self.prepare(self.protocol.open(cwd, tools), |reply| {
            reply["sessionId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
    }

    fn resume(
        &self,
        session: &str,
        cwd: &Path,
        tools: Option<&StdioServer>,
        full: bool,
    ) -> Result<Resume> {
        let resume = self.protocol.resume(session, cwd, tools, full)?;
        Ok(Resume {
            call: self.prepare(resume.request, |_| ()),
            replaces_view: resume.replaces_view,
        })
    }

    fn defer_restore_updates(&self) -> Option<Box<dyn Send + '_>> {
        self.protocol
            .defer_restore_updates()
            .map(|guard| Box::new(guard) as Box<dyn Send>)
    }

    fn close(&self, session: &str) -> Option<PreparedCall<()>> {
        self.protocol
            .close(session)
            .map(|request| self.prepare(request, |_| ()))
    }

    fn validate_input(&self, session: &str, content: &[Value]) -> Result<()> {
        self.protocol.validate_input(session, content)
    }

    fn prepare_input(&self, session: &str, content: &[Value], key: &str) -> Result<PreparedInput> {
        let request = self.protocol.prompt(session, content, Some(key));
        self.protocol.validate_prompt(&request.params)?;
        Ok(match self.protocol.input_delivery() {
            InputDelivery::Journal => PreparedInput::Journal,
            InputDelivery::Receipt => PreparedInput::Receipt(self.prepare(request, |value| {
                value["messageId"].is_string().then_some(value)
            })),
        })
    }

    fn reserve_request_id(&self) -> i64 {
        self.peer.next_id()
    }

    fn start_turn(&self) {
        self.protocol.start_turn();
    }

    async fn run_queued_input(&self, id: i64, session: &str, content: &[Value]) -> Option<String> {
        let request = self.protocol.prompt(session, content, None);
        let reply: Reply = self.peer.request(id, request.method, request.params).await;
        backend::journal_stop_reason(reply)
    }

    async fn cancel(&self, session: &str) -> Result<()> {
        self.peer.cancel(session).await
    }

    async fn answer(&self, id: CallbackId, reply: InteractionReply) -> Result<()> {
        let wire = match id {
            CallbackId::String(id) => Value::String(id),
            CallbackId::Number(id) => Value::Number(id),
        };
        let reply = match reply {
            InteractionReply::Answer(value) => Ok(value),
            InteractionReply::Invalid(message) => Err(json!({"code":-32602,"message":message})),
        };
        self.peer.answer(wire, reply).await
    }

    async fn stop(&self) {
        self.peer.stop().await;
    }
}
