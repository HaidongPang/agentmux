//! Embedded MCP App views built by the independent TypeScript project.
use agentmux_core::api::Operation;
use serde_json::{Value, json};

pub(super) const MIME: &str = "text/html;profile=mcp-app";

pub(super) struct App {
    uri: &'static str,
    name: &'static str,
    html: &'static str,
}

const SESSION: App = App {
    uri: "ui://agentmux/session.html",
    name: "AgentMux session",
    html: include_str!("../../../../mcp-app/dist/session.html"),
};
const WORK: App = App {
    uri: "ui://agentmux/work.html",
    name: "AgentMux Work",
    html: include_str!("../../../../mcp-app/dist/work.html"),
};

const APPS: &[App] = &[SESSION, WORK];

pub(super) fn for_operation(operation: Operation) -> Option<&'static str> {
    match operation {
        Operation::GetSession
        | Operation::CreateSession
        | Operation::ResumeSession
        | Operation::ListSessionEvents => Some(SESSION.uri),
        Operation::CreateWork
        | Operation::GetWork
        | Operation::UpdateWorkResult
        | Operation::CloseWork => Some(WORK.uri),
        _ => None,
    }
}

pub(super) fn list() -> Vec<Value> {
    APPS.iter()
        .map(|app| json!({"uri": app.uri, "name": app.name, "mimeType": MIME}))
        .collect()
}

pub(super) fn read(uri: &str) -> Option<Value> {
    APPS.iter().find(|app| app.uri == uri).map(|app| {
        json!({
            "uri": app.uri,
            "mimeType": MIME,
            "text": app.html,
            "_meta": {"ui": {"csp": {"connectDomains": [], "resourceDomains": []}}}
        })
    })
}
