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
#[cfg(all(feature = "workflow", feature = "agent"))]
pub(crate) const WORKFLOW_LLM_STEP: u128 = pg_workflow::WORKFLOW_LLM_STEP_KIND;
#[cfg(all(feature = "workflow", feature = "agent"))]
pub(crate) const WORKFLOW_TOOL: u128 = pg_workflow::WORKFLOW_TOOL_KIND;
#[cfg(all(feature = "workflow", feature = "agent"))]
pub(crate) const WORKFLOW_SUBGRAPH: u128 = pg_workflow::WORKFLOW_SUBGRAPH_KIND;

// Kind ID 9 was the retired note card; notes now use SIMPLE_NOTE / COMPOSITE.
pub(crate) const SIMPLE_NOTE: u128 = graphite_notes::SIMPLE_NOTE_KIND.get().as_u128();
pub(crate) const COMPOSITE: u128 = graphite_notes::COMPOSITE_KIND.get().as_u128();
pub(crate) const TASK: u128 = u128::from_be_bytes(*b"template/task___");
pub(crate) const DOCUMENT: u128 = u128::from_be_bytes(*b"template/doc____");
pub(crate) const EMPLOYEE: u128 = u128::from_be_bytes(*b"template/person_");
pub(crate) const DISPLAY_CARD: u128 = graphite_company_model::DISPLAY_CARD.get().as_u128();
pub(crate) const TEXT_CARD: u128 = graphite_company_model::TEXT_CARD.get().as_u128();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Body {
    Image,
    Video,
    Audio,
    Group,
    SimpleNote,
    Composite,
    #[cfg(feature = "workflow")]
    Workflow,
}

#[derive(Clone, Copy)]
pub(crate) struct NodeKindEntry {
    pub id: u128,
    pub name: fn() -> &'static str,
    pub body: Body,
    pub mode: pg_model::SizeAdjust,
    pub category: Category,
    pub aliases: &'static str,
    panel: Option<fn() -> &'static crate::node_ui::Panel>,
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
    pub fn is_template(self) -> bool {
        matches!(self.id, TASK | DOCUMENT | EMPLOYEE)
    }
    pub fn is_user_creatable(self) -> bool {
        self.id != DISPLAY_CARD && self.id != TEXT_CARD && self.id != TASK
    }
    /// Built-in kinds are content containers and use portless node-to-node
    /// edges. Plugins may opt into port connections via `NodeTypeDescriptor`.
    pub fn ports(&self) -> Option<Vec<pg_model::Port>> {
        Some(Vec::new())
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
    };
    &[
        BASIC,
        NodeKindEntry {
            id: SIMPLE_NOTE,
            name: || crate::i18n::ui().note_panel_title,
            body: Body::SimpleNote,
            mode: Auto,
            category: Story,
            aliases: "note memo topic 笔记 主题 轻量",
            panel: Some(crate::node_ui::simple_note_panel),
        },
        NodeKindEntry {
            id: COMPOSITE,
            name: || crate::i18n::ui().note_panel_title,
            body: Body::Composite,
            mode: Auto,
            category: Story,
            aliases: "composite note memo math formula 复合 笔记 公式",
            panel: Some(crate::node_ui::composite_panel),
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
            ..BASIC
        },
        NodeKindEntry {
            id: MEDIA_AUDIO,
            name: || crate::i18n::ui().audio,
            body: Body::Audio,
            category: Media,
            aliases: "audio 音频",
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_START,
            name: || "工作流开始",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow start 工作流开始",
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_INFO,
            name: || "说明",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow info 说明",
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_CONDITION,
            name: || "条件分支",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow condition branch 条件分支",
            ..BASIC
        },
        #[cfg(feature = "workflow")]
        NodeKindEntry {
            id: WORKFLOW_END,
            name: || "结束",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow end 结束",
            ..BASIC
        },
        #[cfg(all(feature = "workflow", feature = "agent"))]
        NodeKindEntry {
            id: WORKFLOW_LLM_STEP,
            name: || "LLM 步骤",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow llm step prompt 大模型 步骤",
            ..BASIC
        },
        #[cfg(all(feature = "workflow", feature = "agent"))]
        NodeKindEntry {
            id: WORKFLOW_TOOL,
            name: || "工具调用",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow tool 工具调用",
            ..BASIC
        },
        #[cfg(all(feature = "workflow", feature = "agent"))]
        NodeKindEntry {
            id: WORKFLOW_SUBGRAPH,
            name: || "子流程",
            body: Body::Workflow,
            category: Workflow,
            aliases: "workflow subgraph 子流程 子图",
            ..BASIC
        },
        NodeKindEntry {
            id: TASK,
            name: || "任务",
            body: Body::SimpleNote,
            mode: Manual,
            category: Story,
            aliases: "task todo 任务 待办",
            panel: Some(crate::node_ui::task_panel),
        },
        NodeKindEntry {
            id: DOCUMENT,
            name: || "文档",
            body: Body::SimpleNote,
            mode: Manual,
            category: Story,
            aliases: "document doc 文档 报告",
            panel: Some(crate::node_ui::document_panel),
        },
        NodeKindEntry {
            id: EMPLOYEE,
            name: || "员工引用",
            body: Body::SimpleNote,
            mode: Manual,
            category: Story,
            aliases: "employee staff 员工 档案",
            panel: Some(crate::node_ui::employee_panel),
        },
        NodeKindEntry {
            id: DISPLAY_CARD,
            name: || "目录卡片",
            body: Body::SimpleNote,
            mode: Manual,
            category: Story,
            aliases: "员工 组织",
            panel: Some(crate::node_ui::employee_panel),
        },
        NodeKindEntry {
            id: TEXT_CARD,
            name: || "文本卡片",
            body: Body::SimpleNote,
            mode: Manual,
            category: Story,
            aliases: "任务 文档",
            panel: Some(crate::node_ui::task_panel),
        },
    ]
};

pub(crate) struct NodeKindRegistry;
impl NodeKindRegistry {
    pub fn all() -> impl Iterator<Item = &'static NodeKindEntry> {
        ENTRIES.iter()
    }
    pub fn behaviors() -> impl Iterator<Item = &'static NodeKindEntry> {
        Self::all().filter(|entry| !entry.is_template())
    }
    pub fn creatable() -> impl Iterator<Item = &'static NodeKindEntry> {
        Self::all().filter(|entry| entry.body != Body::Group && entry.is_user_creatable())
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
            .filter(|entry| entry.body != Body::Group && entry.is_user_creatable())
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
impl crate::app_state::CreateKind {
    pub(crate) fn registry_id(self) -> Option<u128> {
        match self {
            Self::None => None,
            Self::Note => Some(crate::node_registry::SIMPLE_NOTE),
            Self::Video => Some(crate::node_registry::MEDIA_VIDEO),
            Self::Audio => Some(crate::node_registry::MEDIA_AUDIO),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_kinds_are_registered_once() {
        let ids: Vec<_> = NodeKindRegistry::all().map(|entry| entry.id).collect();
        #[cfg(not(feature = "workflow"))]
        let expected = vec![
            IMAGE,
            SIMPLE_NOTE,
            COMPOSITE,
            GROUP,
            MEDIA_VIDEO,
            MEDIA_AUDIO,
            TASK,
            DOCUMENT,
            EMPLOYEE,
            DISPLAY_CARD,
            TEXT_CARD,
        ];
        #[cfg(feature = "workflow")]
        let expected = vec![
            IMAGE,
            SIMPLE_NOTE,
            COMPOSITE,
            GROUP,
            MEDIA_VIDEO,
            MEDIA_AUDIO,
            WORKFLOW_START,
            WORKFLOW_INFO,
            WORKFLOW_CONDITION,
            WORKFLOW_END,
            #[cfg(feature = "agent")]
            WORKFLOW_LLM_STEP,
            #[cfg(feature = "agent")]
            WORKFLOW_TOOL,
            #[cfg(feature = "agent")]
            WORKFLOW_SUBGRAPH,
            TASK,
            DOCUMENT,
            EMPLOYEE,
            DISPLAY_CARD,
            TEXT_CARD,
        ];
        assert_eq!(ids, expected);
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn group_is_registered_but_created_only_from_selection() {
        // Group plus the two internal carriers (employee-ref / company-meta)
        // are registered but not user-creatable.
        assert_eq!(NodeKindRegistry::creatable().count(), ENTRIES.len() - 4);
        assert!(
            NodeKindRegistry::all()
                .filter(|e| !e.is_user_creatable())
                .all(|e| e.id == crate::node_registry::GROUP
                    || e.id == crate::node_registry::DISPLAY_CARD
                    || e.id == crate::node_registry::TEXT_CARD
                    || e.id == crate::node_registry::TASK)
        );
        assert!(NodeKindRegistry::entry(pg_model::GROUP_KIND).unwrap().body == Body::Group);
        assert!(NodeKindRegistry::entry(KindId::from_u128(99)).is_none());
    }

    #[test]
    fn builtin_kinds_have_no_ports() {
        for entry in NodeKindRegistry::all() {
            assert_eq!(entry.ports().unwrap(), Vec::new());
        }
    }

    #[cfg(feature = "workflow")]
    #[test]
    fn workflow_kinds_are_registered_when_feature_enabled() {
        for id in [
            WORKFLOW_START,
            WORKFLOW_INFO,
            WORKFLOW_CONDITION,
            WORKFLOW_END,
            #[cfg(feature = "agent")]
            WORKFLOW_LLM_STEP,
            #[cfg(feature = "agent")]
            WORKFLOW_TOOL,
            #[cfg(feature = "agent")]
            WORKFLOW_SUBGRAPH,
        ] {
            let entry = NodeKindRegistry::entry(KindId::from_u128(id)).unwrap();
            assert_eq!(entry.body, Body::Workflow);
            assert_eq!(entry.category, Category::Workflow);
            assert_eq!(entry.ports().unwrap(), Vec::new());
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
        assert_eq!(SIMPLE_NOTE, 11);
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
        let simple_note = NodeKindRegistry::entry(graphite_notes::SIMPLE_NOTE_KIND).unwrap();
        assert_eq!(simple_note.body, Body::SimpleNote);
        assert_eq!(
            simple_note.panel().unwrap().size(false),
            Size2D::from_f64(220., 90.)
        );
        assert_eq!(
            NodeKindRegistry::default_size_with(
                graphite_notes::SIMPLE_NOTE_KIND,
                &pg_model::PluginRegistry::new()
            ),
            Size2D::from_f64(220., 90.),
        );
        let mut simple_node = pg_model::Node::new(
            KindId::from_u128(SIMPLE_NOTE),
            pg_model::Transform2D::default(),
            pg_model::Revision::new(1, pg_model::ActorId::from_u128(1)),
        );
        assert!(
            simple_note.panel().unwrap().owns("note.title")
                && !simple_note.panel().unwrap().owns("note.body")
        );
        let mut simple_keys = Vec::new();
        simple_note
            .panel()
            .unwrap()
            .visit_text(&simple_node, |text| simple_keys.push(text.to_owned()));
        assert!(simple_keys.is_empty());
        simple_node.content = graphite_notes::initial_content(simple_node.kind, "主题").unwrap();
        let mut simple_keys = Vec::new();
        simple_note
            .panel()
            .unwrap()
            .visit_text(&simple_node, |text| simple_keys.push(text.to_owned()));
        assert_eq!(simple_keys, ["主题"]);
        let note_size = NodeKindRegistry::entry(graphite_notes::COMPOSITE_KIND)
            .unwrap()
            .panel()
            .unwrap()
            .size(false);
        assert_eq!(note_size.width.to_f64(), 320.);
        assert_eq!(note_size.height.to_f64(), 378.);
        assert_eq!(
            NodeKindRegistry::entry(graphite_notes::COMPOSITE_KIND)
                .unwrap()
                .panel()
                .unwrap()
                .size(true),
            Size2D::from_f64(320., 40.)
        );
        assert_eq!(
            NodeKindRegistry::default_size_with(
                graphite_notes::COMPOSITE_KIND,
                &pg_model::PluginRegistry::new()
            ),
            note_size,
        );
    }
}
