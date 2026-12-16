//! A working mixed layout. Document fields have stable keys across locales.
use super::{Length, Number, Panel, Row};
pub(crate) const NOTE: u128 = 9;

pub(crate) fn note_panel() -> &'static Panel {
    &PANEL
}
const PANEL: Panel = Panel {
    title: "笔记",
    width: 360.,
    rows: &[
        Row::Group {
            gap: 10.,
            children: &[
                Row::Container {
                    width: Length::Percent(0.4),
                    padding: 0.,
                    child: &Row::Stack(&[
                        Row::Preview {
                            inputs: &["in", "in_top", "in_right", "in_bottom"],
                            height: 98.,
                            framing: |_| 0.16,
                        },
                        Row::Divider,
                    ]),
                },
                Row::Container {
                    width: Length::Fill(1.),
                    padding: 2.,
                    child: &Row::Column {
                        gap: 8.,
                        children: &[
                            Row::Text {
                                key: "note.title",
                                placeholder: "笔记标题",
                                lines: 1,
                            },
                            Row::Choice {
                                key: "note.priority",
                                label: "优先级",
                                items: &["普通", "重要", "紧急"],
                            },
                        ],
                    },
                },
            ],
        },
        Row::Tabs {
            key: "note.tabs",
            pages: &[
                (
                    "正文",
                    &[
                        Row::Text {
                            key: "note.body",
                            placeholder: "输入笔记内容…",
                            lines: 5,
                        },
                        Row::Divider,
                        Row::Group {
                            gap: 8.,
                            children: &[
                                Row::Container {
                                    width: Length::Auto,
                                    padding: 0.,
                                    child: &Row::Toggle {
                                        key: "note.done",
                                        label: "完成",
                                    },
                                },
                                Row::Spacer(0.),
                                Row::Container {
                                    width: Length::Fixed(112.),
                                    padding: 0.,
                                    child: &Row::Button {
                                        label: "清空正文",
                                        action: |id, node| {
                                            if node.attributes.get("note.body").is_some() {
                                                vec![pg_model::ResolvedCommand::RemoveAttribute {
                                                    target: pg_model::AttributeTarget::Node(id),
                                                    key: "note.body".into(),
                                                }]
                                            } else {
                                                vec![]
                                            }
                                        },
                                    },
                                },
                            ],
                        },
                    ],
                ),
                (
                    "计划",
                    &[Row::Section {
                        key: "note.section",
                        label: "进度与计划",
                        children: &[
                            Row::Grid {
                                columns: 2,
                                gap: 8.,
                                children: &[
                                    Row::number(Number {
                                        key: "note.progress",
                                        label: "进度 (%)",
                                        min: 0,
                                        max: 100,
                                        step: 5,
                                        default: 0,
                                        decimals: 0,
                                        slider: true,
                                    }),
                                    Row::number(Number {
                                        key: "note.hours",
                                        label: "预计工时",
                                        min: 0,
                                        max: 240,
                                        step: 1,
                                        default: 1,
                                        decimals: 0,
                                        slider: false,
                                    }),
                                ],
                            },
                            Row::Text {
                                key: "note.owner",
                                placeholder: "负责人",
                                lines: 1,
                            },
                        ],
                    }],
                ),
                (
                    "清单",
                    &[Row::ScrollArea {
                        key: "note.list",
                        height: 158.,
                        children: &[
                            Row::Text {
                                key: "note.item1",
                                placeholder: "事项 1",
                                lines: 1,
                            },
                            Row::Text {
                                key: "note.item2",
                                placeholder: "事项 2",
                                lines: 1,
                            },
                            Row::Text {
                                key: "note.item3",
                                placeholder: "事项 3",
                                lines: 1,
                            },
                            Row::Text {
                                key: "note.item4",
                                placeholder: "事项 4",
                                lines: 1,
                            },
                            Row::Text {
                                key: "note.item5",
                                placeholder: "事项 5",
                                lines: 1,
                            },
                            Row::Text {
                                key: "note.item6",
                                placeholder: "事项 6",
                                lines: 1,
                            },
                        ],
                    }],
                ),
            ],
        },
    ],
};

pub(super) fn label(text: &str) -> &str {
    if crate::i18n::current() == crate::i18n::Language::Chinese {
        return text;
    }
    let ui = crate::i18n::ui();
    match text {
        "笔记" => ui.note_panel_title,
        "笔记标题" => ui.note_title,
        "优先级" => ui.note_priority,
        "普通" => ui.note_priority_normal,
        "重要" => ui.note_priority_high,
        "紧急" => ui.note_priority_urgent,
        "正文" => ui.note_tab_body,
        "计划" => ui.note_tab_plan,
        "清单" => ui.note_tab_checklist,
        "输入笔记内容…" => ui.note_body_placeholder,
        "完成" => ui.note_done,
        "清空正文" => ui.note_clear_body,
        "进度与计划" => ui.note_section_progress,
        "进度 (%)" => ui.note_progress,
        "预计工时" => ui.note_hours,
        "负责人" => ui.note_owner,
        "事项 1" => ui.note_item1,
        "事项 2" => ui.note_item2,
        "事项 3" => ui.note_item3,
        "事项 4" => ui.note_item4,
        "事项 5" => ui.note_item5,
        "事项 6" => ui.note_item6,
        _ => text,
    }
}
