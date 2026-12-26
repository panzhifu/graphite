use crate::node_registry::{WORKFLOW_CONDITION, WORKFLOW_END, WORKFLOW_INFO, WORKFLOW_START};
#[cfg(feature = "agent")]
use crate::node_registry::{WORKFLOW_LLM_STEP, WORKFLOW_SUBGRAPH, WORKFLOW_TOOL};
#[cfg(feature = "agent")]
use pg_workflow::{
    WORKFLOW_ARGUMENTS_KEY, WORKFLOW_ENTRY_KEY, WORKFLOW_MAX_DEPTH_KEY, WORKFLOW_PROMPT_KEY,
    WORKFLOW_TOOL_NAME_KEY,
};
use pg_workflow::{
    WORKFLOW_CONDITION_KEY, WORKFLOW_FALSE_NEXT_KEY, WORKFLOW_OUTPUT_KEY, WORKFLOW_TRUE_NEXT_KEY,
};

pub(super) fn attribute_defaults(kind: pg_model::KindId) -> Vec<(&'static str, &'static str)> {
    match kind.get().as_u128() {
        #[cfg(feature = "agent")]
        WORKFLOW_LLM_STEP => vec![(WORKFLOW_PROMPT_KEY, ""), (WORKFLOW_OUTPUT_KEY, "")],
        #[cfg(feature = "agent")]
        WORKFLOW_TOOL => vec![
            (WORKFLOW_TOOL_NAME_KEY, ""),
            (WORKFLOW_ARGUMENTS_KEY, "{}"),
            (WORKFLOW_OUTPUT_KEY, ""),
        ],
        WORKFLOW_CONDITION => vec![
            (WORKFLOW_CONDITION_KEY, "condition"),
            (WORKFLOW_TRUE_NEXT_KEY, ""),
            (WORKFLOW_FALSE_NEXT_KEY, ""),
        ],
        #[cfg(feature = "agent")]
        WORKFLOW_SUBGRAPH => vec![
            (WORKFLOW_ENTRY_KEY, ""),
            (WORKFLOW_MAX_DEPTH_KEY, "4"),
            (WORKFLOW_OUTPUT_KEY, ""),
        ],
        WORKFLOW_START | WORKFLOW_INFO | WORKFLOW_END => vec![(WORKFLOW_OUTPUT_KEY, "")],
        _ => Vec::new(),
    }
}
