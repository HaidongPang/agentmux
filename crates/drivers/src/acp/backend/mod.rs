//! Session behavior selected once, after the ACP handshake.
mod v1;
mod v2;

use agentmux_core::driver::{InputDelivery, StdioServer};
use agentmux_core::{Fault, Result};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub use v1::journal_stop_reason;

pub struct Request {
    pub method: &'static str,
    pub params: Value,
}

impl Request {
    fn new(method: &'static str, params: Value) -> Self {
        Self { method, params }
    }
}

pub struct Resume {
    pub request: Request,
    pub replaces_view: bool,
}

pub struct SessionUpdate<'a> {
    pub session: &'a str,
    pub body: Value,
}

pub struct DeferredUpdates<'a>(&'a AtomicBool);

impl<'a> DeferredUpdates<'a> {
    fn start(active: &'a AtomicBool) -> Self {
        active.store(true, Ordering::Release);
        Self(active)
    }
}

impl Drop for DeferredUpdates<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub trait SessionProtocol: Send + Sync {
    fn protocol_version(&self) -> u8;
    fn initialized(&self) -> &Value;
    fn input_delivery(&self) -> InputDelivery;
    fn prompt_capabilities(&self) -> &Value;
    fn supports_stdio_mcp(&self) -> bool;
    fn mcp_server(&self, server: &StdioServer) -> Value;
    fn login_method(&self) -> &'static str;
    fn prompt(&self, session: &str, content: &[Value], key: Option<&str>) -> Request;
    fn validate_prompt(&self, params: &Value) -> Result<()>;
    fn resume(
        &self,
        session: &str,
        cwd: &Path,
        server: Option<&StdioServer>,
        full: bool,
    ) -> Result<Resume>;

    fn login(&self, method: &str) -> Result<Request> {
        let supported = self.initialized()["authMethods"]
            .as_array()
            .and_then(|methods| {
                methods
                    .iter()
                    .find(|m| m["methodId"] == method || m["id"] == method)
            });
        if supported.is_none_or(|m| m["type"] == "terminal") {
            return Err(Fault::invalid("configured agent login method unavailable"));
        }
        Ok(Request::new(
            self.login_method(),
            json!({"methodId":method}),
        ))
    }

    fn open(&self, cwd: &Path, server: Option<&StdioServer>) -> Request {
        let servers = server.map(|server| self.mcp_server(server));
        Request::new(
            "session/new",
            json!({"cwd":cwd,"mcpServers":servers.into_iter().collect::<Vec<_>>()}),
        )
    }

    fn validate_input(&self, session: &str, content: &[Value]) -> Result<()> {
        let request = self.prompt(session, content, None);
        self.validate_prompt(&request.params)?;
        let capabilities = self.prompt_capabilities();
        for block in content {
            let capability = match block["type"].as_str() {
                Some("image") => "image",
                Some("audio") => "audio",
                Some("resource") => "embeddedContext",
                _ => continue,
            };
            if capabilities
                .get(capability)
                .is_none_or(|value| !(value.is_object() || value == true))
            {
                return Err(Fault::invalid(format!(
                    "agent does not support {capability} inputs"
                )));
            }
        }
        Ok(())
    }

    fn close(&self, _session: &str) -> Option<Request> {
        None
    }

    fn interaction(&self, method: &str) -> Option<&'static str> {
        (method == "session/request_permission").then_some("permission")
    }

    fn defer_restore_updates(&self) -> Option<DeferredUpdates<'_>> {
        None
    }

    fn start_turn(&self) {}

    fn update<'a>(&self, params: &'a Value) -> Result<Option<SessionUpdate<'a>>> {
        decode_update(params).map(Some)
    }
}

pub(crate) fn negotiated(version: u8, info: Value) -> Box<dyn SessionProtocol> {
    match version {
        1 => Box::new(v1::V1::new(info)),
        2 => Box::new(v2::V2(info)),
        _ => unreachable!("the ACP connector only offers v1 and v2"),
    }
}

fn decode_update(params: &Value) -> Result<SessionUpdate<'_>> {
    let session = params["sessionId"]
        .as_str()
        .ok_or_else(|| Fault::invalid("update missing sessionId"))?;
    let body = params["update"].clone();
    if !body.is_object() {
        return Err(Fault::invalid("invalid session update"));
    }
    Ok(SessionUpdate { session, body })
}

fn stdio(server: &StdioServer) -> Value {
    let env: Vec<_> = server
        .env
        .iter()
        .map(|(name, value)| json!({"name":name,"value":value}))
        .collect();
    json!({"name":server.name,"command":server.command,"args":server.args,"env":env})
}

pub(super) fn validate<T: serde::de::DeserializeOwned>(params: &Value) -> Result<()> {
    serde_json::from_value::<T>(params.clone())
        .map(|_| ())
        .map_err(|error| Fault::invalid(format!("invalid ACP prompt: {error}")))
}
