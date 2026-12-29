//! 纯文案格式化层（精简倒计时、悬浮精确重置时刻与节奏对比、千分位次数、贴边短名与状态栏）。

use chrono::{DateTime, Datelike, Local, Utc, Weekday};

use crate::data::model::{AccountQuota, CenterPctMode, QuotaWindow, ViewMode};
use crate::ui::color_ladder::format_pace_comparison_line;

pub fn resolve_display_pct(quota_window: &QuotaWindow, view_mode: ViewMode) -> f32 {
    match view_mode {
        ViewMode::Remaining => quota_window.remaining_pct(),
        ViewMode::Used => quota_window.used_pct.clamp(0.0, 100.0),
    }
}

pub fn format_pct_label(quota_window: &QuotaWindow, view_mode: ViewMode) -> String {
    if quota_window.is_exhausted() && view_mode == ViewMode::Remaining {
        return "已耗尽".to_string();
    }
    format_compact_pct(quota_window, view_mode)
}

/// 环心紧凑百分比（始终为短字符如 `82%` / `0%` / `<1%`）
pub fn format_compact_pct(quota_window: &QuotaWindow, view_mode: ViewMode) -> String {
    if quota_window.is_exhausted() && view_mode == ViewMode::Remaining {
        return "0%".to_string();
    }
    let pct = resolve_display_pct(quota_window, view_mode);
    if pct > 0.0 && pct < 1.0 {
        "<1%".to_string()
    } else {
        format!("{pct:.0}%")
    }
}

fn format_duration_compact(secs: i64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours:02}h")
    } else if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{}m", mins.max(1))
    }
}

fn format_duration_ultra_short(secs: i64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        format!("{days}d")
    } else if hours > 0 {
        format!("{hours}h")
    } else {
        format!("{}m", mins.max(1))
    }
}

fn format_idle_cycle_duration(quota_window: &QuotaWindow) -> String {
    quota_window
        .cycle_duration_secs()
        .map(format_duration_compact)
        .unwrap_or_else(|| quota_window.label.clone())
}

fn format_idle_ultra_short(quota_window: &QuotaWindow) -> String {
    quota_window
        .cycle_duration_secs()
        .map(format_duration_ultra_short)
        .unwrap_or_else(|| "-".to_string())
}

fn format_window_countdown(
    quota_window: &QuotaWindow,
    now_secs: i64,
    no_reset: &str,
    imminent: &str,
    fmt_idle: fn(&QuotaWindow) -> String,
    fmt_dur: fn(i64) -> String,
) -> String {
    // 额度完全未使用（剩余 100%）时周期尚未启动，固定显示最大周期时长且不随时间递减
    if quota_window.is_unused_idle() {
        return fmt_idle(quota_window);
    }
    match quota_window.reset_at {
        None if quota_window.used_pct <= 0.0 => fmt_idle(quota_window),
        None => no_reset.to_string(),
        Some(reset_secs) => {
            let rem = reset_secs - now_secs;
            if rem <= 0 {
                if quota_window.used_pct <= 0.0 {
                    fmt_idle(quota_window)
                } else {
                    imminent.to_string()
                }
            } else {
                fmt_dur(rem)
            }
        }
    }
}

/// 默认精简倒计时：`1h 42m`、`2d 04h`、`35m`、满血未启动周期显示对应周期时长（如 `5h 00m` / `7d 00h`）
pub fn format_reset_countdown(quota_window: &QuotaWindow, now_secs: i64) -> String {
    format_window_countdown(
        quota_window,
        now_secs,
        "周期刷新",
        "即将重置",
        format_idle_cycle_duration,
        format_duration_compact,
    )
}

/// 贴边双行紧凑倒计时（最宽 `3d 04h` / `5h 00m` <= 6 字符，小尺寸零截断）
pub fn format_compact_dual_line(quota_window: &QuotaWindow, now_secs: i64) -> String {
    format_window_countdown(
        quota_window,
        now_secs,
        "周期内",
        "即将",
        format_idle_cycle_duration,
        format_duration_compact,
    )
}

/// 贴边单行超短单单位格式化（每侧 <= 3 字符，如 `3h` / `5h` / `7d` / `42m` / `0m`）
pub fn format_ultra_short_unit(quota_window: &QuotaWindow, now_secs: i64) -> String {
    format_window_countdown(
        quota_window,
        now_secs,
        "-",
        "0m",
        format_idle_ultra_short,
        format_duration_ultra_short,
    )
}

/// 微签栏周期对应微标签（如 `5h` / `7d` / `月` / `2w`），让倒计时一眼对应同心圆环内外环
pub fn format_window_cycle_tag(quota_window: &QuotaWindow) -> String {
    let raw = quota_window.label.trim();
    let lower = raw.to_ascii_lowercase();
    if let Some(hours) = crate::data::quota_model::parse_unit_suffix(&lower, 'h') {
        return format!("{hours}h");
    }
    if let Some(days) = crate::data::quota_model::parse_unit_suffix(&lower, 'd') {
        return format!("{days}d");
    }
    if lower.contains('月') {
        return "月".to_string();
    }
    if lower.contains('周') && !lower.contains("周期") {
        let digits: String = lower.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(weeks) = digits.parse::<u64>()
            && weeks > 1
        {
            return format!("{weeks}w");
        }
        return "7d".to_string();
    }
    if raw.is_ascii() && !raw.is_empty() && raw.len() <= 3 {
        return lower;
    }
    let short: String = raw.chars().take(2).collect();
    if short.is_empty() {
        "额".to_string()
    } else {
        short
    }
}

fn format_weekday_cn(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "周一",
        Weekday::Tue => "周二",
        Weekday::Wed => "周三",
        Weekday::Thu => "周四",
        Weekday::Fri => "周五",
        Weekday::Sat => "周六",
        Weekday::Sun => "周日",
    }
}

/// 格式化窗口精确本地重置日期与时间（如 `重置时间：2026-12-30 06:42:00（周三）`）
pub fn format_reset_exact_line(quota_window: &QuotaWindow) -> String {
    if quota_window.reset_elapsed_in_cache {
        "上一周期已到点重置，待下次调用同步新周期".to_string()
    } else if quota_window.is_unused_idle() {
        "重置时间：首次调用后开始计时".to_string()
    } else {
        match quota_window
            .reset_at
            .and_then(|secs| DateTime::from_timestamp(secs, 0))
        {
            Some(utc_time) => {
                let local_time = utc_time.with_timezone(&Local);
                let weekday = format_weekday_cn(local_time.weekday());
                format!(
                    "重置时间：{}（{weekday}）",
                    local_time.format("%Y-%m-%d %H:%M:%S")
                )
            }
            None if quota_window.used_pct <= 0.0 => "重置时间：首次调用后开始计时".to_string(),
            None => "重置时间：按上游周期自动重置".to_string(),
        }
    }
}

/// 微签紧凑单卡专用的两行精确重置时刻 Tooltip（适配小窗宽度，不裁切）
pub fn format_reset_compact_tooltip(quota_window: &QuotaWindow, pool_name: Option<&str>) -> String {
    let title = match pool_name {
        Some(pool) => format!("{pool} · {} 窗口", quota_window.label),
        None => format!("{} 窗口", quota_window.label),
    };
    format!(
        "{title}
{}",
        format_reset_exact_line(quota_window)
    )
}

/// 悬浮 Tooltip 精确本地重置时刻、完整用量明细与消耗节奏对比
pub fn format_reset_exact_tooltip(
    quota_window: &QuotaWindow,
    view_mode: ViewMode,
    pool_name: Option<&str>,
    now_secs: i64,
) -> String {
    let mut lines = Vec::with_capacity(4);
    let title = match pool_name {
        Some(pool) => format!("{pool} · {} 窗口", quota_window.label),
        None => format!("{} 窗口", quota_window.label),
    };
    lines.push(title);
    lines.push(format_reset_exact_line(quota_window));

    if let Some(detail) = format_count_detail(quota_window, view_mode) {
        lines.push(detail);
    } else {
        lines.push(format!(
            "当前状态：已用 {:.0}% · 剩余 {:.0}%",
            quota_window.used_pct.clamp(0.0, 100.0),
            quota_window.remaining_pct()
        ));
    }

    if let Some(pace_line) = format_pace_comparison_line(quota_window, now_secs) {
        lines.push(pace_line);
    }

    lines.join("\n")
}

pub fn format_thousands(value: f64) -> String {
    let rounded = value.round().max(0.0) as u64;
    let digits = rounded.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn format_count_detail(quota_window: &QuotaWindow, view_mode: ViewMode) -> Option<String> {
    let used = quota_window.used_count?;
    let total = quota_window.total_count?;
    let unit = quota_window.unit.as_deref().unwrap_or("");
    let suffix = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    match view_mode {
        ViewMode::Remaining => {
            let remaining = (total - used).max(0.0);
            Some(format!(
                "剩余 {} / {}{suffix}",
                format_thousands(remaining),
                format_thousands(total)
            ))
        }
        ViewMode::Used => Some(format!(
            "已用 {} / {}{suffix}",
            format_thousands(used),
            format_thousands(total)
        )),
    }
}

pub fn format_synced_freshness(synced_at_secs: i64, now_secs: i64) -> String {
    let elapsed_secs = (now_secs - synced_at_secs).max(0);
    if elapsed_secs < 60 {
        "刚刚".to_string()
    } else if elapsed_secs < 3_600 {
        format!("{}m前", elapsed_secs / 60)
    } else {
        format!("{}h前", elapsed_secs / 3_600)
    }
}

pub fn format_local_clock(unix_secs: i64) -> String {
    DateTime::from_timestamp(unix_secs, 0)
        .map(|utc_time| {
            utc_time
                .with_timezone(&Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "--:--:--".to_string())
}

pub fn format_status_bar(
    last_refresh_secs: Option<i64>,
    next_refresh_in_secs: u64,
    online_count: usize,
) -> String {
    let last_clock = last_refresh_secs
        .map(format_local_clock)
        .unwrap_or_else(|| "--:--:--".to_string());
    format!(
        "上次刷新 {last_clock} · 下次刷新 {next_refresh_in_secs}s 后 · {online_count} 个订阅在线"
    )
}

/// 贴边微签栏环下智能短名（杜绝 "Antigr" 残缺英文截断）
pub fn format_edge_alias(quota: &AccountQuota, same_provider_count: usize) -> String {
    if let Some(alias) = quota.user_alias.as_deref()
        && !alias.trim().is_empty()
    {
        return alias.trim().chars().take(6).collect();
    }
    if let Some(tag) = quota.instance_tag.as_deref()
        && !tag.trim().is_empty()
    {
        return tag.trim().chars().take(6).collect();
    }
    if same_provider_count > 1 {
        return "默认".to_string();
    }
    quota.provider.edge_short_name().to_string()
}

pub fn format_account_heading(quota: &AccountQuota) -> String {
    match quota.badge_tag.as_deref() {
        Some(tag) => format!("{} [{tag}]", quota.provider_title),
        None => quota.provider_title.clone(),
    }
}

/// 支持单账号手动刷新中的「刷新中...」与临时网络失败保底的「· 重试」温和提示
pub fn format_account_meta_line_with_state(
    quota: &AccountQuota,
    now_secs: i64,
    is_refreshing: bool,
    needs_retry_hint: bool,
) -> String {
    let prefix = quota
        .subtitle_override
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or(quota.masked_email.as_deref())
        .or_else(|| {
            quota
                .plan_label
                .as_deref()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or("API 套餐");

    if is_refreshing {
        return format!("{prefix} · 刷新中...");
    }
    let synced_short = format_synced_freshness(quota.synced_at, now_secs);
    if needs_retry_hint {
        format!("{prefix} · {synced_short}同步 · 重试")
    } else {
        format!("{prefix} · {synced_short}同步")
    }
}

/// 圆环/贴边微签栏悬停多池详情 Tooltip（含 中心显示策略标注、友好数据源名、节奏对比）
pub fn format_account_tooltip(
    quota: &AccountQuota,
    view_mode: ViewMode,
    center_mode: CenterPctMode,
    now_secs: i64,
) -> String {
    let mut lines = vec![format_account_heading(quota)];
    if let Some((pool_opt, focus_win)) = quota.resolve_center_window(center_mode) {
        let scope = match pool_opt {
            Some(name) => format!("{name} {}", focus_win.label),
            None => focus_win.label.clone(),
        };
        let mode_label = match center_mode {
            CenterPctMode::Bottleneck => format!("瓶颈窗口 ({scope})"),
            CenterPctMode::ShortCycle => format!("5h 短周期 ({scope})"),
            CenterPctMode::LongCycle => format!("7d 长周期 ({scope})"),
        };
        lines.push(format!("中心显示：{mode_label}"));
        if let Some(pace) = format_pace_comparison_line(focus_win, now_secs) {
            lines.push(pace);
        }
    }
    if let Some(identity) = quota.raw_email.as_deref().or(quota.masked_email.as_deref()) {
        lines.push(format!("账号：{identity}"));
    }
    if let Some(tier) = quota.tier_badge.as_deref() {
        lines.push(format!("套餐：{tier}"));
    }
    lines.push(format!(
        "数据来源：{}",
        quota.source.friendly_label(quota.via_proxy)
    ));

    for pool in &quota.pools {
        for quota_window in [&pool.short_window, &pool.long_window]
            .into_iter()
            .flatten()
        {
            let pct_text = format_pct_label(quota_window, view_mode);
            let mode_word = match view_mode {
                ViewMode::Remaining => "剩余",
                ViewMode::Used => "已用",
            };
            let prefix = match pool.pool_name.as_deref() {
                Some(name) => format!("{name} {}", quota_window.label),
                None => quota_window.label.clone(),
            };
            let exact_reset = if quota_window.reset_elapsed_in_cache {
                format_idle_cycle_duration(quota_window)
            } else {
                quota_window
                    .reset_at
                    .and_then(|secs| DateTime::from_timestamp(secs, 0))
                    .map(|utc_time| {
                        let local_time = utc_time.with_timezone(&Local);
                        format!(
                            "{}（{}）",
                            local_time.format("%Y-%m-%d %H:%M"),
                            format_weekday_cn(local_time.weekday()),
                        )
                    })
                    .unwrap_or_else(|| format_idle_cycle_duration(quota_window))
            };
            lines.push(format!(
                "{prefix}: {mode_word} {pct_text} · 重置 {exact_reset}"
            ));
        }
    }

    if let Some(err) = quota.error.as_deref() {
        lines.push(format!("异常提示：{err}"));
    }
    lines.join("\n")
}

/// 系统托盘图标摘要 Tooltip
pub fn format_tray_tooltip(quotas: &[AccountQuota], view_mode: ViewMode) -> String {
    let mut lines = vec![
        concat!(
            "RingPulse v",
            env!("CARGO_PKG_VERSION"),
            " · Coding Plan 额度监控"
        )
        .to_string(),
    ];
    let mode_word = match view_mode {
        ViewMode::Remaining => "剩余",
        ViewMode::Used => "已用",
    };

    for quota in quotas.iter().take(5) {
        let name = format_account_heading(quota);
        if let Some((pool, quota_window)) = quota.bottleneck() {
            let pct_text = format_pct_label(quota_window, view_mode);
            let pool_suffix = match pool {
                Some(pool_name) => format!(
                    " ({} {})",
                    pool_name.split_whitespace().next().unwrap_or(pool_name),
                    quota_window.label
                ),
                None => String::new(),
            };
            if quota_window.is_exhausted() && view_mode == ViewMode::Remaining {
                lines.push(format!("{name}: {pct_text}{pool_suffix}"));
            } else {
                lines.push(format!("{name}: {pct_text} {mode_word}{pool_suffix}"));
            }
        } else {
            lines.push(format!("{name}: 暂无数据"));
        }
    }
    lines.join("\n")
}

/// 单账号一键复制的紧凑纯文本额度摘要（含 Provider/别名、各窗口剩余/已用与倒计时、异常状态）
pub fn format_account_clipboard_summary(quota: &AccountQuota, mode: ViewMode) -> String {
    format_account_clipboard_summary_at(quota, mode, now_unix_secs())
}

fn format_account_clipboard_summary_at(
    quota: &AccountQuota,
    mode: ViewMode,
    now_secs: i64,
) -> String {
    let heading = format_account_heading(quota);
    let mode_word = match mode {
        ViewMode::Remaining => "剩余",
        ViewMode::Used => "已用",
    };

    let mut segments = Vec::new();
    for pool in &quota.pools {
        for win in [&pool.short_window, &pool.long_window]
            .into_iter()
            .flatten()
        {
            let scope = match pool.pool_name.as_deref() {
                Some(name) if !name.trim().is_empty() => format!("{} {}", name.trim(), win.label),
                _ => win.label.clone(),
            };
            let pct_text = format_pct_label(win, mode);
            let value_text = if win.is_exhausted() && mode == ViewMode::Remaining {
                pct_text
            } else {
                format!("{mode_word} {pct_text}")
            };
            let countdown = format_reset_countdown(win, now_secs);
            segments.push(format!("{scope} {value_text} ({countdown})"));
        }
    }

    let windows_text = if segments.is_empty() {
        "暂无额度数据".to_string()
    } else {
        segments.join(" · ")
    };

    match quota
        .error
        .as_deref()
        .map(str::trim)
        .filter(|msg| !msg.is_empty())
    {
        Some(err) => format!("{heading} | {windows_text} | 异常: {err}"),
        None => format!("{heading} | {windows_text}"),
    }
}

pub fn now_unix_secs() -> i64 {
    Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::model::{DataSourceTier, ProviderKind};

    fn sample_window(label: &str, used_pct: f32, reset_at: Option<i64>) -> QuotaWindow {
        QuotaWindow {
            label: label.to_string(),
            used_pct,
            used_count: Some(45.0),
            total_count: Some(500.0),
            unit: Some("次".to_string()),
            reset_at,
            reset_elapsed_in_cache: false,
        }
    }

    fn sample_quota(
        provider: ProviderKind,
        alias: Option<&str>,
        tag: Option<&str>,
    ) -> AccountQuota {
        AccountQuota {
            account_id: "id".into(),
            provider_title: provider.brand_title().into(),
            badge_tag: alias.or(tag).map(ToString::to_string),
            user_alias: alias.map(ToString::to_string),
            instance_tag: tag.map(ToString::to_string),
            provider,
            plan_label: None,
            plan_tier: None,
            tier_badge: None,
            subtitle_override: None,
            masked_email: None,
            raw_email: None,
            accent_hex: "#4cc2ff".into(),
            pools: Vec::new(),
            source: DataSourceTier::KettuCache,
            via_proxy: false,
            synced_at: 0,
            error: None,
        }
    }

    #[test]
    fn countdown_formats_hours_days_minutes_and_idle() {
        let base_secs = 1_765_900_000_i64;
        assert_eq!(
            format_reset_countdown(
                &sample_window("5h", 20.0, Some(base_secs + 6_120)),
                base_secs
            ),
            "1h 42m"
        );
        assert_eq!(
            format_reset_countdown(
                &sample_window("7d", 20.0, Some(base_secs + 2 * 86_400 + 4 * 3_600)),
                base_secs
            ),
            "2d 04h"
        );
        assert_eq!(
            format_reset_countdown(
                &sample_window("5h", 20.0, Some(base_secs + 35 * 60)),
                base_secs
            ),
            "35m"
        );
        assert_eq!(
            format_reset_countdown(&sample_window("5h", 0.0, None), base_secs),
            "5h 00m"
        );
        assert_eq!(
            format_reset_countdown(&sample_window("7d", 0.0, None), base_secs),
            "7d 00h"
        );
        // 额度未使用（used_pct == 0.0）时即使上游带了 reset_at，时间也锁定为满血最大周期且不随时间递减
        let unused_5h = sample_window("5h", 0.0, Some(base_secs + 4 * 3_600 + 12 * 60));
        assert_eq!(format_reset_countdown(&unused_5h, base_secs), "5h 00m");
        assert_eq!(
            format_reset_countdown(&unused_5h, base_secs + 3_600),
            "5h 00m"
        );
        assert_eq!(
            format_compact_dual_line(&unused_5h, base_secs + 3_600),
            "5h 00m"
        );
        assert_eq!(format_ultra_short_unit(&unused_5h, base_secs + 3_600), "5h");
        let unused_7d = sample_window("7d", 0.0, Some(base_secs + 5 * 86_400));
        assert_eq!(
            format_reset_countdown(&unused_7d, base_secs + 10_000),
            "7d 00h"
        );
        let tip = format_reset_exact_tooltip(
            &unused_5h,
            ViewMode::Remaining,
            Some("Claude"),
            base_secs + 3_600,
        );
        assert!(tip.contains("首次调用后开始计时"));
        assert!(!tip.contains("进度对比"));
    }

    #[test]
    fn dual_countdown_modes_stay_within_compact_56px_budget() {
        let now = 1_766_000_000_i64;
        let samples = [
            (
                sample_window("5h", 25.0, Some(now + 3 * 3_600 + 2 * 60)),
                "3h 02m",
                "3h",
            ),
            (sample_window("5h", 25.0, Some(now + 42 * 60)), "42m", "42m"),
            (sample_window("5h", 0.0, None), "5h 00m", "5h"),
            (sample_window("7d", 0.0, None), "7d 00h", "7d"),
            (sample_window("5h", 35.0, None), "周期内", "-"),
            (sample_window("5h", 95.0, Some(now - 5)), "即将", "0m"),
            (
                sample_window("7d", 87.0, Some(now + 3 * 86_400 + 4 * 3_600)),
                "3d 04h",
                "3d",
            ),
            (
                sample_window("7d", 87.0, Some(now + 22 * 3_600)),
                "22h 00m",
                "22h",
            ),
        ];
        for (win, expected_stacked, expected_inline) in samples {
            let stacked = format_compact_dual_line(&win, now);
            let inline = format_ultra_short_unit(&win, now);
            assert_eq!(stacked, expected_stacked);
            assert_eq!(inline, expected_inline);
            assert!(
                stacked.chars().count() <= 7,
                "stacked line too wide for 56px dock: {stacked}"
            );
            assert!(
                inline.chars().count() <= 3,
                "inline unit too wide for 56px dock: {inline}"
            );
        }
    }

    #[test]
    fn edge_alias_prevents_awkward_english_truncation() {
        let agy_default = sample_quota(ProviderKind::Antigravity, None, None);
        assert_eq!(format_edge_alias(&agy_default, 3), "默认");
        assert_eq!(format_edge_alias(&agy_default, 1), "AG");

        let agy_tagged = sample_quota(ProviderKind::Antigravity, None, Some("2077"));
        assert_eq!(format_edge_alias(&agy_tagged, 3), "2077");

        let agy_aliased = sample_quota(ProviderKind::Antigravity, Some("主力"), Some("2077"));
        assert_eq!(format_edge_alias(&agy_aliased, 3), "主力");

        let codex = sample_quota(ProviderKind::Codex, None, None);
        assert_eq!(format_edge_alias(&codex, 1), "Codex");
    }

    #[test]
    fn exact_tooltip_handles_normal_pace_and_elapsed_reset() {
        let now = 1_766_000_000_i64;
        let win = sample_window("5h", 9.0, Some(now + 9_000));
        let tip = format_reset_exact_tooltip(&win, ViewMode::Remaining, Some("Gemini"), now);
        assert!(tip.contains("Gemini · 5h 窗口"));
        assert!(tip.contains("重置时间：202"));
        assert!(tip.contains("（周"));
        assert!(tip.contains("剩余 455 / 500 次"));
        let compact_tip = format_reset_compact_tooltip(&win, Some("Gemini"));
        assert!(compact_tip.contains("Gemini · 5h 窗口"));
        assert!(compact_tip.contains("重置时间：202"));
        assert!(tip.contains("进度对比：额度剩余 91% · 周期时间还剩 50%（余量宽裕）"));

        let mut elapsed = sample_window("5h", 0.0, None);
        elapsed.reset_elapsed_in_cache = true;
        let elapsed_tip = format_reset_exact_tooltip(&elapsed, ViewMode::Remaining, None, now);
        assert!(elapsed_tip.contains("上一周期已到点重置，待下次调用同步新周期"));
    }

    #[test]
    fn thousands_and_status_bar_format_correctly() {
        assert_eq!(format_thousands(12_345.0), "12,345");
        assert_eq!(
            format_status_bar(None, 48, 5),
            "上次刷新 --:--:-- · 下次刷新 48s 后 · 5 个订阅在线"
        );
    }

    #[test]
    fn clipboard_summary_formats_windows_and_errors() {
        use crate::data::model::QuotaPool;

        let now = 1_766_000_000_i64;
        let mut quota = sample_quota(ProviderKind::Antigravity, Some("主力"), Some("2077"));
        quota.pools = vec![
            QuotaPool {
                pool_name: Some("Claude".into()),
                short_window: Some(sample_window("5h", 100.0, Some(now - 10))),
                long_window: None,
            },
            QuotaPool {
                pool_name: Some("Gemini".into()),
                short_window: Some(sample_window("5h", 18.0, Some(now + 6_120))),
                long_window: None,
            },
        ];
        quota.error = Some("限流重试中".into());

        let rem_summary = format_account_clipboard_summary_at(&quota, ViewMode::Remaining, now);
        assert_eq!(
            rem_summary,
            "Antigravity [主力] | Claude 5h 已耗尽 (即将重置) · Gemini 5h 剩余 82% (1h 42m) | 异常: 限流重试中"
        );

        let used_summary = format_account_clipboard_summary_at(&quota, ViewMode::Used, now);
        assert!(used_summary.contains("Claude 5h 已用 100%"));
        assert!(used_summary.contains("Gemini 5h 已用 18%"));
    }

    #[test]
    fn window_cycle_tag_maps_short_and_long_labels() {
        assert_eq!(
            format_window_cycle_tag(&sample_window("5h", 10.0, None)),
            "5h"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("15h", 10.0, None)),
            "15h"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("7d", 10.0, None)),
            "7d"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("17d", 10.0, None)),
            "17d"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("7d 周", 10.0, None)),
            "7d"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("2 周", 10.0, None)),
            "2w"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("月度", 10.0, None)),
            "月"
        );
        assert_eq!(
            format_window_cycle_tag(&sample_window("3h", 10.0, None)),
            "3h"
        );
        let generic = sample_window("周期配额", 10.0, None);
        assert_eq!(format_window_cycle_tag(&generic), "周期");
        assert_eq!(generic.cycle_duration_secs(), None);
        assert_eq!(
            sample_window("15h", 10.0, None).cycle_duration_secs(),
            Some(15 * 3_600)
        );
        assert_eq!(
            sample_window("17d", 10.0, None).cycle_duration_secs(),
            Some(17 * 86_400)
        );
    }
}
