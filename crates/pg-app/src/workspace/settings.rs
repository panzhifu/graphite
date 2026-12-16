//! Settings dialog built on gpui-kit's `Settings` component.
//!
//! The component owns page navigation, search and field rendering. Each field
//! reads its value from the `Workspace` entity through a weak handle and writes
//! it back on interaction; the dialog's OK button persists the config.

use super::*;
use crate::workspace::operations::Pick;
use gpui_kit::{
    AnyElement, App, Context, SharedString, WeakEntity,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        kbd::Kbd,
        setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings},
        v_flex,
    },
    div, px,
};
use std::collections::BTreeMap;

impl Workspace {
    pub(crate) fn settings_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = crate::i18n::ui();
        let weak = cx.weak_entity();
        let settings = Settings::new("settings")
            .pages([
                self.language_page(&weak),
                self.general_page(&weak),
                self.view_page(&weak),
                self.editing_page(&weak),
                self.plugin_page(&weak, cx),
                self.about_page(&weak),
            ])
            .sidebar_width(px(170.));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().alpha(0.4))
                .child(
                    div()
                        .w(px(780.))
                        .max_w_full()
                        .h(px(540.))
                        .max_h_full()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded_xl()
                        .shadow_lg()
                        .p_4()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .child(
                                    div()
                                        .text_lg()
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .child(ui.settings),
                                )
                                .child(
                                    Button::new("settings-close")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .on_click(cx.listener(|w, _, window, cx| {
                                            w.cancel_modal(window, cx)
                                        })),
                                ),
                        )
                        .child(div().flex_1().min_h_0().child(settings)),
                )
                .into_any_element(),
        )
    }

    fn language_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = crate::i18n::ui();
        let weak = weak.clone();
        let languages: Vec<(SharedString, SharedString)> = crate::i18n::Language::ALL
            .iter()
            .map(|lang| (lang.code().into(), lang.name().into()))
            .collect();
        SettingPage::new(ui.settings_language).group(SettingGroup::new().item(SettingItem::new(
            ui.language,
            SettingField::dropdown(
                languages,
                |_: &App| crate::i18n::current().code().into(),
                move |value: SharedString, cx: &mut App| {
                    let next = crate::i18n::Language::parse(&value);
                    let result = pg_config::update(
                        &pg_config::FileConfigStore::with_default_directory(),
                        |c| c.appearance.locale = value.to_string(),
                    );
                    let _ = weak.update(cx, |w, cx| match result {
                        Ok(updated) => {
                            w.config.appearance.locale = updated.appearance.locale;
                            crate::i18n::activate(next, cx);
                        }
                        Err(e) => w.error = Some(e.to_string()),
                    });
                },
            ),
        )))
    }

    fn general_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = crate::i18n::ui();
        let folder = {
            let read_weak = weak.clone();
            let write_weak = weak.clone();
            SettingItem::new(
                ui.default_parent_folder,
                SettingField::input(
                    move |cx: &App| {
                        read_weak
                            .read_with(cx, |w, _| {
                                w.config
                                    .workspace
                                    .default_directory
                                    .to_string_lossy()
                                    .into_owned()
                                    .into()
                            })
                            .unwrap_or_default()
                    },
                    move |value: SharedString, cx: &mut App| {
                        let _ = write_weak.update(cx, |w, cx| {
                            w.config.workspace.default_directory = value.to_string().into();
                            w.apply_preferences(cx);
                        });
                    },
                ),
            )
        };
        let browse = {
            let weak = weak.clone();
            SettingItem::render(move |_, _, _| {
                let picker = weak.clone();
                div().child(
                    Button::new("browse")
                        .ghost()
                        .child(crate::i18n::ui().browse)
                        .on_click(move |_, window, cx| {
                            let _ = picker
                                .update(cx, |w, cx| w.choose(Pick::DefaultDirectory, window, cx));
                        }),
                )
            })
        };
        let toggles = [
            (ui.show_home, ToggleSetting::ShowHome),
            (ui.restore_tabs, ToggleSetting::RestoreTabs),
            (ui.autosave_snapshots, ToggleSetting::Autosave),
        ]
        .into_iter()
        .map(|(label, key)| toggle_item(label, key, weak))
        .collect::<Vec<_>>();
        let theme_group = SettingGroup::new().title(ui.appearance_group).items([
            theme_mode_item(weak),
            dropdown_item(
                ui.theme_variant,
                weak,
                |w| w.config.appearance.theme_variant.clone().into(),
                |w, value: SharedString| w.config.appearance.theme_variant = value.to_string(),
                crate::theme::PRESET_THEMES
                    .iter()
                    .map(|name| ((*name).into(), (*name).into()))
                    .collect(),
            ),
            dropdown_item(
                ui.font_size,
                weak,
                |w| format!("{} px", w.config.appearance.font_size).into(),
                |w, value: SharedString| {
                    w.config.appearance.font_size =
                        value.trim_end_matches(" px").parse().unwrap_or(14);
                },
                vec![
                    ("12 px".into(), "12 px".into()),
                    ("14 px".into(), "14 px".into()),
                    ("16 px".into(), "16 px".into()),
                    ("18 px".into(), "18 px".into()),
                    ("20 px".into(), "20 px".into()),
                    ("24 px".into(), "24 px".into()),
                ],
            ),
        ]);
        let values = [
            dropdown_item(
                ui.snapshot_interval,
                weak,
                |w| format!("{} s", w.config.editor.autosave_interval_secs).into(),
                |w, value: SharedString| {
                    w.config.editor.autosave_interval_secs =
                        value.trim_end_matches(" s").parse().unwrap_or(30);
                },
                vec![
                    ("10 s".into(), "10 s".into()),
                    ("30 s".into(), "30 s".into()),
                    ("60 s".into(), "60 s".into()),
                    ("120 s".into(), "120 s".into()),
                ],
            ),
            dropdown_item(
                ui.zoom_sensitivity,
                weak,
                |w| format!("{}%", w.config.workspace.sensitivity).into(),
                |w, value: SharedString| {
                    w.config.workspace.sensitivity =
                        value.trim_end_matches('%').parse().unwrap_or(100);
                },
                vec![
                    ("50%".into(), "50%".into()),
                    ("75%".into(), "75%".into()),
                    ("100%".into(), "100%".into()),
                    ("150%".into(), "150%".into()),
                    ("200%".into(), "200%".into()),
                ],
            ),
            dropdown_item(
                ui.collision_mode,
                weak,
                |w| w.config.editor.collision_strategy.clone().into(),
                |w, value: SharedString| w.config.editor.collision_strategy = value.to_string(),
                vec![
                    ("push".into(), "push".into()),
                    ("block".into(), "block".into()),
                    ("none".into(), "none".into()),
                ],
            ),
            dropdown_item(
                ui.recent_projects_count,
                weak,
                |w| w.config.workspace.recent_limit.to_string().into(),
                |w, value: SharedString| {
                    w.config.workspace.recent_limit = value.parse().unwrap_or(20);
                },
                vec![
                    ("10".into(), "10".into()),
                    ("20".into(), "20".into()),
                    ("50".into(), "50".into()),
                ],
            ),
        ];
        SettingPage::new(ui.settings_general).groups([
            theme_group,
            SettingGroup::new()
                .title(ui.default_parent_folder)
                .items([folder, browse]),
            SettingGroup::new().items(toggles),
            SettingGroup::new().items(values),
        ])
    }

    fn view_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = crate::i18n::ui();
        let items = [
            (ui.show_grid, ToggleSetting::Grid),
            (ui.smart_snapping, ToggleSetting::Snap),
            (ui.show_minimap, ToggleSetting::Minimap),
            (ui.reverse_zoom, ToggleSetting::ReverseZoom),
        ]
        .into_iter()
        .map(|(label, key)| toggle_item(label, key, weak))
        .collect::<Vec<_>>();
        SettingPage::new(ui.settings_view).group(SettingGroup::new().items(items))
    }

    fn editing_page(&self, weak: &WeakEntity<Self>) -> SettingPage {
        let ui = crate::i18n::ui();

        // Group bindings by (context, action) so one action with several
        // chords (e.g. Delete / Backspace) is a single, readable row.
        let mut grouped: BTreeMap<(String, String), Vec<pg_shortcuts::Binding>> = BTreeMap::new();
        for binding in self.keymap.bindings() {
            grouped
                .entry((binding.context.to_string(), binding.action.to_string()))
                .or_default()
                .push(binding);
        }

        let reset = {
            let weak = weak.clone();
            SettingItem::render(move |_, _, _| {
                let w = weak.clone();
                div().child(
                    Button::new("reset-keys")
                        .ghost()
                        .child(crate::i18n::ui().restore_defaults)
                        .on_click(move |_, _, cx| {
                            let _ = w.update(cx, |w, cx| {
                                w.error =
                                    w.store_keys(pg_shortcuts::Keymap::default_keymap()).err();
                                cx.notify();
                            });
                        }),
                )
            })
            .keywords([crate::i18n::ui().restore_defaults])
        };

        let mut next_id = 0usize;
        let groups = [
            (pg_shortcuts::contexts::GLOBAL, ui.shortcut_context_global),
            (pg_shortcuts::contexts::CANVAS, ui.shortcut_context_canvas),
            (
                pg_shortcuts::contexts::TEXT_EDIT,
                ui.shortcut_context_text_edit,
            ),
        ]
        .into_iter()
        .map(|(context, context_label)| {
            let mut group = SettingGroup::new().title(context_label);
            if context == pg_shortcuts::contexts::GLOBAL {
                group = group.item(reset.clone());
            }
            let rows: Vec<_> = grouped
                .iter()
                .filter(|((row_context, _), _)| row_context.as_str() == context)
                .collect();
            for ((_, action), chords) in rows {
                group = group.item(shortcut_item(action, chords, weak, next_id));
                next_id += 1;
            }
            group
        })
        .collect::<Vec<_>>();

        SettingPage::new(ui.settings_editing)
            .description(ui.shortcut_hint)
            .groups(groups)
    }
}

/// Render one shortcut row: friendly title, action id as description, and a
/// clickable keycap per chord. Clicking opens the existing edit dialog, so the
/// change/save behaviour is unchanged.
fn shortcut_item(
    action: &str,
    bindings: &[pg_shortcuts::Binding],
    weak: &WeakEntity<Workspace>,
    row_id: usize,
) -> SettingItem {
    let title = crate::i18n::action_label(action);
    let action = action.to_owned();
    let w = weak.clone();
    let keys: Vec<(SharedString, pg_shortcuts::Binding)> = bindings
        .iter()
        .map(|b| (b.chord.to_string().into(), b.clone()))
        .collect();
    let base = (row_id * 100) as u64;

    let item = SettingItem::new(
        title,
        SettingField::render(move |_, _, _| {
            let mut row = h_flex().gap_1().justify_end();
            for (i, (chord, binding)) in keys.iter().enumerate() {
                let w = w.clone();
                let binding = binding.clone();
                row = row.child(
                    Button::new(("edit-key", base + i as u64))
                        .ghost()
                        .on_click(move |_, window, cx| {
                            let _ = w.update(cx, |w, cx| {
                                w.dialog(Dialog::Shortcut(binding.clone()), window, cx)
                            });
                        })
                        .child(Kbd::label(chord.clone()).outline()),
                );
            }
            row
        }),
    )
    .description(action.clone());
    item.keywords([action])
}

#[derive(Clone, Copy)]
enum ToggleSetting {
    ShowHome,
    RestoreTabs,
    Autosave,
    Grid,
    Snap,
    Minimap,
    ReverseZoom,
}

fn toggle_item(
    label: &'static str,
    key: ToggleSetting,
    weak: &WeakEntity<Workspace>,
) -> SettingItem {
    let read_weak = weak.clone();
    let write_weak = weak.clone();
    SettingItem::new(
        label,
        SettingField::switch(
            move |cx: &App| {
                read_weak
                    .read_with(cx, |w, _| read_toggle(w, key))
                    .unwrap_or(false)
            },
            move |value: bool, cx: &mut App| {
                let _ = write_weak.update(cx, |w, cx| {
                    write_toggle(w, key, value);
                    w.apply_preferences(cx);
                });
            },
        ),
    )
}

fn read_toggle(w: &Workspace, key: ToggleSetting) -> bool {
    match key {
        ToggleSetting::ShowHome => w.config.workspace.show_home,
        ToggleSetting::RestoreTabs => w.config.workspace.restore_tabs,
        ToggleSetting::Autosave => w.config.editor.autosave_enabled,
        ToggleSetting::Grid => w.config.editor.grid_visible,
        ToggleSetting::Snap => w.config.editor.smart_snap,
        ToggleSetting::Minimap => w.config.workspace.minimap,
        ToggleSetting::ReverseZoom => w.config.workspace.reverse_zoom,
    }
}

fn write_toggle(w: &mut Workspace, key: ToggleSetting, value: bool) {
    match key {
        ToggleSetting::ShowHome => w.config.workspace.show_home = value,
        ToggleSetting::RestoreTabs => w.config.workspace.restore_tabs = value,
        ToggleSetting::Autosave => w.config.editor.autosave_enabled = value,
        ToggleSetting::Grid => w.config.editor.grid_visible = value,
        ToggleSetting::Snap => w.config.editor.smart_snap = value,
        ToggleSetting::Minimap => w.config.workspace.minimap = value,
        ToggleSetting::ReverseZoom => w.config.workspace.reverse_zoom = value,
    }
}

fn dropdown_item(
    label: &'static str,
    weak: &WeakEntity<Workspace>,
    read: impl Fn(&Workspace) -> SharedString + 'static,
    write: impl Fn(&mut Workspace, SharedString) + 'static,
    options: Vec<(SharedString, SharedString)>,
) -> SettingItem {
    let read_weak = weak.clone();
    let write_weak = weak.clone();
    SettingItem::new(
        label,
        SettingField::dropdown(
            options,
            move |cx: &App| read_weak.read_with(cx, |w, _| read(w)).unwrap_or_default(),
            move |value: SharedString, cx: &mut App| {
                let _ = write_weak.update(cx, |w, cx| {
                    write(w, value);
                    w.apply_preferences(cx);
                });
            },
        ),
    )
}

/// Full-row setting for choosing light / dark / follow-system. Each option is
/// a card with a miniature UI preview; the selected one gets an accent border.
fn theme_mode_item(weak: &WeakEntity<Workspace>) -> SettingItem {
    let w = weak.clone();
    SettingItem::render(move |_, _, cx| {
        let ui = crate::i18n::ui();
        let current = w
            .read_with(cx, |workspace, _| workspace.config.appearance.theme.clone())
            .unwrap_or_else(|_| "system".into());
        let accent = cx.theme().accent;
        let border = cx.theme().border;
        let mut row = h_flex().gap_3().w_full();
        for (index, (value, label)) in [
            ("light", ui.theme_light),
            ("dark", ui.theme_dark),
            ("system", ui.theme_system),
        ]
        .into_iter()
        .enumerate()
        {
            let w = w.clone();
            let value = value.to_string();
            let selected = current == value;
            let preview = theme_preview(value.as_str());
            let card = v_flex()
                .id(("theme-mode", index))
                .gap_2()
                .p_2()
                .rounded_lg()
                .border_1()
                .border_color(if selected { accent } else { border })
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let _ = w.update(cx, |workspace, cx| {
                        workspace.config.appearance.theme = value.clone();
                        workspace.apply_preferences(cx);
                    });
                })
                .child(preview)
                .child(div().text_sm().child(label));
            row = row.child(card.flex_1());
        }
        v_flex().w_full().gap_2().child(ui.theme).child(row)
    })
}

/// A tiny stylized window preview for a theme mode card. Colors are fixed so
/// each card shows its target appearance rather than the current theme.
fn theme_preview(mode: &str) -> gpui_kit::AnyElement {
    let (bar, body, text, accent) = match mode {
        "light" => (
            gpui_kit::rgb(0xd1d5db),
            gpui_kit::rgb(0xf3f4f6),
            gpui_kit::rgb(0x9ca3af),
            gpui_kit::rgb(0xf97316),
        ),
        "dark" => (
            gpui_kit::rgb(0x374151),
            gpui_kit::rgb(0x1f2937),
            gpui_kit::rgb(0x6b7280),
            gpui_kit::rgb(0xf97316),
        ),
        _ => (
            gpui_kit::rgb(0x9ca3af),
            gpui_kit::rgb(0xe5e7eb),
            gpui_kit::rgb(0x6b7280),
            gpui_kit::rgb(0xf97316),
        ),
    };
    let line = |width: f32, color| div().h(px(3.)).w(px(width)).rounded_full().bg(color);
    div()
        .h(px(56.))
        .rounded_md()
        .border_1()
        .border_color(gpui_kit::rgb(0x4b5563))
        .bg(body)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .h(px(12.))
                .w_full()
                .bg(bar)
                .flex()
                .items_center()
                .px_1()
                .gap_1()
                .child(div().size(px(4.)).rounded_full().bg(accent))
                .child(line(18., text)),
        )
        .child(
            div()
                .flex_1()
                .p_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(line(34., text))
                .child(line(26., text))
                .child(div().mt_auto().w(px(16.)).h(px(6.)).rounded_sm().bg(accent)),
        )
        .into_any_element()
}
