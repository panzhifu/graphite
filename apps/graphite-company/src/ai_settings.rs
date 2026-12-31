//! Shared AI settings helpers: reasoning-effort choices and employee overrides.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, SharedString,
    Styled, WeakEntity, Window,
    component::{
        ActiveTheme, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        setting::{SettingGroup, SettingItem},
    },
    div,
};
use pg_agent_core::{ModelProviderConfig, cached_model_context_info, reasoning_effort_choices};
use pg_config::{AiConfig, AiEmployeeOverride};

type ReadOverrides<T> = Rc<dyn Fn(&T) -> Vec<AiEmployeeOverride>>;
type WriteOverrides<T> = Rc<dyn Fn(&mut T, Vec<AiEmployeeOverride>, &mut Context<T>)>;

fn lookup_config(ai: &AiConfig) -> ModelProviderConfig {
    ModelProviderConfig {
        provider: ai.provider.clone(),
        api: ai.api.clone(),
        api_key: None,
        base_url: ai.base_url.clone(),
        model: ai.model.clone(),
        reasoning_effort: None,
    }
}

fn level_label(level: &str) -> String {
    match level {
        "off" => "off · 关闭思考".into(),
        "minimal" => "minimal · 极低".into(),
        "low" => "low · 低".into(),
        "medium" => "medium · 中".into(),
        "high" => "high · 高".into(),
        "xhigh" => "xhigh · 超高".into(),
        "max" => "max · 最高".into(),
        other => other.to_owned(),
    }
}

/// Selectable reasoning effort values for the configured model route.
/// Levels declared by `/v1/models` come first; undeclared routes fall back to
/// the standard levels.
pub(crate) fn reasoning_effort_options(ai: &AiConfig) -> Vec<(SharedString, SharedString)> {
    let info = cached_model_context_info(&lookup_config(ai));
    let levels = reasoning_effort_choices(info.as_ref());
    let mut options = vec![(
        SharedString::from(""),
        SharedString::from("默认（跟随模型）"),
    )];
    for level in levels {
        let label = level_label(&level);
        options.push((SharedString::from(level), SharedString::from(label)));
    }
    options
}

fn overrides_text(overrides: &[AiEmployeeOverride]) -> String {
    if overrides.is_empty() {
        String::new()
    } else {
        serde_json::to_string_pretty(overrides).unwrap_or_default()
    }
}

fn parse_overrides(text: &str) -> Result<Vec<AiEmployeeOverride>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let overrides: Vec<AiEmployeeOverride> =
        serde_json::from_str(text).map_err(|error| format!("员工/角色覆盖 JSON 无效：{error}"))?;
    for entry in &overrides {
        let has_employee = !entry.employee_id.trim().is_empty();
        let has_role = !entry.role_id.trim().is_empty();
        if has_employee == has_role {
            return Err("每条覆盖必须且只能填写 employee_id 或 role_id 之一".into());
        }
        if entry
            .model
            .as_deref()
            .is_some_and(|model| model.trim().is_empty())
        {
            return Err("model 不能为空字符串，跟随全局模型请省略该字段".into());
        }
        if let Some(backend) = entry.agent_backend.as_deref() {
            if backend.trim().is_empty() {
                return Err("agent_backend 不能为空字符串，跟随全局后端请省略该字段".into());
            }
            if pg_agent_core::AgentBackendKind::parse(backend).is_none() {
                return Err(format!(
                    "未知 agent_backend：{backend}（可选 builtin / claude-code / codex / acp）"
                ));
            }
        }
    }
    Ok(overrides)
}

enum FormStatus {
    Error(String),
    Info(String),
}

struct OverridesForm {
    input: Entity<InputState>,
    last_synced: Vec<AiEmployeeOverride>,
}

impl OverridesForm {
    fn new(window: &mut Window, cx: &mut App, overrides: &[AiEmployeeOverride]) -> Self {
        Self {
            input: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(SharedString::from(overrides_text(overrides)))
            }),
            last_synced: overrides.to_vec(),
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut App, overrides: &[AiEmployeeOverride]) {
        if self.last_synced == overrides {
            return;
        }
        self.input.update(cx, |input, cx| {
            input.set_value(SharedString::from(overrides_text(overrides)), window, cx);
        });
        self.last_synced = overrides.to_vec();
    }
}

pub(crate) fn employee_overrides_group<T: 'static>(
    weak: &WeakEntity<T>,
    read: impl Fn(&T) -> Vec<AiEmployeeOverride> + 'static,
    write: impl Fn(&mut T, Vec<AiEmployeeOverride>, &mut Context<T>) + 'static,
) -> SettingGroup {
    let read: ReadOverrides<T> = Rc::new(read);
    let write: WriteOverrides<T> = Rc::new(write);
    let status: Rc<RefCell<Option<FormStatus>>> = Rc::new(RefCell::new(None));
    let item = SettingItem::render({
        let weak = weak.clone();
        move |_, window, cx| overrides_form(&weak, &read, &write, &status, window, cx)
    })
    .keywords(["员工", "角色", "模型", "推理强度", "employee_overrides"]);
    SettingGroup::new()
        .title("员工/角色模型覆盖")
        .description(
            "按员工工号或岗位 ID 覆盖模型与推理强度；employee_id 优先于 role_id，多个 role_id 按配置顺序覆盖。示例：[{\"employee_id\":\"GH-0000\",\"reasoning_effort\":\"max\"}] 或 [{\"role_id\":\"engineering\",\"model\":\"qwenwork/deepseek-flash\",\"reasoning_effort\":\"high\"}]；留空表示清空覆盖。",
        )
        .item(item)
}

fn overrides_form<T: 'static>(
    weak: &WeakEntity<T>,
    read: &ReadOverrides<T>,
    write: &WriteOverrides<T>,
    status: &Rc<RefCell<Option<FormStatus>>>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let initial = weak.read_with(cx, |view, _| read(view)).unwrap_or_default();
    let form = window.use_keyed_state(
        SharedString::from("ai-employee-overrides-form"),
        cx,
        |window, cx| OverridesForm::new(window, cx, &initial),
    );
    let current = weak.read_with(cx, |view, _| read(view)).unwrap_or_default();
    form.update(cx, |form, cx| form.sync(window, cx, &current));

    let input = form.read(cx).input.clone();
    let theme = cx.theme();
    let mut container = div().flex().flex_col().gap_2().child(
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child("JSON 数组，修改后点击保存"),
    );
    container = container.child(Input::new(&input));

    let save_form = form.clone();
    let save_weak = weak.clone();
    let save_write = write.clone();
    let save_status = status.clone();
    let reset_form = form.clone();
    let reset_weak = weak.clone();
    let reset_write = write.clone();
    let reset_status = status.clone();
    container = container.child(
        h_flex()
            .gap_2()
            .child(
                Button::new("ai-employee-overrides-save")
                    .primary()
                    .label("保存员工覆盖")
                    .on_click(move |_, _, cx| {
                        let text = save_form.read(cx).input.read(cx).value().to_string();
                        match parse_overrides(&text) {
                            Ok(overrides) => {
                                let result = save_weak.update(cx, |view, cx| {
                                    save_write(view, overrides.clone(), cx);
                                });
                                if result.is_ok() {
                                    save_form.update(cx, |form, cx| {
                                        form.last_synced = overrides;
                                        cx.notify();
                                    });
                                    *save_status.borrow_mut() =
                                        Some(FormStatus::Info("员工/角色模型覆盖已保存".into()));
                                } else {
                                    *save_status.borrow_mut() =
                                        Some(FormStatus::Error("保存失败：视图已关闭".into()));
                                }
                            }
                            Err(error) => {
                                *save_status.borrow_mut() = Some(FormStatus::Error(error));
                            }
                        }
                        cx.refresh_windows();
                    }),
            )
            .child(
                Button::new("ai-employee-overrides-reset")
                    .label("清空覆盖")
                    .on_click(move |_, window, cx| {
                        let _ = reset_weak.update(cx, |view, cx| {
                            reset_write(view, Vec::new(), cx);
                        });
                        reset_form.update(cx, |form, cx| {
                            form.last_synced = Vec::new();
                            form.input.update(cx, |input, cx| {
                                input.set_value(SharedString::from(""), window, cx);
                            });
                            cx.notify();
                        });
                        *reset_status.borrow_mut() =
                            Some(FormStatus::Info("已清空员工/角色模型覆盖".into()));
                        cx.refresh_windows();
                    }),
            ),
    );
    if let Some(current) = status.borrow().as_ref() {
        let (text, color) = match current {
            FormStatus::Error(message) => (message.clone(), theme.danger),
            FormStatus::Info(message) => (message.clone(), theme.muted_foreground),
        };
        container = container.child(div().text_xs().text_color(color).child(text));
    }
    container.into_any_element()
}

type AgentAction<T> = Rc<dyn Fn(&mut T, &mut Context<T>)>;
type AgentKindAction<T> = Rc<dyn Fn(&mut T, &str, &mut Context<T>)>;

/// External agent CLI controls: probe install/auth/model catalog/usage, open a
/// terminal for login, or launch the CLI self-update flow.
pub(crate) fn agent_environment_group<T: 'static>(
    weak: &WeakEntity<T>,
    probe: impl Fn(&mut T, &mut Context<T>) + 'static,
    login: impl Fn(&mut T, &str, &mut Context<T>) + 'static,
    update: impl Fn(&mut T, &str, &mut Context<T>) + 'static,
) -> SettingGroup {
    let probe = Rc::new(probe) as AgentAction<T>;
    let login = Rc::new(login) as AgentKindAction<T>;
    let update = Rc::new(update) as AgentKindAction<T>;
    let weak = weak.clone();
    let item = SettingItem::render(move |_, _, _| {
        let probe_button = {
            let weak = weak.clone();
            let probe = probe.clone();
            Button::new("agent-env-probe")
                .small()
                .label("检测外部 Agent 环境")
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| probe(view, cx));
                })
        };
        let kind_button = |id: &'static str,
                           label: &'static str,
                           kind: &'static str,
                           action: AgentKindAction<T>| {
            let weak = weak.clone();
            let action = action.clone();
            let kind = kind.to_owned();
            Button::new(id)
                .small()
                .label(label)
                .on_click(move |_, _, cx| {
                    let _ = weak.update(cx, |view, cx| action(view, &kind, cx));
                })
        };
        let login_claude = kind_button(
            "agent-login-claude",
            "登录 Claude Code",
            "claude-code",
            login.clone(),
        );
        let login_codex = kind_button("agent-login-codex", "登录 Codex", "codex", login.clone());
        let update_claude = kind_button(
            "agent-update-claude",
            "更新 Claude Code",
            "claude-code",
            update.clone(),
        );
        let update_codex = kind_button("agent-update-codex", "更新 Codex", "codex", update.clone());
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(probe_button)
            .child(login_claude)
            .child(login_codex)
            .child(update_claude)
            .child(update_codex)
            .into_any_element()
    })
    .keywords(["外部 Agent", "检测", "登录", "更新", "Claude", "Codex"]);
    SettingGroup::new().title("外部 Agent 环境").item(item)
}
