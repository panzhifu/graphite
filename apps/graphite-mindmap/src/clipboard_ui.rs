//! Clipboard operations on `AppState` and the GPUI-backed system clipboard.

use gpui_kit::{App, ClipboardItem, Window};
use pg_model::{ClipboardError, ClipboardPayload, NodeId, PasteParams, Point2D};

use crate::app_state::AppState;

/// Abstraction over the platform clipboard so AppState logic stays testable.
pub trait SystemClipboard {
    fn write_text(&self, text: String);
}

/// GPUI implementation; JSON is stored in the text itself because clipboard
/// metadata is not preserved on Linux/macOS.
pub struct GpuiClipboard<'a> {
    window: &'a mut Window,
    app: &'a mut App,
}

impl<'a> GpuiClipboard<'a> {
    pub fn new(window: &'a mut Window, app: &'a mut App) -> Self {
        Self { window, app }
    }
}

impl SystemClipboard for GpuiClipboard<'_> {
    fn write_text(&self, text: String) {
        self.app.write_to_clipboard(ClipboardItem::new_string(text));
        let _ = self.window;
    }
}

impl AppState {
    /// Copy the current selection (plus descendants) into the internal clipboard.
    pub fn copy_selection(&mut self) -> Option<ClipboardPayload> {
        let ids: Vec<NodeId> = self.selection.ids().collect();
        let payload = pg_model::copy_graph(&self.engine, &ids).ok()?;
        self.internal_clipboard = Some(payload.clone());
        Some(payload)
    }

    /// Copy then delete the selection in one undoable transaction.
    pub fn cut_selection(&mut self) -> Option<ClipboardPayload> {
        if self.selection_has_placeholder() {
            return None;
        }
        let payload = self.copy_selection()?;
        let ids: Vec<NodeId> = self.selection.ids().collect();
        let commands = pg_model::delete_commands(
            &self.engine,
            &ids,
            self.actor,
            pg_model::TransactionId::new(),
        );
        if !commands.is_empty() {
            self.commit_commands(commands);
            self.selection.clear();
        }
        Some(payload)
    }

    /// Paste a typed graph payload, centered on the current camera.
    pub fn paste_payload(&mut self, payload: &ClipboardPayload) -> Result<(), ClipboardError> {
        let center: Point2D = self.camera.center;
        let params = PasteParams {
            target_center: center,
            actor: self.actor,
            transaction: pg_model::TransactionId::new(),
        };
        let mut sequence = 0u64;
        let plan = pg_model::paste_commands(payload, &self.engine, &params, &mut sequence)?;
        if plan.skipped_components > 0 {
            log::warn!(
                target: "graphite",
                "paste skipped {} component(s) without schema",
                plan.skipped_components
            );
        }
        if !plan.commands.is_empty() {
            self.commit_commands(plan.commands);
            self.wiring.selected = None;
            self.selection.set(plan.new_root_ids);
        }
        Ok(())
    }

    /// Fallback for foreign plain text: create one text-bearing node at center.
    pub fn paste_plain_text(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let center: Point2D = self.camera.center;
        let kind = graphite_notes::SIMPLE_NOTE_KIND;
        let size = crate::node_registry::NodeKindRegistry::default_size_with(kind, self.plugins());
        let transform = pg_model::Transform2D::at(
            center.x.to_f64() - size.width.to_f64() / 2.,
            center.y.to_f64() - size.height.to_f64() / 2.,
            size.width.to_f64(),
            size.height.to_f64(),
        );
        let id = NodeId::new();
        let mut commands = vec![pg_model::ResolvedCommand::AddNode {
            id,
            kind,
            parent: None,
            position: self.engine.roots().len() as u8,
            transform,
        }];
        if let Some(ports) = crate::seed::ports_for_kind(kind, self.plugins()) {
            commands.push(pg_model::ResolvedCommand::set_ports(id, ports));
        }
        let Some(initial) = graphite_notes::initial_command(id, kind, text) else {
            return;
        };
        commands.push(initial);
        self.submit_payloads(commands);
        if self.engine.nodes().contains(id) {
            self.wiring.selected = None;
            self.selection.select(id);
        }
    }

    /// Paste a clipboard image into the selected composite note or image node.
    /// Returns whether the image was consumed; other selections fall through
    /// to text paste.
    pub fn paste_clipboard_image(&mut self, image: &gpui_kit::Image) -> bool {
        if image.bytes().is_empty() {
            return false;
        }
        let Some(id) = self.selection.anchor() else {
            return false;
        };
        let Some(kind) = self
            .engine
            .nodes()
            .get(id)
            .filter(|node| !graphite_notes::is_note(node.kind) || graphite_notes::editable(node))
            .map(|node| (!node.flags.contains(pg_model::NodeFlags::LOCKED), node.kind))
        else {
            return false;
        };
        if !kind.0
            || kind.1 != graphite_notes::COMPOSITE_KIND
                && kind.1 != pg_model::KindId::from_u128(crate::node_registry::IMAGE)
        {
            return false;
        }
        crate::node_ui::paste_clipboard_image(self, id, image, kind.1);
        true
    }

    /// Paste from a system clipboard: prefer internal payload, then parse JSON,
    /// then fall back to plain text.
    pub fn paste_from_system(&mut self, text: Option<String>) -> Result<(), ClipboardError> {
        let Some(text) = text else {
            return Ok(());
        };
        match ClipboardPayload::parse_system_json(&text) {
            Ok(payload) => {
                self.internal_clipboard = Some(payload.clone());
                self.paste_payload(&payload)
            }
            Err(ClipboardError::Empty) => Ok(()),
            Err(_) => {
                self.paste_plain_text(&text);
                Ok(())
            }
        }
    }
}
