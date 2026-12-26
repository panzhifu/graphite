mod args;
mod output;
mod staff;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::io::{self, Write};

use pg_employee::directory::compat::{DirectoryCompany, Profile};

use args::{Command, HELP};
use output::{CONTEXT_LIMIT, Context, Reply};

pub(super) fn run(args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let args: Vec<_> = args.collect();
    let json = args.iter().any(|arg| arg == "--json");
    let result = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .ok_or_else(|| "公司命令参数须为有效文本".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(|args| dispatch(&args, DirectoryCompany::open))
        .and_then(|reply| reply.format(json))
        .and_then(|text| {
            writeln!(io::stdout().lock(), "{text}").map_err(|e| format!("输出失败，{e}"))
        });
    result.map_err(|error| {
        if json {
            serde_json::json!({"error":error}).to_string()
        } else {
            error
        }
    })
}

fn dispatch(
    args: &[&str],
    open: impl FnOnce() -> Result<DirectoryCompany, String>,
) -> Result<Reply, String> {
    let args = match args {
        ["--json", rest @ ..] | [rest @ .., "--json"] => rest,
        rest => rest,
    };
    if matches!(args, ["--help" | "-h" | "help"]) {
        return Ok(Reply::Help { help: HELP });
    }
    let command = Command::parse(args)?;
    let company = open()?;
    Ok(match command {
        Command::Org => Reply::Org(company.organization()?),
        Command::SetRoot(name) => {
            company.set_root_name(name)?;
            Reply::done("已设置组织顶层名称")
        }
        Command::AddDepartment(name, parent) => Reply::DepartmentAdded {
            id: company.add_department(name, parent)?,
        },
        Command::EditDepartment(id, name, parent) => {
            company.edit_department(id, name, parent)?;
            Reply::done("已更新部门")
        }
        Command::AddRole(id, title, dept) => {
            company.add_role(id, title, dept)?;
            Reply::done("已新增岗位")
        }
        Command::EditRole(id, title, dept) => {
            company.edit_role(id, title, dept)?;
            Reply::done("已更新岗位")
        }
        Command::AddTrial(patch) => Reply::TrialAdded {
            employee_id: company.add_trial(&patch.merge(None))?,
        },
        Command::EditStaff(id, patch) => {
            let current = company
                .organization()?
                .staff
                .into_iter()
                .find(|s| s.employee_id == id)
                .ok_or("未找到该工号的在任员工")?;
            patch.save(&company, current)?;
            Reply::done("已更新员工资料")
        }
        Command::CreateTag(name, description) => Reply::TagCreated {
            id: company.create_tag(name, description)?,
        },
        Command::EditTag(id, name, description) => {
            company.edit_tag(id, name, description)?;
            Reply::done("已更新共享词条")
        }
        Command::DeleteTag(id) => {
            company.delete_tag(id)?;
            Reply::done("已删除未绑定词条")
        }
        Command::Register(ty, id, title) => {
            company.register_target(ty, id, title)?;
            Reply::done("已登记标签对象")
        }
        Command::Targets(ty, query) => Reply::Targets(company.tag_targets(ty, query)?),
        Command::TargetTags(ty, id) => Reply::Tags(company.target_tags(ty, id)?),
        Command::Link(tag, ty, id, kind, evidence) => {
            company.link_tag(tag, ty, id, kind, evidence)?;
            Reply::done("已关联标签")
        }
        Command::Unlink(tag, ty, id) => {
            company.unlink_tag(tag, ty, id)?;
            Reply::done("已解除标签关联")
        }
        Command::Uses(id) => Reply::Uses(company.tag_uses(id)?),
        Command::Tagged(ty, tags) => Reply::Targets(company.find_tagged(&tags, ty)?),
        Command::Status => Reply::Status {
            mode: "company",
            schema_version: graphite_company_model::COMPANY_META_VERSION,
            authentication: false,
            database: company.path(),
            employees: company.profiles()?.len(),
            departments: company.departments()?.len(),
            tags: company.tags()?.len(),
        },
        Command::Profiles(filter) => {
            let mut profiles = company.profiles()?;
            if let Some(filter) = filter {
                let key = filter.to_ascii_lowercase();
                profiles.retain(|p| {
                    p.employee_id.to_ascii_lowercase().contains(&key)
                        || p.name.to_ascii_lowercase().contains(&key)
                });
            }
            Reply::directory(profiles)
        }
        Command::Profile(key) => Reply::Profile(lookup(&company, key, true)?),
        Command::Candidates(tags) => Reply::directory(company.candidates(&tags)?),
        Command::Departments => Reply::Departments(company.departments()?),
        Command::SetDepartment(id, department) => {
            company.set_department(id, department)?;
            Reply::done(if department.is_some() {
                "已设置部门"
            } else {
                "已清空部门"
            })
        }
        Command::Tags(None) => Reply::Tags(company.tags()?),
        Command::Tags(Some(id)) => Reply::Tags(lookup(&company, id, false)?.tags),
        Command::AssignTag {
            employee,
            kind,
            name,
            description,
            evidence,
        } => {
            company.assign_tag(employee, kind, name, description, evidence)?;
            Reply::done("已关联标签")
        }
        Command::RemoveTag(employee, id) => {
            company.remove_tag(employee, id)?;
            Reply::done("已解除标签关联")
        }
        Command::Remember {
            employee,
            project,
            module,
            summary,
            evidence,
        } => {
            let id = company.remember(employee, project, module, summary, evidence)?;
            company.audit_memory(
                "operator",
                employee,
                "memory.remember",
                Some("company.memory.propose"),
                Some(&format!("memory_id={id} project={project} module={module}")),
            )?;
            Reply::Remembered {
                id,
                status: "pending",
            }
        }
        Command::Find(employee, query, limit) => {
            let mut records = company.find_memories(employee, query, limit)?;
            if employee.is_none() {
                for record in &mut records {
                    record.evidence.clear();
                }
            }
            Reply::Memories(records)
        }
        Command::Memory(id) => Reply::Memory(company.find_memory(id)?),
        Command::Verify(employee, id) => {
            company.verify_memory(employee, id)?;
            company.audit_memory(
                "operator",
                employee,
                "memory.verify",
                Some("company.memory.verify"),
                Some(&format!("memory_id={id}")),
            )?;
            Reply::done("已核实记忆")
        }
        Command::Disable(employee, id) => {
            company.set_memory_disabled(employee, id, true)?;
            company.audit_memory(
                "operator",
                employee,
                "memory.disable",
                Some("company.memory.disable"),
                Some(&format!("memory_id={id}")),
            )?;
            Reply::done("已停用记忆")
        }
        Command::Enable(employee, id) => {
            company.set_memory_disabled(employee, id, false)?;
            company.audit_memory(
                "operator",
                employee,
                "memory.enable",
                Some("company.memory.disable"),
                Some(&format!("memory_id={id}")),
            )?;
            Reply::done("已重新启用记忆")
        }
        Command::Supersede(employee, old, new) => {
            company.supersede_memory(employee, old, new)?;
            company.audit_memory(
                "operator",
                employee,
                "memory.supersede",
                Some("company.memory.supersede"),
                Some(&format!("old_memory_id={old} new_memory_id={new}")),
            )?;
            Reply::done("已替代旧记忆，原记录仍可查询")
        }
        Command::Recall(employee, project, module, query, limit) => {
            Reply::Memories(company.recall(employee, project, module, query, limit)?)
        }
        Command::Context(employee, project, module, query) => {
            let person = lookup(&company, employee, false)?;
            let memories =
                company.recall(&person.employee_id, project, module, query, CONTEXT_LIMIT)?;
            Reply::Context(Context::new(person, memories))
        }
        Command::Archive(project) => {
            let affected = company.archive_project(project)?;
            company.audit_memory(
                "operator",
                project,
                "memory.archive",
                Some("company.memory.archive"),
                Some(&format!("project={project} affected={affected}")),
            )?;
            Reply::Done {
                message: "已归档项目记忆",
                affected: Some(affected),
            }
        }
        Command::Restore(project) => {
            let affected = company.restore_project(project)?;
            company.audit_memory(
                "operator",
                project,
                "memory.restore",
                Some("company.memory.archive"),
                Some(&format!("project={project} affected={affected}")),
            )?;
            Reply::Done {
                message: "已恢复项目记忆",
                affected: Some(affected),
            }
        }
        Command::Forget(employee, id) => {
            let detail = company
                .find_memory(id)
                .ok()
                .map(|memory| {
                    format!(
                        "memory_id={id} project={} module={}",
                        memory.project, memory.module
                    )
                })
                .unwrap_or_else(|| format!("memory_id={id}"));
            company.forget_memory(employee, id)?;
            company.audit_memory(
                "operator",
                employee,
                "memory.forget",
                Some("company.memory.forget"),
                Some(&detail),
            )?;
            Reply::done("已永久删除记忆")
        }
        Command::Purge(project) => {
            let count = company.purge_archived_project(project)?;
            company.audit_memory(
                "operator",
                project,
                "memory.purge",
                Some("company.memory.archive"),
                Some(&format!("project={project} affected={count}")),
            )?;
            Reply::Done {
                message: if count == 0 {
                    "没有可清理的归档记忆"
                } else {
                    "已永久清理项目归档记忆"
                },
                affected: Some(count),
            }
        }
    })
}

fn lookup(company: &DirectoryCompany, key: &str, by_name: bool) -> Result<Profile, String> {
    company.profile(key, by_name)
}
