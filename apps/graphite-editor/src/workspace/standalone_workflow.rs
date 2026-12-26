use super::Workspace;
use gpui_kit::Context;
use pg_model::{Document, NodeId};
use pg_workflow::{ExecutionRequest, ExecutionState, WorkflowError, WorkflowRuntime};

fn run(document: &Document, entry: NodeId) -> Result<ExecutionState, WorkflowError> {
    let runtime = WorkflowRuntime::new();
    let mut session = runtime.start(
        document,
        ExecutionRequest {
            entry,
            initial_state: serde_json::Value::Null,
            budget: Default::default(),
        },
    )?;
    runtime.run_to_completion(&mut session)?;
    Ok(session.run)
}

impl Workspace {
    pub(crate) fn run_selected_workflow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let result = state
            .selection
            .anchor()
            .map(|entry| run(state.engine.document(), entry));
        self.error = None;
        self.info = match result {
            None => Some("请先选中工作流入口节点".into()),
            Some(Ok(run)) => Some(format!("工作流已完成，共执行 {} 步", run.steps)),
            Some(Err(WorkflowError::ExecutorNotFound { .. })) => {
                Some("当前版本仅支持开始、说明、条件分支和结束步骤".into())
            }
            Some(Err(error)) => {
                self.error = Some(pg_error::AppError::from(error).into());
                None
            }
        };
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app_state::tests::test_state, node_registry::NodeKindRegistry};
    use pg_model::{KindId, Point2D};

    #[test]
    fn standalone_run_completes_without_writing_to_the_canvas() {
        let mut state = test_state();
        let entry = state.create_kind_at(
            KindId::from_u128(pg_workflow::WORKFLOW_START_KIND),
            Point2D::ORIGIN,
        );
        let end = state.create_kind_at(
            KindId::from_u128(pg_workflow::WORKFLOW_END_KIND),
            Point2D::from_f64(400., 0.),
        );
        state.submit_payload(pg_model::ResolvedCommand::AddEdge {
            id: pg_model::EdgeId::new(),
            kind: pg_model::DEFAULT_EDGE_KIND,
            source: entry,
            target: end,
        });
        let version = state.engine.change_count();
        let result = run(state.engine.document(), entry).unwrap();
        assert_eq!(result.status, pg_workflow::ExecutionStatus::Completed);
        assert_eq!(result.completed, vec![entry, end]);
        assert_eq!(state.engine.change_count(), version);
    }

    #[test]
    fn disabled_steps_are_neither_offered_nor_executable_in_saved_graphs() {
        for id in [
            pg_workflow::WORKFLOW_TOOL_KIND,
            pg_workflow::WORKFLOW_LLM_STEP_KIND,
            pg_workflow::WORKFLOW_SUBGRAPH_KIND,
        ] {
            let mut state = test_state();
            let kind = KindId::from_u128(id);
            assert!(NodeKindRegistry::entry(kind).is_none());
            let entry = state.create_kind_at(kind, Point2D::ORIGIN);
            assert_eq!(
                run(state.engine.document(), entry).unwrap_err(),
                WorkflowError::ExecutorNotFound { node: entry, kind }
            );
        }
    }
}
