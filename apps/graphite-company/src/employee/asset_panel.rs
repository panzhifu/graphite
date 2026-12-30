//! Unified company asset panel: software project repositories, installed
//! skills and content-addressed canvas resource assets.

use crate::company_workbench::asset_library::{self, AssetOverview};
use gpui_kit::{
    Context, ElementId, EventEmitter, FocusHandle, FontWeight, IntoElement, Render, ScrollHandle,
    TestSupportExt, Window,
    assets::IconName,
    component::{ActiveTheme, Icon, h_flex, v_flex},
    div,
    prelude::*,
    px,
};
use pg_canvas_ui::scroll::floating_scrollbar;

pub(super) enum AssetPanelEvent {
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssetFilter {
    All,
    Software,
    Skill,
    Resource,
}

impl AssetFilter {
    const ALL: [Self; 4] = [Self::All, Self::Software, Self::Skill, Self::Resource];

    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Software => "软件",
            Self::Skill => "技能",
            Self::Resource => "资源",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum AssetKey {
    Software(String),
    Skill(String),
    Resource { canvas: String, hash: String },
}

struct AssetItem {
    key: AssetKey,
    badge: &'static str,
    title: String,
    subtitle: String,
}

pub(super) struct AssetPanel {
    overview: Option<Result<AssetOverview, String>>,
    filter: AssetFilter,
    selected: Option<AssetKey>,
    loading: bool,
    focus: FocusHandle,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
}

impl EventEmitter<AssetPanelEvent> for AssetPanel {}

impl AssetPanel {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut panel = Self {
            overview: None,
            filter: AssetFilter::All,
            selected: None,
            loading: false,
            focus,
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
        };
        panel.reload(cx);
        panel
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let root = pg_config::FileConfigStore::default_directory();
                    asset_library::query_assets(&root, None, None)
                        .map_err(|error| error.to_string())
                })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.loading = false;
                let items = result
                    .as_ref()
                    .map(|overview| panel.items_of(overview))
                    .unwrap_or_default();
                if let Some(selected) = &panel.selected
                    && !items.iter().any(|item| &item.key == selected)
                {
                    panel.selected = None;
                }
                panel.overview = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(AssetPanelEvent::Close);
    }

    fn items_of(&self, overview: &AssetOverview) -> Vec<AssetItem> {
        let mut items = Vec::new();
        if matches!(self.filter, AssetFilter::All | AssetFilter::Software) {
            for project in &overview.software {
                items.push(AssetItem {
                    key: AssetKey::Software(project.project_id.clone()),
                    badge: "软件",
                    title: project.name.clone(),
                    subtitle: format!(
                        "{} · {} · {}",
                        project.project_id, project.status, project.priority
                    ),
                });
            }
        }
        if matches!(self.filter, AssetFilter::All | AssetFilter::Skill) {
            for skill in &overview.skills {
                items.push(AssetItem {
                    key: AssetKey::Skill(skill.skill_id.clone()),
                    badge: "技能",
                    title: skill.title.clone(),
                    subtitle: format!(
                        "{} · {} · 资源 {}",
                        skill.skill_id,
                        if skill.enabled {
                            "已启用"
                        } else {
                            "已停用"
                        },
                        skill.resource_count
                    ),
                });
            }
        }
        if matches!(self.filter, AssetFilter::All | AssetFilter::Resource) {
            for resource in &overview.resources {
                items.push(AssetItem {
                    key: AssetKey::Resource {
                        canvas: resource.canvas.clone(),
                        hash: resource.hash.clone(),
                    },
                    badge: "资源",
                    title: resource
                        .path
                        .clone()
                        .unwrap_or_else(|| resource.hash.chars().take(12).collect()),
                    subtitle: format!("{} · {}", resource.mime, format_size(resource.size_bytes)),
                });
            }
        }
        items
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<gpui_kit::SharedString>,
        cx: &Context<Self>,
        click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(29.))
            .px(px(10.))
            .rounded(px(7.))
            .text_size(px(12.))
            .cursor_pointer()
            .text_color(cx.theme().muted_foreground)
            .hover(|style| style.bg(cx.theme().muted))
            .child(label.into())
            .on_click(cx.listener(move |this, _, _, cx| click(this, cx)))
            .test_support()
    }

    fn detail(
        &self,
        overview: &AssetOverview,
        selected: Option<&AssetKey>,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let mut rows: Vec<(String, String)> = Vec::new();
        if let Some(key) = selected {
            match key {
                AssetKey::Software(id) => {
                    if let Some(project) = overview.software.iter().find(|p| &p.project_id == id) {
                        rows.push(("项目编号".into(), project.project_id.clone()));
                        rows.push(("名称".into(), project.name.clone()));
                        rows.push(("根路径".into(), project.root_path.clone()));
                        rows.push((
                            "默认分支".into(),
                            if project.default_branch.is_empty() {
                                "（非 Git 或未设置）".into()
                            } else {
                                project.default_branch.clone()
                            },
                        ));
                        rows.push(("优先级".into(), project.priority.clone()));
                        rows.push(("状态".into(), project.status.clone()));
                        rows.push((
                            "说明".into(),
                            if project.description.is_empty() {
                                "（无）".into()
                            } else {
                                project.description.clone()
                            },
                        ));
                    }
                }
                AssetKey::Skill(id) => {
                    if let Some(skill) = overview.skills.iter().find(|s| &s.skill_id == id) {
                        rows.push(("技能编号".into(), skill.skill_id.clone()));
                        rows.push(("标题".into(), skill.title.clone()));
                        rows.push((
                            "版本".into(),
                            if skill.version.is_empty() {
                                "（未标注）".into()
                            } else {
                                skill.version.clone()
                            },
                        ));
                        rows.push((
                            "说明".into(),
                            if skill.description.is_empty() {
                                "（无）".into()
                            } else {
                                skill.description.clone()
                            },
                        ));
                        rows.push((
                            "状态".into(),
                            if skill.enabled {
                                "已启用".into()
                            } else {
                                "已停用".into()
                            },
                        ));
                        rows.push((
                            "来源".into(),
                            format!(
                                "{} {}",
                                if skill.source_kind.is_empty() {
                                    "local"
                                } else {
                                    skill.source_kind.as_str()
                                },
                                skill.source_uri
                            )
                            .trim()
                            .to_owned(),
                        ));
                        rows.push(("资源数量".into(), skill.resource_count.to_string()));
                        rows.push((
                            "校验和".into(),
                            if skill.checksum.is_empty() {
                                "（无）".into()
                            } else {
                                skill.checksum.clone()
                            },
                        ));
                        rows.push((
                            "本地修改".into(),
                            if skill.locally_modified {
                                "是（更新前需确认覆盖）".into()
                            } else {
                                "否".into()
                            },
                        ));
                        rows.push(("文档节点".into(), skill.document_id.clone()));
                    }
                }
                AssetKey::Resource { canvas, hash } => {
                    if let Some(resource) = overview
                        .resources
                        .iter()
                        .find(|r| &r.canvas == canvas && &r.hash == hash)
                    {
                        rows.push(("画布".into(), resource.canvas.clone()));
                        rows.push(("归属".into(), resource.owner.clone()));
                        rows.push((
                            "资源路径".into(),
                            resource
                                .path
                                .clone()
                                .unwrap_or_else(|| "（未关联技能路径）".into()),
                        ));
                        rows.push(("MIME".into(), resource.mime.clone()));
                        rows.push((
                            "大小".into(),
                            format!(
                                "{} 字节（{}）",
                                resource.size_bytes,
                                format_size(resource.size_bytes)
                            ),
                        ));
                        rows.push(("哈希".into(), resource.hash.clone()));
                    }
                }
            }
        }
        if rows.is_empty() {
            return h_flex()
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("从左侧列表选择一项资产查看详情")
                .into_any_element();
        }
        let mut detail = v_flex().flex_1().min_w_0().min_h_0().h_full().gap_3().p_4();
        for (label, value) in rows {
            detail = detail.child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .w(px(76.))
                            .flex_shrink_0()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().text_size(px(13.)).child(value)),
            );
        }
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(
                div()
                    .id("company-asset-detail")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.detail_scroll)
                    .child(detail),
            )
            .child(floating_scrollbar(&self.detail_scroll, cx))
            .into_any_element()
    }
}

fn format_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

impl Render for AssetPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let header = h_flex()
            .w_full()
            .h(px(64.))
            .flex_shrink_0()
            .px(px(22.))
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(Icon::new(IconName::Database).size(px(18.)))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("资产"),
            )
            .child(div().flex_1())
            .child(self.button("asset-refresh", "刷新", cx, |panel, cx| panel.reload(cx)))
            .child(self.button("asset-close", "关闭", cx, |panel, cx| panel.close(cx)));
        let body = match &self.overview {
            None => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.muted_foreground)
                .child("正在读取公司资产…")
                .into_any_element(),
            Some(Err(error)) => div()
                .p(px(22.))
                .text_size(px(12.))
                .text_color(theme.danger)
                .child(format!("读取公司资产失败 · {error}"))
                .into_any_element(),
            Some(Ok(overview)) => {
                let items = self.items_of(overview);
                let selected = self
                    .selected
                    .clone()
                    .or_else(|| items.first().map(|item| item.key.clone()));
                let mut filters = h_flex().w_full().flex_wrap().gap_1().p_2();
                for filter in AssetFilter::ALL {
                    let active = filter == self.filter;
                    filters = filters.child(
                        div()
                            .id(ElementId::Name(format!("asset-filter-{filter:?}").into()))
                            .rounded(px(6.))
                            .px(px(8.))
                            .py(px(4.))
                            .text_size(px(11.))
                            .cursor_pointer()
                            .when(active, |element| {
                                element
                                    .bg(theme.primary.alpha(0.14))
                                    .text_color(theme.primary)
                            })
                            .when(!active, |element| {
                                element.hover(|style| style.bg(theme.muted))
                            })
                            .child(filter.label())
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.filter = filter;
                                let items = panel
                                    .overview
                                    .as_ref()
                                    .and_then(|result| result.as_ref().ok())
                                    .map(|overview| panel.items_of(overview))
                                    .unwrap_or_default();
                                if !items
                                    .iter()
                                    .any(|item| Some(&item.key) == panel.selected.as_ref())
                                {
                                    panel.selected = items.first().map(|item| item.key.clone());
                                }
                                panel.list_scroll.set_offset(Default::default());
                                cx.notify();
                            })),
                    );
                }
                let mut list = v_flex().w_full().gap_1().p_2();
                if items.is_empty() {
                    list = list.child(
                        div()
                            .p_2()
                            .text_size(px(12.))
                            .text_color(theme.muted_foreground)
                            .child("暂无该类型资产"),
                    );
                }
                for (index, item) in items.iter().enumerate() {
                    let key = item.key.clone();
                    let active = selected.as_ref() == Some(&item.key);
                    list = list.child(
                        div()
                            .id(ElementId::named_usize("company-asset-item", index))
                            .w_full()
                            .rounded(px(7.))
                            .px_2()
                            .py_1()
                            .cursor_pointer()
                            .when(active, |element| {
                                element
                                    .bg(theme.primary.alpha(0.14))
                                    .text_color(theme.primary)
                            })
                            .when(!active, |element| {
                                element.hover(|style| style.bg(theme.muted))
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .rounded(px(4.))
                                            .px(px(4.))
                                            .text_size(px(10.))
                                            .bg(theme.muted)
                                            .text_color(theme.muted_foreground)
                                            .child(item.badge),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(item.title.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(item.subtitle.clone()),
                            )
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.selected = Some(key.clone());
                                panel.detail_scroll.set_offset(Default::default());
                                cx.notify();
                            })),
                    );
                }
                let sidebar = v_flex()
                    .id("company-asset-sidebar")
                    .relative()
                    .w(px(220.))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(theme.border)
                    .bg(theme.muted.alpha(0.12))
                    .child(filters)
                    .child(
                        div()
                            .id("company-asset-list")
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.list_scroll)
                            .child(list),
                    )
                    .child(floating_scrollbar(&self.list_scroll, cx));
                let detail = self.detail(overview, selected.as_ref(), cx);
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(sidebar)
                    .child(detail)
                    .into_any_element()
            }
        };
        v_flex()
            .id("company-asset-panel")
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                }
            }))
            .rounded(px(16.))
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .line_height(px(20.))
            .child(header)
            .child(body)
            .test_support()
    }
}
