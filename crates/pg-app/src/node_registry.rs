//! Unified registry for built-in node kinds.
//!
//! This is the single source of truth for kind IDs, display names, ports and
//! default sizes. Adding a built-in kind should only require one entry here
//! plus its panel definition in `node_ui`; menus, shortcuts and creation all
//! read from this table.

use pg_model::{KindId, Size2D};

pub(crate) const RECT: u128 = 1;
pub(crate) const ELLIPSE: u128 = 2;
pub(crate) const TEXT: u128 = 3;
pub(crate) const IMAGE: u128 = 4;
pub(crate) const GROUP: u128 = pg_model::GROUP_KIND.get().as_u128();
pub(crate) const MEDIA_AUDIO: u128 = 7;
pub(crate) const MEDIA_VIDEO: u128 = 8;

pub(crate) const NOTE: u128 = crate::node_ui::NOTE;
pub(crate) const COMPOSITE: u128 = pg_model::COMPOSITE_KIND.get().as_u128();

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Body {
    Rectangle,
    Ellipse,
    Text,
    Image,
    Video,
    Audio,
    Group,
    Card,
    Composite,
}

type PortDefaults = (&'static str, &'static str, &'static str, Option<[u8; 3]>);
#[derive(Clone, Copy)]
pub(crate) struct NodeKindEntry {
    pub id: u128,
    pub name: fn() -> &'static str,
    pub body: Body,
    pub mode: pg_model::SizeAdjust,
    pub category: Category,
    pub aliases: &'static str,
    panel: Option<fn() -> &'static crate::node_ui::Panel>,
    ports: Option<PortDefaults>,
}

#[derive(Clone, Copy)]
pub(crate) enum Category {
    Basic,
    Media,
    Story,
}
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => crate::i18n::ui().category_basic,
            Self::Media => crate::i18n::ui().category_media,
            Self::Story => crate::i18n::ui().category_story,
        }
    }
}

impl NodeKindEntry {
    pub fn kind(self) -> KindId {
        KindId::from_u128(self.id)
    }
    pub fn panel(self) -> Option<&'static crate::node_ui::Panel> {
        self.panel.map(|f| f())
    }
    pub fn ports(self) -> Option<Vec<pg_model::Port>> {
        if self.body == Body::Group || self.body == Body::Composite {
            return Some(vec![]);
        }
        use pg_model::{
            Port,
            PortDirection::{Input, Output},
            PortSide,
        };
        let (input, output, label, color) = self.ports.unwrap_or(("*", "*", "", None));
        let mut ports = Vec::from(pg_model::ports::four_sided_ports(input, output));
        ports.extend([
            Port::new("out_left", Output, output).on(PortSide::Left),
            Port::new("in_right", Input, input).on(PortSide::Right),
            Port::new("out_top", Output, output).on(PortSide::Top),
            Port::new("in_bottom", Input, input).on(PortSide::Bottom),
        ]);
        for port in &mut ports {
            if port.direction == Output && !label.is_empty() {
                port.label = label.into();
                port.color = color;
            } else if input == "image" {
                port.label = "参考图".into();
                port.color = Some([177, 119, 232]);
            }
        }
        Some(ports)
    }
}

const SHAPE_SIZE: (f64, f64) = crate::app_state::DEFAULT_SHAPE_SIZE;

const ENTRIES: &[NodeKindEntry] = {
    use Category::*;
    use pg_model::SizeAdjust::*;
    const BASIC: NodeKindEntry = NodeKindEntry {
        id: RECT,
        name: || crate::i18n::ui().rectangle,
        body: Body::Rectangle,
        mode: Manual,
        category: Basic,
        aliases: "rectangle rect 矩形",
        panel: None,
        ports: None,
    };
    const TEXT_PORTS: Option<PortDefaults> = Some(("*", "text", "文本", Some([66, 149, 240])));
    &[
        BASIC,
        NodeKindEntry {
            id: ELLIPSE,
            name: || crate::i18n::ui().ellipse,
            body: Body::Ellipse,
            aliases: "ellipse oval 椭圆",
            ..BASIC
        },
        NodeKindEntry {
            id: TEXT,
            name: || crate::i18n::ui().text,
            body: Body::Text,
            mode: Auto,
            aliases: "text 文本 文字",
            ports: TEXT_PORTS,
            ..BASIC
        },
        NodeKindEntry {
            id: IMAGE,
            name: || crate::i18n::ui().image,
            body: Body::Image,
            category: Media,
            aliases: "image picture 图片 图像",
            ports: Some(("*", "image", "图像", Some([177, 119, 232]))),
            ..BASIC
        },
        NodeKindEntry {
            id: COMPOSITE,
            name: || crate::i18n::ui().composite_note,
            body: Body::Composite,
            mode: Auto,
            category: Story,
            aliases: "composite note math formula 复合 笔记 公式",
            panel: Some(crate::node_ui::composite_panel),
            ports: None,
        },
        NodeKindEntry {
            id: NOTE,
            name: || crate::i18n::ui().note_panel_title,
            body: Body::Card,
            mode: Auto,
            category: Story,
            aliases: "note memo 笔记",
            panel: Some(crate::node_ui::note_panel),
            ports: TEXT_PORTS,
        },
        NodeKindEntry {
            id: GROUP,
            name: || crate::i18n::ui().group,
            body: Body::Group,
            aliases: "group 分组",
            ..BASIC
        },
        NodeKindEntry {
            id: MEDIA_VIDEO,
            name: || crate::i18n::ui().video,
            body: Body::Video,
            category: Media,
            aliases: "video 视频",
            ports: Some(("*", "video", "视频", Some([240, 160, 80]))),
            ..BASIC
        },
        NodeKindEntry {
            id: MEDIA_AUDIO,
            name: || crate::i18n::ui().audio,
            body: Body::Audio,
            category: Media,
            aliases: "audio 音频",
            ports: Some(("*", "audio", "音频", Some([120, 200, 140]))),
            ..BASIC
        },
    ]
};

pub(crate) struct NodeKindRegistry;
impl NodeKindRegistry {
    pub fn all() -> impl Iterator<Item = &'static NodeKindEntry> {
        ENTRIES.iter()
    }
    pub fn creatable() -> impl Iterator<Item = &'static NodeKindEntry> {
        Self::all().filter(|entry| entry.body != Body::Group)
    }
    pub fn entry(kind: KindId) -> Option<&'static NodeKindEntry> {
        ENTRIES
            .iter()
            .find(|entry| entry.id == kind.get().as_u128())
    }
    pub fn kind_name(kind: KindId) -> &'static str {
        Self::entry(kind).map_or(crate::i18n::ui().node, |entry| (entry.name)())
    }
    pub fn default_size(kind: KindId) -> Size2D {
        Self::entry(kind)
            .and_then(|e| e.panel())
            .map(|p| p.size(false))
            .unwrap_or_else(|| Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_kinds_are_registered_once() {
        let ids: Vec<_> = NodeKindRegistry::all().map(|entry| entry.id).collect();
        assert_eq!(
            ids,
            [
                RECT,
                ELLIPSE,
                TEXT,
                IMAGE,
                COMPOSITE,
                NOTE,
                GROUP,
                MEDIA_VIDEO,
                MEDIA_AUDIO
            ]
        );
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn group_is_registered_but_created_only_from_selection() {
        assert_eq!(NodeKindRegistry::creatable().count(), ENTRIES.len() - 1);
        assert!(NodeKindRegistry::entry(pg_model::GROUP_KIND).unwrap().body == Body::Group);
        assert!(NodeKindRegistry::entry(KindId::from_u128(99)).is_none());
    }

    #[test]
    fn composite_is_registered_without_ports() {
        let entry = NodeKindRegistry::entry(pg_model::COMPOSITE_KIND).unwrap();
        assert!(matches!(entry.body, Body::Composite));
        assert_eq!(entry.ports().unwrap(), Vec::new());
    }

    #[test]
    fn legacy_kind_ids_skip_retired_storyboard() {
        assert_eq!(RECT, 1);
        assert_eq!(ELLIPSE, 2);
        assert_eq!(TEXT, 3);
        assert_eq!(IMAGE, 4);
        // 5 was the removed storyboard kind; it stays unassigned.
        assert_eq!(GROUP, 6);
        assert_eq!(MEDIA_AUDIO, 7);
        assert_eq!(MEDIA_VIDEO, 8);
        assert_eq!(COMPOSITE, 10);
    }

    #[test]
    fn default_sizes_match_shape_and_panel_kinds() {
        assert_eq!(
            NodeKindRegistry::default_size(KindId::from_u128(RECT)),
            Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1),
        );
        let note_size = crate::node_ui::panel(KindId::from_u128(NOTE))
            .unwrap()
            .size(false);
        assert_eq!(
            NodeKindRegistry::default_size(KindId::from_u128(NOTE)),
            note_size,
        );
    }
}
