//! Cached LaTeX formula rasterization for composite note blocks.
//!
//! Rendering stays in the GPUI host; the document only stores the source text.
//! A bounded cache keyed by source, font size and DPR keeps panning and
//! repainting cheap.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use gpui_kit::{Hsla, RenderImage};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    source: u64,
    font_size: u32,
    dpr: u32,
}

#[derive(Clone)]
pub(crate) struct Rendered {
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,
}

const MAX_ENTRIES: usize = 256;

fn cache() -> &'static Mutex<HashMap<Key, Option<Rendered>>> {
    static CACHE: LazyLock<Mutex<HashMap<Key, Option<Rendered>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    &CACHE
}

/// Rasterize `latex` for display. `None` means the source is invalid or was
/// rejected by the typesetter (the caller shows the raw source instead).
pub(crate) fn render(latex: &str, font_size: f32, dpr: f32, color: Hsla) -> Option<Rendered> {
    let key = Key {
        source: {
            let mut hash = std::hash::DefaultHasher::new();
            std::hash::Hash::hash(latex, &mut hash);
            std::hash::Hasher::finish(&hash)
        },
        font_size: font_size.round().max(1.) as u32,
        dpr: (dpr * 100.).round().max(1.) as u32,
    };
    let mut cache = cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    let result = ratex_gpui::render::render_latex(latex, font_size, dpr, color).map(|r| Rendered {
        image: r.image,
        width: r.width,
        height: r.height,
    });
    if cache.len() >= MAX_ENTRIES {
        cache.clear();
    }
    cache.insert(key, result.clone());
    result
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
}
