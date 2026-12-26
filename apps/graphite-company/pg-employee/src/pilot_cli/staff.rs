use std::collections::HashSet;
use std::io::{self, Read};

use pg_employee::directory::compat::{DirectoryCompany, StaffEdit, StaffInfo};
use serde::{Deserialize, Deserializer};

const MAX_BYTES: usize = 64 * 1024;

// An omitted field preserves its current value. A supplied null must pass
// through T's deserializer, so only the two nullable fields accept it.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Patch {
    #[serde(deserialize_with = "present")]
    name: Option<String>,
    #[serde(deserialize_with = "present")]
    direction: Option<String>,
    #[serde(deserialize_with = "present")]
    acting: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    manager_id: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    role_ids: Option<Vec<String>>,
    #[serde(deserialize_with = "present")]
    skills: Option<Vec<String>>,
}

pub(super) fn slug(value: &str) -> Result<&str, String> {
    if value.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    }) {
        Ok(value)
    } else {
        Err("岗位和技能 ID 只能由小写英文字母、数字和分隔用的短横线组成".into())
    }
}

pub(super) fn employee_id(id: &str) -> Result<&str, String> {
    if id
        .strip_prefix("GH-")
        .is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit()))
    {
        Ok(id)
    } else {
        Err("工号须为 GH- 加四位数字".into())
    }
}

impl Patch {
    pub(super) fn parse(source: &str, employee: Option<&str>) -> Result<Self, String> {
        if source == "-" {
            Self::read(io::stdin().lock(), employee)
        } else {
            Self::read(source.as_bytes(), employee)
        }
    }

    pub(super) fn read(input: impl Read, employee: Option<&str>) -> Result<Self, String> {
        let mut data = Vec::new();
        input
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("读取员工 JSON 失败，{e}"))?;
        if data.len() > MAX_BYTES {
            return Err("员工 JSON 超过 64 KiB".into());
        }
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
        if data.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return Err("员工资料须为一个 JSON 对象".into());
        }
        let patch: Self = serde_json::from_slice(data).map_err(|e| {
            format!(
                "员工 JSON 第 {} 行第 {} 列格式或字段无效，请核对字段名、类型及是否重复",
                e.line(),
                e.column()
            )
        })?;
        if patch == Self::default() {
            return Err("请至少填写一个员工字段".into());
        }
        if employee.is_none() && patch.name.is_none() {
            return Err("新增试用员工必须填写 name".into());
        }
        for (value, limit) in [
            (patch.name.as_deref(), 128),
            (patch.direction.as_deref().filter(|s| !s.is_empty()), 1024),
            (patch.acting.as_ref().and_then(Option::as_deref), 1024),
        ] {
            let Some(text) = value else {
                continue;
            };
            if text.chars().count() > limit {
                return Err(format!("员工字段长度超过 {limit} 字"));
            }
            if text.is_empty() || text.trim() != text || text.chars().any(char::is_control) {
                return Err(
                    "姓名、方向和代行职责须为首尾无空白的单行文本，清空代行职责请用 null".into(),
                );
            }
        }
        if let Some(Some(id)) = &patch.manager_id {
            employee_id(id)?;
            if employee == Some(id.as_str()) {
                return Err("上级不能是本人".into());
            }
        }
        for ids in [&patch.role_ids, &patch.skills].into_iter().flatten() {
            let mut seen = HashSet::new();
            for id in ids {
                if !seen.insert(slug(id)?) {
                    return Err("岗位或技能列表中有重复 ID".into());
                }
            }
        }
        Ok(patch)
    }

    pub(super) fn save(self, company: &DirectoryCompany, current: StaffInfo) -> Result<(), String> {
        let edit = self.merge(Some(current.edit.clone()));
        company.edit_staff_if_current(&current.employee_id, &current.edit, &edit)
    }

    pub(super) fn merge(self, existing: Option<StaffEdit>) -> StaffEdit {
        let base = existing.unwrap_or_else(|| StaffEdit {
            name: String::new(),
            direction: String::new(),
            acting: None,
            manager_id: None,
            role_ids: Vec::new(),
            skills: Vec::new(),
        });
        StaffEdit {
            name: self.name.unwrap_or(base.name),
            direction: self.direction.unwrap_or(base.direction),
            acting: self.acting.unwrap_or(base.acting),
            manager_id: self.manager_id.unwrap_or(base.manager_id),
            role_ids: self.role_ids.unwrap_or(base.role_ids),
            skills: self.skills.unwrap_or(base.skills),
        }
    }
}
