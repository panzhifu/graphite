//! Map action IDs (from shortcuts, UI menus or agents) to intents the host
//! can execute against the document, history, camera or storage.
//!
//! This module stays pure: it never touches the history stack, camera or file
//! system. It returns a declarative `ActionOutcome` and the host executes it.

use pg_geometry::Fixed;
use pg_model::{ActorId, Command, Document, NodeId, TransactionId};

use crate::Selection;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    UnknownAction(String),
    NothingSelected(String),
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownAction(action) => write!(f, "unknown action '{action}'"),
            Self::NothingSelected(action) => write!(f, "action '{action}' requires a selection"),
        }
    }
}

impl std::error::Error for ActionError {}

impl pg_error::StructuredError for ActionError {
    fn code(&self) -> pg_error::ErrorCode {
        match self {
            Self::UnknownAction(_) | Self::NothingSelected(_) => {
                pg_error::ErrorCode::InvalidArgument
            }
        }
    }

    fn fields(&self) -> std::collections::BTreeMap<String, String> {
        let mut fields = std::collections::BTreeMap::new();
        match self {
            Self::UnknownAction(action) => {
                fields.insert("action".into(), action.clone());
            }
            Self::NothingSelected(action) => {
                fields.insert("action".into(), action.clone());
            }
        }
        fields
    }
}

impl From<ActionError> for pg_error::AppError {
    fn from(error: ActionError) -> Self {
        pg_error::AppError::from_structured(error)
    }
}

/// Built-in action names, matching `pg_shortcuts::actions` values.
pub mod action_names {
    pub const SAVE: &str = "document.save";
    pub const SAVE_AS: &str = "document.save_as";
    pub const UNDO: &str = "document.undo";
    pub const REDO: &str = "document.redo";
    pub const DELETE: &str = "canvas.delete";
    pub const SELECT_ALL: &str = "canvas.select_all";
    pub const DESELECT: &str = "canvas.deselect";
    pub const ZOOM_IN: &str = "canvas.zoom_in";
    pub const ZOOM_OUT: &str = "canvas.zoom_out";
    pub const COPY: &str = "canvas.copy";
    pub const CUT: &str = "canvas.cut";
    pub const PASTE: &str = "canvas.paste";
    pub const GROUP: &str = "canvas.group";
    pub const UNGROUP: &str = "canvas.ungroup";
}

pub const ZOOM_STEP: f64 = 1.25;

/// Declarative result of dispatching an action. The host decides how to apply
/// each variant (commit commands, move selection, call history, zoom camera,
/// persist document, ...).
#[derive(Debug, Clone, PartialEq)]
pub enum ActionOutcome {
    None,
    Commands(Vec<Command>),
    CommandsAndSelection {
        commands: Vec<Command>,
        selection: Vec<NodeId>,
    },
    SetSelection(Vec<NodeId>),
    Undo,
    Redo,
    Zoom(Fixed),
    Save,
    SaveAs,
}

/// Dispatch an action id to an executable intent.
pub fn dispatch_action(
    action: &str,
    document: &Document,
    selection: &Selection,
    actor: ActorId,
    transaction: TransactionId,
    sequence: &mut u64,
) -> Result<ActionOutcome, ActionError> {
    match action {
        action_names::DELETE => {
            if selection.is_empty() {
                return Err(ActionError::NothingSelected(action.into()));
            }
            let commands = pg_model::delete_commands(
                document,
                &selection.ids().collect::<Vec<_>>(),
                actor,
                transaction,
            );
            *sequence += commands.len() as u64;
            Ok(ActionOutcome::Commands(commands))
        }
        action_names::SELECT_ALL => Ok(ActionOutcome::SetSelection(selectable_roots(document))),
        action_names::DESELECT => Ok(ActionOutcome::SetSelection(Vec::new())),
        action_names::GROUP => {
            if selection.is_empty() {
                return Err(ActionError::NothingSelected(action.into()));
            }
            let plan = pg_model::plan_group(
                document,
                &selection.ids().collect::<Vec<_>>(),
                actor,
                transaction,
            )
            .map_err(|error| ActionError::UnknownAction(format!("{action}: {error:?}")))?;
            *sequence += plan.commands.len() as u64;
            Ok(ActionOutcome::CommandsAndSelection {
                commands: plan.commands,
                selection: plan.selection,
            })
        }
        action_names::UNGROUP => {
            let groups: Vec<NodeId> = selection
                .ids()
                .filter(|&id| pg_model::is_group_id(document, id))
                .collect();
            if groups.is_empty() {
                return Err(ActionError::NothingSelected(action.into()));
            }
            let mut commands = Vec::new();
            for group in groups {
                commands.extend(
                    pg_model::plan_ungroup(document, group, actor, transaction).map_err(
                        |error| ActionError::UnknownAction(format!("{action}: {error:?}")),
                    )?,
                );
            }
            *sequence += commands.len() as u64;
            Ok(ActionOutcome::CommandsAndSelection {
                commands,
                selection: Vec::new(),
            })
        }
        action_names::UNDO => Ok(ActionOutcome::Undo),
        action_names::REDO => Ok(ActionOutcome::Redo),
        action_names::ZOOM_IN => Ok(ActionOutcome::Zoom(Fixed::from_f64(ZOOM_STEP))),
        action_names::ZOOM_OUT => Ok(ActionOutcome::Zoom(Fixed::from_f64(1.0 / ZOOM_STEP))),
        action_names::SAVE => Ok(ActionOutcome::Save),
        action_names::SAVE_AS => Ok(ActionOutcome::SaveAs),
        other => {
            log::warn!(target: "pg_interaction::action", "unknown action '{other}'");
            Err(ActionError::UnknownAction(other.into()))
        }
    }
}

/// Compatibility helper: build only the commands for an action.
pub fn commands_for_action(
    action: &str,
    document: &Document,
    selection: &Selection,
    actor: ActorId,
    transaction: TransactionId,
    sequence: &mut u64,
) -> Result<Vec<Command>, ActionError> {
    match dispatch_action(action, document, selection, actor, transaction, sequence)? {
        ActionOutcome::Commands(commands)
        | ActionOutcome::CommandsAndSelection { commands, .. } => Ok(commands),
        _ => Ok(Vec::new()),
    }
}

/// Compatibility helper: node ids to select for a selection-mutating action.
pub fn selection_for_action(action: &str, document: &Document) -> Option<Vec<NodeId>> {
    match action {
        action_names::SELECT_ALL => Some(selectable_roots(document)),
        action_names::DESELECT => Some(Vec::new()),
        _ => None,
    }
}

fn selectable_roots(document: &Document) -> Vec<NodeId> {
    document
        .roots()
        .iter()
        .copied()
        .filter(|&id| !document.is_branch_hidden(id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        AttrValue, Attributes, Decision, EventId, KindId, Policy, Principal, PrincipalKind,
        ResolvedCommand, Revision, Transform2D,
    };

    fn document_with_nodes() -> Document {
        let mut document = Document::new(pg_model::DocumentId::new());
        let actor = ActorId::from_u128(1);
        let mut principal = Principal::new(actor, PrincipalKind::Agent);
        principal
            .attributes
            .insert("role", AttrValue::Str("test".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![pg_model::Action::Create],
        });
        let tx = TransactionId::from_u128(1);
        document
            .commit(pg_model::Transaction::new(
                tx,
                actor,
                vec![Command::new(
                    EventId::new(),
                    tx,
                    actor,
                    Revision::new(1, actor),
                    vec![],
                    ResolvedCommand::AddNode {
                        id: NodeId::from_u128(1),
                        kind: KindId::from_u128(1),
                        parent: None,
                        position: 0,
                        transform: Transform2D::identity(),
                    },
                )],
            ))
            .unwrap();
        document
    }

    fn dispatch(
        action: &str,
        document: &Document,
        selection: &Selection,
    ) -> Result<ActionOutcome, ActionError> {
        dispatch_action(
            action,
            document,
            selection,
            ActorId::from_u128(1),
            TransactionId::from_u128(2),
            &mut 0,
        )
    }

    #[test]
    fn delete_generates_remove_commands() {
        let document = document_with_nodes();
        let mut selection = Selection::new();
        selection.select(NodeId::from_u128(1));
        let outcome = dispatch(action_names::DELETE, &document, &selection).unwrap();
        assert!(matches!(outcome, ActionOutcome::Commands(ref commands) if commands.len() == 1));
    }

    #[test]
    fn delete_without_selection_errors() {
        let document = document_with_nodes();
        let error = dispatch(action_names::DELETE, &document, &Selection::new()).unwrap_err();
        assert!(matches!(error, ActionError::NothingSelected(_)));
    }

    #[test]
    fn select_all_and_deselect_set_selection() {
        let document = document_with_nodes();
        assert_eq!(
            dispatch(action_names::SELECT_ALL, &document, &Selection::new()).unwrap(),
            ActionOutcome::SetSelection(vec![NodeId::from_u128(1)])
        );
        assert_eq!(
            dispatch(action_names::DESELECT, &document, &Selection::new()).unwrap(),
            ActionOutcome::SetSelection(Vec::new())
        );
    }

    #[test]
    fn undo_redo_save_actions() {
        let document = document_with_nodes();
        let selection = Selection::new();
        assert_eq!(
            dispatch(action_names::UNDO, &document, &selection).unwrap(),
            ActionOutcome::Undo
        );
        assert_eq!(
            dispatch(action_names::REDO, &document, &selection).unwrap(),
            ActionOutcome::Redo
        );
        assert_eq!(
            dispatch(action_names::SAVE, &document, &selection).unwrap(),
            ActionOutcome::Save
        );
        assert_eq!(
            dispatch(action_names::SAVE_AS, &document, &selection).unwrap(),
            ActionOutcome::SaveAs
        );
    }

    #[test]
    fn zoom_actions_produce_factors() {
        let document = document_with_nodes();
        let selection = Selection::new();
        let ActionOutcome::Zoom(zoom_in) =
            dispatch(action_names::ZOOM_IN, &document, &selection).unwrap()
        else {
            panic!("expected zoom");
        };
        let ActionOutcome::Zoom(zoom_out) =
            dispatch(action_names::ZOOM_OUT, &document, &selection).unwrap()
        else {
            panic!("expected zoom");
        };
        assert!(zoom_in > Fixed::ONE);
        assert!(zoom_out < Fixed::ONE);
    }

    #[test]
    fn unknown_action_errors() {
        let document = document_with_nodes();
        let error = dispatch("unknown.action", &document, &Selection::new()).unwrap_err();
        assert!(matches!(error, ActionError::UnknownAction(_)));
    }

    #[test]
    fn compatibility_helpers_still_work() {
        let document = document_with_nodes();
        let selection = Selection::new();
        assert_eq!(
            selection_for_action(action_names::SELECT_ALL, &document),
            Some(vec![NodeId::from_u128(1)])
        );
        assert!(
            commands_for_action(
                action_names::SAVE,
                &document,
                &selection,
                ActorId::from_u128(1),
                TransactionId::from_u128(2),
                &mut 0,
            )
            .unwrap()
            .is_empty()
        );
    }
}
