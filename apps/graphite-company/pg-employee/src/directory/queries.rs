use graphite_company_model::{
    EmployeeId, EmployeeNode, EmploymentStatus, MemoryStatus, TagTargetType,
};
use serde::Serialize;

use super::store;
use super::tag_nodes::kind_code;
use super::validate::{field, keywords, parse_target_type, tag_key, target_type_str};
use super::{DirectoryError, DirectorySnapshot, EmployeeDirectory};

const CONTEXT_LIMIT: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryTag {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub evidence: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryCandidate {
    pub employee_id: String,
    pub display_number: String,
    pub name: String,
    pub direction: String,
    pub status: String,
    pub reports_to: String,
    pub department: Option<String>,
    pub acting: Option<String>,
    pub role_ids: Vec<String>,
    pub skills: Vec<String>,
    pub tags: Vec<DirectoryTag>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryTagTarget {
    pub target_type: String,
    pub target_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryTagUse {
    pub target: DirectoryTagTarget,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryContextTag {
    pub kind: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryContextMemory {
    pub id: i64,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryMemory {
    pub id: i64,
    pub employee_id: String,
    pub name: String,
    pub project: String,
    pub module: String,
    pub summary: String,
    pub evidence: String,
    pub status: String,
    pub archived: bool,
    pub created_at: i64,
    pub superseded_by: Option<i64>,
}

fn memory_status(status: MemoryStatus) -> &'static str {
    match status {
        MemoryStatus::Pending => "pending",
        MemoryStatus::Verified => "verified",
        MemoryStatus::Superseded => "superseded",
        MemoryStatus::Disabled => "disabled",
    }
}

fn memory_rank(summary: &str, evidence: &str, needle: &str) -> usize {
    if needle.is_empty() || summary.to_ascii_lowercase() == needle {
        0
    } else if summary.to_ascii_lowercase().contains(needle) {
        1
    } else if evidence.to_ascii_lowercase().contains(needle) {
        2
    } else {
        3
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryContext {
    pub direction: String,
    pub tags: Vec<DirectoryContextTag>,
    pub skills: Vec<String>,
    pub memories: Vec<DirectoryContextMemory>,
}

fn status_label(status: EmploymentStatus) -> Option<&'static str> {
    match status {
        EmploymentStatus::Trial => Some("试用"),
        EmploymentStatus::Active => Some("正式"),
        EmploymentStatus::Departed | EmploymentStatus::Unassigned => None,
    }
}

fn tag_of(snapshot: &DirectorySnapshot, node: &EmployeeNode) -> Vec<DirectoryTag> {
    snapshot
        .tags_of(&node.employee_id)
        .iter()
        .map(|tag| DirectoryTag {
            id: tag.tag_id,
            kind: kind_code(tag.kind).to_owned(),
            name: tag.name.clone(),
            description: tag.description.clone(),
            evidence: tag.evidence.clone(),
        })
        .collect()
}

fn clear_evidence(profile: &mut DirectoryCandidate) {
    for tag in &mut profile.tags {
        tag.evidence = None;
    }
}

fn reports_to(snapshot: &DirectorySnapshot, node: &EmployeeNode) -> String {
    if let Some(manager) = &node.profile.manager_id {
        if let Some(found) = snapshot.employee(manager) {
            return format!("{}（{}）", found.profile.name, found.employee_id);
        }
        return manager.to_string();
    }
    let root = &snapshot.meta.root;
    let organ = snapshot.visible_employees().any(|person| {
        root.eq_ignore_ascii_case(&person.profile.name)
            || root.eq_ignore_ascii_case(&format!(
                "{}（{}）",
                person.profile.name, person.employee_id
            ))
    });
    if organ {
        format!("{root}（组织顶层）")
    } else {
        root.clone()
    }
}

fn candidate(snapshot: &DirectorySnapshot, node: &EmployeeNode) -> Option<DirectoryCandidate> {
    Some(DirectoryCandidate {
        employee_id: node.employee_id.to_string(),
        display_number: if node.profile.display_number.is_empty() {
            node.employee_id.to_string()
        } else {
            node.profile.display_number.clone()
        },
        name: node.profile.name.clone(),
        direction: node.profile.direction.clone(),
        status: status_label(node.profile.status)?.to_owned(),
        reports_to: reports_to(snapshot, node),
        department: node.profile.department.as_ref().map(|d| d.name.clone()),
        acting: node.profile.acting.clone(),
        role_ids: node.profile.role_ids.clone(),
        skills: node.profile.skills.clone(),
        tags: tag_of(snapshot, node),
    })
}

fn visible_candidate(
    snapshot: &DirectorySnapshot,
    node: &EmployeeNode,
) -> Result<DirectoryCandidate, DirectoryError> {
    candidate(snapshot, node)
        .ok_or_else(|| DirectoryError::Invalid(format!("员工 {} 不在任", node.employee_id)))
}

fn validate_scope(scope: Option<&str>) -> Result<(), String> {
    match scope {
        None | Some("employee" | "project" | "document") => Ok(()),
        _ => Err("对象类型须为 employee、project 或 document".into()),
    }
}

fn registered_targets(snapshot: &DirectorySnapshot) -> Vec<DirectoryTagTarget> {
    snapshot
        .meta
        .legacy_tag_targets
        .iter()
        .map(|target| DirectoryTagTarget {
            target_type: target_type_str(target.target_type).to_owned(),
            target_id: target.target_id.clone(),
            title: target.title.clone(),
        })
        .collect()
}

fn object_targets(snapshot: &DirectorySnapshot) -> Vec<DirectoryTagTarget> {
    let mut items: Vec<_> = snapshot
        .visible_employees()
        .map(|node| DirectoryTagTarget {
            target_type: "employee".into(),
            target_id: node.employee_id.to_string(),
            title: node.profile.name.clone(),
        })
        .collect();
    items.extend(registered_targets(snapshot));
    items.sort_by(|a, b| {
        a.target_type
            .cmp(&b.target_type)
            .then_with(|| a.target_id.cmp(&b.target_id))
    });
    items
}

fn tag_names(snapshot: &DirectorySnapshot, ty: &str, id: &str) -> Vec<String> {
    match ty {
        "employee" => snapshot
            .visible_employees()
            .find(|node| node.employee_id.as_str() == id)
            .map(|node| {
                snapshot
                    .tags_of(&node.employee_id)
                    .iter()
                    .map(|tag| tag_key(&tag.name))
                    .collect()
            })
            .unwrap_or_default(),
        "project" | "document" => {
            let wanted = if ty == "project" {
                TagTargetType::Project
            } else {
                TagTargetType::Document
            };
            let ids: Vec<i64> = snapshot
                .meta
                .target_tags
                .iter()
                .filter(|link| link.target_type == wanted && link.target_id == id)
                .map(|link| link.tag_id)
                .collect();
            snapshot
                .meta
                .tag_dictionary
                .iter()
                .filter(|tag| ids.contains(&tag.id))
                .map(|tag| tag.name_key.clone())
                .collect()
        }
        _ => Vec::new(),
    }
}

fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

fn tag_objects_filter(
    snapshot: &DirectorySnapshot,
    terms: &[String],
    scope: Option<&str>,
) -> Vec<DirectoryTagTarget> {
    object_targets(snapshot)
        .into_iter()
        .filter(|target| scope.is_none_or(|wanted| target.target_type == wanted))
        .filter(|target| {
            let names = tag_names(snapshot, &target.target_type, &target.target_id);
            terms
                .iter()
                .all(|term| names.iter().any(|name| name.contains(term)))
        })
        .collect()
}

impl EmployeeDirectory {
    pub fn profiles(
        &self,
        filter: Option<&str>,
    ) -> Result<Vec<DirectoryCandidate>, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        let key = filter.map(str::to_ascii_lowercase);
        let mut result = Vec::new();
        for node in snapshot.visible_employees() {
            let mut profile = visible_candidate(&snapshot, node)?;
            if let Some(key) = &key
                && !profile.employee_id.to_ascii_lowercase().contains(key)
                && !profile.display_number.to_ascii_lowercase().contains(key)
                && !profile.name.to_ascii_lowercase().contains(key)
            {
                continue;
            }
            clear_evidence(&mut profile);
            result.push(profile);
        }
        Ok(result)
    }

    pub fn profile(&self, key: &str, by_name: bool) -> Result<DirectoryCandidate, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        let mut matches = snapshot.visible_employees().filter(|node| {
            node.employee_id.as_str().eq_ignore_ascii_case(key)
                || node.profile.display_number.eq_ignore_ascii_case(key)
                || (by_name && node.profile.name.eq_ignore_ascii_case(key))
        });
        let Some(node) = matches.next() else {
            return Err(DirectoryError::NotFound(
                "没有匹配的在任员工，请核对工号或姓名".into(),
            ));
        };
        if matches.next().is_some() {
            return Err(DirectoryError::Duplicate(
                "找到多位同名员工，请使用工号".into(),
            ));
        }
        visible_candidate(&snapshot, node)
    }

    pub fn candidates(&self, tags: &[String]) -> Result<Vec<DirectoryCandidate>, DirectoryError> {
        let terms = keywords(tags).map_err(DirectoryError::Invalid)?;
        let snapshot = store::load_parsed(self)?.snapshot;
        let mut result = Vec::new();
        for node in snapshot.visible_employees() {
            let matched = terms.iter().all(|term| {
                snapshot
                    .tags_of(&node.employee_id)
                    .iter()
                    .any(|tag| tag_key(&tag.name).contains(term))
            });
            if matched {
                let mut profile = visible_candidate(&snapshot, node)?;
                clear_evidence(&mut profile);
                result.push(profile);
            }
        }
        Ok(result)
    }

    pub fn departments(&self) -> Result<Vec<String>, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        let mut names: Vec<_> = snapshot
            .departments
            .into_iter()
            .map(|department| department.name)
            .collect();
        names.sort();
        Ok(names)
    }

    pub fn tags(&self, employee: Option<&EmployeeId>) -> Result<Vec<DirectoryTag>, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        if let Some(id) = employee {
            let node = snapshot
                .visible_employees()
                .find(|node| node.employee_id == *id)
                .ok_or_else(|| DirectoryError::NotFound(format!("试用库中没有在职员工 {id}")))?;
            return Ok(tag_of(&snapshot, node));
        }
        let mut tags: Vec<_> = snapshot
            .meta
            .tag_dictionary
            .into_iter()
            .map(|tag| DirectoryTag {
                id: tag.id,
                kind: "topic".into(),
                name: tag.name,
                description: tag.description,
                evidence: None,
            })
            .collect();
        tags.sort_by_key(|tag| tag.id);
        Ok(tags)
    }

    pub fn tag_targets(
        &self,
        target_type: Option<&str>,
        query: &str,
    ) -> Result<Vec<DirectoryTagTarget>, DirectoryError> {
        validate_scope(target_type).map_err(DirectoryError::Invalid)?;
        let query = query.trim();
        if !query.is_empty() {
            field(query, "对象关键词", 512).map_err(DirectoryError::Invalid)?;
        }
        let term = tag_key(query);
        let snapshot = store::load_parsed(self)?.snapshot;
        let mut items = object_targets(&snapshot);
        items.retain(|item| {
            target_type.is_none_or(|wanted| item.target_type == wanted)
                && (term.is_empty()
                    || tag_key(&item.target_id).contains(&term)
                    || tag_key(&item.title).contains(&term))
        });
        Ok(items)
    }

    pub fn target_tags(
        &self,
        target_type: &str,
        target_id: &str,
    ) -> Result<Vec<DirectoryTag>, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        match target_type {
            "employee" => {
                let id = EmployeeId::parse(target_id)
                    .map_err(|_| DirectoryError::Invalid("工号须为 GH- 加四位数字".into()))?;
                let node = snapshot
                    .visible_employees()
                    .find(|node| node.employee_id == id)
                    .ok_or_else(|| {
                        DirectoryError::NotFound(format!("试用库中没有在职员工 {id}"))
                    })?;
                Ok(tag_of(&snapshot, node))
            }
            "project" | "document" => {
                let kind = parse_target_type(target_type)
                    .map_err(DirectoryError::Invalid)?
                    .ok_or_else(|| DirectoryError::Invalid("对象类型无效".into()))?;
                let exists = snapshot
                    .meta
                    .legacy_tag_targets
                    .iter()
                    .any(|target| target.target_type == kind && target.target_id == target_id);
                if !exists {
                    return Err(DirectoryError::NotFound(
                        "该类型下没有此编号，请先登记项目或文档".into(),
                    ));
                }
                let ids: Vec<i64> = snapshot
                    .meta
                    .target_tags
                    .iter()
                    .filter(|link| link.target_type == kind && link.target_id == target_id)
                    .map(|link| link.tag_id)
                    .collect();
                let mut tags: Vec<_> = snapshot
                    .meta
                    .tag_dictionary
                    .iter()
                    .filter(|tag| ids.contains(&tag.id))
                    .map(|tag| DirectoryTag {
                        id: tag.id,
                        kind: "topic".into(),
                        name: tag.name.clone(),
                        description: tag.description.clone(),
                        evidence: None,
                    })
                    .collect();
                tags.sort_by_key(|tag| tag.id);
                Ok(tags)
            }
            _ => Err(DirectoryError::Invalid(
                "对象类型须为 employee、project 或 document".into(),
            )),
        }
    }

    pub fn tag_uses(&self, id: i64) -> Result<Vec<DirectoryTagUse>, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        let mut uses = Vec::new();
        for node in &snapshot.employees {
            for tag in snapshot
                .tags_of(&node.employee_id)
                .iter()
                .filter(|tag| tag.tag_id == id)
            {
                uses.push(DirectoryTagUse {
                    target: DirectoryTagTarget {
                        target_type: "employee".into(),
                        target_id: node.employee_id.to_string(),
                        title: node.profile.name.clone(),
                    },
                    kind: kind_code(tag.kind).to_owned(),
                });
            }
        }
        for link in snapshot
            .meta
            .target_tags
            .iter()
            .filter(|link| link.tag_id == id)
        {
            let ty = target_type_str(link.target_type);
            if let Some(target) = snapshot.meta.legacy_tag_targets.iter().find(|target| {
                target.target_type == link.target_type && target.target_id == link.target_id
            }) {
                uses.push(DirectoryTagUse {
                    target: DirectoryTagTarget {
                        target_type: ty.to_owned(),
                        target_id: target.target_id.clone(),
                        title: target.title.clone(),
                    },
                    kind: "topic".into(),
                });
            }
        }
        uses.sort_by(|a, b| {
            a.target
                .target_type
                .cmp(&b.target.target_type)
                .then_with(|| a.target.target_id.cmp(&b.target.target_id))
        });
        Ok(uses)
    }

    pub fn find_tagged(
        &self,
        tags: &[String],
        target_type: Option<&str>,
    ) -> Result<Vec<DirectoryTagTarget>, DirectoryError> {
        validate_scope(target_type).map_err(DirectoryError::Invalid)?;
        if tags.is_empty() {
            return self.tag_targets(target_type, "");
        }
        let terms = keywords(tags).map_err(DirectoryError::Invalid)?;
        let snapshot = store::load_parsed(self)?.snapshot;
        Ok(tag_objects_filter(&snapshot, &terms, target_type))
    }

    pub fn context(
        &self,
        key: &str,
        project: &str,
        module: &str,
        query: &str,
    ) -> Result<DirectoryContext, DirectoryError> {
        field(project, "项目", 128).map_err(DirectoryError::Invalid)?;
        field(module, "模块", 128).map_err(DirectoryError::Invalid)?;
        let query = query.trim();
        if !query.is_empty() {
            field(query, "关键词", 256).map_err(DirectoryError::Invalid)?;
        }
        let snapshot = store::load_parsed(self)?.snapshot;
        let mut matches = snapshot
            .visible_employees()
            .filter(|node| node.employee_id.as_str().eq_ignore_ascii_case(key));
        let Some(node) = matches.next() else {
            return Err(DirectoryError::NotFound(
                "没有匹配的在任员工，请核对工号或姓名".into(),
            ));
        };
        if matches.next().is_some() {
            return Err(DirectoryError::Duplicate(
                "找到多位同名员工，请使用工号".into(),
            ));
        }
        let person = visible_candidate(&snapshot, node)?;
        let needle = query.to_ascii_lowercase();
        let project_archived = snapshot
            .meta
            .archived_projects
            .iter()
            .any(|item| item.project == project);
        let mut memories: Vec<_> = if project_archived {
            Vec::new()
        } else {
            node.memories
                .iter()
                .filter(|memory| {
                    memory.status == MemoryStatus::Verified
                        && memory.project == project
                        && memory.module == module
                        && memory.superseded_at.is_none()
                })
                .filter(|memory| {
                    needle.is_empty()
                        || memory.summary.to_ascii_lowercase().contains(&needle)
                        || memory.evidence.to_ascii_lowercase().contains(&needle)
                        || memory.project.to_ascii_lowercase().contains(&needle)
                        || memory.module.to_ascii_lowercase().contains(&needle)
                        || node
                            .employee_id
                            .as_str()
                            .to_ascii_lowercase()
                            .contains(&needle)
                        || node.profile.name.to_ascii_lowercase().contains(&needle)
                })
                .collect()
        };
        memories.sort_by_key(|memory| {
            let summary = memory.summary.to_ascii_lowercase();
            let evidence = memory.evidence.to_ascii_lowercase();
            let rank = if needle.is_empty() || summary == needle {
                0
            } else if summary.contains(&needle) {
                1
            } else if evidence.contains(&needle) {
                2
            } else {
                3
            };
            (
                rank,
                std::cmp::Reverse(memory.created_at),
                std::cmp::Reverse(memory.id),
            )
        });
        let tags = snapshot
            .tags_of(&node.employee_id)
            .iter()
            .take(8)
            .map(|tag| DirectoryContextTag {
                kind: kind_code(tag.kind).to_owned(),
                name: excerpt(&tag.name, 32),
            })
            .collect();
        let skills = node
            .profile
            .skills
            .iter()
            .filter(|id| id.len() <= 64)
            .take(8)
            .cloned()
            .collect();
        Ok(DirectoryContext {
            direction: excerpt(&person.direction, 80),
            tags,
            skills,
            memories: memories
                .into_iter()
                .take(CONTEXT_LIMIT)
                .map(|memory| DirectoryContextMemory {
                    id: memory.id,
                    summary: excerpt(&memory.summary, 160),
                })
                .collect(),
        })
    }

    fn collect_memories(
        snapshot: &DirectorySnapshot,
        employee: Option<&EmployeeId>,
        query: &str,
        limit: usize,
        recall: Option<(&str, &str)>,
    ) -> Result<Vec<DirectoryMemory>, DirectoryError> {
        let query = query.trim();
        if !query.is_empty() {
            field(query, "关键词", 256).map_err(DirectoryError::Invalid)?;
        }
        let needle = query.to_ascii_lowercase();
        let limit = limit.min(50);
        if let Some(id) = employee {
            let present = snapshot
                .visible_employees()
                .any(|node| node.employee_id == *id);
            if !present {
                return Err(DirectoryError::NotFound(format!(
                    "试用库中没有在职员工 {id}"
                )));
            }
        }
        if recall.is_none()
            && let Some(number) = query.strip_prefix('#')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            let wanted: i64 = number
                .parse()
                .map_err(|_| DirectoryError::Invalid("记忆编号超出范围".into()))?;
            let mut rows: Vec<DirectoryMemory> = snapshot
                .employees
                .iter()
                .filter(|node| employee.is_none_or(|id| node.employee_id == *id))
                .flat_map(|node| {
                    node.memories
                        .iter()
                        .filter(move |memory| memory.id == wanted)
                        .map(move |memory| Self::directory_memory(snapshot, node, memory))
                })
                .collect();
            rows.truncate(limit);
            return Ok(rows);
        }
        let archived: std::collections::HashSet<&str> = snapshot
            .meta
            .archived_projects
            .iter()
            .map(|item| item.project.as_str())
            .collect();
        let mut rows: Vec<DirectoryMemory> = Vec::new();
        for node in &snapshot.employees {
            if employee.is_some_and(|id| node.employee_id != *id) {
                continue;
            }
            for memory in &node.memories {
                if let Some((project, module)) = recall
                    && (memory.status != MemoryStatus::Verified
                        || memory.project != project
                        || memory.module != module
                        || archived.contains(memory.project.as_str())
                        || memory.superseded_at.is_some())
                {
                    continue;
                }
                let hit = needle.is_empty()
                    || memory.summary.to_ascii_lowercase().contains(&needle)
                    || memory.evidence.to_ascii_lowercase().contains(&needle)
                    || memory.project.to_ascii_lowercase().contains(&needle)
                    || memory.module.to_ascii_lowercase().contains(&needle)
                    || node
                        .employee_id
                        .as_str()
                        .to_ascii_lowercase()
                        .contains(&needle)
                    || node.profile.name.to_ascii_lowercase().contains(&needle);
                if hit {
                    rows.push(Self::directory_memory(snapshot, node, memory));
                }
            }
        }
        rows.sort_by_key(|memory| {
            (
                memory_rank(&memory.summary, &memory.evidence, &needle),
                std::cmp::Reverse(memory.created_at),
                std::cmp::Reverse(memory.id),
            )
        });
        rows.truncate(limit);
        Ok(rows)
    }

    fn directory_memory(
        snapshot: &DirectorySnapshot,
        node: &EmployeeNode,
        memory: &graphite_company_model::EmployeeMemory,
    ) -> DirectoryMemory {
        DirectoryMemory {
            id: memory.id,
            employee_id: node.employee_id.to_string(),
            name: node.profile.name.clone(),
            project: memory.project.clone(),
            module: memory.module.clone(),
            summary: memory.summary.clone(),
            evidence: memory.evidence.clone(),
            status: memory_status(memory.status).to_owned(),
            archived: snapshot
                .meta
                .archived_projects
                .iter()
                .any(|item| item.project == memory.project),
            created_at: memory.created_at,
            superseded_by: memory.superseded_by,
        }
    }

    /// 管理检索：包含全部状态，`#编号` 精确匹配；凭证的跨员工隐藏由上层在批量结果中处理。
    pub fn find_memories(
        &self,
        employee: Option<&EmployeeId>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<DirectoryMemory>, DirectoryError> {
        let snapshot = store::load_parsed(self)?.snapshot;
        Self::collect_memories(&snapshot, employee, query, limit, None)
    }

    /// 仅召回本人同项目、同模块下已核实、未归档、未被替代的记忆。
    pub fn recall(
        &self,
        employee: &EmployeeId,
        project: &str,
        module: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<DirectoryMemory>, DirectoryError> {
        field(project, "项目", 128).map_err(DirectoryError::Invalid)?;
        field(module, "模块", 128).map_err(DirectoryError::Invalid)?;
        let snapshot = store::load_parsed(self)?.snapshot;
        Self::collect_memories(
            &snapshot,
            Some(employee),
            query,
            limit,
            Some((project, module)),
        )
    }
}
