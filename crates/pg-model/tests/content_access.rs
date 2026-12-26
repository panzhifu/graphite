use pg_model::*;
use std::sync::{Arc, Mutex};

const KIND: KindId = KindId::from_u128(77);
const OTHER: KindId = KindId::from_u128(78);
const NODE: NodeId = NodeId::from_u128(1);

#[derive(Clone)]
struct Probe {
    name: &'static str,
    seen: Arc<Mutex<Vec<NodeContent>>>,
    reject: bool,
}

impl Probe {
    fn new(name: &'static str, reject: bool) -> Self {
        Self {
            name,
            seen: Default::default(),
            reject,
        }
    }
    fn observe(&self, content: &NodeContent) {
        self.seen.lock().unwrap().push(content.clone());
    }
}

impl Plugin for Probe {
    fn id(&self) -> &str {
        self.name
    }
    fn node_kinds(&self) -> Vec<KindId> {
        vec![KIND, OTHER]
    }
    fn component_schemas(&self) -> Vec<ComponentSchema> {
        vec![]
    }
    fn render(&self, view: &NodeView) -> Option<RenderDescriptor> {
        self.observe(&view.content);
        None
    }
    fn invoke(
        &self,
        _: KindId,
        _: &str,
        _: &serde_json::Value,
        view: &NodeView,
    ) -> Option<serde_json::Value> {
        self.observe(&view.content);
        None
    }
    fn validate(
        &self,
        _: ActorId,
        _: Action,
        cmd: &ResolvedCommand,
    ) -> Result<(), ValidationError> {
        let ResolvedCommand::SetNodeContent {
            id,
            content,
            expected_version,
        } = cmd
        else {
            panic!("unexpected command")
        };
        assert_eq!((*id, *expected_version), (NODE, 9));
        self.observe(content);
        if self.reject {
            return Err(ValidationError {
                reason: "blocked".into(),
            });
        }
        Ok(())
    }
}

#[test]
fn only_host_granted_instance_and_kind_receive_content_and_validation_still_rejects() {
    let owner = Probe::new("owner", false);
    let other = Probe::new("overlay", true);
    let mut registry = PluginRegistry::new();
    registry
        .register_with_content(Box::new(owner.clone()), &[KIND])
        .unwrap();
    assert!(
        registry
            .register_with_content(Box::new(owner.clone()), &[OTHER])
            .is_err()
    );
    registry.register(Box::new(other.clone()));
    let raw = NodeContent::new(17, vec![0, 255, 128]);
    for kind in [KIND, OTHER] {
        let view = NodeView {
            id: NODE,
            kind,
            transform: Transform2D::identity(),
            hidden: false,
            locked: false,
            attributes: Attributes::new(),
            components: vec![],
            tags: Vec::new(),
            content: raw.clone(),
        };
        registry.render(&view);
        registry.invoke(kind, "edit", &serde_json::Value::Null, &view);
        assert_eq!(view.content, raw);
    }
    let cmd = ResolvedCommand::SetNodeContent {
        id: NODE,
        content: raw.clone(),
        expected_version: 9,
    };
    let error = registry
        .validate(ActorId::from_u128(7), Action::Write, &cmd)
        .unwrap_err();
    assert_eq!(error.reason, "blocked");
    let empty = NodeContent::default();
    assert_eq!(
        *owner.seen.lock().unwrap(),
        [
            raw.clone(),
            raw,
            empty.clone(),
            empty.clone(),
            empty.clone()
        ]
    );
    assert_eq!(*other.seen.lock().unwrap(), vec![empty; 5]);
    for marker in [
        ResolvedCommand::RedoTransaction {
            transaction: TransactionId::new(),
            payloads: vec![cmd],
        },
        ResolvedCommand::UndoTransaction {
            transaction: TransactionId::new(),
            inverse_ops: vec![InverseOp::SetNodeContent {
                id: NODE,
                old: NodeContent::new(1, vec![9]),
            }],
        },
    ] {
        assert!(
            registry
                .validate(ActorId::from_u128(7), Action::Write, &marker)
                .is_err()
        );
    }
}
