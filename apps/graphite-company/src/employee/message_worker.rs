//! Background worker that delivers queued company employee messages.
//!
//! One worker thread runs per company workbench window. It processes queued
//! deliveries in FIFO order, skips recipients currently running a chat turn,
//! and uses the configured model/key with automatic denial for high-risk tools
//! (background turns have no interactive approval surface).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::EmployeeView;
use super::chat::{BusyRegistry, ContextWindowCache, WorkerDeliveryService};
use super::speech::SpeechHub;
use crate::company_workbench::canvas_task_repository::CanvasTaskRepository;
use crate::company_workbench::failure_report;
use crate::company_workbench::ledger::TaskLedger;
use crate::company_workbench::message_bus::{
    MessageBus, PeerDelivery, PeerTurnRequest, QueuedDelivery,
};
use crate::company_workbench::model::{TaskId, TaskStatus};
use crate::company_workbench::orchestration;
use crate::company_workbench::orchestration::DurableOrchestrator;
use crate::company_workbench::permissions::{CompanyPermissions, capabilities};
use crate::company_workbench::workspace_store::CompanyWorkspace;
use gpui_kit::Context;
use pg_agent_core::{CancellationToken, ContextBudget, ModelProviderConfig};
use pg_employee::directory::compat::DirectoryCompany;
use pg_notify::{Notification, NotificationLevel, NotificationSink};

const LOG_TARGET: &str = "company.message_worker";
const WORKER_LANES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobOutcome {
    Done,
    Requeue,
}

struct LeaseHeartbeat {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl LeaseHeartbeat {
    fn start(db_path: PathBuf, effect_id: String, owner: String, lease_secs: i64) -> Self {
        let interval_secs = u64::try_from(lease_secs.max(3) / 3).unwrap_or(30).max(1);
        Self::start_with_interval(
            db_path,
            effect_id,
            owner,
            lease_secs,
            Duration::from_secs(interval_secs),
        )
    }

    fn start_with_interval(
        db_path: PathBuf,
        effect_id: String,
        owner: String,
        lease_secs: i64,
        interval: Duration,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let handle = std::thread::Builder::new()
            .name("company-outbox-heartbeat".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    let deadline = std::time::Instant::now() + interval;
                    while std::time::Instant::now() < deadline {
                        if thread_stop.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    if thread_stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let Ok(mut orchestrator) = DurableOrchestrator::open(&db_path) else {
                        return;
                    };
                    let now = orchestration::now_secs();
                    match orchestrator.heartbeat_effect(
                        &effect_id,
                        &owner,
                        std::process::id(),
                        now,
                        lease_secs,
                    ) {
                        Ok(true) => {}
                        Ok(false) => return,
                        Err(error) => {
                            log::warn!(target: LOG_TARGET, "outbox heartbeat failed: {error}");
                            return;
                        }
                    }
                }
            })
            .ok();
        Self { stop, handle }
    }
}

impl Drop for LeaseHeartbeat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Clone)]
pub(super) struct WorkerConfig {
    root: PathBuf,
    model_config: ModelProviderConfig,
    ai: pg_config::AiConfig,
    budget: ContextBudget,
    context_policy: pg_config::ContextPolicyConfig,
    mcp: crate::company_workbench::mcp_runtime::McpRuntime,
    notifications: Arc<dyn NotificationSink>,
    speech: SpeechHub,
}

pub(crate) struct MessageWorker {
    config: Arc<Mutex<Option<WorkerConfig>>>,
    stop: Arc<AtomicBool>,
}

impl MessageWorker {
    pub(super) fn new(busy: BusyRegistry, context_windows: ContextWindowCache) -> Self {
        let config: Arc<Mutex<Option<WorkerConfig>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let startup_done = Arc::new(AtomicBool::new(false));
        for slot in 0..WORKER_LANES {
            let thread_config = config.clone();
            let thread_stop = stop.clone();
            let thread_busy = busy.clone();
            let thread_context_windows = context_windows.clone();
            let thread_startup_done = startup_done.clone();
            let owner = format!("{}:{slot}", std::process::id());
            let _ = std::thread::Builder::new()
                .name(format!("company-message-worker-{slot}"))
                .spawn(move || {
                    while !thread_stop.load(Ordering::Relaxed) {
                        let Some(worker_config) = thread_config
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .clone()
                        else {
                            std::thread::sleep(Duration::from_millis(200));
                            continue;
                        };
                        match worker_tick(
                            &worker_config,
                            &thread_busy,
                            &thread_context_windows,
                            &owner,
                            &thread_startup_done,
                        ) {
                            Ok(true) => {}
                            Ok(false) => std::thread::sleep(Duration::from_millis(150)),
                            Err(error) => {
                                log::warn!(target: LOG_TARGET, "worker tick failed: {error}");
                                std::thread::sleep(Duration::from_millis(800));
                            }
                        }
                    }
                });
        }
        Self { config, stop }
    }

    pub(super) fn configure(&self, config: WorkerConfig) {
        *self
            .config
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(config);
    }

    pub(super) fn clear(&self) {
        *self
            .config
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
    }
}

impl Drop for MessageWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn worker_tick(
    config: &WorkerConfig,
    busy: &BusyRegistry,
    context_windows: &ContextWindowCache,
    owner: &str,
    startup_done: &AtomicBool,
) -> Result<bool, String> {
    let db_path = config.root.join("agent-company/agent_company.db");
    if !db_path.exists() {
        return Ok(false);
    }
    let now = orchestration::now_secs();
    let mut orchestrator =
        DurableOrchestrator::open(&db_path).map_err(|error| error.to_string())?;
    if !startup_done.swap(true, Ordering::AcqRel) {
        let requeued = orchestrator
            .recover_lost_effects(std::process::id(), now)
            .map_err(|error| error.to_string())?;
        if requeued > 0 {
            log::info!(target: LOG_TARGET, "recovered {requeued} lost outbox effects");
        }
        match orchestrator.prune_events_to_keep(orchestration::DEFAULT_EVENT_RETENTION) {
            Ok(outcome) if outcome.deleted > 0 => {
                log::info!(
                    target: LOG_TARGET,
                    "pruned {} company events through seq {}",
                    outcome.deleted,
                    outcome.pruned_through_seq
                );
            }
            Ok(_) => {}
            Err(error) => {
                log::warn!(target: LOG_TARGET, "event retention failed: {error}");
            }
        }
        match CanvasTaskRepository::open_in_workspace(&CompanyWorkspace::new(config.root.clone()))
            .and_then(|repository| TaskLedger::new(repository).reconcile_projection())
        {
            Ok(repaired) if repaired > 0 => {
                log::info!(target: LOG_TARGET, "repaired {repaired} task board entries");
            }
            Ok(_) => {}
            Err(error) => {
                log::warn!(target: LOG_TARGET, "task board reconciliation failed: {error}");
            }
        }
    }
    let Some(effect) = orchestrator
        .claim_next_effect(
            owner,
            std::process::id(),
            now,
            orchestration::DEFAULT_LEASE_SECS,
        )
        .map_err(|error| error.to_string())?
    else {
        return Ok(false);
    };
    let message_id = effect
        .payload
        .get("message_id")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| "outbox effect missing message_id".to_owned())?;
    let recipient = effect
        .payload
        .get("recipient_employee_id")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "outbox effect missing recipient_employee_id".to_owned())?;
    let mut bus = MessageBus::open(&db_path).map_err(|error| error.to_string())?;
    let Some((job, status)) = bus
        .delivery_job(message_id, &recipient)
        .map_err(|error| error.to_string())?
    else {
        let _ = orchestrator.complete_effect(&effect.effect_id);
        return Ok(true);
    };
    match status.as_str() {
        "replied" | "delivered" | "failed" | "cancelled" => {
            let _ = orchestrator.complete_effect(&effect.effect_id);
            return Ok(true);
        }
        "processing" => {
            let _ = bus.requeue_processing(message_id, &recipient);
        }
        _ => {}
    }
    if busy.is_busy(&job.recipient_employee_id) {
        let _ = orchestrator.release_effect(&effect.effect_id);
        return Ok(false);
    }
    let heartbeat = LeaseHeartbeat::start(
        db_path.clone(),
        effect.effect_id.clone(),
        owner.to_owned(),
        orchestration::DEFAULT_LEASE_SECS,
    );
    let outcome = process_job(&mut bus, &job, config, busy, context_windows);
    drop(heartbeat);
    match outcome {
        Ok(JobOutcome::Done) => {
            if let Err(error) = orchestrator.complete_effect(&effect.effect_id) {
                log::warn!(target: LOG_TARGET, "failed to complete outbox effect: {error}");
            }
            Ok(true)
        }
        Ok(JobOutcome::Requeue) => {
            let _ = orchestrator.release_effect(&effect.effect_id);
            Ok(false)
        }
        Err(error) => {
            let _ = orchestrator.fail_effect(&effect.effect_id, &error, true);
            Err(error)
        }
    }
}

fn process_job(
    bus: &mut MessageBus,
    job: &QueuedDelivery,
    config: &WorkerConfig,
    busy: &BusyRegistry,
    context_windows: &ContextWindowCache,
) -> Result<JobOutcome, String> {
    let (sender_name, recipient_name, active, role_ids) = resolve_names(&config.root, job)?;
    if !active {
        let error = "接收方已离职或不在任";
        if let Some(task_id) = job.task_id.as_deref() {
            crate::company_workbench::task_activity::record(
                task_id,
                crate::company_workbench::task_activity::TaskActivityStatus::Error,
                "message",
                format!("{recipient_name} {error}"),
            );
        }
        bus.mark_failed(job.message_id, &job.recipient_employee_id, error)
            .map_err(|error| error.to_string())?;
        report_failure(config, job, &sender_name, &recipient_name, error);
        return Ok(JobOutcome::Done);
    }
    let cancel = CancellationToken::default();
    let _prepared = busy.prepare_peer_cancel(&job.recipient_employee_id, cancel.clone());
    bus.mark_processing(job.message_id, &job.recipient_employee_id)
        .map_err(|error| error.to_string())?;
    if let Some(task_id) = job.task_id.as_deref() {
        crate::company_workbench::task_activity::record(
            task_id,
            crate::company_workbench::task_activity::TaskActivityStatus::Running,
            "message",
            format!("{recipient_name} 开始处理委派消息"),
        );
    }
    let selection = config
        .ai
        .resolve_selection(&job.recipient_employee_id, &role_ids);
    let backend_kind =
        crate::company_workbench::employee_backend::resolve_kind(&selection.agent_backend);
    let mut model_config = config.model_config.clone();
    model_config.model = selection.model.clone();
    model_config.reasoning_effort = selection.reasoning_effort;
    let model_info = if backend_kind.is_external() {
        context_windows
            .peek(&model_config)
            .unwrap_or_else(|| pg_agent_core::ModelContextInfo {
                context_window: pg_agent_core::DEFAULT_CONTEXT_WINDOW,
                max_output_tokens: None,
                reasoning: None,
                reasoning_levels: Vec::new(),
            })
    } else {
        context_windows.resolve(&model_config)
    };
    model_config.reasoning_effort = pg_agent_core::resolve_reasoning_effort(
        &model_info,
        model_config.reasoning_effort.as_deref(),
    );
    let policy = config
        .context_policy
        .for_model(&model_config.provider, &model_config.model);
    let context_spec = pg_agent_core::resolve_context_spec(
        pg_agent_core::ContextPolicy {
            auto: policy.auto,
            soft_limit_tokens: policy.soft_limit_tokens,
            threshold_percent: policy.threshold_percent,
            headroom_tokens: policy.headroom_tokens,
            reserve_tokens: policy.reserve_tokens,
            keep_recent_tokens: policy.keep_recent_tokens,
        },
        model_info.context_window,
        model_info.max_output_tokens,
    );
    let backend = crate::company_workbench::employee_backend::settings(&config.ai, backend_kind);
    let service = WorkerDeliveryService::new(
        config.root.clone(),
        model_config,
        selection.model,
        backend,
        config.ai.permission_mode.clone(),
        config.ai.agent_workdir.clone(),
        config.budget,
        context_spec,
        cancel,
        busy.clone(),
        job.priority,
        config.mcp.clone(),
        config.speech.clone(),
    );
    let request = PeerTurnRequest {
        message_id: job.message_id,
        thread_id: job.thread_id,
        sender_employee_id: job.sender_employee_id.clone(),
        sender_name: sender_name.clone(),
        recipient_employee_id: job.recipient_employee_id.clone(),
        recipient_name: recipient_name.clone(),
        body: job.body.clone(),
        task_id: job.task_id.clone(),
    };
    match service.deliver(request) {
        Ok(reply) => {
            let reply_id = bus
                .complete_reply(job.message_id, &job.recipient_employee_id, &reply)
                .map_err(|error| error.to_string())?;
            record_reply_audit(
                &config.root,
                &job.recipient_employee_id,
                &job.sender_employee_id,
                job.thread_id,
                reply_id,
            );
            if let Some(task_id) = job.task_id.as_deref() {
                crate::company_workbench::task_activity::record(
                    task_id,
                    crate::company_workbench::task_activity::TaskActivityStatus::Completed,
                    "message",
                    format!("{recipient_name} 已处理委派消息并回复"),
                );
            }
            config.notifications.notify(reply_notification(
                job.thread_id,
                &sender_name,
                &recipient_name,
                &reply,
            ));
        }
        Err(error) => {
            if error.contains("正在处理其他回合") {
                if let Some(task_id) = job.task_id.as_deref() {
                    crate::company_workbench::task_activity::record(
                        task_id,
                        crate::company_workbench::task_activity::TaskActivityStatus::Running,
                        "message",
                        "等待其他回合结束后重试",
                    );
                }
                let _ = bus.requeue_processing(job.message_id, &job.recipient_employee_id);
                return Ok(JobOutcome::Requeue);
            } else if error.contains("已取消") {
                if let Some(task_id) = job.task_id.as_deref() {
                    crate::company_workbench::task_activity::record(
                        task_id,
                        crate::company_workbench::task_activity::TaskActivityStatus::Error,
                        "message",
                        format!("{recipient_name} 已取消处理委派消息"),
                    );
                }
                bus.mark_cancelled(job.message_id, &job.recipient_employee_id)
                    .map_err(|db_error| db_error.to_string())?;
            } else {
                if let Some(task_id) = job.task_id.as_deref() {
                    crate::company_workbench::task_activity::record(
                        task_id,
                        crate::company_workbench::task_activity::TaskActivityStatus::Error,
                        "message",
                        format!("{recipient_name} 处理失败 · {error}"),
                    );
                }
                bus.mark_failed(job.message_id, &job.recipient_employee_id, &error)
                    .map_err(|db_error| db_error.to_string())?;
                report_failure(config, job, &sender_name, &recipient_name, &error);
            }
        }
    }
    Ok(JobOutcome::Done)
}

fn resolve_names(
    root: &std::path::Path,
    job: &QueuedDelivery,
) -> Result<(String, String, bool, Vec<String>), String> {
    let company = DirectoryCompany::open_at(root).map_err(|error| error.to_string())?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| error.to_string())?;
    let mut names: HashMap<String, (String, bool, Vec<String>)> = HashMap::new();
    for node in snapshot.employees {
        let id = node.employee_id.to_string();
        let active = pg_employee::directory::is_canvas_visible(node.profile.status);
        names.insert(
            id,
            (node.profile.name, active, node.profile.role_ids.clone()),
        );
    }
    let sender_name = names
        .get(&job.sender_employee_id)
        .map(|(name, _, _)| name.clone())
        .unwrap_or_else(|| job.sender_employee_id.clone());
    let (recipient_name, active, role_ids) = names
        .get(&job.recipient_employee_id)
        .cloned()
        .unwrap_or_else(|| (job.recipient_employee_id.clone(), false, Vec::new()));
    Ok((sender_name, recipient_name, active, role_ids))
}

fn record_reply_audit(
    root: &std::path::Path,
    recipient: &str,
    sender: &str,
    thread_id: i64,
    reply_id: i64,
) {
    let db_path = root.join("agent-company/agent_company.db");
    let Ok(mut permissions) = CompanyPermissions::open(&db_path) else {
        return;
    };
    let detail = format!("thread={thread_id} reply={reply_id}");
    if let Err(error) = permissions.record_audit(
        recipient,
        sender,
        "message.reply",
        Some(capabilities::MESSAGE_SEND),
        Some(&detail),
    ) {
        log::warn!(target: LOG_TARGET, "reply audit failed: {error}");
    }
}

fn report_failure(
    config: &WorkerConfig,
    job: &QueuedDelivery,
    sender_name: &str,
    recipient_name: &str,
    error: &str,
) {
    let report = failure_report::record_failure(
        &config.root,
        &job.recipient_employee_id,
        Some(&job.sender_employee_id),
        job.task_id.as_deref(),
        Some(job.message_id),
        Some(job.thread_id),
        error,
    );
    let report = match report {
        Ok(report) => report,
        Err(db_error) => {
            log::warn!(target: LOG_TARGET, "record failure report failed: {db_error}");
            return;
        }
    };
    if let Some(task_id) = job.task_id.as_deref() {
        block_task_on_failure(&config.root, task_id, error);
    }
    let compact = error.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut body: String = compact.chars().take(NOTIFICATION_PREVIEW_CHARS).collect();
    if compact.chars().count() > NOTIFICATION_PREVIEW_CHARS {
        body.push('…');
    }
    let mut body = format!("{recipient_name} 处理来自 {sender_name} 的消息失败：{body}");
    if let Some(task_id) = job.task_id.as_deref() {
        body.push_str(&format!("（task_id={task_id}）"));
    }
    let title = if report.l3_employee_id.is_some() {
        format!("L3 需要关注 · {recipient_name} 处理失败")
    } else {
        format!("{recipient_name} 处理失败")
    };
    let mut notification = Notification::new(title, body)
        .with_level(NotificationLevel::Error)
        .with_tag(format!("company-failure:{}", report.id));
    if let Some(l3) = report.l3_employee_id.as_deref() {
        notification = notification.with_action(format!("agent:{l3}"));
    } else if let Some(task_id) = job.task_id.as_deref() {
        notification = notification.with_action(format!("task:{task_id}"));
    }
    config.notifications.notify(notification);
}

fn block_task_on_failure(root: &std::path::Path, task_id: &str, error: &str) {
    let Ok(id) = TaskId::parse(task_id) else {
        return;
    };
    let workspace = CompanyWorkspace::new(root);
    let Ok(repository) = CanvasTaskRepository::open_in_workspace(&workspace) else {
        return;
    };
    let mut ledger = TaskLedger::new(repository);
    let Ok(task) = ledger.get(id) else {
        return;
    };
    if task.status().is_terminal() || task.status() == TaskStatus::Blocked {
        return;
    }
    if let Err(block_error) = ledger.block(id, format!("委派消息处理失败：{error}")) {
        log::warn!(target: LOG_TARGET, "block failed task {task_id} failed: {block_error}");
    }
}

const NOTIFICATION_PREVIEW_CHARS: usize = 120;

fn reply_notification(
    thread_id: i64,
    sender_name: &str,
    recipient_name: &str,
    reply: &str,
) -> Notification {
    let compact = reply.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut body: String = compact.chars().take(NOTIFICATION_PREVIEW_CHARS).collect();
    if compact.chars().count() > NOTIFICATION_PREVIEW_CHARS {
        body.push('…');
    }
    Notification::new(format!("{recipient_name} 回复了 {sender_name}"), body)
        .with_level(NotificationLevel::Info)
        .with_tag(format!("company-message-thread:{thread_id}"))
}

fn credential_key(provider: &str) -> String {
    match provider {
        pg_config::AI_PROVIDER_DEEPSEEK => "graphite://agent/deepseek".into(),
        other => format!("graphite://agent/{other}"),
    }
}

impl EmployeeView {
    /// Refresh the background worker's model configuration from current
    /// settings and the system credential store.
    pub(super) fn configure_message_worker(&mut self, cx: &mut Context<Self>) {
        let ai = self.config.ai.clone();
        let context_policy = self.config.context.clone();
        let root = pg_config::FileConfigStore::default_directory();
        let needs_key = !crate::company_workbench::employee_backend::has_external_backend(&ai)
            && pg_config::ai_requires_api_key(&ai.provider, &ai.base_url);
        if !needs_key {
            self.set_worker_config(root, ai, None, context_policy);
            return;
        }
        let key = credential_key(&ai.provider);
        let task = cx.read_credentials(&key);
        let weak = cx.weak_entity();
        cx.spawn(async move |_, cx| {
            let api_key = match task.await {
                Ok(Some((_, bytes))) => Some(String::from_utf8_lossy(&bytes).into_owned()),
                _ => None,
            };
            let _ = weak.update(cx, |view, cx| {
                view.set_worker_config(root, ai, api_key, context_policy);
                cx.notify();
            });
        })
        .detach();
    }

    fn set_worker_config(
        &mut self,
        root: PathBuf,
        ai: pg_config::AiConfig,
        api_key: Option<String>,
        context_policy: pg_config::ContextPolicyConfig,
    ) {
        if !crate::company_workbench::employee_backend::has_external_backend(&ai)
            && pg_config::ai_requires_api_key(&ai.provider, &ai.base_url)
            && api_key.is_none()
        {
            self.message_worker.clear();
            return;
        }
        let budget = ContextBudget::new(
            ai.context_max_events,
            ai.context_max_chars,
            ai.context_keep_recent,
        );
        let reasoning_effort = ai.reasoning_effort_value().map(str::to_owned);
        let ai_config = ai.clone();
        self.message_worker.configure(WorkerConfig {
            root,
            model_config: ModelProviderConfig {
                provider: ai.provider,
                api: ai.api,
                api_key,
                base_url: ai.base_url,
                model: ai.model,
                reasoning_effort,
            },
            ai: ai_config,
            budget,
            context_policy,
            mcp: self.mcp.clone(),
            notifications: Arc::new(self.notifications.clone()),
            speech: self.speech.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_notification_flattens_and_truncates_body() {
        let reply = format!("第一行\n\n  {}", "长".repeat(200));
        let notification = reply_notification(7, "甲", "乙", &reply);
        assert_eq!(notification.title, "乙 回复了 甲");
        assert_eq!(notification.level, NotificationLevel::Info);
        assert_eq!(
            notification.tag.as_deref(),
            Some("company-message-thread:7")
        );
        assert!(!notification.body.contains('\n'));
        assert_eq!(
            notification.body.chars().count(),
            NOTIFICATION_PREVIEW_CHARS + 1
        );
        assert!(notification.body.ends_with('…'));
    }

    #[test]
    fn failed_task_is_blocked_with_reason() {
        let dir = tempfile::tempdir().unwrap();
        let _directory = pg_employee::directory::EmployeeDirectory::open_at(dir.path()).unwrap();
        let workspace = CompanyWorkspace::new(dir.path());
        let repository = CanvasTaskRepository::open_in_workspace(&workspace).unwrap();
        let mut ledger = TaskLedger::new(repository);
        let task = ledger
            .create(
                crate::company_workbench::task::Task::new("失败任务", None, None, Vec::new())
                    .unwrap(),
            )
            .unwrap();
        block_task_on_failure(dir.path(), &task.id().to_string(), "模型调用失败");
        let ledger = TaskLedger::new(CanvasTaskRepository::open_in_workspace(&workspace).unwrap());
        let stored = ledger.get(task.id()).unwrap();
        assert_eq!(stored.status(), TaskStatus::Blocked);
        assert!(
            stored
                .blocked_reason()
                .unwrap_or_default()
                .contains("委派消息处理失败")
        );
    }

    #[test]
    fn reply_notification_keeps_short_body() {
        let notification = reply_notification(3, "sender", "recipient", "好的，已完成");
        assert_eq!(notification.body, "好的，已完成");
        assert_eq!(
            notification.tag.as_deref(),
            Some("company-message-thread:3")
        );
    }
}
