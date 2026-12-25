mod dispatch;
mod journal;

use std::collections::BTreeMap;
use std::fmt;

use crate::{ToolCatalog, ToolMetadata, ToolSpec};
use serde_json::Value;

/// The host supplies identity separately from the untrusted tool arguments.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Principal {
    User(String),
    Agent(String),
    Workflow(String),
    Plugin(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessDenied;

impl fmt::Display for AccessDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("tool unavailable")
    }
}
impl std::error::Error for AccessDenied {}

type Authorizer<P> = dyn Fn(&P, &ToolSpec, Option<&Value>) -> bool + Send + Sync;

pub struct ToolRuntime<B, P = Principal> {
    catalog: ToolCatalog,
    bindings: BTreeMap<String, B>,
    authorize: Box<Authorizer<P>>,
    metadata: BTreeMap<String, ToolMetadata>,
    journal: journal::Journal<P>,
}

impl<B, P> Default for ToolRuntime<B, P> {
    fn default() -> Self {
        Self {
            catalog: ToolCatalog::new(),
            bindings: BTreeMap::new(),
            authorize: Box::new(|_, _, _| false),
            metadata: BTreeMap::new(),
            journal: journal::Journal::default(),
        }
    }
}

impl<B, P> ToolRuntime<B, P> {
    pub fn new() -> Self {
        Self::default()
    }

    /// None checks visibility. Invocation requires both visibility and permission
    /// for the supplied arguments, even when discovery succeeded earlier.
    pub fn with_authorizer(
        mut self,
        check: impl Fn(&P, &ToolSpec, Option<&Value>) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.authorize = Box::new(check);
        self
    }

    pub fn register(&mut self, spec: ToolSpec, binding: B) -> bool {
        let name = spec.name.clone();
        if name.trim().is_empty() || !self.catalog.insert(spec) {
            return false;
        }
        self.bindings.insert(name, binding);
        true
    }

    /// For host registration and inspection only. Expose discover to callers.
    pub fn catalog(&self) -> &ToolCatalog {
        &self.catalog
    }

    pub fn discover(&self, principal: &P) -> Vec<ToolSpec> {
        self.catalog
            .specs
            .values()
            .filter(|spec| (self.authorize)(principal, spec, None))
            .cloned()
            .collect()
    }

    pub fn allows(&self, principal: &P, name: &str, arguments: &Value) -> bool {
        self.catalog.get(name).is_some_and(|spec| {
            (self.authorize)(principal, spec, None)
                && (self.authorize)(principal, spec, Some(arguments))
        })
    }

    pub fn invoke<R>(
        &self,
        principal: &P,
        name: &str,
        arguments: &Value,
        execute: impl FnOnce(&B, &Value) -> R,
    ) -> Result<R, AccessDenied> {
        if self.metadata.contains_key(name) || !self.allows(principal, name, arguments) {
            return Err(AccessDenied);
        }
        Ok(execute(
            self.bindings.get(name).ok_or(AccessDenied)?,
            arguments,
        ))
    }
}
