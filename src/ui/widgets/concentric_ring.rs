//! 同心多圆环 GPU 矢量仪表：
//! - 全订阅统一 5 级健康色阶（外环 5h 主色 / 内环 7d 次色）；
//! - 圆环中心百分比支持自选「瓶颈优先 / 5h 短周期 / 7d 长周期」；
//! - 支持三档微签栏尺寸自适应角标（13/15.5/18px 高对比深底官方 SVG）与单账号异常告警点。

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use gpui_kit::base::motion::spring;
use gpui_kit::*;

use crate::data::model::{
    AccountQuota, AgyPoolView, CenterPctMode, MotionMode, PanelMaterial, ProviderKind, QuotaWindow,
    ViewMode,
};
use crate::ui::color_ladder::{resolve_pct_text_color, resolve_ring_color};
use crate::ui::format::{format_compact_pct, resolve_display_pct};
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_provider_logo;

#[derive(Clone, Copy)]
struct RingSpec {
    pct: f32,
    color: Hsla,
    track_color: Hsla,
    radius_px: f32,
    stroke_width_px: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RingPoolScope {
    #[default]
    All,
    AgyPool(AgyPoolView),
    PoolIndex(usize),
}

#[derive(Clone, Copy)]
pub struct RingRenderOptions {
    pub diameter_px: f32,
    pub show_center_pct: bool,
    pub center_pct_mode: CenterPctMode,
    pub pool_scope: RingPoolScope,
    pub material: PanelMaterial,
    pub motion_mode: MotionMode,
    pub center_font_override_px: Option<f32>,
    pub corner_badge_provider: Option<ProviderKind>,
    pub corner_badge_size_px: f32,
    pub show_error_dot: bool,
}

fn resolve_ring_pct(quota_window: &QuotaWindow, view_mode: ViewMode) -> f32 {
    if quota_window.is_exhausted() && view_mode == ViewMode::Remaining {
        0.0
    } else {
        resolve_display_pct(quota_window, view_mode)
    }
}

fn paint_ring_arc(center_x: f32, center_y: f32, spec: RingSpec, window: &mut Window) {
    let radius = spec.radius_px.max(2.0);
    let opts = StrokeOptions {
        line_width: spec.stroke_width_px,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };

    let mut track = PathBuilder::default().with_style(PathStyle::Stroke(opts));
    track.move_to(point(px(center_x), px(center_y - radius)));
    track.arc_to(
        point(px(radius), px(radius)),
        px(0.),
        false,
        true,
        point(px(center_x), px(center_y + radius)),
    );
    track.arc_to(
        point(px(radius), px(radius)),
        px(0.),
        false,
        true,
        point(px(center_x), px(center_y - radius)),
    );
    if let Ok(path) = track.build() {
        window.paint_path(path, spec.track_color);
    }

    let clamped_pct = spec.pct.clamp(0.0, 100.0);
    if clamped_pct <= 0.2 {
        return;
    }

    let mut foreground = PathBuilder::default().with_style(PathStyle::Stroke(opts));
    if clamped_pct >= 99.0 {
        foreground.move_to(point(px(center_x), px(center_y - radius)));
        foreground.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            false,
            true,
            point(px(center_x), px(center_y + radius)),
        );
        foreground.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            false,
            true,
            point(px(center_x), px(center_y - radius)),
        );
    } else {
        let cap_rad = ((spec.stroke_width_px * 0.56) / radius).min(0.32);
        let max_open_sweep = (TAU - cap_rad * 2.25).max(PI);
        let sweep_rad = ((clamped_pct / 100.0) * TAU).min(max_open_sweep);
        let end_rad = -FRAC_PI_2 + sweep_rad;
        let end_x = center_x + radius * end_rad.cos();
        let end_y = center_y + radius * end_rad.sin();
        foreground.move_to(point(px(center_x), px(center_y - radius)));
        foreground.arc_to(
            point(px(radius), px(radius)),
            px(0.),
            sweep_rad > PI,
            true,
            point(px(end_x), px(end_y)),
        );
    }
    if let Ok(path) = foreground.build() {
        window.paint_path(path, spec.color);
    }
}

/// 渲染三端统一的同心多圆环仪表（58px 主卡片 / 36-44-54px 贴边微签 / 36px 托盘浮层）
pub fn render_concentric_ring(
    id_prefix: &'static str,
    _idx: usize,
    quota: &AccountQuota,
    view_mode: ViewMode,
    options: RingRenderOptions,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (outer_window, inner_window) = match options.pool_scope {
        RingPoolScope::All => quota.resolve_concentric_windows(),
        RingPoolScope::AgyPool(agy_pool) => quota.resolve_concentric_windows_for_edge(agy_pool),
        RingPoolScope::PoolIndex(pool_idx) => quota.resolve_concentric_windows_for_pool(pool_idx),
    };
    let has_dual = inner_window.is_some();

    let (outer_stroke_px, inner_stroke_px, ring_gap_px) = if options.diameter_px >= 52.0 {
        (if has_dual { 4.8 } else { 5.4 }, 4.0, 2.8)
    } else if options.diameter_px >= 40.0 {
        (if has_dual { 3.8 } else { 4.5 }, 3.2, 2.6)
    } else {
        (if has_dual { 3.1 } else { 3.8 }, 2.5, 2.2)
    };

    let outer_radius_px = options.diameter_px * 0.5 - outer_stroke_px * 0.5 - 0.8;
    let inner_radius_px =
        (outer_radius_px - outer_stroke_px * 0.5 - ring_gap_px - inner_stroke_px * 0.5).max(4.0);

    let (target_outer_pct, outer_color) = match outer_window {
        Some(win) => (
            resolve_ring_pct(win, view_mode),
            resolve_ring_color(win, false),
        ),
        None => (0.0, theme::text_muted()),
    };

    let scope_salt = match options.pool_scope {
        RingPoolScope::All => 0usize,
        RingPoolScope::AgyPool(v) => 100usize + (v as usize),
        RingPoolScope::PoolIndex(p) => 200usize + p,
    };
    let anim_key = theme::stable_id_hash(&quota.account_id)
        .wrapping_mul(31)
        .wrapping_add(scope_salt);
    let policy = theme::gauge_spring(options.motion_mode);
    let track_color = theme::ring_track_surface(options.material);
    let animated_outer_pct = if options.motion_mode == MotionMode::Off {
        target_outer_pct.clamp(0.0, 100.0)
    } else {
        spring(
            (ElementId::from((id_prefix, anim_key)), "outer-ring"),
            target_outer_pct,
            policy,
            window,
            cx,
        )
        .clamp(0.0, 100.0)
    };
    let outer_spec = RingSpec {
        pct: animated_outer_pct,
        color: outer_color,
        track_color,
        radius_px: outer_radius_px,
        stroke_width_px: outer_stroke_px,
    };

    let inner_spec = inner_window.map(|win| {
        let target_inner_pct = resolve_ring_pct(win, view_mode);
        let inner_color = resolve_ring_color(win, true);
        let animated_inner_pct = if options.motion_mode == MotionMode::Off {
            target_inner_pct.clamp(0.0, 100.0)
        } else {
            spring(
                (ElementId::from((id_prefix, anim_key)), "inner-ring"),
                target_inner_pct,
                policy,
                window,
                cx,
            )
            .clamp(0.0, 100.0)
        };
        RingSpec {
            pct: animated_inner_pct,
            color: inner_color,
            track_color,
            radius_px: inner_radius_px,
            stroke_width_px: inner_stroke_px,
        }
    });

    let ring_canvas = canvas(
        move |bounds, _window, _cx| bounds,
        move |_bounds, bounds, window, _cx| {
            let center_x = bounds.origin.x.as_f32() + bounds.size.width.as_f32() * 0.5;
            let center_y = bounds.origin.y.as_f32() + bounds.size.height.as_f32() * 0.5;
            paint_ring_arc(center_x, center_y, outer_spec, window);
            if let Some(inner_layer) = inner_spec {
                paint_ring_arc(center_x, center_y, inner_layer, window);
            }
        },
    )
    .w(px(options.diameter_px))
    .h(px(options.diameter_px));

    let center_target = match options.pool_scope {
        RingPoolScope::All => quota.resolve_center_window(options.center_pct_mode),
        RingPoolScope::AgyPool(agy_pool) => {
            quota.resolve_center_window_for_edge(options.center_pct_mode, agy_pool)
        }
        RingPoolScope::PoolIndex(pool_idx) => {
            quota.resolve_center_window_for_pool(pool_idx, options.center_pct_mode)
        }
    };
    let (center_text, center_color) = match center_target {
        Some((_, target_win)) => (
            format_compact_pct(target_win, view_mode),
            resolve_pct_text_color(target_win),
        ),
        None => ("--".to_string(), theme::text_muted()),
    };

    let is_four_chars = center_text.len() >= 4;
    let base_font = options
        .center_font_override_px
        .unwrap_or(if options.diameter_px >= 54.0 {
            14.5
        } else if options.diameter_px >= 40.0 {
            11.5
        } else {
            9.5
        });
    let center_font_px = if is_four_chars {
        (base_font - 1.5).max(8.5)
    } else {
        base_font
    };

    let mut container = div()
        .relative()
        .w(px(options.diameter_px))
        .h(px(options.diameter_px))
        .flex_shrink_0()
        .child(ring_canvas);

    if options.show_center_pct {
        container = container.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme::FONT_SANS)
                .text_size(px(center_font_px))
                .font_weight(FontWeight::BOLD)
                .text_color(center_color)
                .child(center_text),
        );
    }

    if let Some(provider) = options.corner_badge_provider {
        let badge_px = options.corner_badge_size_px.max(13.0);
        let svg_px = (badge_px * 0.72).max(9.0);
        container = container.child(
            div()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .w(px(badge_px))
                .h(px(badge_px))
                .rounded_full()
                .bg(theme::logo_corner_backdrop())
                .border_1()
                .border_color(theme::logo_corner_border())
                .flex()
                .items_center()
                .justify_center()
                .child(render_provider_logo(provider, svg_px, false)),
        );
    }

    if options.show_error_dot && quota.error.is_some() {
        container = container.child(
            div()
                .absolute()
                .right(px(-1.0))
                .top(px(-1.0))
                .w(px(6.5))
                .h(px(6.5))
                .rounded_full()
                .bg(theme::status_warning())
                .border_1()
                .border_color(theme::logo_corner_backdrop()),
        );
    }

    container
}
