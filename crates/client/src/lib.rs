//! CLI and MCP frontends backed by the management interface.
mod cli;
pub mod config;
pub mod mcp;
mod remote;

use agentmux_core::{api as contract, management};

pub use cli::{ClientCommand, DaemonOptions, Invocation, Options};

pub async fn shutdown() {
    let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate());
    if let Ok(mut sig) = terminate {
        tokio::select! {_=sig.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
    } else {
        let _ = tokio::signal::ctrl_c().await;
    }
}
