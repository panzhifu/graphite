//! Pure slash-command menu state shared by GPUI and future app inputs.

use super::{SlashCatalog, SlashCommandSpec};

/// State for the composer's slash-command candidate menu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlashMenuState {
    query: Option<String>,
    items: Vec<SlashCommandSpec>,
    selected: usize,
}

impl SlashMenuState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Recompute visibility and candidates from composer text.
    ///
    /// The menu is active only while the first non-whitespace token starts with
    /// `/` and has not reached the argument separator yet.
    pub fn update_from_input(&mut self, text: &str, catalog: &SlashCatalog) {
        let trimmed = text.trim_start();
        let Some(rest) = trimmed.strip_prefix('/') else {
            self.close();
            return;
        };
        if rest.starts_with('/') {
            self.close();
            return;
        }
        let token_end = rest
            .char_indices()
            .find_map(|(index, ch)| ch.is_whitespace().then_some(index))
            .unwrap_or(rest.len());
        let token = &rest[..token_end];
        if !token
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_'))
            || rest[token_end..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        {
            self.close();
            return;
        }
        let query = token.to_owned();
        let items = catalog.suggest(&query);
        let selected = self.selected.min(items.len().saturating_sub(1));
        self.query = Some(query);
        self.items = items;
        self.selected = selected;
    }

    pub fn close(&mut self) {
        self.query = None;
        self.items.clear();
        self.selected = 0;
    }

    pub fn is_open(&self) -> bool {
        self.query.is_some()
    }

    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }

    pub fn items(&self) -> &[SlashCommandSpec] {
        &self.items
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn selected_item(&self) -> Option<&SlashCommandSpec> {
        self.items.get(self.selected)
    }

    pub fn select(&mut self, index: usize) {
        if index < self.items.len() {
            self.selected = index;
        }
    }

    pub fn move_up(&mut self) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = if self.selected == 0 {
            self.items.len() - 1
        } else {
            self.selected - 1
        };
    }

    pub fn move_down(&mut self) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected + 1) % self.items.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandGroup, CommandSource, SlashCommandKind, SlashCommandSpec};

    fn catalog() -> SlashCatalog {
        SlashCatalog::from_specs(vec![
            SlashCommandSpec::new(
                "rust-best-practices",
                "Rust 工程实践",
                "编写可测试 Rust",
                CommandGroup::Skill,
                SlashCommandKind::Prompt,
                CommandSource::Builtin,
            ),
            SlashCommandSpec::new(
                "review",
                "代码审阅",
                "审阅代码",
                CommandGroup::Skill,
                SlashCommandKind::Prompt,
                CommandSource::Builtin,
            ),
        ])
    }

    #[test]
    fn menu_opens_while_typing_command_and_closes_on_space() {
        let catalog = catalog();
        let mut menu = SlashMenuState::new();
        menu.update_from_input("/", &catalog);
        assert!(menu.is_open());
        assert_eq!(menu.query(), Some(""));
        assert_eq!(menu.items().len(), 2);

        menu.update_from_input("/ru", &catalog);
        assert_eq!(menu.items().len(), 1);
        assert_eq!(menu.selected_item().unwrap().name, "rust-best-practices");

        menu.update_from_input("/ru 检查", &catalog);
        assert!(!menu.is_open());
        assert!(menu.items().is_empty());
    }

    #[test]
    fn menu_close_for_plain_text_or_paths() {
        let catalog = catalog();
        let mut menu = SlashMenuState::new();
        menu.update_from_input("/ru", &catalog);
        menu.update_from_input("/usr/bin", &catalog);
        assert!(!menu.is_open());
        menu.update_from_input("hello /ru", &catalog);
        assert!(!menu.is_open());
        menu.update_from_input("//comment", &catalog);
        assert!(!menu.is_open());
    }

    #[test]
    fn menu_navigation_wraps_and_clamps_after_filtering() {
        let catalog = catalog();
        let mut menu = SlashMenuState::new();
        menu.update_from_input("/", &catalog);
        assert_eq!(menu.selected(), 0);
        menu.move_up();
        assert_eq!(menu.selected(), 1);
        menu.move_down();
        assert_eq!(menu.selected(), 0);
        menu.select(1);
        assert_eq!(menu.selected_item().unwrap().name, "review");
        menu.update_from_input("/r", &catalog);
        assert_eq!(menu.selected(), 1);
        menu.update_from_input("/ru", &catalog);
        assert_eq!(menu.selected(), 0);
        assert_eq!(menu.selected_item().unwrap().name, "rust-best-practices");
    }
}
