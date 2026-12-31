//! Drag-and-drop transition planning for the task board.

use super::{
    actions::{TaskAction, TaskFilter},
    status_label,
};
use crate::company_workbench::model::{ReviewOutcome, TaskId, TaskStatus};
use crate::company_workbench::task::Task;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReasonKind {
    Block,
    Cancel,
}

impl ReasonKind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Block => "阻塞任务",
            Self::Cancel => "取消任务",
        }
    }

    pub(super) fn placeholder(self) -> &'static str {
        match self {
            Self::Block => "填写阻塞原因",
            Self::Cancel => "填写取消原因",
        }
    }

    pub(super) fn empty_error(self) -> &'static str {
        match self {
            Self::Block => "请先填写阻塞原因",
            Self::Cancel => "请先填写取消原因",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DropPlan {
    Noop,
    Action(TaskAction),
    Confirm { message: String, action: TaskAction },
    Reason(ReasonKind),
    Invalid(String),
}

#[derive(Clone, Debug)]
pub(super) struct ConfirmPrompt {
    pub(super) title: String,
    pub(super) message: String,
    pub(super) action: TaskAction,
}

#[derive(Clone, Debug)]
pub(super) struct ReasonPrompt {
    pub(super) task_id: TaskId,
    pub(super) title: String,
    pub(super) kind: ReasonKind,
}

fn blocked_resume_plan(task: &Task, target: TaskFilter) -> DropPlan {
    match task.blocked_from().map(TaskFilter::of_status) {
        Some(from) if from == target => DropPlan::Action(TaskAction::Resume(task.id())),
        _ => DropPlan::Invalid(format!(
            "阻塞任务恢复后会回到阻塞前状态，不能直接拖到「{}」",
            target.label()
        )),
    }
}

pub(super) fn plan_drop(task: &Task, target: TaskFilter) -> DropPlan {
    let from = task.status();
    if from.is_terminal() {
        return if TaskFilter::of_status(from) == target {
            DropPlan::Noop
        } else {
            DropPlan::Invalid("已结束的任务不能再流转状态".into())
        };
    }
    let current_lane = TaskFilter::of_status(from);
    if current_lane == target && !(from == TaskStatus::Proposed && target == TaskFilter::Todo) {
        return DropPlan::Noop;
    }
    let id = task.id();
    match target {
        TaskFilter::All => DropPlan::Invalid("无效的目标泳道".into()),
        TaskFilter::Todo => match from {
            TaskStatus::Proposed => {
                if task.document_references().is_empty() && task.project_id().is_none() {
                    DropPlan::Invalid("任务需要先关联项目或文档后才能标记就绪".into())
                } else {
                    DropPlan::Action(TaskAction::MarkReady(id))
                }
            }
            TaskStatus::Blocked => blocked_resume_plan(task, target),
            _ => DropPlan::Invalid(format!("不能从「{}」流转到「待开始」", status_label(from))),
        },
        TaskFilter::InProgress => match from {
            TaskStatus::Ready => DropPlan::Action(TaskAction::Start(id)),
            TaskStatus::Proposed => {
                DropPlan::Invalid("请先拖到「待开始」标记就绪，再开始任务".into())
            }
            TaskStatus::Blocked => blocked_resume_plan(task, target),
            _ => DropPlan::Invalid(format!("不能从「{}」流转到「进行中」", status_label(from))),
        },
        TaskFilter::Review => match from {
            TaskStatus::InProgress => DropPlan::Action(TaskAction::ProposeCompletion(id)),
            TaskStatus::Blocked => blocked_resume_plan(task, target),
            _ => DropPlan::Invalid(format!("不能从「{}」流转到「待审阅」", status_label(from))),
        },
        TaskFilter::Completed => match from {
            TaskStatus::AwaitingDocumentReview => {
                let message = if task.pull_request().is_some() {
                    "确认接受审阅并合并 PR，完成该任务？"
                } else {
                    "确认接受审阅并完成该任务？"
                };
                DropPlan::Confirm {
                    message: message.to_owned(),
                    action: TaskAction::Review(id, ReviewOutcome::Accepted, None),
                }
            }
            _ => DropPlan::Invalid("只有待审阅任务可以标记完成".into()),
        },
        TaskFilter::Blocked => DropPlan::Reason(ReasonKind::Block),
        TaskFilter::Cancelled => DropPlan::Reason(ReasonKind::Cancel),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_company_model::MemoryCanvasResolver;

    fn project_task() -> Task {
        Task::new("项目任务", None, None, Vec::new())
            .unwrap()
            .with_project(Some("PRJ-0001".into()))
    }

    #[test]
    fn proposed_to_todo_requires_project_or_documents() {
        let bare = Task::new("空任务", None, None, Vec::new()).unwrap();
        assert!(matches!(
            plan_drop(&bare, TaskFilter::Todo),
            DropPlan::Invalid(_)
        ));
        let task = project_task();
        assert_eq!(
            plan_drop(&task, TaskFilter::Todo),
            DropPlan::Action(TaskAction::MarkReady(task.id()))
        );
    }

    #[test]
    fn ready_to_in_progress_starts_and_proposed_requires_ready_first() {
        let mut task = project_task();
        task.mark_ready().unwrap();
        assert_eq!(
            plan_drop(&task, TaskFilter::InProgress),
            DropPlan::Action(TaskAction::Start(task.id()))
        );
        let proposed = project_task();
        assert!(matches!(
            plan_drop(&proposed, TaskFilter::InProgress),
            DropPlan::Invalid(_)
        ));
    }

    #[test]
    fn in_progress_proposes_review_and_review_confirms_completion() {
        let mut task = project_task();
        task.mark_ready().unwrap();
        let resolver = MemoryCanvasResolver::new();
        task.start(&resolver).unwrap();
        assert_eq!(
            plan_drop(&task, TaskFilter::Review),
            DropPlan::Action(TaskAction::ProposeCompletion(task.id()))
        );
        task.propose_completion(&resolver).unwrap();
        match plan_drop(&task, TaskFilter::Completed) {
            DropPlan::Confirm {
                action: TaskAction::Review(id, ReviewOutcome::Accepted, None),
                ..
            } => assert_eq!(id, task.id()),
            other => panic!("unexpected drop plan: {other:?}"),
        }
        assert!(matches!(
            plan_drop(&task, TaskFilter::Todo),
            DropPlan::Invalid(_)
        ));
    }

    #[test]
    fn blocked_resumes_to_previous_lane_and_reason_lanes_prompt() {
        let mut task = project_task();
        task.mark_ready().unwrap();
        task.block("等待外部依赖").unwrap();
        assert_eq!(
            plan_drop(&task, TaskFilter::Todo),
            DropPlan::Action(TaskAction::Resume(task.id()))
        );
        assert!(matches!(
            plan_drop(&task, TaskFilter::Review),
            DropPlan::Invalid(_)
        ));
        let mut ready = project_task();
        ready.mark_ready().unwrap();
        assert_eq!(
            plan_drop(&ready, TaskFilter::Blocked),
            DropPlan::Reason(ReasonKind::Block)
        );
        assert_eq!(
            plan_drop(&ready, TaskFilter::Cancelled),
            DropPlan::Reason(ReasonKind::Cancel)
        );
        assert_eq!(plan_drop(&ready, TaskFilter::Todo), DropPlan::Noop);
    }

    #[test]
    fn terminal_tasks_reject_transitions() {
        let mut task = project_task();
        task.mark_ready().unwrap();
        task.cancel("不再需要").unwrap();
        assert!(matches!(
            plan_drop(&task, TaskFilter::InProgress),
            DropPlan::Invalid(_)
        ));
        assert_eq!(plan_drop(&task, TaskFilter::Cancelled), DropPlan::Noop);
    }
}
