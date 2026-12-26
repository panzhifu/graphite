//! Built-in seed document and node kinds used by the app.

use pg_model::{ActorId, Document, DocumentId, PluginRegistry};
use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

/// Display name of a node kind registered by [`seed_document`].
pub(crate) fn kind_name_with(kind: pg_model::KindId, plugins: &pg_model::PluginRegistry) -> String {
    crate::node_registry::NodeKindRegistry::kind_name_with(kind, plugins)
}

pub fn kind_name(kind: pg_model::KindId) -> &'static str {
    crate::node_registry::NodeKindRegistry::kind_name(kind)
}

/// Project-specific port defaults. Built-in content nodes are portless; a
/// plugin can opt into typed port connections through `NodeTypeDescriptor`.
pub(crate) fn ports_for_kind(
    kind: pg_model::KindId,
    plugins: &pg_model::PluginRegistry,
) -> Option<Vec<pg_model::Port>> {
    crate::node_registry::NodeKindRegistry::ports(kind, plugins)
}

pub(crate) fn seed_document() -> (Document, PluginRegistry) {
    seed_with_font(CanvasFont::default())
}

/// Shared by the workspace panes and their built-in text renderer.
#[derive(Clone)]
pub(crate) struct CanvasFont(Arc<AtomicI32>);

impl Default for CanvasFont {
    fn default() -> Self {
        Self(Arc::new(AtomicI32::new(
            pg_config::AppearanceConfig::default().font_size as i32,
        )))
    }
}

impl CanvasFont {
    pub(crate) fn set(&self, size: u32) {
        self.0.store(size.clamp(8, 72) as i32, Ordering::Relaxed);
    }

    pub(crate) fn size(&self) -> i32 {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn resolve(&self, style: &pg_model::NodeStyle) -> i32 {
        style.font_size.unwrap_or_else(|| self.size()).max(1)
    }
}

pub(crate) fn seed_with_font(_font: CanvasFont) -> (Document, PluginRegistry) {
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
            crate::node_registry::NodeKindRegistry::behaviors()
                .map(|entry| entry.kind())
                .collect()
        }
        fn node_type(&self, kind: KindId) -> Option<pg_model::NodeTypeDescriptor> {
            let name = kind_name(kind).to_string();
            let size = {
                let panel = crate::node_registry::NodeKindRegistry::entry(kind)
                    .and_then(|entry| entry.panel());
                panel.map_or_else(
                    || {
                        let (w, h) = crate::app_state::DEFAULT_SHAPE_SIZE;
                        pg_model::Size2D::from_f64(w, h)
                    },
                    |panel| panel.size(false),
                )
            };
            let entry = crate::node_registry::NodeKindRegistry::entry(kind);
            Some(pg_model::NodeTypeDescriptor {
                kind,
                display_name: name,
                icon: None,
                default_size: (size.width.to_f64(), size.height.to_f64()),
                aliases: entry.map_or_else(Vec::new, |e| {
                    e.aliases.split_whitespace().map(str::to_owned).collect()
                }),
                creatable: entry.is_some_and(|e| {
                    e.body != crate::node_registry::Body::Group && e.is_user_creatable()
                }),
                ports: entry.and_then(|e| e.ports()),
            })
        }
        fn operations(&self) -> Vec<pg_model::NodeOperationDescriptor> {
            vec![pg_model::NodeOperationDescriptor {
                id: "shape.set_label".into(),
                label: "编辑标签".into(),
                kind: Some(KindId::from_u128(crate::node_registry::COMPOSITE)),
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
                kind: KindId::from_u128(crate::node_registry::COMPOSITE),
                version: 1,
                fields: vec![FieldDef {
                    name: "label".into(),
                    field_type: FieldType::Str,
                    required: false,
                }],
            }]
        }
        fn render(&self, view: &pg_model::NodeView) -> Option<RenderDescriptor> {
            use crate::node_registry::{Body, NodeKindRegistry};
            let kind = view.kind;
            let body = NodeKindRegistry::entry(kind)?.body;
            let style = pg_model::resolve_style_from_attributes(&view.attributes);
            let fallback = pg_model::default_style_for_kind(kind);
            if body == Body::Image {
                let attr = |key: &str| {
                    view.attributes
                        .get(key)
                        .and_then(|value| match value {
                            pg_model::AttrValue::Str(text) => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_default()
                };
                let asset_hash = attr("asset_hash");
                Some(RenderDescriptor::Image {
                    asset_hash,
                    mime: {
                        let mime = attr("mime");
                        if mime.is_empty() {
                            "image/png".into()
                        } else {
                            mime
                        }
                    },
                })
            } else if matches!(body, Body::Video | Body::Audio) {
                let attr = |key: &str| {
                    view.attributes
                        .get(key)
                        .and_then(AttrValue::as_str)
                        .filter(|text| !text.is_empty())
                };
                // Media created from the menu has a placeholder until an asset is attached.
                let asset_hash = attr("asset_hash").unwrap_or_default().to_owned();
                if body == Body::Video {
                    Some(RenderDescriptor::Video {
                        asset_hash,
                        mime: attr("mime").unwrap_or("video/mp4").to_owned(),
                        poster_hash: attr("poster_hash").unwrap_or_default().to_owned(),
                    })
                } else {
                    Some(RenderDescriptor::Audio {
                        asset_hash,
                        mime: attr("mime").unwrap_or("audio/mpeg").to_owned(),
                    })
                }
            } else {
                Some(RenderDescriptor::Rect {
                    corner_radius: style.corner_radius.max(fallback.corner_radius),
                    fill: style.fill.or(fallback.fill),
                    stroke: style
                        .stroke
                        .or(fallback.stroke)
                        .map(|color| pg_model::Stroke {
                            color,
                            width: style.stroke_width,
                        }),
                })
            }
        }
    }

    let mut document = crate::mindmap::attach(Document::new(DocumentId::new()));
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
    document.policies_mut().add(Policy {
        id: "editor-delete".into(),
        effect: Decision::Allow,
        resource: pg_model::Attributes::new(),
        actor: [("role".to_owned(), AttrValue::Str("editor".into()))]
            .into_iter()
            .collect(),
        actions: vec![pg_model::Action::Delete],
    });

    let mut plugins = PluginRegistry::new();
    plugins
        .register_with_content(
            Box::new(ShapePlugin),
            &[
                graphite_notes::SIMPLE_NOTE_KIND,
                graphite_notes::COMPOSITE_KIND,
            ],
        )
        .expect("built-in shape kinds must be unique");
    (document, plugins)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{AttrValue, Attributes, NodeView, RenderDescriptor, Transform2D};

    fn image_view(attributes: Attributes) -> NodeView {
        NodeView {
            id: pg_model::NodeId::from_u128(1),
            kind: pg_model::KindId::from_u128(crate::node_registry::IMAGE),
            transform: Transform2D::at(0.0, 0.0, 100.0, 100.0),
            hidden: false,
            locked: false,
            attributes,
            components: vec![],
            tags: Vec::new(),
            content: Default::default(),
        }
    }

    #[test]
    fn image_kind_emits_image_descriptor_with_mime() {
        let (_, plugins) = seed_document();
        let attributes: Attributes = [
            ("asset_hash".to_string(), AttrValue::Str("deadbeef".into())),
            ("mime".to_string(), AttrValue::Str("image/png".into())),
        ]
        .into_iter()
        .collect();

        match plugins.render(&image_view(attributes)) {
            Some(RenderDescriptor::Image { asset_hash, mime }) => {
                assert_eq!(asset_hash, "deadbeef");
                assert_eq!(mime, "image/png");
            }
            other => panic!("expected image descriptor, got {other:?}"),
        }
    }

    #[test]
    fn image_kind_without_hash_is_a_visible_placeholder() {
        let (_, plugins) = seed_document();
        assert!(
            matches!(plugins.render(&image_view(Attributes::new())),Some(RenderDescriptor::Image{asset_hash,..}) if asset_hash.is_empty())
        );
    }

    #[test]
    fn image_kind_defaults_to_png_mime() {
        let (_, plugins) = seed_document();
        let attributes: Attributes = [("asset_hash".to_string(), AttrValue::Str("abc".into()))]
            .into_iter()
            .collect();
        match plugins.render(&image_view(attributes)) {
            Some(RenderDescriptor::Image { mime, .. }) => assert_eq!(mime, "image/png"),
            other => panic!("expected image descriptor, got {other:?}"),
        }
    }
}
