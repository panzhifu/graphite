use pg_model::{
    Action, ActorId, AttrValue, Attributes, Command, Decision, Document, DocumentId, EventId,
    Policy, Principal, PrincipalKind, ReadSet, ResolvedCommand, TransactionId,
};

fn doc_with_editor() -> (Document, ActorId) {
    let mut doc = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    let mut principal = Principal::new(actor, PrincipalKind::User);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    doc.register_principal(principal);
    doc.policies_mut().add(Policy {
        id: "editors-write".into(),
        effect: Decision::Allow,
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Write, Action::Delete, Action::Read],
    });
    (doc, actor)
}

fn command(
    tx: TransactionId,
    actor: ActorId,
    revision: u64,
    reads: Vec<ReadSet>,
    payload: ResolvedCommand,
) -> Command {
    Command::new(
        EventId::new(),
        tx,
        actor,
        pg_model::Revision::new(revision, actor),
        reads,
        payload,
    )
}

#[path = "document/access.rs"]
mod access;
#[path = "document/collision.rs"]
mod collision;
#[path = "document/history.rs"]
mod history;
#[path = "document/nodes.rs"]
mod nodes;
#[path = "document/sync.rs"]
mod sync;
