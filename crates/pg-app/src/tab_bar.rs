use crate::app_state::AppState;
use gpui_base::{StyledExt, Tab, Tabs};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

pub(crate) fn render_tab_bar(state: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let color = cx.theme().foreground;

    let mut tabs = Tabs::new("workspace-tabs")
        .h(px(28.0))
        .max_w(px(520.0))
        .flex_1()
        .min_w_0()
        .h_flex()
        .items_center()
        .text_color(color)
        .px(px(4.0));

    for (index, doc) in state.documents.iter().enumerate() {
        let label = if state.runtime.is_dirty_for(doc.id) {
            format!("{} •", doc.title)
        } else {
            doc.title.to_string()
        };

        tabs = tabs.child(
            Tab::new(("tab", doc.id))
                .selected(index == state.active_tab)
                .h(px(26.0))
                .flex_shrink_0()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_tab(index, window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(px(8.0))
                        .child(label)
                        .child(
                            div()
                                .id(("close-tab", doc.id))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(14.0))
                                .h(px(14.0))
                                .rounded(px(4.0))
                                .hover(|style| style.bg(hsla(0.0, 0.0, 0.0, 0.10)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.close_tab(index, window, cx);
                                }))
                                .child("×"),
                        ),
                ),
        );
    }

    tabs.into_any_element()
}
