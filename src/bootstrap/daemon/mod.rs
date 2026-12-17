mod api;
mod socket;
use crate::config::{self, DaemonConfig, Paths};
use agentmux_client::{
    config::secret,
    mcp::{McpServer, protect_mcp},
    shutdown,
};
use agentmux_core::Identity;
use agentmux_drivers::acp::AcpConnector;
use agentmux_server::{Application, MemberTools};
use agentmux_store::Store;
use anyhow::{Context, Result};
use axum::Router;
use std::{io, sync::Arc, time::Duration};
use tokio::{net::TcpListener, task::JoinSet};
use tokio_util::sync::CancellationToken;

/// The management routes of one listener, as the daemon serves them.
pub(crate) fn management(app: Application, local: bool) -> Router {
    agentmux_rest::versioned(api::router(app, local))
}
pub async fn run(paths: Paths, cfg: DaemonConfig) -> Result<()> {
    let store = Store::open(&paths.directory)?;
    store.configure(cfg.projects).await?;
    let socket = cfg
        .server
        .socket_path
        .as_deref()
        .context("missing daemon socket")?;
    let (unix, _socket) = socket::bind(socket).await?;
    let tools = MemberTools::new(socket)?;
    let app = Application::new(Arc::new(store), Arc::new(AcpConnector), secret, Some(tools))
        .with_subscriptions(cfg.subscriptions);
    let stop = CancellationToken::new();
    let tls = match cfg.tls {
        Some(t) => {
            let _ = rustls::crypto::ring::default_provider().install_default();
            Some(
                axum_server::tls_rustls::RustlsConfig::from_pem_file(t.cert_file, t.key_file)
                    .await?,
            )
        }
        None => None,
    };
    let mcp = McpServer::new(app.access(Identity {
        actor: "mcp_owner".into(),
        credential_id: None,
    }))
    .await?;
    let mut network = vec![];
    for url in cfg.server.listen {
        let address = config::address(&url).await?;
        let listener = TcpListener::bind(address)
            .await
            .with_context(|| format!("bind {url}"))?;
        let mcp = protect_mcp(mcp.clone().http(&url, &cfg.mcp)?, &cfg.mcp, &url)?;
        let router = agentmux_rest::versioned(api::router(app.clone(), false).merge(mcp));
        network.push((url, listener, router));
    }
    app.recover().await?;
    // Closed managed Works are reclaimed in the background once their checks pass.
    let cleanup = app.clone();
    let token = stop.clone();
    tokio::spawn(async move { cleanup.maintain(token).await });
    let events = app.clone();
    let token = stop.clone();
    tokio::spawn(async move { events.maintain_events(token).await });

    let mut tasks = JoinSet::new();
    let uds = management(app.clone(), true);
    let token = stop.clone();
    tasks.spawn(async move {
        axum::serve(unix, uds)
            .with_graceful_shutdown(token.cancelled_owned())
            .await
    });
    for (url, listener, router) in network {
        let token = stop.clone();
        if url.scheme() == "https" {
            let handle = axum_server::Handle::new();
            let signal = handle.clone();
            let tls = tls.clone().context("TLS configuration required")?;
            let tcp = listener.into_std()?;
            tasks.spawn(async move{
                let server=axum_server::from_tcp_rustls(tcp,tls).handle(handle).serve(router.into_make_service());
                tokio::pin!(server);tokio::select!{r=&mut server=>r,_=token.cancelled()=>{signal.graceful_shutdown(Some(Duration::from_secs(2)));server.await}}
            });
        } else {
            tasks.spawn(async move {
                axum::serve(listener, router)
                    .with_graceful_shutdown(token.cancelled_owned())
                    .await
            });
        }
    }
    let result = tokio::select! {_=shutdown()=>Ok(()),r=tasks.join_next()=>match r{Some(Ok(r))=>r,Some(Err(e))=>Err(io::Error::other(e)),None=>Ok(())}};
    stop.cancel();
    app.shutdown().await;
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    result.map_err(Into::into)
}
