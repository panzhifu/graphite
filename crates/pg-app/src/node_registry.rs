//! Unified registry for built-in node kinds.
//!
//! This is the single source of truth for kind IDs, display names, ports and
//! default sizes. Adding a built-in kind should only require one entry here
//! plus its panel definition in `node_ui`; menus, shortcuts and creation all
//! read from this table.

use pg_model::{KindId, PluginRegistry, Size2D};
use std::borrow::Cow;

// Kind IDs 1..3 were the retired rectangle / ellipse / text kinds.
pub(crate) const IMAGE: u128 = 4;
#[cfg(test)]
pub(crate) const IMAGE_ID: KindId = KindId::from_u128(IMAGE);
pub(crate) const GROUP: u128 = pg_model::GROUP_KIND.get().as_u128();
pub(crate) const MEDIA_AUDIO: u128 = 7;
pub(crate) const MEDIA_VIDEO: u128 = 8;

#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_START: u128 = pg_workflow::WORKFLOW_START_KIND;
#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_INFO: u128 = pg_workflow::WORKFLOW_INFO_KIND;
#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_CONDITION: u128 = pg_workflow::WORKFLOW_CONDITION_KIND;
#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_END: u128 = pg_workflow::WORKFLOW_END_KIND;
#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_LLM_STEP: u128 = pg_workflow::WORKFLOW_LLM_STEP_KIND;
#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_TOOL: u128 = pg_workflow::WORKFLOW_TOOL_KIND;
#[cfg(feature = "workflow")]
pub(crate) const WORKFLOW_SUBGRAPH: u128 = pg_workflow::WORKFLOW_SUBGRAPH_KIND;

// Kind ID 9 was the retired note card; notes now use COMPOSITE.
pub(crate) const COMPOSITE: u128 = pg_model::COMPOSITE_KIND.get().as_u128();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Body {
    Image,
    Video,
    Audio,
    Group,
    Composite,
    #[cfg(feature = "workflow")]
    Workflow,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Basic,
    Media,
    Story,
    #[cfg(feature = "workflow")]
    Workflow,
}
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Basic => crate::i18n::ui().category_basic,
            Self::Media => crate::i18n::ui().category_media,
            Self::Story => crate::i18n::ui().category_story,
            #[cfg(feature = "workflow")]
            Self::Workflow => "工作流",
        }
    }
}

impl NodeKindEntry {
    pub fn kind(&self) -> KindId {
        KindId::from_u128(self.id)
    }
    pub fn panel(self) -> Option<&'static crate::node_ui::Panel> {
        self.panel.map(|f| f())
    }
    pub fn ports(&self) -> Option<Vec<pg_model::Port>> {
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

/// UI view of a node type registered by a plugin. Built-in kinds keep their
/// static entry; plugin kinds are projected from `NodeTypeDescriptor`.
#[derive(Clone)]
pub(crate) struct PluginNodeKindEntry {
    pub id: u128,
    pub name: String,
    pub aliases: String,
    pub category_label: &'static str,
}

#[derive(Clone)]
pub(crate) enum KindEntryRef {
    Builtin(&'static NodeKindEntry),
    Plugin(std::sync::Arc<PluginNodeKindEntry>),
}

impl KindEntryRef {
    pub fn id(&self) -> u128 {
        match self {
            Self::Builtin(e) => e.id,
            Self::Plugin(e) => e.id,
        }
    }
    pub fn kind(&self) -> KindId {
        KindId::from_u128(self.id())
    }
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Self::Builtin(e) => Cow::Borrowed((e.name)()),
            Self::Plugin(e) => Cow::Borrowed(&e.name),
        }
    }
    pub fn aliases(&self) -> &str {
        match self {
            Self::Builtin(e) => e.aliases,
            Self::Plugin(e) => &e.aliases,
        }
    }
    pub fn category(&self) -> Cow<'_, str> {
        match self {
            Self::Builtin(e) => Cow::Borrowed(e.category.label()),
            Self::Plugin(e) => Cow::Borrowed(e.category_label),
        }
    }
}

const SHAPE_SIZE: (f64, f64) = crate::app_state::DEFAULT_SHAPE_SIZE;

const ENTRIES: &[NodeKindEntry] = {
    use Category::*;
    use pg_model::SizeAdjust::*;
    const BASIC: NodeKindEntry = NodeKindEntry {
        id: IMAGE,
        name: || crate::i18n::ui().image,
        body: Body::Image,
        mode: Manual,
        category: Basic,
        aliases: "image picture 图片 图像",
        panel: None,
        ports: Some(("*", "image", "图像", Some([177, 119, 232]))),
    };
    &[
        BASIC,
        NodeKindEntry {
            id: COMPOSITE,
            name: || crate::i18n::ui().note_panel_title,
            body: Body::Composite,
            mode: Auto,
            category: Story,
            aliases: "composite note memo math formula 复合 笔记 公式",
            panel: Some(crate::node_ui::composite_panel),
            ports: None,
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
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_START,
            name: || "工作流开始",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow start 工作流开始",
            ports: Some(("*", "*", "", None)),
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_INFO,
            name: || "说明",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow info 说明",
            ports: Some(("*", "*", "", None)),
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_CONDITION,
            name: || "条件分支",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow condition branch 条件分支",
            ports: Some(("*", "*", "", None)),
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_END,
            name: || "结束",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow end 结束",
            ports: Some(("*", "*", "", None)),
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_LLM_STEP,
            name: || "LLM 步骤",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow llm step prompt 大模型 步骤",
            ports: Some(("*", "text", "文本", Some([66, 149, 240]))),
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_TOOL,
            name: || "工具调用",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow tool 工具调用",
            ports: Some(("*", "*", "", None)),
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_SUBGRAPH,
            name: || "子流程",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow subgraph 子流程 子图",
            ports: Some(("*", "*", "", None)),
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
    pub fn default_size_with(kind: KindId, plugins: &PluginRegistry) -> Size2D {
        if let Some(entry) = Self::entry(kind) {
            return entry
                .panel()
                .map(|p| p.size(false))
                .unwrap_or_else(|| Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1));
        }
        plugins
            .node_type(kind)
            .map(|d| Size2D::from_f64(d.default_size.0, d.default_size.1))
            .unwrap_or_else(|| Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1))
    }

    pub fn ports(kind: KindId, plugins: &PluginRegistry) -> Option<Vec<pg_model::Port>> {
        if let Some(entry) = Self::entry(kind) {
            return entry.ports();
        }
        plugins
            .node_type(kind)
            .and_then(|descriptor| descriptor.ports.clone())
    }

    pub fn creatable_with(plugins: &PluginRegistry) -> Vec<KindEntryRef> {
        let mut entries: Vec<KindEntryRef> = ENTRIES
            .iter()
            .filter(|entry| entry.body != Body::Group)
            .map(KindEntryRef::Builtin)
            .collect();
        for descriptor in plugins.node_types() {
            if !descriptor.creatable
                || Self::entry(descriptor.kind).is_some()
                || entries
                    .iter()
                    .any(|e| e.id() == descriptor.kind.get().as_u128())
            {
                continue;
            }
            entries.push(KindEntryRef::Plugin(std::sync::Arc::new(
                PluginNodeKindEntry {
                    id: descriptor.kind.get().as_u128(),
                    name: descriptor.display_name.clone(),
                    aliases: descriptor.aliases.join(" "),
                    category_label: crate::i18n::ui().category_plugin,
                },
            )));
        }
        entries
    }

    pub fn kind_name_with(kind: KindId, plugins: &PluginRegistry) -> String {
        Self::entry(kind).map_or_else(
            || {
                plugins.node_type(kind).map_or_else(
                    || crate::i18n::ui().node.to_owned(),
                    |d| d.display_name.clone(),
                )
            },
            |e| (e.name)().to_owned(),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_kinds_are_registered_once() {
        let ids: Vec<_> = NodeKindRegistry::all().map(|entry| entry.id).collect();
        #[cfg(not(feature = "workflow"))]
        let expected = vec![IMAGE, COMPOSITE, GROUP, MEDIA_VIDEO, MEDIA_AUDIO];
        #[cfg(feature = "workflow")]
        let expected = vec![
            IMAGE,
            COMPOSITE,
            GROUP,
            MEDIA_VIDEO,
            MEDIA_AUDIO,
            WORKFLOW_START,
            WORKFLOW_INFO,
            WORKFLOW_CONDITION,
            WORKFLOW_END,
            WORKFLOW_LLM_STEP,
            WORKFLOW_TOOL,
            WORKFLOW_SUBGRAPH,
        ];
        assert_eq!(ids, expected);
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

    #[cfg(feature = "workflow")]
    #[test]
    fn workflow_kinds_are_registered_when_feature_enabled() {
        for id in [
            WORKFLOW_START,
            WORKFLOW_INFO,
            WORKFLOW_CONDITION,
            WORKFLOW_END,
            WORKFLOW_LLM_STEP,
            WORKFLOW_TOOL,
            WORKFLOW_SUBGRAPH,
        ] {
            let entry = NodeKindRegistry::entry(KindId::from_u128(id)).unwrap();
            assert_eq!(entry.body, Body::Workflow);
            assert_eq!(entry.category, Category::Workflow);
            assert_eq!(entry.ports().unwrap().len(), 8);
        }
    }

    #[cfg(not(feature = "workflow"))]
    #[test]
    fn workflow_kinds_are_absent_without_feature() {
        assert!(
            NodeKindRegistry::entry(KindId::from_u128(0x9E3A_0000_0000_0000_0000_0000_0000_0001))
                .is_none()
        );
    }

    #[test]
    fn legacy_kind_ids_skip_retired_kinds() {
        // 1..3 were the retired rectangle / ellipse / text kinds; 5 was the
        // removed storyboard kind; 9 was the retired note card.
        assert_eq!(IMAGE, 4);
        assert_eq!(GROUP, 6);
        assert_eq!(MEDIA_AUDIO, 7);
        assert_eq!(MEDIA_VIDEO, 8);
        assert_eq!(COMPOSITE, 10);
    }

    #[test]
    fn default_sizes_match_media_and_panel_kinds() {
        assert_eq!(
            NodeKindRegistry::default_size_with(
                KindId::from_u128(IMAGE),
                &pg_model::PluginRegistry::new()
            ),
            Size2D::from_f64(SHAPE_SIZE.0, SHAPE_SIZE.1),
        );
        let note_size = crate::node_ui::panel(pg_model::COMPOSITE_KIND)
            .unwrap()
            .size(false);
        assert_eq!(
            NodeKindRegistry::default_size_with(
                pg_model::COMPOSITE_KIND,
                &pg_model::PluginRegistry::new()
            ),
            note_size,
        );
    }
}
