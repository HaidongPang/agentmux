use agentmux_core::{
    ErrorKind, Fault, Result,
    api::{EXPECTED_VERSION, RELEASE, SERVER_VERSION},
};
use axum::{
    Json, Router,
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};

async fn version(req: Request, next: Next) -> Response {
    let mut r = next.run(req).await;
    r.headers_mut()
        .insert(SERVER_VERSION, HeaderValue::from_static(RELEASE));
    r
}
pub fn versioned(router: Router) -> Router {
    router.layer(middleware::from_fn(version))
}
pub(super) async fn require_client_version(req: Request, next: Next) -> Response {
    if req.method() != Method::GET
        && req.method() != Method::HEAD
        && req.method() != Method::OPTIONS
    {
        let v = req
            .headers()
            .get_all(EXPECTED_VERSION)
            .iter()
            .collect::<Vec<_>>();
        if v.is_empty() {
            return (
                StatusCode::PRECONDITION_REQUIRED,
                Json(Fault::new(
                    ErrorKind::Incompatible,
                    "expected server version required",
                )),
            )
                .into_response();
        }
        if v.len() != 1 || v[0].as_bytes() != RELEASE.as_bytes() {
            return (
                StatusCode::PRECONDITION_FAILED,
                Json(Fault::new(
                    ErrorKind::Incompatible,
                    "expected server version does not match",
                )),
            )
                .into_response();
        }
    }
    next.run(req).await
}

pub fn bearer(headers: &HeaderMap) -> Result<&str> {
    agentmux_core::management::bearer_token(
        headers
            .get_all(header::AUTHORIZATION)
            .iter()
            .map(|h| h.to_str().ok()),
    )
}
