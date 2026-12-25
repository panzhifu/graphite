//! Composite note panel: paragraph text, LaTeX formula, and a block strip
//! listing code plus image / video / audio blocks.

use super::{Panel, Row};

pub(crate) use graphite_notes::{FORMULA_KEY, PARAGRAPH_KEY};

const ROWS: &[Row] = &[
    Row::Text {
        key: graphite_notes::NOTE_TITLE,
        placeholder: "笔记标题",
        lines: 1,
    },
    Row::Choice {
        key: graphite_notes::NOTE_PRIORITY,
        label: "优先级",
        items: &["普通", "重要", "紧急"],
    },
    Row::Text {
        key: graphite_notes::NOTE_BODY,
        placeholder: "输入笔记内容",
        lines: 3,
    },
    Row::Text {
        key: PARAGRAPH_KEY,
        placeholder: "输入笔记内容",
        lines: 3,
    },
    Row::Text {
        key: FORMULA_KEY,
        placeholder: "输入 LaTeX 公式，例如 \\frac{a}{b}",
        lines: 2,
    },
    Row::BlockStrip,
];

pub(crate) fn composite_panel() -> &'static Panel {
    const PANEL: Panel = Panel {
        title: "笔记",
        width: 320.,
        rows: ROWS,
    };
    &PANEL
}
