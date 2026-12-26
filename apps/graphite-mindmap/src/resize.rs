//! Canvas presentation and command dispatch for the selected node.
use crate::{
    app_state::{AppState, CreateKind},
    canvas_view::{auto_size, canvas_layout, measure_text},
    node_ui,
};
use gpui_kit::Window;
pub(crate) use pg_canvas_ui::resize::{Handles, cursor};
use pg_interaction::{
    ToolKind,
    resize::{Handle, ResizeDrag, commands},
};
use pg_model::{
    Document, NodeFlags, NodeId, Point2D, Size2D, SizeAdjust, Transform2D, collision::CollisionDrag,
};

fn resizable<'a>(state: &AppState, layout: &'a Document, id: NodeId) -> Option<&'a pg_model::Node> {
    let node = layout.nodes().get(id)?;
    (layout.is_node_visible(id)
        && !state.read_only(id)
        && !node.flags.contains(NodeFlags::LOCKED)
        && !node.flags.contains(NodeFlags::COLLAPSED)
        && node.transform.rotation.is_zero())
    .then_some(node)
}

pub(crate) fn handles(s: &AppState, layout: &Document) -> Option<Handles> {
    if s.selection.len() != 1
        || s.create_kind != CreateKind::None
        || s.tool.tool() != ToolKind::Select
        || s.wiring.active()
        || s.slider.is_some()
        || s.tool.is_dragging()
        || s.panning
    {
        return None;
    }
    let id = s.selection.anchor()?;
    resizable(s, layout, id)?;
    let rect = layout.spatial().bounds_of(id)?.rect;
    Some(Handles::new(
        id,
        rect,
        s.camera.scale.to_f64(),
        s.resize.as_ref().map(|drag| drag.handle),
    ))
}
impl AppState {
    pub fn begin_resize(&mut self, layout: &Document, id: NodeId, handle: Handle, at: Point2D) {
        let Some(node) = resizable(self, layout, id) else {
            return;
        };
        self.cancel_drag();
        self.resize = ResizeDrag::begin(
            layout,
            id,
            handle,
            at,
            node_ui::minimum(node),
            self.collision_options,
        );
    }

    pub fn update_resize(&mut self, at: Point2D, shift: bool, alt: bool) {
        if let Some(drag) = self.resize.as_mut() {
            let changes = drag.update(at, shift, alt);
            if changes.keys().any(|id| self.read_only(*id)) {
                self.cancel_drag();
            } else {
                self.preview_transforms = changes;
            }
        }
    }

    pub fn finish_resize(&mut self, at: Point2D, shift: bool, alt: bool) {
        self.update_resize(at, shift, alt);
        let Some(drag) = self.resize.take() else {
            return;
        };
        let changes = std::mem::take(&mut self.preview_transforms);
        self.submit_payloads(commands(
            &self.engine,
            drag.id,
            SizeAdjust::Manual,
            &changes,
        ));
    }

    pub fn inspector_resize(
        &mut self,
        id: NodeId,
        mode: SizeAdjust,
        requested: Option<Size2D>,
        window: &Window,
    ) {
        self.cancel_drag();
        let layout = canvas_layout(self, |t, size| measure_text(window, t, size));
        let Some(node) = resizable(self, &layout, id) else {
            return;
        };
        let size = match mode {
            SizeAdjust::Auto => auto_size(&self.font, &layout, id, node, &mut |t, size| {
                measure_text(window, t, size)
            }),
            SizeAdjust::Manual => {
                node_ui::manual_size(node, requested.unwrap_or(node.transform.size))
            }
        };
        self.apply_size(&layout, id, mode, size);
    }

    fn apply_size(&mut self, layout: &Document, id: NodeId, mode: SizeAdjust, size: Size2D) {
        let Some(node) = layout.nodes().get(id) else {
            return;
        };
        let t = Transform2D {
            size,
            ..node.transform
        };
        if t == node.transform && node.size_adjust == mode {
            return;
        }
        let mut scene = CollisionDrag::new(layout, [id].into(), self.collision_options);
        let mut changes = scene.resize(id, t).clone();
        changes.insert(id, t);
        if changes.keys().any(|id| self.read_only(*id)) {
            return;
        }
        self.submit_payloads(commands(&self.engine, id, mode, &changes));
    }
}

#[cfg(test)]
#[path = "resize_tests.rs"]
mod tests;
