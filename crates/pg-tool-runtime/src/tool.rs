//! Typed tool contract and object-safe dispatch boundary.

use std::collections::BTreeMap;
use std::time::Duration;

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_api::{
    ToolCapabilities, ToolCapability, ToolContent, ToolMeta, ToolOutputSpec, ToolResult,
};
use schemars::{JsonSchema, Schema, SchemaGenerator, schema_for};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Three-state nullable field: missing, explicit null, or a typed value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NullableField<T>(pub Option<Option<T>>);

impl<T> Default for NullableField<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> NullableField<T> {
    pub fn is_missing(&self) -> bool {
        self.0.is_none()
    }

    pub fn is_null(&self) -> bool {
        matches!(self.0, Some(None))
    }

    pub fn value(&self) -> Option<&T> {
        self.0.as_ref().and_then(|value| value.as_ref())
    }

    pub fn into_value(self) -> Option<T> {
        self.0.flatten()
    }
}

impl<T: Serialize> Serialize for NullableField<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match &self.0 {
            Some(Some(value)) => value.serialize(serializer),
            _ => serializer.serialize_none(),
        }
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for NullableField<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        if value.is_null() {
            Ok(Self(Some(None)))
        } else {
            T::deserialize(value)
                .map(|value| Self(Some(Some(value))))
                .map_err(serde::de::Error::custom)
        }
    }
}

impl<T: JsonSchema> JsonSchema for NullableField<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        Option::<T>::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        generator.subschema_for::<Option<T>>()
    }
}

/// Empty argument object for tools that take no parameters.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

/// Serialize typed arguments back into the domain handler boundary.
pub fn serialize_args<T: Serialize>(args: &T) -> AgentResult<Value> {
    serde_json::to_value(args)
        .map_err(|error| AgentError::InvalidArguments(format!("serialize arguments: {error}")))
}

/// Per-turn listing context. Tools may use it to produce dynamic descriptions
/// or to opt out of a turn's manifest via `should_list`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListToolsContext {
    pub session_id: Option<String>,
    pub actor: Option<String>,
    pub profile: Option<String>,
    pub workspace: Option<String>,
    pub project_id: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

impl ListToolsContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn with_actor(mut self, actor: impl Into<String>) -> Self {
        self.actor = Some(actor.into());
        self
    }

    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }

    pub fn with_workspace(mut self, workspace: impl Into<String>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    pub fn with_project(mut self, project_id: impl Into<String>) -> Self {
        self.project_id = Some(project_id.into());
        self
    }

    pub fn with_attribute(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes.insert(key.into(), value.into());
        self
    }
}

/// Convert a schemars schema into the provider-facing object schema shape.
pub fn schema_for_type<T: JsonSchema>() -> Value {
    let mut value = serde_json::to_value(schema_for!(T))
        .unwrap_or_else(|_| serde_json::json!({"type": "object"}));
    if let Some(object) = value.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
    }
    value
}

/// Generic tool implementation. Implementations are not object-safe because
/// they carry typed `Args` and `Output`; the runtime stores [`ToolDispatch`].
pub trait Tool<C>: Send + Sync {
    type Args: DeserializeOwned + JsonSchema + Send + 'static;
    type Output: ToolResult;

    fn name(&self) -> &str;

    fn description(&self, ctx: &ListToolsContext) -> String;

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        schema_for_type::<Self::Args>()
    }

    fn risk(&self) -> ToolRisk;

    fn capability(&self) -> Option<ToolCapability> {
        None
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta::default()
    }

    fn capabilities(&self) -> ToolCapabilities {
        ToolCapabilities::from_risk(self.risk())
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec::default()
    }

    fn should_list(&self, _ctx: &ListToolsContext) -> bool {
        true
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<Self::Args> {
        serde_json::from_value(arguments)
            .map_err(|error| AgentError::InvalidArguments(format!("invalid arguments: {error}")))
    }

    fn execute(
        &self,
        ctx: &mut C,
        call: &ToolCall<'_>,
        args: Self::Args,
    ) -> AgentResult<Self::Output>;

    fn render(&self, _arguments: &Value, output: &str) -> Vec<ToolContent> {
        vec![ToolContent::text(output)]
    }
}

/// Object-safe runtime contract. JSON encoding/decoding happens at this
/// boundary; implementations validate through their typed `Tool::Args`.
pub trait ToolDispatch<C>: Send + Sync {
    fn name(&self) -> String;

    fn spec(&self, ctx: &ListToolsContext) -> ToolSpec;

    fn capability(&self) -> Option<ToolCapability>;

    fn output(&self) -> ToolOutputSpec;

    fn timeout(&self) -> Option<Duration>;

    fn should_list(&self, ctx: &ListToolsContext) -> bool;

    fn execute(&self, ctx: &mut C, call: &ToolCall<'_>, arguments: &Value) -> AgentResult<String>;

    fn render(&self, arguments: &Value, output: &str) -> Vec<ToolContent>;
}

/// Type-erased adapter connecting a typed [`Tool`] to [`ToolDispatch`].
pub struct ToolAdapter<T> {
    tool: T,
}

impl<T> ToolAdapter<T> {
    pub fn new(tool: T) -> Self {
        Self { tool }
    }

    pub fn into_inner(self) -> T {
        self.tool
    }
}

impl<C, T> ToolDispatch<C> for ToolAdapter<T>
where
    T: Tool<C> + 'static,
{
    fn name(&self) -> String {
        self.tool.name().to_owned()
    }

    fn spec(&self, ctx: &ListToolsContext) -> ToolSpec {
        let risk = self.tool.risk();
        ToolSpec {
            name: self.tool.name().to_owned(),
            description: self.tool.description(ctx),
            parameters: self.tool.schema(ctx),
            risk,
            meta: self.tool.meta(),
            capabilities: self.tool.capabilities(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        self.tool.capability()
    }

    fn output(&self) -> ToolOutputSpec {
        self.tool.output()
    }

    fn timeout(&self) -> Option<Duration> {
        self.tool
            .capabilities()
            .timeout_ms
            .map(Duration::from_millis)
    }

    fn should_list(&self, ctx: &ListToolsContext) -> bool {
        self.tool.should_list(ctx)
    }

    fn execute(&self, ctx: &mut C, call: &ToolCall<'_>, arguments: &Value) -> AgentResult<String> {
        let args = self.tool.parse_args(arguments.clone())?;
        let output = self.tool.execute(ctx, call, args)?;
        output
            .render_text()
            .map_err(|message| AgentError::ToolFailed {
                name: self.tool.name().to_owned(),
                message: format!("serialize tool output: {message}"),
            })
    }

    fn render(&self, arguments: &Value, output: &str) -> Vec<ToolContent> {
        self.tool.render(arguments, output)
    }
}

/// Per-call identity and cancellation passed to every tool body.
pub struct ToolCall<'a> {
    pub session_id: &'a str,
    pub call_id: &'a str,
    pub cancellation: &'a CancellationToken,
    pub invocation: Option<&'a ToolInvocation<'a>>,
}

impl<'a> ToolCall<'a> {
    pub fn new(session_id: &'a str, call_id: &'a str, cancellation: &'a CancellationToken) -> Self {
        Self {
            session_id,
            call_id,
            cancellation,
            invocation: None,
        }
    }

    pub fn with_invocation(mut self, invocation: &'a ToolInvocation<'a>) -> Self {
        self.invocation = Some(invocation);
        self
    }

    /// Emit a progress update to the host while a tool is running.
    pub fn emit_progress(&self, progress: pg_tool_api::ToolProgress) {
        if let Some(callback) = self.invocation.and_then(|invocation| invocation.progress) {
            callback(progress);
        }
    }
}

/// Items produced by tools that stream progress before their terminal result.
#[derive(Debug)]
pub enum ToolStreamItem<T> {
    Progress(pg_tool_api::ToolProgress),
    Terminal(pg_agent_core::AgentResult<T>),
}

pub fn terminal_only<T>(result: pg_agent_core::AgentResult<T>) -> Vec<ToolStreamItem<T>> {
    vec![ToolStreamItem::Terminal(result)]
}

pub fn with_progress<T>(
    progress: impl IntoIterator<Item = pg_tool_api::ToolProgress>,
    result: pg_agent_core::AgentResult<T>,
) -> Vec<ToolStreamItem<T>> {
    let mut items: Vec<ToolStreamItem<T>> =
        progress.into_iter().map(ToolStreamItem::Progress).collect();
    items.push(ToolStreamItem::Terminal(result));
    items
}

use pg_agent_core::{CancellationToken, ToolInvocation};

/// Opaque handle returned when a tool is registered. Disposing it only removes
/// the exact generation that was registered; a replacement with the same name
/// is left untouched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub(crate) name: String,
    pub(crate) generation: u64,
    pub(crate) scope: Option<String>,
}

impl Registration {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    EmptyName,
    DuplicateName,
}
