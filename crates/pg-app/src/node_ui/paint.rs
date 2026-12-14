use super::{MIN_SCALE, Row, panel, rect, string};
use crate::canvas_view::CanvasSnapshot;
use gpui_kit::{
    App, Bounds, ContentMask, Hsla, Pixels, SharedString, TextAlign, TextRun, Window,
    component::ActiveTheme, fill, point, px, size,
};
use pg_model::{AttrValue, Document, Node, NodeFlags, NodeId, Rect};

type Box2 = Bounds<Pixels>;

struct Painter<'a> {
    bounds: Box2,
    scale: f32,
    window: &'a mut Window,
    cx: &'a mut App,
}
impl Painter<'_> {
    fn screen(&self, r: Rect) -> Box2 {
        Bounds::new(
            self.bounds.origin
                + point(
                    px(r.origin.x.to_f32() * self.scale),
                    px(r.origin.y.to_f32() * self.scale),
                ),
            size(
                px(r.size.width.to_f32() * self.scale),
                px(r.size.height.to_f32() * self.scale),
            ),
        )
    }
    fn block(&mut self, r: Rect, color: Hsla, radius: f32) {
        self.window
            .paint_quad(fill(self.screen(r), color).corner_radii(px(radius * self.scale)));
    }
    fn text(&mut self, r: Rect, text: &str, font: f32, color: Hsla, align: TextAlign) {
        if self.scale < MIN_SCALE as f32 || text.is_empty() {
            return;
        }
        let bounds = self.screen(r);
        let font = px(font * self.scale);
        let value = text.lines().next().unwrap_or_default();
        if value.is_empty() {
            return;
        }
        let run = TextRun {
            len: value.len(),
            font: self.window.text_style().font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.window.text_system().shape_line(
            SharedString::from(value.to_owned()),
            font,
            &[run],
            None,
        );
        let pos = bounds.origin + point(px(0.), (bounds.size.height - font * 1.3) * 0.5);
        self.window
            .with_content_mask(Some(ContentMask { bounds }), |window| {
                let _ = line.paint(
                    pos,
                    font * 1.3,
                    align,
                    Some(bounds.size.width),
                    window,
                    self.cx,
                );
            });
    }

    fn paragraph(&mut self, r: Rect, text: &str, lines: usize, color: Hsla) {
        if self.scale < MIN_SCALE as f32 || text.is_empty() {
            return;
        }
        let bounds = self.screen(r);
        let line_height = px(20. * self.scale);
        let run = TextRun {
            len: text.len(),
            font: self.window.text_style().font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let Ok(wrapped) = self.window.text_system().shape_text(
            SharedString::from(text.to_owned()),
            px(13. * self.scale),
            &[run],
            Some(bounds.size.width),
            Some(lines),
        ) else {
            return;
        };
        self.window
            .with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut origin = bounds.origin;
                for line in wrapped {
                    if origin.y >= bounds.origin.y + bounds.size.height {
                        break;
                    }
                    let _ = line.paint(
                        origin,
                        line_height,
                        TextAlign::Left,
                        Some(bounds),
                        window,
                        self.cx,
                    );
                    origin.y += line.size(line_height).height;
                }
            });
    }

    fn preview(
        &mut self,
        id: NodeId,
        node: &Node,
        doc: &Document,
        r: Rect,
        inputs: &[&str],
        ratio: f64,
    ) {
        let source = if string(node, "asset_hash").is_some() {
            node
        } else {
            inputs
                .iter()
                .find_map(|input| {
                    doc.edges().iter().find_map(|(_, edge)| {
                        if edge.target != id
                            || edge.port_pair()?.target != *input
                            || edge.flags.contains(pg_model::EdgeFlags::HIDDEN)
                        {
                            return None;
                        }
                        let src = doc.nodes().get(edge.source)?;
                        (!src.flags.contains(NodeFlags::HIDDEN)
                            && string(src, "asset_hash").is_some())
                        .then_some(src)
                    })
                })
                .unwrap_or(node)
        };
        if let Some(hash) = string(source, "asset_hash") {
            self.block(r, gpui_kit::rgb(0x263448).into(), 7.);
            let mime = string(source, "mime").unwrap_or("image/png");
            if let Some(image) =
                crate::node_paint::asset_image(doc, hash, mime, self.window, self.cx)
            {
                let area = self.screen(r);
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
                    r,
                    crate::i18n::ui().image_missing,
                    13.,
                    gpui_kit::white(),
                    TextAlign::Center,
                );
            }
            return;
        }
        // A framing guide remains useful before an image is connected.
        let x = r.origin.x.to_f64();
        let y = r.origin.y.to_f64();
        let w = r.size.width.to_f64();
        let h = r.size.height.to_f64();
        let radius = h * ratio;
        let center = x + w * 0.5;
        let top = y + (h * 0.38 - radius).max(6.);
        let sky = gpui_kit::rgb(0x263448).into();
        let ground = gpui_kit::rgb(0x364b60).into();
        let figure = gpui_kit::rgb(0xaac8d5).into();
        self.block(r, sky, 7.);
        self.block(rect(x, y + h * 0.62, w, h * 0.38), ground, 5.);
        let clip = self.screen(r);
        self.window
            .with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                let mut painter = Painter {
                    bounds: self.bounds,
                    scale: self.scale,
                    window,
                    cx: self.cx,
                };
                painter.block(
                    rect(center - radius, top, radius * 2., radius * 2.),
                    figure,
                    radius as f32,
                );
                painter.block(
                    rect(
                        center - radius * 2.,
                        top + radius * 2.2,
                        radius * 4.,
                        radius * 6.,
                    ),
                    figure,
                    radius as f32,
                );
                for i in [1., 2.] {
                    painter.block(
                        rect(x + w * i / 3., y, 0.8, h),
                        gpui_kit::white().alpha(0.2),
                        0.,
                    );
                    painter.block(
                        rect(x, y + h * i / 3., w, 0.8),
                        gpui_kit::white().alpha(0.2),
                        0.,
                    );
                }
                painter.text(
                    rect(x + 9., y + 5., w - 18., 20.),
                    crate::i18n::ui().preview,
                    11.,
                    gpui_kit::white().alpha(0.8),
                    TextAlign::Left,
                );
            });
    }
}

pub(crate) fn paint(
    id: NodeId,
    bounds: Box2,
    s: &CanvasSnapshot,
    selected: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(node) = s.document.nodes().get(id) else {
        return false;
    };
    let Some(spec) = panel(node.kind) else {
        return false;
    };
    let scale = s.camera.scale.to_f32();
    let theme = &cx.theme().colors;
    let (bg, ink, muted, border, well) = (
        theme.background,
        theme.foreground,
        theme.muted_foreground,
        theme.border,
        theme.muted,
    );
    let accent: Hsla = gpui_kit::rgb(0x4384da).into();
    let approved: Hsla = gpui_kit::rgb(0x238c73).into();
    let folded = node.flags.contains(NodeFlags::COLLAPSED);
    window.paint_quad(
        fill(bounds, bg)
            .corner_radii(px(12. * scale))
            .border_widths(px(if selected { 2. } else { 1. }))
            .border_color(if selected { accent } else { border }),
    );
    let mut p = Painter {
        bounds,
        scale,
        window,
        cx,
    };
    let ui = crate::i18n::ui();
    let w = node.transform.size.width.to_f64();
    p.block(rect(16., 15., 9., 9.), accent, 4.5);
    let title = string(node, "name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ui.card(spec.title));
    p.text(
        rect(32., 0., w - 80., 39.),
        title,
        15.,
        ink,
        TextAlign::Left,
    );
    p.text(
        spec.fold(w),
        if folded { "＋" } else { "−" },
        19.,
        muted,
        TextAlign::Center,
    );
    if folded {
        return true;
    }
    for (row, r) in spec.fitted_rows(node.transform.size) {
        let x = r.min().x.to_f64();
        let y = r.min().y.to_f64();
        let width = r.size.width.to_f64();
        let inset = rect(x + 10., y, width - 20., 34.);
        match row {
            Row::Group { .. } => unreachable!("groups are flattened by fitted_rows"),
            Row::Preview {
                inputs, framing, ..
            } => {
                p.preview(id, node, &s.document, r, inputs, framing(node));
                let button = super::paste_button(r);
                p.block(button, gpui_kit::black().alpha(0.55), 5.);
                p.text(
                    button,
                    crate::i18n::ui().paste_image,
                    12.,
                    gpui_kit::white(),
                    TextAlign::Center,
                );
            }
            Row::Text {
                key,
                placeholder,
                lines,
            } => {
                let text = string(node, key).filter(|v| !v.is_empty());
                p.block(r, well, 6.);
                let color = if text.is_some() { ink } else { muted };
                let value = text.unwrap_or_else(|| ui.card(placeholder));
                if lines > 1 {
                    p.paragraph(
                        rect(x + 10., y + 9., width - 20., lines as f64 * 20.),
                        value,
                        lines,
                        color,
                    );
                } else {
                    p.text(inset, value, 13., color, TextAlign::Left);
                }
            }
            Row::Number(n) => {
                let parts = super::number::parts(r);
                let sliding = s
                    .slider
                    .filter(|drag| drag.id == id && drag.number.key == n.key);
                let value = sliding.map_or_else(|| n.read(node), |drag| drag.value);
                p.text(
                    rect(x + 8., y, width - 160., 34.),
                    ui.card(n.label),
                    13.,
                    ink,
                    TextAlign::Left,
                );
                for (button, label, enabled) in [
                    (parts.minus, "−", value > n.min),
                    (parts.plus, "+", value < n.max),
                ] {
                    p.block(button, well, 6.);
                    p.text(
                        button,
                        label,
                        17.,
                        if enabled { ink } else { muted.alpha(0.45) },
                        TextAlign::Center,
                    );
                }
                p.block(
                    parts.input,
                    if sliding.is_some() {
                        accent.alpha(0.18)
                    } else {
                        well
                    },
                    6.,
                );
                p.text(parts.input, &n.format(value), 14., ink, TextAlign::Center);
                if n.slider {
                    let start = parts.track.min().x.to_f64();
                    let center = parts.track.center().y.to_f64();
                    let length = parts.track.size.width.to_f64();
                    let filled = length * n.ratio(value);
                    p.block(rect(start, center - 2., length, 4.), muted.alpha(0.4), 2.);
                    if filled > 0. {
                        p.block(rect(start, center - 2., filled, 4.), accent, 2.);
                    }
                    let radius = if sliding.is_some() { 8. } else { 6. };
                    p.block(
                        rect(
                            start + filled - radius,
                            center - radius,
                            radius * 2.,
                            radius * 2.,
                        ),
                        accent,
                        radius as f32,
                    );
                }
            }
            Row::Choice { key, label, items } => {
                p.block(r, well, 6.);
                p.text(inset, ui.card(label), 13., muted, TextAlign::Left);
                let text =
                    string(node, key).unwrap_or_else(|| items.first().copied().unwrap_or_default());
                p.text(
                    inset,
                    &format!("{}   ▾", ui.card(text)),
                    13.,
                    ink,
                    TextAlign::Right,
                );
            }
            Row::Toggle { key, label } => {
                let on = node
                    .attributes
                    .get(key)
                    .and_then(AttrValue::as_bool)
                    .unwrap_or(false);
                p.text(inset, ui.card(label), 13., ink, TextAlign::Left);
                p.block(
                    rect(x + width - 45., y + 7., 36., 20.),
                    if on { approved } else { muted.alpha(0.55) },
                    10.,
                );
                p.block(
                    rect(x + width - if on { 27. } else { 43. }, y + 9., 16., 16.),
                    gpui_kit::white(),
                    8.,
                );
            }
            Row::Button { label, .. } => {
                p.block(r, accent.alpha(0.14), 6.);
                p.text(r, ui.card(label), 13., ink, TextAlign::Center);
            }
        }
    }
    if let Some((owner, key)) = s.card_menu
        && owner == id
    {
        for (text, r) in spec.options(key, node.transform.size) {
            let hovered = r
                .translate(pg_model::Point2D::ORIGIN.vector_to(node.transform.position))
                .contains(s.cursor);
            p.block(r, bg, 0.);
            p.block(r, if hovered { accent.alpha(0.22) } else { well }, 0.);
            p.text(r, ui.card(text), 13., ink, TextAlign::Center);
        }
    }
    true
}
