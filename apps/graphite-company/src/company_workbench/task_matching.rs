//! Deterministic employee suggestions for company tasks.
//!
//! Matching is read-only and intentionally transparent: it scores active
//! employees by skill, direction, tag and department overlap with the task
//! text, then uses the current open-task count as a light load tie-breaker.

use pg_employee::directory::compat::Profile;
use serde::Serialize;

use super::task::Task;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MatchCandidate {
    pub employee_id: String,
    pub display_number: String,
    pub name: String,
    pub department: Option<String>,
    pub direction: String,
    pub skills: Vec<String>,
    pub open_tasks: usize,
    pub score: i64,
    pub reasons: Vec<String>,
}

pub struct MatchRequest<'a> {
    pub text: &'a str,
    pub department: Option<&'a str>,
    pub preferred_department: Option<&'a str>,
    pub limit: usize,
}

pub fn rank_candidates(
    profiles: &[Profile],
    tasks: &[Task],
    request: &MatchRequest<'_>,
) -> Vec<MatchCandidate> {
    let haystack = request.text.to_lowercase();
    let terms = match_terms(&haystack);
    let wanted_department = request
        .department
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let preferred_department = request
        .preferred_department
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut candidates = Vec::new();
    for profile in profiles {
        if wanted_department.is_some_and(|wanted| profile.department.as_deref() != Some(wanted)) {
            continue;
        }
        let open_tasks = tasks
            .iter()
            .filter(|task| {
                !task.status().is_terminal()
                    && task
                        .assignee_id()
                        .is_some_and(|id| id.as_str() == profile.employee_id)
            })
            .count();
        let mut score = 0i64;
        let mut reasons = Vec::new();
        for skill in &profile.skills {
            if skill_matches(skill, &haystack, &terms) {
                score += 8;
                reasons.push(format!("技能匹配：{skill}"));
            }
        }
        if contains_match(&profile.direction, &haystack, &terms) {
            score += 4;
            reasons.push(format!("方向匹配：{}", profile.direction));
        }
        if let Some(acting) = profile.acting.as_deref()
            && acting != profile.direction
            && contains_match(acting, &haystack, &terms)
        {
            score += 3;
            reasons.push(format!("代理方向匹配：{acting}"));
        }
        if let Some(department) = profile.department.as_deref() {
            if preferred_department == Some(department) {
                score += 5;
                reasons.push(format!("部门匹配：{department}"));
            } else if contains_match(department, &haystack, &terms) {
                score += 2;
                reasons.push(format!("部门提及：{department}"));
            }
        }
        for tag in &profile.tags {
            if contains_match(&tag.name, &haystack, &terms) {
                score += 2;
                reasons.push(format!("标签匹配：{}", tag.name));
            }
        }
        if open_tasks == 0 {
            score += 1;
            reasons.push("当前无进行中任务".into());
        } else {
            score -= (open_tasks as i64) * 2;
        }
        if reasons.is_empty() {
            reasons.push("暂无直接匹配，按当前负载排序".into());
        }
        candidates.push(MatchCandidate {
            employee_id: profile.employee_id.clone(),
            display_number: profile.display_number.clone(),
            name: profile.name.clone(),
            department: profile.department.clone(),
            direction: profile.direction.clone(),
            skills: profile.skills.clone(),
            open_tasks,
            score,
            reasons,
        });
    }
    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.open_tasks.cmp(&b.open_tasks))
            .then_with(|| a.employee_id.cmp(&b.employee_id))
    });
    candidates.truncate(request.limit.max(1));
    candidates
}

fn skill_matches(skill: &str, haystack: &str, terms: &[String]) -> bool {
    let lowered = skill.trim().to_lowercase();
    if lowered.is_empty() {
        return false;
    }
    if lowered.len() >= 2 && haystack.contains(&lowered) {
        return true;
    }
    lowered
        .split(|character: char| !(character.is_alphanumeric() || is_cjk(character)))
        .filter(|part| part.chars().count() >= 2)
        .any(|part| contains_match(part, haystack, terms))
}

fn contains_match(field: &str, haystack: &str, terms: &[String]) -> bool {
    let field = field.trim().to_lowercase();
    if field.chars().count() < 2 {
        return false;
    }
    haystack.contains(&field) || terms.iter().any(|term| field.contains(term))
}

fn match_terms(text: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut ascii = String::new();
    let mut cjk = String::new();
    let flush_ascii = |buffer: &mut String, out: &mut Vec<String>| {
        if buffer.chars().count() >= 2 {
            out.push(std::mem::take(buffer));
        } else {
            buffer.clear();
        }
    };
    let flush_cjk = |buffer: &mut String, out: &mut Vec<String>| {
        let chars: Vec<char> = buffer.chars().collect();
        if chars.len() >= 2 {
            out.push(chars.iter().collect());
            for window in chars.windows(2) {
                out.push(window.iter().collect());
            }
        }
        buffer.clear();
    };
    for character in text.chars() {
        if is_cjk(character) {
            flush_ascii(&mut ascii, &mut terms);
            cjk.push(character);
        } else if character.is_alphanumeric() {
            flush_cjk(&mut cjk, &mut terms);
            ascii.push(character);
        } else {
            flush_ascii(&mut ascii, &mut terms);
            flush_cjk(&mut cjk, &mut terms);
        }
    }
    flush_ascii(&mut ascii, &mut terms);
    flush_cjk(&mut cjk, &mut terms);
    terms.sort();
    terms.dedup();
    terms
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_workbench::model::EmployeeId;

    fn profile(
        id: &str,
        name: &str,
        department: &str,
        direction: &str,
        skills: &[&str],
    ) -> Profile {
        Profile {
            employee_id: id.into(),
            display_number: id.into(),
            name: name.into(),
            direction: direction.into(),
            status: "正式".into(),
            reports_to: "GH-0000".into(),
            department: Some(department.into()),
            acting: None,
            role_ids: Vec::new(),
            skills: skills.iter().map(|skill| (*skill).into()).collect(),
            tags: Vec::new(),
        }
    }

    fn task(assignee: &str) -> Task {
        Task::new(
            "示例",
            None,
            Some(EmployeeId::new(assignee).unwrap()),
            Vec::new(),
        )
        .unwrap()
    }

    #[test]
    fn ranks_skill_and_department_matches_and_tracks_load() {
        let profiles = vec![
            profile("GH-0002", "前端甲", "研发", "前端", &["rust", "ui"]),
            profile("GH-0003", "后端乙", "研发", "后端", &["rust", "api"]),
            profile("GH-0004", "设计丙", "设计", "设计", &["figma"]),
        ];
        let tasks = vec![task("GH-0002"), task("GH-0002")];
        let candidates = rank_candidates(
            &profiles,
            &tasks,
            &MatchRequest {
                text: "实现 Rust 后端 API",
                department: Some("研发"),
                preferred_department: Some("研发"),
                limit: 5,
            },
        );
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].employee_id, "GH-0003");
        assert_eq!(candidates[0].open_tasks, 0);
        assert!(candidates[0].score > candidates[1].score);
        assert!(
            candidates[0]
                .reasons
                .iter()
                .any(|reason| reason.contains("rust"))
        );
        assert_eq!(candidates[1].employee_id, "GH-0002");
        assert_eq!(candidates[1].open_tasks, 2);
    }

    #[test]
    fn prefers_less_loaded_when_scores_tie_and_respects_limit() {
        let profiles = vec![
            profile("GH-0002", "甲", "研发", "后端", &["rust"]),
            profile("GH-0003", "乙", "研发", "后端", &["rust"]),
        ];
        let tasks = vec![task("GH-0002")];
        let all = rank_candidates(
            &profiles,
            &tasks,
            &MatchRequest {
                text: "Rust",
                department: None,
                preferred_department: None,
                limit: 5,
            },
        );
        assert_eq!(all[0].employee_id, "GH-0003");
        let limited = rank_candidates(
            &profiles,
            &tasks,
            &MatchRequest {
                text: "Rust",
                department: None,
                preferred_department: None,
                limit: 1,
            },
        );
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].employee_id, "GH-0003");
    }
}
