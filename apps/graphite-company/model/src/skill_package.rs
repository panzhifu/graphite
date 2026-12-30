//! Parser for a standard Agent Skill `SKILL.md` package file.

use crate::valid_skill_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPackageManifest {
    pub name: String,
    pub title: String,
    pub description: String,
    pub version: String,
    pub body: String,
}

/// Parse YAML frontmatter and Markdown body of a `SKILL.md` file.
///
/// The frontmatter subset intentionally covers `name`, `description`,
/// optional `title` and `version`, including quoted and block (`|`/`>`)
/// scalars. Unknown frontmatter fields are ignored for forward compatibility.
pub fn parse_skill_md(text: &str) -> Result<SkillPackageManifest, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Err("SKILL.md 为空".into());
    };
    if first.trim_end() != "---" {
        return Err("SKILL.md 缺少 YAML frontmatter（首行须为 ---）".into());
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, String, String)> = None;
    let mut closed = false;
    let mut rest = Vec::new();
    for line in lines.by_ref() {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        let trimmed_end = line.trim_end();
        if let Some((key, style, value)) = current.as_mut() {
            if line.starts_with(' ') || line.starts_with('\t') {
                let piece = trimmed_end.trim();
                if !value.is_empty() {
                    if style == ">" {
                        value.push(' ');
                    } else {
                        value.push('\n');
                    }
                }
                value.push_str(piece);
                continue;
            }
            fields.push((key.clone(), value.trim().to_owned()));
            current = None;
        }
        let Some((key, raw)) = trimmed_end.split_once(':') else {
            continue;
        };
        let key = key.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        let raw = raw.trim();
        if raw == ">" || raw == "|" {
            current = Some((key, raw.to_owned(), String::new()));
        } else {
            fields.push((key, unquote(raw)));
        }
    }
    if !closed {
        return Err("SKILL.md frontmatter 缺少结束分隔线 ---".into());
    }
    if let Some((key, _, value)) = current {
        fields.push((key, value.trim().to_owned()));
    }
    rest.extend(lines);
    let mut name = None;
    let mut description = None;
    let mut title = None;
    let mut version = String::new();
    for (key, value) in fields {
        let value = value.trim().to_owned();
        match key.as_str() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            "title" => {
                if !value.is_empty() {
                    title = Some(value);
                }
            }
            "version" => version = value,
            _ => {}
        }
    }
    let name = name
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "SKILL.md frontmatter 缺少 name".to_owned())?;
    if !valid_skill_id(&name) {
        return Err(format!("SKILL.md name 不符合技能编号规范：{name}"));
    }
    let description = description
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "SKILL.md frontmatter 缺少 description".to_owned())?;
    if description.chars().count() > 1024 {
        return Err("SKILL.md description 超过 1024 字符".into());
    }
    let body = rest.join("\n").trim().to_owned();
    const GENERIC_HEADINGS: [&str; 8] = [
        "when to use this skill",
        "when to use",
        "instructions",
        "overview",
        "introduction",
        "usage",
        "about",
        "getting started",
    ];
    let derived_title = body
        .lines()
        .find_map(|line| line.strip_prefix("# ").map(str::trim))
        .filter(|line| {
            !line.is_empty()
                && !GENERIC_HEADINGS
                    .iter()
                    .any(|generic| line.eq_ignore_ascii_case(generic))
        })
        .map(str::to_owned)
        .unwrap_or_else(|| name.clone());
    Ok(SkillPackageManifest {
        name,
        title: title.unwrap_or(derived_title),
        description,
        version,
        body,
    })
}

fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    if raw.len() >= 2 {
        let bytes = raw.as_bytes();
        if (bytes[0] == b'"' && bytes[raw.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[raw.len() - 1] == b'\'')
        {
            return raw[1..raw.len() - 1].to_owned();
        }
    }
    raw.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_and_prefers_heading_title() {
        let manifest = parse_skill_md(
            "---\nname: rust-best-practices\ndescription: \"写可靠的 Rust 代码\"\nversion: 1.2.0\n---\n\n# Rust 工程实践\n\n正文内容。\n",
        )
        .unwrap();
        assert_eq!(manifest.name, "rust-best-practices");
        assert_eq!(manifest.description, "写可靠的 Rust 代码");
        assert_eq!(manifest.version, "1.2.0");
        assert_eq!(manifest.title, "Rust 工程实践");
        assert!(manifest.body.starts_with("# Rust 工程实践"));
    }

    #[test]
    fn prefers_explicit_title_and_falls_back_for_generic_headings() {
        let titled = parse_skill_md(
            "---\nname: demo\ndescription: 说明\ntitle: 明确标题\n---\n\n# 正文标题\n",
        )
        .unwrap();
        assert_eq!(titled.title, "明确标题");

        let generic = parse_skill_md(
            "---\nname: internal-comms\ndescription: 说明\n---\n\n# When to use this skill\n\n正文\n",
        )
        .unwrap();
        assert_eq!(generic.title, "internal-comms");
    }

    #[test]
    fn parses_block_scalar_and_rejects_missing_fields() {
        let manifest = parse_skill_md(
            "---\nname: demo-skill\ndescription: >\n  first line\n  second line\n---\n说明\n",
        )
        .unwrap();
        assert_eq!(manifest.description, "first line second line");
        assert!(parse_skill_md("# no frontmatter").is_err());
        assert!(parse_skill_md("---\nname: Bad\ndescription: x\n---\nbody").is_err());
        assert!(parse_skill_md("---\nname: ok\n---\nbody").is_err());
    }
}
