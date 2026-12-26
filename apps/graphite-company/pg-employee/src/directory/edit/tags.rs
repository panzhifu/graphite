use graphite_company_model::{
    EmployeeId, EmployeeTag, EmployeeTagKind, LegacyTagTarget, TagDefinition, TagTargetType,
    TargetTagLink,
};

use super::EditSession;
use crate::directory::validate::{display_tag_name, field, next_id, parse_target_type, tag_key};
use crate::directory::{DirectoryError, EmployeeDirectory, is_canvas_visible};

pub(crate) const TAG_CONFLICT: &str = "词条已变动，请重新选择并核对凭证";

fn parse_kind(value: &str) -> Result<EmployeeTagKind, String> {
    match value {
        "identity" => Ok(EmployeeTagKind::Identity),
        "direction" => Ok(EmployeeTagKind::Direction),
        "verified" => Ok(EmployeeTagKind::Verified),
        "topic" => Ok(EmployeeTagKind::Topic),
        _ => Err("员工标签用途须为 identity、direction、verified 或 topic".into()),
    }
}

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

fn check_evidence(
    employee_id: &EmployeeId,
    kind: EmployeeTagKind,
    name_key: &str,
    description: &str,
    evidence: Option<&str>,
) -> Result<(), String> {
    if let Some(value) = evidence {
        field(value, "评审凭证", 2048)?;
    }
    if kind == EmployeeTagKind::Verified
        && evidence.is_none_or(|value| {
            let proof = tag_key(value);
            proof == name_key
                || proof == tag_key(description)
                || proof == tag_key(employee_id.as_str())
        })
    {
        return Err("已验证专长须提供该员工的独立评审凭证".into());
    }
    Ok(())
}

fn bind(
    session: &mut EditSession,
    employee_id: &EmployeeId,
    tag: &TagDefinition,
    kind: EmployeeTagKind,
    evidence: Option<&str>,
) -> Result<(), DirectoryError> {
    require_visible(session, employee_id)?;
    let mut tags = session.tags(employee_id).to_vec();
    if tags.iter().any(|item| item.tag_id == tag.id) {
        return Err(DirectoryError::Duplicate(
            "该员工已关联此标签，变更用途或凭证前请先解除原关联".into(),
        ));
    }
    check_evidence(employee_id, kind, &tag.name_key, &tag.description, evidence)
        .map_err(DirectoryError::Invalid)?;
    tags.push(EmployeeTag {
        tag_id: tag.id,
        name: tag.name.clone(),
        description: tag.description.clone(),
        kind,
        evidence: evidence.map(str::to_owned),
    });
    tags.sort_by_key(|item| item.tag_id);
    session.set_employee_tags(employee_id, tags)?;
    Ok(())
}

fn dictionary_tag(session: &EditSession, id: i64) -> Option<TagDefinition> {
    session
        .meta()
        .tag_dictionary
        .iter()
        .find(|tag| tag.id == id)
        .cloned()
}

impl EmployeeDirectory {
    pub fn create_tag(&self, name: &str, description: &str) -> Result<i64, DirectoryError> {
        let display = display_tag_name(name).map_err(DirectoryError::Invalid)?;
        field(description, "标签说明", 1024).map_err(DirectoryError::Invalid)?;
        let normalized = tag_key(&display);
        let mut session = EditSession::begin(self)?;
        if session
            .meta()
            .tag_dictionary
            .iter()
            .any(|tag| tag.name_key == normalized)
        {
            return Err(DirectoryError::Duplicate(
                "已有同名标签，请从词典中选择并关联".into(),
            ));
        }
        let id = next_id(session.meta().tag_dictionary.iter().map(|tag| &tag.id))?;
        let mut meta = session.meta().clone();
        meta.tag_dictionary.push(TagDefinition {
            id,
            name: display,
            name_key: normalized,
            description: description.to_owned(),
        });
        session.set_meta(meta)?;
        session.commit(self)?;
        Ok(id)
    }

    pub fn edit_tag(&self, id: i64, name: &str, description: &str) -> Result<(), DirectoryError> {
        let display = display_tag_name(name).map_err(DirectoryError::Invalid)?;
        field(description, "标签说明", 1024).map_err(DirectoryError::Invalid)?;
        let normalized = tag_key(&display);
        let mut session = EditSession::begin(self)?;
        let current = dictionary_tag(&session, id)
            .ok_or_else(|| DirectoryError::NotFound("标签不存在".into()))?;
        if current.name_key == normalized && current.description == description {
            return Ok(());
        }
        if session.employees().iter().any(|node| {
            session
                .tags(&node.employee_id)
                .iter()
                .any(|tag| tag.tag_id == id && tag.kind == EmployeeTagKind::Verified)
        }) {
            return Err(DirectoryError::Invalid(
                "此标签用于已验证专长，请先解除全部专长关联，修改后重新评审。".into(),
            ));
        }
        if session
            .meta()
            .tag_dictionary
            .iter()
            .any(|tag| tag.id != id && tag.name_key == normalized)
        {
            return Err(DirectoryError::Duplicate("已有同名标签，请修改名称".into()));
        }
        let mut meta = session.meta().clone();
        if let Some(tag) = meta.tag_dictionary.iter_mut().find(|tag| tag.id == id) {
            tag.name = display.clone();
            tag.name_key = normalized;
            tag.description = description.to_owned();
        }
        let affected: Vec<EmployeeId> = session
            .employees()
            .iter()
            .filter(|node| {
                session
                    .tags(&node.employee_id)
                    .iter()
                    .any(|tag| tag.tag_id == id)
            })
            .map(|node| node.employee_id.clone())
            .collect();
        session.set_meta(meta)?;
        for employee_id in affected {
            let mut tags = session.tags(&employee_id).to_vec();
            for tag in tags.iter_mut().filter(|tag| tag.tag_id == id) {
                tag.name = display.clone();
                tag.description = description.to_owned();
            }
            session.set_employee_tags(&employee_id, tags)?;
        }
        session.commit(self)
    }

    pub fn delete_tag(&self, id: i64) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        if dictionary_tag(&session, id).is_none() {
            return Err(DirectoryError::Invalid(
                "标签不存在或仍有关联，请核对并先解除关联".into(),
            ));
        }
        let used = session.employees().iter().any(|node| {
            session
                .tags(&node.employee_id)
                .iter()
                .any(|tag| tag.tag_id == id)
        }) || session
            .meta()
            .target_tags
            .iter()
            .any(|link| link.tag_id == id);
        if used {
            return Err(DirectoryError::Invalid(
                "标签不存在或仍有关联，请核对并先解除关联".into(),
            ));
        }
        let mut meta = session.meta().clone();
        meta.tag_dictionary.retain(|tag| tag.id != id);
        session.set_meta(meta)?;
        session.commit(self)
    }

    pub fn assign_tag(
        &self,
        employee_id: &EmployeeId,
        kind: EmployeeTagKind,
        name: &str,
        description: &str,
        evidence: Option<&str>,
    ) -> Result<(), DirectoryError> {
        let display = display_tag_name(name).map_err(DirectoryError::Invalid)?;
        field(description, "标签说明", 1024).map_err(DirectoryError::Invalid)?;
        let normalized = tag_key(&display);
        let mut session = EditSession::begin(self)?;
        require_visible(&session, employee_id)?;
        let existing = session
            .meta()
            .tag_dictionary
            .iter()
            .find(|tag| tag.name_key == normalized)
            .cloned();
        let (tag, new_tag) = match existing {
            Some(tag) if tag.description != description => {
                return Err(DirectoryError::Invalid(
                    "同名标签已有不同说明，请使用公司词典中的说明".into(),
                ));
            }
            Some(tag) => (tag, false),
            None => {
                let id = next_id(session.meta().tag_dictionary.iter().map(|tag| &tag.id))?;
                let tag = TagDefinition {
                    id,
                    name: display,
                    name_key: normalized,
                    description: description.to_owned(),
                };
                (tag, true)
            }
        };
        check_evidence(employee_id, kind, &tag.name_key, &tag.description, evidence)
            .map_err(DirectoryError::Invalid)?;
        if session
            .tags(employee_id)
            .iter()
            .any(|item| item.tag_id == tag.id)
        {
            return Err(DirectoryError::Duplicate(
                "该员工已关联此标签，变更用途或凭证前请先解除原关联".into(),
            ));
        }
        if new_tag {
            let mut meta = session.meta().clone();
            meta.tag_dictionary.push(tag.clone());
            session.set_meta(meta)?;
        }
        bind(&mut session, employee_id, &tag, kind, evidence)?;
        session.commit(self)
    }

    pub fn link_employee_tag(
        &self,
        employee_id: &EmployeeId,
        tag_id: i64,
        kind: EmployeeTagKind,
        evidence: Option<&str>,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let tag = dictionary_tag(&session, tag_id)
            .ok_or_else(|| DirectoryError::NotFound("标签不存在".into()))?;
        bind(&mut session, employee_id, &tag, kind, evidence)?;
        session.commit(self)
    }

    /// 按档案表单中看到的词条编号、名称和说明核对，不比较无关词条。
    pub fn link_employee_tag_if_current(
        &self,
        employee_id: &EmployeeId,
        tag_id: i64,
        expected_name: &str,
        expected_description: &str,
        kind: EmployeeTagKind,
        evidence: Option<&str>,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let tag = dictionary_tag(&session, tag_id)
            .filter(|tag| tag.name == expected_name && tag.description == expected_description);
        let Some(tag) = tag else {
            return Err(DirectoryError::Conflict(TAG_CONFLICT.into()));
        };
        bind(&mut session, employee_id, &tag, kind, evidence)?;
        session.commit(self)
    }

    pub fn unlink_employee_tag(
        &self,
        employee_id: &EmployeeId,
        tag_id: i64,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        if session.employee(employee_id).is_none() {
            return Err(DirectoryError::NotFound("该对象未关联此标签".into()));
        }
        let mut tags = session.tags(employee_id).to_vec();
        let before = tags.len();
        tags.retain(|tag| tag.tag_id != tag_id);
        if tags.len() == before {
            return Err(DirectoryError::NotFound("该对象未关联此标签".into()));
        }
        session.set_employee_tags(employee_id, tags)?;
        session.commit(self)
    }

    pub fn remove_tag(&self, employee_id: &EmployeeId, tag_id: i64) -> Result<(), DirectoryError> {
        self.unlink_employee_tag(employee_id, tag_id)
    }

    pub fn register_reference_target(
        &self,
        target_type: TagTargetType,
        target_id: &str,
        title: &str,
    ) -> Result<(), DirectoryError> {
        field(target_id, "对象编号", 256).map_err(DirectoryError::Invalid)?;
        field(title, "对象标题", 512).map_err(DirectoryError::Invalid)?;
        let mut session = EditSession::begin(self)?;
        let mut meta = session.meta().clone();
        if let Some(target) = meta
            .legacy_tag_targets
            .iter_mut()
            .find(|item| item.target_type == target_type && item.target_id == target_id)
        {
            target.title = title.to_owned();
        } else {
            meta.legacy_tag_targets.push(LegacyTagTarget {
                target_type,
                target_id: target_id.to_owned(),
                title: title.to_owned(),
            });
        }
        session.set_meta(meta)?;
        session.commit(self)
    }

    pub fn register_target(
        &self,
        target_type: &str,
        target_id: &str,
        title: &str,
    ) -> Result<(), DirectoryError> {
        if target_type == "employee" {
            return Err(DirectoryError::Invalid("员工请通过人事档案维护".into()));
        }
        let kind = parse_target_type(target_type)
            .map_err(DirectoryError::Invalid)?
            .ok_or_else(|| DirectoryError::Invalid("对象类型须为 project 或 document".into()))?;
        self.register_reference_target(kind, target_id, title)
    }

    pub fn link_reference_tag(
        &self,
        tag_id: i64,
        target_type: TagTargetType,
        target_id: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), DirectoryError> {
        if kind != "topic" || evidence.is_some() {
            return Err(DirectoryError::Invalid(
                "项目和文档只接受无个人凭证的 topic 标签".into(),
            ));
        }
        let mut session = EditSession::begin(self)?;
        let registered = session
            .meta()
            .legacy_tag_targets
            .iter()
            .any(|target| target.target_type == target_type && target.target_id == target_id);
        if !registered {
            return Err(DirectoryError::Invalid(
                "该类型下没有此编号，请先登记项目或文档".into(),
            ));
        }
        let exists = dictionary_tag(&session, tag_id).is_some();
        let duplicate = session.meta().target_tags.iter().any(|link| {
            link.target_type == target_type && link.target_id == target_id && link.tag_id == tag_id
        });
        if !exists || duplicate {
            return Err(DirectoryError::Invalid(
                "标签不存在或该对象已关联此标签".into(),
            ));
        }
        let mut meta = session.meta().clone();
        meta.target_tags.push(TargetTagLink {
            target_type,
            target_id: target_id.to_owned(),
            tag_id,
        });
        session.set_meta(meta)?;
        session.commit(self)
    }

    pub fn unlink_reference_tag(
        &self,
        tag_id: i64,
        target_type: TagTargetType,
        target_id: &str,
    ) -> Result<(), DirectoryError> {
        let mut session = EditSession::begin(self)?;
        let mut meta = session.meta().clone();
        let before = meta.target_tags.len();
        meta.target_tags.retain(|link| {
            !(link.tag_id == tag_id
                && link.target_type == target_type
                && link.target_id == target_id)
        });
        if meta.target_tags.len() == before {
            return Err(DirectoryError::NotFound("该对象未关联此标签".into()));
        }
        session.set_meta(meta)?;
        session.commit(self)
    }

    pub fn link_tag(
        &self,
        tag_id: i64,
        target_type: &str,
        target_id: &str,
        kind: &str,
        evidence: Option<&str>,
    ) -> Result<(), DirectoryError> {
        match target_type {
            "employee" => {
                let employee = EmployeeId::parse(target_id)
                    .map_err(|_| DirectoryError::Invalid("工号须为 GH- 加四位数字".into()))?;
                let kind = parse_kind(kind).map_err(DirectoryError::Invalid)?;
                self.link_employee_tag(&employee, tag_id, kind, evidence)
            }
            "project" | "document" => {
                let target_kind = parse_target_type(target_type)
                    .map_err(DirectoryError::Invalid)?
                    .ok_or_else(|| {
                        DirectoryError::Invalid("对象类型须为 project 或 document".into())
                    })?;
                self.link_reference_tag(tag_id, target_kind, target_id, kind, evidence)
            }
            _ => Err(DirectoryError::Invalid(
                "对象类型须为 employee、project 或 document".into(),
            )),
        }
    }

    pub fn unlink_tag(
        &self,
        tag_id: i64,
        target_type: &str,
        target_id: &str,
    ) -> Result<(), DirectoryError> {
        match target_type {
            "employee" => {
                let employee = EmployeeId::parse(target_id)
                    .map_err(|_| DirectoryError::Invalid("工号须为 GH- 加四位数字".into()))?;
                self.unlink_employee_tag(&employee, tag_id)
            }
            "project" | "document" => {
                let target_kind = parse_target_type(target_type)
                    .map_err(DirectoryError::Invalid)?
                    .ok_or_else(|| {
                        DirectoryError::Invalid("对象类型须为 project 或 document".into())
                    })?;
                self.unlink_reference_tag(tag_id, target_kind, target_id)
            }
            _ => Err(DirectoryError::Invalid(
                "对象类型须为 employee、project 或 document".into(),
            )),
        }
    }
}
