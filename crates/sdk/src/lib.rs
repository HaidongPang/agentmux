//! Generated management operations and a transport that checks the server release before decoding.
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Method, Response, StatusCode, header::HeaderMap};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::marker::PhantomData;
use url::Url;

mod operations;
pub use operations::*;
#[allow(unused_imports, clippy::too_many_arguments, clippy::manual_map)]
pub mod models;

pub const SERVER_VERSION: &str = "agentmux-server-version";
const EXPECTED_VERSION: &str = "agentmux-expected-server-version";
pub const SUPPORTED_DAEMONS: &[&str] = &[env!("CARGO_PKG_VERSION")];
const NON_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    origin: Url,
    bearer: Option<String>,
}

#[derive(Default)]
pub struct RequestOptions {
    pub headers: HeaderMap,
    pub expected_version: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("HTTP transport: {0}")]
    Transport(reqwest::Error),
    #[error(
        "HTTP {status} with server versions {versions:?}; this SDK supports {SUPPORTED_DAEMONS:?}"
    )]
    Incompatible {
        status: StatusCode,
        versions: Vec<String>,
    },
    #[error("daemon version changed; reconcile the original operation")]
    VersionChanged,
    #[error("invalid management JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("HTTP {status} from daemon: {body}")]
    Http { status: StatusCode, body: String },
}

impl Endpoint {
    /// Encode the operation's declared URI parameters. The result is also the scope of its ETag.
    pub fn path(self, parameters: &Value) -> Result<String, Error> {
        let (_, template, names, _, _) = self.route();
        let mut path = template.to_owned();
        for name in names {
            let id = parameters[*name]
                .as_str()
                .filter(|id| !matches!(*id, "" | "." | ".."))
                .ok_or_else(|| {
                    Error::Invalid(format!("{name} must be a nonempty path identifier"))
                })?;
            path = path.replace(
                &format!("{{{name}}}"),
                &utf8_percent_encode(id, NON_SEGMENT).to_string(),
            );
        }
        Ok(path)
    }
}

impl Client {
    /// Supply a reqwest client configured for HTTP(S) or an AgentMux Unix socket.
    pub fn new(http: reqwest::Client, origin: Url, bearer: Option<String>) -> Self {
        Self {
            http,
            origin,
            bearer,
        }
    }

    /// Send a generated operation and preserve its unparsed body and response headers.
    pub async fn send_raw(
        &self,
        endpoint: Endpoint,
        parameters: &Value,
        body: &Value,
        options: RequestOptions,
    ) -> Result<Response, Error> {
        let (method, _, _, query, has_body) = endpoint.route();
        let path = endpoint.path(parameters)?;
        let mut url = self
            .origin
            .join(&path)
            .map_err(|e| Error::Invalid(e.to_string()))?;
        for name in query {
            let value = &parameters[*name];
            if !value.is_null() {
                let encoded = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                url.query_pairs_mut().append_pair(name, &encoded);
            }
        }

        let expected = options
            .expected_version
            .as_deref()
            .or_else(|| (method != Method::GET).then_some(SUPPORTED_DAEMONS[0]));
        let mut request = self.http.request(method, url).headers(options.headers);
        if let Some(token) = &self.bearer {
            request = request.bearer_auth(token);
        }
        if let Some(version) = expected {
            request = request.header(EXPECTED_VERSION, version);
        }
        if has_body && !body.is_null() {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| Error::Transport(e.without_url()))?;
        let versions = response
            .headers()
            .get_all(SERVER_VERSION)
            .iter()
            .map(|value| value.to_str().unwrap_or("<invalid>").to_owned())
            .collect::<Vec<_>>();
        if versions.len() != 1 || !SUPPORTED_DAEMONS.contains(&versions[0].as_str()) {
            return Err(Error::Incompatible {
                status: response.status(),
                versions,
            });
        }
        if expected.is_some_and(|version| version != versions[0]) {
            return Err(Error::VersionChanged);
        }
        Ok(response)
    }
}

/// A version-checked response from an operation, with optional typed JSON decoding.
pub struct Reply<T> {
    response: Response,
    output: PhantomData<T>,
}

impl<T> Reply<T> {
    pub(crate) fn new(response: Response) -> Self {
        Self {
            response,
            output: PhantomData,
        }
    }

    pub fn headers(&self) -> &HeaderMap {
        self.response.headers()
    }

    pub fn status(&self) -> StatusCode {
        self.response.status()
    }

    pub fn into_response(self) -> Response {
        self.response
    }
}

impl<T: DeserializeOwned> Reply<T> {
    pub async fn json(self) -> Result<T, Error> {
        let status = self.response.status();
        if status == StatusCode::NO_CONTENT {
            return serde_json::from_value(Value::Null).map_err(Error::from);
        }
        let bytes = self
            .response
            .bytes()
            .await
            .map_err(|e| Error::Transport(e.without_url()))?;
        if !status.is_success() {
            return Err(Error::Http {
                status,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        serde_json::from_slice(&bytes).map_err(Error::from)
    }
}
