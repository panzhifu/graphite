use super::operations::Pick;
use super::*;
use gpui_kit::{
    AnyElement,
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
            crate::i18n::ui().main_canvas.into(),
        ];
        match &form {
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
            Dialog::Recovery => self.recovery_selection = s.catalog.pending.clone(),
            _ => {}
        }
        for (field, text) in self.fields.iter().zip(fields) {
            field.update(cx, |v, ctx| v.set_value(text, window, ctx));
        }
        if matches!(
            form,
            Dialog::Trash(_)
                | Dialog::Recovery
                | Dialog::Confirm(..)
                | Dialog::About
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
        let text = self.error.as_ref().or(self.info.as_ref())?;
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
                .child(
                    Button::new("clear-notice")
                        .ghost()
                        .child("×")
                        .on_click(cx.listener(|s, _, _, cx| {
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
            Dialog::Project => ui.new_project,
            Dialog::Canvas => ui.new_canvas,
            Dialog::Folder => crate::i18n::ui().new_folder,
            Dialog::Rename(_) => crate::i18n::ui().rename,
            Dialog::RenameProject => crate::i18n::ui().rename_project,
            Dialog::Move(_) => crate::i18n::ui().move_to,
            Dialog::Copy(_) => crate::i18n::ui().save_copy,
            Dialog::Trash(_) => crate::i18n::ui().move_to_project_trash,
            Dialog::Confirm(..) => crate::i18n::ui().save_unsaved_changes,
            Dialog::Recovery => ui.recover_title,
            Dialog::Settings => ui.settings,
            Dialog::Shortcut(_) => crate::i18n::ui().edit_shortcut,
            Dialog::About => ui.about,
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
        let browse = |pick| {
            Button::new("browse")
                .ghost()
                .child(crate::i18n::ui().browse)
                .on_click(cx.listener(move |s, _, window, cx| s.choose(pick, window, cx)))
        };
        match form {
            Dialog::About => {
                body = body
                    .child(format!("Graphite  {}", env!("CARGO_PKG_VERSION")))
                    .child(crate::i18n::ui().about_blurb)
                    .child(format!(
                        "{} · {}",
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    ))
            }
            Dialog::Settings => {
                // Settings uses its own wide, two-pane layout (left navigation
                // + right content) instead of the standard dialog body.
                return self.settings_view(cx);
            }
            Dialog::Shortcut(binding) => {
                body = body
                    .child(binding.action.to_string())
                    .child(field(0))
                    .child(crate::i18n::ui().shortcut_example);
            }
            Dialog::Project => {
                submit = crate::i18n::ui().create_project;
                let path = PathBuf::from(self.fields[1].read(cx).value().to_string())
                    .join(self.fields[0].read(cx).value().to_string());
                body = body
                    .child(crate::i18n::ui().project_name)
                    .child(field(0))
                    .child(crate::i18n::ui().parent_folder)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(field(1)))
                            .child(browse(Pick::Parent)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(path.display().to_string()),
                    )
                    .child(
                        Button::new("initial")
                            .ghost()
                            .selected(self.initial_canvas)
                            .child(if self.initial_canvas {
                                crate::i18n::ui().create_initial_checked
                            } else {
                                crate::i18n::ui().create_initial_canvas
                            })
                            .on_click(cx.listener(|w, _, _, cx| {
                                w.initial_canvas = !w.initial_canvas;
                                cx.notify();
                            })),
                    )
                    .when(self.initial_canvas, |d| d.child(field(2)))
                    .child(
                        Button::new("remember")
                            .ghost()
                            .selected(self.remember_parent)
                            .child(crate::i18n::ui().remember_parent)
                            .on_click(cx.listener(|w, _, _, cx| {
                                w.remember_parent = !w.remember_parent;
                                cx.notify();
                            })),
                    );
            }
            Dialog::Confirm(_, indices) => {
                submit = crate::i18n::ui().save_and_continue;
                let titles = state.tab_titles();
                for &i in indices {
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
            Dialog::Trash(path) => {
                submit = crate::i18n::ui().move_to_trash;
                body = body
                    .child(path.display().to_string())
                    .child(crate::i18n::ui().trash_recover_hint);
            }
            Dialog::Recovery => {
                submit = ui.recover_yes;
                body = body.child(ui.recover_detail);
                for (i, &id) in state.catalog.pending.iter().enumerate() {
                    if let Some(path) = state.catalog.files.get(&id) {
                        body = body.child(
                            Button::new(("recover", i))
                                .ghost()
                                .selected(self.recovery_selection.contains(&id))
                                .child(path.display().to_string())
                                .on_click(cx.listener(move |w, _, _, cx| {
                                    if !w.recovery_selection.remove(&id) {
                                        w.recovery_selection.insert(id);
                                    }
                                    cx.notify();
                                })),
                        );
                    }
                }
                buttons = buttons.child(
                    Button::new("forget-snapshots")
                        .ghost()
                        .child(crate::i18n::ui().discard_selected)
                        .on_click(cx.listener(|w, _, window, cx| {
                            let result = w.state.update(cx, |s, ctx| -> Result<(), String> {
                                for id in &w.recovery_selection {
                                    s.recovery_store()
                                        .clear_recovery(s.project_id.ok_or("No project")?, *id)?;
                                    s.catalog.pending.remove(id);
                                }
                                ctx.notify();
                                Ok(())
                            });
                            if let Err(e) = result {
                                w.error = Some(e);
                            } else {
                                w.cancel_modal(window, cx);
                            }
                        })),
                );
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
        if !matches!(form, Dialog::About) {
            buttons = buttons.child(
                Button::new("cancel")
                    .ghost()
                    .child(if matches!(form, Dialog::Recovery) {
                        crate::i18n::ui().later
                    } else {
                        crate::i18n::ui().cancel
                    })
                    .on_click(cx.listener(|w, _, window, cx| w.cancel_modal(window, cx))),
            );
        }
        buttons = buttons.child(
            Button::new("confirm")
                .primary()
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
    /// Settings dialog with a left sidebar of sections and a right content
    /// pane. Only the selected section's controls are rendered.
    fn settings_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = crate::i18n::ui();
        let active = self.settings_section;
        let weak = cx.weak_entity();
        let mut nav = v_flex()
            .id("settings-nav")
            .w(px(150.))
            .flex_shrink_0()
            .h_full()
            .gap_1()
            .border_r_1()
            .border_color(cx.theme().border)
            .pr_2();
        for section in SettingsSection::ALL {
            let selected = section == active;
            nav = nav.child(
                Button::new(("settings-section", section as usize))
                    .ghost()
                    .selected(selected)
                    .child(section.label())
                    .on_click(cx.listener(move |w, _, _, cx| {
                        w.settings_section = section;
                        cx.notify();
                    })),
            );
        }
        let content = match active {
            SettingsSection::Language => self.settings_language(cx),
            SettingsSection::General => self.settings_general(cx, weak.clone()),
            SettingsSection::View => self.settings_view_section(weak),
            SettingsSection::Editing => self.settings_editing(cx),
        };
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
                        .w(px(680.))
                        .max_w_full()
                        .h(px(460.))
                        .max_h_full()
                        .bg(cx.theme().background)
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded_xl()
                        .shadow_lg()
                        .p_5()
                        .gap_3()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child(ui.settings),
                        )
                        .child(
                            h_flex().flex_1().min_h_0().gap_4().child(nav).child(
                                v_flex()
                                    .id("settings-content")
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .gap_3()
                                    .text_sm()
                                    .child(content),
                            ),
                        )
                        .child(
                            h_flex().justify_end().child(
                                Button::new("settings-done")
                                    .primary()
                                    .child(ui.ok)
                                    .on_click(
                                        cx.listener(|w, _, window, cx| w.confirm(window, cx)),
                                    ),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn settings_language(&self, cx: &Context<Self>) -> AnyElement {
        let mut body = v_flex().gap_3();
        body = body.child(
            h_flex()
                .justify_between()
                .child(crate::i18n::ui().language)
                .child(
                    Button::new("language")
                        .ghost()
                        .child(format!("{}  ›", crate::i18n::current().name()))
                        .on_click(cx.listener(|w, _, _, cx| {
                            let next = crate::i18n::current().next();
                            // Persist immediately so the choice survives a
                            // restart (mirrors store_keys); then switch live.
                            let result = pg_config::update(
                                &pg_config::FileConfigStore::with_default_directory(),
                                |c| c.appearance.locale = next.code().into(),
                            );
                            match result {
                                Ok(updated) => {
                                    w.config.appearance.locale = updated.appearance.locale;
                                    crate::i18n::activate(next, cx);
                                }
                                Err(e) => w.error = Some(e.to_string()),
                            }
                            cx.notify();
                        })),
                ),
        );
        body.into_any_element()
    }

    fn settings_general(&self, cx: &Context<Self>, weak: gpui_kit::WeakEntity<Self>) -> AnyElement {
        let ui = crate::i18n::ui();
        let prefs = &self.config.workspace;
        let ed = &self.config.editor;
        let mut body = v_flex().gap_3();
        body = body.child(ui.default_parent_folder).child(
            h_flex()
                .gap_2()
                .child(
                    div().flex_1().child(
                        div()
                            .on_key_down(|event, _, cx| {
                                if event.keystroke.key != "escape" {
                                    cx.stop_propagation();
                                }
                            })
                            .child(Input::new(&self.fields[1])),
                    ),
                )
                .child(
                    Button::new("browse")
                        .ghost()
                        .child(ui.browse)
                        .on_click(cx.listener(move |s, _, window, cx| {
                            s.choose(Pick::DefaultDirectory, window, cx)
                        })),
                ),
        );
        for (i, (name, on)) in [
            (ui.show_home, prefs.show_home),
            (ui.restore_tabs, prefs.restore_tabs),
            (ui.autosave_snapshots, ed.autosave_enabled),
        ]
        .into_iter()
        .enumerate()
        {
            body = body.child(self.toggle_row(i, name, on, weak.clone()));
        }
        for (i, (label, value)) in [
            (
                ui.snapshot_interval,
                format!("{} s", ed.autosave_interval_secs),
            ),
            (ui.zoom_sensitivity, format!("{}%", prefs.sensitivity)),
            (ui.collision_mode, ed.collision_strategy.clone()),
            (ui.theme, self.config.appearance.theme.clone()),
            (ui.recent_projects_count, prefs.recent_limit.to_string()),
        ]
        .into_iter()
        .enumerate()
        {
            body = body.child(self.cycle_row(i, label, &value, cx));
        }
        body.into_any_element()
    }

    fn settings_view_section(&self, weak: gpui_kit::WeakEntity<Self>) -> AnyElement {
        let ui = crate::i18n::ui();
        let prefs = &self.config.workspace;
        let ed = &self.config.editor;
        let mut body = v_flex().gap_3();
        for (i, (name, on)) in [
            (ui.show_grid, ed.grid_visible),
            (ui.smart_snapping, ed.smart_snap),
            (ui.show_minimap, prefs.minimap),
            (ui.reverse_zoom, prefs.reverse_zoom),
        ]
        .into_iter()
        .enumerate()
        {
            body = body.child(self.toggle_row(i, name, on, weak.clone()));
        }
        body.into_any_element()
    }

    fn settings_editing(&self, cx: &Context<Self>) -> AnyElement {
        let ui = crate::i18n::ui();
        let mut body = v_flex().gap_3();
        body = body.child(
            h_flex().justify_between().child(ui.shortcuts).child(
                Button::new("reset-keys")
                    .ghost()
                    .child(ui.restore_defaults)
                    .on_click(cx.listener(|w, _, _, cx| {
                        w.error = w.store_keys(Keymap::default_keymap()).err();
                        cx.notify();
                    })),
            ),
        );
        for (i, binding) in self.keymap.bindings().into_iter().enumerate() {
            body = body.child(
                h_flex()
                    .justify_between()
                    .text_xs()
                    .child(format!("{} · {}", binding.context, binding.action))
                    .child(
                        Button::new(("edit-key", i))
                            .ghost()
                            .child(binding.chord.to_string())
                            .on_click(cx.listener(move |w, _, window, cx| {
                                w.dialog(Dialog::Shortcut(binding.clone()), window, cx)
                            })),
                    ),
            );
        }
        body.into_any_element()
    }

    fn toggle_row(
        &self,
        i: usize,
        name: &'static str,
        on: bool,
        weak: gpui_kit::WeakEntity<Self>,
    ) -> AnyElement {
        h_flex()
            .justify_between()
            .child(name)
            .child(
                Switch::new(("preference", i))
                    .accessibility_label(name)
                    .checked(on)
                    .on_click(move |checked, _, cx| {
                        // The weak handle only fails if the workspace was
                        // dropped between render and click (window closed).
                        let _ = weak.update(cx, |w, cx| {
                            let cfg = &mut w.config;
                            let field = match i {
                                0 => &mut cfg.workspace.show_home,
                                1 => &mut cfg.workspace.restore_tabs,
                                2 => &mut cfg.editor.grid_visible,
                                3 => &mut cfg.editor.smart_snap,
                                4 => &mut cfg.workspace.minimap,
                                5 => &mut cfg.workspace.reverse_zoom,
                                _ => &mut cfg.editor.autosave_enabled,
                            };
                            *field = *checked;
                            cx.notify();
                        });
                    }),
            )
            .into_any_element()
    }

    fn cycle_row(
        &self,
        i: usize,
        label: &'static str,
        value: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        h_flex()
            .justify_between()
            .child(label)
            .child(
                Button::new(("cycle", i))
                    .ghost()
                    .child(format!("{value}  ›"))
                    .on_click(cx.listener(move |w, _, _, cx| {
                        let cfg = &mut w.config;
                        match i {
                            0 => {
                                cfg.editor.autosave_interval_secs =
                                    match cfg.editor.autosave_interval_secs {
                                        10 => 30,
                                        30 => 60,
                                        60 => 120,
                                        _ => 10,
                                    }
                            }
                            1 => {
                                cfg.workspace.sensitivity = match cfg.workspace.sensitivity {
                                    50 => 75,
                                    75 => 100,
                                    100 => 150,
                                    150 => 200,
                                    _ => 50,
                                }
                            }
                            2 => {
                                cfg.editor.collision_strategy =
                                    match cfg.editor.collision_strategy.as_str() {
                                        "push" => "block",
                                        "block" => "none",
                                        _ => "push",
                                    }
                                    .into()
                            }
                            3 => {
                                cfg.appearance.theme = match cfg.appearance.theme.as_str() {
                                    "dark" => "light",
                                    "light" => "system",
                                    _ => "dark",
                                }
                                .into()
                            }
                            _ => {
                                cfg.workspace.recent_limit = match cfg.workspace.recent_limit {
                                    10 => 20,
                                    20 => 50,
                                    _ => 10,
                                }
                            }
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}
