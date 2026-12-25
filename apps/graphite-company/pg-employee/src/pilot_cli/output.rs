use std::path::PathBuf;

use pg_employee::directory::MigrationReport;
use pg_employee::directory::compat::{Organization, Profile, Tag, TagTarget, TagUse};
use pg_employee::memory::Memory;
use serde::Serialize;

#[derive(Serialize)]
#[serde(untagged)]
pub(super) enum Reply {
    Org(Organization),
    DepartmentAdded {
        id: i64,
    },
    TagCreated {
        id: i64,
    },
    TrialAdded {
        employee_id: String,
    },
    Targets(Vec<TagTarget>),
    Uses(Vec<TagUse>),
    Help {
        help: &'static str,
    },
    Status {
        mode: &'static str,
        schema_version: u32,
        authentication: bool,
        database: PathBuf,
        employees: usize,
        departments: usize,
        tags: usize,
    },
    Profiles(Vec<Profile>),
    Profile(Profile),
    Departments(Vec<String>),
    Tags(Vec<Tag>),
    Memories(Vec<Memory>),
    Memory(Memory),
    Context(Context),
    Remembered {
        id: i64,
        status: &'static str,
    },
    Done {
        message: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        affected: Option<usize>,
    },
    Migrated(MigrationReport),
}

impl Reply {
    pub(super) fn directory(mut profiles: Vec<Profile>) -> Self {
        for tag in profiles.iter_mut().flat_map(|p| &mut p.tags) {
            tag.evidence = None;
        }
        Self::Profiles(profiles)
    }

    pub(super) fn done(message: &'static str) -> Self {
        Self::Done {
            message,
            affected: None,
        }
    }

    pub(super) fn format(&self, json: bool) -> Result<String, String> {
        if json {
            return serde_json::to_string(self).map_err(|e| format!("JSON 输出失败，{e}"));
        }
        Ok(match self {
            Self::Org(org) => organization(org),
            Self::DepartmentAdded { id } => format!("已新增部门 #{id}"),
            Self::TagCreated { id } => format!("词条编号 #{id}"),
            Self::TrialAdded { employee_id } => format!("已新增试用档案 {employee_id}"),
            Self::Targets(items) => rows(items, target),
            Self::Uses(items) => rows(items, |item| {
                format!("{}  {}", target(&item.target), kind(&item.kind))
            }),
            Self::Help { help } => help.to_string(),
            Self::Status {
                schema_version,
                database,
                employees,
                departments,
                tags,
                ..
            } => format!(
                "员工试用库 v{schema_version}（本地，未启用身份鉴权）\n{}\n在任 {employees} 人，部门 {departments} 个，词典标签 {tags} 个",
                database.display()
            ),
            Self::Profiles(profiles) => rows(profiles, profile),
            Self::Profile(p) => profile(p),
            Self::Departments(names) => rows(names, Clone::clone),
            Self::Tags(tags) => rows(tags, tag),
            Self::Memories(memories) => rows(memories, memory),
            Self::Memory(m) => memory(m),
            Self::Context(context) => context.text(),
            Self::Remembered { id, .. } => format!("已录入记忆 #{id}，待核实"),
            Self::Done {
                message,
                affected: None,
            } => message.to_string(),
            Self::Done {
                message,
                affected: Some(affected),
            } => format!("{message}，共 {affected} 条"),
            Self::Migrated(report) => migration(report),
        })
    }
}

fn rows<T>(items: &[T], line: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        "无匹配记录".into()
    } else {
        items.iter().map(line).collect::<Vec<_>>().join("\n")
    }
}

fn migration(report: &MigrationReport) -> String {
    let state = if report.already_migrated {
        "已迁移过 v2 试用库，未重复写入"
    } else {
        "已完成 v2 试用库迁移"
    };
    let backup = report.backup_path.as_deref().unwrap_or("无备份");
    let supplemented = if report.supplemented_ids.is_empty() {
        "无".to_owned()
    } else {
        report.supplemented_ids.join("、")
    };
    let when = report
        .migrated_at
        .map(|value| value.to_string())
        .unwrap_or_else(|| "未知".into());
    let database = report.v2_database.as_deref().unwrap_or("未找到");
    format!(
        "{state}\n迁移 {} 人，补建 {} 人，跳过 {} 人，目录共 {} 人\n补建工号  {supplemented}\n备份路径  {backup}\n迁移时间  {when}\nv2 库  {database}",
        report.imported, report.supplemented, report.skipped, report.total
    )
}

fn target(t: &TagTarget) -> String {
    let ty = match t.target_type.as_str() {
        "employee" => "员工",
        "project" => "项目",
        "document" => "文档",
        other => other,
    };
    format!("{ty}  {}  {}", t.target_id, t.title)
}

fn organization(org: &Organization) -> String {
    let mut lines = vec![format!("组织顶层  {}", org.root)];
    for dept in &org.departments {
        let parent = dept
            .parent_id
            .map(|id| format!("部门 #{id}"))
            .unwrap_or_else(|| org.root.clone());
        lines.push(format!("部门 #{}  {}  上级 {parent}", dept.id, dept.name));
    }
    for role in &org.roles {
        lines.push(format!(
            "岗位 {}  {}  所属部门 #{}",
            role.id, role.title, role.department_id
        ));
    }
    for staff in &org.staff {
        let edit = &staff.edit;
        let manager = edit.manager_id.as_deref().unwrap_or(&org.root);
        let roles = if edit.role_ids.is_empty() {
            "无".into()
        } else {
            edit.role_ids.join("、")
        };
        let mut line = format!(
            "员工 {}  {}  汇报给 {manager}  岗位 {roles}",
            staff.employee_id, edit.name
        );
        if !edit.direction.is_empty() {
            line.push_str(&format!("  方向 {}", edit.direction));
        }
        if let Some(acting) = &edit.acting {
            line.push_str(&format!("  暂代 {acting}"));
        }
        if !edit.skills.is_empty() {
            line.push_str(&format!("  技能 {}", edit.skills.join("、")));
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn memory(m: &Memory) -> String {
    let state = match m.status.as_str() {
        "verified" => "已核实",
        "superseded" => "已被替代",
        "pending" => "待核实",
        other => other,
    };
    let replacement = m
        .superseded_by
        .map(|id| format!("（新记忆 #{id}）"))
        .unwrap_or_default();
    let archived = if m.archived { "，已归档" } else { "" };
    let mut text = format!(
        "#{}  {} {}  {} / {}  {state}{replacement}{archived}\n{}",
        m.id, m.employee_id, m.name, m.project, m.module, m.summary
    );
    if !m.evidence.is_empty() {
        text.push_str("\n凭证  ");
        text.push_str(&m.evidence);
    }
    text
}

fn kind(id: &str) -> &str {
    match id {
        "identity" => "身份",
        "direction" => "方向",
        "verified" => "已验证专长",
        "topic" => "主题",
        _ => id,
    }
}

fn tag(t: &Tag) -> String {
    let mut text = format!(
        "#{}  {}  {}  {}",
        t.id,
        kind(&t.kind),
        t.name,
        t.description
    );
    if let Some(evidence) = &t.evidence {
        text.push_str("  凭证 ");
        text.push_str(evidence);
    }
    text
}

fn profile(p: &Profile) -> String {
    let mut text = format!(
        "{}  {}  {}  {}  {}  汇报给 {}",
        p.employee_id,
        p.name,
        p.status,
        p.department.as_deref().unwrap_or("未分配"),
        p.direction,
        p.reports_to
    );
    if let Some(acting) = &p.acting {
        text.push_str("  暂代 ");
        text.push_str(acting);
    }
    if !p.skills.is_empty() {
        text.push_str("\n技能  ");
        text.push_str(&p.skills.join("、"));
    }
    for item in &p.tags {
        text.push('\n');
        text.push_str(&tag(item));
    }
    text
}

// Keep the context allowlist independent of the management records. Adding a
// field to Profile, Tag or Memory must never expose it to the agent by default.
#[derive(Serialize)]
pub(super) struct Context {
    direction: String,
    tags: Vec<ContextTag>,
    skills: Vec<String>,
    memories: Vec<ContextMemory>,
}

#[derive(Serialize)]
struct ContextMemory {
    id: i64,
    summary: String,
}

#[derive(Serialize)]
struct ContextTag {
    kind: String,
    name: String,
}

pub(super) const CONTEXT_LIMIT: usize = 3;

fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

impl Context {
    pub(super) fn new(p: Profile, memories: Vec<Memory>) -> Self {
        let tags = p
            .tags
            .into_iter()
            .take(8)
            .map(|t| ContextTag {
                kind: t.kind,
                name: excerpt(&t.name, 32),
            })
            .collect();
        Self {
            direction: excerpt(&p.direction, 80),
            tags,
            skills: p
                .skills
                .into_iter()
                .filter(|id| id.len() <= 64)
                .take(8)
                .collect(),
            memories: memories
                .into_iter()
                .take(CONTEXT_LIMIT)
                .map(|m| ContextMemory {
                    id: m.id,
                    summary: excerpt(&m.summary, 160),
                })
                .collect(),
        }
    }

    fn text(&self) -> String {
        let tags = self
            .tags
            .iter()
            .map(|t| format!("{}（{}）", t.name, kind(&t.kind)))
            .collect::<Vec<_>>()
            .join("、");
        let mut text = format!(
            "方向  {}\n标签  {tags}\n技能  {}",
            self.direction,
            self.skills.join("、")
        );
        for item in &self.memories {
            text.push_str(&format!("\n- #{}  {}", item.id, item.summary));
        }
        text
    }
}
