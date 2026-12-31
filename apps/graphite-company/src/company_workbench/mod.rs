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
#[cfg(feature = "agent")]
pub mod asset_tool;
#[cfg(feature = "agent")]
pub mod avatar_tool;
#[cfg(feature = "agent")]
pub mod backend_probe;
pub mod bootstrap;
pub mod canvas_task_repository;
#[cfg(feature = "agent")]
pub mod code_tool;
#[cfg(feature = "agent")]
pub mod company_dispatcher;
#[cfg(feature = "agent")]
pub mod company_tools;
#[cfg(feature = "agent")]
pub mod department_tool;
pub mod developer_output;
pub mod document_adapter;
#[cfg(feature = "agent")]
pub mod document_tool;
#[cfg(feature = "agent")]
pub mod employee_backend;
pub mod failure_report;
pub mod github_flow;
#[cfg(feature = "agent")]
pub mod github_tool;
#[cfg(feature = "agent")]
pub mod hooks;
pub mod host;
pub mod instruction_discovery;
#[cfg(feature = "agent")]
pub mod knowledge;
pub mod ledger;
#[cfg(feature = "agent")]
pub mod mcp_approval;
#[cfg(feature = "agent")]
pub mod mcp_runtime;
#[cfg(feature = "agent")]
pub mod mcp_server;
#[cfg(feature = "agent")]
pub mod member_tool;
#[cfg(feature = "agent")]
pub mod memory_tool;
pub mod message_bus;
#[cfg(feature = "agent")]
pub mod message_tool;
pub mod model;
pub mod orchestration;
pub mod permission_config;
pub mod permission_policy;
#[cfg(feature = "agent")]
pub mod permission_tool;
pub mod permissions;
pub mod plugin_dev;
#[cfg(feature = "agent")]
pub mod plugin_install_tool;
#[cfg(feature = "agent")]
pub mod plugin_runtime;
pub mod project_files;
pub mod project_github;
#[cfg(feature = "agent")]
pub mod project_tool;
#[cfg(feature = "agent")]
pub mod sandbox_tool;
#[cfg(feature = "agent")]
pub mod shell_tool;
pub mod skill_bundle;
pub mod skill_flags_tool;
mod skill_git;
#[cfg(feature = "agent")]
pub mod skill_manage_tool;
pub mod skill_market;
#[cfg(feature = "agent")]
pub mod skill_market_tool;
pub mod skill_store;
#[cfg(feature = "agent")]
pub mod skill_tool;
pub mod slash_commands;
pub(crate) mod sqlite;
pub mod task;
pub(crate) mod task_activity;
pub(crate) mod task_activity_notify;
pub(crate) mod task_activity_store;
pub mod task_matching;
pub(crate) mod task_notification;
#[cfg(feature = "agent")]
pub mod task_pr_tool;
pub mod task_project;
#[cfg(feature = "agent")]
pub mod task_tool;
#[cfg(feature = "agent")]
pub mod terminal_tool;
#[cfg(feature = "agent")]
mod tool_hooks;
#[cfg(feature = "agent")]
pub mod tool_meta;
#[cfg(feature = "agent")]
pub mod tool_search;
pub mod workspace_canvas_engines;
pub mod workspace_store;

#[cfg(test)]
mod adapter_tests;
#[cfg(all(test, feature = "agent"))]
#[path = "conflict_cleanup_tests.rs"]
mod conflict_cleanup_tests;
#[cfg(all(test, feature = "agent"))]
mod developer_tool_tests;
#[cfg(test)]
mod orchestration_extra_tests;
#[cfg(test)]
mod orchestration_tests;
#[cfg(test)]
mod tests;
#[cfg(all(test, feature = "agent"))]
mod tool_schema_tests;
