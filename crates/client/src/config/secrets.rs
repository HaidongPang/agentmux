use agentmux_core::{Fault, Result};
use serde_json::json;
use sha2::{Digest, Sha256};
use url::Url;

fn entry(reference: &str) -> Result<keyring::Entry> {
    let name = reference
        .strip_prefix("keyring:agentmux/")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Fault::invalid("expected keyring:agentmux/NAME"))?;
    keyring::Entry::new("agentmux", name)
        .map_err(|_| Fault::unavailable("system keyring unavailable"))
}
pub fn secret(reference: &str) -> Result<String> {
    if let Some(name) = reference.strip_prefix("env:") {
        if name.is_empty() {
            return Err(Fault::invalid("empty environment reference"));
        }
        return std::env::var(name).map_err(|_| {
            Fault::unavailable(format!("missing configured environment variable {name}"))
        });
    }
    entry(reference)?
        .get_password()
        .map_err(|_| Fault::unavailable("configured keyring secret unavailable"))
}
pub fn default_ref(url: &Url) -> String {
    format!(
        "keyring:agentmux/daemon/{}",
        hex::encode(Sha256::digest(url.as_str().as_bytes()))
    )
}
pub fn device(url: &Url, reference: &str) -> Result<String> {
    if reference.starts_with("env:") {
        return secret(reference);
    }
    let stored: serde_json::Value = serde_json::from_str(&secret(reference)?)
        .map_err(|_| Fault::invalid("invalid stored device credential"))?;
    if stored["target"].as_str() != Some(url.as_str()) {
        return Err(Fault::invalid(
            "device credential is bound to another daemon",
        ));
    }
    stored["token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| Fault::invalid("invalid device credential"))
}
pub fn save_device(url: &Url, reference: &str, token: &str) -> Result<()> {
    entry(reference)?
        .set_password(&json!({"target":url.as_str(),"token":token}).to_string())
        .map_err(|_| Fault::unavailable("could not store credential in system keyring"))
}
