//! Dock appearance that renders canvas tabs in Graphite's floating style while
//! delegating split geometry, drag hit-testing and drop indicators to gpui-kit.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, Context, Div, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window,
    assets::IconName,
    component::{
        ActiveTheme, Sizable as _,
        button::{Button, ButtonVariants as _},
        dock::{
            DockAreaRenderer, DockContext, DockPlacement, DockSkin, DropIndicator, NodeId,
            PanelHandle, PanelId, PanelState, TabGroupContext, TabGroupRenderer,
        },
    },
    div,
    prelude::FluentBuilder as _,
    px,
};

/// Renderer that replaces only the canvas tab bar; other docks keep DockSkin.
pub(crate) struct GraphiteDockArea {
    skin: Rc<DockSkin>,
}

impl GraphiteDockArea {
    pub fn new(skin: Rc<DockSkin>) -> Self {
        Self { skin }
    }
}

impl DockAreaRenderer for GraphiteDockArea {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        DockAreaRenderer::frame(&*self.skin, window, cx)
    }
    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        DockAreaRenderer::split_frame(&*self.skin, node, axis, window, cx)
    }
    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        DockAreaRenderer::center_frame(&*self.skin, window, cx)
    }
    fn closed_dock_extent(&self, placement: DockPlacement) -> Pixels {
        DockAreaRenderer::closed_dock_extent(&*self.skin, placement)
    }
    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        DockAreaRenderer::render_dock(&*self.skin, dock, content, window, cx)
    }
    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<std::sync::Arc<dyn gpui_kit::component::dock::BasePanelView>> {
        DockAreaRenderer::build_placeholder(&*self.skin, state, window, cx)
    }
    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(GraphiteTabs {
            standard: self.skin.tab_group_renderer(),
        })
    }
}

struct GraphiteTabs {
    standard: Rc<dyn TabGroupRenderer>,
}

impl TabGroupRenderer for GraphiteTabs {
    fn frame(&self, group: &TabGroupContext, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.standard.frame(group, window, cx)
    }
    fn content_frame(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        self.standard.content_frame(group, window, cx)
    }
    fn render_active_panel(
        &self,
        panel: gpui_kit::AnyView,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.standard.render_active_panel(panel, group, window, cx)
    }
    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.standard.render_drop_indicator(indicator, window, cx)
    }
    fn render_empty(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.standard.render_empty(group, window, cx)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let canvas_group = group
            .panels()
            .iter()
            .any(|panel| panel.panel_name(cx) == "canvas");
        if !canvas_group {
            return self.standard.render_tab_bar(group, window, cx);
        }
        let mut bar = div()
            .id("graphite-canvas-tabs")
            .flex()
            .gap_1()
            .px_2()
            .py_1();
        for (ix, panel) in group.panels().iter().enumerate() {
            let title: SharedString = PanelHandle::of(panel)
                .and_then(|handle| handle.tab_name(cx))
                .unwrap_or_else(|| SharedString::from(panel.panel_name(cx)));
            let active = group.active_ix() == ix;
            let drag = group
                .is_draggable()
                .then(|| group.drag_panel(ix, cx))
                .flatten();
            let g = group.clone();
            let mut tab = div()
                .id(("graphite-tab", ix))
                .flex_shrink_0()
                .rounded_md()
                .px_2()
                .py_1()
                .max_w(px(170.))
                .overflow_hidden()
                .whitespace_nowrap()
                .when(active, |el| el.bg(cx.theme().muted))
                .child(title)
                .on_click({
                    let g = g.clone();
                    move |_, window, cx| g.select_tab(ix, window, cx)
                });
            if let Some(drag) = drag {
                tab = tab.on_drag(drag, |drag, offset, window, cx| {
                    let _ = window;
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(gpui_kit::size(px(96.), px(30.)));
                    cx.new(|_| TabDragPreview)
                });
            }
            let panel_id: PanelId = panel.panel_id(cx);
            // Match TabGroup::close_panel's own guard: it refuses to close
            // the last panel in a group, so only show a button that works.
            if group.is_panel_closable(panel_id, cx) {
                let g = group.clone();
                tab = tab.child(
                    Button::new(("close-tab", ix))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tab_stop(false)
                        .on_click({
                            let g = g.clone();
                            move |_, window, cx| {
                                cx.stop_propagation();
                                g.close(panel_id, window, cx);
                            }
                        }),
                );
            }
            bar = bar.child(tab);
        }
        bar.into_any_element()
    }
}

struct TabDragPreview;
impl gpui_kit::Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("graphite-tab-drag-preview")
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child("画布")
    }
}
