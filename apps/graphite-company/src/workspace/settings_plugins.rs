//! Plugin management page on gpui-kit's Settings component.
//!
//! All state comes from `AppState`'s pure-data plugin snapshot. Every action
//! writes through `AppState`, which persists the change and immediately
//! rebuilds the plugin registry so the canvas sees it on the next frame.

use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, Styled, WeakEntity,
    component::{
        button::{Button, ButtonVariants as _},
        setting::{SettingGroup, SettingItem, SettingPage},
        switch::Switch,
    },
    div,
};
use pg_plugin_host::{InstalledPlugin, PluginStatus};

use crate::workspace::{Workspace, operations::Pick};

impl Workspace {
    pub(crate) fn plugin_page(&self, weak: &WeakEntity<Self>, cx: &App) -> SettingPage {
        let ui = crate::i18n::ui();
        let snapshot = self.state.read(cx).installed_plugins.clone();
        let mut group = SettingGroup::new().title(ui.plugin_installed);
        if snapshot.is_empty() {
            group = group.item(SettingItem::render(move |_, _, _| {
                div()
                    .text_sm()
                    .child(crate::i18n::ui().plugin_none_installed)
            }));
        }
        for plugin in snapshot {
            let weak = weak.clone();
            group = group.item(SettingItem::render(move |_, _, cx| {
                plugin_row(&weak, &plugin, cx)
            }));
        }
        let add = {
            let weak = weak.clone();
            SettingItem::render(move |_, _, _| {
                let weak = weak.clone();
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .child(crate::i18n::ui().plugin_install_hint),
                    )
                    .child(
                        Button::new("plugin-add")
                            .primary()
                            .child(crate::i18n::ui().plugin_add)
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |w, cx| w.choose(Pick::Plugin, window, cx));
                            }),
                    )
            })
        };
        SettingPage::new(ui.settings_plugins)
            .group(group)
            .group(SettingGroup::new().item(add))
    }
}

fn plugin_row(weak: &WeakEntity<Workspace>, plugin: &InstalledPlugin, _cx: &App) -> AnyElement {
    let ui = crate::i18n::ui();
    let id = plugin.manifest.id.clone();
    let name = plugin.manifest.name.clone();
    let description = plugin.manifest.description.clone();
    let version = format!("{} {}", ui.plugin_version, plugin.manifest.version);
    let status = match &plugin.status {
        PluginStatus::Loaded => ui.plugin_enabled.to_string(),
        PluginStatus::Disabled => ui.plugin_disabled.to_string(),
        PluginStatus::Failed(reason) => format!("{}: {}", ui.plugin_status_failed, reason),
    };
    let source = format!("{} {}", ui.plugin_source, plugin.directory.display());
    let kinds = if plugin.manifest.kinds.is_empty() {
        ui.plugin_no_kinds.to_string()
    } else {
        plugin.manifest.kinds.join(", ")
    };
    let tools = if plugin.tools.is_empty() {
        String::new()
    } else {
        format!("{}: {}", ui.plugin_tools, plugin.tools.join(", "))
    };
    let capabilities = capability_summary(&plugin.manifest.capabilities);
    let enabled = plugin.status.is_enabled();
    // gpui element ids accept integer components, not owned strings.
    let id_key = stable_id_key(&id);

    let weak_toggle = weak.clone();
    let toggle_id = id.clone();
    let weak_remove = weak.clone();
    let remove_id = id.clone();

    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().font_weight(gpui_kit::FontWeight::MEDIUM).child(name))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Switch::new(("plugin-enabled", id_key))
                                .accessibility_label(ui.plugin_enabled)
                                .checked(enabled)
                                .on_click(move |checked: &bool, _, cx| {
                                    let id = toggle_id.clone();
                                    let checked = *checked;
                                    let _ = weak_toggle.update(cx, move |w, cx| {
                                        w.state.update(cx, |state, _| {
                                            state.set_plugin_enabled(&id, checked);
                                        });
                                        w.config.plugins.enabled.insert(id.clone(), checked);
                                        let _ = pg_config::update(
                                            &pg_config::FileConfigStore::with_default_directory(),
                                            |c| {
                                                c.plugins.enabled.insert(id.clone(), checked);
                                            },
                                        );
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            Button::new(("plugin-remove", id_key))
                                .ghost()
                                .child(ui.plugin_remove)
                                .on_click(move |_, _, cx| {
                                    let id = remove_id.clone();
                                    let _ = weak_remove.update(cx, move |w, cx| {
                                        w.state.update(cx, |state, _| state.remove_plugin(&id));
                                        w.config.plugins.enabled.remove(&id);
                                        let _ = pg_config::update(
                                            &pg_config::FileConfigStore::with_default_directory(),
                                            |c| {
                                                c.plugins.enabled.remove(&id);
                                            },
                                        );
                                        cx.notify();
                                    });
                                }),
                        ),
                ),
        )
        .child(div().text_xs().child(format!("{version} · {status}")))
        .when(!description.is_empty(), |el| {
            el.child(div().text_xs().child(description))
        })
        .child(div().text_xs().child(source))
        .child(
            div()
                .text_xs()
                .child(format!("{}: {}", ui.plugin_capabilities, capabilities)),
        )
        .child(div().text_xs().child(plugin_capability_notice()))
        .when(!kinds.is_empty(), |el| {
            el.child(div().text_xs().child(kinds))
        })
        .when(!tools.is_empty(), |el| {
            el.child(div().text_xs().child(tools))
        })
        .when(
            plugin.manifest.kinds.is_empty() && plugin.tools.is_empty(),
            |el| el.child(div().text_xs().child(ui.plugin_no_kinds)),
        )
        .into_any_element()
}

fn stable_id_key(value: &str) -> u64 {
    let mut hash = 1469598103934665603u64;
    for byte in value.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(1099511628211);
    }
    hash
}

fn capability_summary(capabilities: &pg_plugin_host::PluginCapabilities) -> String {
    let ui = crate::i18n::ui();
    let mut parts = Vec::new();
    if capabilities.read_graph {
        parts.push("read_graph");
    }
    if capabilities.write_graph {
        parts.push("write_graph");
    }
    if capabilities.register_panel {
        parts.push("register_panel");
    }
    if capabilities.network {
        parts.push("network");
    }
    if capabilities.shell {
        parts.push("shell");
    }
    if parts.is_empty() {
        ui.plugin_capability_none.to_string()
    } else {
        parts.join(", ")
    }
}

fn plugin_capability_notice() -> &'static str {
    crate::i18n::ui().plugin_capability_not_enforced
}
