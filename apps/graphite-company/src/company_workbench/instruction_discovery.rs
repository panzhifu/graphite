//! Discovery of AGENTS.md/rules files and skill catalogs with source priority,
//! folder trust, gitignore filtering and plugin-qualified names.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use graphite_company_model::parse_skill_md;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum InstructionSource {
    Home,
    Project,
    Configured,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionFile {
    pub file_name: String,
    pub file_path: String,
    pub content: String,
    pub source: InstructionSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SkillScope {
    Project = 0,
    User = 1,
    Configured = 2,
    Server = 3,
    Bundled = 4,
    Plugin = 5,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSkill {
    pub skill_id: String,
    pub qualified_name: String,
    pub title: String,
    pub description: String,
    pub path: String,
    pub source: SkillScope,
    pub plugin_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DiscoveryConfig {
    pub extra_rule_dirs: Vec<PathBuf>,
    pub extra_skill_dirs: Vec<PathBuf>,
    pub ignore_skills: Vec<String>,
    pub disabled_skills: Vec<String>,
    pub bundled_skill_dirs: Vec<PathBuf>,
}

pub fn discover_instructions(
    project_root: Option<&Path>,
    home: Option<&Path>,
    config: &DiscoveryConfig,
    project_trusted: bool,
) -> Vec<InstructionFile> {
    let mut found = Vec::new();
    if let Some(home) = home {
        collect_home_instructions(home, &mut found);
    }
    if project_trusted && let Some(root) = project_root {
        collect_project_instructions(root, &mut found);
    }
    for directory in &config.extra_rule_dirs {
        collect_rule_dir(directory, InstructionSource::Configured, &mut found);
    }
    deduplicate_instructions(&mut found);
    found
}

fn collect_home_instructions(home: &Path, out: &mut Vec<InstructionFile>) {
    let rules = home.join("rules");
    collect_rule_dir(&rules, InstructionSource::Home, out);
}

fn collect_project_instructions(root: &Path, out: &mut Vec<InstructionFile>) {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut chain = Vec::new();
    let mut current = Some(canonical_root.as_path());
    while let Some(directory) = current {
        chain.push(directory.to_path_buf());
        if directory.join(".git").exists() {
            break;
        }
        current = directory.parent();
    }
    chain.reverse();
    let ignore_root = chain
        .iter()
        .find(|directory| directory.join(".git").exists())
        .cloned()
        .unwrap_or_else(|| canonical_root.clone());
    let gitignore = build_gitignore(&ignore_root);
    for directory in chain {
        for filename in ["AGENTS.md", "CLAUDE.md"] {
            let path = directory.join(filename);
            if path.is_file()
                && !is_ignored(&path, gitignore.as_ref(), &ignore_root)
                && let Ok(content) = fs::read_to_string(&path)
            {
                out.push(InstructionFile {
                    file_name: filename.to_owned(),
                    file_path: path.to_string_lossy().into_owned(),
                    content,
                    source: InstructionSource::Project,
                });
            }
        }
        for rules_dir in [".graphite/rules", ".claude/rules", ".cursor/rules"] {
            collect_rule_dir_with_ignore(
                &directory.join(rules_dir),
                InstructionSource::Project,
                gitignore.as_ref(),
                &ignore_root,
                out,
            );
        }
    }
}

fn collect_rule_dir(directory: &Path, source: InstructionSource, out: &mut Vec<InstructionFile>) {
    collect_rule_dir_with_ignore(directory, source, None, Path::new(""), out);
}

fn collect_rule_dir_with_ignore(
    directory: &Path,
    source: InstructionSource,
    gitignore: Option<&Gitignore>,
    root: &Path,
    out: &mut Vec<InstructionFile>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
        })
        .collect();
    files.sort();
    for path in files {
        if !root.as_os_str().is_empty() && is_ignored(&path, gitignore, root) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        out.push(InstructionFile {
            file_name: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("rule.md")
                .to_owned(),
            file_path: path.to_string_lossy().into_owned(),
            content,
            source,
        });
    }
}

fn build_gitignore(root: &Path) -> Option<Gitignore> {
    let mut builder = GitignoreBuilder::new(root);
    let path = root.join(".gitignore");
    if path.exists() {
        let _ = builder.add(&path);
    }
    builder.build().ok()
}

fn is_ignored(path: &Path, gitignore: Option<&Gitignore>, root: &Path) -> bool {
    let Some(gi) = gitignore else {
        return false;
    };
    gi.matched(path, path.is_dir()).is_ignore()
        || path
            .strip_prefix(root)
            .ok()
            .is_some_and(|relative| gi.matched(relative, false).is_ignore())
}

fn deduplicate_instructions(found: &mut Vec<InstructionFile>) {
    let mut seen = HashSet::new();
    found.retain(|file| seen.insert(file.file_path.clone()));
}

pub fn discover_skills(
    project_root: Option<&Path>,
    home: Option<&Path>,
    config: &DiscoveryConfig,
    project_trusted: bool,
) -> Vec<DiscoveredSkill> {
    let mut discovered = Vec::new();
    let mut origin_rank: HashMap<String, (SkillScope, u8)> = HashMap::new();
    let mut add =
        |mut skill: DiscoveredSkill, priority: u8, discovered: &mut Vec<DiscoveredSkill>| {
            if config.ignore_skills.contains(&skill.skill_id)
                || config.disabled_skills.contains(&skill.skill_id)
            {
                return;
            }
            let key = skill.skill_id.clone();
            let rank = (skill.source, priority);
            if let Some(existing_rank) = origin_rank.get(&key)
                && *existing_rank <= rank
            {
                return;
            }
            origin_rank.insert(key, rank);
            discovered.retain(|existing| existing.skill_id != skill.skill_id);
            skill.qualified_name = skill.skill_id.clone();
            discovered.push(skill);
        };
    if project_trusted && let Some(root) = project_root {
        for relative in [".graphite/skills", ".claude/skills", ".agents/skills"] {
            scan_skill_root(
                &root.join(relative),
                SkillScope::Project,
                &mut discovered,
                &mut add,
            );
        }
    }
    if let Some(home) = home {
        scan_skill_root(
            &home.join("skills"),
            SkillScope::User,
            &mut discovered,
            &mut add,
        );
    }
    for directory in &config.extra_skill_dirs {
        scan_skill_root(directory, SkillScope::Configured, &mut discovered, &mut add);
    }
    for directory in &config.bundled_skill_dirs {
        scan_skill_root(directory, SkillScope::Bundled, &mut discovered, &mut add);
    }
    let native_names: HashSet<String> = discovered
        .iter()
        .map(|skill| skill.skill_id.clone())
        .collect();
    for (plugin_id, skills_root) in plugin_skill_roots(project_root, home, config) {
        let mut plugin_found = Vec::new();
        scan_skill_root(
            &skills_root,
            SkillScope::Plugin,
            &mut plugin_found,
            &mut |skill, _priority, out| out.push(skill),
        );
        let mut seen = HashSet::new();
        for mut skill in plugin_found {
            if !seen.insert(skill.skill_id.clone()) {
                continue;
            }
            if native_names.contains(&skill.skill_id) {
                skill.qualified_name = format!("{plugin_id}:{}", skill.skill_id);
            } else {
                skill.qualified_name = skill.skill_id.clone();
            }
            skill.plugin_id = Some(plugin_id.clone());
            if !config.ignore_skills.contains(&skill.skill_id)
                && !config.disabled_skills.contains(&skill.skill_id)
            {
                discovered.push(skill);
            }
        }
    }
    discovered.sort_by(|left, right| {
        left.source
            .cmp(&right.source)
            .then_with(|| left.qualified_name.cmp(&right.qualified_name))
    });
    discovered
}

fn plugin_skill_roots(
    project_root: Option<&Path>,
    home: Option<&Path>,
    _config: &DiscoveryConfig,
) -> Vec<(String, PathBuf)> {
    let mut roots = Vec::new();
    for base in [
        project_root.map(Path::to_path_buf),
        home.map(Path::to_path_buf),
    ]
    .into_iter()
    .flatten()
    {
        let plugins = base.join("plugins");
        let Ok(entries) = fs::read_dir(&plugins) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let plugin_id = entry.file_name().to_string_lossy().into_owned();
            let skills = path.join("skills");
            if skills.is_dir() {
                roots.push((plugin_id, skills));
            }
        }
    }
    roots
}

fn scan_skill_root<F>(
    root: &Path,
    scope: SkillScope,
    discovered: &mut Vec<DiscoveredSkill>,
    add: &mut F,
) where
    F: FnMut(DiscoveredSkill, u8, &mut Vec<DiscoveredSkill>),
{
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut directories: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    directories.sort();
    for directory in directories {
        let skill_path = directory.join("SKILL.md");
        let Ok(content) = fs::read_to_string(&skill_path) else {
            continue;
        };
        let Ok(manifest) = parse_skill_md(&content) else {
            continue;
        };
        add(
            DiscoveredSkill {
                skill_id: manifest.name.clone(),
                qualified_name: manifest.name.clone(),
                title: manifest.title,
                description: manifest.description,
                path: skill_path.to_string_lossy().into_owned(),
                source: scope,
                plugin_id: None,
            },
            0,
            discovered,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn skill(id: &str, title: &str) -> String {
        format!("---\nname: {id}\ntitle: {title}\ndescription: desc\n---\n# {title}\n")
    }

    #[test]
    fn instructions_respect_source_trust_and_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let project = dir.path().join("project");
        fs::create_dir_all(project.join(".git")).unwrap();
        write(&home.join("rules/home.md"), "home rule");
        write(&project.join("AGENTS.md"), "root rule");
        write(&project.join("src/AGENTS.md"), "nested rule");
        write(&project.join(".graphite/rules/style.md"), "style rule");
        write(&project.join(".graphite/rules/ignored.md"), "ignored rule");
        write(&project.join(".gitignore"), ".graphite/rules/ignored.md\n");
        let config = DiscoveryConfig {
            extra_rule_dirs: vec![dir.path().join("extra")],
            ..DiscoveryConfig::default()
        };
        write(&dir.path().join("extra/team.md"), "team rule");

        let trusted = discover_instructions(Some(&project.join("src")), Some(&home), &config, true);
        let names: Vec<&str> = trusted.iter().map(|file| file.file_name.as_str()).collect();
        assert!(names.contains(&"home.md"));
        assert!(names.contains(&"AGENTS.md"));
        assert!(names.contains(&"style.md"));
        assert!(names.contains(&"team.md"));
        assert_eq!(
            trusted
                .iter()
                .filter(|f| f.content == "nested rule")
                .count(),
            1
        );
        assert!(!trusted.iter().any(|f| f.content == "ignored rule"));
        let untrusted = discover_instructions(Some(&project), Some(&home), &config, false);
        assert!(!untrusted.iter().any(|f| f.file_name == "AGENTS.md"));
        assert!(untrusted.iter().any(|f| f.file_name == "home.md"));
        assert!(untrusted.iter().any(|f| f.file_name == "team.md"));
    }

    #[test]
    fn skills_merge_by_priority_and_plugin_names_are_namespaced() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let project = dir.path().join("project");
        write(
            &project.join(".graphite/skills/rust/SKILL.md"),
            &skill("rust", "Project Rust"),
        );
        write(&project.join(".graphite/skills/rust/.keep"), "");
        write(
            &home.join("skills/rust/SKILL.md"),
            &skill("rust", "Home Rust"),
        );
        write(
            &home.join("skills/review/SKILL.md"),
            &skill("review", "Review"),
        );
        write(
            &project.join("plugins/demo/skills/rust/SKILL.md"),
            &skill("rust", "Plugin Rust"),
        );
        let config = DiscoveryConfig {
            disabled_skills: vec!["review".into()],
            ..DiscoveryConfig::default()
        };
        let skills = discover_skills(Some(&project), Some(&home), &config, true);
        assert!(
            skills
                .iter()
                .any(|s| s.qualified_name == "rust" && s.title == "Project Rust")
        );
        assert!(skills.iter().any(|s| s.qualified_name == "demo:rust"));
        assert!(!skills.iter().any(|s| s.qualified_name == "review"));
    }
}
