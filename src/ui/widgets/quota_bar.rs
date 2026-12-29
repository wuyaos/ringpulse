//! 「上字下条」胶囊进度条与三端配额网格组件（V6 规范化标题去重）：
//! - 多模型池：`Gemini 5h` / `Gemini 7d` / `Claude 5h` / `Claude 7d`；
//! - 单模型池：`5h 窗口` / `7d 周额` / `月度额度 (455/500)`，彻底消除 "7d 周 窗口" 重复文案。

use gpui_kit::base::motion::spring;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{MotionMode, PanelMaterial, QuotaPool, QuotaWindow, ViewMode};
use crate::ui::color_ladder::{
    CountdownTone, resolve_bar_gradient_stops, resolve_countdown_color, resolve_countdown_tone,
    resolve_pct_text_color,
};
use crate::ui::format::{
    format_pct_label, format_reset_compact_tooltip, format_reset_countdown,
    format_reset_exact_tooltip, format_thousands, resolve_display_pct,
};
use crate::ui::theme;

#[derive(Clone)]
pub struct QuotaBarSpec {
    pub title: String,
    pub pool_name: Option<String>,
    pub window: QuotaWindow,
    pub is_long_window: bool,
}

#[derive(Clone, Copy)]
pub struct QuotaBarStyle {
    pub view_mode: ViewMode,
    pub material: PanelMaterial,
    pub motion_mode: MotionMode,
    pub now_secs: i64,
    pub compact: bool,
    pub enable_tooltips: bool,
}

/// 单个「上字下条」胶囊进度条（跟随 `motion_mode` 弹簧过渡，含精确重置时间 Tooltip）
pub fn render_quota_bar(
    id_prefix: &'static str,
    element_idx: usize,
    spec: &QuotaBarSpec,
    bar_style: QuotaBarStyle,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let view_mode = bar_style.view_mode;
    let now_secs = bar_style.now_secs;
    let compact = bar_style.compact;

    let target_pct = if spec.window.is_exhausted() && view_mode == ViewMode::Remaining {
        0.0
    } else {
        resolve_display_pct(&spec.window, view_mode)
    };
    let animated_pct = if bar_style.motion_mode == MotionMode::Off {
        target_pct.clamp(0.0, 100.0)
    } else {
        spring(
            (ElementId::from((id_prefix, element_idx)), "bar-fill"),
            target_pct,
            theme::gauge_spring(bar_style.motion_mode),
            window,
            cx,
        )
        .clamp(0.0, 100.0)
    };

    let (bright_stop, core_stop) = resolve_bar_gradient_stops(&spec.window, spec.is_long_window);
    let fill_gradient = linear_gradient(
        90.0,
        linear_color_stop(core_stop.opacity(0.78), 0.0),
        linear_color_stop(bright_stop, 1.0),
    );

    let pct_text = format_pct_label(&spec.window, view_mode);
    let countdown_text = format_reset_countdown(&spec.window, now_secs);
    let countdown_tone = resolve_countdown_tone(&spec.window, now_secs);
    let countdown_color = resolve_countdown_color(&spec.window, now_secs);
    let is_urgent_countdown = matches!(
        countdown_tone,
        CountdownTone::ImminentReset | CountdownTone::BurnWarning | CountdownTone::BurnCritical
    );
    let pct_color = resolve_pct_text_color(&spec.window);

    let title_size_px = if compact { 10.0 } else { 11.0 };
    let value_size_px = if compact { 10.0 } else { 11.0 };
    let time_size_px = if compact { 9.5 } else { 10.0 };
    let bar_height_px = if compact { 4.5 } else { 5.5 };

    let countdown_min_w = if compact { 44.0 } else { 52.0 };
    let countdown_inner = if is_urgent_countdown {
        div()
            .px(px(5.0))
            .py(px(0.5))
            .rounded_full()
            .bg(countdown_color.opacity(0.16))
            .border_1()
            .border_color(countdown_color.opacity(0.38))
            .font_family(theme::FONT_MONO)
            .font_features(theme::tabular_nums())
            .text_size(px(time_size_px))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(countdown_color)
            .child(countdown_text)
            .into_any_element()
    } else {
        div()
            .font_family(theme::FONT_MONO)
            .font_features(theme::tabular_nums())
            .text_size(px(time_size_px))
            .font_weight(FontWeight::MEDIUM)
            .text_color(countdown_color)
            .child(countdown_text)
            .into_any_element()
    };
    let countdown_node = div()
        .min_w(px(countdown_min_w))
        .flex()
        .items_center()
        .justify_end()
        .child(countdown_inner);

    div()
        .id((id_prefix, element_idx))
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(if compact { 3.0 } else { 4.5 }))
        .tooltip({
            let exact_tooltip = if bar_style.enable_tooltips {
                format_reset_exact_tooltip(
                    &spec.window,
                    view_mode,
                    spec.pool_name.as_deref(),
                    now_secs,
                )
            } else {
                format_reset_compact_tooltip(&spec.window, spec.pool_name.as_deref())
            };
            move |window, cx| theme::build_wrapped_tooltip(exact_tooltip.clone(), window, cx)
        })
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(title_size_px))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_secondary())
                                .child(spec.title.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(if compact { 5.0 } else { 7.0 }))
                        .child(
                            div()
                                .min_w(px(36.0))
                                .text_right()
                                .font_family(theme::FONT_MONO)
                                .font_features(theme::tabular_nums())
                                .text_size(px(value_size_px))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(pct_color)
                                .child(pct_text),
                        )
                        .child(countdown_node),
                ),
        )
        .child(
            div().relative().w_full().h(px(bar_height_px)).child(
                div()
                    .w_full()
                    .h_full()
                    .rounded_full()
                    .bg(theme::bar_track_surface(bar_style.material))
                    .border_1()
                    .border_color(rgba(0xffffff10))
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .h_full()
                            .rounded_full()
                            .bg(fill_gradient)
                            .w(relative(animated_pct / 100.0))
                            .when((2.0..99.5).contains(&animated_pct), |fill| {
                                fill.child(
                                    div()
                                        .absolute()
                                        .right_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(px(2.0))
                                        .rounded_full()
                                        .bg(rgba(0xffffffc4)),
                                )
                            }),
                    ),
            ),
        )
}

fn format_compact_quota_count(value: f64) -> String {
    let clamped = value.max(0.0);
    if clamped >= 1_000_000.0 {
        let millions = clamped / 1_000_000.0;
        if (millions - millions.round()).abs() < 0.05 {
            format!("{:.0}M", millions.round())
        } else {
            format!("{millions:.1}M")
        }
    } else if clamped >= 10_000.0 {
        let thousands = clamped / 1_000.0;
        if (thousands - thousands.round()).abs() < 0.05 {
            format!("{:.0}k", thousands.round())
        } else {
            format!("{thousands:.1}k")
        }
    } else {
        format_thousands(clamped)
    }
}

/// 规范化进度条标题（消除冗余周期后缀，单池带计数时附加紧凑括号摘要）
pub fn format_quota_bar_title(
    pool_name: Option<&str>,
    quota_window: &QuotaWindow,
    view_mode: ViewMode,
) -> String {
    let raw = quota_window.label.trim();
    if let Some(pool) = pool_name {
        let short_pool = if pool.starts_with("Claude") {
            "Claude"
        } else {
            pool.split_whitespace().next().unwrap_or(pool)
        };
        let cycle = if raw.is_empty()
            || raw.contains("周期配额")
            || raw.eq_ignore_ascii_case(pool)
            || raw.eq_ignore_ascii_case(short_pool)
        {
            None
        } else if raw.contains("5h") {
            Some("5h")
        } else if raw.contains("7d") || raw.contains("周") {
            Some("7d")
        } else if raw.contains("月") {
            Some("月度")
        } else {
            Some(raw)
        };
        return match cycle {
            Some(c) => format!("{short_pool} {c}"),
            None if pool.starts_with("Claude") => "Claude / GPT".to_string(),
            None => short_pool.to_string(),
        };
    }

    let base_title = if raw == "5h" {
        "5h 窗口".to_string()
    } else if raw == "7d" || raw == "7d 周" {
        "7d 周额".to_string()
    } else if raw == "月度" {
        "月度额度".to_string()
    } else {
        raw.to_string()
    };

    if let (Some(used), Some(total)) = (quota_window.used_count, quota_window.total_count) {
        let count_val = match view_mode {
            ViewMode::Remaining => (total - used).max(0.0),
            ViewMode::Used => used.max(0.0),
        };
        format!(
            "{base_title} ({}/{})",
            format_compact_quota_count(count_val),
            format_compact_quota_count(total)
        )
    } else {
        base_title
    }
}

/// 收集单个额度池的全部进度条规格（供主面板/悬停卡片/托盘浮层按池左环右条精准对齐）
pub fn collect_single_pool_bar_specs(pool: &QuotaPool, view_mode: ViewMode) -> Vec<QuotaBarSpec> {
    let mut specs = Vec::with_capacity(2);
    if let Some(short_win) = pool.short_window.as_ref() {
        specs.push(QuotaBarSpec {
            title: format_quota_bar_title(pool.pool_name.as_deref(), short_win, view_mode),
            pool_name: pool.pool_name.clone(),
            window: short_win.clone(),
            is_long_window: false,
        });
    }
    if let Some(long_win) = pool.long_window.as_ref() {
        specs.push(QuotaBarSpec {
            title: format_quota_bar_title(pool.pool_name.as_deref(), long_win, view_mode),
            pool_name: pool.pool_name.clone(),
            window: long_win.clone(),
            is_long_window: true,
        });
    }
    specs
}

#[allow(clippy::too_many_arguments)]
pub fn render_pool_quota_bars(
    id_prefix: &'static str,
    base_idx: usize,
    pool: &QuotaPool,
    view_mode: ViewMode,
    material: PanelMaterial,
    motion_mode: MotionMode,
    now_secs: i64,
    compact: bool,
    enable_tooltips: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let specs = collect_single_pool_bar_specs(pool, view_mode);
    if specs.is_empty() {
        return div().into_any_element();
    }
    let bar_style = QuotaBarStyle {
        view_mode,
        material,
        motion_mode,
        now_secs,
        compact,
        enable_tooltips,
    };

    let items: Vec<AnyElement> = specs
        .iter()
        .enumerate()
        .map(|(bar_idx, spec)| {
            render_quota_bar(id_prefix, base_idx + bar_idx, spec, bar_style, window, cx)
                .into_any_element()
        })
        .collect();

    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(if compact { 4.5 } else { 6.0 }))
        .children(items)
        .into_any_element()
}

pub fn render_empty_quota_notice(error: Option<&str>, compact: bool) -> AnyElement {
    let message = error.unwrap_or("等待首次数据采集...").to_string();
    div()
        .flex_1()
        .min_w_0()
        .px(px(8.0))
        .py(px(6.0))
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .bg(theme::subtle_control_bg())
        .text_size(px(if compact { 10.5 } else { 11.0 }))
        .text_color(theme::text_muted())
        .child(message)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::format_quota_bar_title;
    use crate::data::model::{QuotaWindow, ViewMode};

    fn test_window(label: &str, used: Option<f64>, total: Option<f64>) -> QuotaWindow {
        QuotaWindow {
            label: label.to_string(),
            used_pct: 10.0,
            used_count: used,
            total_count: total,
            unit: Some("次".into()),
            reset_at: None,
            reset_elapsed_in_cache: false,
        }
    }

    #[test]
    fn bar_titles_deduplicate_and_attach_counts() {
        assert_eq!(
            format_quota_bar_title(
                Some("Gemini"),
                &test_window("5h", None, None),
                ViewMode::Remaining
            ),
            "Gemini 5h"
        );
        assert_eq!(
            format_quota_bar_title(
                Some("Claude & GPT"),
                &test_window("7d 周", None, None),
                ViewMode::Remaining
            ),
            "Claude 7d"
        );
        assert_eq!(
            format_quota_bar_title(None, &test_window("7d", None, None), ViewMode::Remaining),
            "7d 周额"
        );
        assert_eq!(
            format_quota_bar_title(None, &test_window("7d 周", None, None), ViewMode::Remaining),
            "7d 周额"
        );
        assert_eq!(
            format_quota_bar_title(
                None,
                &test_window("月度", Some(45.0), Some(500.0)),
                ViewMode::Remaining
            ),
            "月度额度 (455/500)"
        );
        assert_eq!(
            format_quota_bar_title(
                None,
                &test_window("5h", Some(12_500_000.0), Some(50_000_000.0)),
                ViewMode::Remaining
            ),
            "5h 窗口 (37.5M/50M)"
        );
    }
}
