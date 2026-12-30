//! Shared settings group for editing the adaptive context budget (DOC-084).

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, SharedString,
    Styled, WeakEntity, Window,
    component::{
        ActiveTheme,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        setting::{SettingField, SettingGroup, SettingItem},
    },
    div,
};
use pg_config::{ContextModelOverride, ContextPolicyConfig};

type ReadPolicy<T> = Rc<dyn Fn(&T) -> ContextPolicyConfig>;
type WritePolicy<T> = Rc<dyn Fn(&mut T, ContextPolicyConfig, &mut Context<T>)>;

enum Status {
    Error(String),
    Info(String),
}

struct ContextBudgetForm {
    soft_limit: Entity<InputState>,
    threshold_percent: Entity<InputState>,
    headroom_tokens: Entity<InputState>,
    reserve_tokens: Entity<InputState>,
    keep_recent_tokens: Entity<InputState>,
    model_overrides: Entity<InputState>,
    last_synced: ContextPolicyConfig,
}

impl ContextBudgetForm {
    fn new(window: &mut Window, cx: &mut App, policy: &ContextPolicyConfig) -> Self {
        let input = |value: String, window: &mut Window, cx: &mut App| {
            cx.new(|cx| InputState::new(window, cx).default_value(SharedString::from(value)))
        };
        Self {
            soft_limit: input(policy.soft_limit_tokens.to_string(), window, cx),
            threshold_percent: input(policy.threshold_percent.to_string(), window, cx),
            headroom_tokens: input(policy.headroom_tokens.to_string(), window, cx),
            reserve_tokens: input(policy.reserve_tokens.to_string(), window, cx),
            keep_recent_tokens: input(policy.keep_recent_tokens.to_string(), window, cx),
            model_overrides: input(overrides_text(&policy.model_overrides), window, cx),
            last_synced: policy.clone(),
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut App, policy: &ContextPolicyConfig) {
        if self.last_synced != *policy {
            self.apply(window, cx, policy);
        }
    }

    fn apply(&mut self, window: &mut Window, cx: &mut App, policy: &ContextPolicyConfig) {
        let values = [
            policy.soft_limit_tokens.to_string(),
            policy.threshold_percent.to_string(),
            policy.headroom_tokens.to_string(),
            policy.reserve_tokens.to_string(),
            policy.keep_recent_tokens.to_string(),
            overrides_text(&policy.model_overrides),
        ];
        let inputs = [
            &self.soft_limit,
            &self.threshold_percent,
            &self.headroom_tokens,
            &self.reserve_tokens,
            &self.keep_recent_tokens,
            &self.model_overrides,
        ];
        for (input, value) in inputs.into_iter().zip(values) {
            input.update(cx, |input, cx| {
                input.set_value(SharedString::from(value), window, cx);
            });
        }
        self.last_synced = policy.clone();
    }

    fn values(&self, cx: &App) -> [String; 6] {
        [
            self.soft_limit.read(cx).value().to_string(),
            self.threshold_percent.read(cx).value().to_string(),
            self.headroom_tokens.read(cx).value().to_string(),
            self.reserve_tokens.read(cx).value().to_string(),
            self.keep_recent_tokens.read(cx).value().to_string(),
            self.model_overrides.read(cx).value().to_string(),
        ]
    }
}

fn overrides_text(overrides: &[ContextModelOverride]) -> String {
    if overrides.is_empty() {
        String::new()
    } else {
        serde_json::to_string(overrides).unwrap_or_default()
    }
}

fn parse_policy(values: &[String; 6], auto: bool) -> Result<ContextPolicyConfig, String> {
    let number = |text: &str, label: &str| -> Result<usize, String> {
        text.trim()
            .parse::<usize>()
            .map_err(|_| format!("{label} 必须是非负整数"))
    };
    let soft_limit_tokens = number(&values[0], "有效窗口软上限")?;
    if soft_limit_tokens > 100_000_000 {
        return Err("有效窗口软上限不能超过 100000000".into());
    }
    let threshold_percent = values[1]
        .trim()
        .parse::<u32>()
        .map_err(|_| "压缩阈值百分比必须是整数".to_owned())?;
    if !(1..=100).contains(&threshold_percent) {
        return Err("压缩阈值百分比必须在 1 到 100 之间".into());
    }
    let headroom_tokens = number(&values[2], "输出预留余量")?;
    if headroom_tokens > 10_000_000 {
        return Err("输出预留余量不能超过 10000000".into());
    }
    let reserve_tokens = number(&values[3], "最小预留")?;
    if !(1..=100_000_000).contains(&reserve_tokens) {
        return Err("最小预留必须在 1 到 100000000 之间".into());
    }
    let keep_recent_tokens = number(&values[4], "保留最近原文")?;
    if keep_recent_tokens > 100_000_000 {
        return Err("保留最近原文不能超过 100000000".into());
    }
    let overrides_text = values[5].trim();
    let model_overrides: Vec<ContextModelOverride> = if overrides_text.is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(overrides_text)
            .map_err(|error| format!("模型覆盖 JSON 无效：{error}"))?
    };
    Ok(ContextPolicyConfig {
        auto,
        soft_limit_tokens,
        threshold_percent,
        headroom_tokens,
        reserve_tokens,
        keep_recent_tokens,
        model_overrides,
    })
}

pub(crate) fn context_budget_group<T: 'static>(
    weak: &WeakEntity<T>,
    read: impl Fn(&T) -> ContextPolicyConfig + 'static,
    write: impl Fn(&mut T, ContextPolicyConfig, &mut Context<T>) + 'static,
) -> SettingGroup {
    let read: ReadPolicy<T> = Rc::new(read);
    let write: WritePolicy<T> = Rc::new(write);
    let status: Rc<RefCell<Option<Status>>> = Rc::new(RefCell::new(None));
    let auto_item = {
        let read_weak = weak.clone();
        let write_weak = weak.clone();
        let read_value = read.clone();
        let read_write = read.clone();
        let write_auto = write.clone();
        SettingItem::new(
            "自动压缩",
            SettingField::switch(
                move |cx: &App| {
                    read_weak
                        .read_with(cx, |view, _| read_value(view).auto)
                        .unwrap_or(true)
                },
                move |value: bool, cx: &mut App| {
                    let _ = write_weak.update(cx, |view, cx| {
                        let mut policy = read_write(view);
                        policy.auto = value;
                        write_auto(view, policy, cx);
                    });
                },
            ),
        )
        .description("达到阈值时自动生成压缩摘要；关闭后只统计不压缩")
    };
    let form_item = SettingItem::render({
        let weak = weak.clone();
        let read = read.clone();
        let write = write.clone();
        let status = status.clone();
        move |_, window, cx| context_form(&weak, &read, &write, &status, window, cx)
    });
    SettingGroup::new()
        .title("上下文预算")
        .description(
            "模型窗口与最大输出 token 自动从 /models 读取；这里调整本地压缩策略与模型覆盖（model_overrides 为 JSON 数组）。",
        )
        .items([auto_item, form_item])
}

fn context_form<T: 'static>(
    weak: &WeakEntity<T>,
    read: &ReadPolicy<T>,
    write: &WritePolicy<T>,
    status: &Rc<RefCell<Option<Status>>>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let initial = weak.read_with(cx, |view, _| read(view)).unwrap_or_default();
    let form = window.use_keyed_state(
        SharedString::from("context-budget-form"),
        cx,
        |window, cx| ContextBudgetForm::new(window, cx, &initial),
    );
    let current = weak.read_with(cx, |view, _| read(view)).unwrap_or_default();
    form.update(cx, |form, cx| form.sync(window, cx, &current));

    let auto = current.auto;
    let soft = form.read(cx).soft_limit.clone();
    let threshold = form.read(cx).threshold_percent.clone();
    let headroom = form.read(cx).headroom_tokens.clone();
    let reserve = form.read(cx).reserve_tokens.clone();
    let keep_recent = form.read(cx).keep_recent_tokens.clone();
    let overrides = form.read(cx).model_overrides.clone();

    let theme = cx.theme();
    let mut container = div().flex().flex_col().gap_2().child(
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(format!(
                "自动压缩：{}（修改后点击保存）",
                if auto { "开启" } else { "关闭" }
            )),
    );
    for (label, hint, input) in [
        (
            "有效窗口软上限 (tokens)",
            "与模型窗口取较小值；0 表示不限制，直接使用模型窗口",
            soft,
        ),
        (
            "压缩阈值百分比 (%)",
            "投影 token 超过有效窗口该比例时触发压缩（1-100）",
            threshold,
        ),
        (
            "输出预留余量 (tokens)",
            "与模型最大输出 token 相加得到输出预留",
            headroom,
        ),
        (
            "最小预留 (tokens)",
            "压缩时必须为后续输出保留的最小空间（至少 1）",
            reserve,
        ),
        (
            "保留最近原文 (tokens)",
            "压缩后保留最近消息原文的 token 预算",
            keep_recent,
        ),
        (
            "模型覆盖 JSON (model_overrides)",
            "可留空；示例：[{\"provider\":\"qwenwork\",\"model\":\"qwenwork/deepseek-flash\",\"threshold_percent\":75}]",
            overrides,
        ),
    ] {
        container = container.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(hint),
                )
                .child(Input::new(&input)),
        );
    }
    let save_form = form.clone();
    let save_weak = weak.clone();
    let save_read = read.clone();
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
                Button::new("context-budget-save")
                    .primary()
                    .label("保存上下文预算")
                    .on_click(move |_, _, cx| {
                        let values = save_form.read(cx).values(cx);
                        let auto = save_weak
                            .read_with(cx, |view, _| save_read(view).auto)
                            .unwrap_or(true);
                        match parse_policy(&values, auto) {
                            Ok(policy) => {
                                let result = save_weak.update(cx, |view, cx| {
                                    save_write(view, policy.clone(), cx);
                                });
                                if result.is_ok() {
                                    save_form.update(cx, |form, cx| {
                                        form.last_synced = policy;
                                        cx.notify();
                                    });
                                    *save_status.borrow_mut() =
                                        Some(Status::Info("上下文预算已保存".into()));
                                } else {
                                    *save_status.borrow_mut() =
                                        Some(Status::Error("保存失败：视图已关闭".into()));
                                }
                            }
                            Err(error) => {
                                *save_status.borrow_mut() = Some(Status::Error(error));
                            }
                        }
                        cx.refresh_windows();
                    }),
            )
            .child(
                Button::new("context-budget-reset")
                    .label("恢复默认")
                    .on_click(move |_, window, cx| {
                        let policy = ContextPolicyConfig::default();
                        let _ = reset_weak.update(cx, |view, cx| {
                            reset_write(view, policy.clone(), cx);
                        });
                        reset_form.update(cx, |form, cx| {
                            form.apply(window, cx, &policy);
                        });
                        *reset_status.borrow_mut() =
                            Some(Status::Info("已恢复默认上下文预算".into()));
                        cx.refresh_windows();
                    }),
            ),
    );
    if let Some(message) = status.borrow().as_ref() {
        let (text, color) = match message {
            Status::Error(message) => (message.clone(), theme.danger),
            Status::Info(message) => (message.clone(), theme.muted_foreground),
        };
        container = container.child(div().text_xs().text_color(color).child(text));
    }
    container.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(
        soft: &str,
        threshold: &str,
        headroom: &str,
        reserve: &str,
        keep: &str,
        overrides: &str,
    ) -> [String; 6] {
        [
            soft.into(),
            threshold.into(),
            headroom.into(),
            reserve.into(),
            keep.into(),
            overrides.into(),
        ]
    }

    #[test]
    fn parses_valid_policy_with_overrides() {
        let parsed = parse_policy(
            &values(
                "64000",
                "75",
                "4096",
                "8192",
                "12000",
                r#"[{"provider":"qwenwork","model":"qwenwork/deepseek-flash","threshold_percent":70}]"#,
            ),
            true,
        )
        .unwrap();
        assert!(parsed.auto);
        assert_eq!(parsed.soft_limit_tokens, 64_000);
        assert_eq!(parsed.threshold_percent, 75);
        assert_eq!(parsed.headroom_tokens, 4_096);
        assert_eq!(parsed.reserve_tokens, 8_192);
        assert_eq!(parsed.keep_recent_tokens, 12_000);
        assert_eq!(parsed.model_overrides.len(), 1);
        assert_eq!(parsed.model_overrides[0].threshold_percent, Some(70));
    }

    #[test]
    fn rejects_out_of_range_and_invalid_json() {
        assert!(parse_policy(&values("1", "0", "1", "1", "1", ""), true).is_err());
        assert!(parse_policy(&values("1", "101", "1", "1", "1", ""), true).is_err());
        assert!(parse_policy(&values("abc", "80", "1", "1", "1", ""), true).is_err());
        assert!(parse_policy(&values("1", "80", "1", "0", "1", ""), true).is_err());
        assert!(parse_policy(&values("1", "80", "1", "1", "1", "{bad"), true).is_err());
        assert!(parse_policy(&values("1", "80", "1", "1", "1", "[{}]"), true).is_err());
    }
}
