use crate::{
    config::secrets,
    config::{Mcp, OAuth},
};
use agentmux_core::{ErrorKind, Fault, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;
use url::Url;

use agentmux_core::management::bearer_token;

fn unauthorized() -> Fault {
    Fault::new(
        ErrorKind::Unauthorized,
        "valid endpoint credential required",
    )
}

struct KeyCache {
    fetched: Instant,
    keys: JwkSet,
}
struct Verifier {
    config: OAuth,
    http: reqwest::Client,
    cache: Mutex<Option<KeyCache>>,
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
}
impl Verifier {
    async fn verify(&self, token: &str) -> Result<()> {
        let head = decode_header(token).map_err(|_| unauthorized())?;
        let kid = head.kid.as_deref().ok_or_else(unauthorized)?;
        if !matches!(
            head.alg,
            Algorithm::RS256
                | Algorithm::RS384
                | Algorithm::RS512
                | Algorithm::ES256
                | Algorithm::ES384
                | Algorithm::EdDSA
        ) {
            return Err(unauthorized());
        }
        let mut cached = self.cache.lock().await;
        if cached
            .as_ref()
            .is_none_or(|c| c.fetched.elapsed() > Duration::from_secs(300))
        {
            let url = format!(
                "{}/.well-known/openid-configuration",
                self.config.issuer.as_str().trim_end_matches('/')
            );
            let discovery: Value = self.get(&url).await?;
            let issuer = discovery["issuer"].as_str().ok_or_else(unauthorized)?;
            if issuer != self.config.issuer {
                return Err(unauthorized());
            }
            let uri = Url::parse(discovery["jwks_uri"].as_str().unwrap_or(""))
                .map_err(|_| unauthorized())?;
            if uri.scheme() != "https" {
                return Err(unauthorized());
            }
            let keys = serde_json::from_value(self.get(uri.as_str()).await?)
                .map_err(|_| unauthorized())?;
            *cached = Some(KeyCache {
                fetched: Instant::now(),
                keys,
            });
        }
        let jwk = cached
            .as_ref()
            .unwrap()
            .keys
            .find(kid)
            .ok_or_else(unauthorized)?;
        let key = DecodingKey::from_jwk(jwk).map_err(|_| unauthorized())?;
        let mut validation = Validation::new(head.alg);
        validation.validate_nbf = true;
        validation.set_audience(&[&self.config.audience]);
        let issuer = self.config.issuer.as_str();
        validation.set_issuer(&[issuer]);
        validation.set_required_spec_claims(&["exp", "aud", "iss", "sub"]);
        let claims = decode::<Claims>(token, &key, &validation).map_err(|_| unauthorized())?;
        if claims.claims.sub != self.config.owner_subject {
            return Err(unauthorized());
        }
        Ok(())
    }
    async fn get(&self, url: &str) -> Result<Value> {
        self.http
            .get(url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| {
                tracing::warn!(error=?e.without_url(),"authorization metadata request failed");
                Fault::unavailable("authorization service unavailable")
            })?
            .json()
            .await
            .map_err(|e| {
                tracing::warn!(error=?e.without_url(),"invalid authorization metadata document");
                Fault::unavailable("invalid authorization metadata")
            })
    }
}
struct Gate {
    token: Option<[u8; 32]>,
    oauth: Option<Verifier>,
    metadata: Value,
    challenge: String,
}
pub fn protect_mcp(router: Router, cfg: &Mcp, base: &Url) -> anyhow::Result<Router> {
    let token = cfg
        .inbound_credential_ref
        .as_ref()
        .map(|r| secrets::secret(r))
        .transpose()?
        .map(|s| Sha256::digest(s.as_bytes()).into());
    let oauth = if let Some(c) = &cfg.oauth {
        anyhow::ensure!(
            Url::parse(&c.issuer).is_ok_and(|u| u.scheme() == "https"
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none())
                && !c.owner_subject.is_empty()
                && !c.audience.is_empty(),
            "OAuth requires HTTPS issuer, audience and owner subject"
        );
        Some(Verifier {
            config: c.clone(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()?,
            cache: Default::default(),
        })
    } else {
        None
    };
    let resource = cfg
        .oauth
        .as_ref()
        .map(|v| v.audience.clone())
        .unwrap_or(base.join("mcp")?.to_string());
    let metadata = json!({"resource":resource,"authorization_servers":cfg.oauth.iter().map(|c|c.issuer.as_str()).collect::<Vec<_>>(),"bearer_methods_supported":["header"]});
    let challenge = if oauth.is_some() {
        format!(
            "Bearer resource_metadata=\"{}\"",
            base.join(".well-known/oauth-protected-resource/mcp")?
        )
    } else {
        "Bearer".into()
    };
    let state = Arc::new(Gate {
        token,
        oauth,
        metadata,
        challenge,
    });
    let mut router = router.route_layer(middleware::from_fn_with_state(state.clone(), check));
    if state.oauth.is_some() {
        let meta = state.metadata.clone();
        router = router.route(
            "/.well-known/oauth-protected-resource/mcp",
            get(move || {
                let v = meta.clone();
                async move { Json(v) }
            }),
        );
    }
    Ok(router)
}
async fn check(State(gate): State<Arc<Gate>>, req: Request<Body>, next: Next) -> Response {
    if req.method() == axum::http::Method::OPTIONS
        && req
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        return next.run(req).await;
    }
    let supplied = bearer_token(
        req.headers()
            .get_all(axum::http::header::AUTHORIZATION)
            .iter()
            .map(|h| h.to_str().ok()),
    )
    .map(str::to_owned);
    let valid = async {
        let token = supplied?;
        if gate
            .token
            .is_some_and(|stored| bool::from(stored.ct_eq(&Sha256::digest(token.as_bytes()))))
        {
            return Ok(());
        }
        gate.oauth
            .as_ref()
            .ok_or_else(unauthorized)?
            .verify(&token)
            .await
    }
    .await;
    if let Err(e) = valid {
        let status = if e.kind == ErrorKind::Unavailable {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::UNAUTHORIZED
        };
        let mut r = (status, Json(e)).into_response();
        if let Ok(h) = HeaderValue::from_str(&gate.challenge) {
            r.headers_mut().insert(header::WWW_AUTHENTICATE, h);
        }
        return r;
    }
    next.run(req).await
}
