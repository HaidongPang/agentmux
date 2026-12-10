//! The shared MCP frontend used by the daemon and the standalone relay.
mod app;
mod auth;
pub use auth::protect_mcp;
mod http;
mod server;

pub(crate) use agentmux_core::management::MEMBER_TOKEN_ENV;
pub(crate) use http::relay;
pub use server::McpServer;
