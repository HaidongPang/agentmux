mod transport;

use crate::{
    config::Upstream,
    contract::*,
    management::{DeviceOperation, EventStream, ManagementApi, StreamEvent},
};
use agentmux_core::{ErrorKind, Fault, Result};
use agentmux_sdk::{Client as Sdk, Endpoint, Error as SdkError, RequestOptions};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::Response;
use reqwest::header::{ACCEPT, ETAG, HeaderMap, HeaderValue, IF_MATCH, IF_NONE_MATCH};
use serde_json::{Map, Value, json};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::RwLock;

#[derive(Clone)]
pub struct Remote {
    sdk: Sdk,
    target: String,
    negotiation: Arc<RwLock<Option<Value>>>,
}

impl Remote {
    pub fn new(config: &Upstream, import: Option<String>) -> anyhow::Result<Self> {
        let (sdk, target) = transport::connect(config, import)?;
        Ok(Self {
            sdk,
            target,
            negotiation: Default::default(),
        })
    }

    pub(crate) fn for_member(socket: PathBuf, token: String) -> anyhow::Result<Self> {
        Self::new(
            &Upstream {
                socket_path: Some(socket),
                ..Upstream::default()
            },
            Some(token),
        )
    }

    async fn request(
        &self,
        endpoint: Endpoint,
        parameters: &Value,
        body: &Value,
        options: RequestOptions,
    ) -> Result<Response> {
        let response = match self.sdk.send_raw(endpoint, parameters, body, options).await {
            Ok(response) => response,
            Err(error) => {
                return Err(match error {
                    SdkError::Incompatible { .. } | SdkError::VersionChanged => {
                        *self.negotiation.write().await = None;
                        Fault::new(
                            ErrorKind::Incompatible,
                            format!("{} returned {error}", self.target),
                        )
                    }
                    SdkError::Invalid(message) => Fault::invalid(message),
                    _ => Fault::unavailable(format!("{}: {error}", self.target)),
                });
            }
        };
        if !response.status().is_success() {
            let status = response.status();
            let error = response
                .json::<Fault>()
                .await
                .unwrap_or_else(|_| Fault::unavailable(format!("daemon returned HTTP {status}")));
            return Err(error);
        }
        Ok(response)
    }

    async fn json(response: Response) -> Result<Value> {
        response
            .json()
            .await
            .map_err(|e| Fault::unavailable(format!("invalid management response: {e}")))
    }

    async fn perform(
        &self,
        endpoint: Endpoint,
        parameters: &Value,
        body: &Value,
        headers: HeaderMap,
    ) -> Result<Response> {
        let info = self.info().await?;
        let version = info["serverVersion"]
            .as_str()
            .ok_or_else(|| Fault::new(ErrorKind::Incompatible, "missing negotiated release"))?;
        self.request(
            endpoint,
            parameters,
            body,
            RequestOptions {
                expected_version: Some(version.to_owned()),
                headers,
            },
        )
        .await
    }

    async fn create_device(&self, name: String) -> Result<Value> {
        Self::json(
            self.perform(
                Endpoint::CreateDevice,
                &Value::Null,
                &json!({"name":name}),
                HeaderMap::new(),
            )
            .await?,
        )
        .await
    }

    async fn devices(&self) -> Result<Value> {
        Self::json(
            self.perform(
                Endpoint::ListDevices,
                &Value::Null,
                &Value::Null,
                HeaderMap::new(),
            )
            .await?,
        )
        .await
    }

    async fn revoke_device(&self, id: String) -> Result<Value> {
        Self::json(
            self.perform(
                Endpoint::RevokeDevice,
                &json!({"deviceId":id}),
                &Value::Null,
                HeaderMap::new(),
            )
            .await?,
        )
        .await
    }

    async fn validator(
        &self,
        op: Operation,
        endpoint: Endpoint,
        parameters: &Value,
        fields: &mut Map<String, Value>,
    ) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        let Some((kind, revision_field)) = op.write_validator() else {
            return Ok(headers);
        };
        let key = fields
            .remove("requestKey")
            .expect("conditional write request key");
        headers.insert(
            "idempotency-key",
            HeaderValue::from_str(key.as_str().expect("string key"))
                .map_err(|_| Fault::invalid("request key must be valid in an HTTP header"))?,
        );
        if op == Operation::CreateTree {
            headers.insert(IF_NONE_MATCH, HeaderValue::from_static("*"));
            return Ok(headers);
        }
        let route = endpoint
            .path(parameters)
            .map_err(|error| Fault::invalid(error.to_string()))?;
        let revision = fields
            .remove(revision_field)
            .and_then(|value| value.as_i64());
        let tag = if let Some(revision) = revision {
            etag(kind, &route, revision)
        } else {
            let read = match op {
                Operation::ReplaceTree | Operation::DeleteTree => Endpoint::GetTree,
                Operation::CreateTreeNode => Endpoint::ListTreeNodes,
                Operation::UpdateTreeNode | Operation::DeleteTreeNode => Endpoint::GetTreeNode,
                Operation::DeleteSubtree => Endpoint::GetSubtree,
                Operation::UpdateWorkResult => Endpoint::GetWork,
                _ => unreachable!("unregistered write validator"),
            };
            match self
                .perform(read, parameters, &Value::Null, HeaderMap::new())
                .await
            {
                Ok(snapshot) => snapshot
                    .headers()
                    .get(ETAG)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| Fault::unavailable("snapshot lacks its write validator"))?
                    .to_owned(),
                // A retired resource can still have a receipt for an identical write.
                Err(error) if kind == "tree" && error.kind == ErrorKind::NotFound => {
                    etag(kind, &route, 0)
                }
                Err(error) => return Err(error),
            }
        };
        headers.insert(
            IF_MATCH,
            HeaderValue::from_str(&tag).expect("generated ETag"),
        );
        Ok(headers)
    }
}

#[async_trait]
impl ManagementApi for Remote {
    async fn info(&self) -> Result<Value> {
        if let Some(cached) = self.negotiation.read().await.as_ref() {
            return Ok(cached.clone());
        }
        self.refresh_info().await
    }

    async fn refresh_info(&self) -> Result<Value> {
        let response = self
            .request(
                Endpoint::GetServerInfo,
                &Value::Null,
                &Value::Null,
                RequestOptions::default(),
            )
            .await?;
        let version = response.headers()[agentmux_sdk::SERVER_VERSION]
            .to_str()
            .expect("verified version")
            .to_owned();
        let mut info = Self::json(response).await?;
        if info["apiVersion"] != "v1" || !info["tools"].is_array() {
            return Err(Fault::new(
                ErrorKind::Incompatible,
                "unsupported management contract",
            ));
        }
        info["serverVersion"] = json!(version);
        *self.negotiation.write().await = Some(info.clone());
        Ok(info)
    }

    async fn device(&self, operation: DeviceOperation) -> Result<Value> {
        match operation {
            DeviceOperation::Create { name } => self.create_device(name).await,
            DeviceOperation::List => self.devices().await,
            DeviceOperation::Revoke { id } => self.revoke_device(id).await,
        }
    }

    async fn follow_events(&self, query: SessionEventsQuery) -> Result<EventStream> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let response = self
            .perform(
                Endpoint::ListSessionEvents,
                &json!({"sessionId":query.session_id,"after":query.after,"limit":query.limit}),
                &Value::Null,
                headers,
            )
            .await?;
        let stream = async_stream::try_stream! {
            let mut frames = response.bytes_stream().eventsource();
            while let Some(Ok(frame)) = frames.next().await {
                if frame.event == "cursor_reset" {
                    yield StreamEvent::CursorReset;
                    break;
                }
                let invalid = |error| Fault::unavailable(format!("invalid session event: {error}"));
                yield StreamEvent::Committed {
                    event: serde_json::from_str(&frame.data).map_err(invalid)?,
                    cursor: serde_json::from_str(&frame.id).map_err(invalid)?,
                };
            }
        };
        Ok(Box::pin(stream))
    }

    async fn execute(&self, action: Action) -> Result<Value> {
        let op = action.operation();
        let info = self.info().await?;
        if !info["tools"]
            .as_array()
            .is_some_and(|tools| tools.iter().any(|name| name == op.tool_name()))
        {
            let kind = if info["identity"]["actor"]
                .as_str()
                .is_some_and(|name| name.starts_with("member:"))
            {
                ErrorKind::Forbidden
            } else {
                ErrorKind::Incompatible
            };
            return Err(Fault::new(kind, "daemon does not offer this operation"));
        }
        let endpoint = if matches!(op, Operation::CreateTree | Operation::ReplaceTree) {
            Endpoint::PutTree
        } else {
            Endpoint::from_id(op.id())
                .ok_or_else(|| Fault::internal("management operation missing from the SDK"))?
        };
        let mut arguments = action.arguments();
        let fields = arguments.as_object_mut().expect("management arguments");
        let work = fields.get("workId").cloned();
        let mut parameters = Value::Object(
            op.path_parameters()
                .map(|name| {
                    (
                        name.to_owned(),
                        fields
                            .remove(name)
                            .expect("required management path argument"),
                    )
                })
                .collect(),
        );
        let headers = self.validator(op, endpoint, &parameters, fields).await?;
        let body = if let Some(field) = op.body_field() {
            fields.remove(field).expect("management operation body")
        } else if op.verb() == "GET" {
            parameters
                .as_object_mut()
                .expect("management parameters")
                .append(fields);
            Value::Null
        } else {
            arguments
        };
        let response = self.perform(endpoint, &parameters, &body, headers).await?;
        if op.tree_operation() && op.verb() == "DELETE" {
            let revision = response
                .headers()
                .get(ETAG)
                .and_then(|value| value.to_str().ok())
                .and_then(|tag| etag_revision("tree", tag))
                .ok_or_else(|| Fault::unavailable("missing tree mutation revision"))?;
            return Ok(json!({"workId":work,"treeRevision":revision}));
        }
        Self::json(response).await
    }
}
