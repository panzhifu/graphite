//! Built-in seed document and node kinds used by the app.

use pg_model::{ActorId, Document, DocumentId, PluginRegistry};

/// Stable node-kind IDs for media resources.
pub(crate) const MEDIA_VIDEO: u128 = 6;
pub(crate) const MEDIA_AUDIO: u128 = 7;

/// Display name of a node kind registered by [`seed_document`].
pub fn kind_name(kind: pg_model::KindId) -> &'static str {
    match kind.get().as_u128() {
        1 => crate::i18n::ui().rectangle,
        2 => crate::i18n::ui().ellipse,
        3 => crate::i18n::ui().text,
        4 => crate::i18n::ui().image,
        crate::seed::MEDIA_VIDEO => crate::i18n::ui().video,
        crate::seed::MEDIA_AUDIO => crate::i18n::ui().audio,
        crate::node_ui::STORYBOARD => crate::i18n::ui().storyboard,
        _ => crate::i18n::ui().node,
    }
}

/// Project-specific defaults for newly created nodes. None uses the model's
/// four-sided layout. An empty list explicitly disables all ports.
pub(crate) fn ports_for_kind(kind: pg_model::KindId) -> Option<Vec<pg_model::Port>> {
    use pg_model::PortDirection;
    let (input, output, label, color) = match kind.get().as_u128() {
        crate::node_ui::STORYBOARD => ("image", "shot", "分镜", None),
        3 => ("*", "text", "文本", Some([66, 149, 240])),
        4 => ("*", "image", "图像", Some([177, 119, 232])),
        crate::seed::MEDIA_VIDEO => ("*", "video", "视频", Some([240, 160, 80])),
        crate::seed::MEDIA_AUDIO => ("*", "audio", "音频", Some([120, 200, 140])),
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
            vec![
                KindId::from_u128(1),
                KindId::from_u128(2),
                KindId::from_u128(3),
                KindId::from_u128(4),
                KindId::from_u128(crate::seed::MEDIA_VIDEO),
                KindId::from_u128(crate::seed::MEDIA_AUDIO),
                KindId::from_u128(crate::node_ui::STORYBOARD),
            ]
        }
        fn node_type(&self, kind: KindId) -> Option<pg_model::NodeTypeDescriptor> {
            let name = kind_name(kind).to_string();
            Some(pg_model::NodeTypeDescriptor {
                kind,
                display_name: name,
                icon: None,
                default_size: crate::node_ui::panel(kind)
                    .map(|spec| {
                        let size = spec.size(false);
                        (size.width.to_f64(), size.height.to_f64())
                    })
                    .unwrap_or((160., 100.)),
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
                        .unwrap_or_else(|| crate::i18n::ui().text.into()),
                    size: 18,
                    color: pg_model::Color::rgba(230, 230, 235, 255),
                })
            } else if kind == KindId::from_u128(4) {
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
            } else if kind == KindId::from_u128(crate::seed::MEDIA_VIDEO) {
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
                    Some(RenderDescriptor::Video {
                        asset_hash,
                        mime: {
                            let mime = attr("mime");
                            if mime.is_empty() {
                                "video/mp4".into()
                            } else {
                                mime
                            }
                        },
                        poster_hash: attr("poster_hash"),
                    })
                }
            } else if kind == KindId::from_u128(crate::seed::MEDIA_AUDIO) {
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
                    Some(RenderDescriptor::Audio {
                        asset_hash,
                        mime: {
                            let mime = attr("mime");
                            if mime.is_empty() {
                                "audio/mpeg".into()
                            } else {
                                mime
                            }
                        },
                    })
                }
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
            kind: pg_model::KindId::from_u128(4),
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
