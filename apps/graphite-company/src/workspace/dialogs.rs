use super::operations::Pick;
use super::*;
use crate::home_canvases::Edit;
use gpui_kit::{
    AnyElement,
    assets::IconName,
    component::{
        Selectable,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        switch::Switch,
        v_flex,
    },
};
impl Workspace {
    pub(crate) fn dialog(&mut self, form: Dialog, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.tab_menu = None;
        self.error = None;
        self.info = None;
        let s = self.state.read(cx);
        let dir = s.catalog.directory();
        let mut fields = [
            String::new(),
            self.config
                .workspace
                .default_directory
                .to_string_lossy()
                .into_owned(),
        ];
        match &form {
            Dialog::HomeCanvas(target, edit) => {
                fields[0] = self.home_canvases.initial_name(target, *edit)
            }
            Dialog::Shortcut(binding) => fields[0] = binding.chord.to_string(),
            Dialog::Project => fields[0] = crate::i18n::ui().new_project.into(),
            Dialog::Canvas => {
                fields[0] = s
                    .catalog
                    .unique_name(&dir, crate::i18n::ui().new_canvas_short)
            }
            Dialog::Folder => fields[0] = crate::i18n::ui().new_folder.into(),
            Dialog::Rename(path) => {
                fields[0] = if s.catalog.id_for(path).is_some() {
                    path.file_stem()
                } else {
                    path.file_name()
                }
                .unwrap_or_default()
                .to_string_lossy()
                .into()
            }
            Dialog::Move(path) => {
                fields[0] = path
                    .parent()
                    .unwrap_or(std::path::Path::new(""))
                    .to_string_lossy()
                    .into()
            }
            Dialog::HomeRename(project) => fields[0].clone_from(&project.name),
            Dialog::RenameProject => {
                fields[0] = s
                    .project
                    .as_ref()
                    .map(|p| p.name.clone())
                    .unwrap_or_default()
            }
            Dialog::Copy(id) => {
                let name = s
                    .catalog
                    .files
                    .get(id)
                    .and_then(|p| p.file_stem())
                    .unwrap_or_default()
                    .to_string_lossy();
                fields[0] = s
                    .catalog
                    .unique_name(&dir, &format!("{name} {}", crate::i18n::ui().copy_suffix));
            }
            _ => {}
        }
        for (field, text) in self.fields.iter().zip(fields) {
            field.update(cx, |v, ctx| v.set_value(text, window, ctx));
        }
        if matches!(
            form,
            Dialog::HomeDelete(_)
                | Dialog::HomeCanvas(_, Edit::Trash)
                | Dialog::Trash(_)
                | Dialog::Confirm(..)
                | Dialog::Settings
        ) {
            self.focus.focus(window, cx);
        } else {
            self.fields[0].focus_handle(cx).focus(window, cx);
            self.fields[0].update(cx, |v, ctx| v.select_all(window, ctx));
        }
        self.form = Some(form);
        cx.notify();
    }

    pub(crate) fn notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let pending = state.catalog.repairs.keys().next().copied();
        let text = self
            .error
            .as_ref()
            .map(crate::ui_error::UiError::message)
            .or_else(|| self.info.clone())
            .or_else(|| self.startup_notice.clone());
        let text = if let Some(id) = pending {
            let name = state
                .tab_for(id)
                .and_then(|i| state.tabs.get(i))
                .map_or("", |t| t.title.as_str());
            format!(
                "{} · {} {}",
                name,
                crate::i18n::ui().index_pending,
                text.unwrap_or_default()
            )
        } else {
            text?
        };
        let color = if self.error.is_some() {
            cx.theme().danger
        } else {
            cx.theme().foreground
        };
        Some(
            h_flex()
                .absolute()
                .occlude()
                .bottom(px(40.))
                .right(px(16.))
                .max_w(px(590.))
                .p_3()
                .gap_2()
                .bg(cx.theme().background)
                .border_1()
                .border_color(color)
                .rounded_lg()
                .shadow_lg()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .text_color(color)
                        .child(text.clone()),
                )
                .when_some(pending, |row, id| {
                    row.child(
                        Button::new("repair-index")
                            .child(crate::i18n::ui().repair_index)
                            .on_click(cx.listener(move |w, _, _, cx| w.repair(id, cx))),
                    )
                })
                .child(
                    Button::new("clear-notice")
                        .ghost()
                        .child("×")
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.info.is_none() && s.error.is_none() {
                                s.startup_notice = None;
                            }
                            s.info = None;
                            s.error = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }

    pub(crate) fn dialog_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.form.as_ref()?;
        let ui = crate::i18n::ui();
        let state = self.state.read(cx);
        let title = match form {
            Dialog::HomeCanvas(_, Edit::Rename) => ui.rename,
            Dialog::HomeCanvas(_, Edit::Copy) => ui.duplicate_canvas,
            Dialog::HomeCanvas(_, Edit::Trash) => ui.move_to_project_trash,
            Dialog::EmployeeReference(..) => "员工引用",
            Dialog::Project => ui.new_project,
            Dialog::Canvas => ui.new_canvas,
            Dialog::Folder => crate::i18n::ui().new_folder,
            Dialog::Rename(_) => crate::i18n::ui().rename,
            Dialog::RenameProject | Dialog::HomeRename(_) => ui.rename_project,
            Dialog::HomeDelete(_) => ui.home_project_delete,
            Dialog::Move(_) => crate::i18n::ui().move_to,
            Dialog::Copy(_) => crate::i18n::ui().save_copy,
            Dialog::Trash(_) => crate::i18n::ui().move_to_project_trash,
            Dialog::Confirm(..) => crate::i18n::ui().save_unsaved_changes,
            Dialog::Settings => ui.settings,
            Dialog::Shortcut(_) => crate::i18n::ui().edit_shortcut,
        };
        let mut body = v_flex()
            .id("dialog-body")
            .max_h(px(400.))
            .overflow_y_scroll()
            .gap_3()
            .text_sm();
        let mut buttons = h_flex().justify_end().gap_2();
        let mut submit = crate::i18n::ui().ok;
        let muted = cx.theme().muted_foreground;
        let field = |index: usize| {
            div()
                .on_key_down(|event, _, cx| {
                    if event.keystroke.key != "escape" {
                        cx.stop_propagation();
                    }
                })
                .child(Input::new(&self.fields[index]))
        };
        match form {
            Dialog::Settings => {
                // Settings is a full gpui-kit Settings component with its own
                // page navigation and search, not a standard dialog body.
                return self.settings_view(cx);
            }
            Dialog::EmployeeReference(..) => {
                body = body.child("工号（GH- 加四位数字）").child(field(0));
            }
            Dialog::Shortcut(binding) => {
                body = body
                    .child(crate::i18n::action_label(binding.action.as_str()))
                    .child(field(0))
                    .child(crate::i18n::ui().shortcut_example);
            }
            Dialog::Project => {
                submit = ui.create_project;
                let location = h_flex()
                    .w_full()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(field(1)))
                    .child(
                        Button::new("browse")
                            .outline()
                            .icon(IconName::FolderOpen)
                            .label(ui.browse)
                            .on_click(
                                cx.listener(|w, _, window, cx| w.choose(Pick::Parent, window, cx)),
                            ),
                    );
                body = body
                    .child(v_flex().gap_2().child(ui.project_name).child(field(0)))
                    .child(v_flex().gap_2().child(ui.parent_folder).child(location))
                    .child(
                        h_flex().child(
                            Switch::new("remember-parent")
                                .label(ui.remember_parent)
                                .checked(self.remember_parent)
                                .on_click(cx.listener(|w, checked: &bool, _, cx| {
                                    w.remember_parent = *checked;
                                    cx.notify();
                                })),
                        ),
                    );
                buttons = buttons.child(
                    Button::new("cancel-project")
                        .ghost()
                        .label(ui.home_project_cancel)
                        .on_click(cx.listener(|w, _, window, cx| w.cancel_modal(window, cx))),
                );
            }
            Dialog::Confirm(_, indices) => {
                submit = crate::i18n::ui().save_and_continue;
                let titles = state.tab_titles();
                for &(i, _, _) in indices {
                    if let Some(name) = titles.get(i) {
                        body = body.child(name.clone());
                    }
                }
                buttons = buttons.child(
                    Button::new("discard")
                        .ghost()
                        .child(crate::i18n::ui().discard)
                        .on_click(cx.listener(|w, _, window, cx| w.answer(false, window, cx))),
                );
            }
            Dialog::HomeDelete(project) | Dialog::HomeRename(project) => {
                body = body.child(
                    div()
                        .id("home-project-path")
                        .overflow_x_scroll()
                        .child(div().whitespace_normal().child(project.path.clone())),
                );
                if matches!(form, Dialog::HomeDelete(_)) {
                    submit = ui.home_project_delete;
                    body = body
                        .child(project.name.clone())
                        .child(ui.home_project_warning);
                } else {
                    body = body.child(ui.home_project_name_hint).child(field(0));
                }
                buttons = buttons.child(
                    Button::new("home-project-cancel")
                        .ghost()
                        .child(ui.home_project_cancel)
                        .on_click(cx.listener(|w, _, window, cx| w.cancel_modal(window, cx))),
                );
            }
            Dialog::Trash(path)
            | Dialog::HomeCanvas(crate::home_canvases::CanvasTarget { path, .. }, Edit::Trash) => {
                buttons = buttons.child(
                    Button::new("trash-cancel")
                        .ghost()
                        .child(ui.home_project_cancel)
                        .on_click(cx.listener(|w, _, window, cx| w.cancel_modal(window, cx))),
                );
                submit = crate::i18n::ui().move_to_trash;
                body = body
                    .child(path.display().to_string())
                    .child(crate::i18n::ui().trash_recover_hint);
            }
            _ => {
                if matches!(form, Dialog::Canvas | Dialog::Folder | Dialog::Copy(_)) {
                    body = body.child(
                        div()
                            .text_color(muted)
                            .child(format!("canvases/{}", state.catalog.directory().display())),
                    );
                }
                if matches!(form, Dialog::Move(_)) {
                    body = body.child(crate::i18n::ui().move_rel_path_hint);
                }
                if matches!(form, Dialog::Copy(_) | Dialog::Canvas | Dialog::Folder) {
                    let dirs = std::iter::once(PathBuf::new()).chain(state.catalog.folders.clone());
                    let mut locations = v_flex()
                        .id("choose-directory")
                        .max_h(px(110.))
                        .overflow_y_scroll();
                    for (i, dir) in dirs.enumerate() {
                        let name = if i == 0 {
                            crate::i18n::ui().canvas_root.into()
                        } else {
                            dir.display().to_string()
                        };
                        locations = locations.child(
                            Button::new(("location", i))
                                .ghost()
                                .selected(dir == state.catalog.directory())
                                .child(name)
                                .on_click(cx.listener(move |w, _, _, cx| {
                                    w.state.update(cx, |s, _| s.catalog.selected = dir.clone());
                                    cx.notify();
                                })),
                        );
                    }
                    body = body.child(locations);
                }
                if matches!(form, Dialog::Move(_)) {
                    let mut choices = v_flex()
                        .id("move-destinations")
                        .max_h(px(140.))
                        .overflow_y_scroll();
                    for (i, dir) in std::iter::once(PathBuf::new())
                        .chain(state.catalog.folders.clone())
                        .enumerate()
                    {
                        let path = dir.display().to_string();
                        let label = if i == 0 {
                            crate::i18n::ui().canvas_root.to_string()
                        } else {
                            path.clone()
                        };
                        choices = choices.child(
                            Button::new(("move-to", i))
                                .ghost()
                                .child(label)
                                .on_click(cx.listener(move |w, _, window, cx| {
                                    w.fields[0].update(cx, |field, ctx| {
                                        field.set_value(path.clone(), window, ctx)
                                    });
                                })),
                        );
                    }
                    body = body.child(choices);
                }
                body = body.child(field(0));
            }
        }
        buttons = buttons.child(
            Button::new("confirm")
                .when_else(
                    matches!(
                        form,
                        Dialog::HomeDelete(_)
                            | Dialog::HomeCanvas(_, Edit::Trash)
                            | Dialog::Trash(_)
                    ),
                    |b| b.danger(),
                    |b| b.primary(),
                )
                .child(submit)
                .on_click(cx.listener(|w, _, window, cx| w.confirm(window, cx))),
        );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().alpha(0.4))
                .child(
                    v_flex()
                        .w(px(500.))
                        .max_w_full()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded_xl()
                        .shadow_lg()
                        .p_5()
                        .gap_4()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(body)
                        .child(buttons),
                )
                .into_any_element(),
        )
    }
}
