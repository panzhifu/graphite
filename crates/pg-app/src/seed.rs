//! Built-in seed document and node kinds used by the app.

use pg_model::{ActorId, Document, DocumentId, PluginRegistry};

/// Display name of a node kind registered by [`seed_document`].
pub fn kind_name(kind: pg_model::KindId) -> &'static str {
    crate::node_registry::NodeKindRegistry::kind_name(kind)
}

/// Project-specific defaults for newly created nodes. None uses the model's
/// four-sided layout. An empty list explicitly disables all ports.
pub(crate) fn ports_for_kind(kind: pg_model::KindId) -> Option<Vec<pg_model::Port>> {
    use pg_model::PortDirection;
    let (input, output, label, color) = match kind.get().as_u128() {
        crate::node_registry::STORYBOARD => ("image", "shot", "分镜", None),
        crate::node_registry::TEXT => ("*", "text", "文本", Some([66, 149, 240])),
        crate::node_registry::IMAGE => ("*", "image", "图像", Some([177, 119, 232])),
        crate::node_registry::MEDIA_VIDEO => ("*", "video", "视频", Some([240, 160, 80])),
        crate::node_registry::MEDIA_AUDIO => ("*", "audio", "音频", Some([120, 200, 140])),
        crate::node_registry::GROUP => return Some(vec![]),
        _ => return None,
    };
    let mut ports = pg_model::ports::four_sided_ports(input, output);
    for port in &mut ports {
        if port.direction == PortDirection::Output {
            port.label = label.into();
            port.color = color;
        } else if input == "image" {
            port.label = "参考图".into();
            port.color = Some([177, 119, 232]);
        }
    }
    Some(ports.into())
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
            crate::node_registry::NodeKindRegistry::all()
                .map(|entry| entry.kind())
                .collect()
        }
        fn node_type(&self, kind: KindId) -> Option<pg_model::NodeTypeDescriptor> {
            let name = kind_name(kind).to_string();
            let size = crate::node_registry::NodeKindRegistry::default_size(kind);
            Some(pg_model::NodeTypeDescriptor {
                kind,
                display_name: name,
                icon: None,
                default_size: (size.width.to_f64(), size.height.to_f64()),
            })
        }
        fn operations(&self) -> Vec<pg_model::NodeOperationDescriptor> {
            vec![pg_model::NodeOperationDescriptor {
                id: "shape.set_label".into(),
                label: "编辑标签".into(),
                kind: Some(KindId::from_u128(crate::node_registry::TEXT)),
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
                kind: KindId::from_u128(crate::node_registry::RECT),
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
            let style = pg_model::resolve_style_from_attributes(&view.attributes);
            let fallback = pg_model::default_style_for_kind(kind);
            let fill = style.fill.or(fallback.fill);
            let stroke = style
                .stroke
                .or(fallback.stroke)
                .map(|color| pg_model::Stroke {
                    color,
                    width: style.stroke_width,
                });
            if kind == KindId::from_u128(crate::node_registry::ELLIPSE) {
                Some(RenderDescriptor::Ellipse { fill, stroke })
            } else if kind == KindId::from_u128(crate::node_registry::TEXT) {
                Some(RenderDescriptor::Text {
                    body: view
                        .attributes
                        .get("label")
                        .and_then(|value| match value {
                            pg_model::AttrValue::Str(text) => Some(text.clone()),
                            _ => None,
                        })
                        .unwrap_or_else(|| crate::i18n::ui().text.into()),
                    size: style.font_size.or(fallback.font_size).unwrap_or(18),
                    color: style
                        .text_color
                        .or(fallback.text_color)
                        .unwrap_or_else(|| pg_model::Color::rgba(230, 230, 235, 255)),
                })
            } else if kind == KindId::from_u128(crate::node_registry::IMAGE) {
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
                if asset_hash.is_empty() {
                    None
                } else {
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
                }
            } else if matches!(
                kind.get().as_u128(),
                crate::node_registry::MEDIA_VIDEO | crate::node_registry::MEDIA_AUDIO
            ) {
                let attr = |key: &str| {
                    view.attributes
                        .get(key)
                        .and_then(AttrValue::as_str)
                        .filter(|text| !text.is_empty())
                };
                // Media created from the menu has a placeholder until an asset is attached.
                let asset_hash = attr("asset_hash").unwrap_or_default().to_owned();
                if kind == KindId::from_u128(crate::node_registry::MEDIA_VIDEO) {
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
                    fill,
                    stroke,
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
    plugins.register(Box::new(ShapePlugin));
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
    fn image_kind_without_hash_renders_nothing() {
        let (_, plugins) = seed_document();
        assert!(plugins.render(&image_view(Attributes::new())).is_none());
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
