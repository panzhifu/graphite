//! Standalone project launcher.
use crate::{
    shell,
    workspace::{
        Workspace,
        operations::{Dialog, Pick, Screen},
    },
};
use gpui_kit::{
    AnyElement, Context, IntoElement, WindowControlArea,
    assets::IconName,
    component::{
        ActiveTheme, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::*,
    px,
};

type ManageMenuBuilder = std::rc::Rc<
    dyn Fn(
        gpui_kit::component::menu::PopupMenu,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<gpui_kit::component::menu::PopupMenu>,
    ) -> gpui_kit::component::menu::PopupMenu,
>;

impl Workspace {
    pub(crate) fn home(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = crate::i18n::ui();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = theme.border;
        let accent = gpui_kit::rgb(0x3974de);
        let hover = theme.muted.alpha(0.65);
        let surface = theme.background;
        let fg = theme.foreground;
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut sidebar = v_flex()
            .w(px(234.))
            .flex_shrink_0()
            .h_full()
            .bg(hover)
            .p_4()
            .gap_2()
            .border_r_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_2()
                    .mb_5()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(gpui_kit::FontWeight::BOLD)
                            .child("Graphite"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(env!("CARGO_PKG_VERSION")),
                    ),
            );
        for (i, (screen, label, icon)) in [
            (
                Screen::Home,
                crate::i18n::ui().home,
                IconName::LayoutDashboard,
            ),
            (
                Screen::Recent,
                crate::i18n::ui().recent,
                IconName::FolderClock,
            ),
            (
                Screen::Favorites,
                crate::i18n::ui().favorites,
                IconName::Star,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.screen == screen;
            sidebar = sidebar.child(
                h_flex()
                    .id(("home-nav", i))
                    .h(px(38.))
                    .px_3()
                    .gap_3()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |d| d.bg(surface))
                    .when(active, |d| d.bg(surface).text_color(accent))
                    .child(Icon::new(icon))
                    .child(label)
                    .on_click(cx.listener(move |w, _, window, cx| {
                        w.collapse_project();
                        w.screen = screen;
                        w.search.update(cx, |v, ctx| v.set_value("", window, ctx));
                        cx.notify();
                    })),
            );
        }
        sidebar = sidebar.child(div().flex_1()).child(
            Button::new("home-settings")
                .ghost()
                .icon(IconName::Settings)
                .child(ui.settings)
                .on_click(cx.listener(|w, _, window, cx| w.dialog(Dialog::Settings, window, cx))),
        );
        let shortcut = |key: &str| {
            self.keymap
                .bindings_for(&pg_shortcuts::ActionId::new(key))
                .first()
                .map(|binding| binding.chord.to_string())
                .unwrap_or_default()
        };
        let mut content = v_flex().flex_1().min_w_0().h_full().px_8().py_6().gap_4();
        if self.screen == Screen::Home {
            let mut actions = h_flex().gap_3().w_full();
            for (index, (title, shortcut, icon)) in [
                (ui.open, ".graphite".to_owned(), IconName::FileText),
                (
                    ui.new_project,
                    shortcut(pg_shortcuts::actions::NEW_PROJECT),
                    IconName::Plus,
                ),
                (
                    crate::i18n::ui().open_parent_folder,
                    shortcut(pg_shortcuts::actions::OPEN_PROJECT),
                    IconName::FolderOpen,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                actions = actions.child(
                    v_flex()
                        .id(("start", index))
                        .flex_1()
                        .p_4()
                        .gap_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .hover(move |d| d.bg(hover).border_color(accent))
                        .cursor_pointer()
                        .child(Icon::new(icon).text_color(accent))
                        .child(
                            h_flex()
                                .justify_between()
                                .child(title)
                                .child(div().text_xs().text_color(muted).child(shortcut)),
                        )
                        .on_click(cx.listener(move |w, _, window, cx| {
                            if index == 0 {
                                w.pick_file(window, cx)
                            } else if index == 1 {
                                w.dialog(Dialog::Project, window, cx)
                            } else {
                                w.choose(Pick::Open, window, cx)
                            }
                        })),
                );
            }
            content = content
                .child(
                    div()
                        .text_3xl()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(ui.welcome),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(crate::i18n::ui().welcome_blurb),
                )
                .child(actions);
        }
        content = content.child(
            h_flex()
                .mt_3()
                .gap_3()
                .justify_between()
                .child(if self.screen == Screen::Favorites {
                    crate::i18n::ui().favorites
                } else {
                    crate::i18n::ui().recent_projects
                })
                .child(div().w(px(242.)).child(Input::new(&self.search))),
        );
        if let Some(undo) = self.project_undo_view(cx) {
            content = content.child(undo);
        }
        let mut list = v_flex()
            .id("recent-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1();
        let mut count = 0;
        for (index, p) in self.config.recent_projects.iter().enumerate() {
            if self.screen == Screen::Favorites && !p.favorite {
                continue;
            }
            if !format!("{} {}", p.name, p.path)
                .to_lowercase()
                .contains(&query)
            {
                continue;
            }
            count += 1;
            let path = p.path.clone();
            let fav = path.clone();
            let project = p.clone();
            let cx_entity = cx.entity();
            let expanded = self.project_expanded(p);
            let self_project_expanded = expanded;
            let star = if p.favorite { "★" } else { "☆" };
            let manage_menu: ManageMenuBuilder = std::rc::Rc::new(
                move |menu: gpui_kit::component::menu::PopupMenu,
                      _window: &mut gpui_kit::Window,
                      _cx: &mut gpui_kit::Context<gpui_kit::component::menu::PopupMenu>| {
                let reveal = project.clone();
                let rename = project.clone();
                let forget = project.clone();
                let delete = project.clone();
                let manage = project.clone();
                menu.item(
                    PopupMenuItem::new(if self_project_expanded {
                        ui.home_project_collapse
                    } else {
                        ui.home_project_manage
                    })
                    .icon(IconName::EllipsisVertical)
                    .on_click({
                        let this = cx_entity.clone();
                        move |_, window, cx| {
                            this.clone().update(cx, |w, cx| {
                                w.toggle_project(&manage, window, cx)
                            });
                        }
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(ui.home_project_reveal)
                        .icon(IconName::FolderOpen)
                        .on_click({
                            let this = cx_entity.clone();
                            move |_, _, cx| {
                                this.clone()
                                    .update(cx, |w, cx| w.reveal_project(&reveal, cx));
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new(ui.rename_project)
                        .icon(IconName::Pencil)
                        .on_click({
                            let this = cx_entity.clone();
                            move |_, window, cx| {
                                this.clone().update(cx, |w, cx| {
                                    w.dialog(Dialog::HomeRename(rename.clone()), window, cx)
                                });
                            }
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(ui.remove_from_list_only).on_click({
                        let this = cx_entity.clone();
                        move |_, _, cx| {
                            this.clone().update(cx, |w, cx| {
                                w.collapse_project();
                                w.forget(&forget.path, cx);
                            });
                        }
                    }),
                )
                .item(
                    PopupMenuItem::new(ui.home_project_delete)
                        .icon(IconName::Trash)
                        .danger()
                        .on_click({
                            let this = cx_entity.clone();
                            move |_, window, cx| {
                                this.clone().update(cx, |w, cx| {
                                    w.dialog(Dialog::HomeDelete(delete.clone()), window, cx)
                                });
                            }
                        }),
                )
            });
            let age = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
                .saturating_sub(p.last_opened);
            let when = match age {
                0..=59 => crate::i18n::ui().just_now.to_owned(),
                60..=3599 => format!("{} {}", age / 60, crate::i18n::ui().minutes_ago),
                3600..=86399 => format!("{} {}", age / 3600, crate::i18n::ui().hours_ago),
                _ => format!("{} {}", age / 86400, crate::i18n::ui().days_ago),
            };
            let subtitle = format!(
                "{}  ·  {} {}  ·  {when}",
                p.path,
                p.canvases,
                crate::i18n::ui().canvas_count
            );
            list =
                list.child(
                    h_flex()
                        .flex_shrink_0()
                        .gap_2()
                        .border_b_1()
                        .border_color(border)
                        .py_2()
                        .child(
                            h_flex()
                                .id(("recent", index))
                                .flex_1()
                                .min_w_0()
                                .gap_3()
                                .p_2()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(move |d| d.bg(hover))
                                .child(Icon::new(IconName::FolderOpen).text_color(accent))
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .flex_1()
                                        .gap_1()
                                        .child(div().truncate().child(p.name.clone()))
                                        .child(
                                            div()
                                                .text_xs()
                                                .truncate()
                                                .text_color(muted)
                                                .child(subtitle),
                                        ),
                                )
                                .on_click(cx.listener(move |w, _, window, cx| {
                                    w.open_recent(&path, window, cx)
                                }))
                                .context_menu({
                                    let manage_menu = manage_menu.clone();
                                    move |menu, window, cx| manage_menu(menu, window, cx)
                                }),
                        )
                        .child(
                            Button::new(("favorite", index))
                                .ghost()
                                .child(star)
                                .tooltip(crate::i18n::ui().toggle_favorite)
                                .on_click(cx.listener(move |w, _, _, cx| w.favorite(&fav, cx))),
                        )
                        .child(
                            Button::new(("manage-project", index))
                                .ghost()
                                .icon(IconName::EllipsisVertical)
                                .tooltip(if expanded {
                                    ui.home_project_collapse
                                } else {
                                    ui.home_project_manage
                                })
                                .dropdown_menu({
                                    let manage_menu = manage_menu.clone();
                                    move |menu, window, cx| manage_menu(menu, window, cx)
                                }),
                        ),
                );
            if expanded {
                list = list.child(self.project_management(p, cx));
            }
        }
        if count == 0 {
            list = list.child(
                div()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .child(crate::i18n::ui().no_matching_projects),
            );
        }
        v_flex()
            .size_full()
            .bg(surface)
            .text_color(fg)
            .child(
                h_flex()
                    .h(px(38.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(shell::window_controls(cx)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(content.child(list)),
            )
            .into_any_element()
    }
}
