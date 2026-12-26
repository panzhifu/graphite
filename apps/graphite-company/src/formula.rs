//! Cached LaTeX formula rasterization for composite note blocks.
//!
//! Rendering stays in the GPUI host; the document only stores the source text.
//! A bounded cache keyed by source, font size, DPR and color keeps panning and
//! repainting cheap. The RaTeX crates used here are GPU-agnostic, so they do
//! not pull in the legacy gpui-pre platform (and its Windows manifest).

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use gpui_kit::{Hsla, RenderImage};
use image::{Frame, RgbaImage};
use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_parser::parse;
use ratex_render::{RenderOptions, render_to_png};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    source: u64,
    font_size: u32,
    dpr: u32,
    color: u32,
}

#[derive(Clone)]
pub(crate) struct Rendered {
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
}

const MAX_ENTRIES: usize = 256;

/// Logical padding RaTeX leaves around the formula. Matches the value the
/// renderer uses so the logical size excludes only real glyph bounds.
const PAD: f32 = 8.0;

fn cache() -> &'static Mutex<HashMap<Key, Option<Rendered>>> {
    static CACHE: LazyLock<Mutex<HashMap<Key, Option<Rendered>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &CACHE
}

/// Rasterize `latex` for display. `None` means the source is invalid or was
/// rejected by the typesetter (the caller shows the raw source instead).
pub(crate) fn render(latex: &str, font_size: f32, dpr: f32, color: Hsla) -> Option<Rendered> {
    let c: gpui_kit::Rgba = color.into();
    let rgb = [
        (c.r * 255.0).round() as u8,
        (c.g * 255.0).round() as u8,
        (c.b * 255.0).round() as u8,
    ];
    let key = Key {
        source: {
            let mut hash = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(latex, &mut hash);
            std::hash::Hasher::finish(&hash)
        },
        font_size: font_size.round().max(1.) as u32,
        dpr: (dpr * 100.).round().max(1.) as u32,
        color: u32::from_le_bytes([rgb[0], rgb[1], rgb[2], 0]),
    };
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    let result = rasterize(latex, font_size, dpr, rgb);
    if cache.len() >= MAX_ENTRIES {
        cache.clear();
    }
    cache.insert(key, result.clone());
    result
}

/// LaTeX -> RaTeX layout -> PNG raster -> transparent, recolored GPUI image.
/// RaTeX renders black glyphs on opaque white; darkness becomes glyph alpha
/// and the requested text color is painted flat (no premultiplication).
fn rasterize(latex: &str, font_size: f32, dpr: f32, [r, g, b]: [u8; 3]) -> Option<Rendered> {
    let nodes = parse(latex).ok()?;
    let layout_box = layout(&nodes, &LayoutOptions::default());
    let display = to_display_list(&layout_box);
    let options = RenderOptions {
        font_size,
        padding: PAD,
        device_pixel_ratio: dpr,
        ..Default::default()
    };
    let png = render_to_png(&display, &options).ok()?;
    let rgba = image::load_from_memory(&png).ok()?.into_rgba8();
    let (width, height) = rgba.dimensions();
    let image = recolor_formula(rgba, [r, g, b]);
    Some(Rendered {
        image: Arc::new(RenderImage::new(vec![Frame::new(image)])),
        width: width as f32 / dpr,
        height: height as f32 / dpr,
    })
}

fn recolor_formula(image: RgbaImage, [r, g, b]: [u8; 3]) -> RgbaImage {
    let (width, height) = image.dimensions();
    let mut bytes = image.into_raw();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        let alpha = 255 - pixel[0];
        *pixel = [b, g, r, alpha];
    }
    RgbaImage::from_raw(width, height, bytes).expect("buffer dimensions preserved")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_formula_renders_with_positive_dimensions() {
        let rendered = render(r"\frac{1}{2}", 18., 1., gpui_kit::black()).expect("formula renders");
        assert!(rendered.width > 0.);
        assert!(rendered.height > 0.);
    }

    #[test]
    fn invalid_formula_returns_none() {
        assert!(render(r"\unknowncommand", 18., 1., gpui_kit::black()).is_none());
    }

    #[test]
    fn cache_key_includes_color() {
        let black = render(r"x", 18., 2., gpui_kit::black()).expect("formula renders");
        let white = render(r"x", 18., 2., gpui_kit::white()).expect("formula renders");
        assert_ne!(black.image.id, white.image.id);
        assert_eq!(black.width, white.width);
        assert_eq!(black.height, white.height);
    }

    #[test]
    fn high_dpr_produces_larger_raster() {
        let one = render(r"x^2", 18., 1., gpui_kit::black()).expect("formula renders");
        let two = render(r"x^2", 18., 2., gpui_kit::black()).expect("formula renders");
        let one_pixels = one.image.size(0).width.0 * one.image.size(0).height.0;
        let two_pixels = two.image.size(0).width.0 * two.image.size(0).height.0;
        assert!(two_pixels > one_pixels);
        // Logical size is derived by dividing the raster by DPR, so it stays
        // in the same ballpark (allowing for RaTeX's padding rounding).
        assert!(two.width > 0. && two.height > 0.);
    }
}
