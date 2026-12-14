//! Move values along connected ports.
//!
//! Edge order is derived from `EdgeId`, and input maps use `BTreeMap`, so the
//! result never depends on hash iteration order.

use std::collections::BTreeMap;

use pg_model::{Document, NodeId, PortPair, PortValues};

use crate::{ExecutionError, value};

/// Collect the values delivered to each node from its incoming port edges.
///
/// When several edges target the same input, the value from the largest
/// `EdgeId` wins; this makes the choice stable across machines. Edges whose
/// source has not produced a value yet are ignored.
pub fn incoming_values(
    document: &Document,
) -> Result<BTreeMap<NodeId, PortValues>, ExecutionError> {
    let mut incoming = BTreeMap::new();
    for (target, edges) in incoming_edges(document) {
        let node = document
            .nodes()
            .get(target)
            .ok_or(ExecutionError::UnknownNode(target))?;
        for (source, pair) in edges {
            if let Some(value) = document
                .port_values(source)
                .and_then(|ports| ports.get(&pair.source))
                && node.port(&pair.target).is_some()
            {
                value::assign_input(
                    incoming.entry(target).or_default(),
                    node.ports(),
                    &pair.target,
                    value,
                );
            }
        }
    }
    Ok(incoming)
}

/// Arena iteration is ordered by EdgeId. Keeping that order within each bucket
/// lets the last compatible edge win independently of node execution order.
pub(crate) fn incoming_edges(document: &Document) -> BTreeMap<NodeId, Vec<(NodeId, &PortPair)>> {
    let mut incoming = BTreeMap::<_, Vec<_>>::new();
    for (_, edge) in document.edges().iter() {
        if let Some(pair) = edge.port_pair() {
            incoming
                .entry(edge.target)
                .or_default()
                .push((edge.source, pair));
        }
    }
    incoming
}

/// Merge transferred values into each node's initial input values.
pub fn apply_incoming(
    document: &Document,
    incoming: &BTreeMap<NodeId, PortValues>,
) -> BTreeMap<NodeId, PortValues> {
    let mut inputs = BTreeMap::new();
    for (key, node) in document.nodes().iter() {
        let id = NodeId::from_u128(*key);
        let mut values = value::initial_inputs(node.ports());
        if let Some(extra) = incoming.get(&id) {
            for (name, value) in extra.iter() {
                values.insert(name, value.clone());
            }
        }
        inputs.insert(id, values);
    }
    inputs
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, ActorId, AttrValue, Attributes, Command, DataValue, Decision, DocumentId, EdgeId,
        EventId, KindId, Policy, Port, PortDirection, Principal, PrincipalKind, ResolvedCommand,
        Revision, Transaction, TransactionId, Transform2D,
    };

    const ACTOR_U128: u128 = 1;

    fn test_document() -> Document {
        let mut document = Document::new(DocumentId::new());
        let actor = ActorId::from_u128(ACTOR_U128);
        let mut principal = Principal::new(actor, PrincipalKind::User);
        principal
            .attributes
            .insert("role", AttrValue::Str("editor".into()));
        document.register_principal(principal);
        document.policies_mut().add(Policy {
            id: "allow".into(),
            effect: Decision::Allow,
            resource: Attributes::new(),
            actor: Attributes::new(),
            actions: vec![Action::Create, Action::Write],
        });
        document
    }

    fn commit(document: &mut Document, payload: ResolvedCommand, seq: u64) {
        let actor = ActorId::from_u128(ACTOR_U128);
        let tx = TransactionId::from_u128(u128::from(seq) + 100);
        let command = Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(seq, actor),
            vec![],
            payload,
        );
        document
            .commit(Transaction::new(tx, actor, vec![command]))
            .unwrap();
    }

    fn int_ports() -> Vec<Port> {
        vec![
            Port::new("in", PortDirection::Input, "int"),
            Port::new("out", PortDirection::Output, "int"),
        ]
    }

    fn add_node(document: &mut Document, id: u128) {
        let node_id = NodeId::from_u128(id);
        commit(
            document,
            ResolvedCommand::AddNode {
                id: node_id,
                kind: KindId::from_u128(1),
                parent: None,
                position: 0,
                transform: Transform2D::identity(),
            },
            1,
        );
        commit(
            document,
            ResolvedCommand::set_ports(node_id, int_ports()),
            2,
        );
    }

    #[test]
    fn transfers_downstream_values_deterministically() {
        let mut document = test_document();
        let source = NodeId::from_u128(10);
        let target = NodeId::from_u128(20);
        add_node(&mut document, 10);
        add_node(&mut document, 20);

        let mut source_values = PortValues::new();
        source_values.insert("out", DataValue::Int(7));
        commit(
            &mut document,
            ResolvedCommand::set_port_values(source, source_values),
            3,
        );
        commit(
            &mut document,
            ResolvedCommand::ConnectPorts {
                id: EdgeId::from_u128(30),
                kind: KindId::from_u128(1),
                connection: pg_model::Connection {
                    source: pg_model::Endpoint::new(source, "out"),
                    target: pg_model::Endpoint::new(target, "in"),
                },
            },
            4,
        );

        let incoming = incoming_values(&document).unwrap();
        assert_eq!(incoming[&target].get("in"), Some(&DataValue::Int(7)));
        let inputs = apply_incoming(&document, &incoming);
        assert_eq!(inputs[&target].get("in"), Some(&DataValue::Int(7)));
        assert_eq!(inputs[&source].get("in"), Some(&DataValue::Null));
    }
}
