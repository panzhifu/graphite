use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use toml::value::Date;

use super::{TEAM_FILE, check_dir, read_file};

const MAX_TEAM_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Roster,
    #[cfg(test)]
    Pilot,
}

#[derive(Deserialize)]
struct Tables {
    roles: Vec<Role>,
    employees: Vec<Person>,
    appointments: Vec<Appointment>,
}

#[derive(Deserialize)]
pub(crate) struct Role {
    id: String,
    pub department: String,
    pub title: String,
}

#[derive(Deserialize)]
pub(crate) struct Person {
    id: String,
    pub name: String,
    pub kind: Option<String>,
    pub status: Option<Status>,
    pub direction: Option<String>,
    pub reports_to: Option<String>,
    pub start_date: Option<Date>,
    pub skills: Vec<String>,
    #[serde(skip)]
    pub appointments: Vec<Appointment>,
    #[serde(skip)]
    pub reviews: usize,
}

impl Person {
    pub fn current(&self) -> impl Iterator<Item = &Appointment> {
        self.appointments
            .iter()
            .filter(|a| a.status != Status::Departed)
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Trial,
    Active,
    Departed,
}

impl Status {
    #[cfg(test)]
    pub fn code(self) -> &'static str {
        match self {
            Self::Trial => "trial",
            Self::Active => "active",
            Self::Departed => "departed",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Trial => "试用",
            Self::Active => "正式",
            Self::Departed => "离任",
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Appointment {
    employee_id: String,
    pub role: String,
    pub status: Status,
    pub reports_to: String,
    pub start_date: Date,
    pub end_date: Option<Date>,
    pub review: Option<String>,
    pub limits: Option<String>,
}

pub(crate) struct Team {
    pub roles: BTreeMap<String, Role>,
    pub people: BTreeMap<String, Person>,
    pub today: u64,
}

impl Team {
    pub fn read(home: &Path) -> Result<Self, String> {
        let today = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "请检查系统时间")?
            .as_secs()
            / 86400;
        Self::read_tables(home, today, Source::Roster)
    }

    #[cfg(test)]
    pub fn read_pilot(home: &Path, today: u64) -> Result<Self, String> {
        Self::read_tables(home, today, Source::Pilot)
    }

    fn read_tables(home: &Path, today: u64, source_kind: Source) -> Result<Self, String> {
        if !super::local_root(home) {
            return Err("请将 GRAPHITE_HOME 设为本地名册所在的 Home 根目录".into());
        }
        let path = home.join(TEAM_FILE);
        let bytes = check_dir(&home.join("organization"))
            .and_then(|()| read_file(&path, MAX_TEAM_BYTES))
            .map_err(|e| {
                format!(
                    "无法读取名册 {}，请检查 GRAPHITE_HOME 和文件权限，{e}",
                    path.display()
                )
            })?;
        let source = std::str::from_utf8(&bytes)
            .map_err(|_| format!("请将名册 {} 保存为 UTF-8", path.display()))?;
        let tables: Tables = toml::from_str(source).map_err(|e| {
            let line = e.span().map(|s| {
                source.as_bytes()[..s.start]
                    .iter()
                    .filter(|&&b| b == b'\n')
                    .count()
                    + 1
            });
            let position = line.map(|n| format!("第 {n} 行")).unwrap_or_default();
            format!(
                "名册 {} {position}解析失败，{}",
                path.display(),
                e.message()
            )
        })?;
        Self::index(tables, today, source_kind)
            .map_err(|e| format!("请检查名册 {}，{e}", path.display()))
    }

    fn index(mut tables: Tables, today: u64, source: Source) -> Result<Self, String> {
        let mut roles = BTreeMap::new();
        let mut positions = HashSet::new();
        for role in tables.roles {
            if !slug(&role.id)
                || roles.contains_key(&role.id)
                || !text(&role.department)
                || !text(&role.title)
                || !positions.insert((role.department.clone(), role.title.clone()))
            {
                return Err(format!("岗位无效或重复，{}", role.id));
            }
            roles.insert(role.id.clone(), role);
        }
        if roles.is_empty() && source == Source::Roster {
            return Err("岗位表为空".into());
        }
        let mut people = BTreeMap::new();
        for person in tables.employees {
            if !valid_id(&person.id) || people.contains_key(&person.id) || !text(&person.name) {
                return Err(format!("工号或姓名无效，或工号重复，{}", person.id));
            }
            let mut seen = HashSet::new();
            if !person.skills.iter().all(|s| slug(s) && seen.insert(s)) {
                return Err(format!("{} 的技能编号无效或重复", person.id));
            }
            people.insert(person.id.clone(), person);
        }

        // 试用库中岗位可多人共用，同一人的同岗任期仍不能重叠。
        tables.appointments.sort_by(|a, b| {
            a.role
                .cmp(&b.role)
                .then_with(|| {
                    if source != Source::Roster {
                        a.employee_id.cmp(&b.employee_id)
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then(a.start_date.cmp(&b.start_date))
        });
        for pair in tables.appointments.windows(2) {
            let (prev, next) = (&pair[0], &pair[1]);
            if prev.role == next.role
                && (source == Source::Roster || prev.employee_id == next.employee_id)
                && prev.end_date.is_none_or(|end| end >= next.start_date)
            {
                return Err(format!("岗位 {} 的任期重叠", prev.role));
            }
        }
        // 原画布保留统一汇报对象，试用库在首导时按在职工号解析多级关系。
        let mut roster_root = None;
        for a in tables.appointments {
            let person = people
                .get_mut(&a.employee_id)
                .ok_or_else(|| format!("任命引用了未知工号 {}", a.employee_id))?;
            if !roles.contains_key(&a.role)
                || !text(&a.reports_to)
                || (source == Source::Roster
                    && a.status != Status::Departed
                    && roster_root.get_or_insert_with(|| a.reports_to.clone()) != &a.reports_to)
            {
                return Err(format!("{} 的岗位或汇报对象无效", a.employee_id));
            }
            let valid_end = match a.end_date {
                Some(end) => {
                    a.status == Status::Departed && a.start_date <= end && started(end, today)
                }
                None => a.status != Status::Departed,
            };
            if !started(a.start_date, today) || !valid_end {
                return Err(format!("{} 的任期日期无效", a.employee_id));
            }
            person.appointments.push(a);
        }
        Ok(Self {
            roles,
            people,
            today,
        })
    }
}

pub(crate) fn valid_id(value: &str) -> bool {
    value.len() == 7 && value.starts_with("GH-") && value[3..].bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn text(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

pub(crate) fn slug(value: &str) -> bool {
    value.split('-').all(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

// TOML 已校验月份和闰日。比较自 1970-01-01 起的整日数，由调用方决定日期边界。
pub(crate) fn started(date: Date, today: u64) -> bool {
    if date.year == 0 {
        return false;
    }
    let year = u64::from(date.year);
    let y = year - 1;
    let before_year = 365 * y + y / 4 - y / 100 + y / 400;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let before_month =
        [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][usize::from(date.month - 1)];
    let ordinal =
        before_year + before_month + u64::from(leap && date.month > 2) + u64::from(date.day);
    ordinal <= 719163 + today
}
