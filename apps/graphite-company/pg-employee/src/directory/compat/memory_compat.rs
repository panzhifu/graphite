//! Automatically verified memory helpers split from `compat.rs` to keep the
//! compatibility wrapper within the source file line limit.

use super::{DirectoryCompany, err, parse_id};

impl DirectoryCompany {
    /// Insert or deduplicate a memory and store it as automatically verified.
    pub fn remember_auto(
        &self,
        employee_id: &str,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, String> {
        let id = parse_id(employee_id)?;
        self.directory
            .add_memory_verified(&id, project, module, summary, evidence)
            .map_err(err)
    }

    pub fn auto_verify_pending_memories(&self) -> Result<usize, String> {
        self.directory.auto_verify_pending_memories().map_err(err)
    }
}
