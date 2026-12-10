use super::{McpServer, auth};
use crate::{
    config::{self, Mcp},
    management::Endpoint,
    shutdown,
};
use anyhow::{Result, ensure};
use axum::Router;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use std::sync::Arc;
use tokio::net::TcpListener;
use url::Url;

impl McpServer {
    pub fn http(self, url: &Url, settings: &crate::config::Mcp) -> anyhow::Result<Router> {
        let host = url
            .host_str()
            .unwrap_or("localhost")
            .trim_matches(['[', ']'])
            .to_owned();
        let mut hosts = vec![host.clone()];
        if host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_unspecified())
        {
            hosts.extend(
                if_addrs::get_if_addrs()?
                    .into_iter()
                    .map(|iface| iface.ip().to_string()),
            );
            hosts.push("localhost".into());
        }
        hosts.extend(settings.allowed_hosts.iter().cloned());
        let mut origins = vec![url.origin().ascii_serialization()];
        for origin in &settings.allowed_origins {
            anyhow::ensure!(
                matches!(origin.scheme(), "http" | "https")
                    && origin.host().is_some()
                    && origin.path() == "/"
                    && origin.query().is_none()
                    && origin.fragment().is_none()
                    && origin.username().is_empty()
                    && origin.password().is_none(),
                "mcp.allowed_origins must contain exact HTTP(S) origins"
            );
            origins.push(origin.origin().ascii_serialization());
        }
        let headers = origins
            .iter()
            .map(|o| o.parse::<axum::http::HeaderValue>())
            .collect::<Result<Vec<_>, _>>()?;
        let cors = tower_http::cors::CorsLayer::new()
            .allow_origin(headers)
            .allow_methods([
                axum::http::Method::GET,
                axum::http::Method::POST,
                axum::http::Method::DELETE,
            ])
            .allow_headers(tower_http::cors::AllowHeaders::mirror_request())
            .expose_headers(
                [
                    "mcp-session-id",
                    "mcp-protocol-version",
                    "www-authenticate",
                    "agentmux-server-version",
                ]
                .map(axum::http::HeaderName::from_static),
            );
        let config = StreamableHttpServerConfig::default()
            .with_allowed_hosts(hosts)
            .with_allowed_origins(origins)
            .with_max_request_body_bytes(4 * 1024 * 1024);
        Ok(Router::new()
            .nest_service(
                "/mcp",
                StreamableHttpService::new(
                    move || Ok(self.clone()),
                    Arc::new(LocalSessionManager::default()),
                    config,
                ),
            )
            .layer(cors))
    }
}

pub async fn relay(endpoint: Endpoint, config: &Mcp, listen: Option<&str>) -> Result<()> {
    let server = McpServer::new(endpoint).await?;
    if let Some(addr) = listen {
        ensure!(
            config.inbound_credential_ref.is_some() || config.oauth.is_some(),
            "HTTP MCP needs an inbound credential or OAuth"
        );
        let url = Url::parse(&format!("http://{addr}"))?;
        ensure!(
            url.host().is_some()
                && addr
                    .parse::<axum::http::uri::Authority>()
                    .is_ok_and(|v| v.port_u16().is_some())
                && url.path() == "/",
            "expected HOST:PORT"
        );
        let router: Router = auth::protect_mcp(server.http(&url, config)?, config, &url)?;
        let socket = TcpListener::bind(config::address(&url).await?).await?;
        axum::serve(socket, router)
            .with_graceful_shutdown(shutdown())
            .await?;
    } else {
        server.stdio().await?;
    }
    Ok(())
}
