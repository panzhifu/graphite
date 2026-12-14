//! Move values along connected ports.
//!
//! Edge order is derived from `EdgeId`, and input maps use `BTreeMap`, so the
//! result never depends on hash iteration order.

use std::collections::BTreeMap;

use pg_model::{DataValue, Document, EdgeId, NodeId, PortValues};

use crate::{ExecutionError, value};

/// Collect the values delivered to each node from its incoming port edges.
///
/// When several edges target the same input, the value from the largest
/// `EdgeId` wins; this makes the choice stable across machines. Edges whose
/// source has not produced a value yet are ignored.
pub fn incoming_values(
    document: &Document,
) -> Result<BTreeMap<NodeId, PortValues>, ExecutionError> {
    let mut incoming: BTreeMap<NodeId, PortValues> = BTreeMap::new();
    let mut edges: Vec<(EdgeId, NodeId, String, DataValue)> = Vec::new();

    for (key, edge) in document.edges().iter() {
        let id = EdgeId::from_u128(*key);
        let Some(connection) = edge.connection() else {
            continue;
        };
        let Some(value) = document
            .port_values(connection.source.node)
            .and_then(|values| values.get(&connection.source.port))
        else {
            continue;
        };
        let Some(node) = document.nodes().get(connection.target.node) else {
            return Err(ExecutionError::UnknownNode(connection.target.node));
        };
        if !node
            .ports()
            .iter()
            .any(|port| port.id == connection.target.port)
        {
            continue;
        }
        edges.push((
            id,
            connection.target.node,
            connection.target.port,
            value.clone(),
        ));
    }

    edges.sort_by_key(|edge| edge.0);
    for (_, target, port, value) in edges {
        let ports = document
            .nodes()
            .get(target)
            .ok_or(ExecutionError::UnknownNode(target))?
            .ports();
        let values = incoming.entry(target).or_default();
        let _ = value::assign_input(values, ports, &port, &value);
    }
    Ok(incoming)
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
        Action, ActorId, AttrValue, Attributes, Command, Decision, DocumentId, EventId, KindId,
        Policy, Port, PortDirection, Principal, PrincipalKind, ResolvedCommand, Revision,
        Transaction, TransactionId, Transform2D,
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
