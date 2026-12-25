use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::ErrorKind;
use std::path::Path;

use graphite_company_model::{
    AppointmentStatus, CompanyDepartment, CompanyMeta, CompanyRole, EMPLOYEE_NODE_VERSION,
    EmployeeAppointment, EmployeeId, EmployeeNode, EmployeeProfile, EmployeeReview, EmployeeTag,
    EmployeeTagKind, EmploymentStatus, TagDefinition,
};
use serde::Deserialize;

use super::super::DirectoryError;
use super::super::validate::{display_tag_name, next_id, tag_key};
use crate::Model;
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
    for label in labels {
        let display = display_tag_name(&label).map_err(DirectoryError::Invalid)?;
        let key = tag_key(&display);
        let tag = if let Some(found) = meta.tag_dictionary.iter().find(|tag| tag.name_key == key) {
            found.clone()
        } else {
            let tag = TagDefinition {
                id: next_id(meta.tag_dictionary.iter().map(|tag| &tag.id))?,
                name: display.clone(),
                name_key: key,
                description: format!("{display}方向"),
            };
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
        |filename, parsed, raw| {
            let id = EmployeeId::parse(&parsed.employee_id)
                .map_err(|_| format!("评审 {filename} 工号无效"))?;
            result.entry(id).or_default().push(EmployeeReview {
                source_file: filename.to_owned(),
                original_json: raw.to_owned(),
                kind: parsed.kind.clone(),
                role: parsed.role.clone(),
                start_date: parsed.start_date.clone(),
                date: parsed.date.clone(),
                task: parsed.task.clone(),
                reviewer: parsed.reviewer.clone(),
                evidence: parsed.evidence.clone(),
                sha256: parsed.sha256.clone(),
                comment: parsed.comment.clone(),
                skill: parsed.skill.clone(),
            });
            Ok(())
        },
        |path| Err(format!("评审无效或重复，请核对 {}", path.display())),
    )
    .map_err(DirectoryError::Corrupt)?;
    Ok(result)
}

pub(super) fn read_avatar(home: &Path, id: &EmployeeId) -> Result<Option<Vec<u8>>, String> {
    let dir = home.join("organization/avatars");
    let path = dir.join(format!("{id}.glb"));
    let bytes =
        match roster::check_dir(&dir).and_then(|()| roster::read_file(&path, MAX_AVATAR_BYTES)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{id}.glb 无法读取，{error}")),
        };
    Model::from_glb(&bytes, id.as_str()).map_err(|_| format!("{id}.glb 无效"))?;
    Ok(Some(bytes))
}
