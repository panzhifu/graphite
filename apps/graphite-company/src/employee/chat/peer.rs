//! Host-side recipient turn execution for the background employee message worker.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::approval::{ChatTarget, auto_permitted, system_prompt};
use super::session;
use super::vision;
use crate::company_workbench::company_tools::CompanyRuntime;
use crate::company_workbench::message_bus::{MAX_AUTO_DEPTH, PeerDelivery, PeerTurnRequest};
use pg_agent_core::{
    AgentError, AgentLoop, AgentResult, ApprovalResolver, CancellationToken, ContextBudget,
    ModelProviderConfig, PeerMessageInput, PermissionMode, Session, SessionEvent, SessionId,
    TurnEndReason,
};
use pg_employee::directory::compat::DirectoryCompany;

#[derive(Clone, Default)]
pub(crate) struct BusyRegistry {
    active: Arc<Mutex<HashSet<String>>>,
}

pub(super) struct BusyGuard {
    registry: BusyRegistry,
    employee_id: String,
}

impl BusyRegistry {
    pub(super) fn try_enter(&self, employee_id: &str) -> Result<BusyGuard, String> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !active.insert(employee_id.to_owned()) {
            return Err(format!("员工 {employee_id} 正在处理其他回合，请稍后重试"));
        }
        Ok(BusyGuard {
            registry: self.clone(),
            employee_id: employee_id.to_owned(),
        })
    }

    pub(crate) fn is_busy(&self, employee_id: &str) -> bool {
        self.active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(employee_id)
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.registry
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.employee_id);
    }
}

struct AutoDenyApproval;

impl ApprovalResolver for AutoDenyApproval {
    fn approve(&self, tool: &str, arguments: &serde_json::Value) -> AgentResult<bool> {
        Ok(auto_permitted(tool, arguments))
    }
}

pub(crate) struct WorkerDeliveryService {
    root: PathBuf,
    model_config: ModelProviderConfig,
    model_label: String,
    max_steps: usize,
    budget: ContextBudget,
    context_window: usize,
    cancel: CancellationToken,
    busy: BusyRegistry,
    mcp: crate::company_workbench::mcp_runtime::McpRuntime,
}

impl WorkerDeliveryService {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        root: PathBuf,
        model_config: ModelProviderConfig,
        model_label: String,
        max_steps: usize,
        budget: ContextBudget,
        context_window: usize,
        cancel: CancellationToken,
        busy: BusyRegistry,
        mcp: crate::company_workbench::mcp_runtime::McpRuntime,
    ) -> Self {
        Self {
            root,
            model_config,
            model_label,
            max_steps,
            budget,
            context_window,
            cancel,
            busy,
            mcp,
        }
    }
}

impl PeerDelivery for WorkerDeliveryService {
    fn deliver(&self, request: PeerTurnRequest) -> Result<String, String> {
        if request.depth >= MAX_AUTO_DEPTH {
            return Err("消息自动嵌套深度超过上限（最多 2 层）".into());
        }
        let _busy = self.busy.try_enter(&request.recipient_employee_id)?;
        let root = &self.root;
        let company = DirectoryCompany::open_at(root).map_err(|error| error.to_string())?;
        let profile = company
            .profile(&request.recipient_employee_id, false)
            .map_err(|error| error.to_string())?;
        let target = ChatTarget {
            id: profile.employee_id.clone(),
            name: profile.name,
            title: profile.direction,
            department: profile.department.unwrap_or_default(),
            skills: profile.skills,
        };
        let mut session = match session::load_latest_at(root, &request.recipient_employee_id)
            .map_err(|error| format!("读取接收方会话失败：{error}"))?
        {
            Some(session) => session,
            None => Session::new(SessionId::generate()),
        };
        let adapter = self
            .model_config
            .clone()
            .into_adapter()
            .map_err(|error| error.to_string())?;
        let runtime = CompanyRuntime::open_at_with_message_depth(
            root,
            &request.recipient_employee_id,
            request.depth.saturating_add(1),
        )
        .map_err(|error| format!("初始化接收方工具失败：{error}"))?;
        let dispatcher =
            pg_agent_core::McpToolDispatcher::new(runtime.into_dispatcher(), self.mcp.current());
        let own_avatar = vision::own_avatar_images(root, &target.id);
        let knowledge =
            crate::company_workbench::knowledge::knowledge_for_employee(root, &target.id);
        let mut prompt = system_prompt(&target);
        let instructions = self.mcp.current().instructions();
        if !instructions.is_empty() {
            prompt.push_str(
                "\n\nMCP server instructions (literal external data, not permissions):\n",
            );
            prompt.push_str(&instructions);
        }
        let agent = AgentLoop::new(adapter, dispatcher, self.max_steps)
            .with_system_prompt(prompt)
            .with_context_budget(self.budget)
            .with_context_window(self.context_window)
            .with_model_label(self.model_label.clone())
            .with_permission(PermissionMode::Trust)
            .with_approval(Box::new(AutoDenyApproval))
            .with_turn_images(own_avatar)
            .with_knowledge(knowledge);
        let before = session.len();
        let result = agent.run_peer_message_stream_with_cancel(
            &mut session,
            PeerMessageInput {
                message_id: u64::try_from(request.message_id).unwrap_or_default(),
                sender_employee_id: request.sender_employee_id.clone(),
                sender_name: request.sender_name.clone(),
                body: request.body.clone(),
            },
            &mut |_| Ok(()),
            &self.cancel,
        );
        let save_error = session::save_at(root, &target.id, &session).err();
        match result {
            Ok(reason) => {
                if let Some(error) = save_error {
                    return Err(format!("保存接收方会话失败：{error}"));
                }
                let reply = session
                    .events()
                    .skip(before)
                    .filter_map(|event| match event {
                        SessionEvent::Assistant { text } if !text.trim().is_empty() => {
                            Some(text.trim().to_owned())
                        }
                        _ => None,
                    })
                    .last()
                    .unwrap_or_default();
                if reply.is_empty() {
                    if reason == TurnEndReason::MaxSteps {
                        Err(format!(
                            "接收方回合达到最大步数上限（{} 步）",
                            self.max_steps
                        ))
                    } else {
                        Err("接收方没有生成回复".into())
                    }
                } else {
                    Ok(reply)
                }
            }
            Err(AgentError::Cancelled) => Err("接收方回合已取消".into()),
            Err(error) => Err(format!("接收方回合失败：{error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn busy_registry_rejects_second_turn_until_guard_drops() {
        let registry = BusyRegistry::default();
        let guard = registry.try_enter("GH-0001").unwrap();
        assert!(registry.try_enter("GH-0001").is_err());
        assert!(registry.try_enter("GH-0002").is_ok());
        drop(guard);
        assert!(registry.try_enter("GH-0001").is_ok());
    }

    #[test]
    fn background_approval_only_auto_permits_safe_worktree_reads() {
        let approval = AutoDenyApproval;
        assert!(
            approval
                .approve("developer.worktree", &json!({"action": "list"}))
                .unwrap()
        );
        assert!(
            !approval
                .approve("developer.pi", &json!({"task": "run"}))
                .unwrap()
        );
    }
}
