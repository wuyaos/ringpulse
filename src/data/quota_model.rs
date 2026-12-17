use serde::{Deserialize, Serialize};

use crate::data::model::{AccountConfig, AgyPoolView, CenterPctMode, ProviderKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSourceTier {
    KettuCache,
    LocalAgentCache,
    DirectApi,
    Unavailable,
}

impl DataSourceTier {
    pub fn friendly_label(self, via_proxy: bool) -> &'static str {
        match self {
            Self::KettuCache => "Kettu 本地同步",
            Self::LocalAgentCache => "CLI 本地缓存",
            Self::DirectApi => {
                if via_proxy {
                    "官方接口（经代理）"
                } else {
                    "官方接口"
                }
            }
            Self::Unavailable => "暂未同步",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub label: String,
    pub used_pct: f32,
    pub used_count: Option<f64>,
    pub total_count: Option<f64>,
    pub unit: Option<String>,
    pub reset_at: Option<i64>,
    #[serde(default)]
    pub reset_elapsed_in_cache: bool,
}

impl QuotaWindow {
    pub fn remaining_pct(&self) -> f32 {
        (100.0 - self.used_pct).clamp(0.0, 100.0)
    }

    pub fn is_exhausted(&self) -> bool {
        self.used_pct >= 100.0
    }

    pub fn is_warning(&self) -> bool {
        self.used_pct >= 80.0 && self.used_pct < 100.0
    }

    /// 解析窗口总周期时长（秒），用于按剩余时间占比 tau 计算倒计时颜色阶梯与消耗节奏对比
    pub fn cycle_duration_secs(&self) -> Option<i64> {
        let lower = self.label.trim().to_ascii_lowercase();
        if lower.contains("5h") {
            return Some(5 * 3_600);
        }
        if lower.contains("7d") {
            return Some(7 * 86_400);
        }
        if lower.contains('月') {
            return Some(30 * 86_400);
        }
        if lower.contains('周') {
            let weeks = extract_leading_u64(&lower).unwrap_or(1).max(1) as i64;
            return Some(weeks * 7 * 86_400);
        }
        if let Some(hours) = parse_unit_suffix(&lower, 'h') {
            return Some(hours * 3_600);
        }
        if let Some(days) = parse_unit_suffix(&lower, 'd') {
            return Some(days * 86_400);
        }
        None
    }

    /// 若缓存窗口的 reset_at 已经过去，自动纠偏为满血待调用态，消除旧占用与「即将重置」假死
    pub fn normalize_expired_reset(&mut self, now_secs: i64) {
        if let Some(reset_secs) = self.reset_at
            && reset_secs <= now_secs
        {
            self.used_pct = 0.0;
            self.used_count = self.used_count.map(|_| 0.0);
            self.reset_at = None;
            self.reset_elapsed_in_cache = true;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaPool {
    pub pool_name: Option<String>,
    pub short_window: Option<QuotaWindow>,
    pub long_window: Option<QuotaWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountQuota {
    pub account_id: String,
    /// 主标题：服务商品牌短名（或非 Kettu 自定义账号修改后的 name）
    pub provider_title: String,
    /// 胶囊标签：优先用户 alias，其次实例后缀 instance_tag
    pub badge_tag: Option<String>,
    pub user_alias: Option<String>,
    pub instance_tag: Option<String>,
    pub provider: ProviderKind,
    pub plan_label: Option<String>,
    pub tier_badge: Option<String>,
    #[serde(default)]
    pub subtitle_override: Option<String>,
    #[serde(alias = "account_hint")]
    pub masked_email: Option<String>,
    #[serde(alias = "account_full_hint")]
    pub raw_email: Option<String>,
    pub accent_hex: String,
    pub pools: Vec<QuotaPool>,
    pub source: DataSourceTier,
    #[serde(default)]
    pub via_proxy: bool,
    #[serde(alias = "updated_at")]
    pub synced_at: i64,
    pub error: Option<String>,
}

impl AccountQuota {
    pub fn empty(account: &AccountConfig, accent_hex: String, error: Option<String>) -> Self {
        let mut quota = Self {
            account_id: account.id.clone(),
            provider_title: String::new(),
            badge_tag: None,
            user_alias: None,
            instance_tag: None,
            provider: account.provider,
            plan_label: None,
            tier_badge: None,
            subtitle_override: None,
            masked_email: None,
            raw_email: None,
            accent_hex: accent_hex.clone(),
            pools: Vec::new(),
            source: DataSourceTier::Unavailable,
            via_proxy: false,
            synced_at: chrono::Utc::now().timestamp(),
            error,
        };
        quota.apply_account_metadata(account, accent_hex, None);
        quota
    }

    /// 将用户在设置页编辑的显示元数据（标题、别名、档位标签、备注副标题、色标、服务商）0 延迟原地应用到已有配额快照
    pub fn apply_account_metadata(
        &mut self,
        account: &AccountConfig,
        accent_hex: String,
        detected_tier: Option<String>,
    ) {
        let (provider_title, badge_tag, user_alias, instance_tag) =
            resolve_account_identity(account);
        self.provider = account.provider;
        self.provider_title = provider_title;
        self.badge_tag = badge_tag;
        self.user_alias = user_alias;
        self.instance_tag = instance_tag;
        self.accent_hex = accent_hex;
        self.subtitle_override = account
            .subtitle_override
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string);
        if let Some(custom_tier) = account
            .tier_override
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            self.tier_badge = Some(custom_tier.to_string());
        } else if let Some(det) = detected_tier {
            self.tier_badge = Some(det);
        }
        // API Key 订阅无 OAuth 邮箱时自动展示脱敏 Key，且绝不写入 raw_email
        if self.raw_email.is_none() {
            self.masked_email = account
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(crate::data::cache::mask_api_key);
        }
    }

    pub fn has_active_usage(&self) -> bool {
        self.pools.iter().any(|pool| {
            [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
                .any(|win| win.used_pct > 0.5)
        })
    }

    pub fn bottleneck(&self) -> Option<(Option<&str>, &QuotaWindow)> {
        let mut worst: Option<(Option<&str>, &QuotaWindow)> = None;
        for pool in &self.pools {
            for quota_window in [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
            {
                worst = match worst {
                    None => Some((pool.pool_name.as_deref(), quota_window)),
                    Some((_, current)) if quota_window.used_pct > current.used_pct => {
                        Some((pool.pool_name.as_deref(), quota_window))
                    }
                    other => other,
                };
            }
        }
        worst
    }

    /// 按索引解析单个模型池的同心双环窗口（供主面板/悬停卡片/托盘浮层双池双圆环展示）
    pub fn resolve_concentric_windows_for_pool(
        &self,
        pool_idx: usize,
    ) -> (Option<&QuotaWindow>, Option<&QuotaWindow>) {
        let Some(pool) = self.pools.get(pool_idx) else {
            return (None, None);
        };
        match (pool.short_window.as_ref(), pool.long_window.as_ref()) {
            (Some(outer_win), Some(inner_win)) => (Some(outer_win), Some(inner_win)),
            (Some(only_short), None) => (Some(only_short), None),
            (None, Some(only_long)) => (Some(only_long), None),
            (None, None) => (None, None),
        }
    }

    /// 按索引解析单个模型池的环心百分比目标窗口
    pub fn resolve_center_window_for_pool(
        &self,
        pool_idx: usize,
        mode: CenterPctMode,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        let pool = self.pools.get(pool_idx)?;
        let name = pool.pool_name.as_deref();
        match mode {
            CenterPctMode::ShortCycle => pool
                .short_window
                .as_ref()
                .or(pool.long_window.as_ref())
                .map(|win| (name, win)),
            CenterPctMode::LongCycle => pool
                .long_window
                .as_ref()
                .or(pool.short_window.as_ref())
                .map(|win| (name, win)),
            CenterPctMode::Bottleneck => {
                match (pool.short_window.as_ref(), pool.long_window.as_ref()) {
                    (Some(s), Some(l)) => Some((name, if l.used_pct > s.used_pct { l } else { s })),
                    (Some(s), None) => Some((name, s)),
                    (None, Some(l)) => Some((name, l)),
                    (None, None) => None,
                }
            }
        }
    }

    /// 为贴边微签栏解析 `Antigravity (agy)` 当前聚焦的单个模型池（无匹配时自动回退可用池，绝不混排双池）
    pub fn resolve_pool_for_edge(&self, agy_pool: AgyPoolView) -> Option<&QuotaPool> {
        if self.provider != ProviderKind::Antigravity {
            return None;
        }
        self.pools
            .iter()
            .find(|pool| agy_pool.matches_pool_name(pool.pool_name.as_deref()))
            .or_else(|| self.pools.first())
    }

    /// 微签栏同心圆环解析 —— `agy` 仅渲染当前选定模型池，其他服务商保持 5h 外环 + 7d 内环
    pub fn resolve_concentric_windows_for_edge(
        &self,
        agy_pool: AgyPoolView,
    ) -> (Option<&QuotaWindow>, Option<&QuotaWindow>) {
        if let Some(pool) = self.resolve_pool_for_edge(agy_pool) {
            return match (pool.short_window.as_ref(), pool.long_window.as_ref()) {
                (Some(outer_win), Some(inner_win)) => (Some(outer_win), Some(inner_win)),
                (Some(only_short), None) => (Some(only_short), None),
                (None, Some(only_long)) => (Some(only_long), None),
                (None, None) => (None, None),
            };
        }
        self.resolve_concentric_windows()
    }

    /// 微签栏环心百分比窗口解析（`agy` 严格限定在当前选定模型池内）
    pub fn resolve_center_window_for_edge(
        &self,
        mode: CenterPctMode,
        agy_pool: AgyPoolView,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        if let Some(pool) = self.resolve_pool_for_edge(agy_pool) {
            let name = pool.pool_name.as_deref();
            return match mode {
                CenterPctMode::ShortCycle => pool
                    .short_window
                    .as_ref()
                    .or(pool.long_window.as_ref())
                    .map(|win| (name, win)),
                CenterPctMode::LongCycle => pool
                    .long_window
                    .as_ref()
                    .or(pool.short_window.as_ref())
                    .map(|win| (name, win)),
                CenterPctMode::Bottleneck => {
                    match (pool.short_window.as_ref(), pool.long_window.as_ref()) {
                        (Some(s), Some(l)) => {
                            Some((name, if l.used_pct > s.used_pct { l } else { s }))
                        }
                        (Some(s), None) => Some((name, s)),
                        (None, Some(l)) => Some((name, l)),
                        (None, None) => None,
                    }
                }
            };
        }
        self.resolve_center_window(mode)
    }

    /// 微签栏环下倒计时焦点窗口解析（`agy` 严格限定在当前选定模型池内）
    pub fn resolve_display_focus_window_for_edge(
        &self,
        mode: CenterPctMode,
        agy_pool: AgyPoolView,
        now_secs: i64,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        if let Some(pool) = self.resolve_pool_for_edge(agy_pool) {
            let name = pool.pool_name.as_deref();
            if mode == CenterPctMode::Bottleneck {
                if let Some((_, worst)) = self.resolve_center_window_for_edge(mode, agy_pool)
                    && worst.used_pct > 0.5
                {
                    return Some((name, worst));
                }
                let mut soonest: Option<(i64, &QuotaWindow)> = None;
                for win in [&pool.short_window, &pool.long_window]
                    .into_iter()
                    .flatten()
                {
                    if let Some(reset_secs) = win.reset_at
                        && reset_secs > now_secs
                    {
                        soonest = match soonest {
                            None => Some((reset_secs, win)),
                            Some((best, _)) if reset_secs < best => Some((reset_secs, win)),
                            other => other,
                        };
                    }
                }
                return soonest
                    .map(|(_, win)| (name, win))
                    .or_else(|| self.resolve_center_window_for_edge(mode, agy_pool));
            }
            return self.resolve_center_window_for_edge(mode, agy_pool);
        }
        self.resolve_display_focus_window(mode, now_secs)
    }

    pub fn resolve_concentric_windows(&self) -> (Option<&QuotaWindow>, Option<&QuotaWindow>) {
        let mut short_worst: Option<&QuotaWindow> = None;
        let mut long_worst: Option<&QuotaWindow> = None;
        for pool in &self.pools {
            if let Some(short_win) = pool.short_window.as_ref() {
                short_worst = match short_worst {
                    None => Some(short_win),
                    Some(cur) if short_win.used_pct > cur.used_pct => Some(short_win),
                    other => other,
                };
            }
            if let Some(long_win) = pool.long_window.as_ref() {
                long_worst = match long_worst {
                    None => Some(long_win),
                    Some(cur) if long_win.used_pct > cur.used_pct => Some(long_win),
                    other => other,
                };
            }
        }
        match (short_worst, long_worst) {
            (Some(outer_win), Some(inner_win)) => (Some(outer_win), Some(inner_win)),
            (Some(only_short), None) => (Some(only_short), None),
            (None, Some(only_long)) => (Some(only_long), None),
            (None, None) => (None, None),
        }
    }

    /// 按用户选择的圆环中心展示策略解析目标窗口
    pub fn resolve_center_window(
        &self,
        mode: CenterPctMode,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        let pick_worst_in = |pick_short: bool| -> Option<(Option<&str>, &QuotaWindow)> {
            let mut worst: Option<(Option<&str>, &QuotaWindow)> = None;
            for pool in &self.pools {
                let candidate = if pick_short {
                    pool.short_window.as_ref()
                } else {
                    pool.long_window.as_ref()
                };
                if let Some(win) = candidate {
                    worst = match worst {
                        None => Some((pool.pool_name.as_deref(), win)),
                        Some((_, cur)) if win.used_pct > cur.used_pct => {
                            Some((pool.pool_name.as_deref(), win))
                        }
                        other => other,
                    };
                }
            }
            worst
        };

        match mode {
            CenterPctMode::Bottleneck => self.bottleneck(),
            CenterPctMode::ShortCycle => pick_worst_in(true).or_else(|| pick_worst_in(false)),
            CenterPctMode::LongCycle => pick_worst_in(false).or_else(|| pick_worst_in(true)),
        }
    }

    /// 圆环与贴边微签栏环下倒计时统一焦点窗口：
    /// - `Bottleneck`：优先展示有实际消耗的瓶颈窗口，全满额时回退最快到期窗口；
    /// - `ShortCycle` / `LongCycle`：严格跟随所选短/长周期窗口（无该周期时自动回退另一周期）。
    pub fn resolve_display_focus_window(
        &self,
        mode: CenterPctMode,
        now_secs: i64,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        match mode {
            CenterPctMode::Bottleneck => {
                if let Some((pool, worst)) = self.bottleneck()
                    && worst.used_pct > 0.5
                {
                    return Some((pool, worst));
                }
                self.resolve_soonest_reset_window_with_pool(now_secs)
            }
            CenterPctMode::ShortCycle | CenterPctMode::LongCycle => {
                self.resolve_center_window(mode)
            }
        }
    }

    /// 贴边微签栏环下主倒计时窗口（默认瓶颈优先，兼容测试）
    pub fn resolve_primary_countdown_window(&self, now_secs: i64) -> Option<&QuotaWindow> {
        self.resolve_display_focus_window(CenterPctMode::Bottleneck, now_secs)
            .map(|(_, win)| win)
    }

    fn resolve_soonest_reset_window_with_pool(
        &self,
        now_secs: i64,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        let mut soonest: Option<(i64, Option<&str>, &QuotaWindow)> = None;
        for pool in &self.pools {
            for quota_window in [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
            {
                if let Some(reset_secs) = quota_window.reset_at
                    && reset_secs > now_secs
                {
                    soonest = match soonest {
                        None => Some((reset_secs, pool.pool_name.as_deref(), quota_window)),
                        Some((best_secs, _, _)) if reset_secs < best_secs => {
                            Some((reset_secs, pool.pool_name.as_deref(), quota_window))
                        }
                        other => other,
                    };
                }
            }
        }
        soonest
            .map(|(_, pool, quota_window)| (pool, quota_window))
            .or_else(|| self.bottleneck())
    }
}

fn extract_leading_u64(text: &str) -> Option<u64> {
    let digits: String = text
        .trim_start()
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

fn parse_unit_suffix(lower: &str, suffix: char) -> Option<i64> {
    for token in lower.split(|ch: char| ch.is_whitespace() || ch == '·' || ch == '-') {
        if let Some(num_str) = token.strip_suffix(suffix)
            && !num_str.is_empty()
            && num_str.chars().all(|ch| ch.is_ascii_digit())
            && let Ok(val) = num_str.parse::<i64>()
            && val > 0
        {
            return Some(val);
        }
    }
    None
}

/// 解析品牌主标题与胶囊标签（品牌名与 [别名] 并存；custom_title 无条件优先，包括 Kettu 账号）
pub fn resolve_account_identity(
    account: &AccountConfig,
) -> (String, Option<String>, Option<String>, Option<String>) {
    let instance_tag = account
        .instance_key
        .as_deref()
        .and_then(|key| key.split_once('~').map(|(_, tag)| tag.to_string()));
    let user_alias = account
        .alias
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    let badge_tag = user_alias.clone().or_else(|| instance_tag.clone());

    let custom_title = account
        .custom_title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);

    let provider_title = if let Some(title) = custom_title {
        title
    } else {
        let cleaned_name = clean_display_name(&account.name, instance_tag.as_deref());
        let is_default_name = cleaned_name.is_empty()
            || cleaned_name == account.provider.display_name()
            || cleaned_name == account.provider.brand_title()
            || cleaned_name.starts_with("Coding Plan #")
            || account.instance_key.is_some();
        if is_default_name {
            account.provider.brand_title().to_string()
        } else {
            cleaned_name
        }
    };
    (provider_title, badge_tag, user_alias, instance_tag)
}

pub fn clean_display_name(raw_name: &str, instance_tag: Option<&str>) -> String {
    let trimmed = raw_name.trim();
    if let Some(tag) = instance_tag {
        let suffix = format!(" ({tag})");
        if let Some(stripped) = trimmed.strip_suffix(&suffix) {
            return stripped.trim().to_string();
        }
    }
    trimmed.to_string()
}
