//! Consecutive automatic peer-turn accounting for runaway protection.

use std::path::Path;

use pg_error::{AppError, ErrorCode};
use rusqlite::{OptionalExtension, params};

use super::{AppResult, MessageBus};

pub const MAX_CONSECUTIVE_AUTO_TURNS: u32 = 12;
pub const AUTO_TURN_RESET_SECS: i64 = 300;

impl MessageBus {
    /// Reserve one consecutive automatic peer turn for `employee_id`.
    ///
    /// The counter resets after `AUTO_TURN_RESET_SECS` without an automatic
    /// turn or when the user starts a chat turn with this employee.
    pub fn try_begin_auto_turn(&mut self, employee_id: &str) -> AppResult<u32> {
        let current = super::now();
        let existing: Option<(i64, i64)> = self
            .connection
            .query_row(
                "SELECT turns, updated_at FROM company_employee_auto_turns WHERE employee_id = ?1",
                params![employee_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("reading auto turn count", error)
            })?;
        let turns = match existing {
            Some((turns, updated_at))
                if current.saturating_sub(updated_at) < AUTO_TURN_RESET_SECS =>
            {
                turns
            }
            _ => 0,
        };
        let next = turns + 1;
        if next > i64::from(MAX_CONSECUTIVE_AUTO_TURNS) {
            return Err(AppError::new(
                ErrorCode::CommandRejected,
                format!(
                    "员工 {employee_id} 连续自动回合超过上限（最多 {MAX_CONSECUTIVE_AUTO_TURNS} 次），已停止自动回复"
                ),
            ));
        }
        self.connection
            .execute(
                "INSERT INTO company_employee_auto_turns(employee_id, turns, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(employee_id) DO UPDATE SET
                    turns = excluded.turns,
                    updated_at = excluded.updated_at",
                params![employee_id, next, current],
            )
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("updating auto turn count", error)
            })?;
        Ok(u32::try_from(next).unwrap_or(u32::MAX))
    }

    pub fn reset_auto_turns(&mut self, employee_id: &str) -> AppResult<()> {
        self.connection
            .execute(
                "DELETE FROM company_employee_auto_turns WHERE employee_id = ?1",
                params![employee_id],
            )
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("resetting auto turn count", error)
            })?;
        Ok(())
    }

    pub fn auto_turn_count(&self, employee_id: &str) -> AppResult<u32> {
        let turns: Option<i64> = self
            .connection
            .query_row(
                "SELECT turns FROM company_employee_auto_turns WHERE employee_id = ?1",
                params![employee_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("reading auto turn count", error)
            })?;
        Ok(turns
            .map(|value| u32::try_from(value.max(0)).unwrap_or(u32::MAX))
            .unwrap_or(0))
    }
}

/// Clear the consecutive automatic-turn counter when the user starts a chat
/// turn with `employee_id`.
pub fn reset_employee_auto_turns(root: &Path, employee_id: &str) {
    let path = root.join("agent-company/agent_company.db");
    if !path.exists() {
        return;
    }
    if let Ok(mut bus) = MessageBus::open(&path) {
        let _ = bus.reset_auto_turns(employee_id);
    }
}
