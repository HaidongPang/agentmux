//! Resolve authenticated callers to the shared management interface.
use agentmux_core::{Identity, management::Endpoint};
use agentmux_rest::{bearer, failure};
use agentmux_server::Application;
use axum::{
    Router,
    extract::{Request, State},
    http::header,
    middleware::{self, Next},
    response::Response,
};

#[derive(Clone)]
struct Access {
    app: Application,
    local: bool,
}

async fn authenticate(State(access): State<Access>, mut request: Request, next: Next) -> Response {
    let endpoint: Endpoint =
        if access.local && request.headers().contains_key(header::AUTHORIZATION) {
            match bearer(request.headers()).and_then(|token| access.app.member_access(token)) {
                Ok(endpoint) => endpoint,
                Err(error) => return failure(error),
            }
        } else if access.local {
            access.app.access(Identity::owner())
        } else {
            let token = match bearer(request.headers()) {
                Ok(token) => token,
                Err(error) => return failure(error),
            };
            match access.app.authenticate(token).await {
                Ok(endpoint) => endpoint,
                Err(error) => return failure(error),
            }
        };
    request.extensions_mut().insert(endpoint);
    next.run(request).await
}

pub(super) fn router(app: Application, local: bool) -> Router {
    let (router, _) = agentmux_rest::router(local);
    router
        .layer(middleware::from_fn_with_state(
            Access { app, local },
            authenticate,
        ))
        .merge(agentmux_rest::documentation())
}
