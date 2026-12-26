use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use serde::Deserialize;
use toml::value::{Date, Datetime};

use super::team::{Person, Team, slug, started, text};
use super::{check_dir, read_file};

const MAX_REVIEW_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct Review {
    pub(crate) kind: String,
    pub employee_id: String,
    pub role: String,
    pub start_date: String,
    pub(crate) date: String,
    pub task: String,
    pub(crate) reviewer: String,
    pub(crate) evidence: String,
    pub(crate) sha256: String,
    pub(crate) comment: String,
    pub(crate) skill: Option<String>,
}

pub(super) fn count(dir: &Path, team: &mut Team) -> Result<(), String> {
    visit(dir, team, |_, _, _| Ok(()), |_| Ok(()))
}

/// 普通画布跳过坏记录。一次性导入不能静默漏掉原始资料，由调用者决定如何处理。
pub(crate) fn visit(
    dir: &Path,
    team: &mut Team,
    mut accepted: impl FnMut(&str, &Review, &str) -> Result<(), String>,
    mut invalid: impl FnMut(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let failure = |e| format!("无法读取评审目录 {}，{e}", dir.display());
    match check_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result.map_err(failure)?,
    }
    let mut tasks = HashSet::new();
    for entry in fs::read_dir(dir).map_err(failure)? {
        let entry = entry.map_err(failure)?;
        let path = entry.path();
        if path.extension().is_none_or(|s| s != "json") {
            invalid(&path)?;
            continue;
        }
        let Some(file) = path.file_name().and_then(|s| s.to_str()) else {
            invalid(&path)?;
            continue;
        };
        let Some((id, digest)) = file.strip_suffix(".json").and_then(|s| s.rsplit_once('-')) else {
            invalid(&path)?;
            continue;
        };
        let Some(person) = team.people.get_mut(id) else {
            invalid(&path)?;
            continue;
        };
        if !hex_digest(digest) || !entry.file_type().map_err(failure)?.is_file() {
            invalid(&path)?;
            continue;
        }
        let bytes = read_file(&path, MAX_REVIEW_BYTES)
            .map_err(|e| format!("无法读取评审 {}，{e}", path.display()))?;
        let Ok(raw) = std::str::from_utf8(&bytes) else {
            invalid(&path)?;
            continue;
        };
        let Ok(record) = serde_json::from_str::<Review>(raw) else {
            invalid(&path)?;
            continue;
        };
        if record.employee_id != id || !record.valid(person, team.today) {
            invalid(&path)?;
            continue;
        }
        let task = record
            .task
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if !tasks.insert((record.employee_id.clone(), task)) {
            invalid(&path)?;
            continue;
        }
        accepted(file, &record, raw)?;
        person.reviews += 1;
    }
    Ok(())
}

impl Review {
    fn valid(&self, person: &Person, today: u64) -> bool {
        let Some(date) = parse_date(&self.date) else {
            return false;
        };
        if self.kind != "work"
            || !started(date, today)
            || !text(&self.comment)
            || !text(&self.task)
            || self.task.contains("模拟面试")
            || self
                .task
                .to_ascii_lowercase()
                .replace([' ', '_', '-'], "")
                .contains("mockinterview")
            || self.reviewer.to_lowercase() == person.name.to_lowercase()
            || self.skill.as_deref().is_some_and(|s| !slug(s))
        {
            return false;
        }

        // 历史实绩保留当时的摘要和技能。证据移走或技能退役不抹去旧评审。
        if !hex_digest(&self.sha256)
            || !text(&self.evidence)
            || self.evidence.contains([':', '\\'])
            || self
                .evidence
                .split('/')
                .any(|s| matches!(s, "" | "." | ".."))
        {
            return false;
        }
        person.appointments.iter().any(|a| {
            a.role == self.role
                && a.reports_to == self.reviewer
                && a.start_date.to_string() == self.start_date
                && a.start_date <= date
                && a.end_date.is_none_or(|end| date <= end)
        })
    }
}

fn parse_date(value: &str) -> Option<Date> {
    let day = value.parse::<Datetime>().ok()?.date?;
    (day.to_string() == value).then_some(day)
}

fn hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
