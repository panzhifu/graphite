//! Composite note panel: paragraph text, LaTeX formula, code and a media
//! strip listing the node's image / video / audio blocks.

use super::{Panel, Row};

pub(crate) const PARAGRAPH_KEY: &str = "composite.paragraph";
pub(crate) const FORMULA_KEY: &str = "composite.formula";
pub(crate) const CODE_KEY: &str = "composite.code";

const ROWS: &[Row] = &[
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
    Row::Text {
        key: CODE_KEY,
        placeholder: "输入代码…",
        lines: 4,
    },
    Row::MediaStrip,
];

pub(crate) fn composite_panel() -> &'static Panel {
    const PANEL: Panel = Panel {
        title: "复合笔记",
        width: 320.,
        rows: ROWS,
    };
    &PANEL
}
