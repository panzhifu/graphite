use crate::app_state::AppState;
use pg_model::{ComponentId, FieldType, NodeId};

/// Which value the shared quick-edit input writes on Enter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum EditTarget {
    Name(NodeId),
    EdgeLabel(pg_model::EdgeId),
    PortName(NodeId, String),
    PortType(NodeId, String),
    Position(NodeId),
    Size(NodeId),
    Attribute(NodeId, String),
    Component(NodeId, ComponentId, String, FieldType),
}

impl EditTarget {
    pub(super) fn writable(&self, state: &AppState) -> bool {
        let id = match self {
            Self::EdgeLabel(edge) => return state.wiring.selected == Some(*edge),
            Self::Name(id)
            | Self::Position(id)
            | Self::Size(id)
            | Self::PortName(id, _)
            | Self::PortType(id, _)
            | Self::Attribute(id, _)
            | Self::Component(id, ..) => *id,
        };
        state.selection.contains(id)
            && !crate::node_ui::read_only(&state.engine, id, state.plugins())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{KindId, Point2D};

    #[test]
    fn inspector_rechecks_selection_and_rejects_unknown_types() {
        let mut state = crate::app_state::tests::test_state();
        let known = state.create_kind_at(graphite_notes::SIMPLE_NOTE_KIND, Point2D::ORIGIN);
        let unknown = state.create_kind_at(KindId::from_u128(99001), Point2D::from_f64(900., 0.));
        state.selection.select(known);
        let target = EditTarget::Name(known);
        assert!(target.writable(&state));
        state.selection.select(unknown);
        assert!(!target.writable(&state));
        assert!(!EditTarget::Attribute(unknown, "title".into()).writable(&state));
    }
}
