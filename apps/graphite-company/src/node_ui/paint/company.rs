use super::Painter;
use crate::node_ui::{HEADER, document, employee, rect, task};
use gpui_kit::{TextAlign, component::ActiveTheme};
use pg_model::{Document, Node, NodeId};

impl Painter<'_> {
    pub(super) fn employee(&mut self, id: NodeId, node: &Node, doc: &Document) {
        let w = node.transform.size.width.to_f64();
        let h = node.transform.size.height.to_f64();
        let pad = 12.;
        let summary_h = 42.;
        let portrait = rect(
            pad,
            HEADER + 2.,
            (w - pad * 2.).max(0.),
            (h - HEADER - summary_h - 4.).max(0.),
        );
        self.block(portrait, gpui_kit::rgb(0x263448).into(), 7.);
        match employee::portrait(doc, id, node) {
            Ok(png) => {
                let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png);
                let image = std::sync::Arc::new(image).get_render_image(self.window, self.cx);
                if let Some(image) = image {
                    let area = self.screen(portrait);
                    let fitted = crate::node_paint::contain_image(area, image.size(0));
                    let _ = self.window.paint_image(
                        area,
                        fitted,
                        gpui_kit::Corners::default(),
                        image,
                        0,
                        false,
                    );
                } else {
                    self.text(
                        portrait,
                        "无形象",
                        13.,
                        gpui_kit::white().alpha(0.85),
                        TextAlign::Center,
                    );
                }
            }
            Err(_) => {
                self.text(
                    portrait,
                    "无形象",
                    13.,
                    gpui_kit::white().alpha(0.85),
                    TextAlign::Center,
                );
            }
        }
        if let Some(summary) = employee::summary_of(node) {
            let line = rect(pad, h - summary_h, (w - pad * 2.).max(0.), 20.);
            self.text(
                line,
                &summary.name,
                14.,
                self.cx.theme().colors.foreground,
                TextAlign::Left,
            );
            self.text(
                rect(pad, h - summary_h + 20., (w - pad * 2.).max(0.), 18.),
                &summary.employee_id,
                12.,
                self.cx.theme().colors.muted_foreground,
                TextAlign::Left,
            );
        }
    }

    pub(super) fn task(&mut self, node: &Node) {
        let w = node.transform.size.width.to_f64();
        let h = node.transform.size.height.to_f64();
        let pad = 12.;
        if let Some(summary) = task::summary_of(node) {
            self.text(
                rect(pad, HEADER + 2., (w - pad * 2.).max(0.), 22.),
                &summary.title,
                15.,
                self.cx.theme().colors.foreground,
                TextAlign::Left,
            );
            let badge = rect(pad, HEADER + 26., 88., 20.);
            self.block(badge, gpui_kit::rgba(0x3b82f680).into(), 6.);
            self.text(
                badge,
                &summary.status_label,
                12.,
                gpui_kit::white().alpha(0.95),
                TextAlign::Center,
            );
            if let Some(assignee) = summary.assignee.as_deref() {
                self.text(
                    rect(pad + 96., HEADER + 26., (w - pad * 2. - 96.).max(0.), 20.),
                    &format!("指派 {assignee}"),
                    12.,
                    self.cx.theme().colors.muted_foreground,
                    TextAlign::Left,
                );
            }
            let mut y = HEADER + 52.;
            for line in summary
                .description
                .lines()
                .filter(|l| !l.trim().is_empty())
                .take(4)
            {
                self.text(
                    rect(pad, y, (w - pad * 2.).max(0.), 18.),
                    line,
                    12.,
                    self.cx.theme().colors.muted_foreground,
                    TextAlign::Left,
                );
                y += 18.;
                if y > h - pad {
                    break;
                }
            }
        } else {
            self.text(
                rect(pad, HEADER + 2., (w - pad * 2.).max(0.), 22.),
                "空任务",
                14.,
                self.cx.theme().colors.muted_foreground,
                TextAlign::Left,
            );
        }
    }

    pub(super) fn document(&mut self, node: &Node) {
        let w = node.transform.size.width.to_f64();
        let h = node.transform.size.height.to_f64();
        let pad = 12.;
        if let Some(summary) = document::summary_of(node, 8) {
            self.text(
                rect(pad, HEADER + 2., (w - pad * 2.).max(0.), 22.),
                &summary.title,
                15.,
                self.cx.theme().colors.foreground,
                TextAlign::Left,
            );
            let mut y = HEADER + 30.;
            for line in &summary.lines {
                self.text(
                    rect(pad, y, (w - pad * 2.).max(0.), 18.),
                    line,
                    12.,
                    self.cx.theme().colors.muted_foreground,
                    TextAlign::Left,
                );
                y += 18.;
                if y > h - pad {
                    break;
                }
            }
        } else {
            self.text(
                rect(pad, HEADER + 2., (w - pad * 2.).max(0.), 22.),
                "空文档",
                14.,
                self.cx.theme().colors.muted_foreground,
                TextAlign::Left,
            );
        }
    }
}
