//! Consecutive automatic peer-turn accounting for runaway protection.

use std::path::Path;

use pg_error::{AppError, ErrorCode};
use rusqlite::{OptionalExtension, params};

use super::{AppResult, MessageBus};

pub const MAX_CONSECUTIVE_AUTO_TURNS: u32 = 12;
pub const AUTO_TURN_RESET_SECS: i64 = 300;
/// Cumulative token budget across one employee's consecutive automatic turns.
pub const MAX_CONSECUTIVE_AUTO_TOKENS: u64 = 4_000_000;
/// Cumulative wall-clock budget across one employee's consecutive automatic turns.
pub const MAX_CONSECUTIVE_AUTO_WALL_MS: u64 = 20 * 60 * 1000;

impl MessageBus {
    /// Reserve one consecutive automatic peer turn for `employee_id`.
    ///
    /// Rejects when the chain exceeds the turn count cap or has already
    /// consumed its cumulative token / wall-clock budget. The whole chain
    /// resets after `AUTO_TURN_RESET_SECS` without an automatic turn or when
    /// the user starts a chat turn with this employee.
    pub fn try_begin_auto_turn(&mut self, employee_id: &str) -> AppResult<u32> {
        let current = super::now();
        let existing: Option<(i64, i64, i64, i64)> = self
            .connection
            .query_row(
                "SELECT turns, tokens, wall_ms, updated_at FROM company_employee_auto_turns WHERE employee_id = ?1",
                params![employee_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("reading auto turn count", error)
            })?;
        let (turns, tokens, wall_ms) = match existing {
            Some((turns, tokens, wall_ms, updated_at))
                if current.saturating_sub(updated_at) < AUTO_TURN_RESET_SECS =>
            {
                (turns, tokens, wall_ms)
            }
            _ => (0, 0, 0),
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
        if tokens >= i64::try_from(MAX_CONSECUTIVE_AUTO_TOKENS).unwrap_or(i64::MAX) {
            return Err(AppError::new(
                ErrorCode::CommandRejected,
                format!(
                    "员工 {employee_id} 连续自动回合累计 token 超过上限（最多 {MAX_CONSECUTIVE_AUTO_TOKENS}），已停止自动回复"
                ),
            ));
        }
        if wall_ms >= i64::try_from(MAX_CONSECUTIVE_AUTO_WALL_MS).unwrap_or(i64::MAX) {
            return Err(AppError::new(
                ErrorCode::CommandRejected,
                format!(
                    "员工 {employee_id} 连续自动回合累计执行时间超过上限（最多 {MAX_CONSECUTIVE_AUTO_WALL_MS} 毫秒），已停止自动回复"
                ),
            ));
        }
        self.connection
            .execute(
                "INSERT INTO company_employee_auto_turns(employee_id, turns, tokens, wall_ms, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(employee_id) DO UPDATE SET
                    turns = excluded.turns,
                    tokens = excluded.tokens,
                    wall_ms = excluded.wall_ms,
                    updated_at = excluded.updated_at",
                params![employee_id, next, tokens, wall_ms, current],
            )
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("updating auto turn count", error)
            })?;
        Ok(u32::try_from(next).unwrap_or(u32::MAX))
    }

    /// Charge one finished automatic peer turn against the employee's
    /// consecutive-turn token and wall-clock budget.
    pub fn charge_auto_turn_usage(
        &mut self,
        employee_id: &str,
        tokens: u64,
        wall_ms: u64,
    ) -> AppResult<()> {
        let tokens = i64::try_from(tokens).unwrap_or(i64::MAX);
        let wall_ms = i64::try_from(wall_ms).unwrap_or(i64::MAX);
        let max_tokens = i64::try_from(MAX_CONSECUTIVE_AUTO_TOKENS).unwrap_or(i64::MAX);
        let max_wall_ms = i64::try_from(MAX_CONSECUTIVE_AUTO_WALL_MS).unwrap_or(i64::MAX);
        self.connection
            .execute(
                "UPDATE company_employee_auto_turns
                 SET tokens = MIN(tokens + ?2, ?4),
                     wall_ms = MIN(wall_ms + ?3, ?5),
                     updated_at = ?6
                 WHERE employee_id = ?1",
                params![
                    employee_id,
                    tokens,
                    wall_ms,
                    max_tokens,
                    max_wall_ms,
                    super::now()
                ],
            )
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("charging auto turn usage", error)
            })?;
        Ok(())
    }

    /// Returns `(turns, tokens, wall_ms)` for one employee's current chain.
    pub fn auto_turn_usage(&self, employee_id: &str) -> AppResult<(u32, u64, u64)> {
        let row: Option<(i64, i64, i64)> = self
            .connection
            .query_row(
                "SELECT turns, tokens, wall_ms FROM company_employee_auto_turns WHERE employee_id = ?1",
                params![employee_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|error| {
                crate::company_workbench::sqlite::error::sqlite("reading auto turn usage", error)
            })?;
        Ok(row
            .map(|(turns, tokens, wall_ms)| {
                (
                    u32::try_from(turns.max(0)).unwrap_or(u32::MAX),
                    u64::try_from(tokens.max(0)).unwrap_or(u64::MAX),
                    u64::try_from(wall_ms.max(0)).unwrap_or(u64::MAX),
                )
            })
            .unwrap_or((0, 0, 0)))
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
