use super::{Hit, View};
use crate::{canvas_view::CanvasSnapshot, node_registry::NodeKindRegistry};
use gpui_kit::{App, Bounds, Pixels, Window};
use pg_canvas_ui::{
    node::{NodeRegistry, NodeUi, Presentation},
    paint::read_only_placeholder,
};
use pg_model::{Document, NodeId, PluginRegistry, Point2D};
use std::sync::LazyLock;

type Paint = fn(NodeId, Bounds<Pixels>, &CanvasSnapshot, &mut Window, &mut App) -> bool;
type Press = fn(&Document, NodeId, Point2D, &View) -> Option<Hit>;
static PANELS: LazyLock<NodeRegistry<Paint, Press>> = LazyLock::new(|| {
    let mut registry = NodeRegistry::<Paint, Press>::default();
    for entry in NodeKindRegistry::behaviors().filter(|entry| entry.panel().is_some()) {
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
    if graphite_notes::is_note(node.kind) && !graphite_notes::editable(node) {
        return Presentation::ReadOnly;
    }
    if matches!(
        node.kind,
        graphite_company_model::DISPLAY_CARD | graphite_company_model::TEXT_CARD
    ) && super::panel(node).is_none()
    {
        return Presentation::ReadOnly;
    }
    let known = NodeKindRegistry::entry(node.kind).map_or_else(
        || plugins.recognizes_kind(node.kind),
        |entry| !entry.is_template(),
    );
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
