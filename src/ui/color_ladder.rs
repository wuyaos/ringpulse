//! 全订阅统一 5 级剩余健康色阶 + 按周期剩余时间百分比 tau 计算的倒计时颜色阶梯。

use gpui_kit::*;

use crate::data::model::{AccountQuota, AgyPoolView, ProviderKind, QuotaWindow};
use crate::ui::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaHealthTier {
    Abundant, // 75.0% ~ 100.0%
    Good,     // 50.0% ~ 74.9%
    Notice,   // 25.0% ~ 49.9%
    Warning,  // 10.0% ~ 24.9%
    Critical, //  0.0% ~  9.9%
}

impl QuotaHealthTier {
    /// 返回 5 档健康色阶的双色渐变停点 `(bright_stop, core_stop)`，用于双环渐变弧与进度条渐变填充
    pub fn gradient_stops(self) -> (Hsla, Hsla) {
        match self {
            QuotaHealthTier::Abundant => (rgb(0x6ee7b7).into(), rgb(0x10b981).into()),
            QuotaHealthTier::Good => (rgb(0x7dd3fc).into(), rgb(0x0284c7).into()),
            QuotaHealthTier::Notice => (rgb(0xfef08a).into(), rgb(0xeab308).into()),
            QuotaHealthTier::Warning => (rgb(0xfdba74).into(), rgb(0xea580c).into()),
            QuotaHealthTier::Critical => (rgb(0xfda4af).into(), rgb(0xe11d48).into()),
        }
    }

    /// 内环/长周期双色渐变停点 `(bright_stop, core_stop)`，保持与外环清晰的色温与明度区分
    pub fn inner_gradient_stops(self) -> (Hsla, Hsla) {
        match self {
            QuotaHealthTier::Abundant => (rgb(0x2dd4bf).into(), rgb(0x0d9488).into()),
            QuotaHealthTier::Good => (rgb(0x60a5fa).into(), rgb(0x2563eb).into()),
            QuotaHealthTier::Notice => (rgb(0xfbbf24).into(), rgb(0xd97706).into()),
            QuotaHealthTier::Warning => (rgb(0xf97316).into(), rgb(0xc2410c).into()),
            QuotaHealthTier::Critical => (rgb(0xf43f5e).into(), rgb(0xbe123c).into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownTone {
    Idle,             // 待调用（reset_at 为 None）
    ImminentReset,    // 马上回血（rem <= 0 或 tau <= 0.05）
    ApproachingReset, // 临近回血（0.05 < tau <= 0.15）
    BurnWarning,      // 情况 B 透支预警（tau > 0.15 && q_rem < 0.25 && tau - q_rem >= 0.20）
    BurnCritical,     // 情况 B 严重透支（满足情况 B 且 q_rem < 0.10）
    Steady,           // 常规平稳期
}

pub fn classify_health_tier(remaining_pct: f32) -> QuotaHealthTier {
    let rem = remaining_pct.clamp(0.0, 100.0);
    if rem >= 75.0 {
        QuotaHealthTier::Abundant
    } else if rem >= 50.0 {
        QuotaHealthTier::Good
    } else if rem >= 25.0 {
        QuotaHealthTier::Notice
    } else if rem >= 10.0 {
        QuotaHealthTier::Warning
    } else {
        QuotaHealthTier::Critical
    }
}

/// 拉开 5 级健康色阶的内外双环色温与明度反差，返回 `(外环/短条主色, 内环/长条次色)`
pub fn health_tier_colors(tier: QuotaHealthTier) -> (Hsla, Hsla) {
    match tier {
        QuotaHealthTier::Abundant => (rgb(0x34d399).into(), rgb(0x0d9488).into()),
        QuotaHealthTier::Good => (rgb(0x38bdf8).into(), rgb(0x2563eb).into()),
        QuotaHealthTier::Notice => (rgb(0xfacc15).into(), rgb(0xd97706).into()),
        QuotaHealthTier::Warning => (rgb(0xfb923c).into(), rgb(0xea580c).into()),
        QuotaHealthTier::Critical => (rgb(0xfb7185).into(), rgb(0xe11d48).into()),
    }
}

pub fn resolve_ring_color(window: &QuotaWindow, is_inner_ring: bool) -> Hsla {
    let (primary, secondary) = health_tier_colors(classify_health_tier(window.remaining_pct()));
    if is_inner_ring { secondary } else { primary }
}

/// 返回同心圆环弧线的双色渐变停点 `(bright_stop, core_stop)`
pub fn resolve_ring_gradient_stops(window: &QuotaWindow, is_inner_ring: bool) -> (Hsla, Hsla) {
    let tier = classify_health_tier(window.remaining_pct());
    if is_inner_ring {
        tier.inner_gradient_stops()
    } else {
        tier.gradient_stops()
    }
}

/// 返回进度条填充层的双色渐变停点 `(bright_stop, core_stop)`
pub fn resolve_bar_gradient_stops(window: &QuotaWindow, is_long_window: bool) -> (Hsla, Hsla) {
    let tier = classify_health_tier(window.remaining_pct());
    if is_long_window {
        tier.inner_gradient_stops()
    } else {
        tier.gradient_stops()
    }
}

/// 百分比数字字色：>=50% 保持纯净亮白，<50% 同步染对应档位高可读亮色
pub fn resolve_pct_text_color(window: &QuotaWindow) -> Hsla {
    match classify_health_tier(window.remaining_pct()) {
        QuotaHealthTier::Abundant | QuotaHealthTier::Good => theme::text_primary(),
        QuotaHealthTier::Notice => rgb(0xfde047).into(),
        QuotaHealthTier::Warning => rgb(0xfdba74).into(),
        QuotaHealthTier::Critical => rgb(0xfda4af).into(),
    }
}

/// 4px 紧凑分段小长条单槽健康光色（与展开态圆环 5 级健康色阶 1:1 对应）：
/// - 耗尽 / 严重透支 / 剩余 < 10% / 仅报错无数据：玫红告警光 `ambient_strip_critical()`；
/// - Case B 燃烧预警 / 剩余 10%~24%：橙红预警光 `ambient_strip_warning()`；
/// - 其余档位（25%~49% 琥珀黄 / 50%~74% 晴空蓝 / 75%~100% 翡翠绿）：直取对应圆环主色；
/// - 暂无窗口数据：中性磨砂银灰 `ambient_strip_idle()`。
pub fn resolve_slot_ambient_strip_color(
    quota: &AccountQuota,
    agy_pool_view: AgyPoolView,
    now_secs: i64,
) -> Hsla {
    let mut min_remaining: Option<f32> = None;
    let mut has_exhausted = false;
    let mut has_burn_warning = false;
    let mut has_burn_critical = false;

    let mut inspect_window = |win: &QuotaWindow| {
        if win.is_exhausted() {
            has_exhausted = true;
        }
        let rem = win.remaining_pct();
        min_remaining = Some(match min_remaining {
            Some(prev) => prev.min(rem),
            None => rem,
        });
        match resolve_countdown_tone(win, now_secs) {
            CountdownTone::BurnCritical => has_burn_critical = true,
            CountdownTone::BurnWarning => has_burn_warning = true,
            _ => {}
        }
    };

    if quota.provider == ProviderKind::Antigravity
        && let Some(pool) = quota.resolve_pool_for_edge(agy_pool_view)
    {
        for win in [&pool.short_window, &pool.long_window]
            .into_iter()
            .flatten()
        {
            inspect_window(win);
        }
    } else {
        for pool in &quota.pools {
            for win in [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
            {
                inspect_window(win);
            }
        }
    }

    if has_exhausted || has_burn_critical {
        return theme::ambient_strip_critical();
    }
    if has_burn_warning {
        return theme::ambient_strip_warning();
    }
    match min_remaining {
        Some(rem) => match classify_health_tier(rem) {
            QuotaHealthTier::Abundant => theme::ambient_strip_abundant(),
            QuotaHealthTier::Good => theme::ambient_strip_good(),
            QuotaHealthTier::Notice => theme::ambient_strip_notice(),
            QuotaHealthTier::Warning => theme::ambient_strip_warning(),
            QuotaHealthTier::Critical => theme::ambient_strip_critical(),
        },
        None if quota.error.is_some() => theme::ambient_strip_critical(),
        None => theme::ambient_strip_idle(),
    }
}

/// 计算周期剩余时间占比 `tau ∈ [0.0, 1.0]`（当 `reset_at` 与 `cycle_duration_secs()` 有效时返回 `Some(tau)`）
#[cfg(test)]
pub fn window_cycle_remaining_ratio(
    window: &QuotaWindow,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<f32> {
    window_cycle_remaining_ratio_at_secs(window, now.timestamp())
}

/// 以 Unix 秒级时间戳计算周期剩余时间占比 `tau ∈ [0.0, 1.0]`
pub fn window_cycle_remaining_ratio_at_secs(window: &QuotaWindow, now_secs: i64) -> Option<f32> {
    let reset_secs = window.reset_at?;
    let cycle_secs = window.cycle_duration_secs()?;
    if cycle_secs <= 0 {
        return None;
    }
    let rem_secs = reset_secs - now_secs;
    Some((rem_secs as f32 / cycle_secs as f32).clamp(0.0, 1.0))
}

/// 按周期剩余时间占比 tau 与剩余额度占比 q_rem 判定倒计时颜色阶梯
pub fn resolve_countdown_tone(window: &QuotaWindow, now_secs: i64) -> CountdownTone {
    if window.is_unused_idle() {
        return CountdownTone::Idle;
    }
    let Some(reset_secs) = window.reset_at else {
        return CountdownTone::Idle;
    };
    let rem_secs = reset_secs - now_secs;
    if rem_secs <= 0 {
        return CountdownTone::ImminentReset;
    }
    let Some(tau) = window_cycle_remaining_ratio_at_secs(window, now_secs) else {
        return CountdownTone::Steady;
    };
    let q_rem = (window.remaining_pct() / 100.0).clamp(0.0, 1.0);

    if tau <= 0.05 {
        CountdownTone::ImminentReset
    } else if tau <= 0.15 {
        CountdownTone::ApproachingReset
    } else if q_rem < 0.25 && (tau - q_rem) >= 0.20 {
        if q_rem < 0.10 {
            CountdownTone::BurnCritical
        } else {
            CountdownTone::BurnWarning
        }
    } else {
        CountdownTone::Steady
    }
}

pub fn resolve_countdown_color(window: &QuotaWindow, now_secs: i64) -> Hsla {
    match resolve_countdown_tone(window, now_secs) {
        CountdownTone::Idle => theme::text_muted(),
        CountdownTone::ImminentReset => rgba(0x34d399ff).into(),
        CountdownTone::ApproachingReset => rgba(0x60cdffff).into(),
        CountdownTone::BurnWarning => rgba(0xf59e0bff).into(),
        CountdownTone::BurnCritical => rgba(0xfb7185ff).into(),
        CountdownTone::Steady => theme::text_secondary(),
    }
}

/// 生成 Tooltip 消耗节奏对比行
pub fn format_pace_comparison_line(window: &QuotaWindow, now_secs: i64) -> Option<String> {
    if window.is_unused_idle() {
        return None;
    }
    let reset_secs = window.reset_at?;
    let rem_secs = reset_secs - now_secs;
    if rem_secs <= 0 {
        return None;
    }
    let cycle_secs = window.cycle_duration_secs()?;
    if cycle_secs <= 0 {
        return None;
    }
    let tau = (rem_secs as f32 / cycle_secs as f32).clamp(0.0, 1.0);
    let q_rem = (window.remaining_pct() / 100.0).clamp(0.0, 1.0);
    let verdict = if q_rem + 0.15 < tau {
        "消耗偏快"
    } else if q_rem >= tau + 0.15 {
        "余量宽裕"
    } else {
        "节奏均衡"
    };
    Some(format!(
        "进度对比：额度剩余 {:.0}% · 周期时间还剩 {:.0}%（{verdict}）",
        q_rem * 100.0,
        tau * 100.0
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        CountdownTone, QuotaHealthTier, classify_health_tier, format_pace_comparison_line,
        resolve_countdown_tone,
    };
    use crate::data::model::QuotaWindow;

    fn make_win(label: &str, used_pct: f32, reset_at: Option<i64>) -> QuotaWindow {
        QuotaWindow {
            label: label.to_string(),
            used_pct,
            used_count: None,
            total_count: None,
            unit: None,
            reset_at,
            reset_elapsed_in_cache: false,
        }
    }

    #[test]
    fn health_ladder_classifies_all_five_tiers_with_distinct_dual_ring_colors() {
        assert_eq!(classify_health_tier(100.0), QuotaHealthTier::Abundant);
        assert_eq!(classify_health_tier(75.0), QuotaHealthTier::Abundant);
        assert_eq!(classify_health_tier(74.9), QuotaHealthTier::Good);
        assert_eq!(classify_health_tier(50.0), QuotaHealthTier::Good);
        assert_eq!(classify_health_tier(49.9), QuotaHealthTier::Notice);
        assert_eq!(classify_health_tier(25.0), QuotaHealthTier::Notice);
        assert_eq!(classify_health_tier(24.9), QuotaHealthTier::Warning);
        assert_eq!(classify_health_tier(10.0), QuotaHealthTier::Warning);
        assert_eq!(classify_health_tier(9.9), QuotaHealthTier::Critical);
        assert_eq!(classify_health_tier(0.0), QuotaHealthTier::Critical);

        for tier in [
            QuotaHealthTier::Abundant,
            QuotaHealthTier::Good,
            QuotaHealthTier::Notice,
            QuotaHealthTier::Warning,
            QuotaHealthTier::Critical,
        ] {
            let (outer, inner) = super::health_tier_colors(tier);
            assert_ne!(
                outer, inner,
                "dual ring colors must be distinct for {tier:?}"
            );
        }
    }

    #[test]
    fn countdown_tone_handles_5h_7d_and_case_b_burn_alert() {
        let now = 1_766_000_000_i64;
        // 待调用（无论是否带上游 reset_at，满血未使用态均保持 Idle 且无节奏对比）
        assert_eq!(
            resolve_countdown_tone(&make_win("5h", 0.0, None), now),
            CountdownTone::Idle
        );
        let unused_with_reset = make_win("5h", 0.0, Some(now + 10 * 60));
        assert_eq!(
            resolve_countdown_tone(&unused_with_reset, now),
            CountdownTone::Idle
        );
        assert_eq!(format_pace_comparison_line(&unused_with_reset, now), None);
        // 5h 窗口剩 12m (tau = 0.04 <= 0.05) -> 马上回血翠绿
        assert_eq!(
            resolve_countdown_tone(&make_win("5h", 88.0, Some(now + 12 * 60)), now),
            CountdownTone::ImminentReset
        );
        // 7d 窗口剩 18h (tau = 18/168 = 10.7% in (5%, 15%]) -> 临近回血清蓝
        assert_eq!(
            resolve_countdown_tone(&make_win("7d", 85.0, Some(now + 18 * 3_600)), now),
            CountdownTone::ApproachingReset
        );
        // 情况 B 预警：7d 还剩 3.2 天 (tau=46%)，额度仅剩 13% (q_rem=0.13, tau-q_rem=0.33 >= 0.20)
        let burn_warn = make_win("7d", 87.0, Some(now + (3.2 * 86_400.0) as i64));
        assert_eq!(
            resolve_countdown_tone(&burn_warn, now),
            CountdownTone::BurnWarning
        );
        let pace = format_pace_comparison_line(&burn_warn, now).expect("pace line");
        assert!(pace.contains("消耗偏快"));

        // 情况 B 严重透支：剩余 5% (<10%) 且时间还剩 50%
        let burn_crit = make_win("5h", 95.0, Some(now + 9_000));
        assert_eq!(
            resolve_countdown_tone(&burn_crit, now),
            CountdownTone::BurnCritical
        );

        // 常规平稳期：剩余 60%，时间还剩 50%
        let steady = make_win("5h", 40.0, Some(now + 9_000));
        assert_eq!(resolve_countdown_tone(&steady, now), CountdownTone::Steady);
    }

    #[test]
    fn gradient_stops_and_cycle_remaining_ratio_work_as_expected() {
        for tier in [
            QuotaHealthTier::Abundant,
            QuotaHealthTier::Good,
            QuotaHealthTier::Notice,
            QuotaHealthTier::Warning,
            QuotaHealthTier::Critical,
        ] {
            let (bright, core) = tier.gradient_stops();
            assert_ne!(bright, core, "gradient stops must be distinct for {tier:?}");
            let (inner_bright, inner_core) = tier.inner_gradient_stops();
            assert_ne!(inner_bright, inner_core);
        }

        let now_secs = 1_766_000_000_i64;
        let now_dt = chrono::DateTime::from_timestamp(now_secs, 0).expect("valid ts");
        let half_5h = make_win("5h", 40.0, Some(now_secs + 9_000));
        let tau = super::window_cycle_remaining_ratio(&half_5h, now_dt).expect("tau");
        assert!((tau - 0.5).abs() < 0.01);

        let expired = make_win("5h", 100.0, Some(now_secs - 60));
        assert_eq!(
            super::window_cycle_remaining_ratio(&expired, now_dt),
            Some(0.0)
        );

        let no_reset = make_win("5h", 20.0, None);
        assert_eq!(super::window_cycle_remaining_ratio(&no_reset, now_dt), None);
    }
}
