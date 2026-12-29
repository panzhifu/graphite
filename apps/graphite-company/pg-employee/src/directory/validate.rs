use std::collections::{HashMap, HashSet};

use graphite_company_model::{COMPANY_META_VERSION, CompanyMeta, TagTargetType};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use super::DirectoryError;

pub(crate) fn text(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

pub(crate) fn slug(value: &str) -> bool {
    value.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

pub(crate) fn field(value: &str, label: &str, limit: usize) -> Result<(), String> {
    if !text(value) || value.chars().count() > limit {
        return Err(format!(
            "{label}须为 1 到 {limit} 字的单行文本，首尾不能有空格"
        ));
    }
    Ok(())
}

pub(crate) fn display_tag_name(name: &str) -> Result<String, String> {
    let display = name.split_whitespace().collect::<Vec<_>>().join(" ");
    field(&display, "标签名称", 128)?;
    Ok(display)
}

pub(crate) fn tag_key(value: &str) -> String {
    value
        .nfc()
        .flat_map(char::to_lowercase)
        .case_fold()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn keywords(tags: &[String]) -> Result<Vec<String>, String> {
    tags.iter()
        .map(|tag| display_tag_name(tag).map(|name| tag_key(&name)))
        .collect()
}

pub(crate) fn validate_root_name(name: &str) -> Result<(), String> {
    field(name, "组织顶层名称", 128)?;
    if name
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("GH-"))
    {
        return Err("组织顶层名称不能是员工工号".into());
    }
    Ok(())
}

pub(crate) fn validate_slug(value: &str, label: &str) -> Result<(), String> {
    if slug(value) {
        Ok(())
    } else {
        Err(format!("{label}编号须由小写字母、数字和分隔用的短横线组成"))
    }
}

pub(crate) fn validate_meta(meta: &CompanyMeta) -> Result<(), String> {
    if meta.schema_version != COMPANY_META_VERSION {
        return Err(format!(
            "公司元数据版本 {} 不受支持，当前支持 {COMPANY_META_VERSION}",
            meta.schema_version
        ));
    }
    validate_root_name(&meta.root)?;
    let mut skills = HashSet::new();
    for (id, label) in &meta.skill_labels {
        validate_slug(id, "技能")?;
        if !skills.insert(id.as_str()) {
            return Err(format!("技能编号 {id} 重复"));
        }
        if let Some(label) = label {
            field(label, "技能名称", 128)?;
        }
    }
    let mut tag_ids = HashSet::new();
    let mut keys = HashSet::new();
    for tag in &meta.tag_dictionary {
        if tag.id <= 0 || !tag_ids.insert(tag.id) {
            return Err("标签词典编号无效或重复".into());
        }
        display_tag_name(&tag.name)?;
        field(&tag.description, "标签说明", 1024)?;
        if tag.name_key != tag_key(&tag.name) || !keys.insert(tag.name_key.as_str()) {
            return Err("标签词典名称键无效或重复".into());
        }
    }
    let mut targets = HashSet::new();
    for target in &meta.legacy_tag_targets {
        field(&target.target_id, "对象编号", 256)?;
        field(&target.title, "对象标题", 512)?;
        if !targets.insert((
            target_type_str(target.target_type),
            target.target_id.as_str(),
        )) {
            return Err("登记的标签对象重复".into());
        }
    }
    let mut links = HashSet::new();
    for link in &meta.target_tags {
        if !tag_ids.contains(&link.tag_id) {
            return Err(format!("标签对象关联了不存在的词条 #{}", link.tag_id));
        }
        if !targets.contains(&(target_type_str(link.target_type), link.target_id.as_str())) {
            return Err("标签对象关联了未登记的编号".into());
        }
        if !links.insert((
            target_type_str(link.target_type),
            link.target_id.as_str(),
            link.tag_id,
        )) {
            return Err("标签对象关联重复".into());
        }
    }
    let mut archived = HashSet::new();
    for item in &meta.archived_projects {
        field(&item.project, "项目", 128)?;
        if !archived.insert(item.project.as_str()) {
            return Err("归档项目重复".into());
        }
    }
    Ok(())
}

pub(crate) fn validate_tree<T: Eq + std::hash::Hash + Clone>(
    parents: &HashMap<T, Option<T>>,
    label: &str,
) -> Result<(), String> {
    let mut done = HashSet::new();
    let mut path = HashSet::new();
    for start in parents.keys() {
        let mut current = start.clone();
        while !done.contains(&current) {
            if !path.insert(current.clone()) {
                return Err(format!("{label}关系不能自指或形成循环"));
            }
            match parents.get(&current) {
                Some(Some(parent)) => current = parent.clone(),
                Some(None) => break,
                None => return Err(format!("{label}引用了无效的上级")),
            }
        }
        done.extend(path.drain());
    }
    Ok(())
}

pub(crate) fn target_type_str(kind: TagTargetType) -> &'static str {
    match kind {
        TagTargetType::Project => "project",
        TagTargetType::Document => "document",
    }
}

pub(crate) fn parse_target_type(value: &str) -> Result<Option<TagTargetType>, String> {
    match value {
        "all" => Ok(None),
        "project" => Ok(Some(TagTargetType::Project)),
        "document" => Ok(Some(TagTargetType::Document)),
        _ => Err("对象类型应项目、文档或 all".into()),
    }
}

pub(crate) fn max_i64(items: impl IntoIterator<Item = i64>) -> i64 {
    items.into_iter().max().unwrap_or(0)
}

pub(crate) fn next_id<'a>(ids: impl IntoIterator<Item = &'a i64>) -> Result<i64, DirectoryError> {
    max_i64(ids.into_iter().copied())
        .checked_add(1)
        .ok_or_else(|| DirectoryError::Invalid("编号已用尽".into()))
}
