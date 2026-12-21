//! Composite note panel: paragraph text, LaTeX formula, and a block strip
//! listing code plus image / video / audio blocks.

use super::{Panel, Row};

pub(crate) const PARAGRAPH_KEY: &str = "composite.paragraph";
pub(crate) const FORMULA_KEY: &str = "composite.formula";

const ROWS: &[Row] = &[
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
    Row::Text {
        key: "note.body",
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
