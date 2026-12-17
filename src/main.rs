mod bootstrap;
mod config;

#[cfg(test)]
use agentmux_core::api as contract;

use agentmux_client::{Invocation, Options};
use anyhow::Result;
use clap::Parser;

#[tokio::main]
async fn main() -> Result<()> {
    let invocation = Options::parse().invocation()?;
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init()
        .ok();

    match invocation {
        Invocation::Client(client) => client.run().await,
        Invocation::Daemon(options) => {
            let paths = config::Paths::discover()?;
            let settings =
                config::DaemonConfig::read(&paths, options.config.as_deref(), options.listen)?;
            bootstrap::daemon::run(paths, settings).await
        }
    }
}
