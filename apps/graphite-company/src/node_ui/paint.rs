mod company;

use super::{FORMULA_KEY, MIN_SCALE, Row, cell_text, panel, rect, string};
use crate::canvas_view::CanvasSnapshot;
use gpui_kit::{
    App, Bounds, ContentMask, Hsla, Pixels, SharedString, TextAlign, TextRun, Window,
    component::ActiveTheme, fill, point, px, size,
};
use graphite_company_model::CompanyContent;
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
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(node) = s.document.nodes().get(id) else {
        return false;
    };
    let Some(spec) = panel(node) else {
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
    let dark = cx.theme().mode.is_dark();
    let accent: Hsla = gpui_kit::rgb(if dark { 0x92afff } else { 0x395fc5 }).into();
    let bg = bg.blend(ink.alpha(if dark { 0.045 } else { 0.008 }));
    let well = bg.blend(well.alpha(0.74));
    let border = border.blend(ink.alpha(0.06));
    let approved: Hsla = gpui_kit::rgb(0x238c73).into();
    let folded = node.flags.contains(NodeFlags::COLLAPSED);
    if scale > 0.35 {
        window.paint_drop_shadows(
            bounds,
            px(12. * scale).into(),
            &[gpui_kit::BoxShadow {
                color: gpui_kit::black().alpha(if dark { 0.28 } else { 0.10 }),
                offset: point(px(0.), px(3. * scale)),
                blur_radius: px(12. * scale),
                spread_radius: px(-2. * scale),
                inset: false,
            }],
        );
    }
    window.paint_quad(
        fill(bounds, bg)
            .corner_radii(px(12. * scale))
            .border_widths(px(1.))
            .border_color(border),
    );
    let mut p = Painter {
        bounds,
        scale,
        window,
        cx,
    };

    let w = node.transform.size.width.to_f64();
    p.block(rect(12., 9., 22., 22.), accent.alpha(0.14), 6.);
    for (y, width) in [(15., 11.), (19., 11.), (23., 7.)] {
        p.block(rect(17.5, y, width, 1.6), accent, 0.8);
    }
    if !folded {
        p.block(rect(14., 39., w - 28., 1.), border, 0.);
    }
    let title = string(node, "name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| super::note::label(spec.title));
    p.text(
        rect(42., 0., w - 90., 39.),
        title,
        15.,
        ink,
        TextAlign::Left,
    );
    p.block(rect(w - 41., 8., 22., 22.), well, 6.);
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
    match CompanyContent::read(node) {
        Ok(CompanyContent::Employee(_)) => {
            p.employee(id, node, &s.document);
            return true;
        }
        Ok(data @ (CompanyContent::Reference(_) | CompanyContent::Organization(_))) => {
            let label = if data.employee_id().is_some() {
                "员工引用"
            } else {
                "组织"
            };
            p.text(
                rect(14., 48., w - 28., 25.),
                label,
                13.,
                muted,
                TextAlign::Left,
            );
            p.text(
                rect(14., 78., w - 28., 30.),
                data.title(),
                15.,
                ink,
                TextAlign::Left,
            );
            return true;
        }
        Ok(CompanyContent::Task(_)) => {
            p.task(node);
            return true;
        }
        Ok(CompanyContent::Document(_)) => {
            p.document(node);
            return true;
        }
        _ => {}
    }
    for cell in spec.cells(id, node.transform.size, &s.card_view) {
        let clip = p.screen(cell.clip);
        p.window
            .with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                let mut painter = Painter {
                    bounds,
                    scale,
                    window,
                    cx: p.cx,
                };
                let p = &mut painter;
                let row = cell.row;
                let r = cell.bounds;
                let x = r.min().x.to_f64();
                let y = r.min().y.to_f64();
                let width = r.size.width.to_f64();
                let inset = rect(x + 10., y, (width - 20.).max(0.), 34.);
                match row {
                    Row::Group { .. }
                    | Row::Grid { .. }
                    | Row::Stack(_)
                    | Row::Column { .. }
                    | Row::Container { .. }
                    | Row::Spacer(_) => unreachable!("container emitted as a leaf"),
                    Row::Divider => p.block(r, border, 0.),
                    Row::Section { key, label, .. } => {
                        p.block(r, well, 5.);
                        let marker = if s.card_view.get(id, key) == 0 {
                            "▾"
                        } else {
                            "▸"
                        };
                        p.text(
                            inset,
                            &format!("{marker}  {}", super::note::label(label)),
                            13.,
                            ink,
                            TextAlign::Left,
                        );
                    }
                    Row::Tabs { key, pages } => {
                        let active = s.card_view.get(id, key);
                        let col = width / pages.len().max(1) as f64;
                        p.block(r, well, 6.);
                        for (index, (label, _)) in pages.iter().enumerate() {
                            let tab = rect(x + index as f64 * col + 2., y + 2., col - 4., 28.);
                            if index == active {
                                p.block(tab, bg, 5.);
                                p.block(
                                    rect(tab.min().x.to_f64() + col * 0.33, y + 28., col * 0.3, 2.),
                                    accent,
                                    1.,
                                );
                            }
                            p.text(
                                tab,
                                super::note::label(label),
                                13.,
                                if index == active { accent } else { muted },
                                TextAlign::Center,
                            );
                        }
                    }
                    Row::ScrollArea { key, .. } => {
                        if cell.range > 0 {
                            let height = r.size.height.to_f64();
                            let total = cell.range as f64 + height;
                            let thumb = (height * height / total).max(14.).min(height);
                            let offset =
                                s.card_view.get(id, key).min(cell.range) as f64 / cell.range as f64;
                            p.block(rect(x + width - 5., y, 4., height), well, 2.);
                            p.block(
                                rect(x + width - 5., y + offset * (height - thumb), 4., thumb),
                                muted.alpha(0.65),
                                2.,
                            );
                        }
                    }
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
                    Row::BlockStrip => {
                        let doc = &s.document;
                        let blocks = super::block_tiles(node);
                        for (index, block) in blocks.iter().enumerate() {
                            let tile = super::block_tile(r, index);
                            match block.kind {
                                graphite_notes::BlockKind::Code => {
                                    p.block(
                                        tile,
                                        bg.blend(ink.alpha(if dark { 0.12 } else { 0.05 })),
                                        7.,
                                    );
                                    if block.text.is_empty() {
                                        p.text(
                                            rect(
                                                tile.min().x.to_f64() + 10.,
                                                tile.min().y.to_f64() + 4.,
                                                tile.size.width.to_f64() - 36.,
                                                tile.size.height.to_f64() - 8.,
                                            ),
                                            "输入代码…",
                                            12.,
                                            muted,
                                            TextAlign::Left,
                                        );
                                    } else {
                                        p.paragraph(
                                            rect(
                                                tile.min().x.to_f64() + 10.,
                                                tile.min().y.to_f64() + 6.,
                                                tile.size.width.to_f64() - 36.,
                                                tile.size.height.to_f64() - 12.,
                                            ),
                                            &block.text,
                                            3,
                                            ink,
                                        );
                                    }
                                }
                                graphite_notes::BlockKind::Image => {
                                    let missing = block.asset.as_ref().is_some_and(|asset| {
                                        doc.assets().get_by_hash(&asset.hash).is_none()
                                    });
                                    let asset = block.asset.as_ref().filter(|_| !missing);
                                    let image = asset.and_then(|asset| {
                                        crate::node_paint::asset_image(
                                            doc,
                                            &asset.hash,
                                            &asset.mime,
                                            p.window,
                                            p.cx,
                                        )
                                    });
                                    if let Some(image) = image {
                                        let area = p.screen(tile);
                                        let fitted =
                                            crate::node_paint::contain_image(area, image.size(0));
                                        let _ = p.window.paint_image(
                                            area,
                                            fitted,
                                            gpui_kit::Corners::default(),
                                            image,
                                            0,
                                            false,
                                        );
                                    } else {
                                        p.block(tile, well, 7.);
                                        p.text(
                                            tile,
                                            crate::i18n::ui().image_missing,
                                            12.,
                                            muted,
                                            TextAlign::Center,
                                        );
                                    }
                                }
                                kind => {
                                    let missing = block.asset.as_ref().is_some_and(|asset| {
                                        doc.assets().get_by_hash(&asset.hash).is_none()
                                    });
                                    p.block(
                                        tile,
                                        if missing {
                                            well
                                        } else {
                                            gpui_kit::rgb(0x1d2733).into()
                                        },
                                        7.,
                                    );
                                    let glyph = if kind == graphite_notes::BlockKind::Video {
                                        "▶"
                                    } else {
                                        "♫"
                                    };
                                    crate::node_paint::paint_media_badge(
                                        p.screen(tile),
                                        glyph,
                                        p.window,
                                        p.cx,
                                    );
                                }
                            }
                            let button = super::tile_remove(r, index);
                            p.block(button, gpui_kit::black().alpha(0.55), 5.);
                            p.text(button, "×", 13., gpui_kit::white(), TextAlign::Center);
                        }
                    }
                    Row::Text {
                        key,
                        placeholder,
                        lines,
                    } => {
                        let cell = cell_text(node, key);
                        let text = (!cell.is_empty()).then_some(cell.as_str());
                        p.block(r, well, 6.);
                        let color = if text.is_some() { ink } else { muted };
                        let value = text.unwrap_or_else(|| super::note::label(placeholder));
                        let formula = if key == FORMULA_KEY && text.is_some() {
                            crate::formula::render(value, 15., p.window.scale_factor(), color)
                                .filter(|rendered| {
                                    rendered.width <= width as f32 - 20.
                                        && rendered.height <= lines as f32 * 20.
                                })
                        } else {
                            None
                        };
                        if let Some(rendered) = formula {
                            let boxed =
                                p.screen(rect(x + 10., y + 9., width - 20., lines as f64 * 20.));
                            let target = gpui_kit::Bounds::new(
                                boxed.origin,
                                gpui_kit::size(
                                    gpui_kit::px(rendered.width * p.scale),
                                    gpui_kit::px(rendered.height * p.scale),
                                ),
                            );
                            let _ = p.window.paint_image(
                                boxed,
                                target,
                                gpui_kit::Corners::default(),
                                rendered.image,
                                0,
                                false,
                            );
                        } else if lines > 1 {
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
                            if width < 208. {
                                rect(x, y, width, 19.)
                            } else {
                                rect(x + 8., y, width - 160., 34.)
                            },
                            super::note::label(n.label),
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
                        let label_width = if width >= 148. { width * 0.4 } else { 0. };
                        if label_width > 0. {
                            p.text(
                                rect(x + 6., y, label_width - 6., 34.),
                                super::note::label(label),
                                12.,
                                muted,
                                TextAlign::Left,
                            );
                        }
                        let value = cell_text(node, key);
                        let text = if value.is_empty() {
                            items.first().copied().unwrap_or_default()
                        } else {
                            &value
                        };
                        p.text(
                            rect(x + label_width, y, width - label_width - 7., 34.),
                            &format!("{}   ▾", super::note::label(text)),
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
                        p.text(
                            rect(x + 4., y, (width - 51.).max(1.), 34.),
                            super::note::label(label),
                            12.,
                            ink,
                            TextAlign::Left,
                        );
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
                        p.block(r, accent.alpha(0.12), 8.);
                        p.text(r, super::note::label(label), 13., accent, TextAlign::Center);
                    }
                }
            });
    }
    true
}

/// Menus are painted over every node, including ports and handles. The same
/// viewport-aware rectangles are used to consume presses before canvas tools.
pub(crate) fn paint_menu(
    bounds: Box2,
    s: &CanvasSnapshot,
    viewport: pg_model::Size2D,
    window: &mut Window,
    cx: &mut App,
) {
    let Some((id, key)) = s.card_menu else {
        return;
    };
    if s.document.visibility().hidden.contains(&id) {
        return;
    }
    let Some(node) = s.document.nodes().get(id) else {
        return;
    };
    let Some(spec) = panel(node) else {
        return;
    };
    let Some(world) = s.document.spatial().bounds_of(id).map(|b| b.rect) else {
        return;
    };
    let view = s
        .camera
        .visible_world_rect(viewport)
        .translate(world.origin.vector_to(pg_model::Point2D::ORIGIN));
    let pos = s.camera.world_to_screen(world.origin, viewport);
    let mut p = Painter {
        bounds: Bounds::new(
            bounds.origin + point(px(pos.x.to_f32()), px(pos.y.to_f32())),
            bounds.size,
        ),
        scale: s.camera.scale.to_f32(),
        window,
        cx,
    };
    let (bg, ink, muted, accent) = (
        p.cx.theme().background,
        p.cx.theme().foreground,
        p.cx.theme().muted,
        p.cx.theme().accent,
    );
    for (text, r) in spec.menu(id, key, node.transform.size, &s.card_view, Some(view)) {
        let hovered = r
            .translate(pg_model::Point2D::ORIGIN.vector_to(world.origin))
            .contains(s.cursor);
        p.block(r, bg, 0.);
        p.block(r, if hovered { accent.alpha(0.22) } else { muted }, 0.);
        p.text(r, super::note::label(text), 13., ink, TextAlign::Center);
    }
}
