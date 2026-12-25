use super::{Hit, View};
use crate::{canvas_view::CanvasSnapshot, node_registry::NodeKindRegistry};
use gpui_kit::{App, Bounds, Pixels, Window, point, px, size};
use pg_canvas_ui::{
    node::{NodeRegistry, NodeUi, Presentation},
    paint::read_only_placeholder,
};
use pg_model::{Document, NodeId, PluginRegistry, Point2D, Size2D};
use std::sync::LazyLock;

type Paint = fn(NodeId, Bounds<Pixels>, &CanvasSnapshot, &mut Window, &mut App) -> bool;
type Press = fn(&Document, NodeId, Point2D, &View) -> Option<Hit>;
static PANELS: LazyLock<NodeRegistry<Paint, Press>> = LazyLock::new(|| {
    let mut registry = NodeRegistry::<Paint, Press>::default();
    for entry in NodeKindRegistry::all().filter(|entry| entry.panel().is_some()) {
        assert!(registry.register(
            entry.kind(),
            NodeUi {
                paint: super::paint::paint,
                press: super::press_panel
            }
        ));
    }
    registry
});
fn presentation(
    doc: &Document,
    id: NodeId,
    plugins: &PluginRegistry,
) -> Presentation<'static, Paint, Press> {
    let Some(node) = doc.nodes().get(id) else {
        return Presentation::ReadOnly;
    };
    let known = NodeKindRegistry::entry(node.kind).is_some()
        || plugins.node_type(node.kind).is_some()
        || plugins.kinds().contains(&node.kind);
    PANELS.presentation(node.kind, known)
}
pub(crate) fn read_only(doc: &Document, id: NodeId, plugins: &PluginRegistry) -> bool {
    matches!(presentation(doc, id, plugins), Presentation::ReadOnly)
}
pub(super) fn press(doc: &Document, at: Point2D, view: &View) -> Option<Hit> {
    PANELS.press(doc, at, |handler, id, local| handler(doc, id, local, view))
}
pub(crate) fn paint(
    id: NodeId,
    bounds: Bounds<Pixels>,
    s: &CanvasSnapshot,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    match presentation(&s.document, id, &s.plugins) {
        Presentation::Custom(ui) => (ui.paint)(id, bounds, s, window, cx),
        Presentation::Descriptor => false,
        Presentation::ReadOnly => {
            read_only_placeholder(bounds, "?  ·  🔒", window, cx);
            true
        }
    }
}
pub(crate) fn paint_missing(
    bounds: Bounds<Pixels>,
    s: &CanvasSnapshot,
    viewport: Size2D,
    tree: &pg_model::RenderTree,
    window: &mut Window,
    cx: &mut App,
) {
    for id in s.document.query_rect(s.camera.visible_world_rect(viewport)) {
        if !s.document.is_node_visible(id)
            || !read_only(&s.document, id, &s.plugins)
            || tree.get(id).is_some()
        {
            continue;
        }
        let Some(b) = s.document.spatial().bounds_of(id) else {
            continue;
        };
        let min = s.camera.world_to_screen(b.rect.min(), viewport);
        let max = s.camera.world_to_screen(b.rect.max(), viewport);
        let rect = Bounds::new(
            bounds.origin + point(px(min.x.to_f32()), px(min.y.to_f32())),
            size(
                px((max.x - min.x).to_f32().max(1.)),
                px((max.y - min.y).to_f32().max(1.)),
            ),
        );
        read_only_placeholder(rect, "?  ·  🔒", window, cx);
    }
}
