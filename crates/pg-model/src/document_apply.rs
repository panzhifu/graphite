//! Command application, inverse operations and attribute resolution.
//!
//! Split out of `document.rs` to keep the document assembly file focused on
//! state, transactions and queries.

use std::collections::BTreeSet;

use crate::{
    Attributes, Conflict, Edge, EdgeFlags, EdgeId, Node, NodeFlags, NodeId, ResolvedCommand,
    Revision, compute_world_bounds, descendants, would_cycle,
};

use super::Document;

impl Document {
    pub(crate) fn resource_attributes(
        &self,
        command: &ResolvedCommand,
    ) -> Result<Attributes, Conflict> {
        let mut resource = Attributes::new();
        match command {
            ResolvedCommand::AddNode { parent, .. } => {
                if let Some(parent) = parent
                    && let Some(node) = self.nodes.get(*parent)
                {
                    resource = node.attributes.clone();
                }
            }
            ResolvedCommand::ConnectPorts { connection, .. }
            | ResolvedCommand::ReconnectPorts { connection, .. } => {
                resource = self.inherited_attributes(connection.source.node)?;
                resource.merge(&self.inherited_attributes(connection.target.node)?);
                if let ResolvedCommand::ReconnectPorts { id, .. } = command {
                    resource.merge(
                        &self
                            .edges
                            .get(*id)
                            .ok_or_else(|| Conflict::Invalid {
                                reason: "missing edge".into(),
                            })?
                            .attributes,
                    );
                }
            }
            ResolvedCommand::AddEdge { source, target, .. } => {
                let mut inherited = self.inherited_attributes(*source).unwrap_or_default();
                inherited.merge(&self.inherited_attributes(*target).unwrap_or_default());
                resource = inherited;
            }
            ResolvedCommand::RemoveNode { id }
            | ResolvedCommand::ResizeNode { id, .. }
            | ResolvedCommand::SetNodeContent { id, .. }
            | ResolvedCommand::SetNodeTags { id, .. }
            | ResolvedCommand::SetTransform { id, .. }
            | ResolvedCommand::SetNodeFlag { id, .. }
            | ResolvedCommand::SetParent { id, .. }
            | ResolvedCommand::SetAttribute {
                target: crate::AttributeTarget::Node(id),
                ..
            }
            | ResolvedCommand::RemoveAttribute {
                target: crate::AttributeTarget::Node(id),
                ..
            }
            | ResolvedCommand::SetComponent { node: id, .. }
            | ResolvedCommand::EditText { node: id, .. }
            | ResolvedCommand::RenameNode { id, .. }
            | ResolvedCommand::SetNodeFlags { id, .. }
            | ResolvedCommand::RemoveComponent { node: id, .. }
            | ResolvedCommand::ReorderChild { id, .. }
            | ResolvedCommand::Custom {
                target: Some(id), ..
            } => {
                resource = self.inherited_attributes(*id)?;
            }
            ResolvedCommand::Custom { target: None, .. }
            | ResolvedCommand::UndoTransaction { .. }
            | ResolvedCommand::RedoTransaction { .. } => {}
            ResolvedCommand::SetAttribute {
                target: crate::AttributeTarget::Edge(id),
                ..
            }
            | ResolvedCommand::RemoveAttribute {
                target: crate::AttributeTarget::Edge(id),
                ..
            }
            | ResolvedCommand::RemoveEdge { id } => {
                let edge = self.edges.get(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing edge".into(),
                })?;
                resource = edge.attributes.clone();
            }
        }
        Ok(resource)
    }

    pub(crate) fn inherited_attributes(&self, id: NodeId) -> Result<Attributes, Conflict> {
        let mut chain = Vec::new();
        let mut current = id;
        while let Some(node) = self.nodes.get(current) {
            chain.push(node.attributes.clone());
            match node.parent {
                Some(parent) => current = parent,
                None => break,
            }
        }
        let mut result = Attributes::new();
        for attributes in chain.iter().rev() {
            for (key, value) in attributes.iter() {
                result.insert(key, value.clone());
            }
        }
        Ok(result)
    }

    pub(crate) fn apply(
        &mut self,
        command: &ResolvedCommand,
        revision: Revision,
    ) -> Result<crate::event::InverseOp, Conflict> {
        use crate::event::InverseOp;
        self.check_edge_rules(command)?;
        self.invalidate_visibility();
        match command {
            ResolvedCommand::AddNode {
                id,
                kind,
                parent,
                position,
                transform,
            } => {
                if self.nodes.contains(*id) {
                    return Err(Conflict::Invalid {
                        reason: "duplicate node".into(),
                    });
                }

                let mut node = Node::new(*kind, *transform, revision);
                node.parent = *parent;
                match parent {
                    Some(parent) => {
                        let parent_node =
                            self.nodes
                                .get_mut(*parent)
                                .ok_or_else(|| Conflict::Invalid {
                                    reason: "missing parent".into(),
                                })?;
                        let index = (*position as usize).min(parent_node.children.len());
                        parent_node.children.insert(index, *id);
                    }
                    None => {
                        self.root_ids.push(*id);
                        self.root_ids.sort();
                    }
                }
                self.nodes.insert(*id, node);
                self.version.insert(id.get().as_u128(), 1);
                self.refresh_bounds(*id);
                Ok(InverseOp::RemoveNode(*id))
            }
            ResolvedCommand::RemoveNode { id } => {
                let node = self
                    .nodes
                    .get(*id)
                    .cloned()
                    .ok_or_else(|| Conflict::Invalid {
                        reason: "missing node".into(),
                    })?;
                let index_in_parent = match node.parent {
                    Some(parent) => self
                        .nodes
                        .get(parent)
                        .map(|parent| {
                            parent
                                .children
                                .iter()
                                .position(|child| child == id)
                                .unwrap_or(0)
                        })
                        .unwrap_or(0),
                    None => self
                        .root_ids
                        .iter()
                        .position(|root| root == id)
                        .unwrap_or(0),
                };
                let subtree_ids = descendants(*id, &self.nodes);
                let mut saved_descendants: Vec<(NodeId, Node)> = subtree_ids
                    .iter()
                    .filter_map(|child| self.nodes.get(*child).map(|node| (*child, node.clone())))
                    .collect();
                saved_descendants.sort_by_key(|(id, _)| id.get().as_u128());
                let removed_keys: std::collections::BTreeSet<u128> = subtree_ids
                    .iter()
                    .copied()
                    .chain(std::iter::once(*id))
                    .map(|node_id| node_id.get().as_u128())
                    .collect();
                let mut saved_edges: Vec<(EdgeId, Edge)> = self
                    .edges
                    .iter()
                    .filter(|(_, edge)| {
                        removed_keys.contains(&edge.source.get().as_u128())
                            || removed_keys.contains(&edge.target.get().as_u128())
                    })
                    .map(|(key, edge)| (EdgeId::from_u128(*key), edge.clone()))
                    .collect();
                saved_edges.sort_by_key(|(id, _)| id.get().as_u128());
                let mut saved_components = Vec::new();
                let mut saved_text_buffers = Vec::new();
                for node_id in subtree_ids.iter().copied().chain(std::iter::once(*id)) {
                    for (schema, values) in self.components.components_for_node(node_id) {
                        saved_components.push((node_id, schema.id, values));
                    }
                    if let Some(buffer) = self.text_buffers.get(&node_id.get().as_u128()) {
                        saved_text_buffers.push((node_id, buffer.clone()));
                    }
                }
                self.remove_node_cascade(*id);
                Ok(InverseOp::RestoreNode {
                    id: *id,
                    node: Box::new(node),
                    index_in_parent,
                    descendants: saved_descendants,
                    edges: saved_edges,
                    components: saved_components,
                    text_buffers: saved_text_buffers,
                })
            }
            ResolvedCommand::ResizeNode {
                id,
                transform,
                mode,
            } => {
                if transform.size.is_empty() {
                    return Err(Conflict::Invalid {
                        reason: "invalid node size".into(),
                    });
                }
                let node = self.nodes.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing node".into(),
                })?;
                let inverse = InverseOp::RestoreSize {
                    id: *id,
                    transform: node.transform,
                    mode: node.size_adjust,
                };
                node.transform = *transform;
                node.size_adjust = *mode;
                self.bump_version(*id);
                self.refresh_subtree_bounds(*id);
                Ok(inverse)
            }
            ResolvedCommand::SetTransform { id, transform } => {
                let node = self.nodes.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing node".into(),
                })?;
                let old = node.transform;
                node.transform = *transform;
                self.bump_version(*id);
                self.refresh_subtree_bounds(*id);
                Ok(InverseOp::SetTransform { id: *id, old })
            }
            ResolvedCommand::SetNodeFlag { id, flag, enabled }
            | ResolvedCommand::SetNodeFlags {
                id,
                flags: flag,
                enabled,
            } => {
                let node = self.nodes.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing node".into(),
                })?;
                let old = node.flags;
                let mut flags = old;
                if *enabled {
                    flags.set(NodeFlags::from_bits(*flag));
                } else {
                    flags.clear(NodeFlags::from_bits(*flag));
                }
                node.flags = flags;
                self.bump_version(*id);
                Ok(InverseOp::SetFlags { id: *id, old })
            }
            ResolvedCommand::ConnectPorts {
                id,
                kind,
                connection,
            } => self.apply_connection(*id, Some(*kind), connection, revision),
            ResolvedCommand::ReconnectPorts { id, connection } => {
                self.apply_connection(*id, None, connection, revision)
            }
            ResolvedCommand::SetNodeContent { id, content, .. } => {
                let node = self.nodes.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing node".into(),
                })?;
                let old = if revision >= node.revision {
                    node.revision = revision;
                    std::mem::replace(&mut node.content, content.clone())
                } else {
                    node.content.clone()
                };
                self.bump_version(*id);
                self.refresh_bounds(*id);
                Ok(InverseOp::SetNodeContent { id: *id, old })
            }
            ResolvedCommand::SetNodeTags { id, tags } => {
                if tags.iter().any(|tag| tag.name.trim().is_empty()) {
                    return Err(Conflict::Invalid {
                        reason: "empty node tag name".into(),
                    });
                }
                let mut names = std::collections::BTreeSet::new();
                if tags.iter().any(|tag| !names.insert(tag.name.as_str())) {
                    return Err(Conflict::Invalid {
                        reason: "duplicate node tag name".into(),
                    });
                }
                let node = self.nodes.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing node".into(),
                })?;
                let old = std::mem::replace(&mut node.tags, tags.clone());
                self.bump_version(*id);
                Ok(InverseOp::SetNodeTags { id: *id, old })
            }
            ResolvedCommand::SetAttribute { target, key, value } => {
                self.validate_port_attribute(target, key, Some(value))?;
                let old = match target {
                    crate::AttributeTarget::Node(id) => {
                        let node = self.nodes.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                            reason: "missing node".into(),
                        })?;
                        let old = node.attributes.get(key).cloned();
                        node.attributes.insert(key.clone(), value.clone());
                        self.bump_version(*id);
                        old
                    }
                    crate::AttributeTarget::Edge(id) => {
                        let edge = self.edges.get_mut(*id).ok_or_else(|| Conflict::Invalid {
                            reason: "missing edge".into(),
                        })?;
                        let old = edge.attributes.get(key).cloned();
                        edge.attributes.insert(key.clone(), value.clone());
                        old
                    }
                };
                Ok(InverseOp::SetAttribute {
                    target: target.clone(),
                    key: key.clone(),
                    old,
                })
            }
            ResolvedCommand::SetParent {
                id,
                parent,
                position,
            } => {
                if let Some(parent) = parent
                    && would_cycle(*parent, *id, &self.nodes)
                {
                    // A cycle can be produced by a concurrent remote move.
                    // Applying it would corrupt the tree, so record the op for
                    // causal convergence but leave the current parent intact.
                    return Ok(InverseOp::None);
                }
                let node = self
                    .nodes
                    .get(*id)
                    .cloned()
                    .ok_or_else(|| Conflict::Invalid {
                        reason: "missing node".into(),
                    })?;
                let old_parent = node.parent;
                let old_position = match old_parent {
                    Some(parent) => self
                        .nodes
                        .get(parent)
                        .map(|parent| {
                            parent
                                .children
                                .iter()
                                .position(|child| child == id)
                                .unwrap_or(0)
                        })
                        .unwrap_or(0),
                    None => self
                        .root_ids
                        .iter()
                        .position(|root| root == id)
                        .unwrap_or(0),
                };
                if old_parent == *parent {
                    return Ok(InverseOp::None);
                }
                if let Some(old) = old_parent {
                    if let Some(node) = self.nodes.get_mut(old) {
                        node.children.retain(|child| child != id);
                    }
                } else {
                    self.root_ids.retain(|root| root != id);
                }
                match parent {
                    Some(parent) => {
                        let parent_node =
                            self.nodes
                                .get_mut(*parent)
                                .ok_or_else(|| Conflict::Invalid {
                                    reason: "missing parent".into(),
                                })?;
                        let index = (*position as usize).min(parent_node.children.len());
                        parent_node.children.insert(index, *id);
                    }
                    None => {
                        self.root_ids.push(*id);
                        self.root_ids.sort();
                    }
                }
                if let Some(node) = self.nodes.get_mut(*id) {
                    node.parent = *parent;
                }
                self.bump_version(*id);
                self.refresh_subtree_bounds(*id);
                Ok(InverseOp::SetParent {
                    id: *id,
                    old_parent,
                    old_position,
                })
            }
            ResolvedCommand::AddEdge {
                id,
                kind,
                source,
                target,
            } => {
                if self.edges.contains(*id)
                    || !self.nodes.contains(*source)
                    || !self.nodes.contains(*target)
                {
                    return Err(Conflict::Invalid {
                        reason: "invalid edge endpoints".into(),
                    });
                }

                self.edges.insert(
                    *id,
                    Edge {
                        kind: *kind,
                        source: *source,
                        target: *target,
                        flags: EdgeFlags::NONE,
                        attributes: Attributes::new(),
                        revision,
                    },
                );
                Ok(InverseOp::RemoveEdge(*id))
            }
            ResolvedCommand::RemoveEdge { id } => {
                let edge = self.edges.remove(*id).ok_or_else(|| Conflict::Invalid {
                    reason: "missing edge".into(),
                })?;
                Ok(InverseOp::RestoreEdge { id: *id, edge })
            }
            ResolvedCommand::SetComponent {
                node,
                component,
                values,
            } => {
                let old = self.components.get(*node, *component).cloned();
                self.components
                    .set(*node, *component, values.clone())
                    .map_err(|error| Conflict::Invalid {
                        reason: error.message,
                    })?;
                self.bump_version(*node);
                Ok(InverseOp::SetComponent {
                    node: *node,
                    component: *component,
                    old,
                })
            }
            ResolvedCommand::EditText { node, ops } => {
                if !self.nodes.contains(*node) {
                    return Err(Conflict::Invalid {
                        reason: "missing node".into(),
                    });
                }
                let old = self.text_buffers.get(&node.get().as_u128()).cloned();
                let buffer = self.text_buffers.entry(node.get().as_u128()).or_default();
                buffer.merge(ops);
                self.bump_version(*node);
                Ok(InverseOp::SetTextBuffer { node: *node, old })
            }
            ResolvedCommand::RenameNode { id, name } => {
                let node = self.nodes.get_mut(*id).ok_or(Conflict::Invalid {
                    reason: "missing node".into(),
                })?;
                let old = node.attributes.get("name").cloned();
                node.attributes
                    .insert("name", crate::AttrValue::Str(name.clone()));
                self.bump_version(*id);
                Ok(InverseOp::SetAttribute {
                    target: crate::AttributeTarget::Node(*id),
                    key: "name".into(),
                    old,
                })
            }
            ResolvedCommand::RemoveAttribute { target, key } => {
                self.validate_port_attribute(target, key, None)?;
                let old = match target {
                    crate::AttributeTarget::Node(id) => {
                        let node = self.nodes.get_mut(*id).ok_or(Conflict::Invalid {
                            reason: "missing node".into(),
                        })?;
                        let old = node.attributes.remove(key);
                        self.bump_version(*id);
                        old
                    }
                    crate::AttributeTarget::Edge(id) => {
                        let edge = self.edges.get_mut(*id).ok_or(Conflict::Invalid {
                            reason: "missing edge".into(),
                        })?;
                        edge.attributes.remove(key)
                    }
                };
                Ok(InverseOp::SetAttribute {
                    target: target.clone(),
                    key: key.clone(),
                    old,
                })
            }
            ResolvedCommand::RemoveComponent { node, component } => {
                let old = self.components.get(*node, *component).cloned();
                self.components.remove(*node, *component);
                self.bump_version(*node);
                Ok(InverseOp::SetComponent {
                    node: *node,
                    component: *component,
                    old,
                })
            }
            ResolvedCommand::ReorderChild {
                parent,
                id,
                position,
            } => {
                let children = match parent {
                    Some(parent_id) => {
                        &mut self
                            .nodes
                            .get_mut(*parent_id)
                            .ok_or(Conflict::Invalid {
                                reason: "missing parent".into(),
                            })?
                            .children
                    }
                    None => &mut self.root_ids,
                };
                let old_position =
                    children
                        .iter()
                        .position(|child| child == id)
                        .ok_or(Conflict::Invalid {
                            reason: "child not found".into(),
                        })?;
                let node = children.remove(old_position);
                let target = (*position as usize).min(children.len());
                children.insert(target, node);
                Ok(InverseOp::SetParent {
                    id: *id,
                    old_parent: *parent,
                    old_position,
                })
            }
            ResolvedCommand::Custom {
                target,
                operation,
                payload,
                ..
            } => {
                // The host/plugin is responsible for the side effect; the
                // inverse may be supplied in the payload under "inverse".
                let inverse = payload.get("inverse").cloned();
                Ok(InverseOp::Custom {
                    target: *target,
                    operation: operation.clone(),
                    inverse,
                })
            }
            // Compensating operations: the payload carries enough information
            // for every replica (local or remote) to reproduce the same result.
            ResolvedCommand::UndoTransaction { inverse_ops, .. } => {
                for inverse in inverse_ops.iter().rev() {
                    self.apply_inverse(inverse, revision);
                }
                Ok(InverseOp::None)
            }
            ResolvedCommand::RedoTransaction { payloads, .. } => {
                self.replay_commands(payloads, revision)?;
                Ok(InverseOp::None)
            }
        }
    }

    pub(crate) fn remove_node_cascade(&mut self, id: NodeId) {
        let mut ids = descendants(id, &self.nodes);
        ids.push(id);
        for node_id in &ids {
            let node_id = *node_id;
            if let Some(node) = self.nodes.remove(node_id)
                && let Some(parent) = node.parent
                && let Some(parent_node) = self.nodes.get_mut(parent)
            {
                parent_node.children.retain(|child| *child != node_id);
            }
            self.root_ids.retain(|root| *root != node_id);
            self.spatial.remove(node_id);
            self.components.remove_node(node_id);
            self.version.remove(&node_id.get().as_u128());
            self.text_buffers.remove(&node_id.get().as_u128());
        }
        self.edges.retain(|_, edge| {
            let mut targets = BTreeSet::new();
            for node_id in &ids {
                targets.insert(node_id.get().as_u128());
            }
            !targets.contains(&edge.source.get().as_u128())
                && !targets.contains(&edge.target.get().as_u128())
        });
    }

    pub(crate) fn bump_version(&mut self, id: NodeId) {
        let entry = self.version.entry(id.get().as_u128()).or_insert(0);
        *entry = entry.saturating_add(1);
    }

    pub(crate) fn refresh_bounds(&mut self, id: NodeId) {
        if let Some(bounds) = compute_world_bounds(id, &self.nodes) {
            self.spatial.upsert(id, bounds);
        }
    }

    pub(crate) fn refresh_subtree_bounds(&mut self, id: NodeId) {
        if self
            .nodes
            .get(id)
            .is_none_or(|node| node.children.is_empty())
        {
            self.refresh_bounds(id);
            return;
        }
        let mut ids = descendants(id, &self.nodes);
        ids.push(id);
        for node_id in ids {
            self.refresh_bounds(node_id);
        }
    }
}
