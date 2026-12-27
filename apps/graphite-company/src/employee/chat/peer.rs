//! Host-side recipient turn execution for the persistent employee message bus.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::approval::{
    ChatEvent, ChatTarget, auto_permitted, request_human_approval, system_prompt,
};
use super::session;
use super::vision;
use crate::company_workbench::company_tools::CompanyRuntime;
use crate::company_workbench::message_bus::{
    MAX_AUTO_APPROVALS, MAX_AUTO_DELIVERIES, MAX_AUTO_DEPTH, PeerDelivery, PeerTurnRequest,
};
use pg_agent_core::{
    AgentError, AgentLoop, AgentResult, ApprovalResolver, CancellationToken, ContextBudget,
    ModelProviderConfig, PeerMessageInput, PermissionMode, Session, SessionEvent, SessionId,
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

struct PeerInner {
    root: PathBuf,
    model_config: ModelProviderConfig,
    model_label: String,
    max_steps: usize,
    budget: ContextBudget,
    context_window: usize,
    events: async_channel::Sender<ChatEvent>,
    cancel: CancellationToken,
    busy: BusyRegistry,
    deliveries: AtomicUsize,
}

#[derive(Clone)]
pub(super) struct PeerDeliveryService {
    inner: Arc<PeerInner>,
    depth: u8,
}

impl PeerDeliveryService {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        root: PathBuf,
        model_config: ModelProviderConfig,
        model_label: String,
        max_steps: usize,
        budget: ContextBudget,
        context_window: usize,
        events: async_channel::Sender<ChatEvent>,
        cancel: CancellationToken,
        busy: BusyRegistry,
    ) -> Self {
        Self {
            inner: Arc::new(PeerInner {
                root,
                model_config,
                model_label,
                max_steps,
                budget,
                context_window,
                events,
                cancel,
                busy,
                deliveries: AtomicUsize::new(0),
            }),
            depth: 0,
        }
    }
}

struct PeerApproval {
    events: async_channel::Sender<ChatEvent>,
    cancel: CancellationToken,
    agent: Option<String>,
    remaining: Mutex<usize>,
}

impl ApprovalResolver for PeerApproval {
    fn approve(&self, tool: &str, arguments: &serde_json::Value) -> AgentResult<bool> {
        if auto_permitted(tool, arguments) {
            return Ok(true);
        }
        {
            let mut remaining = self
                .remaining
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if *remaining == 0 {
                return Ok(false);
            }
            *remaining -= 1;
        }
        request_human_approval(
            &self.events,
            &self.cancel,
            self.agent.as_deref(),
            tool,
            arguments,
        )
    }
}

impl PeerDelivery for PeerDeliveryService {
    fn deliver(&self, request: PeerTurnRequest) -> Result<String, String> {
        if self.depth >= MAX_AUTO_DEPTH {
            return Err("消息自动嵌套深度超过上限（最多 2 层）".into());
        }
        if self.inner.deliveries.fetch_add(1, Ordering::SeqCst) >= MAX_AUTO_DELIVERIES {
            return Err(format!(
                "单次顶层回合的自动消息投递次数超过上限（最多 {MAX_AUTO_DELIVERIES} 次）"
            ));
        }
        let _busy = self.inner.busy.try_enter(&request.recipient_employee_id)?;
        let root = &self.inner.root;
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
            .inner
            .model_config
            .clone()
            .into_adapter()
            .map_err(|error| error.to_string())?;
        let nested = Arc::new(PeerDeliveryService {
            inner: self.inner.clone(),
            depth: self.depth + 1,
        });
        let runtime = CompanyRuntime::open_at_with_delivery(
            root,
            &request.recipient_employee_id,
            Some(nested),
        )
        .map_err(|error| format!("初始化接收方工具失败：{error}"))?;
        let dispatcher = runtime.into_dispatcher();
        let approval = PeerApproval {
            events: self.inner.events.clone(),
            cancel: self.inner.cancel.clone(),
            agent: Some(target.name.clone()),
            remaining: Mutex::new(MAX_AUTO_APPROVALS),
        };
        let own_avatar = vision::own_avatar_images(root, &target.id);
        let knowledge =
            crate::company_workbench::knowledge::knowledge_for_employee(root, &target.id);
        let agent = AgentLoop::new(adapter, dispatcher, self.inner.max_steps)
            .with_system_prompt(system_prompt(&target))
            .with_context_budget(self.inner.budget)
            .with_context_window(self.inner.context_window)
            .with_model_label(self.inner.model_label.clone())
            .with_permission(PermissionMode::Trust)
            .with_approval(Box::new(approval))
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
            &self.inner.cancel,
        );
        let save_error = session::save_at(root, &target.id, &session).err();
        match result {
            Ok(_) => {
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
                    Err("接收方没有生成回复".into())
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
    fn peer_approval_allows_only_one_human_prompt_per_auto_turn() {
        let (tx, rx) = async_channel::unbounded();
        let approval = PeerApproval {
            events: tx,
            cancel: CancellationToken::default(),
            agent: Some("小蓝总".into()),
            remaining: Mutex::new(MAX_AUTO_APPROVALS),
        };
        assert!(
            approval
                .approve("developer.worktree", &json!({"action": "create"}))
                .unwrap()
        );
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| {
                approval
                    .approve("developer.pi", &json!({"task": "run"}))
                    .unwrap()
            });
            let event = rx.recv_blocking().unwrap();
            match event {
                ChatEvent::Approval {
                    agent, tool, reply, ..
                } => {
                    assert_eq!(agent.as_deref(), Some("小蓝总"));
                    assert_eq!(tool, "developer.pi");
                    reply.send(true).unwrap();
                }
                _ => panic!("unexpected event"),
            }
            assert!(handle.join().unwrap());
        });
        assert!(!approval.approve("developer.pi", &json!({})).unwrap());
    }
}
