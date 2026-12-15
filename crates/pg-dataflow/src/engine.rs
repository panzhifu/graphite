//! Deterministic dataflow execution over a document graph.

use std::collections::{BTreeMap, BTreeSet};

use pg_model::{Document, EdgeId, NodeId, PortValues, ResolvedCommand, Transaction};

use crate::{
    ExecutionError, ExecutorRegistry, PassthroughExecutor, executor::ExecutionContext, transfer,
};

/// Determines how unknown node kinds are handled during execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// Use the passthrough executor for kinds without a registered executor.
    Permissive,
    /// Reject execution when any kind lacks a registered executor.
    Strict,
}

/// What one execution produced. Commands are created but never applied here:
/// the host submits them through `CommandEngine` to keep one write path.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionReport {
    /// Nodes in the order they were executed.
    pub order: Vec<NodeId>,
    /// Final port values of every executed node.
    pub values: BTreeMap<NodeId, PortValues>,
    /// One `set_port_values` command per requested node, in execution order.
    pub commands: Vec<ResolvedCommand>,
}

pub struct DataflowEngine {
    mode: ExecutionMode,
}

impl Default for DataflowEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl DataflowEngine {
    pub fn new() -> Self {
        Self {
            mode: ExecutionMode::Permissive,
        }
    }

    pub fn with_mode(mode: ExecutionMode) -> Self {
        Self { mode }
    }

    /// Execute the whole document graph and return commands that write the
    /// computed port values back through the normal command pipeline.
    pub fn execute(
        &self,
        document: &Document,
        registry: &ExecutorRegistry,
    ) -> Result<ExecutionReport, ExecutionError> {
        self.execute_scope(document, registry, None)
    }

    /// Evaluate the selected nodes with their dependencies, producing writes
    /// only for the requested nodes. Unrelated cycles do not block this run.
    pub fn execute_selected(
        &self,
        document: &Document,
        registry: &ExecutorRegistry,
        selection: &BTreeSet<NodeId>,
    ) -> Result<ExecutionReport, ExecutionError> {
        self.execute_scope(document, registry, Some(selection))
    }

    fn execute_scope(
        &self,
        document: &Document,
        registry: &ExecutorRegistry,
        selection: Option<&BTreeSet<NodeId>>,
    ) -> Result<ExecutionReport, ExecutionError> {
        let incoming = transfer::incoming_edges(document);
        let scope = if let Some(selected) = selection {
            let mut scope = selected.clone();
            let mut stack: Vec<_> = selected.iter().copied().collect();
            while let Some(id) = stack.pop() {
                if !document.nodes().contains(id) {
                    return Err(ExecutionError::UnknownNode(id));
                }
                for &(source, _) in incoming.get(&id).into_iter().flatten() {
                    if scope.insert(source) {
                        stack.push(source);
                    }
                }
            }
            Some(scope)
        } else {
            None
        };
        let order = topological_order(document, scope.as_ref())?;
        let mut values = BTreeMap::<NodeId, PortValues>::new();
        let passthrough = PassthroughExecutor;
        let mut commands = Vec::with_capacity(order.len());

        for id in &order {
            let node = document
                .nodes()
                .get(*id)
                .ok_or(ExecutionError::UnknownNode(*id))?;
            let executor = match registry.get(node.kind) {
                Some(executor) => executor,
                None if self.mode == ExecutionMode::Permissive => &passthrough,
                None => return Err(ExecutionError::MissingExecutor(node.kind)),
            };
            let mut inputs = crate::value::initial_inputs(node.ports());
            for &(source, pair) in incoming.get(id).into_iter().flatten() {
                let output = values
                    .get(&source)
                    .and_then(|ports| ports.get(&pair.source))
                    .or_else(|| document.port_values(source)?.get(&pair.source));
                if let Some(output) = output {
                    crate::value::assign_input(&mut inputs, node.ports(), &pair.target, output);
                }
            }
            let context = ExecutionContext {
                node: *id,
                kind: node.kind,
                inputs: &inputs,
            };
            let outputs =
                executor
                    .execute(&context)
                    .map_err(|reason| ExecutionError::ExecutorFailed {
                        node: *id,
                        kind: node.kind,
                        reason,
                    })?;
            let mut final_values = inputs;
            for (port, value) in outputs.iter() {
                final_values.insert(port, value.clone());
            }
            if selection.is_none_or(|set| set.contains(id)) {
                commands.push(ResolvedCommand::set_port_values(*id, final_values.clone()));
            }
            values.insert(*id, final_values);
        }

        Ok(ExecutionReport {
            order,
            values,
            commands,
        })
    }
}

/// Kahn topological sort. Ties are broken by `NodeId` so the order is stable
/// across machines. Cycles are reported with the nodes that remain unvisited.
fn topological_order(
    document: &Document,
    scope: Option<&BTreeSet<NodeId>>,
) -> Result<Vec<NodeId>, ExecutionError> {
    let mut indegree: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut successors: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();

    for (key, _) in document.nodes().iter() {
        let id = NodeId::from_u128(*key);
        if scope.is_some_and(|set| !set.contains(&id)) {
            continue;
        }
        indegree.insert(id, 0);
        successors.entry(id).or_default();
    }
    let mut edges: Vec<(EdgeId, NodeId, NodeId)> = Vec::new();
    for (key, edge) in document.edges().iter() {
        if scope.is_some_and(|set| !set.contains(&edge.target) || edge.port_pair().is_none()) {
            continue;
        }
        edges.push((EdgeId::from_u128(*key), edge.source, edge.target));
    }
    edges.sort_by_key(|edge| edge.0);
    for (_, source, target) in edges {
        if !indegree.contains_key(&source) || !indegree.contains_key(&target) {
            return Err(ExecutionError::UnknownNode(
                if !indegree.contains_key(&source) {
                    source
                } else {
                    target
                },
            ));
        }
        if successors.entry(source).or_default().insert(target) {
            let degree = indegree.entry(target).or_default();
            *degree = degree.saturating_add(1);
        }
    }

    let mut ready: BTreeSet<NodeId> = indegree
        .iter()
        .filter(|(_, degree)| **degree == 0)
        .map(|(id, _)| *id)
        .collect();

    let mut order = Vec::with_capacity(indegree.len());
    while let Some(id) = ready.pop_first() {
        order.push(id);
        if let Some(next) = successors.get(&id) {
            for target in next {
                let degree = indegree.entry(*target).or_default();
                *degree = degree.saturating_sub(1);
                if *degree == 0 {
                    ready.insert(*target);
                }
            }
        }
    }

    if order.len() != indegree.len() {
        let remaining: Vec<NodeId> = indegree
            .into_iter()
            .filter(|(_, degree)| *degree > 0)
            .map(|(id, _)| id)
            .collect();
        return Err(ExecutionError::Cycle(remaining));
    }
    Ok(order)
}

/// Build a transaction from an execution report for the given actor.
pub fn report_transaction(
    report: &ExecutionReport,
    actor: pg_model::ActorId,
    transaction: pg_model::TransactionId,
) -> Transaction {
    use pg_model::Command;

    let commands = report
        .commands
        .iter()
        .enumerate()
        .map(|(index, payload)| {
            Command::new(
                pg_model::EventId::new(),
                transaction,
                actor,
                pg_model::Revision::new(index as u64 + 1, actor),
                vec![],
                payload.clone(),
            )
        })
        .collect();
    Transaction::new(transaction, actor, commands)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{
        Action, ActorId, AttrValue, Attributes, Command, Decision, DocumentId, EventId, KindId,
        Policy, Port, PortDirection, Principal, PrincipalKind, Revision, TransactionId,
        Transform2D,
    };

    const ACTOR_U128: u128 = 1;

    fn test_document(kinds: &[(u128, u128)]) -> Document {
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
        for (index, (id, kind)) in kinds.iter().enumerate() {
            let node_id = NodeId::from_u128(*id);
            let tx = TransactionId::from_u128(100);
            let command = Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(index as u64 + 1, actor),
                vec![],
                ResolvedCommand::AddNode {
                    id: node_id,
                    kind: KindId::from_u128(*kind),
                    parent: None,
                    position: 0,
                    transform: Transform2D::identity(),
                },
            );
            document
                .commit(Transaction::new(tx, actor, vec![command]))
                .unwrap();
            let command = Command::new(
                EventId::new(),
                tx,
                actor,
                Revision::new(index as u64 + 1, actor),
                vec![],
                ResolvedCommand::set_ports(
                    node_id,
                    vec![
                        Port::new("in", PortDirection::Input, "*"),
                        Port::new("out", PortDirection::Output, "*"),
                    ],
                ),
            );
            document
                .commit(Transaction::new(tx, actor, vec![command]))
                .unwrap();
        }
        document
    }

    fn connect(document: &mut Document, id: u128, from: u128, to: u128) {
        let actor = ActorId::from_u128(ACTOR_U128);
        let tx = TransactionId::from_u128(200);
        let command = Command::new(
            EventId::new(),
            tx,
            actor,
            Revision::new(1, actor),
            vec![],
            ResolvedCommand::ConnectPorts {
                id: EdgeId::from_u128(id),
                kind: KindId::from_u128(9),
                connection: pg_model::Connection {
                    source: pg_model::Endpoint::new(NodeId::from_u128(from), "out"),
                    target: pg_model::Endpoint::new(NodeId::from_u128(to), "in"),
                },
            },
        );
        document
            .commit(Transaction::new(tx, actor, vec![command]))
            .unwrap();
    }

    #[test]
    fn execution_is_deterministic() {
        let mut document = test_document(&[(1, 1), (2, 1), (3, 1)]);
        connect(&mut document, 10, 1, 2);
        connect(&mut document, 11, 2, 3);
        let registry = ExecutorRegistry::new();
        let engine = DataflowEngine::new();

        let first = engine.execute(&document, &registry).unwrap();
        let second = engine.execute(&document, &registry).unwrap();
        assert_eq!(first.order, second.order);
        assert_eq!(
            bincode::serialize(&first.commands).unwrap(),
            bincode::serialize(&second.commands).unwrap()
        );
    }

    #[test]
    fn current_outputs_flow_through_the_entire_chain_before_commit() {
        use pg_model::DataValue;

        struct Increment;
        impl crate::NodeExecutor for Increment {
            fn execute(&self, context: &ExecutionContext<'_>) -> Result<PortValues, String> {
                let input = match context.inputs.get("in") {
                    Some(DataValue::Int(n)) => *n,
                    _ => 0,
                };
                let mut outputs = PortValues::new();
                outputs.insert("out", DataValue::Int(input + 1));
                Ok(outputs)
            }
        }
        let mut document = test_document(&[(1, 5), (2, 5), (3, 5)]);
        connect(&mut document, 10, 3, 1);
        connect(&mut document, 11, 1, 2);
        let mut registry = ExecutorRegistry::new();
        registry
            .register(KindId::from_u128(5), Box::new(Increment))
            .unwrap();
        let engine = DataflowEngine::new();
        let [a, b, c] = [3, 1, 2].map(NodeId::from_u128);
        let report = engine.execute(&document, &registry).unwrap();
        assert_eq!(report.order, [a, b, c]);
        assert_eq!(report.values[&b].get("in"), Some(&DataValue::Int(1)));
        assert_eq!(report.values[&c].get("out"), Some(&DataValue::Int(3)));
        assert!(document.port_values(c).is_none());

        let actor = ActorId::from_u128(ACTOR_U128);
        let tx = TransactionId::new();
        document
            .commit(report_transaction(&report, actor, tx))
            .unwrap();
        assert_eq!(document.port_values(c), Some(&report.values[&c]));
        document.undo(tx).unwrap();
        assert!(document.port_values(c).is_none());
    }

    #[test]
    fn cycles_are_detected() {
        let mut document = test_document(&[(1, 1), (2, 1)]);
        connect(&mut document, 10, 1, 2);
        connect(&mut document, 11, 2, 1);
        let registry = ExecutorRegistry::new();
        assert!(matches!(
            DataflowEngine::new().execute(&document, &registry),
            Err(ExecutionError::Cycle(_))
        ));
    }

    #[test]
    fn strict_mode_rejects_unregistered_kinds() {
        let document = test_document(&[(1, 7)]);
        let registry = ExecutorRegistry::new();
        assert_eq!(
            DataflowEngine::with_mode(ExecutionMode::Strict).execute(&document, &registry),
            Err(ExecutionError::MissingExecutor(KindId::from_u128(7)))
        );
    }

    #[test]
    fn registered_executor_shapes_outputs() {
        struct Constant;
        impl crate::NodeExecutor for Constant {
            fn execute(&self, _context: &ExecutionContext<'_>) -> Result<PortValues, String> {
                let mut outputs = PortValues::new();
                outputs.insert("out", pg_model::DataValue::Int(42));
                Ok(outputs)
            }
        }
        let document = test_document(&[(1, 5)]);
        let mut registry = ExecutorRegistry::new();
        registry
            .register(KindId::from_u128(5), Box::new(Constant))
            .unwrap();
        let report = DataflowEngine::new().execute(&document, &registry).unwrap();
        assert_eq!(
            report.values[&NodeId::from_u128(1)].get("out"),
            Some(&pg_model::DataValue::Int(42))
        );
    }

    #[test]
    fn selected_execution_evaluates_only_upstream_and_writes_only_targets() {
        let mut doc = test_document(&[(1, 1), (2, 1), (3, 1), (4, 1)]);
        connect(&mut doc, 10, 1, 2);
        connect(&mut doc, 11, 3, 4);
        connect(&mut doc, 12, 4, 3);
        let registry = ExecutorRegistry::new();
        let ids = [1, 2].map(NodeId::from_u128);
        let engine = DataflowEngine::new();
        let report = engine
            .execute_selected(&doc, &registry, &[ids[1]].into())
            .unwrap();
        assert_eq!(report.order, ids);
        assert_eq!(report.commands.len(), 1);
        assert_eq!(
            report.commands[0],
            ResolvedCommand::set_port_values(ids[1], report.values[&ids[1]].clone())
        );
        assert!(matches!(
            engine.execute_selected(&doc, &registry, &[NodeId::from_u128(3)].into()),
            Err(ExecutionError::Cycle(_))
        ));
    }
}
