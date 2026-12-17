mod client;
mod paths;
pub(crate) mod secrets;

pub use client::{ClientConfig, Format, Upstream};
pub use paths::Paths;
pub use secrets::secret;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::net::SocketAddr;
use url::Url;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mcp {
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<Url>,
    pub listen: Option<String>,
    pub inbound_credential_ref: Option<String>,
    pub oauth: Option<OAuth>,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuth {
    pub issuer: String,
    pub owner_subject: String,
    pub audience: String,
}
pub fn base_url(url: &Url) -> Result<Url> {
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host().is_some(),
        "expected an http(s) management URL"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none(),
        "URL cannot contain credentials, query or fragment"
    );
    let mut url = url.clone();
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

pub async fn address(url: &Url) -> Result<SocketAddr> {
    let host = url
        .host_str()
        .context("listener host is missing")?
        .trim_matches(['[', ']']);
    let port = url
        .port_or_known_default()
        .context("listener port is missing")?;
    tokio::net::lookup_host((host, port))
        .await?
        .next()
        .context("listener host did not resolve")
}
