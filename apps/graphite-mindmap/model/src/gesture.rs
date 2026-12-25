use pg_interaction::{
    Selection, SnapGuide, SnapSettings, ToolKind, ToolOutcome, ToolState,
    tool::{hit_test, move_commands},
};
use pg_model::{
    ActorId, Document, NodeId, Point2D, TransactionId, Vector2D, collision::CollisionOptions,
};

use super::SubtreeMove;

struct Drag {
    start: Point2D,
    preview_delta: Vector2D,
    root: NodeId,
    subtree: SubtreeMove,
}

/// Per-view gesture state. Submit only the final commands returned on release.
#[derive(Default)]
pub struct MindmapTool {
    canvas: ToolState,
    drag: Option<Drag>,
}

impl MindmapTool {
    pub fn with_collision_options(options: CollisionOptions) -> Self {
        Self {
            canvas: ToolState::with_collision_options(options),
            drag: None,
        }
    }

    pub fn tool(&self) -> ToolKind {
        self.canvas.tool()
    }

    pub fn set_tool(&mut self, tool: ToolKind) {
        if self.tool() != tool {
            self.drag = None;
            self.canvas.set_tool(tool);
        }
    }

    pub fn set_snap_settings(&mut self, settings: SnapSettings) {
        self.canvas.set_snap_settings(settings);
    }

    pub fn snap_guides(&self) -> &[SnapGuide] {
        self.canvas.snap_guides()
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.canvas.is_dragging()
    }

    pub fn is_moving_subtree(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
        self.canvas.cancel();
    }

    pub fn begin_subtree_move(
        &mut self,
        document: &Document,
        layout: &Document,
        selection: &Selection,
        point: Point2D,
    ) -> bool {
        if self.tool() != ToolKind::Select
            || self.is_dragging()
            || selection.len() != 1
            || document.id != layout.id
            || document.state_version() != layout.state_version()
        {
            return false;
        }
        let Some(root) = hit_test(layout, point).filter(|id| selection.contains(*id)) else {
            return false;
        };
        let Some(subtree) = SubtreeMove::new(document, root, layout.spatial()) else {
            return false;
        };
        self.canvas.cancel();
        self.drag = Some(Drag {
            start: point,
            preview_delta: Vector2D::ZERO,
            root,
            subtree,
        });
        true
    }

    pub fn pointer_down(
        &mut self,
        layout: &Document,
        selection: &mut Selection,
        point: Point2D,
        additive: bool,
    ) -> ToolOutcome {
        if self.drag.is_some() {
            return ToolOutcome::None;
        }
        self.canvas.pointer_down(layout, selection, point, additive)
    }

    pub fn pointer_move(&mut self, point: Point2D) -> ToolOutcome {
        let Some(drag) = &mut self.drag else {
            return self.canvas.pointer_move(point);
        };
        drag.preview_delta = drag.start.vector_to(point);
        ToolOutcome::PreviewTransform(drag.subtree.translated(drag.preview_delta))
    }

    pub fn pointer_up(
        &mut self,
        document: &Document,
        selection: &mut Selection,
        point: Point2D,
        actor: ActorId,
        transaction: TransactionId,
        sequence: &mut u64,
    ) -> ToolOutcome {
        let Some(drag) = self.drag.take() else {
            return self.canvas.pointer_up(
                document,
                selection,
                point,
                actor,
                transaction,
                sequence,
            );
        };
        if !drag.subtree.is_current(document)
            || selection.len() != 1
            || !selection.contains(drag.root)
        {
            return ToolOutcome::None;
        }
        // Panning or zooming can change world coordinates under a stationary pointer.
        let moves = drag.subtree.translated(drag.preview_delta);
        move_commands(document, moves.into_iter(), actor, transaction, sequence)
    }
}
