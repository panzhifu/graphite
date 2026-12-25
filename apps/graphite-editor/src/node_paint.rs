use super::canvas_view::TEXT_PADDING;
use gpui_kit::{
    App, Bounds, PathBuilder, Pixels, SharedString, TextAlign, TextRun, Window,
    component::ActiveTheme, fill, point, px,
};
use pg_model::Document;
use std::sync::Arc;
fn color_to_hsla(color: &pg_model::Color) -> gpui_kit::Hsla {
    gpui_kit::hsla(
        color.r as f32 / 255.0,
        color.g as f32 / 255.0,
        color.b as f32 / 255.0,
        color.a as f32 / 255.0,
    )
}

/// Draw one node according to its descriptor.
pub(super) fn paint_node(
    descriptor: &pg_model::RenderDescriptor,
    node: Option<&pg_model::Node>,
    bounds: Bounds<Pixels>,
    document: &Document,
    scale: f32,
    window: &mut Window,
    cx: &mut App,
) {
    const FALLBACK: gpui_kit::Hsla = gpui_kit::hsla(0.25, 0.45, 0.7, 1.0);

    let unstyled = node.is_some_and(|n| n.attributes.get(pg_model::STYLE_KEY).is_none());
    let dark = cx.theme().mode.is_dark();
    match descriptor {
        pg_model::RenderDescriptor::Rect {
            corner_radius,
            fill: fill_color,
            stroke,
        } => {
            if unstyled
                && node.is_some_and(|n| n.kind.get().as_u128() == crate::node_registry::COMPOSITE)
            {
                let tint: gpui_kit::Hsla =
                    gpui_kit::rgb(if dark { 0x83abfa } else { 0x4778d9 }).into();
                let bg = cx
                    .theme()
                    .background
                    .blend(tint.alpha(if dark { 0.2 } else { 0.1 }));
                window.paint_quad(
                    fill(bounds, bg)
                        .corner_radii(px(10. * scale))
                        .border_color(tint.alpha(0.56))
                        .border_widths(px(1.25)),
                );
                return;
            }
            let background = fill_color.as_ref().map(color_to_hsla).unwrap_or(FALLBACK);
            let mut shape = fill(bounds, background);
            if *corner_radius > 0 {
                let radius = px(*corner_radius as f32 * scale);
                shape = shape.corner_radii(radius);
            }
            if let Some(outline) = stroke {
                shape = shape
                    .border_widths(px(outline.width.max(0) as f32))
                    .border_color(color_to_hsla(&outline.color));
            }
            window.paint_quad(shape);
        }
        pg_model::RenderDescriptor::Ellipse {
            fill: fill_color,
            stroke,
        } => {
            let center = point(
                bounds.origin.x + bounds.size.width / 2.0,
                bounds.origin.y + bounds.size.height / 2.0,
            );
            let radii = point(bounds.size.width / 2.0, bounds.size.height / 2.0);
            let tint: gpui_kit::Hsla = gpui_kit::rgb(if dark { 0xc09bf9 } else { 0x9460d7 }).into();
            let background = if unstyled {
                cx.theme().background.blend(tint.alpha(0.15))
            } else {
                fill_color.as_ref().map(color_to_hsla).unwrap_or(FALLBACK)
            };
            let mut path = PathBuilder::fill();
            path.move_to(point(center.x + radii.x, center.y));
            path.arc_to(
                radii,
                px(0.0),
                true,
                true,
                point(center.x - radii.x, center.y),
            );
            path.arc_to(
                radii,
                px(0.0),
                true,
                true,
                point(center.x + radii.x, center.y),
            );
            path.close();
            if let Ok(path) = path.build() {
                window.paint_path(path, background);
            }
            if let Some(outline) = stroke {
                let mut border = PathBuilder::stroke(px(if unstyled {
                    1.25
                } else {
                    outline.width.max(0) as f32
                }));
                border.move_to(point(center.x + radii.x, center.y));
                border.arc_to(
                    radii,
                    px(0.0),
                    true,
                    true,
                    point(center.x - radii.x, center.y),
                );
                border.arc_to(
                    radii,
                    px(0.0),
                    true,
                    true,
                    point(center.x + radii.x, center.y),
                );
                border.close();
                if let Ok(path) = border.build() {
                    window.paint_path(
                        path,
                        if unstyled {
                            tint.alpha(0.62)
                        } else {
                            color_to_hsla(&outline.color)
                        },
                    );
                }
            }
        }
        pg_model::RenderDescriptor::Text { body, size, color } => {
            let text_style = window.text_style();
            let font_size = px(*size as f32 * scale);
            let run = TextRun {
                len: body.len(),
                font: text_style.font(),
                color: if node.is_some_and(|n| {
                    pg_model::NodeStyle::from_attributes(&n.attributes)
                        .is_none_or(|s| s.text_color.is_none())
                }) {
                    cx.theme().foreground
                } else {
                    color_to_hsla(color)
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let pad = px(TEXT_PADDING as f32 * scale);
            let width = (bounds.size.width - pad * 2.).max(px(1.));
            if let Ok(lines) = window.text_system().shape_text(
                SharedString::from(body.clone()),
                font_size,
                &[run],
                Some(width),
                None,
            ) {
                window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
                    let mut at = bounds.origin + point(pad, pad);
                    let line_height = font_size * 1.2;
                    for line in lines {
                        if at.y >= bounds.origin.y + bounds.size.height {
                            break;
                        }
                        let _ = line.paint(at, line_height, TextAlign::Left, None, window, cx);
                        at.y += line.size(line_height).height;
                    }
                });
            }
        }
        pg_model::RenderDescriptor::Image { asset_hash, mime } => {
            let decoded = asset_image(document, asset_hash, mime, window, cx);
            if let Some(render_image) = decoded {
                let corners = gpui_kit::Corners::default();
                let fitted = contain_image(bounds, render_image.size(0));
                let _ = window.paint_image(bounds, fitted, corners, render_image, 0, false);
            } else {
                // Missing or undecodable asset: keep a visible placeholder.
                paint_missing_placeholder(bounds, window, cx);
                let title = crate::i18n::ui().double_click_image;
                let run = TextRun {
                    len: title.len(),
                    font: window.text_style().font(),
                    color: cx.theme().foreground,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(title),
                    px(12.),
                    &[run],
                    None,
                );
                if bounds.size.width > line.width() && bounds.size.height > px(18.) {
                    let at = bounds.origin
                        + point(
                            (bounds.size.width - line.width()) / 2.,
                            (bounds.size.height - px(16.)) / 2.,
                        );
                    let _ = line.paint(at, px(16.), TextAlign::Left, None, window, cx);
                } else {
                    paint_media_badge(bounds, "+", window, cx);
                }
            }
        }
        pg_model::RenderDescriptor::Video {
            asset_hash,
            mime: _,
            poster_hash,
        } => {
            let poster = if poster_hash.is_empty() {
                None
            } else {
                asset_image(document, poster_hash, "image/png", window, cx)
            };
            if let Some(render_image) = poster {
                let corners = gpui_kit::Corners::default();
                let fitted = contain_image(bounds, render_image.size(0));
                let _ = window.paint_image(bounds, fitted, corners, render_image, 0, false);
            }
            if document.assets().get_by_hash(asset_hash).is_none() {
                paint_missing_placeholder(bounds, window, cx);
            }
            paint_media_badge(bounds, "▶", window, cx);
        }
        pg_model::RenderDescriptor::Audio {
            asset_hash,
            mime: _,
        } => {
            if document.assets().get_by_hash(asset_hash).is_none() {
                paint_missing_placeholder(bounds, window, cx);
            }
            paint_media_badge(bounds, "♫", window, cx);
        }
        pg_model::RenderDescriptor::Group { .. } | pg_model::RenderDescriptor::Hidden => {}
    }
}

pub(super) fn shape_text(doc: &Document, id: pg_model::NodeId, node: &pg_model::Node) -> String {
    doc.text_buffer(id)
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            node.attributes
                .get("label")
                .and_then(pg_model::AttrValue::as_str)
                .unwrap_or_default()
                .to_owned()
        })
}

pub(super) fn paint_label(
    label: String,
    bounds: Bounds<Pixels>,
    scale: f32,
    size: i32,
    color: Option<pg_model::Color>,
    window: &mut Window,
    cx: &mut App,
) {
    let font_size = px(size as f32 * scale);
    let run = TextRun {
        len: label.len(),
        font: window.text_style().font(),
        color: color
            .as_ref()
            .map(color_to_hsla)
            .unwrap_or(cx.theme().foreground),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let pad = px(TEXT_PADDING as f32 * scale);
    let width = (bounds.size.width - pad * 2.).max(px(1.));
    if let Ok(lines) = window.text_system().shape_text(
        SharedString::from(label),
        font_size,
        &[run],
        Some(width),
        None,
    ) {
        window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
            let line_height = font_size * 1.2;
            let total_height = lines
                .iter()
                .map(|line| line.size(line_height).height)
                .sum::<Pixels>();
            let mut at =
                bounds.origin + point(pad, (bounds.size.height - total_height).max(px(0.)) / 2.0);
            for line in lines {
                if at.y >= bounds.origin.y + bounds.size.height {
                    break;
                }
                let _ = line.paint(at, line_height, TextAlign::Center, None, window, cx);
                at.y += line.size(line_height).height;
            }
        });
    }
}

pub(super) fn paint_media_badge(
    bounds: Bounds<Pixels>,
    glyph: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let center = point(
        bounds.origin.x + bounds.size.width / 2.0,
        bounds.origin.y + bounds.size.height / 2.0,
    );
    let style = window.text_style();
    let diameter = bounds.size.width.min(bounds.size.height).min(px(42.));
    let size = diameter * 0.48;
    let half = diameter * 0.5;
    window.paint_quad(
        fill(
            Bounds::new(
                center - point(half, half),
                gpui_kit::size(diameter, diameter),
            ),
            gpui_kit::rgb(0x4269cc),
        )
        .corner_radii(half),
    );
    let run = TextRun {
        len: glyph.len(),
        font: style.font(),
        color: gpui_kit::white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(SharedString::from(glyph.to_owned()), size, &[run], None);
    let _ = line.paint(
        center - point(half, size * 0.6),
        size * 1.2,
        TextAlign::Center,
        Some(diameter),
        window,
        cx,
    );
}

fn paint_missing_placeholder(bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let theme = cx.theme();
    window.paint_quad(
        fill(bounds, theme.muted)
            .corner_radii(px(10.))
            .border_widths(px(1.))
            .border_color(theme.border),
    );
}

pub(super) fn asset_image(
    doc: &Document,
    hash: &str,
    mime: &str,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<gpui_kit::RenderImage>> {
    let bytes = doc.assets().get_by_hash(hash)?;
    let format = gpui_kit::ImageFormat::from_mime_type(mime)?;
    Arc::new(gpui_kit::Image::from_bytes(format, bytes.to_vec())).get_render_image(window, cx)
}

pub(crate) fn contain_image(
    area: Bounds<Pixels>,
    natural: gpui_kit::Size<gpui_kit::DevicePixels>,
) -> Bounds<Pixels> {
    let w = (natural.width.0 as f32).max(1.);
    let h = (natural.height.0 as f32).max(1.);
    let scale = (area.size.width.as_f32() / w).min(area.size.height.as_f32() / h);
    let fitted = gpui_kit::size(px(w * scale), px(h * scale));
    let origin = area.origin
        + point(
            (area.size.width - fitted.width) * 0.5,
            (area.size.height - fitted.height) * 0.5,
        );
    Bounds::new(origin, fitted)
}

pub(super) fn paint_preview(
    rect: pg_model::Rect,
    shape: &pg_model::RenderDescriptor,
    bounds: Bounds<Pixels>,
    snapshot: &crate::canvas_view::CanvasSnapshot,
    viewport: pg_model::Size2D,
    window: &mut Window,
    cx: &mut App,
) {
    let pos = snapshot.camera.world_to_screen(rect.origin, viewport);
    let scale = snapshot.camera.scale.to_f32();
    let area = Bounds::new(
        bounds.origin + point(px(pos.x.to_f32()), px(pos.y.to_f32())),
        gpui_kit::size(
            px(rect.size.width.to_f32() * scale),
            px(rect.size.height.to_f32() * scale),
        ),
    );
    paint_node(shape, None, area, &snapshot.document, scale, window, cx);
}
