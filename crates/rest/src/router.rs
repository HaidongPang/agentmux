use crate::{Route, headers::require_client_version};
use agentmux_core::{
    ErrorKind, Fault,
    api::*,
    management::{DeviceOperation, Endpoint},
};
use axum::{
    Extension, Json, Router,
    body::to_bytes,
    extract::{Path, Request},
    http::{HeaderValue, StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Response},
    routing::{get, on},
};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::OnceLock};
use utoipa::openapi::OpenApi;

pub fn router(local: bool) -> (Router, OpenApi) {
    let mut router = crate::openapi_router();
    for route in Route::all().filter(|route| local || !route.local_only()) {
        let handler = match route {
            Route::GetServerInfo => get(get_server_info),
            Route::ListDevices => get(list_devices),
            Route::CreateDevice => on(route.method(), create_device),
            Route::RevokeDevice => on(route.method(), revoke_device),
            Route::Management(op) => on(
                route.method(),
                move |Extension(endpoint): Extension<Endpoint>,
                      Path(path): Path<HashMap<String, String>>,
                      request: Request| async move {
                    operation(endpoint, op, path, request).await
                },
            ),
        };
        router = router.routes(route.register(handler));
    }
    let (router, document) = router.split_for_parts();
    let router = router
        .fallback(|| async { failure(Fault::missing("unknown management route")) })
        .layer(middleware::from_fn(require_client_version));
    (router, document)
}

pub fn documentation() -> Router {
    Router::new()
        .route("/openapi.json", get(openapi))
        .route("/docs", get(redoc))
        .route("/docs/redoc.standalone.js", get(redoc_script))
}

async fn redoc() -> Html<&'static str> {
    Html(include_str!("../assets/redoc/index.html"))
}

async fn redoc_script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        concat!(
            "/*\n",
            include_str!("../assets/redoc/LICENSE"),
            "*/\n",
            include_str!("../assets/redoc/redoc.standalone.js")
        ),
    )
}

async fn openapi() -> impl IntoResponse {
    static DOCUMENT: OnceLock<String> = OnceLock::new();
    (
        [(header::CONTENT_TYPE, "application/json")],
        DOCUMENT.get_or_init(crate::export).as_str(),
    )
}

async fn get_server_info(Extension(endpoint): Extension<Endpoint>) -> Response {
    output(endpoint.info().await)
}

async fn list_devices(Extension(endpoint): Extension<Endpoint>) -> Response {
    output(endpoint.device(DeviceOperation::List).await)
}

async fn create_device(
    Extension(endpoint): Extension<Endpoint>,
    Json(value): Json<Value>,
) -> Response {
    let name = value["name"].as_str().unwrap_or("").into();
    output(endpoint.device(DeviceOperation::Create { name }).await)
}

async fn revoke_device(
    Extension(endpoint): Extension<Endpoint>,
    Path(id): Path<String>,
) -> Response {
    output(endpoint.device(DeviceOperation::Revoke { id }).await)
}

pub fn failure(e: Fault) -> Response {
    let status = match e.kind {
        ErrorKind::Invalid => StatusCode::BAD_REQUEST,
        ErrorKind::PreconditionRequired => StatusCode::PRECONDITION_REQUIRED,
        ErrorKind::PreconditionFailed => StatusCode::PRECONDITION_FAILED,
        ErrorKind::NotFound => StatusCode::NOT_FOUND,
        ErrorKind::Conflict | ErrorKind::Incompatible => StatusCode::CONFLICT,
        ErrorKind::Forbidden => StatusCode::FORBIDDEN,
        ErrorKind::Unauthorized => StatusCode::UNAUTHORIZED,
        ErrorKind::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        ErrorKind::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    };
    if e.kind == ErrorKind::Internal {
        tracing::error!(error=%e,"management storage failure");
        return (status, Json(Fault::internal("internal management error"))).into_response();
    }
    (status, Json(e)).into_response()
}
fn output(r: agentmux_core::Result<Value>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => failure(e),
    }
}
async fn operation(
    endpoint: Endpoint,
    mut op: Operation,
    path: HashMap<String, String>,
    req: Request,
) -> Response {
    let resource = req.uri().path().to_owned();
    let headers = req.headers().clone();
    if !endpoint.permits(op) {
        return failure(Fault::new(
            ErrorKind::Forbidden,
            "this operation requires owner access",
        ));
    }
    let validator = op.write_validator();
    let mut condition = None;
    if let Some((kind, _)) = validator {
        let absent = headers.get(header::IF_NONE_MATCH);
        let equal = headers.get(header::IF_MATCH);
        if op == Operation::CreateTree && absent.is_some_and(|tag| tag == "*") && equal.is_none() {
            // The store checks the absence of a live tree in its write transaction.
        } else if let (None, Some(tag)) = (absent, equal) {
            if op == Operation::CreateTree {
                op = Operation::ReplaceTree;
            }
            condition = tag
                .to_str()
                .ok()
                .and_then(|tag| etag_revision(kind, tag))
                .filter(|revision| tag.as_bytes() == etag(kind, &resource, *revision).as_bytes());
            if condition.is_none() {
                return failure(Fault::new(
                    ErrorKind::PreconditionFailed,
                    "invalid write validator for this resource",
                ));
            }
        } else {
            return failure(Fault::new(
                ErrorKind::PreconditionRequired,
                "supply the write validator for this resource",
            ));
        }
    }
    let stream = op == Operation::ListSessionEvents
        && req
            .headers()
            .get("accept")
            .and_then(|h| h.to_str().ok())
            .is_some_and(|h| {
                h.split(',')
                    .any(|s| s.trim().starts_with("text/event-stream"))
            });
    let last = req
        .headers()
        .get("last-event-id")
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    let args = if op.verb() == "GET" {
        let mut args = Map::new();
        for (key, val) in form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes()) {
            let value = if key == "after" || key == "limit" {
                match serde_json::from_str(&val) {
                    Ok(v) => v,
                    Err(_) => return failure(Fault::invalid(format!("invalid {key}"))),
                }
            } else {
                json!(val)
            };
            if args.insert(key.into_owned(), value).is_some() {
                return failure(Fault::invalid("duplicate query parameter"));
            }
        }
        if stream && let Some(v) = last {
            match serde_json::from_str(&v) {
                Ok(v) => {
                    args.insert("after".into(), v);
                }
                Err(_) => return failure(Fault::invalid("invalid Last-Event-ID")),
            }
        }
        args
    } else {
        let bytes = match to_bytes(req.into_body(), 4 * 1024 * 1024).await {
            Ok(b) => b,
            Err(_) => return failure(Fault::invalid("request body exceeds limit")),
        };
        if bytes.is_empty() {
            Map::new()
        } else {
            match serde_json::from_slice(&bytes) {
                Ok(args) => args,
                Err(e) => return failure(Fault::invalid(e.to_string())),
            }
        }
    };
    let mut args = if let Some(field) = op.body_field() {
        Map::from_iter([(field.to_owned(), Value::Object(args))])
    } else {
        args
    };
    if let Some((_, revision_field)) = validator {
        let key = match headers
            .get("idempotency-key")
            .and_then(|value| value.to_str().ok())
        {
            Some(key) => key,
            None => return failure(Fault::invalid("Idempotency-Key header required")),
        };
        if args.insert("requestKey".into(), json!(key)).is_some() {
            return failure(Fault::invalid(
                "supply the request key in the Idempotency-Key header",
            ));
        }
        if let Some(revision) = condition
            && args
                .insert(revision_field.into(), json!(revision))
                .is_some()
        {
            return failure(Fault::invalid(
                "supply the validator in the If-Match header",
            ));
        }
    }
    for parameter in op.path_parameters() {
        let Some(id) = path.get(parameter) else {
            return failure(Fault::invalid("missing path identifier"));
        };
        if args.insert(parameter.to_owned(), json!(id)).is_some() {
            return failure(Fault::invalid(
                "path identifier must appear only in the path",
            ));
        }
    }
    let action = match op.decode(Value::Object(args)) {
        Ok(a) => a,
        Err(e) => return failure(e),
    };
    if stream && let Action::ListSessionEvents(query) = &action {
        return super::events::serve(endpoint, query.clone()).await;
    }
    let result = endpoint.execute(action).await;
    if matches!(op, Operation::GetWork | Operation::UpdateWorkResult) {
        return match result {
            Ok(value) => {
                let revision = value["revision"].as_i64().expect("Work write revision");
                let mut response = Json(value).into_response();
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                response.headers_mut().insert(
                    header::ETAG,
                    HeaderValue::from_str(&etag("work", &resource, revision))
                        .expect("generated ETag"),
                );
                response
            }
            Err(error) => failure(error),
        };
    }
    if let Some((status, field)) = match op {
        Operation::CreateProjectEvent => Some((StatusCode::ACCEPTED, "eventId")),
        Operation::CreateWorkMessage => Some((StatusCode::CREATED, "messageId")),
        _ => None,
    } {
        return match result {
            Ok(value) => {
                let id = value[field].as_str().expect("recorded resource ID");
                let location = format!("{resource}/{id}");
                let mut response = (status, Json(value)).into_response();
                response.headers_mut().insert(
                    header::LOCATION,
                    HeaderValue::from_str(&location).expect("admitted resource URI"),
                );
                response
            }
            Err(error) => failure(error),
        };
    }
    if !op.tree_operation() {
        return output(result);
    }
    let value = match result {
        Ok(value) => value,
        Err(err) => return failure(err),
    };
    let revision = value["treeRevision"]
        .as_i64()
        .or_else(|| value["tree"]["treeRevision"].as_i64())
        .expect("a tree response contains its revision");
    let tag = etag("tree", &resource, revision);
    let unchanged = op.verb() == "GET"
        && headers.get(header::IF_NONE_MATCH).is_some_and(|condition| {
            condition.to_str().is_ok_and(|conditions| {
                conditions.split(',').any(|candidate| {
                    let candidate = candidate.trim();
                    candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == tag
                })
            })
        });
    let created = matches!(op, Operation::CreateTree | Operation::CreateTreeNode);
    let location = match op {
        Operation::CreateTreeNode => value["node"]["agentInstanceId"]
            .as_str()
            .map(|id| format!("{resource}/{id}")),
        Operation::CreateTree => Some(resource),
        _ => None,
    };
    let mut response = if unchanged {
        StatusCode::NOT_MODIFIED.into_response()
    } else if op.verb() == "DELETE" {
        StatusCode::NO_CONTENT.into_response()
    } else if created {
        (StatusCode::CREATED, Json(value)).into_response()
    } else {
        Json(value).into_response()
    };
    let tag = if let Some(location) = location {
        let tag = etag("tree", &location, revision);
        if let Ok(value) = HeaderValue::from_str(&location) {
            response.headers_mut().insert(header::LOCATION, value);
        }
        tag
    } else {
        tag
    };
    response.headers_mut().insert(
        header::ETAG,
        HeaderValue::from_str(&tag).expect("generated ETag"),
    );
    response
}
