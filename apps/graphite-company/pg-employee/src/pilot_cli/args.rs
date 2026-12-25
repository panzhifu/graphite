use super::staff::{Patch, employee_id, slug};

pub(super) const HELP: &str = r#"Graphite 员工试用库 v2
用法  pg-employee company [--json] <命令> [参数]
      --json 也可放在末尾。包含空格的文本请使用引号。

组织和员工
  org                                         查看组织、部门、岗位和汇报关系
  set-root <名称>                             设置组织顶层名称
  add-department <名称> [父部门数字ID]
  edit-department <ID> <名称> <父ID或->        - 表示直属顶层
  add-role <岗位ID> <名称> <部门ID>
  edit-role <岗位ID> <名称> <部门ID>
  add-trial <JSON>                            新增试用档案并分配工号，不启动 Agent
  edit-staff <工号> <JSON>                    仅修改指定字段
  保存前若档案已被其他人修改，将拒绝本次写入。请用 org 核对后再提交。
  JSON 可用 - 从标准输入读取 UTF-8 对象（最多 64 KiB）。新增只必填 name。
  PowerShell 示例  '{"name":"测试 成员","direction":"界面 设计"}' | pg-employee company add-trial -
  direction 可为 ""。acting 和 manager_id 可用 null 清空，无上级工号时向顶层汇报。
  role_ids、skills 是完整 ID 数组，用 [] 清空。岗位和技能 ID 使用小写字母、
  数字及分隔用的短横线。岗位、部门、方向、标签和代行职责分别维护。

查询与人事管理
  status                                      查看试用库路径与数量
  profiles [工号或姓名片段]                    列出在任档案
  profile <工号或姓名>                        精确查询一人
  candidates <标签> [标签 ...]                按标签名称取交集
  departments                                 查看部门
  set-department <工号> <部门>                设置正式归属，任职状态不变
  clear-department <工号>                     清空正式归属
  tags [工号]                                 查看公司词典或本人标签
  assign-tag <工号> <类型> <名称> <说明> [独立评审凭证]
  remove-tag <工号> <标签编号>                仅解除关联
  用途为 topic（主题）、identity（身份）、direction（方向）或 verified（已验证专长）。
  verified 必须提供独立评审凭证。标签不授予权限，也不改变任职状态。

共享标签词典和对象
  create-tag <名称> <说明>                    只新建，已有词条用 link-tag 关联
  edit-tag <ID> <名称> <说明>                 更新所有引用共用的词条
  delete-tag <ID> --confirm <同一ID>          仅可删除未绑定的词条
  register-target <project|document> <编号> <名称>
  targets [类型或all] [关键词]
  target-tags <类型> <编号>
  link-tag <ID> <类型> <编号> [用途] [个人凭证]
  unlink-tag <ID> <类型> <编号>
  tag-uses <ID>
  find-tagged <类型或all> <关键词> [关键词 ...]
  类型为 employee、project 或 document。员工来自在任档案，项目和文档须先登记。
  assign-tag 按名称复用同一说明的词条。变更用途前请先解除原关联。
  已绑定 verified 的词条不可改名或改说明，须先解除专长关联，修改后再评审。
  默认用途为 topic，项目和文档仅支持 topic 且不能带个人凭证。多关键词取交集。
  批量查询隐藏个人凭证，查看个人请用 profile 或 tags 加工号。

员工记忆
  remember <工号> <项目> <模块> <摘要> <凭证>  录入待核实记忆
  find-memories [查询] [--employee 工号] [--limit 数量]
  memory <记忆编号>                           按编号查看记录与完整凭证
  verify-memory <工号> <记忆编号>              人工核实后执行
  supersede-memory <工号> <旧编号> <新编号>    用新记忆替代旧经验，原记录仍可查询
  新旧两条必须都已核实、未被替代、未归档，且属于同一员工、项目和模块。
  recall <工号> <项目> <模块> [查询] [--limit 数量]
  context <工号> <项目> <模块> [查询]          方向、标签、技能 ID 和最多 3 条带编号摘要
  archive-project <项目>                      全公司按项目全名归档，恢复前无法新增记忆
  restore-project <项目>                      恢复归档记忆
  forget-memory <工号> <记忆编号> --confirm <同一记忆编号>
  purge-archived-project <项目> --confirm <同一项目名>
  最后两项永久删除，无法撤销。项目清理仅删除已归档项目的记忆，项目仍为归档状态。
  find-memories 可跨员工查询所有状态，查看凭证请指定 --employee 或使用 memory。
  recall 和 context 仅取本人同项目、同模块、已核实、未归档且未被替代的记忆。
  find-memories 和 recall 查询数量默认为 10，可设为 1 到 50。
  context 的方向最多 80 字，标签最多 8 个且名称取前 32 字内的摘录。
  技能最多 8 个，仅列不超过 64 字节的完整 ID。摘要每条最多 160 字。
  省略号 … 表示内容已截短。请用 memory 123 或 memory '#123' 核对完整摘要和凭证。

本地试用版没有身份鉴权，仅供授权的人事管理者使用。首次打开从 GRAPHITE_HOME
只读导入，变更仅写入配置目录下的 agent-company/pilot/v2 独立库，不迁移旧库。
可用 GRAPHITE_CONFIG_DIR 指定配置目录。

总览画布迁移
  migrate-nodes [--v2-db <路径>]               将 v2 试用库迁移到总览画布员工节点
  先在同目录用 VACUUM INTO 生成带时间戳备份，再按 employee_id 幂等合并；
  v2 缺失但名册/评审中存在的员工补建最小档案。v2 原库不会被修改。
  省略 --v2-db 时按当前 Home 与配置目录定位现有 v2 试用库。
帮助不会打开数据库。"#;

pub(super) enum Command<'a> {
    Org,
    SetRoot(&'a str),
    AddDepartment(&'a str, Option<i64>),
    EditDepartment(i64, &'a str, Option<i64>),
    AddRole(&'a str, &'a str, i64),
    EditRole(&'a str, &'a str, i64),
    AddTrial(Patch),
    EditStaff(&'a str, Patch),
    CreateTag(&'a str, &'a str),
    EditTag(i64, &'a str, &'a str),
    DeleteTag(i64),
    Register(&'a str, &'a str, &'a str),
    Targets(Option<&'a str>, &'a str),
    TargetTags(&'a str, &'a str),
    Link(i64, &'a str, &'a str, &'a str, Option<&'a str>),
    Unlink(i64, &'a str, &'a str),
    Uses(i64),
    Tagged(Option<&'a str>, Vec<String>),
    Status,
    Profiles(Option<&'a str>),
    Profile(&'a str),
    Candidates(Vec<String>),
    Departments,
    SetDepartment(&'a str, Option<&'a str>),
    Tags(Option<&'a str>),
    AssignTag {
        employee: &'a str,
        kind: &'a str,
        name: &'a str,
        description: &'a str,
        evidence: Option<&'a str>,
    },
    RemoveTag(&'a str, i64),
    Remember {
        employee: &'a str,
        project: &'a str,
        module: &'a str,
        summary: &'a str,
        evidence: &'a str,
    },
    Find(Option<&'a str>, &'a str, usize),
    Memory(i64),
    Verify(&'a str, i64),
    Supersede(&'a str, i64, i64),
    Recall(&'a str, &'a str, &'a str, &'a str, usize),
    Context(&'a str, &'a str, &'a str, &'a str),
    Archive(&'a str),
    Restore(&'a str),
    Forget(&'a str, i64),
    Purge(&'a str),
    MigrateNodes(Option<&'a str>),
}

const USAGE: &str = "命令或参数不正确，请运行 pg-employee company --help 查看用法";

fn number(text: &str) -> Result<i64, String> {
    if !text.bytes().all(|v| v.is_ascii_digit()) {
        return Err("编号应为正整数".into());
    }
    text.parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| "编号应为正整数".into())
}

fn optional<'a>(args: &[&'a str]) -> Result<Option<&'a str>, String> {
    match args {
        [] => Ok(None),
        [value] if !value.starts_with("--") => Ok(Some(value)),
        _ => Err(USAGE.into()),
    }
}

fn limit<'a>(args: &'a [&'a str]) -> Result<(&'a [&'a str], usize), String> {
    match args {
        [args @ .., "--limit", value] => {
            let limit = value
                .parse()
                .ok()
                .filter(|n| (1..=50).contains(n))
                .ok_or("查询数量应为 1 到 50 的整数")?;
            Ok((args, limit))
        }
        _ => Ok((args, 10)),
    }
}

fn confirm(args: &[&str], target: &str) -> Result<(), String> {
    match args {
        ["--confirm", repeat] if *repeat == target => Ok(()),
        _ => Err("永久删除无法撤销。请在末尾用 --confirm 再次输入相同的编号或项目名".into()),
    }
}

fn target_type(value: &str) -> Result<&str, String> {
    match value {
        "employee" | "project" | "document" => Ok(value),
        _ => Err("对象类型应为 employee、project 或 document".into()),
    }
}

fn scope(value: &str) -> Result<Option<&str>, String> {
    if value == "all" {
        Ok(None)
    } else {
        target_type(value).map(Some)
    }
}

fn target<'a>(ty: &'a str, id: &str) -> Result<&'a str, String> {
    if ty == "employee" {
        employee_id(id)?;
    } else {
        field(id, 256)?;
    }
    target_type(ty)
}

fn usage(ty: &str, kind: &str, evidence: Option<&str>) -> Result<(), String> {
    if let Some(value) = evidence {
        field(value, 2048)?;
    }
    if ty != "employee" && (kind != "topic" || evidence.is_some()) {
        return Err("项目和文档仅可关联 topic，不能提供个人凭证".into());
    }
    match kind {
        "verified" if evidence.is_none() => Err("已验证专长需要独立评审凭证".into()),
        "identity" | "direction" | "verified" | "topic" => Ok(()),
        _ => Err("标签用途应为 identity、direction、verified 或 topic".into()),
    }
}

fn field(text: &str, limit: usize) -> Result<&str, String> {
    if text.trim() != text || text.chars().any(char::is_control) || text.chars().count() > limit {
        Err(format!("请输入不超过 {limit} 字的单行文本，首尾不能有空格"))
    } else {
        Ok(text)
    }
}

fn org_text(text: &str) -> Result<&str, String> {
    field(text, 128)
}

fn query_text<'a>(args: &[&'a str], limit: usize) -> Result<&'a str, String> {
    field(optional(args)?.unwrap_or_default().trim(), limit)
}

fn lookup_id(id: &str) -> Result<&str, String> {
    employee_id(&id.to_ascii_uppercase())?;
    Ok(id)
}

fn tag_name(text: &str) -> Result<&str, String> {
    field(&text.split_whitespace().collect::<Vec<_>>().join(" "), 128)?;
    Ok(text)
}

fn terms(tags: &[&str]) -> Result<Vec<String>, String> {
    tags.iter()
        .map(|tag| tag_name(tag).map(str::to_owned))
        .collect()
}

impl<'a> Command<'a> {
    pub(super) fn parse(args: &'a [&'a str]) -> Result<Self, String> {
        use Command::*;
        if args.iter().any(|s| s.trim().is_empty()) {
            return Err("参数不能为空或只有空白".into());
        }
        if !matches!(
            args,
            [
                "find-memories"
                    | "recall"
                    | "forget-memory"
                    | "purge-archived-project"
                    | "delete-tag"
                    | "migrate-nodes",
                ..
            ]
        ) && args.iter().any(|s| s.starts_with("--"))
        {
            return Err(USAGE.into());
        }
        Ok(match args {
            ["org"] => Org,
            ["set-root", name] => SetRoot(org_text(name)?),
            ["add-department", name, parent @ ..] => {
                AddDepartment(org_text(name)?, optional(parent)?.map(number).transpose()?)
            }
            ["edit-department", id, name, parent] => {
                let id = number(id)?;
                let parent = if *parent == "-" {
                    None
                } else {
                    Some(number(parent)?)
                };
                if parent == Some(id) {
                    return Err("部门不能是自己的上级".into());
                }
                EditDepartment(id, org_text(name)?, parent)
            }
            ["add-role", id, name, dept] => AddRole(slug(id)?, org_text(name)?, number(dept)?),
            ["edit-role", id, name, dept] => EditRole(slug(id)?, org_text(name)?, number(dept)?),
            ["add-trial", json] => AddTrial(Patch::parse(json, None)?),
            ["edit-staff", id, json] => EditStaff(employee_id(id)?, Patch::parse(json, Some(id))?),
            ["create-tag", name, desc] => CreateTag(tag_name(name)?, field(desc, 1024)?),
            ["edit-tag", id, name, desc] => {
                EditTag(number(id)?, tag_name(name)?, field(desc, 1024)?)
            }
            ["delete-tag", id, rest @ ..] => {
                confirm(rest, id)?;
                DeleteTag(number(id)?)
            }
            ["register-target", ty @ ("project" | "document"), id, title] => {
                Register(ty, field(id, 256)?, field(title, 512)?)
            }
            ["targets"] => Targets(None, ""),
            ["targets", ty, query @ ..] => Targets(scope(ty)?, query_text(query, 512)?),
            ["target-tags", ty, id] => TargetTags(target(ty, id)?, id),
            ["link-tag", tag, ty, id, rest @ ..] => {
                let (kind, evidence) = match rest {
                    [] => ("topic", None),
                    [kind] => (*kind, None),
                    [kind, evidence] => (*kind, Some(*evidence)),
                    _ => return Err(USAGE.into()),
                };
                usage(ty, kind, evidence)?;
                Link(number(tag)?, target(ty, id)?, id, kind, evidence)
            }
            ["unlink-tag", tag, ty, id] => Unlink(number(tag)?, target(ty, id)?, id),
            ["tag-uses", id] => Uses(number(id)?),
            ["find-tagged", ty, tags @ ..] if !tags.is_empty() => Tagged(scope(ty)?, terms(tags)?),
            ["status"] => Status,
            ["profiles", filter @ ..] => Profiles(optional(filter)?),
            ["profile", query] => Profile(query),
            ["candidates", tags @ ..] if !tags.is_empty() => Candidates(terms(tags)?),
            ["departments"] => Departments,
            ["set-department", employee, department] => {
                SetDepartment(employee_id(employee)?, Some(org_text(department)?))
            }
            ["clear-department", employee] => SetDepartment(employee_id(employee)?, None),
            ["tags", employee @ ..] => Tags(optional(employee)?.map(lookup_id).transpose()?),
            ["assign-tag", employee, kind, name, description, rest @ ..] => {
                let evidence = optional(rest)?;
                usage("employee", kind, evidence)?;
                AssignTag {
                    employee: employee_id(employee)?,
                    kind,
                    name: tag_name(name)?,
                    description: field(description, 1024)?,
                    evidence,
                }
            }
            ["remove-tag", employee, id] => RemoveTag(employee_id(employee)?, number(id)?),
            ["remember", employee, project, module, summary, evidence] => Remember {
                employee: employee_id(employee)?,
                project: field(project, 128)?,
                module: field(module, 128)?,
                summary: field(summary, 512)?,
                evidence: field(evidence, 1024)?,
            },
            ["find-memories", rest @ ..] => {
                let (rest, limit) = limit(rest)?;
                let (args, employee) = match rest {
                    [query @ .., "--employee", id] if !id.starts_with("--") => (query, Some(*id)),
                    _ => (rest, None),
                };
                Find(
                    employee.map(employee_id).transpose()?,
                    query_text(args, 256)?,
                    limit,
                )
            }
            ["memory", id] => Memory(number(id.strip_prefix('#').unwrap_or(id))?),
            ["verify-memory", employee, id] => Verify(employee_id(employee)?, number(id)?),
            ["supersede-memory", employee, old, new] => {
                let (old, new) = (number(old)?, number(new)?);
                if old == new {
                    return Err("新旧记忆编号不能相同".into());
                }
                Supersede(employee_id(employee)?, old, new)
            }
            ["recall", employee, project, module, rest @ ..] => {
                if [employee, project, module]
                    .iter()
                    .any(|s| s.starts_with("--"))
                {
                    return Err(USAGE.into());
                }
                let (rest, limit) = limit(rest)?;
                Recall(
                    employee_id(employee)?,
                    field(project, 128)?,
                    field(module, 128)?,
                    query_text(rest, 256)?,
                    limit,
                )
            }
            ["context", employee, project, module, rest @ ..] => Context(
                lookup_id(employee)?,
                field(project, 128)?,
                field(module, 128)?,
                query_text(rest, 256)?,
            ),
            ["archive-project", project] => Archive(field(project, 128)?),
            ["restore-project", project] => Restore(field(project, 128)?),
            ["forget-memory", employee, id, rest @ ..] if !employee.starts_with("--") => {
                confirm(rest, id)?;
                Forget(employee_id(employee)?, number(id)?)
            }
            ["purge-archived-project", project, rest @ ..] if !project.starts_with("--") => {
                confirm(rest, project)?;
                Purge(field(project, 128)?)
            }
            ["migrate-nodes"] => MigrateNodes(None),
            ["migrate-nodes", "--v2-db", path] if !path.starts_with("--") => {
                field(path, 1024)?;
                MigrateNodes(Some(path))
            }
            _ => return Err(USAGE.into()),
        })
    }
}
