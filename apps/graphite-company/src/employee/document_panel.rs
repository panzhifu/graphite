//! Company document list and Markdown preview panel for the workbench side bar.

use crate::company_workbench::workspace_store::{CompanyDocument, CompanyWorkspace};
use gpui_kit::{
    Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render, ScrollHandle,
    TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, text::TextView, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;
use pg_model::NodeId;

pub(super) enum DocumentPanelEvent {
    Close,
}

pub(super) struct DocumentPanel {
    documents: Option<Result<Vec<CompanyDocument>, String>>,
    selected: Option<NodeId>,
    loading: bool,
    focus: FocusHandle,
    list_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
}

impl EventEmitter<DocumentPanelEvent> for DocumentPanel {}

impl DocumentPanel {
    pub(super) fn new_with_selection(
        window: &mut Window,
        selected: Option<NodeId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            documents: None,
            selected,
            loading: false,
            focus,
            list_scroll: ScrollHandle::new(),
            content_scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_documents() })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                if let Ok(documents) = &result
                    && !documents
                        .iter()
                        .any(|doc| Some(doc.document_id) == panel.selected)
                {
                    panel.selected = documents.first().map(|doc| doc.document_id);
                }
                if result.is_err() {
                    panel.selected = None;
                }
                panel.documents = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DocumentPanelEvent::Close);
    }

    fn select(&mut self, id: NodeId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.content_scroll = ScrollHandle::new();
        cx.notify();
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
            .on_click(cx.listener(move |this, _, _, cx| click(this, cx)))
            .test_support()
    }
}

fn load_documents() -> Result<Vec<CompanyDocument>, String> {
    let workspace = CompanyWorkspace::new(pg_config::FileConfigStore::default_directory());
    let documents = workspace
        .open_documents()
        .map_err(|error| error.to_string())?;
    documents.list().map_err(|error| error.to_string())
}

impl Render for DocumentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::FileText).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("公司文档"),
            )
            .child(div().flex_1())
            .child(self.button("document-refresh", "刷新", cx, |panel, cx| {
                panel.reload(cx)
            }))
            .child(self.button("document-close", "关闭", cx, |panel, cx| panel.close(cx)));
        let body = match &self.documents {
            None => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取公司文档…")
                .into_any_element(),
            Some(Err(error)) => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取公司文档失败 · {error}"))
                .into_any_element(),
            Some(Ok(documents)) if documents.is_empty() => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("暂无公司文档。可以在总智能体对话中通过 company.document 工具创建文档，然后点击刷新。")
                .into_any_element(),
            Some(Ok(documents)) => {
                let selected = self
                    .selected
                    .and_then(|id| documents.iter().find(|doc| doc.document_id == id))
                    .or_else(|| documents.first());
                let mut list = v_flex().w_full().gap_1().p_2();
                for (index, doc) in documents.iter().enumerate() {
                    let id = doc.document_id;
                    let active = Some(id) == selected.map(|doc| doc.document_id);
                    list = list.child(
                        div()
                            .id(ElementId::named_usize("company-document-item", index))
                            .w_full()
                            .rounded(px(7.))
                            .px_2()
                            .py_1()
                            .cursor_pointer()
                            .when(active, |item| {
                                item.bg(theme.primary.alpha(0.14))
                                    .text_color(theme.primary)
                            })
                            .when(!active, |item| item.hover(|s| s.bg(theme.muted)))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(doc.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.muted_foreground)
                                            .child(format!("v{}", doc.version)),
                                    ),
                            )
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.select(id, cx);
                            })),
                    );
                }
                let list_view = div()
                    .relative()
                    .w_full()
                    .max_h(px(150.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .id("company-document-list")
                            .w_full()
                            .max_h(px(150.))
                            .overflow_y_scroll()
                            .track_scroll(&self.list_scroll)
                            .child(list),
                    )
                    .child(floating_scrollbar(&self.list_scroll, cx));
                let detail = if let Some(doc) = selected {
                    let markdown = TextView::markdown(
                        ElementId::Name(format!("company-doc-{}", doc.document_id).into()),
                        doc.markdown.clone(),
                    )
                    .selectable(true)
                    .scrollable(false)
                    .w_full()
                    .text_size(px(13.))
                    .text_color(theme.foreground);
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .gap_2()
                        .p_3()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(15.))
                                        .child(doc.title.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(theme.muted_foreground)
                                        .child(format!(
                                            "{} · v{}",
                                            doc.document_id, doc.version
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .child(
                                    div()
                                        .id("company-document-content")
                                        .size_full()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.content_scroll)
                                        .child(markdown),
                                )
                                .child(floating_scrollbar(&self.content_scroll, cx)),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                };
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(list_view)
                    .child(detail)
                    .into_any_element()
            }
        };
        v_flex()
            .id("company-document-panel")
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(header)
            .child(body)
            .test_support()
    }
}
