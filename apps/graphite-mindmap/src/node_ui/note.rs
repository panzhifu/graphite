//! Note-field label translation for panel text.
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
        "输入笔记内容" => ui.note_body_placeholder,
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
