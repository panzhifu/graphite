//! Composer slash-command menu state, rendering, and send-time resolution.

use super::super::EmployeeView;
use crate::company_workbench::slash_commands::{
    SkillPromptCommand, company_slash_catalog, resolve_skill_command,
};
use gpui_kit::{
    AnyElement, Context, Focusable as _, FontWeight, IntoElement, ParentElement, Styled, Window,
    component::{ActiveTheme, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_slash::{SlashCommandKind, SlashResolution, parse_slash_input};

impl EmployeeView {
    pub(super) fn reload_slash_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(target_id) = self.chat.target.as_ref().map(|target| target.id.clone()) else {
            return;
        };
        let root = pg_config::FileConfigStore::default_directory();
        match company_slash_catalog(&root, &target_id) {
            Ok(catalog) => self.chat.slash_catalog = catalog,
            Err(error) => {
                log::warn!(target: "company.slash", "failed to build slash catalog: {error}");
                self.chat.slash_catalog = pg_slash::SlashCatalog::new();
            }
        }
        if let Some(input) = self.chat.input.clone() {
            let text = input.read(cx).value().to_string();
            self.chat
                .slash_menu
                .update_from_input(&text, &self.chat.slash_catalog);
        }
        cx.notify();
    }

    pub(super) fn update_slash_menu_from_input(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.chat.input.clone() else {
            return;
        };
        let text = input.read(cx).value().to_string();
        self.chat
            .slash_menu
            .update_from_input(&text, &self.chat.slash_catalog);
    }

    pub(super) fn slash_menu_move(&mut self, up: bool, cx: &mut Context<Self>) -> bool {
        if !self.chat.slash_menu.is_open() {
            return false;
        }
        if up {
            self.chat.slash_menu.move_up();
        } else {
            self.chat.slash_menu.move_down();
        }
        cx.notify();
        true
    }

    /// Enter/Tab while the menu is open accepts the highlighted command.
    /// Returns false when the caller should continue with normal sending.
    pub(super) fn confirm_slash_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.chat.slash_menu.is_open() {
            return false;
        }
        if let Some(spec) = self.chat.slash_menu.selected_item().cloned() {
            self.fill_slash_command(&spec.name, window, cx);
            true
        } else {
            self.chat.slash_menu.close();
            cx.notify();
            false
        }
    }

    pub(super) fn accept_slash_menu_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.slash_menu.is_open() {
            let _ = self.confirm_slash_menu(window, cx);
            return;
        }
        if let Some(input) = self.chat.input.clone() {
            input.update(cx, |input, cx| input.insert("\t", window, cx));
        }
    }

    pub(super) fn close_slash_menu(&mut self, cx: &mut Context<Self>) {
        if self.chat.slash_menu.is_open() {
            self.chat.slash_menu.close();
            cx.notify();
        }
    }

    fn fill_slash_command(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.chat.input.clone() {
            input.update(cx, |input, cx| {
                input.set_value(format!("/{name} "), window, cx);
            });
            input.focus_handle(cx).focus(window, cx);
        }
        self.chat.slash_menu.close();
        self.chat.history.reset_browse();
        cx.notify();
    }

    pub(super) fn click_slash_command(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fill_slash_command(name, window, cx);
    }

    /// Resolve send-time slash input. Unknown slash tokens become plain text.
    pub(super) fn resolve_slash_send(
        &self,
        target_id: &str,
        text: &str,
    ) -> Result<Option<SkillPromptCommand>, String> {
        let root = pg_config::FileConfigStore::default_directory();
        let catalog = company_slash_catalog(&root, target_id)?;
        match catalog.resolve(parse_slash_input(text)) {
            SlashResolution::PlainText | SlashResolution::Unknown { .. } => Ok(None),
            SlashResolution::Resolved { spec, .. } => match spec.kind {
                SlashCommandKind::Prompt => {
                    resolve_skill_command(&root, target_id, &spec).map(Some)
                }
                SlashCommandKind::Action => Err(format!("/{} 暂未实现", spec.name)),
            },
        }
    }

    pub(super) fn slash_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.chat.slash_menu.is_open() {
            return None;
        }
        let theme = cx.theme();
        let items = self.chat.slash_menu.items().to_vec();
        let selected = self.chat.slash_menu.selected();
        let mut menu = v_flex()
            .id("employee-slash-menu")
            .w_full()
            .max_h(px(240.))
            .overflow_y_scroll()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_md()
            .p_1();
        if items.is_empty() {
            return Some(
                menu.child(
                    div()
                        .px_2()
                        .py_2()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child("未找到匹配命令；继续发送将作为普通文本处理。"),
                )
                .into_any_element(),
            );
        }
        for (index, spec) in items.iter().enumerate() {
            let name = spec.name.clone();
            let active = index == selected;
            let group = match spec.group {
                pg_slash::CommandGroup::Skill => "技能",
                pg_slash::CommandGroup::Session => "会话",
                pg_slash::CommandGroup::System => "系统",
            };
            let description = if spec.description.trim().is_empty() {
                spec.title.clone()
            } else {
                format!("{} · {}", spec.title, spec.description.trim())
            };
            let row = h_flex()
                .id(gpui_kit::ElementId::named_usize(
                    "employee-slash-item",
                    index,
                ))
                .w_full()
                .gap_2()
                .items_center()
                .rounded(px(7.))
                .px_2()
                .py_1()
                .cursor_pointer()
                .when(active, |row| {
                    row.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                })
                .when(!active, |row| row.hover(|style| style.bg(theme.muted)))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(12.))
                        .child(format!("/{name}")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(theme.muted_foreground)
                        .child(description),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .px(px(4.))
                        .text_size(px(10.))
                        .bg(theme.muted)
                        .child(group),
                )
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.click_slash_command(&name, window, cx);
                }));
            menu = menu.child(row);
        }
        Some(menu.into_any_element())
    }
}
