use super::{Mcp, Paths, base_url};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClientConfig {
    pub daemon: Upstream,
    pub mcp: Mcp,
    pub cli: Output,
}
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Upstream {
    pub host: Option<Url>,
    pub socket_path: Option<PathBuf>,
    pub credential_ref: Option<String>,
    pub ca_file: Option<PathBuf>,
}
#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Human,
    Json,
}
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Output {
    pub output: Format,
}

impl ClientConfig {
    pub fn read(
        paths: &Paths,
        explicit: Option<&Path>,
        host: Option<Url>,
        socket: Option<PathBuf>,
    ) -> Result<Self> {
        let (mut cfg, base) = paths.load::<Self>("client.toml", explicit)?;
        ensure!(
            !(cfg.daemon.host.is_some() && cfg.daemon.socket_path.is_some()),
            "daemon.host and daemon.socket_path are mutually exclusive"
        );
        if let Some(path) = &mut cfg.daemon.ca_file {
            *path = base.join(&*path);
        }
        if let Some(path) = &mut cfg.daemon.socket_path {
            *path = base.join(&*path);
        }
        let selected_host = cfg.daemon.host.as_ref().map(base_url).transpose()?;
        if let Some(url) = host {
            let url = base_url(&url)?;
            if selected_host.as_ref() != Some(&url) {
                cfg.daemon.credential_ref = None;
                cfg.daemon.ca_file = None;
            }
            cfg.daemon.host = Some(url);
            cfg.daemon.socket_path = None;
        } else if let Some(path) = socket {
            cfg.daemon = Upstream {
                socket_path: Some(path),
                ..Default::default()
            };
        } else {
            cfg.daemon.host = selected_host;
        }
        if cfg.daemon.host.is_none() && cfg.daemon.socket_path.is_none() {
            cfg.daemon.socket_path = Some(paths.socket());
        }
        Ok(cfg)
    }
}
