use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::sidebar::{Sidebar, SidebarHeader, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable};
use gpui_kit::*;
use pg_config::Theme;
use pg_i18n::Language;
use pg_shortcuts::{ShortcutGroup, default_shortcuts};

use crate::app_state::AppState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    General,
    Appearance,
    Agent,
    Shortcuts,
    Diagnostics,
}

fn label(language: Language, zh: &'static str, en: &'static str) -> &'static str {
    match language {
        Language::ZhCn => zh,
        Language::EnUs => en,
    }
}

pub(crate) fn render_settings(
    state: &mut AppState,
    _window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let theme = cx.theme();
    let background = theme.background;
    let border = theme.border;
    let foreground = theme.foreground;
    let muted = theme.muted_foreground;
    let language = state.config.language;
    let page = state.settings_page;
    let weak = cx.entity().downgrade();

    let nav_item = |id: &'static str,
                    name: &'static str,
                    target: SettingsPage,
                    icon: gpui_kit::assets::IconName| {
        let weak = weak.clone();
        SidebarMenuItem::new(name)
            .id(id)
            .icon(Icon::new(icon))
            .active(page == target)
            .on_click(move |_, _, cx| {
                let _ = weak.update(cx, |app, cx| app.select_settings_page(target, cx));
            })
    };

    let sidebar = Sidebar::new("settings-sidebar")
        .w(px(220.0))
        .h_full()
        .border_r_1()
        .border_color(border)
        .collapsible(false)
        .header(
            SidebarHeader::new().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(gpui_kit::assets::IconName::Settings).small())
                    .child(label(language, "设置", "Settings")),
            ),
        )
        .child(SidebarMenu::new().children([
            nav_item(
                "settings-general",
                label(language, "常规", "General"),
                SettingsPage::General,
                gpui_kit::assets::IconName::Settings2,
            ),
            nav_item(
                "settings-appearance",
                label(language, "外观", "Appearance"),
                SettingsPage::Appearance,
                gpui_kit::assets::IconName::Sun,
            ),
            nav_item(
                "settings-agent",
                "Agent",
                SettingsPage::Agent,
                gpui_kit::assets::IconName::Bot,
            ),
            nav_item(
                "settings-shortcuts",
                label(language, "快捷键", "Shortcuts"),
                SettingsPage::Shortcuts,
                gpui_kit::assets::IconName::Keyboard,
            ),
            nav_item(
                "settings-diagnostics",
                label(language, "诊断", "Diagnostics"),
                SettingsPage::Diagnostics,
                gpui_kit::assets::IconName::Activity,
            ),
        ]));

    let mut content = div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(background)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(20.0))
                .py(px(16.0))
                .border_b_1()
                .border_color(border)
                .child(div().text_color(foreground).child(match page {
                    SettingsPage::General => label(language, "常规", "General"),
                    SettingsPage::Appearance => label(language, "外观", "Appearance"),
                    SettingsPage::Agent => "Agent",
                    SettingsPage::Shortcuts => label(language, "快捷键", "Shortcuts"),
                    SettingsPage::Diagnostics => label(language, "诊断", "Diagnostics"),
                }))
                .child(
                    Button::new("settings-close")
                        .label(label(language, "关闭", "Close"))
                        .small()
                        .on_click(cx.listener(|app, _, _, cx| app.close_settings(cx))),
                ),
        );

    content = match page {
        SettingsPage::General => content.child(render_general(state, cx, language)),
        SettingsPage::Appearance => content.child(render_appearance(state, cx, language)),
        SettingsPage::Agent => {
            content.child(render_agent(state, language, foreground, muted, border, cx))
        }
        SettingsPage::Shortcuts => {
            content.child(render_shortcuts(language, foreground, muted, border))
        }
        SettingsPage::Diagnostics => content.child(render_diagnostics(
            state, language, foreground, muted, border,
        )),
    };

    div()
        .id("settings-overlay")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(hsla(0.0, 0.0, 0.0, 0.35))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id("settings-dialog")
                .w(px(860.0))
                .h(px(560.0))
                .max_w(relative(0.9))
                .max_h(relative(0.9))
                .flex()
                .flex_col()
                .bg(background)
                .border_1()
                .border_color(border)
                .rounded(px(10.0))
                .shadow_lg()
                .child(sidebar)
                .child(content),
        )
        .into_any_element()
}

fn render_general(
    state: &AppState,
    cx: &Context<AppState>,
    language: Language,
) -> impl IntoElement {
    let theme = cx.theme();
    let border = theme.border;
    let muted = theme.muted_foreground;
    let autosave = state.config.autosave;
    let speed = state.config.wasd_speed;
    let history_limit = state.config.history_limit;
    let foreground = theme.foreground;

    div()
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(20.0))
        .child(section_title(
            foreground,
            label(language, "画布与工程", "Canvas & project"),
        ))
        .child(
            div()
                .border_1()
                .border_color(border)
                .rounded(px(8.0))
                .px(px(14.0))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "自动保存", "Autosave"),
                    label(
                        language,
                        "修改工程后自动写入当前文件",
                        "Write the current file after project changes",
                    ),
                    Button::new("settings-autosave")
                        .label(if autosave {
                            label(language, "开启", "On")
                        } else {
                            label(language, "关闭", "Off")
                        })
                        .small()
                        .on_click(cx.listener(|app, _, _, cx| app.toggle_autosave(cx))),
                ))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "WASD 速度", "WASD speed"),
                    format!("{speed:.0}"),
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("settings-speed-down")
                                .label("−")
                                .small()
                                .on_click(cx.listener(|app, _, _, cx| app.adjust_speed(-2.0, cx))),
                        )
                        .child(
                            Button::new("settings-speed-up")
                                .label("+")
                                .small()
                                .on_click(cx.listener(|app, _, _, cx| app.adjust_speed(2.0, cx))),
                        ),
                ))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "历史记录上限", "History limit"),
                    history_limit.to_string(),
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("settings-history-down")
                                .label("−")
                                .small()
                                .on_click(
                                    cx.listener(|app, _, _, cx| app.adjust_history_limit(-10, cx)),
                                ),
                        )
                        .child(
                            Button::new("settings-history-up")
                                .label("+")
                                .small()
                                .on_click(
                                    cx.listener(|app, _, _, cx| app.adjust_history_limit(10, cx)),
                                ),
                        ),
                )),
        )
        .child(
            Button::new("settings-reset")
                .label(label(language, "恢复默认", "Reset defaults"))
                .small()
                .on_click(cx.listener(|app, _, window, cx| app.reset_settings(window, cx))),
        )
}

fn setting_row(
    foreground: Hsla,
    muted: Hsla,
    title: impl IntoElement,
    description: impl IntoElement,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py(px(10.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_color(foreground).child(title))
                .child(div().text_color(muted).child(description)),
        )
        .child(control)
}

fn render_appearance(
    state: &AppState,
    cx: &Context<AppState>,
    language: Language,
) -> impl IntoElement {
    let theme = cx.theme();
    let border = theme.border;
    let foreground = theme.foreground;
    let muted = theme.muted_foreground;
    let current_theme = match state.config.theme {
        Theme::Light => label(language, "浅色", "Light"),
        Theme::Dark => label(language, "深色", "Dark"),
    };
    let current_language = match state.config.language {
        Language::ZhCn => "简体中文",
        Language::EnUs => "English",
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(20.0))
        .child(section_title(
            foreground,
            label(language, "主题与语言", "Theme & language"),
        ))
        .child(
            div()
                .border_1()
                .border_color(border)
                .rounded(px(8.0))
                .px(px(14.0))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "主题", "Theme"),
                    current_theme,
                    Button::new("settings-theme")
                        .label(label(language, "切换", "Switch"))
                        .small()
                        .on_click(cx.listener(AppState::settings_toggle_theme)),
                ))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "语言", "Language"),
                    current_language,
                    Button::new("settings-language")
                        .label(label(language, "切换", "Switch"))
                        .small()
                        .on_click(cx.listener(AppState::settings_toggle_language)),
                ))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "gpui-kit 组件语言", "gpui-kit component locale"),
                    label(language, "跟随应用语言", "Follows app language"),
                    div(),
                )),
        )
}

fn render_agent(
    state: &AppState,
    language: Language,
    foreground: Hsla,
    muted: Hsla,
    border: Hsla,
    cx: &mut Context<AppState>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(20.0))
        .child(section_title(foreground, "DeepSeek"))
        .child(
            div()
                .border_1()
                .border_color(border)
                .rounded(px(8.0))
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_color(foreground)
                        .child(label(language, "API Key", "API key")),
                )
                .child(div().text_color(muted).child(label(
                    language,
                    "通过 DEEPSEEK_API_KEY 环境变量配置，不会写入配置文件。",
                    "Set DEEPSEEK_API_KEY in the environment; it is never written to config.",
                )))
                .child(
                    div()
                        .text_color(foreground)
                        .child(label(language, "状态", "Status")),
                )
                .child(div().text_color(muted).child(state.agent_status.clone()))
                .child(
                    div()
                        .text_color(foreground)
                        .child(label(language, "模型", "Model")),
                )
                .child(Input::new(&state.settings_model_input).w_full())
                .child(
                    Button::new("settings-save-model")
                        .label(label(language, "保存模型", "Save model"))
                        .small()
                        .on_click(
                            cx.listener(|app, _, window, cx| app.save_agent_model(window, cx)),
                        ),
                ),
        )
}

fn render_shortcuts(
    language: Language,
    foreground: Hsla,
    muted: Hsla,
    border: Hsla,
) -> impl IntoElement {
    let mut list = div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(20.0))
        .child(section_title(
            foreground,
            label(language, "快捷键", "Shortcuts"),
        ));

    for group in [
        ShortcutGroup::App,
        ShortcutGroup::Canvas,
        ShortcutGroup::Agent,
    ] {
        list = list.child(div().mt(px(8.0)).mb(px(4.0)).text_color(foreground).child(
            match group {
                ShortcutGroup::App => label(language, "应用", "App"),
                ShortcutGroup::Canvas => label(language, "画布", "Canvas"),
                ShortcutGroup::Agent => "Agent",
            },
        ));

        for shortcut in default_shortcuts()
            .iter()
            .filter(|shortcut| shortcut.group == group)
        {
            let description = match language {
                Language::ZhCn => shortcut.description_zh,
                Language::EnUs => shortcut.description_en,
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(4.0))
                    .child(div().text_color(foreground).child(description))
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .border_1()
                            .border_color(border)
                            .rounded(px(4.0))
                            .text_color(muted)
                            .child(shortcut.key),
                    ),
            );
        }
    }

    list
}

fn render_diagnostics(
    state: &AppState,
    language: Language,
    foreground: Hsla,
    muted: Hsla,
    border: Hsla,
) -> impl IntoElement {
    let config_path = state.config_store.path().to_string_lossy().to_string();
    let config_status = if state.config_store.unread() {
        label(
            language,
            "启动读取失败，本次未写回配置",
            "Unread at startup; not saved this run",
        )
    } else {
        label(language, "正常", "OK")
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h(px(0.0))
        .overflow_hidden()
        .p(px(20.0))
        .child(section_title(
            foreground,
            label(language, "路径与状态", "Paths & status"),
        ))
        .child(
            div()
                .border_1()
                .border_color(border)
                .rounded(px(8.0))
                .px(px(14.0))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "配置文件", "Config file"),
                    config_path,
                    div(),
                ))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "配置状态", "Config status"),
                    config_status,
                    div(),
                ))
                .child(setting_row(
                    foreground,
                    muted,
                    label(language, "日志文件", "Log file"),
                    label(
                        language,
                        "应用数据目录下的 logs/prograph.log",
                        "logs/prograph.log under the application data directory",
                    ),
                    div(),
                )),
        )
}

fn section_title(color: Hsla, text: impl IntoElement) -> impl IntoElement {
    div().text_color(color).child(text)
}
