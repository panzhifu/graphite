//! Company task workbench: task ledger and state machine.
//!
//! Pure-logic slice: it depends on `pg-model` document pins and never on
//! GPUI widgets, so transitions are testable without a window. UI panels
//! are a later ticket; [`ledger::TaskRepository`] is backed by either
//! [`ledger::MemoryTaskRepository`] or the SQLite implementation in
//! [`canvas_task_repository::CanvasTaskRepository`].
//! Cross-canvas document edits remain the host's job through the unified
//! command engine — this module records pins, diffs, and review decisions
//! but never writes documents itself.

pub mod asset_library;
pub mod asset_tool;
pub mod avatar_tool;
pub mod canvas_task_repository;
pub mod code_tool;
pub mod company_dispatcher;
pub mod company_tools;
pub mod department_tool;
pub mod document_adapter;
pub mod document_tool;
pub mod github_flow;
pub mod github_tool;
pub mod hooks;
pub mod host;
pub mod instruction_discovery;
pub mod knowledge;
pub mod ledger;
#[cfg(feature = "agent")]
pub mod mcp_runtime;
pub mod member_tool;
pub mod memory_tool;
pub mod message_bus;
pub mod message_tool;
pub mod model;
pub mod permission_config;
pub mod permission_policy;
pub mod permission_tool;
pub mod permissions;
pub mod plugin_dev;
pub mod plugin_install_tool;
pub mod plugin_runtime;
pub mod project_files;
pub mod project_github;
pub mod project_tool;
pub mod sandbox_tool;
pub mod shell_tool;
pub mod skill_bundle;
mod skill_git;
pub mod skill_market;
pub mod skill_market_tool;
pub mod skill_store;
pub mod skill_tool;
pub(crate) mod sqlite;
pub mod task;
pub mod task_matching;
pub mod task_pr_tool;
pub mod task_project;
pub mod task_tool;
pub mod terminal_tool;
mod tool_hooks;
pub mod tool_meta;
pub mod tool_search;
pub mod workspace_canvas_engines;
pub mod workspace_store;

#[cfg(test)]
mod adapter_tests;
#[cfg(test)]
#[path = "conflict_cleanup_tests.rs"]
mod conflict_cleanup_tests;
#[cfg(test)]
mod developer_tool_tests;
#[cfg(test)]
mod tests;
