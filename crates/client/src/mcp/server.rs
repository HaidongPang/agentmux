use super::app;
use crate::{contract::Operation, management::Endpoint};
use agentmux_core::Fault;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, model::*, service::RequestContext};
use serde_json::{Value, json};

#[derive(Clone)]
pub struct McpServer {
    endpoint: Endpoint,
    apps: bool,
}
impl McpServer {
    pub async fn new(endpoint: Endpoint) -> agentmux_core::Result<Self> {
        endpoint.info().await?;
        Ok(Self {
            endpoint,
            apps: true,
        })
    }
    pub(crate) async fn member(endpoint: Endpoint) -> agentmux_core::Result<Self> {
        endpoint.info().await?;
        Ok(Self {
            endpoint,
            apps: false,
        })
    }
    async fn tools(&self) -> std::result::Result<Vec<Operation>, ErrorData> {
        let info = self.endpoint.refresh_info().await.map_err(internal)?;
        Ok(Operation::ALL
            .iter()
            .copied()
            .filter(|op| {
                info["tools"]
                    .as_array()
                    .is_some_and(|names| names.iter().any(|t| t == op.tool_name()))
            })
            .collect())
    }
    pub async fn stdio(self) -> anyhow::Result<()> {
        self.serve(rmcp::transport::io::stdio())
            .await?
            .waiting()
            .await?;
        Ok(())
    }
}
fn internal(e: impl std::fmt::Display) -> ErrorData {
    ErrorData::internal_error(e.to_string(), None)
}
fn metadata(op: Operation, apps: bool) -> Value {
    let mut descriptor = json!({"name":op.tool_name(),"description":op.description(),"inputSchema":op.input_schema(),"outputSchema":op.output_schema(),"annotations":{"readOnlyHint":op.verb()=="GET"}});
    if apps && let Some(uri) = app::for_operation(op) {
        descriptor["_meta"] = json!({"ui":{"resourceUri":uri}});
    }
    descriptor
}
impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools();
        let capabilities = if self.apps {
            capabilities.enable_resources().build()
        } else {
            capabilities.build()
        };
        ServerConfig::new(capabilities)
            .with_server_info(Implementation::new("agentmux", env!("CARGO_PKG_VERSION")))
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        serde_json::from_value(
            json!({"tools":self.tools().await?.into_iter().map(|operation| metadata(operation, self.apps)).collect::<Vec<_>>()}),
        )
        .map_err(internal)
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        let op = Operation::ALL
            .iter()
            .find(|op| op.tool_name() == request.name.as_ref())
            .ok_or_else(|| ErrorData::invalid_params("unknown tool", None))?;
        let result = match op.decode(Value::Object(request.arguments.unwrap_or_default())) {
            Ok(action) => self.endpoint.execute(action).await,
            Err(e) => Err(e),
        };
        Ok(match result {
            Ok(v) => CallToolResult::structured(v),
            Err(Fault { kind, message }) => {
                CallToolResult::structured_error(json!({"kind":kind,"message":message}))
            }
        }
        .into())
    }
    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ListResourcesResult, ErrorData> {
        let resources = if self.apps { app::list() } else { Vec::new() };
        serde_json::from_value(json!({"resources":resources})).map_err(internal)
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> std::result::Result<ReadResourceResponse, ErrorData> {
        let contents = self
            .apps
            .then(|| app::read(&request.uri))
            .flatten()
            .ok_or_else(|| ErrorData::resource_not_found("unknown AgentMux resource", None))?;
        let result: ReadResourceResult =
            serde_json::from_value(json!({"contents":[contents]})).map_err(internal)?;
        Ok(result.into())
    }
}
