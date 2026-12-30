use graphite_company_model::{
    ArchivedProject, EmployeeId, EmployeeMemory, EmployeeReview, MemoryStatus,
};

use super::EditSession;
use crate::directory::validate::field;
use crate::directory::{DirectoryError, EmployeeDirectory, is_canvas_visible, now_secs};

fn require_visible(session: &EditSession, id: &EmployeeId) -> Result<(), DirectoryError> {
    let node = session
        .employee(id)
        .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
    if !is_canvas_visible(node.profile.status) {
        return Err(DirectoryError::NotFound(format!(
            "试用库中没有在职员工 {id}"
        )));
    }
    Ok(())
}

fn max_memory_id(session: &EditSession) -> i64 {
    session
        .employees()
        .iter()
        .flat_map(|node| node.memories.iter().map(|memory| memory.id))
        .max()
        .unwrap_or(0)
}

fn archived(session: &EditSession, project: &str) -> bool {
    session
        .meta()
        .archived_projects
        .iter()
        .any(|item| item.project == project)
}

fn validate_memory_fields(
    project: &str,
    module: &str,
    summary: &str,
    evidence: &str,
) -> Result<(), DirectoryError> {
    field(project, "项目", 128).map_err(DirectoryError::Invalid)?;
    field(module, "模块", 128).map_err(DirectoryError::Invalid)?;
    field(summary, "摘要", 512).map_err(DirectoryError::Invalid)?;
    field(evidence, "凭证", 1024).map_err(DirectoryError::Invalid)?;
    Ok(())
}

fn same_memory(
    memory: &EmployeeMemory,
    project: &str,
    module: &str,
    summary: &str,
    evidence: &str,
) -> bool {
    memory.project == project
        && memory.module == module
        && memory.summary == summary
        && memory.evidence == evidence
}

impl EmployeeDirectory {
    pub fn add_memory(
        &self,
        employee_id: &EmployeeId,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, DirectoryError> {
        validate_memory_fields(project, module, summary, evidence)?;
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        if archived(&session, project) {
            return Err(DirectoryError::Invalid(
                "项目已归档，请先恢复项目再提交记忆".into(),
            ));
        }
        let mut node = session.employee(employee_id).cloned().ok_or_else(|| {
            DirectoryError::NotFound(format!("试用库中没有在职员工 {employee_id}"))
        })?;
        if node
            .memories
            .iter()
            .any(|memory| same_memory(memory, project, module, summary, evidence))
        {
            return Err(DirectoryError::Invalid(
                "该员工在此项目和模块已有相同摘要和凭证，请查阅原记忆".into(),
            ));
        }
        let id = max_memory_id(&session) + 1;
        node.memories.push(EmployeeMemory {
            id,
            project: project.to_owned(),
            module: module.to_owned(),
            summary: summary.to_owned(),
            evidence: evidence.to_owned(),
            status: MemoryStatus::Pending,
            created_at: now_secs(),
            superseded_at: None,
            superseded_by: None,
        });
        session.put_employee(node, None)?;
        session.commit(self)?;
        Ok(id)
    }

    /// Insert a memory after automatic validation. An identical non-superseded
    /// memory is returned as-is (and upgraded from pending to verified); new
    /// rows are stored as verified so they are immediately eligible for recall.
    pub fn add_memory_verified(
        &self,
        employee_id: &EmployeeId,
        project: &str,
        module: &str,
        summary: &str,
        evidence: &str,
    ) -> Result<i64, DirectoryError> {
        validate_memory_fields(project, module, summary, evidence)?;
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        if archived(&session, project) {
            return Err(DirectoryError::Invalid(
                "项目已归档，请先恢复项目再提交记忆".into(),
            ));
        }
        let mut node = session.employee(employee_id).cloned().ok_or_else(|| {
            DirectoryError::NotFound(format!("试用库中没有在职员工 {employee_id}"))
        })?;
        if let Some(existing) = node.memories.iter_mut().find(|memory| {
            memory.status != MemoryStatus::Superseded
                && same_memory(memory, project, module, summary, evidence)
        }) {
            let id = existing.id;
            if existing.status == MemoryStatus::Pending {
                existing.status = MemoryStatus::Verified;
                session.put_employee(node, None)?;
                session.commit(self)?;
            }
            return Ok(id);
        }
        let id = max_memory_id(&session) + 1;
        node.memories.push(EmployeeMemory {
            id,
            project: project.to_owned(),
            module: module.to_owned(),
            summary: summary.to_owned(),
            evidence: evidence.to_owned(),
            status: MemoryStatus::Verified,
            created_at: now_secs(),
            superseded_at: None,
            superseded_by: None,
        });
        session.put_employee(node, None)?;
        session.commit(self)?;
        Ok(id)
    }

    /// Auto-verify legacy pending memories that are not in archived projects.
    pub fn auto_verify_pending_memories(&self) -> Result<usize, DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let archived_projects: std::collections::HashSet<String> = session
            .meta()
            .archived_projects
            .iter()
            .map(|item| item.project.clone())
            .collect();
        let mut changed_nodes = Vec::new();
        let mut verified = 0usize;
        for node in session.employees() {
            let mut node = node.clone();
            let mut changed = false;
            for memory in &mut node.memories {
                if memory.status == MemoryStatus::Pending
                    && !archived_projects.contains(&memory.project)
                {
                    memory.status = MemoryStatus::Verified;
                    verified += 1;
                    changed = true;
                }
            }
            if changed {
                changed_nodes.push(node);
            }
        }
        if verified == 0 {
            return Ok(0);
        }
        for node in changed_nodes {
            session.put_employee(node, None)?;
        }
        session.commit(self)?;
        Ok(verified)
    }

    pub fn verify_memory(&self, employee_id: &EmployeeId, id: i64) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        let mut node = session.employee(employee_id).cloned().ok_or_else(|| {
            DirectoryError::NotFound(format!("试用库中没有在职员工 {employee_id}"))
        })?;
        let Some(memory) = node.memories.iter_mut().find(|memory| memory.id == id) else {
            return Err(DirectoryError::Invalid(
                "未找到该员工未归档的待核实记忆".into(),
            ));
        };
        if memory.status != MemoryStatus::Pending || archived(&session, &memory.project) {
            return Err(DirectoryError::Invalid(
                "未找到该员工未归档的待核实记忆".into(),
            ));
        }
        memory.status = MemoryStatus::Verified;
        session.put_employee(node, None)?;
        session.commit(self)
    }

    pub fn set_memory_disabled(
        &self,
        employee_id: &EmployeeId,
        id: i64,
        disabled: bool,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        let mut node = session.employee(employee_id).cloned().ok_or_else(|| {
            DirectoryError::NotFound(format!("试用库中没有在职员工 {employee_id}"))
        })?;
        let Some(index) = node.memories.iter().position(|memory| memory.id == id) else {
            return Err(DirectoryError::Invalid("未找到该员工的指定记忆".into()));
        };
        let project = node.memories[index].project.clone();
        if archived(&session, &project) {
            return Err(DirectoryError::Invalid(
                "项目已归档，请先恢复项目再调整记忆状态".into(),
            ));
        }
        let memory = &mut node.memories[index];
        if disabled {
            if memory.status != MemoryStatus::Verified {
                return Err(DirectoryError::Invalid("只能停用已核实的记忆".into()));
            }
            memory.status = MemoryStatus::Disabled;
        } else {
            if memory.status != MemoryStatus::Disabled {
                return Err(DirectoryError::Invalid("只能重新启用已停用的记忆".into()));
            }
            memory.status = MemoryStatus::Verified;
        }
        session.put_employee(node, None)?;
        session.commit(self)
    }

    pub fn supersede_memory(
        &self,
        employee_id: &EmployeeId,
        old_id: i64,
        new_id: i64,
    ) -> Result<(), DirectoryError> {
        if old_id == new_id {
            return Err(DirectoryError::Invalid(
                "替代记忆与原记忆须为不同条目".into(),
            ));
        }
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        let mut node = session.employee(employee_id).cloned().ok_or_else(|| {
            DirectoryError::NotFound(format!("试用库中没有在职员工 {employee_id}"))
        })?;
        let old = node
            .memories
            .iter()
            .find(|memory| memory.id == old_id)
            .cloned();
        let new = node
            .memories
            .iter()
            .find(|memory| memory.id == new_id)
            .cloned();
        let valid = match (old, new) {
            (Some(old), Some(new)) => {
                old.status == MemoryStatus::Verified
                    && new.status == MemoryStatus::Verified
                    && old.project == new.project
                    && old.module == new.module
                    && !archived(&session, &old.project)
            }
            _ => false,
        };
        if !valid {
            return Err(DirectoryError::Invalid(
                "纠正须使用本人同项目、同模块的两条已核实、未失效且未归档记忆".into(),
            ));
        }
        if let Some(old) = node.memories.iter_mut().find(|memory| memory.id == old_id) {
            old.status = MemoryStatus::Superseded;
            old.superseded_at = Some(now_secs());
            old.superseded_by = Some(new_id);
        }
        session.put_employee(node, None)?;
        session.commit(self)
    }

    pub fn forget_memory(&self, employee_id: &EmployeeId, id: i64) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        let mut node = session.employee(employee_id).cloned().ok_or_else(|| {
            DirectoryError::NotFound(format!("试用库中没有在职员工 {employee_id}"))
        })?;
        let before = node.memories.len();
        node.memories.retain(|memory| memory.id != id);
        if node.memories.len() == before {
            return Err(DirectoryError::Invalid("未找到该员工的指定记忆".into()));
        }
        session.put_employee(node, None)?;
        session.commit(self)
    }

    pub fn archive_project(&self, project: &str) -> Result<usize, DirectoryError> {
        self.set_archive(project, true)
    }

    pub fn restore_project(&self, project: &str) -> Result<usize, DirectoryError> {
        self.set_archive(project, false)
    }

    /// 仅永久删除已归档项目的记忆；归档标记保留不变。
    pub fn purge_archived_project(&self, project: &str) -> Result<usize, DirectoryError> {
        field(project, "项目", 128).map_err(DirectoryError::Invalid)?;
        let mut session = EditSession::begin(self)?;
        if !archived(&session, project) {
            return Ok(0);
        }
        let mut removed = 0_usize;
        let mut changed: Vec<graphite_company_model::EmployeeNode> = Vec::new();
        for node in session.employees() {
            let kept: Vec<_> = node
                .memories
                .iter()
                .filter(|memory| memory.project != project)
                .cloned()
                .collect();
            let count = node.memories.len() - kept.len();
            if count > 0 {
                removed += count;
                let mut node = node.clone();
                node.memories = kept;
                changed.push(node);
            }
        }
        for node in changed {
            session.put_employee(node, None)?;
        }
        session.commit(self)?;
        Ok(removed)
    }

    fn set_archive(&self, project: &str, archive: bool) -> Result<usize, DirectoryError> {
        field(project, "项目", 128).map_err(DirectoryError::Invalid)?;
        let mut session = EditSession::begin(self)?;
        let present = archived(&session, project);
        if present == archive {
            return Ok(0);
        }
        let mut meta = session.meta().clone();
        if archive {
            meta.archived_projects.push(ArchivedProject {
                project: project.to_owned(),
                archived_at: now_secs(),
            });
        } else {
            meta.archived_projects
                .retain(|item| item.project != project);
        }
        let count = session
            .employees()
            .iter()
            .flat_map(|node| node.memories.iter())
            .filter(|memory| memory.project == project)
            .count();
        session.set_meta(meta)?;
        session.commit(self)?;
        Ok(count)
    }

    pub fn add_review(
        &self,
        employee_id: &EmployeeId,
        review: EmployeeReview,
    ) -> Result<(), DirectoryError> {
        field(&review.source_file, "评审文件名", 512).map_err(DirectoryError::Invalid)?;
        field(&review.kind, "评审类型", 64).map_err(DirectoryError::Invalid)?;
        field(&review.role, "岗位", 128).map_err(DirectoryError::Invalid)?;
        field(&review.start_date, "任职开始日期", 32).map_err(DirectoryError::Invalid)?;
        field(&review.date, "评审日期", 32).map_err(DirectoryError::Invalid)?;
        field(&review.task, "任务", 512).map_err(DirectoryError::Invalid)?;
        field(&review.reviewer, "评审人", 128).map_err(DirectoryError::Invalid)?;
        field(&review.evidence, "评审凭证", 512).map_err(DirectoryError::Invalid)?;
        field(&review.sha256, "任务摘要", 128).map_err(DirectoryError::Invalid)?;
        field(&review.comment, "评审摘要", 1024).map_err(DirectoryError::Invalid)?;
        if let Some(skill) = &review.skill {
            field(skill, "技能", 128).map_err(DirectoryError::Invalid)?;
        }
        let mut session = EditSession::begin(self)?;
        let mut node = session
            .employee(employee_id)
            .cloned()
            .ok_or_else(|| DirectoryError::NotFound(format!("找不到员工节点 {employee_id}")))?;
        let duplicate = session.employees().iter().any(|other| {
            other
                .reviews
                .iter()
                .any(|item| item.source_file == review.source_file)
        }) || node.reviews.iter().any(|item| item.task == review.task);
        if duplicate {
            return Err(DirectoryError::Duplicate("评审记录重复".into()));
        }
        node.reviews.push(review);
        session.put_employee(node, None)?;
        session.commit(self)
    }
}
