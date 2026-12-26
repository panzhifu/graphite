mod import;
mod report;
#[cfg(test)]
mod tests;

use pg_employee::directory::EmployeeDirectory;
use std::path::Path;

const USAGE: &str =
    "employee_v2 --home <原 Home> --v2-db <离线副本> --target <全新配置目录> [--json]";

fn run(args: &[&str]) -> Result<String, String> {
    let (args, json) = match args {
        [args @ .., "--json"] => (args, true),
        _ => (args, false),
    };
    let ["--home", home, "--v2-db", source, "--target", target] = args else {
        return Err(USAGE.into());
    };
    let [home, source, target] = [home, source, target].map(Path::new);
    for path in [home, source, target] {
        if !path.is_absolute() {
            return Err(format!("请指定本地绝对路径。{USAGE}"));
        }
        #[cfg(windows)]
        if !matches!(path.components().next(),Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(),std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        {
            return Err("不支持网络路径".into());
        }
    }
    if !home.is_dir() || !home.join("organization/team.toml").is_file() {
        return Err("请指定原 Home 的名册目录".into());
    }
    if !source.is_file() {
        return Err(format!("找不到 v2 试用库 {}", source.display()));
    }
    std::fs::create_dir(target).map_err(|e| format!("目标须为不存在的独立目录，{e}"))?;
    let pending = tempfile::tempdir_in(target).map_err(|e| format!("无法准备独立目录，{e}"))?;
    let directory = EmployeeDirectory::open_at(pending.path()).map_err(|e| e.to_string())?;
    let result = import::migrate(&directory, source, home).map_err(|e| e.to_string())?;
    if !result.avatar_errors.is_empty() || result.skipped != 0 || !result.migrated {
        return Err(format!(
            "未完成核对，请勿切换。{}",
            serde_json::to_string(&result).map_err(|e| e.to_string())?
        ));
    }
    let output = report::format(&result, json)?;
    std::fs::rename(
        pending.path().join("agent-company"),
        target.join("agent-company"),
    )
    .map_err(|e| format!("无法交付已核对的总览，{e}"))?;
    Ok(output)
}

fn main() -> Result<(), String> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    println!("{}", run(&args)?);
    Ok(())
}
