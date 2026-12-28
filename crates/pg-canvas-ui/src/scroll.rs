//! Unified floating scrollbars for Graphite.
//!
//! Scrollbar policy (enforced by [`crate::theme::apply_theme`] for component
//! scrollbars as well): the scrollbar is hidden when idle and only fades in
//! while scrolling or dragging; never use `Always` or hover-only modes.
//!
//! Any custom scroll container must use this pattern so all apps share the same
//! appearance and behavior:
//!
//! ```ignore
//! div()
//!     .relative()
//!     .child(
//!         div()
//!             .id("my-scroll")
//!             .size_full()
//!             .overflow_y_scroll()
//!             .track_scroll(&self.scroll)
//!             .child(content),
//!     )
//!     .child(floating_scrollbar(&self.scroll, cx))
//! ```

use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, Styled,
    component::{
        ActiveTheme,
        scroll::{Scrollbar, ScrollbarAxis, ScrollbarHandle, ScrollbarMode},
    },
    div, px, transparent_black,
};

/// Vertical floating scrollbar that appears only while scrolling/dragging and
/// fades out when idle.
pub fn floating_scrollbar<H: ScrollbarHandle + Clone>(handle: &H, cx: &App) -> AnyElement {
    floating_scrollbar_axis(handle, ScrollbarAxis::Vertical, cx)
}

/// Horizontal floating scrollbar with the same auto-hide behavior.
pub fn floating_scrollbar_horizontal<H: ScrollbarHandle + Clone>(
    handle: &H,
    cx: &App,
) -> AnyElement {
    floating_scrollbar_axis(handle, ScrollbarAxis::Horizontal, cx)
}

/// Both-axis floating scrollbars sharing the same auto-hide style.
pub fn floating_scrollbar_both<H: ScrollbarHandle + Clone>(handle: &H, cx: &App) -> AnyElement {
    floating_scrollbar_axis(handle, ScrollbarAxis::Both, cx)
}

fn floating_scrollbar_axis<H: ScrollbarHandle + Clone>(
    handle: &H,
    axis: ScrollbarAxis,
    cx: &App,
) -> AnyElement {
    let thumb = cx.theme().muted_foreground.alpha(0.28);
    let thumb_hover = cx.theme().muted_foreground.alpha(0.48);
    let thumb_active = cx.theme().primary.alpha(0.62);
    div()
        .absolute()
        .inset_0()
        .child(
            Scrollbar::new(handle)
                .axis(axis)
                .mode(ScrollbarMode::Scrolling)
                .styles(|styles| {
                    styles
                        .track(|track| track.bg(transparent_black()).width(px(10.)))
                        .track_hover(|track| track.bg(transparent_black()).width(px(10.)))
                        .track_active(|track| track.bg(transparent_black()).width(px(10.)))
                        .thumb(|thumb_style| {
                            thumb_style
                                .bg(thumb)
                                .width(px(5.))
                                .inset(px(2.5))
                                .radius(px(99.))
                                .min_length(px(36.))
                        })
                        .thumb_hover(|thumb_style| {
                            thumb_style
                                .bg(thumb_hover)
                                .width(px(6.))
                                .inset(px(2.))
                                .radius(px(99.))
                                .min_length(px(36.))
                        })
                        .thumb_active(|thumb_style| {
                            thumb_style
                                .bg(thumb_active)
                                .width(px(6.))
                                .inset(px(2.))
                                .radius(px(99.))
                                .min_length(px(36.))
                        })
                }),
        )
        .into_any_element()
}
