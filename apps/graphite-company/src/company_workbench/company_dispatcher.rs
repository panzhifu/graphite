//! Owned `ToolDispatcher` adapter for one company agent conversation/step.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use pg_agent_core::{
    AgentError, AgentResult, CancellationToken, ToolDispatcher, ToolInvocation, ToolPreflight,
    ToolRisk, ToolSpec,
};
use pg_tool_api::ToolExposure;
use pg_tool_runtime::{ResolvedToolSet, ToolCall};
use serde_json::{Value, json};

use super::company_tools::{CompanyProfile, CompanyToolRegistry, refreshed_access};
use super::permission_policy::PermissionAccess;
use super::permission_tool::CompanyPermissionContext;
use super::tool_search::{TOOL_SEARCH_NAME, ToolSearchArgs, description_preview, tool_search_spec};

/// Owned `ToolDispatcher` adapter for one company agent conversation/step.
pub struct CompanyDispatcher {
    registry: Arc<CompanyToolRegistry>,
    profile: CompanyProfile,
    access: PermissionAccess,
    resolved: ResolvedToolSet,
    loaded: Mutex<Vec<String>>,
    pending_loaded: Mutex<Vec<String>>,
    ctx: Mutex<CompanyPermissionContext>,
    config_root: PathBuf,
}

impl CompanyDispatcher {
    pub(super) fn new(
        registry: Arc<CompanyToolRegistry>,
        profile: CompanyProfile,
        access: PermissionAccess,
        resolved: ResolvedToolSet,
        ctx: CompanyPermissionContext,
        loaded: Vec<String>,
    ) -> Self {
        let config_root = ctx.workspace.config_root.clone();
        Self {
            registry,
            profile,
            access,
            resolved,
            loaded: Mutex::new(loaded),
            pending_loaded: Mutex::new(Vec::new()),
            ctx: Mutex::new(ctx),
            config_root,
        }
    }

    pub fn profile(&self) -> CompanyProfile {
        self.profile
    }

    pub fn resolved(&self) -> &ResolvedToolSet {
        &self.resolved
    }

    fn has_deferred_tools(&self) -> bool {
        self.resolved
            .specs()
            .iter()
            .any(|spec| spec.exposure() == ToolExposure::Deferred)
    }

    fn deferred_spec(&self, name: &str) -> Option<&ToolSpec> {
        self.resolved
            .specs()
            .iter()
            .find(|spec| spec.name == name && spec.exposure() == ToolExposure::Deferred)
    }

    fn loaded_names(&self) -> Vec<String> {
        self.loaded
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn is_visible(&self, name: &str) -> bool {
        let loaded = self.loaded_names();
        self.resolved.specs().iter().any(|spec| {
            spec.name == name
                && (spec.exposure() == ToolExposure::Direct
                    || loaded.iter().any(|item| item == name))
        })
    }

    fn visible_specs(&self) -> Vec<ToolSpec> {
        let loaded = self.loaded_names();
        let mut specs: Vec<ToolSpec> = self
            .resolved
            .specs()
            .iter()
            .filter(|spec| spec.exposure() == ToolExposure::Direct)
            .cloned()
            .collect();
        if !self.has_deferred_tools() {
            return specs;
        }
        specs.push(tool_search_spec());
        for name in loaded {
            if let Some(spec) = self.deferred_spec(&name) {
                specs.push(spec.clone());
            }
        }
        specs
    }

    fn execute_tool_search(&self, arguments: &Value) -> AgentResult<String> {
        let args = ToolSearchArgs::parse(arguments)?;
        let query = args.query.trim();
        let limit = args.limit_usize();
        if !self.has_deferred_tools() {
            return Err(AgentError::UnknownTool(TOOL_SEARCH_NAME.into()));
        }
        let specs = self.resolved.specs();
        let index = cached_search_index(specs);
        let loaded_names = self.loaded_names();
        let mut names: Vec<String> = Vec::new();
        let mut already_loaded: Vec<String> = Vec::new();
        if let Some(exact) = index.exact_tool_match(query)
            && loaded_names.iter().any(|loaded| loaded == exact)
        {
            already_loaded.push(exact.to_owned());
        } else {
            let hits = index.search(&loaded_names, query, limit);
            names = hits.iter().map(|hit| hit.name.clone()).collect();
            if names.is_empty() {
                already_loaded = index
                    .search(&[], query, limit)
                    .into_iter()
                    .map(|hit| hit.name)
                    .filter(|name| loaded_names.iter().any(|loaded| loaded == name))
                    .collect();
            }
        }
        {
            let mut loaded = self
                .loaded
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let mut pending = self
                .pending_loaded
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            for name in &names {
                if !loaded.contains(name) {
                    loaded.push(name.clone());
                    pending.push(name.clone());
                }
            }
        }
        let tools: Vec<_> = names
            .iter()
            .filter_map(|name| self.deferred_spec(name))
            .map(|spec| {
                let required: Vec<&str> = spec
                    .parameters
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|values| values.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let mut value = json!({
                    "name": spec.name,
                    "description": description_preview(&spec.description),
                    "category": spec.meta.category,
                    "required": required,
                });
                if let Some(guidance) = &spec.meta.guidance {
                    value["guidance"] = json!(description_preview(guidance));
                }
                value
            })
            .collect();
        let hint = if !tools.is_empty() {
            "Loaded tools are callable on the next step."
        } else if !already_loaded.is_empty() {
            "Matching tools are already loaded and callable now."
        } else {
            "No matching tools. Try another wording, a category name, or an exact tool name."
        };
        let value = json!({
            "loaded": names,
            "already_loaded": already_loaded,
            "tools": tools,
            "hint": hint,
        });
        serde_json::to_string(&value)
            .map_err(|error| AgentError::InvalidArguments(format!("serialize result: {error}")))
    }

    fn execute_call(
        &self,
        name: &str,
        arguments: &Value,
        call: &ToolCall<'_>,
    ) -> AgentResult<String> {
        if name == TOOL_SEARCH_NAME {
            if !self.has_deferred_tools() {
                return Err(AgentError::UnknownTool(name.into()));
            }
            return self.execute_tool_search(arguments);
        }
        if !self.is_visible(name) {
            if let Some(reason) = self.unavailable_reason(name) {
                return Err(AgentError::InvalidArguments(reason));
            }
            return Err(AgentError::UnknownTool(name.into()));
        }
        let mut ctx = self.ctx.lock().map_err(|_| AgentError::ToolFailed {
            name: name.into(),
            message: "company tool context unavailable".into(),
        })?;
        let live = refreshed_access(&self.access, &ctx.permissions, &ctx.org);
        self.registry
            .execute_resolved(&live, &self.resolved, name, &mut ctx, call, arguments)
    }
}

struct HashTextEmbedder(pg_memory::HashEmbedder);

impl pg_tool_search::TextEmbedder for HashTextEmbedder {
    fn embed(&self, text: &str) -> Vec<f32> {
        use pg_memory::Embedder as _;
        self.0.embed(text).unwrap_or_default()
    }
}

const SEARCH_INDEX_CACHE_CAPACITY: usize = 8;

struct CachedSearchIndex {
    specs: Vec<ToolSpec>,
    index: Arc<pg_tool_search::ToolSearchIndex>,
}

/// Reuse the prebuilt index while the resolved tool catalog is unchanged.
/// Plugin installs or MCP hot reload change the specs and naturally miss the cache.
fn cached_search_index(specs: &[ToolSpec]) -> Arc<pg_tool_search::ToolSearchIndex> {
    static CACHE: OnceLock<Mutex<Vec<CachedSearchIndex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(position) = cache.iter().position(|entry| entry.specs == specs) {
        let entry = cache.remove(position);
        let index = Arc::clone(&entry.index);
        cache.push(entry);
        return index;
    }
    let index = Arc::new(pg_tool_search::ToolSearchIndex::new_with_embedder(
        specs,
        Arc::new(HashTextEmbedder(pg_memory::HashEmbedder::default())),
    ));
    if cache.len() >= SEARCH_INDEX_CACHE_CAPACITY {
        cache.remove(0);
    }
    cache.push(CachedSearchIndex {
        specs: specs.to_vec(),
        index: Arc::clone(&index),
    });
    index
}

impl ToolDispatcher for CompanyDispatcher {
    fn specs(&self) -> Vec<ToolSpec> {
        self.visible_specs()
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        if name == TOOL_SEARCH_NAME {
            return self.has_deferred_tools().then_some(ToolRisk::ReadOnly);
        }
        if !self.is_visible(name) {
            return None;
        }
        self.resolved
            .specs()
            .iter()
            .find(|spec| spec.name == name)
            .map(|spec| spec.risk)
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        if name == TOOL_SEARCH_NAME {
            return self.has_deferred_tools();
        }
        if !self.is_visible(name) {
            return false;
        }
        let Ok(ctx) = self.ctx.lock() else {
            return false;
        };
        let live = refreshed_access(&self.access, &ctx.permissions, &ctx.org);
        self.registry.allows(self.profile, &live, name, arguments)
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        let token = CancellationToken::default();
        let call = ToolCall::new("", "", &token);
        self.execute_call(name, arguments, &call)
    }

    fn preflight(&self, call: &ToolInvocation<'_>) -> ToolPreflight {
        super::tool_hooks::preflight(&self.config_root, call)
    }

    fn postflight(
        &self,
        call: &ToolInvocation<'_>,
        output: AgentResult<String>,
    ) -> AgentResult<String> {
        super::tool_hooks::postflight(&self.config_root, call, output)
    }

    fn unavailable_reason(&self, name: &str) -> Option<String> {
        let loaded = self.loaded_names();
        (self.deferred_spec(name).is_some() && !loaded.iter().any(|item| item == name)).then(|| {
            format!(
                "TOOL_NOT_LOADED: {name} is a deferred tool whose schema is not loaded; call tool_search with query \"select:{name}\" (or keywords) before calling it."
            )
        })
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        let tool_call = ToolCall::new(
            call.session_id.as_str(),
            call.call_id.as_str(),
            call.cancellation,
        )
        .with_invocation(call);
        self.execute_call(call.name, call.arguments, &tool_call)
    }

    fn drain_loaded_tools(&self) -> Vec<String> {
        let mut pending = self
            .pending_loaded
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut *pending)
    }
}

#[cfg(test)]
#[path = "company_dispatcher_tests.rs"]
mod tests;
