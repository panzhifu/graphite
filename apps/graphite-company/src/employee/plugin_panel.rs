//! Host-rendered plugin panels (declarative descriptors from enabled plugins).

use std::sync::Arc;

use gpui_kit::{
    Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render, ScrollHandle,
    TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_model::{PanelBlock, PanelDescriptor, PanelRequest, PluginPanelDescriptor, PluginRegistry};
use pg_plugin_host::PluginCatalog;

pub(super) enum PluginPanelEvent {
    Close,
}

pub(super) struct PluginPanel {
    registry: Option<Arc<PluginRegistry>>,
    panels: Vec<PluginPanelDescriptor>,
    active: Option<String>,
    descriptor: Option<PanelDescriptor>,
    error: Option<String>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<PluginPanelEvent> for PluginPanel {}

impl PluginPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            registry: None,
            panels: Vec::new(),
            active: None,
            descriptor: None,
            error: None,
            focus,
            scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let catalog = PluginCatalog::new(PluginCatalog::default_directory());
        match catalog.build_registry(PluginRegistry::new()) {
            Ok(registry) => {
                let panels = registry.plugin_panels().to_vec();
                self.registry = Some(Arc::new(registry));
                self.panels = panels;
                if self
                    .active
                    .as_ref()
                    .is_none_or(|id| !self.panels.iter().any(|panel| &panel.id == id))
                {
                    self.active = self.panels.first().map(|panel| panel.id.clone());
                }
                self.descriptor = None;
                self.scroll.set_offset(Default::default());
                self.load_active(None, None, cx);
            }
            Err(error) => {
                self.registry = None;
                self.panels.clear();
                self.active = None;
                self.descriptor = None;
                self.error = Some(format!("无法加载插件面板：{error}"));
                cx.notify();
            }
        }
    }

    fn load_active(
        &mut self,
        action: Option<String>,
        payload: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(registry) = self.registry.clone() else {
            return;
        };
        let Some(active) = self.active.clone() else {
            self.descriptor = None;
            self.error = None;
            cx.notify();
            return;
        };
        let request = PanelRequest {
            panel: active.clone(),
            action,
            payload,
        };
        match registry.call_panel(&active, &request) {
            Some(Ok(descriptor)) => {
                self.descriptor = Some(descriptor);
                self.error = None;
            }
            Some(Err(error)) => {
                self.error = Some(error.reason);
            }
            None => {
                self.error = Some("插件面板不存在".into());
            }
        }
        cx.notify();
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        if self.active.as_deref() == Some(id.as_str()) {
            return;
        }
        self.active = Some(id);
        self.descriptor = None;
        self.scroll.set_offset(Default::default());
        self.load_active(None, None, cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(PluginPanelEvent::Close);
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<gpui_kit::SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .hover(|style| style.bg(cx.theme().muted))
            .child(label.into())
            .on_click(cx.listener(move |panel, _, _, cx| click(panel, cx)))
            .test_support()
    }

    fn render_blocks(
        &self,
        descriptor: &PanelDescriptor,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = cx.theme().clone();
        let mut body = v_flex().w_full().gap_2().p_3();
        if let Some(title) = descriptor
            .title
            .as_ref()
            .filter(|title| !title.trim().is_empty())
        {
            body = body.child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            );
        }
        if let Some(description) = descriptor
            .description
            .as_ref()
            .filter(|text| !text.trim().is_empty())
        {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(description.clone()),
            );
        }
        for (index, block) in descriptor.blocks.iter().enumerate() {
            let row_id = ElementId::named_usize("plugin-panel-block", index);
            let child = match block {
                PanelBlock::Heading { text } => div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text.clone())
                    .into_any_element(),
                PanelBlock::Text { text } => div()
                    .text_size(px(13.))
                    .text_color(theme.foreground)
                    .child(text.clone())
                    .into_any_element(),
                PanelBlock::List { items } if items.is_empty() => div()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child("（空列表）")
                    .into_any_element(),
                PanelBlock::List { items } => {
                    let mut list = v_flex().w_full().gap_1();
                    for item in items {
                        list = list.child(div().text_size(px(13.)).child(format!("• {item}")));
                    }
                    list.into_any_element()
                }
                PanelBlock::Table { columns, rows } => {
                    let mut table = v_flex().w_full().gap_0();
                    if !columns.is_empty() {
                        let mut header = h_flex()
                            .w_full()
                            .gap_2()
                            .border_b_1()
                            .border_color(theme.border)
                            .pb_1();
                        for column in columns {
                            header = header.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(column.clone()),
                            );
                        }
                        table = table.child(header);
                    }
                    for row in rows {
                        let mut line = h_flex()
                            .w_full()
                            .gap_2()
                            .py_1()
                            .border_b_1()
                            .border_color(theme.border.alpha(0.5));
                        for cell in row {
                            line = line.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .child(cell.clone()),
                            );
                        }
                        table = table.child(line);
                    }
                    table.into_any_element()
                }
                PanelBlock::KeyValue { items } => {
                    let mut list = v_flex().w_full().gap_1();
                    for item in items {
                        list = list.child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_start()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{}:", item.key)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.))
                                        .child(item.value.clone()),
                                ),
                        );
                    }
                    list.into_any_element()
                }
                PanelBlock::Divider => div()
                    .w_full()
                    .h(px(1.))
                    .my_1()
                    .bg(theme.border)
                    .into_any_element(),
                PanelBlock::Button { id, label, payload } => {
                    let action = id.clone();
                    let payload = payload.clone();
                    div()
                        .id(row_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.secondary.alpha(0.35))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme.muted))
                        .child(label.clone())
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.load_active(Some(action.clone()), payload.clone(), cx);
                        }))
                        .into_any_element()
                }
            };
            body = body.child(child);
        }
        body.into_any_element()
    }
}

impl Render for PluginPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::Blocks).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("插件面板"),
            )
            .child(div().flex_1())
            .child(
                self.button("plugin-panel-refresh", "刷新", cx, |panel, cx| {
                    panel.reload(cx)
                }),
            )
            .child(self.button("plugin-panel-close", "关闭", cx, |panel, cx| {
                panel.close(cx)
            }));
        let mut tabs = h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px(px(14.))
            .py(px(8.))
            .border_b_1()
            .border_color(theme.border);
        if self.panels.is_empty() {
            tabs = tabs.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.muted_foreground)
                    .child("暂无插件面板"),
            );
        }
        for panel in &self.panels {
            let id = panel.id.clone();
            let active = self.active.as_deref() == Some(panel.id.as_str());
            tabs = tabs.child(
                div()
                    .id(ElementId::Name(format!("plugin-panel-tab-{id}").into()))
                    .rounded(px(7.))
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(11.))
                    .cursor_pointer()
                    .when(active, |tab| {
                        tab.bg(theme.primary.alpha(0.14)).text_color(theme.primary)
                    })
                    .when(!active, |tab| tab.hover(|style| style.bg(theme.muted)))
                    .child(panel.title.clone())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select(id.clone(), cx);
                    })),
            );
        }
        let body = if let Some(error) = &self.error {
            div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(error.clone())
                .into_any_element()
        } else if let Some(descriptor) = &self.descriptor {
            self.render_blocks(descriptor, cx)
        } else if self.panels.is_empty() {
            div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("已安装并启用的插件尚未声明面板。在插件清单中添加 [[panels]] 并提供 panel(ptr,len) 导出即可显示。")
                .into_any_element()
        } else {
            div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在加载插件面板…")
                .into_any_element()
        };
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(px(14.))
            .overflow_hidden()
            .track_focus(&self.focus)
            .child(header)
            .child(tabs)
            .child(
                div()
                    .id("plugin-panel-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(body),
            )
    }
}
