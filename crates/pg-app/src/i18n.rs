//! UI labels. Graphite ships with a single Simplified Chinese interface; the
//! document data model stays language-neutral.
use gpui_kit::App;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Language {
    // Kept as the key for the EN reference table: tests use it to prove UI
    // translation never leaks into stored document data (port labels, etc.).
    #[allow(dead_code)]
    English,
    Chinese,
}

impl Language {
    pub fn counts(self, nodes: usize, selected: usize) -> (String, String) {
        match self {
            Self::Chinese => (format!("{nodes} 个节点"), format!("已选中 {selected}")),
            Self::English => {
                let noun = if nodes == 1 { "node" } else { "nodes" };
                (format!("{nodes} {noun}"), format!("{selected} selected"))
            }
        }
    }
    fn messages(self) -> &'static Messages {
        match self {
            Self::English => &EN,
            Self::Chinese => &ZH,
        }
    }
}

pub(crate) fn current() -> Language {
    Language::Chinese
}
pub(crate) fn ui() -> &'static Messages {
    current().messages()
}

pub(crate) fn activate(cx: &mut App) {
    gpui_kit::component::set_locale("zh-CN");
    crate::menu::register(cx);
    cx.refresh_windows();
}

macro_rules! messages {
    ($($key:ident: $en:literal, $zh:literal;)*) => {
        pub(crate) struct Messages {
            $(pub $key: &'static str,)*
        }

        static EN: Messages = Messages { $($key: $en,)* };
        static ZH: Messages = Messages { $($key: $zh,)* };

        #[cfg(test)]
        #[test]
        fn both_languages_have_every_label() {
            $(assert!(!EN.$key.is_empty() && !ZH.$key.is_empty(), stringify!($key));)*
        }
    }
}

messages! {
    file: "File", "文件";
    edit: "Edit", "编辑";
    view: "View", "视图";
    create: "Create", "创建";
    new_project: "New Project", "新建项目";
    open_recent_project: "Open Project Folder", "打开项目文件夹";
    save: "Save", "保存";
    copy: "Copy", "复制";
    cut: "Cut", "剪切";
    paste: "Paste", "粘贴";
    select_all: "Select All", "全选";
    delete: "Delete", "删除";
    duplicate_node: "Duplicate", "复制节点";
    inspect_node: "Properties", "属性";
    toggle_left: "Toggle Left Panel", "显示或隐藏左侧面板";
    toggle_right: "Toggle Right Panel", "显示或隐藏右侧面板";
    toggle_bottom: "Toggle Bottom Panel", "显示或隐藏底部面板";
    toggle_grid: "Toggle Grid", "显示或隐藏网格";
    zoom_in: "Zoom In", "放大";
    zoom_out: "Zoom Out", "缩小";
    fit: "Fit to Content", "适应画布内容";
    welcome: "Welcome to Graphite", "欢迎使用 Graphite";
    settings: "Settings", "设置";
    about: "About", "关于";
    new_canvas: "New canvas", "新建画布";
    close_canvas: "Close canvas", "关闭画布";
    canvas: "Canvas", "画布";
    outline: "Outline", "大纲面板";
    inspector: "Inspector", "检查器面板";
    console: "Console", "控制台";
    no_logs: "No log entries yet.", "暂无日志";
    empty: "Empty document", "空白文档";
    nothing: "Nothing selected", "未选中任何内容";

    rectangle: "Rectangle", "矩形";
    ellipse: "Ellipse", "椭圆";
    text: "Text", "文本";
    image: "Image", "图像";
    video: "Video", "视频";
    audio: "Audio", "音频";
    resources: "Resources", "资源";
    no_resources: "No assets imported yet.", "尚未导入资源";
    create_video: "New video node", "新建视频节点";
    create_audio: "New audio node", "新建音频节点";
    recover_title: "Recover unsaved work?", "恢复未保存的工作？";
    recover_detail: "A crash-recovery snapshot was found. Restoring it keeps the original project file untouched until you save.", "发现崩溃恢复快照。恢复后原工程文件保持不变，直到你手动保存。";
    recover_yes: "Restore", "恢复";
    node: "Node", "节点";
    group: "Group", "分组";
    ungroup: "Ungroup", "取消分组";
    style: "Style", "样式";
    fill_color: "Fill", "填充";
    stroke_color: "Border", "边框";
    text_color: "Text color", "文字颜色";
    stroke_width: "Border width", "边框宽度";
    corner_radius: "Corner radius", "圆角";
    font_size: "Font size", "字号";
    copy_style: "Copy style", "复制样式";
    paste_style: "Paste style", "粘贴样式";
    reset_style: "Reset style", "重置样式";
    placeholder: "Enter a value and press Enter", "值，回车提交";
    click_edit: "Edit", "点击编辑";
    label: "Label", "标签";
    edit_label: "Edit label", "编辑标签";
    wire: "Connection", "连线";
    curve: "Curve", "曲线";
    straight: "Line", "直线";
    orthogonal: "Elbow", "折线";
    wire_tip: "Drag an endpoint to reconnect. Delete removes the wire. Alt-drag cuts wires.", "拖动端点重接 · Delete 删除 · Alt 拖动切线";
    auto_size: "Auto", "自动尺寸";
    manual_size: "Manual", "手动尺寸";
    name: "Name", "名称";
    size: "Size", "尺寸";
    hidden: "Hidden", "隐藏";
    locked: "Locked", "锁定";
    ports: "Ports", "端口";
    input: "Input", "输入";
    output: "Output", "输出";
    port_type: "Type", "类型";
    left: "Left", "左";
    right: "Right", "右";
    top: "Top", "上";
    bottom: "Bottom", "下";
    many: "Multiple", "多连接";
    single: "Single", "单连接";
    remove: "Remove", "移除";
    add_input: "+ Input", "+ 输入";
    add_output: "+ Output", "+ 输出";
    image_missing: "Image unavailable", "图片暂不可用";
    reference: "Reference", "参考图";
    preview: "Framing preview", "构图预览";
    paste_image: "Paste image", "粘贴图片";
    clipboard_empty: "Copy an image to the clipboard first.", "剪贴板中没有图片，请先复制一张图片";
    invalid: "Edit rejected", "操作未提交";
    split_failed: "Insert a node with available, compatible inputs and outputs.", "无法插入：需要可用且类型匹配的输入和输出";
    self_wire: "Cannot connect a node to itself.", "不能连接到同一节点";
    direction_error: "Connect an output to an input.", "请连接输出与输入";
    type_error: "Incompatible port types.", "端口类型不匹配";
    duplicate: "This connection already exists.", "已存在相同的连线";
    occupied: "Port already in use.", "端口已占用";
    unavailable: "Port unavailable.", "端口不可用";
    conflict: "Connection conflict.", "连接冲突";
}

impl Messages {
    pub fn hint(&self, hint: pg_interaction::wires::WireHint) -> &'static str {
        use pg_interaction::wires::WireHint::*;
        match hint {
            SplitFailed => self.split_failed,
            SelfConnection => self.self_wire,
            Direction => self.direction_error,
            Incompatible => self.type_error,
            Duplicate => self.duplicate,
            Occupied => self.occupied,
            Unavailable => self.unavailable,
            Conflict => self.conflict,
        }
    }

    pub fn side(&self, side: pg_model::PortSide) -> &'static str {
        use pg_model::PortSide::*;
        match side {
            Left => self.left,
            Right => self.right,
            Top => self.top,
            Bottom => self.bottom,
        }
    }
    pub fn port_direction(&self, d: pg_model::PortDirection) -> &'static str {
        match d {
            pg_model::PortDirection::Input => self.input,
            pg_model::PortDirection::Output => self.output,
        }
    }
    pub fn port_label<'a>(&self, port: &'a pg_model::Port) -> &'a str {
        match (port.id.as_str(), port.label.as_str()) {
            ("in", "in") | ("in_top", "in_top") => self.input,
            ("out", "out") | ("out_bottom", "out_bottom") => self.output,
            ("in" | "in_top", "参考图") => self.reference,
            ("out" | "out_bottom", "图像") => self.image,
            ("out" | "out_bottom", "文本") => self.text,
            _ => &port.label,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_language_is_chinese() {
        assert_eq!(current(), Language::Chinese);
        assert_eq!(ui().save, "保存");
    }

    #[test]
    fn status_counts_follow_local_grammar() {
        assert_eq!(
            Language::English.counts(1, 1),
            ("1 node".into(), "1 selected".into())
        );
        assert_eq!(
            Language::Chinese.counts(3, 2),
            ("3 个节点".into(), "已选中 2".into())
        );
    }

    #[test]
    fn port_labels_preserve_project_data() {
        use pg_model::{Port, PortDirection};
        let mut port = Port::new("out", PortDirection::Output, "text");
        port.label = "文本".into();
        assert_eq!(EN.port_label(&port), "Text");
        assert_eq!(ZH.port_label(&port), "文本");
        port.label = "自定义名称".into();
        assert_eq!(EN.port_label(&port), port.label);
    }
}
