pub mod context_menu;
pub mod edge_dock;
pub mod edge_tooltip;
pub mod floating_panel;
mod settings_about;
mod settings_account_editor;
pub(crate) mod settings_accounts;
mod settings_appearance;
mod settings_panels;
pub mod settings_view;
pub mod tray_flyout;

use std::f32::consts::TAU;
use std::time::Duration;

use gpui_kit::base::motion::{
    Easing, IterationCount, Keyframe, Keyframes, SignedDuration, Stagger, StaggerOrigin, Timing,
    animate_keyframes, spring,
};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{MotionMode, ProviderKind, ViewMode};
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_provider_logo;

#[allow(clippy::too_many_arguments)]
pub fn render_provider_filter_pill(
    id_prefix: &'static str,
    idx: usize,
    provider: Option<ProviderKind>,
    name: impl Into<SharedString>,
    count: usize,
    active: bool,
    motion_mode: MotionMode,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let label: SharedString = name.into();
    let target_blend = if active { 1.0_f32 } else { 0.0_f32 };
    let blend = if motion_mode == MotionMode::Off {
        target_blend
    } else {
        spring(
            (ElementId::from((id_prefix, idx)), "active"),
            target_blend,
            theme::slider_spring(motion_mode),
            window,
            cx,
        )
        .clamp(0.0, 1.0)
    };
    let fill = if blend > 0.05 {
        theme::accent_blue().opacity(0.06 + blend * 0.16)
    } else {
        theme::subtle_control_bg()
    };
    let border = if blend > 0.05 {
        theme::accent_blue().opacity(0.16 + blend * 0.38)
    } else {
        theme::border_stroke()
    };
    let text_col = if active {
        theme::accent_blue_text()
    } else {
        theme::text_secondary()
    };
    div()
        .id((id_prefix, idx))
        .flex_shrink_0()
        .pl(px(if provider.is_some() { 7.0 } else { 9.0 }))
        .pr(px(6.5))
        .py(px(3.0))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .bg(fill)
        .border_color(border)
        .hover(move |style| style.border_color(theme::border_stroke_hover()))
        .flex()
        .items_center()
        .gap(px(5.0))
        .when_some(provider, |pill, kind| {
            pill.child(render_provider_logo(kind, 12.0, false))
        })
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(text_col)
                .child(label),
        )
        .child(
            div()
                .px(px(5.0))
                .py(px(0.5))
                .rounded_full()
                .bg(theme::filter_count_bg(active))
                .font_features(theme::tabular_nums())
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_col)
                .child(count.to_string()),
        )
}

pub fn render_title_subtitle(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_primary())
                .child(title.into()),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child(subtitle.into()),
        )
}

pub fn render_labeled_input(label: &'static str, input: &Entity<InputState>) -> impl IntoElement {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(Input::new(input).xsmall())
}

pub fn render_masked_labeled_input(
    label: &'static str,
    input: &Entity<InputState>,
) -> impl IntoElement {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(Input::new(input).xsmall().mask_toggle())
}

pub fn render_option_chip(
    id_prefix: &'static str,
    idx: usize,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let background = if active {
        theme::accent_blue_soft()
    } else {
        theme::subtle_control_bg()
    };
    let border = if active {
        theme::accent_blue_border()
    } else {
        theme::border_stroke()
    };
    let text_color = if active {
        theme::accent_blue_text()
    } else {
        theme::text_secondary()
    };
    div()
        .id((id_prefix, idx))
        .px(px(9.0))
        .py(px(3.5))
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .cursor_pointer()
        .border_1()
        .bg(background)
        .border_color(border)
        .hover(move |style| {
            if active {
                style
            } else {
                style.border_color(theme::border_stroke_hover())
            }
        })
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(text_color)
        .on_click(on_click)
        .child(label)
}

/// 卡片微错峰入场采样：返回 `(opacity, offset_y_px)`（160ms 渐显 + 6px 微上浮，20ms 错峰）
pub fn sample_stagger_entrance(
    id_prefix: &'static str,
    generation: u64,
    idx: usize,
    total_count: usize,
    window: &mut Window,
    cx: &mut App,
) -> (f32, f32) {
    let stagger = Stagger::new(
        Duration::from_millis(theme::STAGGER_INTERVAL_MS),
        StaggerOrigin::First,
    );
    let delay = stagger.delay(idx, total_count.max(1));
    let Ok(keyframes) =
        Keyframes::try_new([Keyframe::new(0.0, 0.0_f32), Keyframe::new(1.0, 1.0_f32)])
    else {
        return (1.0, 0.0);
    };
    let timing = Timing::new(Duration::from_millis(theme::ENTRANCE_DURATION_MS))
        .delay(SignedDuration::positive(delay))
        .ease(Easing::EaseOut);
    let key_slot = generation.wrapping_mul(1024).wrapping_add(idx as u64) as usize;
    let progress = animate_keyframes(
        (ElementId::from((id_prefix, key_slot)), "enter"),
        &keyframes,
        timing,
        window,
        cx,
    )
    .value
    .clamp(0.0, 1.0);
    (progress, (1.0 - progress) * 6.0)
}

/// 「剩余 | 已用」弹簧分段滑块（随 MotionMode 动态调整阻尼与响应速度）
pub fn render_view_mode_segment<F: Fn(ViewMode, &mut Window, &mut App) + Clone + 'static>(
    id_namespace: &'static str,
    view_mode: ViewMode,
    motion_mode: MotionMode,
    on_select: F,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<F> {
    const SEGMENT_WIDTH_PX: f32 = 42.0;
    const TRACK_PADDING_PX: f32 = 2.0;

    let target_offset_px = match view_mode {
        ViewMode::Remaining => TRACK_PADDING_PX,
        ViewMode::Used => TRACK_PADDING_PX + SEGMENT_WIDTH_PX,
    };
    let thumb_left_px = if motion_mode == MotionMode::Off {
        target_offset_px
    } else {
        spring(
            (id_namespace, "slider-thumb"),
            target_offset_px,
            theme::slider_spring(motion_mode),
            window,
            cx,
        )
    };

    let on_remaining = on_select.clone();
    let on_used = on_select;

    div()
        .relative()
        .flex()
        .items_center()
        .p(px(TRACK_PADDING_PX))
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .bg(theme::subtle_control_bg())
        .border_1()
        .border_color(theme::border_stroke())
        .child(
            div()
                .absolute()
                .top(px(TRACK_PADDING_PX))
                .bottom(px(TRACK_PADDING_PX))
                .left(px(thumb_left_px))
                .w(px(SEGMENT_WIDTH_PX))
                .rounded(px(4.0))
                .bg(theme::segmented_pill_bg())
                .border_1()
                .border_color(theme::accent_blue_border()),
        )
        .child(
            div()
                .id((id_namespace, 0usize))
                .relative()
                .w(px(SEGMENT_WIDTH_PX))
                .py(px(2.5))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if view_mode == ViewMode::Remaining {
                    theme::accent_blue_text()
                } else {
                    theme::text_secondary()
                })
                .on_click(move |_event, window, cx| on_remaining(ViewMode::Remaining, window, cx))
                .child("剩余"),
        )
        .child(
            div()
                .id((id_namespace, 1usize))
                .relative()
                .w(px(SEGMENT_WIDTH_PX))
                .py(px(2.5))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if view_mode == ViewMode::Used {
                    theme::accent_blue_text()
                } else {
                    theme::text_secondary()
                })
                .on_click(move |_event, window, cx| on_used(ViewMode::Used, window, cx))
                .child("已用"),
        )
}

/// 单卡右上角 `26×26px`（`4px` 圆角）WinUI `SubtleButton` 独立刷新按钮（刷新中图标连续旋转，无动效模式下静态蓝标）
#[allow(clippy::too_many_arguments)]
pub fn render_card_refresh_button<F: Fn(&mut Window, &mut App) + 'static>(
    id_prefix: &'static str,
    idx: usize,
    refreshing: bool,
    in_cooldown: bool,
    motion_mode: MotionMode,
    on_refresh: F,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<F> {
    let angle_rad = if refreshing && motion_mode != MotionMode::Off {
        if let Ok(keyframes) =
            Keyframes::try_new([Keyframe::new(0.0, 0.0_f32), Keyframe::new(1.0, TAU)])
        {
            let timing = Timing::new(Duration::from_millis(theme::SPINNER_CYCLE_MS))
                .iterations(IterationCount::Infinite)
                .ease(Easing::Linear);
            animate_keyframes(
                (ElementId::from((id_prefix, idx)), "spin"),
                &keyframes,
                timing,
                window,
                cx,
            )
            .value
        } else {
            0.0
        }
    } else {
        0.0
    };

    let group_name: SharedString = format!("{id_prefix}-grp-{idx}").into();
    let icon_color = if refreshing {
        theme::accent_blue()
    } else {
        theme::text_primary()
    };
    let icon = Icon::new(IconName::RefreshCw)
        .xsmall()
        .text_color(icon_color)
        .rotate(radians(angle_rad));
    let icon_holder = if refreshing {
        div()
            .flex()
            .items_center()
            .justify_center()
            .child(icon)
            .into_any_element()
    } else if in_cooldown {
        div()
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.32)
            .child(icon)
            .into_any_element()
    } else {
        div()
            .flex()
            .items_center()
            .justify_center()
            .opacity(0.62)
            .group_hover(group_name.clone(), |style| style.opacity(1.0))
            .child(icon)
            .into_any_element()
    };

    let tip_text = if refreshing {
        "正在刷新此订阅..."
    } else if in_cooldown {
        "刚刷新过，5 秒冷却中"
    } else {
        "独立刷新此订阅配额"
    };
    let bg_color = if refreshing {
        theme::accent_blue_soft()
    } else {
        theme::transparent_surface()
    };
    div()
        .id((id_prefix, idx))
        .group(group_name)
        .w(px(26.0))
        .h(px(26.0))
        .flex_shrink_0()
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .bg(bg_color)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(theme::subtle_control_hover()))
        .tooltip(move |window, cx| theme::build_wrapped_tooltip(tip_text, window, cx))
        .on_click(move |_event, window, cx| on_refresh(window, cx))
        .child(icon_holder)
}

/// 顶栏刷新图标按钮（强制刷新期间按 850ms 无限周期平滑旋转，静止态或无动效模式零动画帧）
pub fn render_refresh_button<F: Fn(&mut Window, &mut App) + 'static>(
    id_name: &'static str,
    refreshing: bool,
    motion_mode: MotionMode,
    on_refresh: F,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<F> {
    let angle_rad = if refreshing && motion_mode != MotionMode::Off {
        if let Ok(keyframes) =
            Keyframes::try_new([Keyframe::new(0.0, 0.0_f32), Keyframe::new(1.0, TAU)])
        {
            let timing = Timing::new(Duration::from_millis(theme::SPINNER_CYCLE_MS))
                .iterations(IterationCount::Infinite)
                .ease(Easing::Linear);
            animate_keyframes((id_name, "spin"), &keyframes, timing, window, cx).value
        } else {
            0.0
        }
    } else {
        0.0
    };

    let icon = Icon::new(IconName::RefreshCw)
        .xsmall()
        .text_color(if refreshing {
            theme::accent_blue()
        } else {
            theme::text_secondary()
        })
        .rotate(radians(angle_rad));

    let tip_text = if refreshing {
        "正在同步配额..."
    } else {
        "立即刷新配额"
    };
    let bg_color = if refreshing {
        theme::accent_blue_soft()
    } else {
        theme::transparent_surface()
    };
    div()
        .id(id_name)
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .bg(bg_color)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(theme::subtle_control_hover()))
        .tooltip(move |window, cx| theme::build_wrapped_tooltip(tip_text, window, cx))
        .on_click(move |_event, window, cx| on_refresh(window, cx))
        .child(icon)
}
