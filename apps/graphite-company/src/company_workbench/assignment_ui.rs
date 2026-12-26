use std::{cell::RefCell, rc::Rc};

use pg_employee::directory::EmployeeDirectory;
use pg_error::{AppError, AppResult, ErrorCode};
use pg_history::{BusinessRejection, HistoryDirection, HistoryError};
use pg_model::{ActorId, DocumentId};

use super::{
    host::{CompanyWorkbenchHost, NoReviewerAuthority},
    ledger::{TaskLedger, assignment::assignment_change},
    model::{EmployeeId, TaskId},
    sqlite_task_repository::SqliteTaskRepository,
    task::Task,
    workspace_canvas_engines::CachedWorkspaceCanvasEngines,
};
use crate::app_state::AppState;

type Host =
    CompanyWorkbenchHost<SqliteTaskRepository, CachedWorkspaceCanvasEngines, NoReviewerAuthority>;

pub(crate) trait AssignmentAuthority {
    fn permits(
        &self,
        canvas: DocumentId,
        actor: ActorId,
        direction: HistoryDirection,
        task: &Task,
        next: Option<&EmployeeId>,
    ) -> bool;
}

pub(crate) struct AssignmentSession {
    pub(crate) directory: EmployeeDirectory,
    pub(crate) authority: Box<dyn AssignmentAuthority>,
}

impl AssignmentSession {
    fn allows(
        &self,
        canvas: DocumentId,
        actor: ActorId,
        direction: HistoryDirection,
        task: &Task,
        next: Option<&EmployeeId>,
    ) -> bool {
        self.authority.permits(canvas, actor, direction, task, next)
            && next.is_none_or(|employee| {
                self.directory
                    .snapshot()
                    .map(|snapshot| {
                        snapshot
                            .visible_employees()
                            .any(|node| node.employee_id.as_str() == employee.as_str())
                    })
                    .unwrap_or(false)
            })
    }
}

#[derive(Default, Clone)]
pub(crate) struct CompanyAccess {
    pub(crate) desk: Rc<RefCell<Option<Desk>>>,
    pub(crate) session: Rc<RefCell<Option<AssignmentSession>>>,
}

pub(crate) struct Desk {
    pub(crate) host: Host,
    pub(crate) tasks: Vec<Task>,
    pub(crate) notice: String,
}

impl Desk {
    pub(crate) fn new(repository: SqliteTaskRepository) -> AppResult<Self> {
        let host = CompanyWorkbenchHost::new(
            TaskLedger::new(repository),
            CachedWorkspaceCanvasEngines::new(),
            NoReviewerAuthority,
        );
        let tasks = host.list_tasks()?;
        Ok(Self {
            host,
            tasks,
            notice: String::new(),
        })
    }

    pub(crate) fn preview(state: &AppState) -> Option<pg_model::CommandEngine> {
        if state.show_welcome
            || state.tabs.is_empty()
            || state.engine.undo_manager().pending_recovery().is_some()
        {
            return None;
        }
        let mut document = state.engine.document().clone();
        document.clear_history();
        Some(pg_model::CommandEngine::with_plugins(
            document,
            state.engine.plugins_arc().clone(),
        ))
    }

    pub(crate) fn refresh(&mut self) {
        match self.host.list_tasks() {
            Ok(tasks) => self.tasks = tasks,
            Err(_) => {
                self.tasks.clear();
                self.notice = "无法刷新任务，请重新加载工作台".into();
            }
        }
    }

    pub(crate) fn assign(
        &mut self,
        state: &mut AppState,
        id: TaskId,
        expected: u64,
        next: Option<&EmployeeId>,
    ) -> AppResult<&'static str> {
        if state.show_welcome || state.tabs.is_empty() {
            return Err(AppError::new(ErrorCode::NoOpenCanvas, "请先打开画布"));
        }
        let session = state.company.session.borrow();
        let session = session.as_ref().ok_or_else(|| {
            AppError::new(
                ErrorCode::PermissionDenied,
                "宿主未提供可信分配授权，无法变更负责人",
            )
        })?;
        let actor = state.actor;
        let canvas = state.engine.id;
        let change = assignment_change(id, expected, next)
            .map_err(|_| AppError::new(ErrorCode::InvalidArgument, "无效的负责人工号"))?;
        let mut handler = self
            .host
            .ledger_mut()
            .assignment_history(|direction, task, to| {
                session.allows(canvas, actor, direction, task, to)
            });
        state
            .history
            .execute_business(&mut state.engine, actor, None, vec![change], &mut handler)
            .map_err(history_error)?;
        Ok("已更新负责人，变更记入当前画布历史")
    }
}

fn history_error(error: HistoryError) -> AppError {
    let (code, message) = match error {
        HistoryError::Business {
            reason: BusinessRejection::VersionConflict,
            ..
        } => (
            ErrorCode::StaleData,
            "任务已更新，历史位置未变，请核对后重新决定",
        ),
        HistoryError::Business {
            reason: BusinessRejection::PermissionDenied,
            ..
        } => (
            ErrorCode::PermissionDenied,
            "缺少分配权限或负责人不在任，操作未执行",
        ),
        HistoryError::Business { .. } => (
            ErrorCode::CommandRejected,
            "任务不可变更，请检查关闭状态、负责人和任务库",
        ),
        HistoryError::RecoveryRequired => (
            ErrorCode::StorageIoError,
            "任务变更待核实，请保留画布并联系管理员对账",
        ),
        _ => (ErrorCode::CommandRejected, "当前画布无法执行此历史操作"),
    };
    AppError::new(code, message)
}

impl AppState {
    pub(crate) fn set_assignment_session(&self, session: Option<AssignmentSession>) {
        *self.company.session.borrow_mut() = session;
    }

    pub(crate) fn replay_ui(&mut self, redo: bool) -> AppResult<bool> {
        let desk = self.company.desk.clone();
        let mut slot = desk.borrow_mut();
        let Some(desk) = slot.as_mut() else {
            return Ok(if redo { self.redo() } else { self.undo() });
        };
        self.cancel_drag();
        self.wiring.selected = None;
        let actor = self.actor;
        let canvas = self.engine.id;
        let before = self.engine.change_count();
        let touched = std::cell::Cell::new(false);
        let result = {
            let mut handler = desk
                .host
                .ledger_mut()
                .assignment_history(|direction, task, next| {
                    touched.set(true);
                    self.company
                        .session
                        .borrow()
                        .as_ref()
                        .is_some_and(|session| session.allows(canvas, actor, direction, task, next))
                });
            if redo {
                self.engine.redo_with(&mut handler)
            } else {
                self.engine.undo_with(&mut handler)
            }
        }
        .map_err(history_error);
        if touched.get() || result.is_err() {
            desk.notice = match &result {
                Ok(_) if redo => "已重做负责人变更".into(),
                Ok(_) => "已撤销负责人变更".into(),
                Err(error) => error.message.clone(),
            };
            desk.refresh();
        }
        if self.engine.change_count() != before {
            self.transaction_recorded();
        }
        if let Err(error) = &result {
            self.edit_error = Some(
                crate::ui_error::UiError::local(error.code).with_subject(error.message.clone()),
            );
        }
        result.map(|unit| unit.is_some())
    }
}

#[cfg(test)]
#[path = "assignment_ui_tests.rs"]
mod tests;
