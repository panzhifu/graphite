use std::collections::{BTreeMap, HashMap};

use graphite_company_model::{
    AppointmentStatus, ArchivedProject, CompanyDepartment, CompanyRole, EmployeeAppointment,
    EmployeeId, EmployeeMemory, EmployeeProfile, EmployeeReview, EmployeeTagKind, EmploymentStatus,
    LegacyTagTarget, MemoryStatus, TagDefinition, TagTargetType, TargetTagLink,
};
use rusqlite::Connection;
use serde::Deserialize;

use crate::directory::DirectoryError;

pub(super) struct LegacyMeta {
    pub(super) root: String,
    pub(super) departments: Vec<CompanyDepartment>,
    pub(super) roles: Vec<CompanyRole>,
    pub(super) skills: BTreeMap<String, Option<String>>,
    pub(super) tags: Vec<TagDefinition>,
    pub(super) targets: Vec<LegacyTagTarget>,
    pub(super) target_tags: Vec<TargetTagLink>,
    pub(super) archived: Vec<ArchivedProject>,
}

pub(super) struct LegacyEmployee {
    pub(super) profile: EmployeeProfile,
    pub(super) tags: Vec<(i64, EmployeeTagKind, Option<String>)>,
    pub(super) memories: Vec<EmployeeMemory>,
    pub(super) reviews: Vec<EmployeeReview>,
}

pub(super) struct LegacyData {
    pub(super) meta: LegacyMeta,
    pub(super) employees: BTreeMap<EmployeeId, LegacyEmployee>,
}

#[derive(Deserialize)]
pub(super) struct RawReview {
    pub(super) kind: String,
    pub(super) employee_id: String,
    pub(super) role: String,
    pub(super) start_date: String,
    pub(super) date: String,
    pub(super) task: String,
    pub(super) reviewer: String,
    pub(super) evidence: String,
    pub(super) sha256: String,
    pub(super) comment: String,
    #[serde(default)]
    pub(super) skill: Option<String>,
}

fn parse_employment(value: &str) -> Result<EmploymentStatus, DirectoryError> {
    match value {
        "trial" => Ok(EmploymentStatus::Trial),
        "active" => Ok(EmploymentStatus::Active),
        "departed" => Ok(EmploymentStatus::Departed),
        "unassigned" => Ok(EmploymentStatus::Unassigned),
        other => Err(DirectoryError::Corrupt(format!("v2 员工状态无效，{other}"))),
    }
}

fn parse_appointment(value: &str) -> Result<AppointmentStatus, DirectoryError> {
    match value {
        "trial" => Ok(AppointmentStatus::Trial),
        "active" => Ok(AppointmentStatus::Active),
        "departed" => Ok(AppointmentStatus::Departed),
        other => Err(DirectoryError::Corrupt(format!("v2 任命状态无效，{other}"))),
    }
}

fn parse_memory(value: &str) -> Result<MemoryStatus, DirectoryError> {
    match value {
        "pending" => Ok(MemoryStatus::Pending),
        "verified" => Ok(MemoryStatus::Verified),
        "superseded" => Ok(MemoryStatus::Superseded),
        other => Err(DirectoryError::Corrupt(format!("v2 记忆状态无效，{other}"))),
    }
}

fn parse_tag_kind(value: &str) -> Result<EmployeeTagKind, DirectoryError> {
    match value {
        "identity" => Ok(EmployeeTagKind::Identity),
        "direction" => Ok(EmployeeTagKind::Direction),
        "verified" => Ok(EmployeeTagKind::Verified),
        "topic" => Ok(EmployeeTagKind::Topic),
        other => Err(DirectoryError::Corrupt(format!("v2 标签用途无效，{other}"))),
    }
}

fn parse_target(value: &str) -> Result<TagTargetType, DirectoryError> {
    match value {
        "project" => Ok(TagTargetType::Project),
        "document" => Ok(TagTargetType::Document),
        other => Err(DirectoryError::Corrupt(format!(
            "v2 标签对象类型无效，{other}"
        ))),
    }
}

pub(super) fn read_legacy(conn: &Connection) -> Result<LegacyData, DirectoryError> {
    let db = |e: rusqlite::Error| DirectoryError::Corrupt(format!("读取 v2 试用库失败，{e}"));
    let root: String = conn
        .query_row(
            "SELECT root FROM organization WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .map_err(db)?;
    let departments: Vec<CompanyDepartment> = conn
        .prepare("SELECT id,name,parent_id FROM departments ORDER BY id")
        .map_err(db)?
        .query_map([], |row| {
            Ok(CompanyDepartment {
                id: row.get(0)?,
                name: row.get(1)?,
                parent_id: row.get(2)?,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let roles: Vec<CompanyRole> = conn
        .prepare("SELECT id,title,department_id FROM roles ORDER BY id")
        .map_err(db)?
        .query_map([], |row| {
            Ok(CompanyRole {
                id: row.get(0)?,
                title: row.get(1)?,
                department_id: row.get(2)?,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let skills: BTreeMap<String, Option<String>> = conn
        .prepare("SELECT id,label FROM skills ORDER BY id")
        .map_err(db)?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let tags: Vec<TagDefinition> = conn
        .prepare("SELECT id,name,name_key,description FROM tags ORDER BY id")
        .map_err(db)?
        .query_map([], |row| {
            Ok(TagDefinition {
                id: row.get(0)?,
                name: row.get(1)?,
                name_key: row.get(2)?,
                description: row.get(3)?,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;
    let targets: Vec<LegacyTagTarget> = conn
        .prepare(
            "SELECT target_type,target_id,title FROM tag_targets ORDER BY target_type,target_id",
        )
        .map_err(db)?
        .query_map([], |row| {
            let ty: String = row.get(0)?;
            Ok((ty, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })
        .map_err(db)?
        .map(|row| {
            let (ty, id, title) = row.map_err(db)?;
            Ok(LegacyTagTarget {
                target_type: parse_target(&ty)?,
                target_id: id,
                title,
            })
        })
        .collect::<Result<_, DirectoryError>>()?;
    let target_tags: Vec<TargetTagLink> = conn
        .prepare("SELECT target_type,target_id,tag_id FROM target_tags ORDER BY target_type,target_id,tag_id")
        .map_err(db)?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })
        .map_err(db)?
        .map(|row| {
            let (ty, id, tag_id) = row.map_err(db)?;
            Ok(TargetTagLink {
                target_type: parse_target(&ty)?,
                target_id: id,
                tag_id,
            })
        })
        .collect::<Result<_, DirectoryError>>()?;
    let archived: Vec<ArchivedProject> = conn
        .prepare("SELECT project,archived_at FROM archived_projects ORDER BY project")
        .map_err(db)?
        .query_map([], |row| {
            Ok(ArchivedProject {
                project: row.get(0)?,
                archived_at: row.get(1)?,
            })
        })
        .map_err(db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(db)?;

    let dept_names: HashMap<i64, String> =
        departments.iter().map(|d| (d.id, d.name.clone())).collect();
    let mut roles_by_emp: HashMap<String, Vec<String>> = HashMap::new();
    for row in conn
        .prepare("SELECT employee_id,role_id FROM employee_roles ORDER BY employee_id,position")
        .map_err(db)?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db)?
    {
        let (employee, role) = row.map_err(db)?;
        roles_by_emp.entry(employee).or_default().push(role);
    }
    let mut skills_by_emp: HashMap<String, Vec<String>> = HashMap::new();
    for row in conn
        .prepare("SELECT employee_id,skill_id FROM employee_skills ORDER BY employee_id,position")
        .map_err(db)?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db)?
    {
        let (employee, skill) = row.map_err(db)?;
        skills_by_emp.entry(employee).or_default().push(skill);
    }
    let mut appointments: HashMap<String, Vec<EmployeeAppointment>> = HashMap::new();
    for row in conn
        .prepare("SELECT employee_id,role,reports_to,status,start_date,end_date,review,limits FROM appointments ORDER BY employee_id,start_date,role")
        .map_err(db)?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(db)?
    {
        let (employee, role, reports_to, status, start, end, review, limits) = row.map_err(db)?;
        appointments
            .entry(employee)
            .or_default()
            .push(EmployeeAppointment {
                role,
                reports_to,
                status: parse_appointment(&status)?,
                start_date: start,
                end_date: end,
                review,
                limits,
            });
    }

    let mut employees = BTreeMap::new();
    for row in conn
        .prepare("SELECT id,name,kind,status,direction,acting,manager_id,department_id,start_date FROM employees ORDER BY id")
        .map_err(db)?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })
        .map_err(db)?
    {
        let (id, name, kind, status, direction, acting, manager, department_id, start_date) =
            row.map_err(db)?;
        let employee_id = EmployeeId::parse(&id).map_err(|_| {
            DirectoryError::Corrupt(format!("v2 试用库包含无效工号 {id}"))
        })?;
        let manager_id = manager
            .map(|value| {
                EmployeeId::parse(&value).map_err(|_| {
                    DirectoryError::Corrupt(format!("v2 员工 {id} 的上级工号无效"))
                })
            })
            .transpose()?;
        let department = department_id
            .map(|dep| {
                let name = dept_names.get(&dep).ok_or_else(|| {
                    DirectoryError::Corrupt(format!("v2 员工 {id} 引用了不存在的部门"))
                })?;
                Ok(graphite_company_model::DepartmentRef {
                    id: dep,
                    name: name.clone(),
                })
            })
            .transpose()?;
        let profile = EmployeeProfile {
            name,
            kind,
            status: parse_employment(&status)?,
            direction,
            acting,
            manager_id,
            department,
            role_ids: roles_by_emp.remove(&id).unwrap_or_default(),
            skills: skills_by_emp.remove(&id).unwrap_or_default(),
            start_date,
            appointments: appointments.remove(&id).unwrap_or_default(),
        };
        employees.insert(
            employee_id.clone(),
            LegacyEmployee {
                profile,
                tags: Vec::new(),
                memories: Vec::new(),
                reviews: Vec::new(),
            },
        );
    }

    for row in conn
        .prepare("SELECT employee_id,tag_id,kind,evidence FROM employee_tags ORDER BY employee_id,tag_id")
        .map_err(db)?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(db)?
    {
        let (employee, tag_id, kind, evidence) = row.map_err(db)?;
        let id = EmployeeId::parse(&employee)
            .map_err(|_| DirectoryError::Corrupt(format!("v2 员工标签工号无效，{employee}")))?;
        let target = employees.get_mut(&id).ok_or_else(|| {
            DirectoryError::Corrupt(format!("v2 员工标签引用了未知工号 {employee}"))
        })?;
        target.tags.push((tag_id, parse_tag_kind(&kind)?, evidence));
    }

    for row in conn
        .prepare("SELECT id,employee_id,project,module,summary,evidence,status,created_at,superseded_at,superseded_by FROM memories ORDER BY employee_id,created_at,id")
        .map_err(db)?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, Option<i64>>(9)?,
            ))
        })
        .map_err(db)?
    {
        let (id, employee, project, module, summary, evidence, status, created_at, superseded_at, superseded_by) =
            row.map_err(db)?;
        let owner = EmployeeId::parse(&employee)
            .map_err(|_| DirectoryError::Corrupt(format!("v2 记忆工号无效，{employee}")))?;
        let entry = employees.get_mut(&owner).ok_or_else(|| {
            DirectoryError::Corrupt(format!("v2 记忆引用了未知工号 {employee}"))
        })?;
        entry.memories.push(EmployeeMemory {
            id,
            project,
            module,
            summary,
            evidence,
            status: parse_memory(&status)?,
            created_at,
            superseded_at,
            superseded_by,
        });
    }

    for row in conn
        .prepare("SELECT employee_id,role,start_date,task,source_file,original_json FROM reviews ORDER BY employee_id,source_file")
        .map_err(db)?
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(db)?
    {
        let (employee, role, start_date, task, source_file, original_json) = row.map_err(db)?;
        let owner = EmployeeId::parse(&employee)
            .map_err(|_| DirectoryError::Corrupt(format!("v2 评审工号无效，{employee}")))?;
        let raw: RawReview = serde_json::from_str(&original_json).map_err(|e| {
            DirectoryError::Corrupt(format!("v2 评审 {source_file} 原始 JSON 无效，{e}"))
        })?;
        if raw.employee_id != employee || raw.role != role || raw.start_date != start_date || raw.task != task {
            return Err(DirectoryError::Corrupt(format!(
                "v2 评审 {source_file} 与原始 JSON 不一致"
            )));
        }
        let entry = employees.get_mut(&owner).ok_or_else(|| {
            DirectoryError::Corrupt(format!("v2 评审引用了未知工号 {employee}"))
        })?;
        entry.reviews.push(EmployeeReview {
            source_file,
            original_json,
            kind: raw.kind,
            role: raw.role,
            start_date: raw.start_date,
            date: raw.date,
            task: raw.task,
            reviewer: raw.reviewer,
            evidence: raw.evidence,
            sha256: raw.sha256,
            comment: raw.comment,
            skill: raw.skill,
        });
    }

    Ok(LegacyData {
        meta: LegacyMeta {
            root,
            departments,
            roles,
            skills,
            tags,
            targets,
            target_tags,
            archived,
        },
        employees,
    })
}
