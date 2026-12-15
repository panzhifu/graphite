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
                            inputs: &["in", "in_top"],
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
    match text {
        "笔记" => "Note",
        "笔记标题" => "Note title",
        "优先级" => "Priority",
        "普通" => "Normal",
        "重要" => "High",
        "紧急" => "Urgent",
        "正文" => "Body",
        "计划" => "Plan",
        "清单" => "Checklist",
        "输入笔记内容…" => "Write a note…",
        "完成" => "Done",
        "清空正文" => "Clear body",
        "进度与计划" => "Progress & plan",
        "进度 (%)" => "Progress (%)",
        "预计工时" => "Est. hours",
        "负责人" => "Owner",
        "事项 1" => "Item 1",
        "事项 2" => "Item 2",
        "事项 3" => "Item 3",
        "事项 4" => "Item 4",
        "事项 5" => "Item 5",
        "事项 6" => "Item 6",
        _ => text,
    }
}
