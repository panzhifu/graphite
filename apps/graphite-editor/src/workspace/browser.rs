use super::{operations::Pick, *};
use crate::ui_error::UiError;
use gpui_kit::{
    AnyElement, ClipboardItem, CursorStyle, MouseButton, MouseDownEvent,
    assets::IconName,
    component::{
        Selectable,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        v_flex,
    },
};
use pg_error::{AppError, AppResult, ErrorCode};
use std::path::Path;

#[derive(PartialEq, Eq, Clone, Copy)]
pub(crate) enum Section {
    Files,
    Outline,
    Resources,
    Search,
    Exports,
}

pub(crate) struct DragLabel(pub String);
impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_2()
            .rounded_md()
            .shadow_md()
            .bg(cx.theme().background)
            .child(self.0.clone())
    }
}

fn visible(s: &AppState, query: &str) -> Vec<PathBuf> {
    let mut entries = s.catalog.folders.clone();
    entries.extend(s.catalog.files.values().cloned());
    entries.sort();
    entries.retain(|p| {
        if query.is_empty() {
            p.ancestors()
                .skip(1)
                .all(|parent| parent.as_os_str().is_empty() || s.catalog.expanded.contains(parent))
        } else {
            p.to_string_lossy().to_lowercase().contains(query)
        }
    });
    entries
}

impl Workspace {
    fn tree_click(
        &mut self,
        path: PathBuf,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.nav_focus.focus(window, cx);
        if open {
            self.sync_all_panes(cx);
        }
        self.error = self
            .state
            .update(cx, |s, ctx| -> AppResult<()> {
                ctx.notify();
                s.catalog.selected = path.clone();
                if let Some(id) = s.catalog.id_for(&path) {
                    if open {
                        s.open_canvas(id)?;
                    }
                } else if !s.catalog.expanded.remove(&path) {
                    s.catalog.expanded.insert(path);
                }
                Ok(())
            })
            .err()
            .map(UiError::from);
        if open && self.error.is_none() {
            self.present_tabs(window, cx);
        }
        cx.notify();
    }

    fn drop_path(&mut self, source: &Path, folder: &Path, cx: &mut Context<Self>) {
        let Some(filename) = source.file_name() else {
            return;
        };
        let dest = folder.join(filename);
        if source == dest || dest.starts_with(source) {
            return;
        }
        self.error = self
            .state
            .update(cx, |s, ctx| -> AppResult<()> {
                s.projects()?.move_entry(source, &dest)?;
                s.refresh_project()?;
                s.catalog.selected = dest;
                s.catalog.expanded.insert(folder.to_owned());
                ctx.notify();
                Ok(())
            })
            .err()
            .map(UiError::from);
        cx.notify();
    }

    fn tree_keys(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.state.read(cx);
        let current = s.catalog.selected.clone();
        match e.keystroke.key.as_str() {
            "f2" if !current.as_os_str().is_empty() => {
                self.dialog(Dialog::Rename(current), window, cx)
            }
            "delete" if !current.as_os_str().is_empty() => {
                self.dialog(Dialog::Trash(current), window, cx)
            }
            "enter" if !current.as_os_str().is_empty() => {
                self.tree_click(current, true, window, cx)
            }
            "up" | "down" | "arrowup" | "arrowdown" => {
                let rows = visible(s, &self.search.read(cx).value().to_lowercase());
                let index = rows.iter().position(|p| *p == current).map_or(0, |i| {
                    if e.keystroke.key.ends_with("up") {
                        i.saturating_sub(1)
                    } else {
                        (i + 1).min(rows.len() - 1)
                    }
                });
                if let Some(p) = rows.get(index) {
                    self.state.update(cx, |s, _| s.catalog.selected = p.clone());
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn file_tree(&self, cx: &Context<Self>) -> AnyElement {
        let s = self.state.read(cx);
        let muted = cx.theme().muted_foreground;
        let hover = cx.theme().muted;
        let accent = gpui_kit::rgb(0x3974de);
        let query = self.search.read(cx).value().to_lowercase();
        let entries = if s.catalog.tree_open || !query.is_empty() {
            visible(s, &query)
        } else {
            Vec::new()
        };
        let mut list = v_flex()
            .id("files")
            .track_focus(&self.nav_focus)
            .on_key_down(cx.listener(Self::tree_keys))
            .flex_1()
            .overflow_y_scroll()
            .gap_1();
        let name = s
            .project
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_default();
        list = list.child(
            h_flex()
                .id("project-root")
                .cursor_pointer()
                .gap_1()
                .py_2()
                .px_2()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child(div().truncate().flex_1().child(name))
                .child("⋯")
                .on_click(cx.listener(|w, _, _, cx| {
                    w.state.update(cx, |s, _| s.catalog.selected.clear());
                    w.menu = Some((PathBuf::new(), 150., 135.));
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|w, e: &MouseDownEvent, _, cx| {
                        w.state.update(cx, |s, _| s.catalog.selected.clear());
                        w.menu =
                            Some((PathBuf::new(), e.position.x.as_f32(), e.position.y.as_f32()));
                        cx.notify();
                    }),
                )
                .on_drop(
                    cx.listener(|w, from: &PathBuf, _, cx| w.drop_path(from, Path::new(""), cx)),
                ),
        );
        list = list.child(
            h_flex()
                .id("canvas-tree-root")
                .cursor_pointer()
                .py_1()
                .px_2()
                .gap_2()
                .child(if s.catalog.tree_open || !query.is_empty() {
                    "▾"
                } else {
                    "▸"
                })
                .child(crate::i18n::ui().canvases)
                .child(s.catalog.files.len().to_string())
                .on_click(cx.listener(|w, _, _, cx| {
                    w.state.update(cx, |s, _| {
                        s.catalog.selected.clear();
                        s.catalog.tree_open = !s.catalog.tree_open;
                    });
                    cx.notify();
                }))
                .on_drop(
                    cx.listener(|w, from: &PathBuf, _, cx| w.drop_path(from, Path::new(""), cx)),
                ),
        );
        if entries.is_empty() && (s.catalog.tree_open || !query.is_empty()) {
            list = list.child(
                div()
                    .p_3()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::i18n::ui().no_matching_canvases),
            );
        }
        for (i, path) in entries.into_iter().enumerate() {
            let id = s.catalog.id_for(&path);
            let dirty = id
                .and_then(|id| s.tab_for(id))
                .is_some_and(|index| s.tab_dirty(index));
            let active = id == Some(s.engine.document().id);
            let indent = if query.is_empty() {
                (path.components().count() - 1) as f32 * 14.
            } else {
                0.
            };
            let prefix = if id.is_some() {
                "▧"
            } else if s.catalog.expanded.contains(&path) {
                "▾"
            } else {
                "▸"
            };
            let label = if query.is_empty() {
                if id.is_some() {
                    path.file_stem()
                } else {
                    path.file_name()
                }
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
            } else {
                path.display().to_string()
            };
            let click = path.clone();
            let context = path.clone();
            let folder = path.clone();
            list = list.child(
                h_flex()
                    .id(("file", i))
                    .h(px(30.))
                    .flex_shrink_0()
                    .pl(px(10. + indent))
                    .pr_2()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(s.catalog.selected == path, |d| d.bg(hover))
                    .hover(move |d| d.bg(hover))
                    .when(active, |d| d.text_color(accent))
                    .child(prefix)
                    .child(div().flex_1().truncate().child(label))
                    .when(dirty, |d| d.child("●"))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |w, e: &MouseDownEvent, window, cx| {
                            w.tree_click(click.clone(), e.click_count >= 2, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |w, e: &MouseDownEvent, window, cx| {
                            w.nav_focus.focus(window, cx);
                            w.state
                                .update(cx, |s, _| s.catalog.selected = context.clone());
                            w.menu = Some((
                                context.clone(),
                                e.position.x.as_f32(),
                                e.position.y.as_f32(),
                            ));
                            cx.notify();
                        }),
                    )
                    .on_drag(path, |path, _, _, cx| {
                        cx.new(|_| DragLabel(path.display().to_string()))
                    })
                    .when(id.is_none(), |el| {
                        el.on_drop(cx.listener(move |w, source: &PathBuf, _, cx| {
                            w.drop_path(source, &folder, cx)
                        }))
                    }),
            );
        }
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("canvas-add")
                            .ghost()
                            .icon(IconName::Plus)
                            .tooltip(crate::i18n::ui().new_canvas)
                            .on_click(
                                cx.listener(|w, _, window, cx| {
                                    w.dialog(Dialog::Canvas, window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("folder-add")
                            .ghost()
                            .child("▣ +")
                            .tooltip(crate::i18n::ui().new_folder)
                            .on_click(
                                cx.listener(|w, _, window, cx| {
                                    w.dialog(Dialog::Folder, window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("refresh")
                            .ghost()
                            .child("↻")
                            .tooltip(crate::i18n::ui().refresh)
                            .on_click(cx.listener(|w, _, _, cx| {
                                w.error = w
                                    .state
                                    .update(cx, |s, ctx| {
                                        ctx.notify();
                                        s.refresh_project()
                                    })
                                    .err()
                                    .map(UiError::from);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("collapse")
                            .ghost()
                            .child("⇈")
                            .tooltip(crate::i18n::ui().collapse_all)
                            .on_click(cx.listener(|w, _, _, cx| {
                                w.state.update(cx, |s, _| {
                                    s.catalog.expanded.clear();
                                    s.catalog.tree_open = false;
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .on_key_down(|_, _, cx| cx.stop_propagation())
                    .child(Input::new(&self.search)),
            )
            .child(list)
            .into_any_element()
    }
    pub(crate) fn empty_view(&self, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(cx.theme().muted_foreground)
            .child(crate::i18n::ui().no_open_canvases)
            .child(
                Button::new("empty-add")
                    .primary()
                    .child(crate::i18n::ui().new_canvas)
                    .on_click(cx.listener(|w, _, window, cx| w.dialog(Dialog::Canvas, window, cx))),
            )
            .child(crate::i18n::ui().or_double_click_canvas)
            .into_any_element()
    }

    pub(crate) fn editor_body(&self, right: AnyElement, cx: &Context<Self>) -> AnyElement {
        let s = self.state.read(cx);
        let ui = crate::i18n::ui();
        let mut rail = v_flex()
            .w(px(46.))
            .h_full()
            .flex_shrink_0()
            .items_center()
            .py_2()
            .gap_2()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("home")
                    .ghost()
                    .icon(IconName::House)
                    .tooltip(crate::i18n::ui().home)
                    .on_click(cx.listener(|w, _, window, cx| w.request(Action::Home, window, cx))),
            );
        let mut heading = "";
        for (i, (section, name, icon)) in [
            (
                Section::Files,
                crate::i18n::ui().project_files,
                IconName::FolderOpen,
            ),
            (
                Section::Search,
                crate::i18n::ui().find_files,
                IconName::Search,
            ),
            (Section::Outline, ui.outline, IconName::ListTree),
            (Section::Resources, ui.resources, IconName::Image),
            (
                Section::Exports,
                crate::i18n::ui().exports,
                IconName::FileText,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if s.project_id.is_none() && !matches!(section, Section::Outline) {
                continue;
            }
            if self.section == section {
                heading = name;
            }
            rail = rail.child(
                Button::new(("rail", i))
                    .icon(icon)
                    .ghost()
                    .tooltip(name)
                    .selected(s.catalog.sidebar && section == self.section)
                    .on_click(cx.listener(move |w, _, window, cx| {
                        w.state.update(cx, |s, _| {
                            s.catalog.sidebar = w.section != section || !s.catalog.sidebar
                        });
                        w.section = section;
                        if section == Section::Search {
                            w.search.focus_handle(cx).focus(window, cx);
                        } else {
                            w.search
                                .update(cx, |input, ctx| input.set_value("", window, ctx));
                        }
                        cx.notify();
                    })),
            );
        }
        rail = rail.child(div().flex_1()).child(
            Button::new("settings")
                .ghost()
                .icon(IconName::Settings)
                .tooltip(ui.settings)
                .on_click(cx.listener(|w, _, window, cx| w.dialog(Dialog::Settings, window, cx))),
        );
        h_flex()
            .absolute()
            .top(px(40.))
            .bottom(px(28.))
            .left_0()
            .right_0()
            .child(rail)
            .when(
                s.catalog.sidebar && (s.project_id.is_some() || self.section == Section::Outline),
                |el| {
                    let panel = match self.section {
                        Section::Files | Section::Search => self.file_tree(cx),
                        Section::Outline => div()
                            .size_full()
                            .child(self.outline.clone())
                            .into_any_element(),
                        Section::Resources => self.library(cx),
                        Section::Exports => self.exports(cx),
                    };
                    el.child(
                        v_flex()
                            .h_full()
                            .w(px(s.catalog.width.clamp(180., 500.)))
                            .flex_shrink_0()
                            .p_2()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .px_2()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(heading),
                            )
                            .child(div().flex_1().min_h_0().child(panel)),
                    )
                    .child(
                        div()
                            .id("resize-files")
                            .h_full()
                            .w(px(4.))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .bg(cx.theme().border)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|w, _, _, _| w.resizing = true),
                            ),
                    )
                },
            )
            .child(div().relative().h_full().flex_1().min_w_0().child(right))
            .into_any_element()
    }

    fn exports(&self, cx: &Context<Self>) -> AnyElement {
        let s = self.state.read(cx);
        let Some(store) = s.project_store.as_ref() else {
            return div().into_any_element();
        };
        let root = store.projects_root().join("exports");
        let mut list = v_flex()
            .id("exports")
            .size_full()
            .overflow_y_scroll()
            .gap_2();
        list = list.child(
            Button::new("open-exports")
                .child(crate::i18n::ui().open_exports)
                .on_click(move |_, _, cx| cx.open_with_system(&root)),
        );
        for (i, path) in s.catalog.exports.iter().enumerate() {
            let file = store.projects_root().join("exports").join(path);
            list = list.child(
                Button::new(("export", i))
                    .ghost()
                    .child(path.display().to_string())
                    .on_click(move |_, _, cx| cx.reveal_path(&file)),
            );
        }
        list.into_any_element()
    }

    fn library(&self, cx: &Context<Self>) -> AnyElement {
        let s = self.state.read(cx);
        let mut list = v_flex().gap_1().size_full().child(
            Button::new("import-asset")
                .child(crate::i18n::ui().import_asset)
                .on_click(cx.listener(|w, _, window, cx| w.choose(Pick::Asset, window, cx))),
        );
        let mut library = v_flex()
            .id("project-library")
            .max_h(px(215.))
            .overflow_y_scroll();
        for (i, asset) in s.catalog.assets.iter().enumerate() {
            let hash = asset.hash.clone();
            let mime = asset.mime.clone();
            library = library.child(
                Button::new(("asset", i))
                    .ghost()
                    .child(format!(
                        "{}  {}",
                        mime,
                        hash.chars().take(8).collect::<String>()
                    ))
                    .on_click(cx.listener(move |w, _, _, cx| {
                        w.error = w
                            .state
                            .update(cx, |s, ctx| -> AppResult<()> {
                                ctx.notify();
                                if s.tabs.is_empty() {
                                    return Err(AppError::new(
                                        ErrorCode::NoOpenCanvas,
                                        "no canvas is open",
                                    ));
                                }
                                s.place_asset(pg_model::AssetRef {
                                    hash: hash.clone(),
                                    mime: mime.clone(),
                                })
                            })
                            .err()
                            .map(UiError::from);
                        cx.notify();
                    })),
            );
        }
        list = list.child(library);
        if !s.tabs.is_empty() {
            list = list.child(div().flex_1().min_h_0().child(self.resources.clone()));
        }
        list.into_any_element()
    }
}

impl Workspace {
    pub(crate) fn popup(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let mut entries = Vec::new();
        let mut path = PathBuf::new();
        let (x, y) = if let Some(i) = self.tab_menu {
            state.tabs.get(i)?;
            entries.extend([
                (crate::i18n::ui().close_canvas_tab, "close"),
                (crate::i18n::ui().close_other, "others"),
                (crate::i18n::ui().close_right, "right"),
                (crate::i18n::ui().close_all, "all"),
            ]);
            (60. + i as f32 * 105., 40.)
        } else {
            let (file, x, y) = self.menu.clone()?;
            path = file;
            if state.catalog.id_for(&path).is_some() {
                entries.extend([
                    (crate::i18n::ui().open, "open"),
                    (crate::i18n::ui().duplicate_canvas, "copy"),
                ]);
            } else {
                entries.extend([
                    (crate::i18n::ui().new_canvas, "add"),
                    (crate::i18n::ui().new_folder, "folder"),
                    (crate::i18n::ui().import_canvas, "import"),
                    (crate::i18n::ui().import_asset, "asset"),
                ]);
            }
            entries.extend([
                (crate::i18n::ui().rename, "rename"),
                (crate::i18n::ui().copy_path, "path"),
                (crate::i18n::ui().reveal_in_folder, "reveal"),
            ]);
            if path.as_os_str().is_empty() {
                entries.push((crate::i18n::ui().close_project, "home"));
            } else {
                entries.extend([
                    (crate::i18n::ui().move_to_ellipsis, "move"),
                    (crate::i18n::ui().delete, "trash"),
                ]);
            }
            (x, y)
        };
        let view = window.viewport_size();
        let x = x.min(view.width.as_f32() - 204.).max(4.);
        let y = y
            .min(view.height.as_f32() - entries.len() as f32 * 38. - 22.)
            .max(4.);
        let mut list = v_flex()
            .id("project-popup")
            .max_h(px((view.height.as_f32() - 12.).max(32.)))
            .overflow_y_scroll()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(196.))
            .occlude()
            .rounded_lg()
            .shadow_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .p_1();
        for (name, key) in entries {
            let p = path.clone();
            list = list.child(
                Button::new(format!("popup-{key}"))
                    .ghost()
                    .child(name)
                    .on_click(cx.listener(move |w, _, window, cx| {
                        cx.stop_propagation();
                        w.menu = None;
                        let tab = w.tab_menu.take();
                        let s = w.state.read(cx);
                        let file = s.catalog.id_for(&p);
                        let absolute = s
                            .project_store
                            .as_ref()
                            .and_then(|store| store.folder_root())
                            .map(|root| {
                                if p.as_os_str().is_empty() {
                                    root.to_owned()
                                } else {
                                    root.join(pg_storage::CANVAS_DIR).join(&p)
                                }
                            });
                        match key {
                            "path" => {
                                if let Some(path) = absolute {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path.display().to_string(),
                                    ))
                                }
                            }
                            "reveal" => {
                                if let Some(path) = absolute {
                                    cx.reveal_path(&path)
                                }
                            }
                            "rename" => w.dialog(
                                if p.as_os_str().is_empty() {
                                    Dialog::RenameProject
                                } else {
                                    Dialog::Rename(p.clone())
                                },
                                window,
                                cx,
                            ),
                            "open" => w.tree_click(p.clone(), true, window, cx),
                            "copy" => {
                                if let Some(id) = file {
                                    w.dialog(Dialog::Copy(id), window, cx);
                                }
                            }
                            "folder" => w.dialog(Dialog::Folder, window, cx),
                            "add" => w.dialog(Dialog::Canvas, window, cx),
                            "home" => w.request(Action::Home, window, cx),
                            "import" => w.choose(Pick::Import, window, cx),
                            "asset" => w.choose(Pick::Asset, window, cx),
                            "move" => w.dialog(Dialog::Move(p.clone()), window, cx),
                            "trash" => w.dialog(Dialog::Trash(p.clone()), window, cx),
                            _ => {
                                if let Some(i) = tab {
                                    let indices = (0..s.tabs.len())
                                        .filter(|&j| match key {
                                            "close" => j == i,
                                            "others" => j != i,
                                            "right" => j > i,
                                            _ => true,
                                        })
                                        .collect();
                                    w.request(Action::Close(indices), window, cx);
                                }
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        Some(
            div()
                .id("popup-cover")
                .absolute()
                .inset_0()
                .occlude()
                .on_click(cx.listener(|w, _, _, cx| {
                    w.menu = None;
                    w.tab_menu = None;
                    cx.notify();
                }))
                .child(list)
                .into_any_element(),
        )
    }
}
