//! The REST listener and OpenAPI exporter share one route registry.
mod events;
mod headers;
mod resources;
mod router;

use agentmux_core::api::{EXPECTED_VERSION, Operation, RELEASE, SERVER_VERSION};
use axum::routing::{MethodFilter, MethodRouter};
pub use headers::{bearer, versioned};
pub use router::{documentation, failure, router};
use serde_json::{Map, Value, json};
use utoipa::openapi::{
    OpenApi, RefOr, Schema,
    path::{HttpMethod, Paths},
};
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouter};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Management(Operation),
    GetServerInfo,
    ListDevices,
    CreateDevice,
    RevokeDevice,
}

impl Route {
    pub fn all() -> impl Iterator<Item = Self> {
        [
            Self::GetServerInfo,
            Self::ListDevices,
            Self::CreateDevice,
            Self::RevokeDevice,
        ]
        .into_iter()
        .chain(
            Operation::ALL
                .iter()
                .copied()
                .filter(|op| *op != Operation::ReplaceTree)
                .map(Self::Management),
        )
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Management(Operation::CreateTree | Operation::ReplaceTree) => "PutTree",
            Self::Management(op) => op.id(),
            Self::GetServerInfo => "GetServerInfo",
            Self::ListDevices => "ListDevices",
            Self::CreateDevice => "CreateDevice",
            Self::RevokeDevice => "RevokeDevice",
        }
    }

    pub fn local_only(self) -> bool {
        matches!(
            self,
            Self::ListDevices
                | Self::CreateDevice
                | Self::RevokeDevice
                | Self::Management(Operation::GetWorkMemberContext)
        )
    }

    pub fn path(self) -> String {
        match self {
            Self::Management(op) => format!("{}{}", op.base(), op.path()),
            Self::GetServerInfo => "/api/v1/server-info".into(),
            Self::ListDevices | Self::CreateDevice => "/api/v1/devices".into(),
            Self::RevokeDevice => "/api/v1/devices/{deviceId}/revoke".into(),
        }
    }

    fn methods(self) -> (HttpMethod, MethodFilter) {
        let verb = match self {
            Self::Management(op) => op.verb(),
            Self::GetServerInfo | Self::ListDevices => "GET",
            Self::CreateDevice | Self::RevokeDevice => "POST",
        };
        match verb {
            "GET" => (HttpMethod::Get, MethodFilter::GET),
            "POST" => (HttpMethod::Post, MethodFilter::POST),
            "PUT" => (HttpMethod::Put, MethodFilter::PUT),
            "PATCH" => (HttpMethod::Patch, MethodFilter::PATCH),
            "DELETE" => (HttpMethod::Delete, MethodFilter::DELETE),
            _ => unreachable!("unregistered REST method"),
        }
    }

    pub fn method(self) -> MethodFilter {
        self.methods().1
    }

    pub fn register<S>(self, handler: MethodRouter<S>) -> UtoipaMethodRouter<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        let (schemas, operation) = self.describe();
        let mut paths = Paths::new();
        paths.add_path_operation(
            self.path(),
            vec![self.methods().0],
            serde_json::from_value::<utoipa::openapi::path::Operation>(operation)
                .expect("valid REST operation"),
        );
        let schemas = schemas
            .into_iter()
            .map(|(name, value)| {
                let schema = serde_json::from_value(value.clone())
                    .unwrap_or_else(|err| panic!("invalid REST schema {name}: {err}: {value}"));
                (name, schema)
            })
            .collect::<Vec<(String, RefOr<Schema>)>>();
        (schemas, paths, handler)
    }

    fn describe(self) -> (Map<String, Value>, Value) {
        use Operation as Op;
        let operation = self.id();
        let (scope, description) = match self {
            Self::Management(Op::GetWorkMemberContext) => {
                ("member socket", "Read your own connected membership.")
            }
            Self::Management(op) => ("management", op.description()),
            Self::GetServerInfo => (
                "management",
                "Negotiate the API and discover the caller's operations.",
            ),
            Self::ListDevices => (
                "owner socket",
                "List paired devices over the local owner socket.",
            ),
            Self::CreateDevice => (
                "owner socket",
                "Issue a paired-device credential over the local owner socket.",
            ),
            Self::RevokeDevice => (
                "owner socket",
                "Revoke a paired device over the local owner socket.",
            ),
        };
        let mut schemas = Map::new();
        let mut parameters = Vec::new();
        let mut body = None;
        let mut output = match self {
            Self::Management(op) => {
                let mut schema = op.input_schema();
                for name in op.path_parameters() {
                    parameters.push(parameter(name, "path", true, json!({"type":"string"})));
                    remove(&mut schema, name);
                }
                if let Some((_, field)) = op.write_validator() {
                    remove(&mut schema, "requestKey");
                    remove(&mut schema, field);
                    parameters.push(parameter(
                        "Idempotency-Key",
                        "header",
                        true,
                        json!({"type":"string"}),
                    ));
                    let install = op == Op::CreateTree;
                    let mut equal =
                        parameter("If-Match", "header", !install, json!({"type":"string"}));
                    equal["description"] = json!(
                        "Supply the resource ETag. For PUT supply either If-Match or If-None-Match."
                    );
                    parameters.push(equal);
                    if install {
                        parameters.push(parameter(
                            "If-None-Match",
                            "header",
                            false,
                            json!({"type":"string","enum":["*"]}),
                        ));
                    }
                } else if op.tree_operation() {
                    parameters.push(parameter(
                        "If-None-Match",
                        "header",
                        false,
                        json!({"type":"string"}),
                    ));
                }
                let defs = schema
                    .as_object_mut()
                    .expect("object schema")
                    .remove("$defs");
                if op.verb() == "GET" {
                    if let Some(properties) = schema["properties"].as_object() {
                        let mut query = properties.iter().collect::<Vec<_>>();
                        query.sort_unstable_by(|left, right| left.0.cmp(right.0));
                        for (field, value) in query {
                            let mut spec = value.clone();
                            if field == "after" && op == Op::ListSessionEvents {
                                spec = json!({"type":"string","description":"A JSON-encoded integer sequence or Cursor object."});
                            } else if let Some(types) = spec["type"].as_array() {
                                let optional = types.iter().find(|kind| **kind != "null").cloned();
                                if let Some(kind) = optional {
                                    spec["type"] = kind;
                                }
                            }
                            let required = schema["required"].as_array().is_some_and(|names| {
                                names.iter().any(|name| name.as_str() == Some(field))
                            });
                            parameters.push(parameter(field, "query", required, spec));
                        }
                    }
                } else {
                    if let Some(field) = op.body_field() {
                        schema = schema["properties"][field].clone();
                    }
                    let nonempty = schema["properties"]
                        .as_object()
                        .is_some_and(|fields| !fields.is_empty());
                    if nonempty || op.body_field().is_some() {
                        let schema = body_schema(&mut schemas, schema, defs);
                        let required = op.body_field().is_some()
                            || schema["required"]
                                .as_array()
                                .is_some_and(|keys| !keys.is_empty());
                        body = Some(request_body(&mut schemas, operation, schema, required));
                    }
                }
                if op == Op::ListSessionEvents {
                    let mut cursor =
                        parameter("Last-Event-ID", "header", false, json!({"type":"string"}));
                    cursor["description"] =
                        json!("SSE resume cursor. Takes precedence over after when streaming.");
                    parameters.push(cursor);
                }
                op.output_schema()
            }
            Self::GetServerInfo => {
                schemas.insert(
                    "CallerIdentity".into(),
                    json!({
                        "type":"object","required":["actor"],"properties":{
                            "actor":{"type":"string"},
                            "credentialId":{"type":["string","null"]}
                        }
                    }),
                );
                json!({"type":"object","required":["serverVersion","apiVersion","tools","identity"],"properties":{
                    "serverVersion":{"type":"string"},"apiVersion":{"type":"string"},"tools":{"type":"array","items":{"type":"string"}},
                    "identity":reference("CallerIdentity")
                }})
            }
            Self::ListDevices => {
                schemas.insert("PairedDevice".into(), device());
                json!({"type":"object","required":["devices"],"properties":{
                    "devices":{"type":"array","items":reference("PairedDevice")}
                }})
            }
            Self::CreateDevice => {
                body = Some(request_body(
                    &mut schemas,
                    operation,
                    json!({"type":"object","required":["name"],"properties":{"name":{"type":"string"}}}),
                    true,
                ));
                let mut info = device();
                info["properties"]["token"] = json!({"type":"string"});
                info["required"] = json!(["deviceId", "name", "token"]);
                info
            }
            Self::RevokeDevice => {
                parameters.push(parameter(
                    "deviceId",
                    "path",
                    true,
                    json!({"type":"string"}),
                ));
                json!({"type":"object","required":["deviceId","revoked"],"properties":{
                    "deviceId":{"type":"string"},"revoked":{"type":"boolean"}
                }})
            }
        };
        if self.method() != MethodFilter::GET {
            parameters.push(parameter(
                EXPECTED_VERSION,
                "header",
                true,
                json!({"type":"string"}),
            ));
        }
        let success = match self {
            Self::Management(Op::CreateTree) => {
                &[(200, "Tree replaced"), (201, "Tree installed")][..]
            }
            Self::Management(Op::CreateTreeNode) => &[(201, "Member created")],
            Self::Management(Op::CreateWorkMessage) => &[(201, "Message admitted")],
            Self::Management(Op::CreateProjectEvent) => &[(202, "Event admitted")],
            Self::Management(Op::DeleteTree | Op::DeleteTreeNode | Op::DeleteSubtree) => {
                &[(204, "Resource retired")]
            }
            Self::Management(
                Op::GetTree | Op::ListTreeNodes | Op::GetTreeNode | Op::GetSubtree,
            ) => &[(200, "Snapshot"), (304, "Snapshot unchanged")],
            _ => &[(200, "Success")],
        };
        let response_name = format!("{operation}Response");
        if success.iter().any(|(code, _)| *code < 300 && *code != 204) {
            rewrite_refs(&mut output);
            schemas.insert(response_name.clone(), output);
        }
        if matches!(
            self,
            Self::Management(Op::CreateWork | Op::GetWork | Op::UpdateWorkResult | Op::CloseWork)
        ) {
            let work = schemas
                .get_mut(&response_name)
                .expect("Work response schema");
            let mut result = work["properties"]["result"].take();
            result["type"] = json!("object");
            work["properties"]["result"] =
                json!({"anyOf":[reference("WorkResult"),{"type":"null"}]});
            schemas.insert("WorkResult".into(), result);
        }
        let mut responses = Map::new();
        for (code, description) in success {
            let mut response = json!({"description":description,"headers":version_header()});
            if *code != 204 && *code != 304 {
                response["content"] =
                    json!({"application/json":{"schema":reference(&response_name)}});
            }
            if let Self::Management(op) = self
                && (op.tree_operation() || matches!(op, Op::GetWork | Op::UpdateWorkResult))
            {
                response["headers"]["ETag"] = header("Resource revision validator.");
            }
            if matches!(code, 201 | 202) {
                response["headers"]["Location"] = header("URI of the admitted resource.");
            }
            if self == Self::Management(Op::ListSessionEvents) && *code == 200 {
                response["content"]["text/event-stream"] = json!({"schema":{"type":"string"}});
            }
            responses.insert(code.to_string(), response);
        }
        responses.insert("default".into(),json!({
            "description":"Management error. Common statuses are 400, 401, 403, 404, 409, 412, 428, 500 and 503.",
            "headers":version_header(),
            "content":{"application/json":{"schema":reference("Fault")}}
        }));
        let mut spec = json!({
            "operationId":operation,"tags":[resources::tag(self)],"summary":description,
            "parameters":parameters,"responses":responses,"x-agentmux-access":scope,
            "security":[{},{"daemonBearer":[]}],
        });
        if let Some(body) = body {
            let id = body["content"]["application/json"]["schema"]["$ref"]
                .as_str()
                .expect("named REST body");
            spec["x-agentmux-body"] = json!(id.rsplit('/').next().expect("request component name"));
            spec["x-agentmux-body-required"] = body["required"].clone();
            spec["requestBody"] = body;
        }
        if success.iter().any(|(code, _)| *code < 300 && *code != 204) {
            spec["x-agentmux-response"] = json!(response_name);
        }
        (schemas, spec)
    }
}

fn reference(name: &str) -> Value {
    json!({"$ref":format!("#/components/schemas/{name}")})
}

fn request_body(
    schemas: &mut Map<String, Value>,
    operation: &str,
    mut schema: Value,
    required: bool,
) -> Value {
    let name = format!("{operation}Body");
    schema["title"] = json!(name);
    schemas.insert(name.clone(), schema);
    json!({"required":required,"content":{"application/json":{"schema":reference(&name)}}})
}

fn body_schema(
    schemas: &mut Map<String, Value>,
    mut schema: Value,
    definitions: Option<Value>,
) -> Value {
    if let Some(Value::Object(definitions)) = definitions {
        if let Some(name) = definition_name(&schema) {
            schema = definitions[name].clone();
        }
        add_referenced_definitions(schemas, &schema, &definitions);
    }
    rewrite_refs(&mut schema);
    schema
}

fn definition_name(schema: &Value) -> Option<&str> {
    schema.get("$ref")?.as_str()?.strip_prefix("#/$defs/")
}

// Shared definitions retain their type names. A request-body component owns
// the root shape and references only the nested definitions it uses.
fn add_referenced_definitions(
    schemas: &mut Map<String, Value>,
    schema: &Value,
    definitions: &Map<String, Value>,
) {
    match schema {
        Value::Object(fields) => {
            if let Some(name) = definition_name(schema)
                && !schemas.contains_key(name)
            {
                let definition = &definitions[name];
                let mut component = definition.clone();
                rewrite_refs(&mut component);
                schemas.insert(name.into(), component);
                add_referenced_definitions(schemas, definition, definitions);
            }
            for value in fields.values() {
                add_referenced_definitions(schemas, value, definitions);
            }
        }
        Value::Array(items) => {
            for item in items {
                add_referenced_definitions(schemas, item, definitions);
            }
        }
        _ => {}
    }
}

fn remove(schema: &mut Value, field: &str) {
    if let Some(properties) = schema["properties"].as_object_mut() {
        properties.remove(field);
    }
    if let Some(required) = schema["required"].as_array_mut() {
        required.retain(|name| name != field);
    }
}

fn rewrite_refs(schema: &mut Value) {
    if *schema == Value::Bool(true) {
        // Utoipa represents an unconstrained JSON schema with a typeless Object.
        *schema = json!({"type":null});
    }
    let Some(fields) = schema.as_object_mut() else {
        return;
    };
    fields.remove("$schema");
    if let Some(constant) = fields.remove("const") {
        fields.insert("enum".into(), json!([constant]));
    }
    if !["type", "$ref", "oneOf", "allOf", "anyOf"]
        .iter()
        .any(|key| fields.contains_key(*key))
    {
        fields.insert("type".into(), Value::Null);
    }
    let integer = fields.get("type").is_some_and(|kind| {
        kind == "integer"
            || kind.as_array().is_some_and(|kinds| {
                kinds.len() == 2
                    && kinds.contains(&json!("integer"))
                    && kinds.contains(&json!("null"))
            })
    });
    if integer && !fields.contains_key("format") {
        fields.insert("format".into(), json!("int64"));
    }
    if fields
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        fields.remove("required");
    }
    if let Some(id) = fields.get_mut("$ref")
        && let Some(name) = id.as_str().and_then(|id| id.strip_prefix("#/$defs/"))
    {
        *id = json!(format!("#/components/schemas/{name}"));
    }
    if let Some(properties) = fields.get_mut("properties").and_then(Value::as_object_mut) {
        for value in properties.values_mut() {
            rewrite_refs(value);
        }
    }
    for key in ["items", "additionalProperties"] {
        if let Some(value) = fields.get_mut(key)
            && !(key == "additionalProperties" && value.is_boolean())
        {
            rewrite_refs(value);
        }
    }
    for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
        if let Some(values) = fields.get_mut(key).and_then(Value::as_array_mut) {
            for value in values {
                rewrite_refs(value);
            }
        }
    }
}

fn parameter(name: &str, position: &str, required: bool, schema: Value) -> Value {
    json!({"name":name,"in":position,"required":required,"schema":schema})
}
fn header(description: &str) -> Value {
    json!({"description":description,"schema":{"type":"string"}})
}
fn version_header() -> Value {
    json!({(SERVER_VERSION):header("Release of the responding daemon.")})
}

fn device() -> Value {
    json!({"type":"object","required":["deviceId","name"],"properties":{
        "deviceId":{"type":"string"},"name":{"type":"string"},
        "issuedAt":{"type":"integer","format":"int64"},"revokedAt":{"type":["integer","null"],"format":"int64"}
    }})
}

fn openapi_router<S: Clone + Send + Sync + 'static>() -> OpenApiRouter<S> {
    let (tags, groups) = resources::navigation();
    let document: OpenApi = serde_json::from_value(json!({
        "openapi":"3.1.0","info":{"title":"AgentMux management","version":RELEASE,
          "description":"Manage ACP sessions, Work resources and normalized events. The local owner socket authenticates the operating-system user. Network requests require a paired device credential. Member tools use a connection-scoped grant on the local socket."},
        "paths":{},
        "tags":tags,
        "x-tagGroups":groups,
        "components":{
            "securitySchemes":{"daemonBearer":{"type":"http","scheme":"bearer"}},
            "schemas":{"Fault":{"type":"object","required":["kind","message"],"properties":{
                "kind":{"type":"string"},"message":{"type":"string"}
            }}}
        }
    })).expect("valid REST document");
    OpenApiRouter::with_openapi(document)
}

pub fn document() -> OpenApi {
    router(true).1
}

pub fn export() -> String {
    let mut document = serde_json::to_value(document()).expect("serialize REST contract");
    document.sort_all_objects();
    format!(
        "{}\n",
        serde_json::to_string_pretty(&document).expect("encode REST contract")
    )
}
