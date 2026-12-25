//! Lightweight note panel: a single title/content line for mindmap topics.

use super::{Panel, Row};

use graphite_notes::NOTE_TITLE;

const ROWS: &[Row] = &[Row::Text {
    key: NOTE_TITLE,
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
