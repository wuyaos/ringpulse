//! 02 无内框高通透圆角四边贴边微签栏视图：
//! - 彻底移除 `edge-account-item` 内部矩形底色、警示描边框、悬停方框与槽间实体横线，仅留外层圆角磨砂胶囊一块纯净底板；
//! - 支持左/右竖排与上/下紧凑横排自动变形；
//! - 重构 `DualStacked`（默认无前缀上下双行 `3h 02m` / `3d 04h`）与 `DualInline`（超短单单位 `3h · 3d`），56/68/82px 零截断。

use gpui_kit::base::motion::spring;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{
    AccountQuota, AgyPoolView, CenterPctMode, DockSide, EdgeCountdownMode, EdgeDockSize,
    MotionMode, ProviderKind,
};
use crate::platform::EDGE_RETRACTED_THICKNESS_PX;
use crate::ui::color_ladder::{
    resolve_countdown_color, resolve_ring_color, resolve_slot_ambient_strip_color,
};
use crate::ui::edge_window::EdgeDockWindow;
use crate::ui::format::{
    format_compact_dual_line, format_edge_alias, format_ultra_short_unit, format_window_cycle_tag,
};
use crate::ui::theme;
use crate::ui::widgets::concentric_ring::{
    RingPoolScope, RingRenderOptions, render_concentric_ring,
};

const STACKED_EXTRA_HEIGHT_PX: f32 = 13.0;
const ROOT_BORDER_PX: f32 = 1.0;
const VERTICAL_SLOT_GAP_PX: f32 = 4.0;
const VERTICAL_PAD_Y_PX: f32 = 6.0;
const HORIZONTAL_SLOT_GAP_PX: f32 = 4.0;
const HORIZONTAL_PAD_X_PX: f32 = 8.0;

#[derive(Debug, Clone, Copy)]
struct HorizontalDockMetrics {
    bar_height_px: f32,
    ring_size_px: f32,
    ring_box_px: f32,
    center_font_px: f32,
    badge_size_px: f32,
    text_col_width_px: f32,
    slot_width_px: f32,
}

/// 横向微签栏（顶/底贴边）自适应度量：左圆环 + 右文字（别名与倒计时），高度与槽宽随尺寸及倒计时模式自适应，锁定圆环占位框绝不挤字
fn horizontal_metrics(
    dock_size: EdgeDockSize,
    countdown_mode: EdgeCountdownMode,
) -> HorizontalDockMetrics {
    let stacked_extra_h = if countdown_mode == EdgeCountdownMode::DualStacked {
        8.0
    } else {
        0.0
    };
    match dock_size {
        EdgeDockSize::Compact => HorizontalDockMetrics {
            bar_height_px: 50.0 + stacked_extra_h,
            ring_size_px: 40.0,
            ring_box_px: 44.0,
            center_font_px: 9.5,
            badge_size_px: 13.0,
            text_col_width_px: 62.0,
            slot_width_px: 120.0,
        },
        EdgeDockSize::Standard => HorizontalDockMetrics {
            bar_height_px: 58.0 + stacked_extra_h,
            ring_size_px: 46.0,
            ring_box_px: 50.0,
            center_font_px: 10.5,
            badge_size_px: 15.0,
            text_col_width_px: 68.0,
            slot_width_px: 132.0,
        },
        EdgeDockSize::Large => HorizontalDockMetrics {
            bar_height_px: 66.0 + stacked_extra_h,
            ring_size_px: 52.0,
            ring_box_px: 56.0,
            center_font_px: 11.5,
            badge_size_px: 17.0,
            text_col_width_px: 76.0,
            slot_width_px: 148.0,
        },
    }
}

pub fn filter_edge_dock_accounts(
    quotas: &[AccountQuota],
    collapse_idle: bool,
) -> (Vec<&AccountQuota>, usize) {
    if !collapse_idle || quotas.len() < 2 {
        return (quotas.iter().collect(), 0);
    }
    let mut visible: Vec<&AccountQuota> = quotas
        .iter()
        .filter(|quota| !quota.is_collapsible_idle())
        .collect();
    if visible.is_empty()
        && let Some(first) = quotas.first()
    {
        visible.push(first);
    }
    let collapsed_count = quotas.len().saturating_sub(visible.len());
    (visible, collapsed_count)
}

pub fn slot_height_for_quota(
    quota: &AccountQuota,
    dock_size: EdgeDockSize,
    countdown_mode: EdgeCountdownMode,
    agy_pool_view: AgyPoolView,
) -> f32 {
    let base = dock_size.metrics().slot_height_px;
    let (short_w, long_w) = quota.resolve_concentric_windows_for_edge(agy_pool_view);
    if countdown_mode == EdgeCountdownMode::DualStacked && short_w.is_some() && long_w.is_some() {
        base + STACKED_EXTRA_HEIGHT_PX
    } else {
        base
    }
}

/// 精确计算四边贴边微签栏总逻辑宽高（横向「左环右字」低矮长条自适应，纵向「上环下字」竖排胶囊）
pub fn compute_edge_dock_logical_size_px(
    visible_count: usize,
    dual_slot_count: usize,
    has_idle_pill: bool,
    side: DockSide,
    dock_size: EdgeDockSize,
    countdown_mode: EdgeCountdownMode,
) -> (f32, f32) {
    if side.is_horizontal() {
        let h_metrics = horizontal_metrics(dock_size, countdown_mode);
        let slots = visible_count.clamp(1, 10) as f32;
        let gaps = (slots - 1.0).max(0.0) * HORIZONTAL_SLOT_GAP_PX;
        let idle_extra = if has_idle_pill { 56.0 } else { 0.0 };
        let width_px = ROOT_BORDER_PX * 2.0
            + HORIZONTAL_PAD_X_PX * 2.0
            + slots * h_metrics.slot_width_px
            + gaps
            + idle_extra;
        (width_px, h_metrics.bar_height_px)
    } else {
        let metrics = dock_size.metrics();
        let slots = visible_count.clamp(1, 7) as f32;
        let gaps = (slots - 1.0).max(0.0) * VERTICAL_SLOT_GAP_PX;
        let stacked_extra = if countdown_mode == EdgeCountdownMode::DualStacked {
            (dual_slot_count.min(7) as f32) * STACKED_EXTRA_HEIGHT_PX
        } else {
            0.0
        };
        let idle_extra = if has_idle_pill { 26.0 } else { 0.0 };
        let height_px = ROOT_BORDER_PX * 2.0
            + VERTICAL_PAD_Y_PX * 2.0
            + slots * metrics.slot_height_px
            + stacked_extra
            + gaps
            + idle_extra;
        (metrics.width_px, height_px)
    }
}

/// 计算第 target_idx 槽位在微签栏内的 `(center_x, center_y)` 逻辑中心坐标（供四边单卡悬浮窗精确对齐）
pub fn compute_slot_center_point_logical_px(
    visible_quotas: &[&AccountQuota],
    target_idx: usize,
    side: DockSide,
    dock_size: EdgeDockSize,
    countdown_mode: EdgeCountdownMode,
    agy_pool_view: AgyPoolView,
) -> (f32, f32) {
    if side.is_horizontal() {
        let h_metrics = horizontal_metrics(dock_size, countdown_mode);
        let x = ROOT_BORDER_PX
            + HORIZONTAL_PAD_X_PX
            + (target_idx as f32) * (h_metrics.slot_width_px + HORIZONTAL_SLOT_GAP_PX)
            + h_metrics.slot_width_px * 0.5;
        (x, h_metrics.bar_height_px * 0.5)
    } else {
        let metrics = dock_size.metrics();
        let mut y = ROOT_BORDER_PX + VERTICAL_PAD_Y_PX;
        for (idx, quota) in visible_quotas.iter().enumerate() {
            if idx > 0 {
                y += VERTICAL_SLOT_GAP_PX;
            }
            let h = slot_height_for_quota(quota, dock_size, countdown_mode, agy_pool_view);
            if idx == target_idx {
                return (metrics.width_px * 0.5, y + h * 0.5);
            }
            y += h;
        }
        (metrics.width_px * 0.5, y)
    }
}

/// 根据微签栏客户区内的逻辑坐标 `(lx, ly)` 精确命中第 `idx` 个订阅圆环槽位（供 Win32 实时光标兜底悬停弹窗，彻底解决唤醒后不晃鼠标无弹窗问题）
pub fn hit_test_slot_at_logical_point(
    visible_quotas: &[&AccountQuota],
    lx: f32,
    ly: f32,
    side: DockSide,
    dock_size: EdgeDockSize,
    countdown_mode: EdgeCountdownMode,
    agy_pool_view: AgyPoolView,
) -> Option<usize> {
    if visible_quotas.is_empty() || lx < 0.0 || ly < 0.0 {
        return None;
    }
    if side.is_horizontal() {
        let h_metrics = horizontal_metrics(dock_size, countdown_mode);
        if ly > h_metrics.bar_height_px {
            return None;
        }
        let half_gap = HORIZONTAL_SLOT_GAP_PX * 0.5;
        let mut x = ROOT_BORDER_PX + HORIZONTAL_PAD_X_PX;
        for idx in 0..visible_quotas.len() {
            if idx > 0 {
                x += HORIZONTAL_SLOT_GAP_PX;
            }
            let left = if idx > 0 { x - half_gap } else { x };
            let right = if idx + 1 < visible_quotas.len() {
                x + h_metrics.slot_width_px + half_gap
            } else {
                x + h_metrics.slot_width_px
            };
            if lx >= left && lx <= right {
                return Some(idx);
            }
            x += h_metrics.slot_width_px;
        }
        None
    } else {
        let metrics = dock_size.metrics();
        if lx > metrics.width_px {
            return None;
        }
        let half_gap = VERTICAL_SLOT_GAP_PX * 0.5;
        let mut y = ROOT_BORDER_PX + VERTICAL_PAD_Y_PX;
        for (idx, quota) in visible_quotas.iter().enumerate() {
            if idx > 0 {
                y += VERTICAL_SLOT_GAP_PX;
            }
            let h = slot_height_for_quota(quota, dock_size, countdown_mode, agy_pool_view);
            let top = if idx > 0 { y - half_gap } else { y };
            let bottom = if idx + 1 < visible_quotas.len() {
                y + h + half_gap
            } else {
                y + h
            };
            if ly >= top && ly <= bottom {
                return Some(idx);
            }
            y += h;
        }
        None
    }
}

pub fn render_edge_dock(
    edge_win: &EdgeDockWindow,
    window: &mut Window,
    cx: &mut Context<EdgeDockWindow>,
) -> impl IntoElement {
    let (
        is_retracted,
        quotas,
        refreshing_ids,
        view_mode,
        material,
        opacity_pct,
        motion_mode,
        dock_side,
        dock_size,
        countdown_mode,
        agy_pool_view,
        center_pct_mode,
        collapse_idle,
        now_secs,
        is_tooltip_pinned,
    ) = {
        let s = edge_win.store.read(cx);
        let app = &s.config.appearance;
        (
            s.is_edge_retracted,
            s.quotas.clone(),
            s.refreshing_account_ids.clone(),
            app.view_mode,
            app.material,
            app.backdrop_opacity_pct,
            app.motion_mode,
            edge_win.effective_dock_side(app.dock_side),
            app.dock_size,
            app.edge_countdown_mode,
            app.agy_pool_view,
            app.center_pct_mode,
            app.collapse_idle_in_dock,
            s.clock_now_secs,
            s.edge_tooltip.pinned && s.edge_tooltip.visible && s.edge_tooltip.account_id.is_some(),
        )
    };

    let is_horizontal = dock_side.is_horizontal();
    let (visible_quotas, collapsed_idle_count) = filter_edge_dock_accounts(&quotas, collapse_idle);

    if is_retracted {
        // 5px 精致微光胶囊短条（深底细描边外框 + 1px 内缩圆润柔和微光色段，四边统一纤细克制）
        let align_far_edge = matches!(dock_side, DockSide::Right | DockSide::Bottom);
        let segments: Vec<AnyElement> = if visible_quotas.is_empty() {
            vec![
                div()
                    .flex_1()
                    .when(is_horizontal, |seg| seg.h_full())
                    .when(!is_horizontal, |seg| seg.w_full())
                    .rounded_full()
                    .bg(theme::ambient_strip_idle())
                    .into_any_element(),
            ]
        } else {
            visible_quotas
                .iter()
                .map(|quota| {
                    let color = resolve_slot_ambient_strip_color(quota, agy_pool_view, now_secs);
                    let alert_rim: Option<Hsla> = if color == theme::ambient_strip_critical() {
                        Some(rgba(0xffffff66).into())
                    } else if color == theme::ambient_strip_warning() {
                        Some(rgba(0xffffff42).into())
                    } else {
                        None
                    };
                    div()
                        .flex_1()
                        .when(is_horizontal, |seg| seg.h_full())
                        .when(!is_horizontal, |seg| seg.w_full())
                        .rounded_full()
                        .bg(color)
                        .when_some(alert_rim, |seg, rim| seg.border_1().border_color(rim))
                        .into_any_element()
                })
                .collect()
        };
        let strip_bar = div()
            .when(is_horizontal, |bar| {
                bar.w_full()
                    .h(px(EDGE_RETRACTED_THICKNESS_PX))
                    .flex()
                    .flex_row()
            })
            .when(!is_horizontal, |bar| {
                bar.w(px(EDGE_RETRACTED_THICKNESS_PX))
                    .h_full()
                    .flex()
                    .flex_col()
            })
            .p(px(1.0))
            .rounded_full()
            .overflow_hidden()
            .bg(theme::ambient_strip_track_bg())
            .border_1()
            .border_color(theme::ambient_strip_track_border())
            .gap(px(2.5))
            .children(segments);

        return div()
            .id("edge-dock-retracted-strip")
            .size_full()
            .overflow_hidden()
            .bg(theme::transparent_surface())
            .flex()
            .when(is_horizontal, |wrap| {
                wrap.flex_col()
                    .when(align_far_edge, |el| el.justify_end())
                    .when(!align_far_edge, |el| el.justify_start())
            })
            .when(!is_horizontal, |wrap| {
                wrap.flex_row()
                    .when(align_far_edge, |el| el.justify_end())
                    .when(!align_far_edge, |el| el.justify_start())
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.wake_retracted(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.on_right_click(cx)),
            )
            .child(strip_bar);
    }

    let metrics = dock_size.metrics();
    let h_metrics = horizontal_metrics(dock_size, countdown_mode);
    let hovered_idx = edge_win.hovered_slot_idx();
    let is_dragging = edge_win.is_dragging();

    let mut items: Vec<AnyElement> = Vec::with_capacity(visible_quotas.len() + 1);
    for (idx, quota) in visible_quotas.iter().enumerate() {
        let same_provider_count = quotas
            .iter()
            .filter(|item| item.provider == quota.provider)
            .count();
        let base_alias = format_edge_alias(quota, same_provider_count);
        let alias_for_ctx = base_alias.clone();
        let alias_text = if quota.provider == ProviderKind::Antigravity && !quota.pools.is_empty() {
            let suffix = quota.resolved_edge_pool_suffix(agy_pool_view);
            if suffix.is_empty() {
                base_alias
            } else {
                let max_base_chars = if dock_size == EdgeDockSize::Compact {
                    4
                } else {
                    5
                };
                let trimmed: String = base_alias.chars().take(max_base_chars).collect();
                format!("{trimmed}{suffix}")
            }
        } else {
            base_alias
        };
        let is_hovered = hovered_idx == Some(idx);
        let is_pressed = edge_win.is_slot_pressed(&quota.account_id);
        let (hover_delta, press_delta, hover_lift, press_lift) = match motion_mode {
            MotionMode::Spring => (3.0_f32, -2.2_f32, -1.2_f32, 0.8_f32),
            MotionMode::Fluent => (1.2_f32, -1.2_f32, -0.4_f32, 0.4_f32),
            MotionMode::Crisp => (1.0_f32, -1.0_f32, 0.0_f32, 0.0_f32),
            MotionMode::Off => (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32),
        };
        let target_delta_px = if is_pressed {
            press_delta
        } else if is_hovered {
            hover_delta
        } else {
            0.0_f32
        };
        let (ring_delta_px, lift_y_px) = if motion_mode == MotionMode::Off {
            (0.0_f32, 0.0_f32)
        } else {
            let ring_delta = spring(
                (ElementId::from(("edge-ring-tactile", idx)), "scale"),
                target_delta_px,
                theme::tactile_spring(motion_mode),
                window,
                cx,
            );
            let lift_y = spring(
                (ElementId::from(("edge-ring-tactile", idx)), "lift"),
                if is_pressed {
                    press_lift
                } else if is_hovered {
                    hover_lift
                } else {
                    0.0_f32
                },
                theme::tactile_spring(motion_mode),
                window,
                cx,
            );
            (ring_delta, lift_y)
        };
        let alias_color = if is_hovered {
            theme::accent_blue_text()
        } else {
            theme::text_primary()
        };
        let account_id_for_press = quota.account_id.clone();
        let account_id_for_middle = quota.account_id.clone();
        let account_id_for_hover = quota.account_id.clone();
        let account_id_for_ctx = quota.account_id.clone();
        let is_refreshing = refreshing_ids.contains(&quota.account_id);

        // 横向（顶/底）：左圆环 + 右文字（低矮纤细）；纵向（左/右）：上圆环 + 下居中文字；均锁定圆环占位框防悬停挤字
        let (ring_box, ring_diameter, center_font, badge_size, text_max_w) = if is_horizontal {
            (
                h_metrics.ring_box_px,
                (h_metrics.ring_size_px + ring_delta_px).max(26.0),
                h_metrics.center_font_px,
                h_metrics.badge_size_px,
                h_metrics.text_col_width_px,
            )
        } else {
            (
                metrics.ring_size_px + 5.0,
                (metrics.ring_size_px + ring_delta_px).max(28.0),
                metrics.center_font_px,
                metrics.badge_size_px,
                (metrics.width_px - 6.0).max(48.0),
            )
        };
        let ring = div()
            .w(px(ring_box))
            .h(px(ring_box))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .relative()
                    .top(px(lift_y_px))
                    .child(render_concentric_ring(
                        "edge-ring",
                        idx,
                        quota,
                        view_mode,
                        RingRenderOptions {
                            diameter_px: ring_diameter,
                            show_center_pct: true,
                            center_pct_mode,
                            pool_scope: RingPoolScope::AgyPool(agy_pool_view),
                            material,
                            motion_mode,
                            center_font_override_px: Some(center_font),
                            corner_badge_provider: Some(quota.provider),
                            corner_badge_size_px: badge_size,
                            show_error_dot: true,
                        },
                        window,
                        cx,
                    ))
                    // 刷新中实时亮冰蓝指示点（左上角，与右上异常点、右下品牌角标互不遮挡）
                    .when(is_refreshing && motion_mode != MotionMode::Off, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .left(px(-3.0))
                                .top(px(-3.0))
                                .w(px(9.5))
                                .h(px(9.5))
                                .rounded_full()
                                .bg(theme::accent_blue().opacity(0.28)),
                        )
                    })
                    .when(is_refreshing, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .left(px(-1.0))
                                .top(px(-1.0))
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded_full()
                                .bg(theme::accent_blue())
                                .border_1()
                                .border_color(theme::logo_corner_backdrop()),
                        )
                    }),
            );
        let alias_node = div()
            .when(is_horizontal, |el| el.max_w_full())
            .when(!is_horizontal, |el| el.max_w(px(text_max_w)))
            .overflow_hidden()
            .whitespace_nowrap()
            .line_height(px(metrics.alias_font_px + 1.5))
            .text_size(px(metrics.alias_font_px))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(alias_color)
            .child(alias_text);
        let countdown_node = render_edge_countdown_block(
            quota,
            countdown_mode,
            center_pct_mode,
            agy_pool_view,
            metrics.countdown_font_px,
            text_max_w,
            !is_horizontal,
            now_secs,
        );
        let mut slot = div()
            .id(("edge-account-item", idx))
            .rounded(px(6.0))
            .border_1()
            .when(is_hovered, |el| {
                el.bg(rgba(0xffffff14)).border_color(rgba(0xffffff18))
            })
            .when(!is_hovered, |el| {
                el.border_color(theme::transparent_surface())
            })
            .when(is_dragging, |el| el.cursor_grabbing())
            .when(!is_dragging, |el| el.cursor_pointer())
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.on_slot_mouse_down(Some(account_id_for_press.clone()), window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.on_slot_middle_click(account_id_for_middle.clone(), cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, _cx| {
                    this.on_slot_right_click(account_id_for_ctx.clone(), alias_for_ctx.clone());
                }),
            )
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                this.on_slot_hover(idx, account_id_for_hover.clone(), *hovered, window, cx);
            }))
            .child(ring);
        if is_horizontal {
            slot = slot
                .w(px(h_metrics.slot_width_px))
                .h_full()
                .flex_shrink_0()
                .px(px(4.0))
                .flex_row()
                .gap(px(5.0))
                .child(
                    div()
                        .w(px(h_metrics.text_col_width_px))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_start()
                        .justify_center()
                        .gap(px(1.0))
                        .child(alias_node)
                        .child(countdown_node),
                );
        } else {
            let slot_h = slot_height_for_quota(quota, dock_size, countdown_mode, agy_pool_view);
            slot = slot
                .w_full()
                .h(px(slot_h))
                .px(px(2.0))
                .flex_col()
                .gap(px(1.5))
                .child(alias_node)
                .child(countdown_node);
        }
        items.push(slot.into_any_element());
    }

    if collapsed_idle_count > 0 {
        items.push(
            div()
                .id("edge-collapsed-idle-pill")
                .flex_shrink_0()
                .px(px(6.0))
                .py(px(2.0))
                .rounded_full()
                .bg(theme::subtle_control_bg())
                .border_1()
                .border_color(theme::border_stroke())
                .hover(|style| style.bg(theme::subtle_control_hover()))
                .cursor_pointer()
                .text_size(px(9.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_secondary())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.on_collapsed_pill_click(cx);
                    }),
                )
                .child(format!("+{collapsed_idle_count} 满额"))
                .into_any_element(),
        );
    }

    let needs_scroll = edge_win.is_items_scrollable(visible_quotas.len(), dock_side, cx);
    let allow_scroll = needs_scroll && !is_tooltip_pinned;
    let scroll_container = div()
        .id("edge-items-scroll")
        .track_scroll(edge_win.items_scroll())
        .flex_1()
        .flex()
        .items_center()
        .when(is_horizontal, |el| {
            el.h_full()
                .flex_row()
                .px(px(HORIZONTAL_PAD_X_PX))
                .gap(px(HORIZONTAL_SLOT_GAP_PX))
                .when(allow_scroll, |el| el.overflow_x_scroll())
        })
        .when(!is_horizontal, |el| {
            el.w_full()
                .flex_col()
                .px(px(2.0))
                .gap(px(VERTICAL_SLOT_GAP_PX))
                .when(allow_scroll, |el| el.overflow_y_scroll())
        })
        .when(!allow_scroll, |el| el.overflow_hidden())
        .when(items.is_empty(), |list| {
            list.child(
                div()
                    .when(is_horizontal, |el| el.px(px(12.0)))
                    .when(!is_horizontal, |el| el.py(px(12.0)))
                    .text_size(px(10.0))
                    .text_color(theme::text_muted())
                    .child("--"),
            )
        })
        .children(items);

    div()
        .id("edge-dock-root")
        .relative()
        .size_full()
        .rounded(px(theme::WINDOW_CORNER_RADIUS_PX))
        .overflow_hidden()
        .bg(theme::edge_dock_surface(material, opacity_pct))
        .border_1()
        .border_color(if is_dragging {
            theme::accent_blue_border()
        } else {
            theme::edge_dock_border(material, opacity_pct)
        })
        .when(is_dragging, |el| el.cursor_grabbing())
        .when(!is_dragging, |el| el.cursor_grab())
        .flex()
        .when(is_horizontal, |root| root.flex_row().items_center())
        .when(!is_horizontal, |root| {
            root.flex_col().items_center().py(px(VERTICAL_PAD_Y_PX))
        })
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            this.on_root_hover(*hovered, cx);
        }))
        .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
            this.on_dock_scroll_wheel(event, cx);
        }))
        // 整条微签栏任意位置（含槽间缝隙与边缘留白）按下左键均可顺畅拖动
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| this.on_slot_mouse_down(None, window, cx)),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, cx| this.on_drag_release(cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, _, _, cx| this.on_right_click(cx)),
        )
        .child(scroll_container)
}

/// 单行「同环色微标签 + 等宽倒计时」渲染（如 `[5h] 4h 57m` / `[7d] 23h 48m`），标签颜色严格映射外/内环且等宽纵对齐
fn render_tagged_countdown_line(
    win: &crate::data::model::QuotaWindow,
    is_secondary: bool,
    value_font: f32,
    max_w: f32,
    centered: bool,
    now_secs: i64,
) -> Div {
    let ring_color = resolve_ring_color(win, is_secondary);
    let tag_text = format_window_cycle_tag(win);
    let tag_font = (value_font - 1.2).max(7.2);
    let tag_w = (tag_font * 2.15).ceil().max(15.5);
    let line_h = value_font + 1.5;

    div()
        .max_w(px(max_w))
        .overflow_hidden()
        .whitespace_nowrap()
        .flex()
        .items_center()
        .when(centered, |row| row.justify_center())
        .when(!centered, |row| row.justify_start())
        .gap(px(3.0))
        .when(is_secondary, |row| row.opacity(0.86))
        .child(
            div()
                .w(px(tag_w))
                .flex_shrink_0()
                .py(px(0.5))
                .rounded(px(3.0))
                .bg(ring_color.opacity(if is_secondary { 0.14 } else { 0.20 }))
                .border_1()
                .border_color(ring_color.opacity(if is_secondary { 0.26 } else { 0.36 }))
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::FONT_MONO)
                .line_height(px(tag_font + 1.0))
                .text_size(px(tag_font))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ring_color)
                .child(tag_text),
        )
        .child(
            div()
                .font_family(theme::FONT_MONO)
                .font_features(theme::tabular_nums())
                .line_height(px(line_h))
                .text_size(px(value_font))
                .font_weight(FontWeight::MEDIUM)
                .text_color(resolve_countdown_color(win, now_secs))
                .child(format_compact_dual_line(win, now_secs)),
        )
}

/// 微签栏零截断倒计时区块（`agy` 严格按当前选定模型池展示，不混排双池）
#[allow(clippy::too_many_arguments)]
fn render_edge_countdown_block(
    quota: &AccountQuota,
    mode: EdgeCountdownMode,
    center_pct_mode: CenterPctMode,
    agy_pool_view: AgyPoolView,
    font_px: f32,
    max_w: f32,
    centered: bool,
    now_secs: i64,
) -> AnyElement {
    let (short_opt, long_opt) = quota.resolve_concentric_windows_for_edge(agy_pool_view);

    match mode {
        EdgeCountdownMode::DualStacked => {
            if let (Some(short_w), Some(long_w)) = (short_opt, long_opt) {
                let stacked_font = (font_px - 0.5).max(8.0);
                return div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .when(centered, |col| col.items_center())
                    .when(!centered, |col| col.items_start())
                    .gap(px(1.5))
                    .child(render_tagged_countdown_line(
                        short_w,
                        false,
                        stacked_font,
                        max_w,
                        centered,
                        now_secs,
                    ))
                    .child(render_tagged_countdown_line(
                        long_w,
                        true,
                        stacked_font,
                        max_w,
                        centered,
                        now_secs,
                    ))
                    .into_any_element();
            }
        }
        EdgeCountdownMode::DualInline => {
            if let (Some(short_w), Some(long_w)) = (short_opt, long_opt) {
                let left_tag = format_window_cycle_tag(short_w);
                let right_tag = format_window_cycle_tag(long_w);
                let left_text = format_ultra_short_unit(short_w, now_secs);
                let right_text = format_ultra_short_unit(long_w, now_secs);
                let left_tag_color = resolve_ring_color(short_w, false);
                let right_tag_color = resolve_ring_color(long_w, true);
                let left_color = resolve_countdown_color(short_w, now_secs);
                let right_color = resolve_countdown_color(long_w, now_secs);
                let inline_font = (font_px - 0.6).max(8.0);
                let prefix_font = (inline_font - 0.8).max(7.2);

                let render_inline_pair =
                    |tag: String, tag_color: Hsla, val: String, val_color: Hsla| {
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(prefix_font))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tag_color)
                                    .child(tag),
                            )
                            .child(div().text_color(val_color).child(val))
                    };

                return div()
                    .max_w(px(max_w))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .when(centered, |row| row.justify_center())
                    .when(!centered, |row| row.justify_start())
                    .gap(px(1.5))
                    .font_family(theme::FONT_MONO)
                    .font_features(theme::tabular_nums())
                    .line_height(px(inline_font + 1.5))
                    .text_size(px(inline_font))
                    .font_weight(FontWeight::MEDIUM)
                    .child(render_inline_pair(
                        left_tag,
                        left_tag_color,
                        left_text,
                        left_color,
                    ))
                    .child(div().text_color(theme::text_muted()).child("·"))
                    .child(render_inline_pair(
                        right_tag,
                        right_tag_color,
                        right_text,
                        right_color,
                    ))
                    .into_any_element();
            }
        }
        EdgeCountdownMode::SingleFocus => {}
    }

    let focus_win = quota
        .resolve_display_focus_window_for_edge(center_pct_mode, agy_pool_view, now_secs)
        .map(|(_, win)| win);
    if let Some(win) = focus_win {
        let is_secondary = long_opt.is_some_and(|long_w| long_w == win)
            && short_opt.is_none_or(|short_w| short_w != win);
        return render_tagged_countdown_line(
            win,
            is_secondary,
            (font_px - 0.5).max(8.0),
            max_w,
            centered,
            now_secs,
        )
        .into_any_element();
    }

    div()
        .max_w(px(max_w))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(theme::FONT_MONO)
        .font_features(theme::tabular_nums())
        .line_height(px(font_px + 1.5))
        .text_size(px(font_px))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_muted())
        .child("--")
        .into_any_element()
}

/// 贴边微签栏是否超出单屏免滚动上限（与 `edge_window` 光标命中检测共用）
pub fn is_edge_dock_scrollable(visible_count: usize, side: DockSide) -> bool {
    if side.is_horizontal() {
        visible_count > 10
    } else {
        visible_count > 7
    }
}
