use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_base::dock::{
    DockArea, DockAreaRenderer, DockContext, DockLayout, DockPlacement, Panel as DockPanel,
    PanelEvent, TabGroupContext, TabGroupRenderer,
};
use gpui_base::{Tab, Tabs};
use gpui_kit::Axis;
use gpui_kit::assets::IconName as FullIcon;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tree::{TreeEntry, TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{ActiveTheme, Icon, Sizable};
use gpui_kit::*;
use gpui_kit::{Focusable, WeakEntity};

use crate::app_state::AppState;

const DOCK_WIDTH: f32 = 280.0;

fn read_dir_items(path: &Path, depth: usize) -> Vec<TreeItem> {
    if depth > 8 {
        return Vec::new();
    }

    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };

    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| {
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        (!is_dir, entry.file_name())
    });

    entries
        .into_iter()
        .map(|entry| {
            let entry_path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let id = entry_path.to_string_lossy().to_string();
            let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);

            if is_dir {
                TreeItem::new(id, name).children(read_dir_items(&entry_path, depth + 1))
            } else {
                TreeItem::new(id, name)
            }
        })
        .collect()
}

pub(crate) struct FileTreePanel {
    focus_handle: FocusHandle,
    tree_state: Entity<TreeState>,
    root: Option<PathBuf>,
}

impl FileTreePanel {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            tree_state: cx.new(|cx| TreeState::new(cx)),
            root: None,
        }
    }

    pub(crate) fn set_root(&mut self, path: &Path, cx: &mut Context<Self>) {
        let root = if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
        };

        if root.as_os_str().is_empty() {
            self.root = None;
            self.tree_state
                .update(cx, |state, cx| state.set_items(Vec::<TreeItem>::new(), cx));
            return;
        }

        self.root = Some(root);
        self.reload(cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            self.tree_state
                .update(cx, |state, cx| state.set_items(Vec::<TreeItem>::new(), cx));
            return;
        };

        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Workspace")
            .to_string();
        let root_item = TreeItem::new(root.to_string_lossy().to_string(), name)
            .children(read_dir_items(&root, 0))
            .expanded(true);

        let items = vec![root_item];
        self.tree_state
            .update(cx, |state, cx| state.set_items(items, cx));
    }
}

impl DockPanel for FileTreePanel {
    fn panel_name(&self) -> &'static str {
        "pg-file-tree"
    }

    fn zoomable(&self, _cx: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for FileTreePanel {}
impl EventEmitter<TreeEvent> for FileTreePanel {}

impl Focusable for FileTreePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileTreePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.background;
        let border = theme.border;
        let foreground = theme.foreground;
        let accent_foreground = theme.accent_foreground;
        let tree_state = self.tree_state.clone();
        let title = self
            .root
            .as_ref()
            .and_then(|root| root.file_name())
            .and_then(|name| name.to_str())
            .unwrap_or("工作区")
            .to_string();

        let render_item = move |_ix: usize,
                                entry: &TreeEntry,
                                selected: bool,
                                _window: &mut Window,
                                _cx: &mut App| {
            let icon = if entry.is_folder() {
                if entry.is_expanded() {
                    FullIcon::FolderOpen
                } else {
                    FullIcon::FolderClosed
                }
            } else {
                FullIcon::FileText
            };
            let indent = px(10.0 * entry.depth() as f32);
            let color = if selected {
                accent_foreground
            } else {
                foreground
            };

            ListItem::new(entry.item().id.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(indent)
                        .child(Icon::new(icon).small())
                        .child(entry.item().label.clone()),
                )
                .text_color(color)
        };

        div()
            .id("file-tree-panel")
            .key_context("FileTree")
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(border)
                    .child(Icon::new(FullIcon::FolderTree).small())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(foreground)
                            .child(title),
                    ),
            )
            .child(tree(&tree_state, render_item).flex_1().min_h(px(0.0)))
    }
}

struct AppCenterPanel {
    focus_handle: FocusHandle,
    app: WeakEntity<AppState>,
}

impl AppCenterPanel {
    fn new(app: WeakEntity<AppState>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            app,
        }
    }
}

impl DockPanel for AppCenterPanel {
    fn panel_name(&self) -> &'static str {
        "pg-canvas-center"
    }

    fn zoomable(&self, _cx: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for AppCenterPanel {}

impl Focusable for AppCenterPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AppCenterPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.clone();
        match app.update(cx, |app, cx| app.render_workspace(window, cx)) {
            Ok(element) => element,
            Err(_) => div().size_full().into_any_element(),
        }
    }
}

struct AppDockAreaRenderer;

impl DockAreaRenderer for AppDockAreaRenderer {
    fn frame(&self, _window: &mut Window, cx: &mut App) -> Stateful<Div> {
        div().id("dock-area").size_full().bg(cx.theme().background)
    }

    fn split_frame(
        &self,
        node: gpui_base::dock::NodeId,
        _axis: Axis,
        _window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        div()
            .id(("dock-split-frame", node.as_u64()))
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
    }

    fn center_frame(&self, _window: &mut Window, cx: &mut App) -> Stateful<Div> {
        div()
            .id("dock-area-center")
            .flex()
            .flex_1()
            .flex_col()
            .overflow_hidden()
            .bg(cx.theme().background)
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme();
        let dock_id = match dock.placement() {
            DockPlacement::Left => "dock-left",
            DockPlacement::Right => "dock-right",
            DockPlacement::Bottom => "dock-bottom",
            DockPlacement::Center => "dock-center",
        };
        let mut frame = div().id(dock_id).size_full().child(content);
        match dock.placement() {
            DockPlacement::Left => {
                frame = frame.border_r_1().border_color(theme.border);
            }
            DockPlacement::Right => {
                frame = frame.border_l_1().border_color(theme.border);
            }
            DockPlacement::Bottom => {
                frame = frame.border_t_1().border_color(theme.border);
            }
            DockPlacement::Center => {}
        }
        frame.into_any_element()
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(AppTabGroupRenderer)
    }
}

struct AppTabGroupRenderer;

impl TabGroupRenderer for AppTabGroupRenderer {
    fn frame(&self, group: &TabGroupContext, _window: &mut Window, cx: &mut App) -> Stateful<Div> {
        div()
            .id(("dock-tab-group", group.node().as_u64()))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(cx.theme().background)
    }

    fn content_frame(
        &self,
        _group: &TabGroupContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        div()
            .id("dock-tab-content")
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .bg(cx.theme().background)
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if group.panels().len() <= 1 {
            return Empty.into_any_element();
        }

        let group = group.clone();
        let color = cx.theme().foreground;
        let mut tabs = Tabs::new(format!("dock-tabs-{}", group.node().as_u64()))
            .h(px(28.0))
            .flex()
            .items_center()
            .text_color(color);

        for (index, panel) in group.panels().iter().enumerate() {
            if !panel.visible(cx) {
                continue;
            }
            let label = match panel.panel_name(cx) {
                "pg-file-tree" => "文件",
                "pg-canvas-center" => "画布",
                name => name,
            };
            let group = group.clone();
            tabs = tabs.child(
                Tab::new(format!("dock-tab-{}-{index}", group.node().as_u64()))
                    .selected(index == group.active_ix())
                    .on_click(move |_, window, cx| group.select_tab(index, window, cx))
                    .child(label),
            );
        }

        tabs.into_any_element()
    }
}

pub(crate) struct FileDock {
    pub(crate) area: Entity<DockArea>,
    file_tree: Entity<FileTreePanel>,
}

impl FileDock {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file_tree = cx.new(FileTreePanel::new);
        let area = cx.new(|cx| {
            DockArea::new("pg-main-dock", Some(1), window, cx)
                .with_renderer(Rc::new(AppDockAreaRenderer))
        });

        let tree_panel = file_tree.clone();
        area.update(cx, |area, cx| {
            area.set_dock(
                DockPlacement::Left,
                DockLayout::tabs().panel(tree_panel),
                window,
                cx,
            );
            area.set_dock_size(DockPlacement::Left, px(DOCK_WIDTH), window, cx);
        });

        Self { area, file_tree }
    }

    pub(crate) fn attach_center(
        &self,
        app: WeakEntity<AppState>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let panel = cx.new(|cx| AppCenterPanel::new(app, cx));
        self.area.update(cx, |area, cx| {
            area.set_center(DockLayout::tabs().panel(panel), window, cx);
        });
    }

    pub(crate) fn set_root(&self, path: &Path, cx: &mut App) {
        self.file_tree
            .update(cx, |panel, cx| panel.set_root(path, cx));
    }
}
