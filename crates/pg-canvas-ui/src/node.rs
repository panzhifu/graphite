use pg_model::{Document, DocumentId, KindId, NodeFlags, NodeId, Point2D};
use std::collections::{BTreeMap, btree_map::Entry};

pub struct NodeUi<P, I> {
    pub paint: P,
    pub press: I,
}

pub struct NodeRegistry<P, I>(BTreeMap<KindId, NodeUi<P, I>>);

impl<P, I> Default for NodeRegistry<P, I> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

pub enum Presentation<'a, P, I> {
    Custom(&'a NodeUi<P, I>),
    Descriptor,
    ReadOnly,
}

impl<P, I> NodeRegistry<P, I> {
    pub fn register(&mut self, kind: KindId, ui: NodeUi<P, I>) -> bool {
        let Entry::Vacant(slot) = self.0.entry(kind) else {
            return false;
        };
        slot.insert(ui);
        true
    }
    pub fn presentation(&self, kind: KindId, known: bool) -> Presentation<'_, P, I> {
        match self.0.get(&kind) {
            Some(ui) => Presentation::Custom(ui),
            None if known => Presentation::Descriptor,
            None => Presentation::ReadOnly,
        }
    }
    /// An internal control gets first refusal. Only None permits a canvas gesture.
    pub fn press<A>(
        &self,
        doc: &Document,
        at: Point2D,
        hit: impl FnOnce(&I, NodeId, Point2D) -> Option<A>,
    ) -> Option<A> {
        let id = pg_interaction::tool::hit_test(doc, at)?;
        let ui = self.0.get(&doc.nodes().get(id)?.kind)?;
        let origin = doc.spatial().bounds_of(id)?.rect.origin;
        hit(&ui.press, id, Point2D::ORIGIN + origin.vector_to(at))
    }
}

/// A single pointer owner. Dropping the capture cancels without submitting a change.
pub struct Capture<T> {
    document: DocumentId,
    owner: NodeId,
    kind: KindId,
    version: u64,
    state: T,
}
impl<T> Capture<T> {
    pub fn begin(doc: &Document, id: NodeId, state: T) -> Option<Self> {
        let node = doc.nodes().get(id)?;
        (doc.is_node_visible(id) && !node.flags.contains(NodeFlags::LOCKED)).then(|| Self {
            document: doc.id,
            owner: id,
            kind: node.kind,
            version: doc.version_of(id),
            state,
        })
    }
    pub fn state(&self) -> &T {
        &self.state
    }
    pub fn update(&mut self, doc: &Document) -> Option<&mut T> {
        (self.document == doc.id
            && doc.version_of(self.owner) == self.version
            && doc.is_node_visible(self.owner)
            && doc
                .nodes()
                .get(self.owner)
                .is_some_and(|n| n.kind == self.kind && !n.flags.contains(NodeFlags::LOCKED)))
        .then_some(&mut self.state)
    }
    pub fn release(mut self, doc: &Document) -> Option<T> {
        self.update(doc)?;
        Some(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_kind_keeps_pair_and_unknown_is_read_only() {
        let mut registry = NodeRegistry::default();
        let kind = KindId::new();
        assert!(matches!(
            registry.presentation(kind, false),
            Presentation::ReadOnly
        ));
        assert!(matches!(
            registry.presentation(kind, true),
            Presentation::Descriptor
        ));
        assert!(registry.register(kind, NodeUi { paint: 1, press: 2 }));
        assert!(!registry.register(kind, NodeUi { paint: 3, press: 4 }));
        let Presentation::Custom(ui) = registry.presentation(kind, false) else {
            panic!()
        };
        assert_eq!((ui.paint, ui.press), (1, 2));
    }
}
