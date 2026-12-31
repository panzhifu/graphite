//! Task creation from the task page: validate relations and insert into the task ledger.

use pg_config::FileConfigStore;
use pg_employee::directory::compat::DirectoryCompany;

use crate::company_workbench::{
    canvas_task_repository::CanvasTaskRepository,
    ledger::TaskLedger,
    model::{DepartmentId, EmployeeId},
    task::Task,
    task_project,
    workspace_store::CompanyWorkspace,
};
use graphite_company_model::{CanvasRef, Priority};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CreateTaskInput {
    pub(super) title: String,
    pub(super) department: Option<String>,
    pub(super) assignee: Option<String>,
    pub(super) project: Option<String>,
    pub(super) documents: Vec<CanvasRef>,
    pub(super) priority: Priority,
    pub(super) ready: bool,
}

pub(super) fn create_task(input: CreateTaskInput) -> Result<Task, String> {
    let root = FileConfigStore::default_directory();
    let title = input.title.trim().to_owned();
    if title.is_empty() {
        return Err("请填写任务标题".into());
    }
    let project_input = input
        .project
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if input.ready && input.documents.is_empty() && project_input.is_none() {
        return Err("待开始任务需要至少关联一个文档引用或项目".into());
    }
    let workspace = CompanyWorkspace::new(root.clone());
    let documents = if input.documents.is_empty() {
        Vec::new()
    } else {
        let company_documents = workspace
            .open_documents()
            .map_err(|error| error.to_string())?;
        let allowed: Vec<CanvasRef> = company_documents
            .list()
            .map_err(|error| error.to_string())?
            .iter()
            .map(|doc| doc.reference())
            .collect();
        for reference in &input.documents {
            if !allowed.contains(reference) {
                return Err("任务关联的文档不存在".into());
            }
        }
        input.documents.clone()
    };
    let company =
        DirectoryCompany::open_at(&root).map_err(|error| format!("无法打开公司目录：{error}"))?;
    let snapshot = company
        .directory()
        .snapshot()
        .map_err(|error| format!("无法读取员工总览：{error}"))?;
    let department = match input
        .department
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => {
            let id: i64 = raw.parse().map_err(|_| "部门编号无效".to_owned())?;
            let found = snapshot
                .department(id)
                .ok_or_else(|| format!("找不到部门 {id}"))?;
            Some(DepartmentId::new(found.id.to_string()).map_err(|error| error.to_string())?)
        }
        None => None,
    };
    let assignee = match input
        .assignee
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => {
            let employee = EmployeeId::new(raw).map_err(|error| error.to_string())?;
            let Some(department_id) = department
                .as_ref()
                .and_then(|id| id.as_str().parse::<i64>().ok())
            else {
                return Err("请先为任务设置部门，再分派负责人".into());
            };
            let assignee_department = snapshot
                .employees
                .iter()
                .find(|node| node.employee_id.as_str() == employee.as_str())
                .and_then(|node| node.profile.department.as_ref().map(|dept| dept.id));
            if assignee_department != Some(department_id) {
                return Err("禁止跨部门分派：负责人必须属于任务所在部门".into());
            }
            Some(employee)
        }
        None => None,
    };
    let project = match project_input {
        Some(project_id) => Some(
            task_project::validate_active_project(&root, &project_id)
                .map_err(|error| error.to_string())?,
        ),
        None => None,
    };
    let task = Task::new(title, department, assignee, documents)
        .map_err(|error| error.to_string())?
        .with_project(project)
        .with_priority(input.priority);
    let repository =
        CanvasTaskRepository::open_in_workspace(&workspace).map_err(|error| error.to_string())?;
    let mut ledger = TaskLedger::new(repository);
    let created = ledger.create(task).map_err(|error| error.to_string())?;
    if input.ready {
        ledger
            .mark_ready(created.id())
            .map_err(|error| error.to_string())
    } else {
        Ok(created)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_task_rejects_empty_title_before_touching_ledger() {
        let input = CreateTaskInput {
            title: "  ".into(),
            department: None,
            assignee: None,
            project: None,
            documents: Vec::new(),
            priority: Priority::Normal,
            ready: false,
        };
        assert_eq!(create_task(input).unwrap_err(), "请填写任务标题");
    }

    #[test]
    fn create_task_requires_project_or_documents_for_ready() {
        let input = CreateTaskInput {
            title: "待开始任务".into(),
            department: None,
            assignee: None,
            project: None,
            documents: Vec::new(),
            priority: Priority::Normal,
            ready: true,
        };
        assert_eq!(
            create_task(input).unwrap_err(),
            "待开始任务需要至少关联一个文档引用或项目"
        );
    }
}
