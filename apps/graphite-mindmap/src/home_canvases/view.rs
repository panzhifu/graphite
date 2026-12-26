use super::{CanvasTarget, Edit, Workspace};
use crate::workspace::operations::{Action, Dialog};
use gpui_kit::{
    AnyElement, Context, IntoElement,
    assets::IconName,
    component::{
        ActiveTheme, Icon,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        v_flex,
    },
    div,
    prelude::*,
};
use std::path::Path;

pub(super) fn matches_query(path: &Path, query: &str) -> bool {
    query.is_empty()
        || path
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase()
            .contains(query)
}

impl Workspace {
    pub(crate) fn home_canvas_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let ui = crate::i18n::ui();
        let muted = cx.theme().muted_foreground;
        let hover = cx.theme().muted.alpha(0.65);
        let list = &self.home_canvases;
        let Some(project) = list.project.clone() else {
            return div().into_any_element();
        };
        let refresh = project.clone();
        let query = self
            .canvas_search
            .read(cx)
            .value()
            .trim()
            .replace('\\', "/")
            .to_lowercase();
        let mut body = v_flex().w_full().pl_6().py_2().gap_1().child(
            h_flex()
                .gap_2()
                .child(div().text_sm().text_color(muted).child(ui.canvases))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.canvas_search)),
                )
                .child(
                    Button::new("home-canvas-refresh")
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .tooltip(ui.refresh)
                        .on_click(
                            cx.listener(move |w, _, _, cx| w.load_home_canvases(&refresh, cx)),
                        ),
                ),
        );
        if let Some(error) = &list.error {
            return body
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error.message()),
                )
                .into_any_element();
        }
        let mut found = false;
        for (i, (id, path)) in list.files.iter().enumerate() {
            if !matches_query(path, &query) {
                continue;
            }
            found = true;
            let target = CanvasTarget {
                project: project.clone(),
                id: *id,
                path: path.clone(),
            };
            let open = target.clone();
            let mut row = h_flex().gap_1().child(
                h_flex()
                    .id(("home-canvas", i))
                    .min_w_0()
                    .flex_1()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .hover(move |d| d.bg(hover))
                    .cursor_pointer()
                    .child(Icon::new(IconName::FileText).text_color(muted))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().text_sm().truncate().child(
                                    path.file_stem()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned(),
                                ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(muted)
                                    .child(path.display().to_string()),
                            ),
                    )
                    .on_click(cx.listener(move |w, _, window, cx| {
                        w.request(Action::OpenCanvas(open.clone()), window, cx)
                    })),
            );
            for (key, icon, text, edit) in [
                (
                    "home-canvas-rename",
                    IconName::Pencil,
                    ui.rename,
                    Edit::Rename,
                ),
                (
                    "home-canvas-copy",
                    IconName::Copy,
                    ui.duplicate_canvas,
                    Edit::Copy,
                ),
                (
                    "home-canvas-trash",
                    IconName::Trash,
                    ui.move_to_trash,
                    Edit::Trash,
                ),
            ] {
                let target = target.clone();
                row = row.child(
                    Button::new((key, i))
                        .ghost()
                        .icon(icon)
                        .tooltip(text)
                        .on_click(cx.listener(move |w, _, window, cx| {
                            w.dialog(Dialog::HomeCanvas(target.clone(), edit), window, cx)
                        })),
                );
            }
            body = body.child(row);
        }
        if !found {
            let message = if list.files.is_empty() {
                ui.home_canvas_empty
            } else {
                ui.no_matching_canvases
            };
            body = body.child(div().py_2().text_sm().text_color(muted).child(message));
        }
        body.into_any_element()
    }
}
