//! Unified slash-command parsing, catalog resolution, and menu suggestion.
//!
//! This crate is intentionally UI- and domain-free so every Graphite agent
//! input can reuse the same grammar and command menu behavior.

use std::fmt;

/// How resolving a slash command should affect the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlashCommandKind {
    /// Injects reference content into the model context (for example a skill).
    Prompt,
    /// Executes a host action immediately (for example a new session).
    Action,
}

/// Menu grouping for a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandGroup {
    Session,
    Skill,
    System,
}

/// Where a command came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandSource {
    Builtin,
    Skill { skill_id: String },
    Extension(String),
}

/// Metadata shown in the slash-command menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommandSpec {
    pub name: String,
    pub aliases: Vec<String>,
    pub title: String,
    pub description: String,
    pub group: CommandGroup,
    pub kind: SlashCommandKind,
    pub argument_hint: Option<String>,
    pub source: CommandSource,
}

impl SlashCommandSpec {
    pub fn new(
        name: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
        group: CommandGroup,
        kind: SlashCommandKind,
        source: CommandSource,
    ) -> Self {
        Self {
            name: name.into(),
            aliases: Vec::new(),
            title: title.into(),
            description: description.into(),
            group,
            kind,
            argument_hint: None,
            source,
        }
    }

    pub fn with_aliases(mut self, aliases: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_argument_hint(mut self, hint: impl Into<String>) -> Self {
        self.argument_hint = Some(hint.into());
        self
    }

    pub fn matches_name(&self, name: &str) -> bool {
        self.name == name || self.aliases.iter().any(|alias| alias == name)
    }
}

/// A provider of dynamic slash commands (skills, future plugins, ...).
pub trait SlashCommandProvider {
    fn commands(&self) -> Vec<SlashCommandSpec>;
}

impl SlashCommandProvider for Vec<SlashCommandSpec> {
    fn commands(&self) -> Vec<SlashCommandSpec> {
        self.clone()
    }
}

/// Parsed message input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashInput {
    PlainText,
    Command {
        name: String,
        arguments: String,
        raw: String,
    },
}

fn is_command_char(ch: char) -> bool {
    ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_')
}

/// Parse a message-leading slash command.
///
/// The command token must start at the first non-whitespace byte with `/`, use
/// only lowercase ASCII letters, digits, `-` or `_`, and end at whitespace.
/// Everything after the token (with leading whitespace trimmed) is arguments.
pub fn parse_slash_input(text: &str) -> SlashInput {
    let trimmed = text.trim_start();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return SlashInput::PlainText;
    };
    if rest.starts_with('/') {
        return SlashInput::PlainText;
    }
    let token_end = rest
        .char_indices()
        .find_map(|(index, ch)| ch.is_whitespace().then_some(index))
        .unwrap_or(rest.len());
    let token = &rest[..token_end];
    if token.is_empty() || !token.chars().all(is_command_char) {
        return SlashInput::PlainText;
    }
    let arguments = rest[token_end..].trim_start().to_owned();
    SlashInput::Command {
        name: token.to_owned(),
        arguments,
        raw: trimmed.to_owned(),
    }
}

/// Resolution of parsed input against a catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashResolution {
    PlainText,
    Unknown {
        name: String,
    },
    Resolved {
        spec: SlashCommandSpec,
        arguments: String,
    },
}

/// A resolved command entry with provider precedence applied.
#[derive(Debug, Clone, Default)]
pub struct SlashCatalog {
    entries: Vec<SlashCommandSpec>,
}

impl SlashCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a catalog from providers in priority order. Builtins should be
    /// registered before dynamic skill providers so their names win conflicts.
    pub fn from_providers(providers: &[&dyn SlashCommandProvider]) -> Self {
        let mut catalog = Self::new();
        for provider in providers {
            catalog.register(provider.commands());
        }
        catalog
    }

    pub fn from_specs(specs: impl IntoIterator<Item = SlashCommandSpec>) -> Self {
        let mut catalog = Self::new();
        catalog.register(specs);
        catalog
    }

    /// Register commands, skipping any name/alias that collides with an
    /// already-registered command (including earlier aliases).
    pub fn register(&mut self, specs: impl IntoIterator<Item = SlashCommandSpec>) {
        for mut spec in specs {
            if !is_usable_name(&spec.name) {
                continue;
            }
            if self
                .entries
                .iter()
                .any(|existing| existing.matches_name(&spec.name))
            {
                continue;
            }
            spec.aliases.retain(|alias| {
                is_usable_name(alias)
                    && alias != &spec.name
                    && !self
                        .entries
                        .iter()
                        .any(|existing| existing.matches_name(alias))
            });
            self.entries.push(spec);
        }
    }

    pub fn entries(&self) -> &[SlashCommandSpec] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn resolve(&self, input: SlashInput) -> SlashResolution {
        match input {
            SlashInput::PlainText => SlashResolution::PlainText,
            SlashInput::Command {
                name, arguments, ..
            } => match self.entries.iter().find(|spec| spec.matches_name(&name)) {
                Some(spec) => SlashResolution::Resolved {
                    spec: spec.clone(),
                    arguments,
                },
                None => SlashResolution::Unknown { name },
            },
        }
    }

    /// Filter and rank commands for the composer menu. Empty query preserves
    /// registration order. Otherwise prefix matches on name/alias rank first,
    /// then substring matches in name/title, then description matches.
    pub fn suggest(&self, query: &str) -> Vec<SlashCommandSpec> {
        let query = query.trim().to_ascii_lowercase();
        if query.is_empty() {
            return self.entries.clone();
        }
        let mut ranked: Vec<(u8, usize, &SlashCommandSpec)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, spec)| {
                let name = spec.name.to_ascii_lowercase();
                let title = spec.title.to_ascii_lowercase();
                let description = spec.description.to_ascii_lowercase();
                let aliases: Vec<String> = spec
                    .aliases
                    .iter()
                    .map(|alias| alias.to_ascii_lowercase())
                    .collect();
                let score = if name.starts_with(&query)
                    || aliases.iter().any(|alias| alias.starts_with(&query))
                {
                    0
                } else if name.contains(&query)
                    || aliases.iter().any(|alias| alias.contains(&query))
                    || title.contains(&query)
                {
                    1
                } else if description.contains(&query) {
                    2
                } else {
                    return None;
                };
                Some((score, index, spec))
            })
            .collect();
        ranked.sort_by_key(|(score, index, _)| (*score, *index));
        ranked
            .into_iter()
            .map(|(_, _, spec)| spec.clone())
            .collect()
    }
}

fn is_usable_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(is_command_char)
}

impl fmt::Display for SlashCommandSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "/{}", self.name)
    }
}

mod menu;
pub use menu::SlashMenuState;

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, title: &str, description: &str) -> SlashCommandSpec {
        SlashCommandSpec::new(
            name,
            title,
            description,
            CommandGroup::Skill,
            SlashCommandKind::Prompt,
            CommandSource::Builtin,
        )
    }

    #[test]
    fn parses_leading_command_with_arguments_and_multiline_body() {
        assert_eq!(
            parse_slash_input("  /rust-best-practices 检查这个 PR\n并补测试"),
            SlashInput::Command {
                name: "rust-best-practices".into(),
                arguments: "检查这个 PR\n并补测试".into(),
                raw: "/rust-best-practices 检查这个 PR\n并补测试".into(),
            }
        );
        assert_eq!(
            parse_slash_input("/new"),
            SlashInput::Command {
                name: "new".into(),
                arguments: String::new(),
                raw: "/new".into(),
            }
        );
    }

    #[test]
    fn non_leading_or_path_like_input_is_plain_text() {
        for text in [
            "hello /skill",
            "/usr/bin/env",
            "//comment",
            "/Skill",
            "/",
            "/ bad",
            "/skill name extra",
        ] {
            let parsed = parse_slash_input(text);
            if text == "/skill name extra" {
                assert_eq!(
                    parsed,
                    SlashInput::Command {
                        name: "skill".into(),
                        arguments: "name extra".into(),
                        raw: text.into(),
                    }
                );
            } else {
                assert_eq!(parsed, SlashInput::PlainText, "{text}");
            }
        }
    }

    #[test]
    fn catalog_resolves_alias_and_rejects_unknown_commands() {
        let catalog = SlashCatalog::from_specs(vec![
            spec("help", "帮助", "列出命令").with_aliases(["h", "hh"]),
            spec("rust-best-practices", "Rust 工程实践", "编写可测试 Rust"),
        ]);
        assert_eq!(
            catalog.resolve(parse_slash_input("/h")),
            SlashResolution::Resolved {
                spec: catalog.entries()[0].clone(),
                arguments: String::new(),
            }
        );
        assert_eq!(
            catalog.resolve(parse_slash_input("/rust-best-practices 检查")),
            SlashResolution::Resolved {
                spec: catalog.entries()[1].clone(),
                arguments: "检查".into(),
            }
        );
        assert_eq!(
            catalog.resolve(parse_slash_input("/missing")),
            SlashResolution::Unknown {
                name: "missing".into()
            }
        );
        assert_eq!(
            catalog.resolve(parse_slash_input("plain")),
            SlashResolution::PlainText
        );
    }

    #[test]
    fn providers_merge_with_builtin_priority_and_conflict_skips() {
        struct Skills(Vec<SlashCommandSpec>);
        impl SlashCommandProvider for Skills {
            fn commands(&self) -> Vec<SlashCommandSpec> {
                self.0.clone()
            }
        }
        let builtins = vec![spec("new", "新会话", "新建会话")];
        let skills = Skills(vec![
            spec("new", "冲突技能", "不应覆盖内置命令"),
            spec("rust-best-practices", "Rust 工程实践", "编写可测试 Rust").with_aliases(["new"]),
        ]);
        let catalog = SlashCatalog::from_providers(&[&builtins, &skills]);
        assert_eq!(catalog.entries().len(), 2);
        assert_eq!(catalog.entries()[0].name, "new");
        assert_eq!(catalog.entries()[1].name, "rust-best-practices");
        assert!(catalog.entries()[1].aliases.is_empty());
    }

    #[test]
    fn suggest_ranks_prefix_before_substring_and_description() {
        let catalog = SlashCatalog::from_specs(vec![
            spec("rust-best-practices", "Rust 工程实践", "编写可测试 Rust"),
            spec("review-rust", "代码审阅", "检查 Rust 代码"),
            spec("help", "帮助", "有关 rust 的命令"),
        ]);
        let suggested = catalog.suggest("rust");
        let names: Vec<&str> = suggested.iter().map(|spec| spec.name.as_str()).collect();
        assert_eq!(names, vec!["rust-best-practices", "review-rust", "help"]);
        assert_eq!(catalog.suggest("rust")[0].name, "rust-best-practices");
        assert_eq!(catalog.suggest("").len(), 3);
    }
}
