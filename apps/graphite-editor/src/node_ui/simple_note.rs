//! Lightweight note panel: a single title/content line for mindmap topics.

use super::{Panel, Row};

const ROWS: &[Row] = &[Row::Text {
    key: "note.title",
    placeholder: "输入笔记内容",
    lines: 1,
}];

pub(crate) fn simple_note_panel() -> &'static Panel {
    const PANEL: Panel = Panel {
        title: "笔记",
        width: 220.,
        rows: ROWS,
    };
    &PANEL
}
