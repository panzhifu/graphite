use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::Path;

use rusqlite::{Connection, params};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

use super::{
    db_error, field,
    organization::{validate_root_name, validate_tree},
    staff, tags,
};
use crate::roster::{
    read_file, reviews,
    team::{Person, Status, Team, slug, started, text, valid_id},
};

pub(super) const SCHEMA: &str = include_str!("schema.sql");

pub(super) fn copy_home(db: &Connection, home: &Path) -> Result<(), String> {
    tags::init(db)?;
    // 与 Home 的 date.today() 一致，整次首导使用同一个本地日历日。
    let today: u32 = db
        .query_row(
            "SELECT unixepoch(date('now', 'localtime')) / 86400",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    let mut team = Team::read_pilot(home, today.into())?;
    let seed = Seed::load(home, &team)?;
    let hierarchy = Hierarchy::resolve(&team, &seed)?;
    db.execute(
        "INSERT INTO organization(root) VALUES (?)",
        [&hierarchy.root],
    )
    .map_err(db_error)?;
    for (id, label) in &seed.skill_labels {
        db.execute("INSERT INTO skills(id,label) VALUES (?,?)", (id, label))
            .map_err(db_error)?;
    }
    for (id, role) in &team.roles {
        db.execute(
            "INSERT INTO departments(name) VALUES (?) ON CONFLICT DO NOTHING",
            [&role.department],
        )
        .map_err(db_error)?;
        db.execute(
            "INSERT INTO roles(id, department_id, title) VALUES (?,(SELECT id FROM departments WHERE name=?),?)",
            (id, &role.department, &role.title),
        )
        .map_err(db_error)?;
    }
    for (id, person) in &team.people {
        insert_employee(db, &team, id, person, &seed, &hierarchy)?;
    }
    reviews::visit(
        &home.join("organization/reviews"),
        &mut team,
        |filename, review, raw| {
            let digest = task_digest(&review.task);
            if filename != format!("{}-{digest}.json", review.employee_id) {
                return Err(format!(
                    "评审文件 {filename} 与任务编号摘要不符，请核对任务原文和文件名"
                ));
            }
            db.execute(
                "INSERT INTO reviews(employee_id, role, start_date, task, source_file, original_json)
                 VALUES (?,?,?,?,?,?)",
                (&review.employee_id, &review.role, &review.start_date, &review.task, filename, raw),
            )
            .map_err(db_error)?;
            Ok(())
        },
        |path| {
            Err(format!(
                "评审无效或重复，未完成首导，请核对 {}",
                path.display()
            ))
        },
    )
}

fn task_digest(task: &str) -> String {
    // 先用 Rust 的小写映射补齐 Unicode 9 折叠表缺少的新字母，再做完整折叠。
    let folded: String = task
        .nfkc()
        .flat_map(char::to_lowercase)
        .case_fold()
        .collect();
    // Python str.split() 还将四个 ASCII 信息分隔符视为空白。
    let normalized = folded
        .split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    format!("{:x}", Sha256::digest(normalized))
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Seed {
    root: Option<String>,
    role_tags: HashMap<String, String>,
    acting: HashMap<String, String>,
    skill_labels: HashMap<String, String>,
}

impl Seed {
    fn load(home: &Path, team: &Team) -> Result<Self, String> {
        let bytes = match read_file(&home.join("organization/pilot-seed.toml"), 1024 * 1024) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("无法读取 pilot-seed.toml，{e}")),
        };
        let source = std::str::from_utf8(&bytes).map_err(|_| "pilot-seed.toml 必须为 UTF-8")?;
        let seed: Self = toml::from_str(source)
            .map_err(|e| format!("pilot-seed.toml 解析失败，{}", e.message()))?;
        if let Some(root) = &seed.root {
            validate_root_name(root)?;
        }
        for (id, label) in &seed.role_tags {
            if !team.roles.contains_key(id) {
                return Err(format!("pilot-seed.toml 引用了未知岗位 {id}"));
            }
            field(label, "方向标签", 128)?;
        }
        for (id, value) in &seed.acting {
            if !team.people.get(id).is_some_and(in_service) {
                return Err(format!("暂代职责引用了非在职工号 {id}"));
            }
            field(value, "暂代职责", 1024)?;
        }
        for (id, label) in &seed.skill_labels {
            if !slug(id) {
                return Err(format!("技能编号无效，{id}"));
            }
            field(label, "技能名称", 128)?;
        }
        Ok(seed)
    }
}

fn status(person: &Person) -> Option<Status> {
    if person.current().any(|a| a.status == Status::Active) {
        Some(Status::Active)
    } else if person.current().next().is_some() {
        Some(Status::Trial)
    } else if !person.appointments.is_empty() {
        Some(Status::Departed)
    } else {
        person.status
    }
}

fn in_service(person: &Person) -> bool {
    matches!(status(person), Some(Status::Trial | Status::Active))
}

struct Hierarchy {
    root: String,
    parents: HashMap<String, Option<String>>,
    repeated_titles: HashSet<String>,
}

impl Hierarchy {
    fn resolve(team: &Team, seed: &Seed) -> Result<Self, String> {
        let mut root = seed.root.clone();
        let mut parents = HashMap::new();
        let names: HashSet<_> = team.people.values().map(|p| p.name.as_str()).collect();
        for (id, person) in &team.people {
            if !in_service(person) {
                continue;
            }
            let mut targets = person
                .current()
                .map(|a| a.reports_to.as_str())
                .chain(person.reports_to.as_deref());
            let target = targets.next();
            if targets.any(|t| Some(t) != target) {
                return Err(format!("{id} 的多个汇报对象不一致"));
            }
            let manager = match target {
                None => None,
                Some(value) if valid_id(value) => Some(value.to_owned()),
                Some(value) => {
                    validate_root_name(value)?;
                    if seed.root.is_none() && names.contains(value) {
                        return Err(format!(
                            "{id} 的汇报对象无效或有歧义，员工上级请使用在职工号"
                        ));
                    }
                    if root.get_or_insert_with(|| value.to_owned()) != value {
                        return Err(format!("{id} 的汇报对象与组织顶层名称不一致"));
                    }
                    None
                }
            };
            parents.insert(id.clone(), manager);
        }
        validate_tree(&parents, "员工汇报")?;
        let mut titles = HashSet::new();
        let mut repeated_titles = HashSet::new();
        for role in team.roles.values() {
            if !titles.insert(&role.title) {
                repeated_titles.insert(role.title.clone());
            }
        }
        Ok(Self {
            root: root.unwrap_or_else(|| "公司".into()),
            parents,
            repeated_titles,
        })
    }
}

fn insert_employee(
    db: &Connection,
    team: &Team,
    id: &str,
    person: &Person,
    seed: &Seed,
    hierarchy: &Hierarchy,
) -> Result<(), String> {
    if person.kind.as_deref().is_some_and(|s| !text(s))
        || person
            .direction
            .as_deref()
            .is_some_and(|s| !s.is_empty() && !text(s))
        || person.reports_to.as_deref().is_some_and(|s| !text(s))
        || person.start_date.is_some_and(|d| !started(d, team.today))
    {
        return Err(format!("请核对 {id} 的人员信息"));
    }

    let start = person
        .current()
        .map(|a| a.start_date)
        .min()
        .or(person.start_date)
        .map(|d| d.to_string());
    let mut roles = Vec::new();
    let mut directions = Vec::new();
    let mut labels = Vec::new();
    for position in person.current() {
        roles.push(position.role.clone());
        let role = &team.roles[&position.role];
        let title = if hierarchy.repeated_titles.contains(&role.title) {
            format!("{}{}", role.department, role.title)
        } else {
            role.title.clone()
        };
        let label = seed
            .role_tags
            .get(&position.role)
            .or(person.direction.as_ref())
            .unwrap_or(&title);
        if !label.is_empty() && !labels.contains(label) {
            labels.push(label.clone());
        }
        directions.push(title);
    }
    let direction = person
        .direction
        .clone()
        .unwrap_or_else(|| directions.join("、"));
    if roles.is_empty() && !direction.is_empty() && in_service(person) {
        labels.push(direction.clone());
    }
    let manager = hierarchy.parents.get(id).and_then(Option::as_deref);
    db.execute(
        "INSERT INTO employees(id,name,kind,status,direction,acting,manager_id,start_date)
         VALUES (?,?,?,?,?,?,?,?)",
        params![
            id,
            person.name,
            person.kind,
            status(person).map(Status::code).unwrap_or("unassigned"),
            direction,
            seed.acting.get(id),
            manager,
            start
        ],
    )
    .map_err(db_error)?;
    staff::insert_links(db, id, &roles, &person.skills)?;
    for a in &person.appointments {
        if a.review.as_deref().is_some_and(|s| !text(s))
            || a.limits.as_deref().is_some_and(|s| !text(s))
        {
            return Err(format!("请核对 {id} 的任命评审或限制说明"));
        }
        db.execute(
            "INSERT INTO appointments(employee_id,role,reports_to,status,start_date,end_date,review,limits)
             VALUES (?,?,?,?,?,?,?,?)",
            params![id, a.role, a.reports_to, a.status.code(), a.start_date.to_string(),
                a.end_date.map(|d| d.to_string()), a.review, a.limits],
        ).map_err(db_error)?;
    }
    for label in labels {
        tags::link(db, id, "direction", &label, &format!("{label}方向"), None)?;
    }
    Ok(())
}
