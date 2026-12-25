use std::{collections::BTreeMap, sync::Arc};

use gpui_kit::{SharedString, TextRun, Window, px};
use pg_interaction::wires::WireLayout;
use pg_model::{Document, Fixed, NodeId, Transform2D};

use crate::app_state::AppState;

/// Text metrics used for auto-sizing nodes (matches the built-in text plugin).
pub(crate) const TEXT_PADDING: f64 = 10.0;
const MIN_NODE_SIZE: (f64, f64) = (40.0, 28.0);

#[derive(Default)]
pub(super) struct LayoutCache {
    text_metrics: BTreeMap<(String, i32), (f64, f64)>,
    derived: Option<DerivedLayout>,
}

struct DerivedLayout {
    layout: Arc<Document>,
    wires: Arc<WireLayout>,
    language: crate::i18n::Language,
    font_size: i32,
    scale: Fixed,
    resizing: Option<NodeId>,
    preview: BTreeMap<NodeId, Transform2D>,
}

impl DerivedLayout {
    fn matches(&self, state: &AppState) -> bool {
        self.layout.id == state.engine.document().id
            && self.layout.state_version() == state.engine.state_version()
            && self.language == crate::i18n::current()
            && self.font_size == state.font.size()
            && self.scale == state.camera.scale
            && self.resizing == state.resize.as_ref().map(|drag| drag.id)
            && self.preview == state.preview_transforms
    }
}

impl LayoutCache {
    pub(super) fn get(
        &mut self,
        state: &AppState,
        mut measure: impl FnMut(&str, i32) -> (f64, f64),
    ) -> (Arc<Document>, Arc<WireLayout>) {
        if let Some(cached) = &self.derived
            && cached.matches(state)
        {
            return (Arc::clone(&cached.layout), Arc::clone(&cached.wires));
        }
        let layout = Arc::new(canvas_layout(state, |text, font_size| {
            *self
                .text_metrics
                .entry((text.to_owned(), font_size))
                .or_insert_with(|| measure(text, font_size))
        }));
        let wires = Arc::new(WireLayout::new(&layout, state.camera.scale));
        self.derived = Some(DerivedLayout {
            layout: Arc::clone(&layout),
            wires: Arc::clone(&wires),
            language: crate::i18n::current(),
            font_size: state.font.size(),
            scale: state.camera.scale,
            resizing: state.resize.as_ref().map(|drag| drag.id),
            preview: state.preview_transforms.clone(),
        });
        (layout, wires)
    }
}

pub(crate) fn measure_text(window: &Window, text: &str, font_size: i32) -> (f64, f64) {
    let font_size = px(font_size as f32);
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: gpui_kit::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        font_size,
        &[run],
        None,
    );
    (line.width().as_f32() as f64, font_size.as_f32() as f64)
}

pub(crate) fn auto_size(
    font: &crate::seed::CanvasFont,
    doc: &Document,
    id: NodeId,
    node: &pg_model::Node,
    measure: &mut impl FnMut(&str, i32) -> (f64, f64),
) -> pg_model::Size2D {
    // Panel nodes (including the composite media strip) share one sizing
    // path with the manual-resize branch.
    if let Some(size) = crate::node_ui::size_for(node) {
        return node.port_layout_size(size);
    }
    if graphite_notes::is_note(node.kind)
        || matches!(
            node.kind,
            graphite_company_model::DISPLAY_CARD | graphite_company_model::TEXT_CARD
        )
    {
        return node.transform.size;
    }
    let mut text = doc.text_of(id);
    if text.is_empty()
        && let Some(pg_model::AttrValue::Str(label)) = node.attributes.get("label")
    {
        text.clone_from(label);
    }
    let size = font.resolve(&pg_model::resolve_style_from_attributes(&node.attributes));
    let (w, h) = text
        .split('\n')
        .map(|line| measure(line, size))
        .fold((0_f64, 0_f64), |(width, height), (w, h)| {
            (width.max(w), height + h)
        });
    node.port_layout_size(text_box_size(w, h))
}

pub(crate) fn text_box_size(w: f64, h: f64) -> pg_model::Size2D {
    pg_model::Size2D::from_f64(
        (w + 2. * TEXT_PADDING).max(MIN_NODE_SIZE.0),
        (h * 1.2 + 2. * TEXT_PADDING).max(MIN_NODE_SIZE.1),
    )
}

pub(crate) fn canvas_layout(
    state: &AppState,
    mut measure: impl FnMut(&str, i32) -> (f64, f64),
) -> Document {
    let mut layout = state.engine.document().clone();
    for (key, node) in state.engine.nodes().iter() {
        let id = NodeId::from_u128(*key);
        let mut t = state
            .preview_transforms
            .get(&id)
            .copied()
            .unwrap_or(node.transform);
        if !state.preview_transforms.contains_key(&id)
            || state.resize.as_ref().is_none_or(|drag| drag.id != id)
        {
            t.size = match node.size_adjust {
                pg_model::SizeAdjust::Auto => {
                    auto_size(&state.font, &state.engine, id, node, &mut measure)
                }
                pg_model::SizeAdjust::Manual => crate::node_ui::size_for(node)
                    .unwrap_or_else(|| crate::node_ui::manual_size(node, t.size)),
            };
        }
        if t != node.transform {
            layout.preview_transform(id, t);
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{KindId, Point2D};

    #[test]
    fn cached_layout_follows_tab_changes_zoom_previews_and_undo() {
        let mut state = crate::app_state::tests::test_state();
        let mut cache = LayoutCache::default();
        let mut layout = |state: &AppState| cache.get(state, |_, _| (0., 18.));
        let (first, _) = layout(&state);
        state.new_tab();
        assert_eq!(first.change_count(), state.engine.change_count());
        assert_eq!(layout(&state).0.id, state.engine.document().id);

        let id = state.create_kind_at(
            KindId::from_u128(crate::node_registry::IMAGE),
            Point2D::ORIGIN,
        );
        let (created, wires) = layout(&state);
        state.camera.center = Point2D::from_f64(10., 30.);
        assert!(Arc::ptr_eq(&created, &layout(&state).0));
        state.zoom(2.);
        assert!(!Arc::ptr_eq(&wires, &layout(&state).1));
        let preview = Transform2D::at(50., 70., 160., 100.);
        state.preview_transforms.insert(id, preview);
        assert_eq!(layout(&state).0.nodes().get(id).unwrap().transform, preview);
        state.cancel_drag();
        assert_ne!(layout(&state).0.nodes().get(id).unwrap().transform, preview);
        assert!(state.undo());
        assert!(!layout(&state).0.nodes().contains(id));
        assert!(state.redo());
        assert!(layout(&state).0.nodes().contains(id));
    }

    #[test]
    fn font_changes_refresh_metrics_wires_and_rendering_across_panes() {
        use pg_model::{AttrValue, AttributeTarget, NodeStyle, ResolvedCommand};
        let mut state = crate::app_state::tests::test_state();
        let kind = KindId::from_u128(crate::node_registry::IMAGE);
        let plain = state.create_node(kind, Transform2D::at(0., 0., 160., 100.), Some("hello"));
        let styled =
            state.create_node(kind, Transform2D::at(300., 100., 160., 100.), Some("hello"));
        let style = NodeStyle {
            font_size: Some(20),
            ..Default::default()
        };
        state.submit_payload(ResolvedCommand::SetAttribute {
            target: AttributeTarget::Node(styled),
            key: pg_model::STYLE_KEY.into(),
            value: AttrValue::Str(style.to_json()),
        });
        let pane = state.fork_for_pane(pg_model::ActorId::from_u128(2));
        let mut cache = LayoutCache::default();
        let measure = |_: &str, size: i32| (f64::from(size) * 5., f64::from(size));
        let (before, wires) = cache.get(&pane, measure);
        let version = state.engine.state_version();
        state.configure_appearance(24);
        assert_eq!(version, state.engine.state_version());
        let (after, new_wires) = cache.get(&pane, measure);
        assert!(!Arc::ptr_eq(&wires, &new_wires));
        let tree = pg_model::build_render_tree(&after, pane.plugins());
        for (id, expected) in [(plain, 24), (styled, 20)] {
            assert!(tree.get(id).is_some());
            let size = after.nodes().get(id).unwrap().transform.size;
            assert_eq!(
                size,
                text_box_size(f64::from(expected) * 5., f64::from(expected))
            );
            assert_eq!(
                size != before.nodes().get(id).unwrap().transform.size,
                id == plain
            );
        }
        state.configure_appearance(14);
        let (restored, _) = cache.get(&pane, |_, _| panic!("metrics should be cached"));
        assert_eq!(
            restored.nodes().get(plain).unwrap().transform,
            before.nodes().get(plain).unwrap().transform
        );
    }
}
