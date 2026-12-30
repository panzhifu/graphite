use super::{AgentInfo, ChildAccess, Collaboration};
use crate::{
    AgentError, AgentResult, ToolDispatcher, ToolInvocation, ToolPreflight, ToolRisk, ToolSpec,
};
use serde_json::Value;
use std::sync::Arc;

pub(crate) struct Delegated {
    lead: Arc<dyn ToolDispatcher>,
    ancestors: Vec<(AgentInfo, Box<dyn ToolDispatcher>)>,
    info: AgentInfo,
    child: Box<dyn ToolDispatcher>,
    access: Arc<ChildAccess>,
}

impl Delegated {
    pub(super) fn new(
        config: &Collaboration,
        lead: Arc<dyn ToolDispatcher>,
        info: AgentInfo,
        lineage: Vec<AgentInfo>,
    ) -> Self {
        let ancestors = lineage
            .into_iter()
            .map(|parent| {
                let tools = (config.tools)(&parent);
                (parent, tools)
            })
            .collect();
        Self {
            lead,
            ancestors,
            child: (config.tools)(&info),
            info,
            access: config.access.clone(),
        }
    }

    fn allowed(&self, spec: &ToolSpec) -> bool {
        let name = spec.name.as_str();
        let grants = |tools: &dyn ToolDispatcher| {
            tools.risk(name) == Some(ToolRisk::ReadOnly) && tools.specs().contains(spec)
        };
        spec.risk == ToolRisk::ReadOnly
            && !name.starts_with("plugin.")
            && !matches!(
                name.rsplit('.').next(),
                Some("undo" | "redo" | "invoke_node_operation")
            )
            && self.child.risk(name) == Some(spec.risk)
            && (self.access)(&self.info, spec)
            && grants(self.lead.as_ref())
            && self
                .ancestors
                .iter()
                .all(|(info, tools)| (self.access)(info, spec) && grants(tools.as_ref()))
    }
}

impl ToolDispatcher for Delegated {
    fn specs(&self) -> Vec<ToolSpec> {
        self.child
            .specs()
            .into_iter()
            .filter(|s| self.allowed(s))
            .collect()
    }
    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.child
            .specs()
            .iter()
            .find(|s| s.name == name && self.allowed(s))
            .map(|s| s.risk)
    }
    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        Err(AgentError::UnknownTool(name.into()))
    }
    fn allows(&self, name: &str, arguments: &Value) -> bool {
        self.lead.allows(name, arguments)
            && self
                .ancestors
                .iter()
                .all(|(_, tools)| tools.allows(name, arguments))
            && self.child.allows(name, arguments)
    }
    fn preflight(&self, call: &ToolInvocation<'_>) -> ToolPreflight {
        self.child.preflight(call)
    }

    fn postflight(
        &self,
        call: &ToolInvocation<'_>,
        output: AgentResult<String>,
    ) -> AgentResult<String> {
        self.child.postflight(call, output)
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        if call.session_id != &self.info.session_id
            || call.agent != Some(self.info.path.as_str())
            || self.risk(call.name).is_none()
            || !self.allows(call.name, call.arguments)
        {
            return Err(AgentError::UnknownTool(call.name.into()));
        }
        self.child.execute_with(call)
    }

    fn drain_loaded_tools(&self) -> Vec<String> {
        self.child.drain_loaded_tools()
    }
}
