//! Translate legacy ACP sessions to the daemon's common session operations.
use super::{
    DeferredUpdates, InputDelivery, Request, Resume, SessionProtocol, SessionUpdate, StdioServer,
    decode_update, stdio,
};
use agent_client_protocol_schema::v1::PromptRequest;
use agentmux_core::driver::RequestError;
use agentmux_core::{Fault, Result, id};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct V1 {
    info: Value,
    restoring: AtomicBool,
    chunk_ids: Mutex<HashMap<String, String>>,
}

impl V1 {
    pub(super) fn new(info: Value) -> Self {
        Self {
            info,
            restoring: Default::default(),
            chunk_ids: Default::default(),
        }
    }
}

impl SessionProtocol for V1 {
    fn protocol_version(&self) -> u8 {
        1
    }
    fn initialized(&self) -> &Value {
        &self.info
    }
    fn input_delivery(&self) -> InputDelivery {
        InputDelivery::Journal
    }
    fn prompt_capabilities(&self) -> &Value {
        &self.info["agentCapabilities"]["promptCapabilities"]
    }
    fn supports_stdio_mcp(&self) -> bool {
        true
    }
    fn mcp_server(&self, server: &StdioServer) -> Value {
        stdio(server)
    }
    fn login_method(&self) -> &'static str {
        "authenticate"
    }

    fn prompt(&self, session: &str, content: &[Value], _: Option<&str>) -> Request {
        Request::new(
            "session/prompt",
            json!({"sessionId":session,"prompt":content}),
        )
    }

    fn validate_prompt(&self, params: &Value) -> Result<()> {
        super::validate::<PromptRequest>(params)
    }

    fn resume(
        &self,
        session: &str,
        cwd: &Path,
        server: Option<&StdioServer>,
        _: bool,
    ) -> Result<Resume> {
        if self.info["agentCapabilities"]["loadSession"] != true {
            return Err(Fault::conflict(
                "this agent cannot restore its original context",
            ));
        }
        let servers: Vec<_> = server.into_iter().map(stdio).collect();
        Ok(Resume {
            request: Request::new(
                "session/load",
                json!({"sessionId":session,"cwd":cwd,"mcpServers":servers}),
            ),
            replaces_view: false,
        })
    }

    fn defer_restore_updates(&self) -> Option<DeferredUpdates<'_>> {
        Some(DeferredUpdates::start(&self.restoring))
    }

    fn start_turn(&self) {
        self.chunk_ids.lock().unwrap().clear();
    }

    fn update<'a>(&self, params: &'a Value) -> Result<Option<SessionUpdate<'a>>> {
        if self.restoring.load(Ordering::Acquire) {
            return Ok(None);
        }
        let mut update = decode_update(params)?;
        if let Some(kind) = update.body["sessionUpdate"].as_str()
            && kind.ends_with("_chunk")
            && update.body["messageId"].is_null()
        {
            let key = self
                .chunk_ids
                .lock()
                .unwrap()
                .entry(kind.to_owned())
                .or_insert_with(id)
                .clone();
            update.body["messageId"] = json!(key);
        }
        Ok(Some(update))
    }
}

pub fn journal_stop_reason(reply: std::result::Result<Value, RequestError>) -> Option<String> {
    match reply {
        Ok(value) => value["stopReason"].as_str().map(str::to_owned),
        Err(RequestError::Rejected(_)) => Some("refused".into()),
        Err(RequestError::Lost) => None,
    }
}
