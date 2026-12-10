//! Native ACP session requests and capabilities.
use super::{InputDelivery, Request, Resume, SessionProtocol, StdioServer, stdio};
use agent_client_protocol_schema::v2::PromptRequest;
use agentmux_core::Result;
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct V2(pub(super) Value);

impl SessionProtocol for V2 {
    fn protocol_version(&self) -> u8 {
        2
    }
    fn initialized(&self) -> &Value {
        &self.0
    }
    fn input_delivery(&self) -> InputDelivery {
        InputDelivery::Receipt
    }
    fn prompt_capabilities(&self) -> &Value {
        &self.0["capabilities"]["session"]["prompt"]
    }
    fn supports_stdio_mcp(&self) -> bool {
        self.0
            .pointer("/capabilities/session/mcp/stdio")
            .is_some_and(Value::is_object)
    }
    fn mcp_server(&self, server: &StdioServer) -> Value {
        let mut value = stdio(server);
        value["type"] = json!("stdio");
        value
    }
    fn login_method(&self) -> &'static str {
        "auth/login"
    }

    fn prompt(&self, session: &str, content: &[Value], key: Option<&str>) -> Request {
        let mut params = json!({"sessionId":session,"prompt":content});
        if let Some(key) = key {
            params["idempotencyKey"] = json!(key);
        }
        Request::new("session/prompt", params)
    }

    fn validate_prompt(&self, params: &Value) -> Result<()> {
        super::validate::<PromptRequest>(params)
    }

    fn resume(
        &self,
        session: &str,
        cwd: &Path,
        server: Option<&StdioServer>,
        full: bool,
    ) -> Result<Resume> {
        let servers: Vec<_> = server
            .into_iter()
            .map(|server| self.mcp_server(server))
            .collect();
        let mut params = json!({"sessionId":session,"cwd":cwd,"mcpServers":servers});
        if full {
            params["replayFrom"] = json!({"type":"start"});
        }
        Ok(Resume {
            request: Request::new("session/resume", params),
            replaces_view: full,
        })
    }

    fn close(&self, session: &str) -> Option<Request> {
        Some(Request::new("session/close", json!({"sessionId":session})))
    }

    fn interaction(&self, method: &str) -> Option<&'static str> {
        match method {
            "session/request_permission" => Some("permission"),
            "elicitation/create" => Some("elicitation"),
            _ => None,
        }
    }
}
