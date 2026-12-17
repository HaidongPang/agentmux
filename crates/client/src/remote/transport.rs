use crate::config::{Upstream, secrets};
use agentmux_sdk::Client;
use url::Url;

pub(super) fn connect(
    config: &Upstream,
    import: Option<String>,
) -> anyhow::Result<(Client, String)> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(10));
    let (base, target, token) = if let Some(host) = &config.host {
        if let Some(file) = &config.ca_file {
            for cert in reqwest::Certificate::from_pem_bundle(&std::fs::read(file)?)? {
                builder = builder.add_root_certificate(cert);
            }
        }
        let token = match import {
            Some(token) => token,
            None => {
                let reference = config
                    .credential_ref
                    .clone()
                    .unwrap_or_else(|| secrets::default_ref(host));
                secrets::device(host, &reference)?
            }
        };
        (host.clone(), host.to_string(), Some(token))
    } else {
        let socket = config
            .socket_path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("missing socket"))?;
        builder = builder.no_proxy().unix_socket(socket.clone());
        (
            Url::parse("http://localhost/")?,
            socket.display().to_string(),
            import,
        )
    };
    Ok((Client::new(builder.build()?, base, token), target))
}
