//! Shared floating scrollbar used by overlay panels.

use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, Styled,
    component::{
        ActiveTheme,
        scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
    },
    div, px, transparent_black,
};

/// A slim, rounded scrollbar that floats over the scroll content and fades
/// away when idle.
pub fn floating_scrollbar<H: ScrollbarHandle + Clone>(handle: &H, cx: &App) -> AnyElement {
    let thumb = cx.theme().muted_foreground.alpha(0.28);
    let thumb_hover = cx.theme().muted_foreground.alpha(0.48);
    let thumb_active = cx.theme().primary.alpha(0.62);
    div()
        .absolute()
        .inset_0()
        .child(
            Scrollbar::vertical(handle)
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
