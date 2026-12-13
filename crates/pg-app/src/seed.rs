//! Built-in seed document and node kinds used by the app.

use pg_model::{ActorId, Document, DocumentId, PluginRegistry};

/// Display name of a node kind registered by [`seed_document`].
pub fn kind_name(kind: pg_model::KindId) -> &'static str {
    match kind.get().as_u128() {
        1 => "Rectangle",
        2 => "Ellipse",
        3 => "Text",
        _ => "Node",
    }
}

pub(crate) fn seed_document() -> (Document, PluginRegistry) {
    use pg_model::{
        AttrValue, ComponentSchema, Decision, FieldDef, FieldType, KindId, Plugin, Policy,
        Principal, PrincipalKind, RenderDescriptor,
    };

    struct ShapePlugin;
    impl Plugin for ShapePlugin {
        fn id(&self) -> &str {
            "builtin-shape"
        }
        fn node_kinds(&self) -> Vec<KindId> {
            vec![
                KindId::from_u128(1),
                KindId::from_u128(2),
                KindId::from_u128(3),
            ]
        }
        fn node_type(&self, kind: KindId) -> Option<pg_model::NodeTypeDescriptor> {
            let name = kind_name(kind).to_string();
            Some(pg_model::NodeTypeDescriptor {
                kind,
                display_name: name,
                icon: None,
                default_size: (160.0, 100.0),
            })
        }
        fn operations(&self) -> Vec<pg_model::NodeOperationDescriptor> {
            vec![pg_model::NodeOperationDescriptor {
                id: "shape.set_label".into(),
                label: "编辑标签".into(),
                kind: Some(KindId::from_u128(3)),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {"label": {"type": "string"}},
                    "required": ["label"]
                }),
            }]
        }
        fn component_schemas(&self) -> Vec<ComponentSchema> {
            vec![ComponentSchema {
                id: pg_model::ComponentId::from_u128(1),
                kind: KindId::from_u128(1),
                version: 1,
                fields: vec![FieldDef {
                    name: "label".into(),
                    field_type: FieldType::Str,
                    required: false,
                }],
            }]
        }
        fn render(&self, view: &pg_model::NodeView) -> Option<RenderDescriptor> {
            let kind = view.kind;
            if kind == KindId::from_u128(2) {
                Some(RenderDescriptor::Ellipse {
                    fill: Some(pg_model::Color::rgba(140, 70, 120, 255)),
                    stroke: Some(pg_model::Stroke {
                        color: pg_model::Color::rgba(200, 130, 180, 255),
                        width: 2,
                    }),
                })
            } else if kind == KindId::from_u128(3) {
                Some(RenderDescriptor::Text {
                    body: view
                        .attributes
                        .get("label")
                        .and_then(|value| match value {
                            pg_model::AttrValue::Str(text) => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_else(|| "Text".into()),
                    size: 18,
                    color: pg_model::Color::rgba(230, 230, 235, 255),
                })
            } else {
                Some(RenderDescriptor::Rect {
                    corner_radius: 6,
                    fill: Some(pg_model::Color::rgba(45, 90, 140, 255)),
                    stroke: Some(pg_model::Stroke {
                        color: pg_model::Color::rgba(90, 150, 210, 255),
                        width: 2,
                    }),
                })
            }
        }
    }

    let mut document = Document::new(DocumentId::new());
    let actor = ActorId::from_u128(1);
    document.set_local_actor(actor);
    let mut principal = Principal::new(actor, PrincipalKind::Agent);
    principal
        .attributes
        .insert("role", AttrValue::Str("editor".into()));
    document.register_principal(principal);
    document.policies_mut().add(Policy {
        id: "allow".into(),
        effect: Decision::Allow,
        resource: pg_model::Attributes::new(),
        actor: pg_model::Attributes::new(),
        actions: vec![pg_model::Action::Create, pg_model::Action::Write],
    });

    let mut plugins = PluginRegistry::new();
    plugins.register(Box::new(ShapePlugin));
    (document, plugins)
}
