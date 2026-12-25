use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::ErrorKind;
use std::path::Path;

use graphite_company_model::{
    AppointmentStatus, CompanyDepartment, CompanyMeta, CompanyRole, EMPLOYEE_NODE_VERSION,
    EmployeeAppointment, EmployeeId, EmployeeNode, EmployeeProfile, EmployeeReview, EmployeeTag,
    EmployeeTagKind, EmploymentStatus, TagDefinition, TargetTagLink,
};
use serde::Deserialize;

use super::super::DirectoryError;
use super::super::validate::{display_tag_name, next_id, tag_key, validate_meta};
use super::legacy::{LegacyMeta, RawReview};
use crate::Model;
use crate::directory::DEFAULT_ROOT;
use crate::roster::{
    self, reviews,
    team::{Person, Status, Team, valid_id},
};

const MAX_AVATAR_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Seed {
    root: Option<String>,
    role_tags: HashMap<String, String>,
    acting: HashMap<String, String>,
    skill_labels: HashMap<String, String>,
}

fn is_placeholder(meta: &CompanyMeta) -> bool {
    meta.root == DEFAULT_ROOT
        && meta.departments.is_empty()
        && meta.roles.is_empty()
        && meta.skill_labels.is_empty()
        && meta.tag_dictionary.is_empty()
        && meta.legacy_tag_targets.is_empty()
        && meta.target_tags.is_empty()
        && meta.archived_projects.is_empty()
}

pub(super) struct MergeMaps {
    pub(super) departments: HashMap<i64, i64>,
    pub(super) tags: HashMap<i64, i64>,
}

pub(super) fn merge_meta(
    existing: &CompanyMeta,
    legacy: &LegacyMeta,
) -> Result<(CompanyMeta, MergeMaps), String> {
    if is_placeholder(existing) {
        let meta = CompanyMeta {
            schema_version: graphite_company_model::COMPANY_META_VERSION,
            root: legacy.root.clone(),
            departments: legacy.departments.clone(),
            roles: legacy.roles.clone(),
            skill_labels: legacy.skills.clone(),
            tag_dictionary: legacy.tags.clone(),
            legacy_tag_targets: legacy.targets.clone(),
            target_tags: legacy.target_tags.clone(),
            archived_projects: legacy.archived.clone(),
        };
        validate_meta(&meta)?;
        let departments = legacy.departments.iter().map(|d| (d.id, d.id)).collect();
        let tags = legacy.tags.iter().map(|tag| (tag.id, tag.id)).collect();
        return Ok((meta, MergeMaps { departments, tags }));
    }
    let mut meta = existing.clone();
    let mut dept_map = HashMap::new();
    let mut used_dept_ids: BTreeSet<i64> = meta.departments.iter().map(|d| d.id).collect();
    for department in &legacy.departments {
        if meta.departments.iter().any(|d| d.id == department.id) {
            dept_map.insert(department.id, department.id);
        } else if let Some(found) = meta.departments.iter().find(|d| d.name == department.name) {
            dept_map.insert(department.id, found.id);
        } else {
            let id = next_id(used_dept_ids.iter()).map_err(|e| e.to_string())?;
            used_dept_ids.insert(id);
            dept_map.insert(department.id, id);
            meta.departments.push(CompanyDepartment {
                id,
                name: department.name.clone(),
                parent_id: department.parent_id, // 稍后按映射修正
            });
        }
    }
    for department in &mut meta.departments {
        if let Some(parent) = department.parent_id
            && let Some(mapped) = dept_map.get(&parent)
        {
            department.parent_id = Some(*mapped);
        }
    }
    for role in &legacy.roles {
        if meta.roles.iter().any(|r| r.id == role.id) {
            continue;
        }
        let Some(department_id) = dept_map.get(&role.department_id).copied() else {
            continue;
        };
        meta.roles.push(CompanyRole {
            id: role.id.clone(),
            title: role.title.clone(),
            department_id,
        });
    }
    for (skill, label) in &legacy.skills {
        meta.skill_labels
            .entry(skill.clone())
            .or_insert_with(|| label.clone());
    }
    let mut tag_map = HashMap::new();
    let mut used_tag_ids: BTreeSet<i64> = meta.tag_dictionary.iter().map(|tag| tag.id).collect();
    for tag in &legacy.tags {
        if meta.tag_dictionary.iter().any(|item| item.id == tag.id) {
            tag_map.insert(tag.id, tag.id);
        } else if let Some(found) = meta
            .tag_dictionary
            .iter()
            .find(|item| item.name_key == tag.name_key)
        {
            tag_map.insert(tag.id, found.id);
        } else {
            let id = next_id(used_tag_ids.iter()).map_err(|e| e.to_string())?;
            used_tag_ids.insert(id);
            tag_map.insert(tag.id, id);
            let mut copy = tag.clone();
            copy.id = id;
            meta.tag_dictionary.push(copy);
        }
    }
    for target in &legacy.targets {
        if !meta.legacy_tag_targets.iter().any(|item| {
            item.target_type == target.target_type && item.target_id == target.target_id
        }) {
            meta.legacy_tag_targets.push(target.clone());
        }
    }
    for link in &legacy.target_tags {
        let Some(tag_id) = tag_map.get(&link.tag_id).copied() else {
            continue;
        };
        let target_exists = meta.legacy_tag_targets.iter().any(|target| {
            target.target_type == link.target_type && target.target_id == link.target_id
        });
        let exists = meta.target_tags.iter().any(|item| {
            item.target_type == link.target_type
                && item.target_id == link.target_id
                && item.tag_id == tag_id
        });
        if target_exists && !exists {
            meta.target_tags.push(TargetTagLink {
                target_type: link.target_type,
                target_id: link.target_id.clone(),
                tag_id,
            });
        }
    }
    for item in &legacy.archived {
        if !meta
            .archived_projects
            .iter()
            .any(|existing| existing.project == item.project)
        {
            meta.archived_projects.push(item.clone());
        }
    }
    validate_meta(&meta)?;
    Ok((
        meta,
        MergeMaps {
            departments: dept_map,
            tags: tag_map,
        },
    ))
}

pub(super) fn load_seed(home: &Path) -> Result<Seed, DirectoryError> {
    let path = home.join("organization/pilot-seed.toml");
    match roster::read_file(&path, 1024 * 1024) {
        Ok(bytes) => {
            let source = std::str::from_utf8(&bytes)
                .map_err(|_| DirectoryError::Corrupt("pilot-seed.toml 必须为 UTF-8".into()))?;
            toml::from_str(source).map_err(|e| {
                DirectoryError::Corrupt(format!("pilot-seed.toml 解析失败，{}", e.message()))
            })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Seed::default()),
        Err(error) => Err(DirectoryError::Io(format!(
            "无法读取 pilot-seed.toml，{error}"
        ))),
    }
}

fn roster_status(person: &Person) -> Option<EmploymentStatus> {
    if person.current().any(|a| a.status == Status::Active) {
        Some(EmploymentStatus::Active)
    } else if person.current().next().is_some() {
        Some(EmploymentStatus::Trial)
    } else if !person.appointments.is_empty() {
        Some(EmploymentStatus::Departed)
    } else {
        person.status.map(|status| match status {
            Status::Trial => EmploymentStatus::Trial,
            Status::Active => EmploymentStatus::Active,
            Status::Departed => EmploymentStatus::Departed,
        })
    }
}

pub(super) fn ensure_roster_meta(
    meta: &mut CompanyMeta,
    team: &Team,
    seed: &Seed,
) -> Result<(), DirectoryError> {
    let mut used = meta
        .departments
        .iter()
        .map(|d| d.id)
        .collect::<BTreeSet<_>>();
    for (id, role) in &team.roles {
        if !meta.departments.iter().any(|d| d.name == role.department) {
            let dept_id = next_id(used.iter())?;
            used.insert(dept_id);
            meta.departments.push(CompanyDepartment {
                id: dept_id,
                name: role.department.clone(),
                parent_id: None,
            });
        }
        if !meta.roles.iter().any(|r| r.id == *id) {
            let department_id = meta
                .departments
                .iter()
                .find(|d| d.name == role.department)
                .map(|d| d.id)
                .ok_or_else(|| DirectoryError::Corrupt("名册部门映射失败".into()))?;
            meta.roles.push(CompanyRole {
                id: id.clone(),
                title: role.title.clone(),
                department_id,
            });
        }
    }
    for (skill, label) in &seed.skill_labels {
        meta.skill_labels
            .entry(skill.clone())
            .or_insert_with(|| Some(label.clone()));
    }
    for person in team.people.values() {
        for skill in &person.skills {
            meta.skill_labels.entry(skill.clone()).or_insert(None);
        }
    }
    Ok(())
}

pub(super) fn supplement_node(
    meta: &mut CompanyMeta,
    team: &Team,
    seed: &Seed,
    employee_id: &EmployeeId,
    person: &Person,
    home_reviews: &BTreeMap<EmployeeId, Vec<EmployeeReview>>,
) -> Result<EmployeeNode, DirectoryError> {
    let status = roster_status(person).unwrap_or(EmploymentStatus::Unassigned);
    let mut roles = Vec::new();
    let mut directions = Vec::new();
    for position in person.current() {
        roles.push(position.role.clone());
        let role = &team.roles[&position.role];
        directions.push(role.title.clone());
    }
    let direction = person
        .direction
        .clone()
        .unwrap_or_else(|| directions.join("、"));
    let start = person
        .current()
        .map(|a| a.start_date)
        .min()
        .or(person.start_date)
        .map(|date| date.to_string());
    let report = person
        .current()
        .next()
        .map(|a| a.reports_to.as_str())
        .or(person.reports_to.as_deref());
    let manager_id = report
        .filter(|value| valid_id(value) && *value != employee_id.as_str())
        .map(|value| {
            EmployeeId::parse(value)
                .map_err(|_| DirectoryError::Corrupt(format!("名册 {employee_id} 的上级工号无效")))
        })
        .transpose()?;
    let mut labels: Vec<String> = Vec::new();
    for position in person.current() {
        let role = &team.roles[&position.role];
        let label = seed
            .role_tags
            .get(&position.role)
            .or(person.direction.as_ref())
            .unwrap_or(&role.title);
        if !label.is_empty() && !labels.contains(label) {
            labels.push(label.clone());
        }
    }
    if roles.is_empty()
        && !direction.is_empty()
        && matches!(status, EmploymentStatus::Trial | EmploymentStatus::Active)
    {
        labels.push(direction.clone());
    }
    let mut tags = Vec::new();
    let mut next_tag = meta
        .tag_dictionary
        .iter()
        .map(|tag| tag.id)
        .max()
        .unwrap_or(0)
        + 1;
    for label in labels {
        let display = display_tag_name(&label).map_err(DirectoryError::Invalid)?;
        let key = tag_key(&display);
        let tag = if let Some(found) = meta.tag_dictionary.iter().find(|tag| tag.name_key == key) {
            found.clone()
        } else {
            let tag = TagDefinition {
                id: next_tag,
                name: display.clone(),
                name_key: key,
                description: format!("{display}方向"),
            };
            next_tag += 1;
            meta.tag_dictionary.push(tag.clone());
            tag
        };
        if !tags.iter().any(|item: &EmployeeTag| item.tag_id == tag.id) {
            tags.push(EmployeeTag {
                tag_id: tag.id,
                name: tag.name,
                description: tag.description,
                kind: EmployeeTagKind::Direction,
                evidence: None,
            });
        }
    }
    tags.sort_by_key(|tag| tag.tag_id);
    let appointments = person
        .appointments
        .iter()
        .map(|appointment| EmployeeAppointment {
            role: appointment.role.clone(),
            reports_to: appointment.reports_to.clone(),
            status: match appointment.status {
                Status::Trial => AppointmentStatus::Trial,
                Status::Active => AppointmentStatus::Active,
                Status::Departed => AppointmentStatus::Departed,
            },
            start_date: appointment.start_date.to_string(),
            end_date: appointment.end_date.map(|date| date.to_string()),
            review: appointment.review.clone(),
            limits: appointment.limits.clone(),
        })
        .collect();
    Ok(EmployeeNode {
        schema_version: EMPLOYEE_NODE_VERSION,
        employee_id: employee_id.clone(),
        profile: EmployeeProfile {
            name: person.name.clone(),
            kind: person.kind.clone(),
            status,
            direction,
            acting: seed.acting.get(employee_id.as_str()).cloned(),
            manager_id,
            department: None,
            role_ids: roles,
            skills: person.skills.clone(),
            start_date: start,
            appointments,
        },
        tags,
        memories: Vec::new(),
        reviews: home_reviews.get(employee_id).cloned().unwrap_or_default(),
        avatar: None,
    })
}

pub(super) fn read_reviews(
    home: &Path,
    team: &mut Team,
) -> Result<BTreeMap<EmployeeId, Vec<EmployeeReview>>, DirectoryError> {
    let mut result: BTreeMap<EmployeeId, Vec<EmployeeReview>> = BTreeMap::new();
    reviews::visit(
        &home.join("organization/reviews"),
        team,
        |filename, _review, raw| {
            let parsed: RawReview = serde_json::from_str(raw)
                .map_err(|e| format!("评审 {filename} 原始 JSON 无效，{e}"))?;
            let id = EmployeeId::parse(&parsed.employee_id)
                .map_err(|_| format!("评审 {filename} 工号无效"))?;
            result.entry(id).or_default().push(EmployeeReview {
                source_file: filename.to_owned(),
                original_json: raw.to_owned(),
                kind: parsed.kind,
                role: parsed.role,
                start_date: parsed.start_date,
                date: parsed.date,
                task: parsed.task,
                reviewer: parsed.reviewer,
                evidence: parsed.evidence,
                sha256: parsed.sha256,
                comment: parsed.comment,
                skill: parsed.skill,
            });
            Ok(())
        },
        |path| Err(format!("评审无效或重复，请核对 {}", path.display())),
    )
    .map_err(DirectoryError::Corrupt)?;
    Ok(result)
}

pub(super) fn read_avatar(home: &Path, id: &EmployeeId) -> Option<Vec<u8>> {
    let dir = home.join("organization/avatars");
    let path = dir.join(format!("{id}.glb"));
    roster::check_dir(&dir).ok()?;
    let bytes = roster::read_file(&path, MAX_AVATAR_BYTES).ok()?;
    Model::from_glb(&bytes, id.as_str()).ok()?;
    Some(bytes)
}
