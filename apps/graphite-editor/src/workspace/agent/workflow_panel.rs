//! Structured workflow run view inside the Agent panel.
//!
//! The workflow host is the single source of run state. This module keeps a
//! lightweight UI projection fed by `WorkflowEvent`s and forwards step/run/
//! cancel actions back to the host; it never mutates documents or run state
//! directly, and it does not start runs (that goes through Agent tools).

use super::Workspace;
use gpui_kit::{
    AnyElement, Context,
    component::{ActiveTheme, button::Button, h_flex, v_flex},
    div,
    prelude::*,
};
use pg_model::NodeId;
use pg_workflow::{
    ExecutionEvent, ExecutionRequest, ExecutionState, ExecutionStatus, WorkflowError, WorkflowHost,
};
use serde_json::Value;

#[derive(Clone, Debug)]
pub(super) struct WorkflowRunView {
    pub(super) run_id: String,
    pub(super) status: ExecutionStatus,
    pub(super) steps: usize,
    pub(super) current: Vec<NodeId>,
    pub(super) recent: Vec<String>,
}

impl WorkflowRunView {
    fn from_state(state: &ExecutionState) -> Self {
        Self {
            run_id: state.id.to_string(),
            status: state.status,
            steps: state.steps,
            current: state.current.clone(),
            recent: state.events.iter().rev().take(8).map(event_text).collect(),
        }
    }

    fn apply(&mut self, event: &ExecutionEvent) {
        match event {
            ExecutionEvent::RunStarted { .. } => self.status = ExecutionStatus::Running,
            ExecutionEvent::NodeStarted { .. }
            | ExecutionEvent::NodeCompleted { .. }
            | ExecutionEvent::NodeWaiting { .. }
            | ExecutionEvent::BranchTaken { .. } => self.status = ExecutionStatus::Running,
            ExecutionEvent::NodeFailed { .. } => self.status = ExecutionStatus::Failed,
            ExecutionEvent::RunCompleted { .. } => self.status = ExecutionStatus::Completed,
            ExecutionEvent::RunCancelled { .. } => self.status = ExecutionStatus::Cancelled,
        }
        self.steps = self.steps.saturating_add(1);
        self.recent.insert(0, event_text(event));
        self.recent.truncate(8);
    }
}

fn event_text(event: &ExecutionEvent) -> String {
    match event {
        ExecutionEvent::RunStarted { entry, .. } => format!("启动 · {entry}"),
        ExecutionEvent::NodeStarted { node, .. } => format!("节点开始 · {node}"),
        ExecutionEvent::NodeCompleted { node, .. } => format!("节点完成 · {node}"),
        ExecutionEvent::NodeWaiting { node, reason, .. } => format!("等待 · {node} · {reason}"),
        ExecutionEvent::NodeFailed { node, message, .. } => format!("失败 · {node} · {message}"),
        ExecutionEvent::BranchTaken { node, branch, .. } => format!("分支 · {node} · {branch}"),
        ExecutionEvent::RunCompleted { steps, .. } => format!("完成 · {steps} 步"),
        ExecutionEvent::RunCancelled { steps, .. } => format!("取消 · {steps} 步"),
    }
}

fn status_text(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Running => "运行中",
        ExecutionStatus::Waiting => "等待中",
        ExecutionStatus::Completed => "已完成",
        ExecutionStatus::Failed => "失败",
        ExecutionStatus::Cancelled => "已取消",
    }
}

pub(super) fn upsert(runs: &mut Vec<WorkflowRunView>, event: &ExecutionEvent) {
    let run_id = match event {
        ExecutionEvent::RunStarted { run, .. }
        | ExecutionEvent::NodeStarted { run, .. }
        | ExecutionEvent::NodeCompleted { run, .. }
        | ExecutionEvent::NodeWaiting { run, .. }
        | ExecutionEvent::NodeFailed { run, .. }
        | ExecutionEvent::BranchTaken { run, .. }
        | ExecutionEvent::RunCompleted { run, .. }
        | ExecutionEvent::RunCancelled { run, .. } => run.to_string(),
    };
    if let Some(view) = runs.iter_mut().find(|view| view.run_id == run_id) {
        view.apply(event);
        return;
    }
    if let ExecutionEvent::RunStarted { entry, .. } = event {
        let mut view = WorkflowRunView {
            run_id,
            status: ExecutionStatus::Running,
            steps: 0,
            current: vec![*entry],
            recent: vec![],
        };
        view.apply(event);
        runs.insert(0, view);
    }
}

pub(super) fn reconcile(runs: &mut Vec<WorkflowRunView>, host: &WorkflowHost) {
    runs.retain_mut(|view| {
        let Ok(state) = host.status(&view.run_id) else {
            return false;
        };
        *view = WorkflowRunView::from_state(&state);
        true
    });
}

fn refresh(
    runs: &mut Vec<WorkflowRunView>,
    run_id: &str,
    host: &WorkflowHost,
) -> Result<(), WorkflowError> {
    let state = host.status(run_id)?;
    if let Some(view) = runs.iter_mut().find(|view| view.run_id == run_id) {
        *view = WorkflowRunView::from_state(&state);
    } else {
        runs.insert(0, WorkflowRunView::from_state(&state));
    }
    Ok(())
}

pub(super) fn start(
    runs: &mut Vec<WorkflowRunView>,
    host: &WorkflowHost,
    document: &pg_model::Document,
    entry: NodeId,
) -> Result<String, WorkflowError> {
    let id = host.start(
        document,
        ExecutionRequest {
            entry,
            initial_state: Value::Null,
            budget: Default::default(),
        },
    )?;
    let run_id = id.to_string();
    refresh(runs, &run_id, host)?;
    Ok(run_id)
}

pub(super) fn step(
    runs: &mut Vec<WorkflowRunView>,
    host: &WorkflowHost,
    run_id: &str,
) -> Result<(), WorkflowError> {
    host.step(run_id)?;
    refresh(runs, run_id, host)
}

pub(super) fn run_to_completion(
    runs: &mut Vec<WorkflowRunView>,
    host: &WorkflowHost,
    run_id: &str,
) -> Result<(), WorkflowError> {
    host.run_to_completion(run_id)?;
    refresh(runs, run_id, host)
}

pub(super) fn cancel(
    runs: &mut Vec<WorkflowRunView>,
    host: &WorkflowHost,
    run_id: &str,
) -> Result<(), WorkflowError> {
    host.cancel(run_id)?;
    refresh(runs, run_id, host)
}

pub(super) fn handle_event(runs: &mut Vec<WorkflowRunView>, event: &Value) -> Option<String> {
    let parsed: ExecutionEvent = serde_json::from_value(event.clone()).ok()?;
    let run_id = match &parsed {
        ExecutionEvent::RunStarted { run, .. }
        | ExecutionEvent::NodeStarted { run, .. }
        | ExecutionEvent::NodeCompleted { run, .. }
        | ExecutionEvent::NodeWaiting { run, .. }
        | ExecutionEvent::NodeFailed { run, .. }
        | ExecutionEvent::BranchTaken { run, .. }
        | ExecutionEvent::RunCompleted { run, .. }
        | ExecutionEvent::RunCancelled { run, .. } => run.to_string(),
    };
    upsert(runs, &parsed);
    Some(run_id)
}

pub(super) fn view(
    runs: &[WorkflowRunView],
    selected: Option<&str>,
    cx: &Context<Workspace>,
) -> AnyElement {
    let selected_run = selected.and_then(|id| runs.iter().find(|run| run.run_id == id));
    let mut list = v_flex().gap_1();
    for (index, run) in runs.iter().take(8).enumerate() {
        let active = selected == Some(run.run_id.as_str());
        let run_id = run.run_id.clone();
        list = list.child(
            Button::new(("workflow-run", index))
                .label(format!(
                    "{} · {} · {} 步{}",
                    &run.run_id[..8.min(run.run_id.len())],
                    status_text(run.status),
                    run.steps,
                    if active { " · 已选" } else { "" }
                ))
                .on_click(cx.listener(move |w, _, _, cx| {
                    if let Some(panel) = &mut w.agent {
                        panel.workflow_selected = Some(run_id.clone());
                        cx.notify();
                    }
                })),
        );
    }
    let detail = if let Some(run) = selected_run {
        v_flex()
            .gap_1()
            .child(format!(
                "工作流 {} · {} · {} 步{}",
                run.run_id,
                status_text(run.status),
                run.steps,
                if run.current.is_empty() {
                    String::new()
                } else {
                    format!(" · 当前 {}", run.current.len())
                }
            ))
            .child(v_flex().children(run.recent.iter().map(|line| div().child(line.clone()))))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("workflow-step")
                            .label("单步")
                            .on_click(cx.listener(|w, _, _, cx| w.workflow_step(cx))),
                    )
                    .child(
                        Button::new("workflow-run")
                            .label("运行到底")
                            .on_click(cx.listener(|w, _, _, cx| w.workflow_run_to_completion(cx))),
                    )
                    .child(
                        Button::new("workflow-cancel")
                            .label("取消")
                            .on_click(cx.listener(|w, _, _, cx| w.workflow_cancel(cx))),
                    ),
            )
            .into_any_element()
    } else {
        div()
            .text_color(cx.theme().muted_foreground)
            .child("工作流 · 暂无运行")
            .into_any_element()
    };
    v_flex()
        .gap_1()
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child("工作流运行"),
        )
        .child(
            Button::new("workflow-start-selected")
                .label("从选中节点启动")
                .on_click(cx.listener(|w, _, _, cx| w.workflow_start(cx))),
        )
        .child(list)
        .child(detail)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, ActorId, AttrValue, Attributes, Command, Decision, Document, DocumentId, EventId,
        KindId, NodeId, Policy, Principal, PrincipalKind, ResolvedCommand, Transaction,
        TransactionId, Transform2D,
    };
    use pg_workflow::{ExecutionBudget, ExecutionRequest, RunId, WORKFLOW_START_KIND};

    fn started(run: RunId) -> ExecutionEvent {
        ExecutionEvent::RunStarted {
            run,
            document: DocumentId::new(),
            entry: NodeId::new(),
        }
    }

    fn start_document() -> (Document, NodeId) {
        let actor = ActorId::from_u128(1);
        let mut document = Document::new(DocumentId::from_u128(7));
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });
        let entry = NodeId::from_u128(1);
        let transaction_id = TransactionId::new();
        let command = Command::new(
            EventId::new(),
            transaction_id,
            actor,
            document.revision_for(actor),
            Vec::new(),
            ResolvedCommand::AddNode {
                id: entry,
                kind: KindId::from_u128(WORKFLOW_START_KIND),
                parent: None,
                position: 0,
                transform: Transform2D::at(0.0, 0.0, 10.0, 10.0),
            },
        );
        document
            .commit(Transaction::new(transaction_id, actor, vec![command]))
            .expect("test document should commit");
        (document, entry)
    }

    fn start_on_host(host: &WorkflowHost) -> (Document, NodeId, RunId) {
        let (document, entry) = start_document();
        let id = host
            .start(
                &document,
                ExecutionRequest {
                    entry,
                    initial_state: Value::Null,
                    budget: ExecutionBudget::default(),
                },
            )
            .expect("workflow start should succeed");
        (document, entry, id)
    }

    #[test]
    fn start_registers_run_in_projection() {
        let mut runs = Vec::new();
        let host = WorkflowHost::default();
        let (document, entry) = start_document();
        let run_id = start(&mut runs, &host, &document, entry).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, run_id);
        assert_eq!(runs[0].status, ExecutionStatus::Running);
    }

    #[test]
    fn event_upsert_tracks_status_and_steps() {
        let mut runs = Vec::new();
        let host = WorkflowHost::default();
        let (_document, _entry, id) = start_on_host(&host);
        let event = ExecutionEvent::RunStarted {
            run: id,
            document: DocumentId::from_u128(7),
            entry: NodeId::from_u128(1),
        };
        upsert(&mut runs, &event);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, ExecutionStatus::Running);
        assert_eq!(runs[0].steps, 1);
        upsert(&mut runs, &event);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].steps, 2);
    }

    #[test]
    fn handle_event_extracts_run_id_from_tagged_json() {
        let mut runs = Vec::new();
        let host = WorkflowHost::default();
        let (_document, _entry, id) = start_on_host(&host);
        let event = started(id);
        let value = serde_json::to_value(event).unwrap();
        let extracted = handle_event(&mut runs, &value);
        assert_eq!(extracted, Some(id.to_string()));
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, id.to_string());
    }

    #[test]
    fn refresh_replaces_projection_from_host() {
        let mut runs = Vec::new();
        let host = WorkflowHost::default();
        let (_document, _entry, id) = start_on_host(&host);
        refresh(&mut runs, &id.to_string(), &host).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run_id, id.to_string());
    }

    #[test]
    fn cancel_action_finishes_run_in_projection() {
        let mut runs = Vec::new();
        let host = WorkflowHost::default();
        let (_document, _entry, id) = start_on_host(&host);
        let run_id = id.to_string();
        cancel(&mut runs, &host, &run_id).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, ExecutionStatus::Cancelled);
    }
}
