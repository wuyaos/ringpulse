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

    /// 解析窗口总周期时长（秒），用于按剩余时间占比 tau 计算倒计时颜色阶梯与消耗节奏对比
    pub fn cycle_duration_secs(&self) -> Option<i64> {
        let lower = self.label.trim().to_ascii_lowercase();
        // 优先匹配完整数字单位 token（避免 15h 误命中 5h、17d 误命中 7d）
        if let Some(hours) = parse_unit_suffix(&lower, 'h') {
            return Some(hours * 3_600);
        }
        if let Some(days) = parse_unit_suffix(&lower, 'd') {
            return Some(days * 86_400);
        }
        if lower.contains('月') {
            return Some(30 * 86_400);
        }
        // 排除泛称「周期」（如「周期配额」），仅识别明确周周期
        if lower.contains('周') && !lower.contains("周期") {
            let weeks = extract_leading_u64(&lower).unwrap_or(1).max(1) as i64;
            return Some(weeks * 7 * 86_400);
        }
        None
    }

    /// 当前窗口是否处于「满血未使用」态（已用 <= 0% 且具备已知周期时长，如 5h / 7d）。
    /// 该状态下周期计时器尚未启动，倒计时固定为最大满血周期时长，不随时间递减。
    pub fn is_unused_idle(&self) -> bool {
        self.used_pct <= 0.0 && self.cycle_duration_secs().is_some()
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
    #[serde(default)]
    pub plan_tier: Option<String>,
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
            plan_tier: None,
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

    /// 是否属于「健康满额未消耗」态（可安全在微签栏折叠；异常或无池数据账号绝不隐藏进满额胶囊）
    pub fn is_collapsible_idle(&self) -> bool {
        if self.error.is_some() || self.pools.is_empty() {
            return false;
        }
        let mut has_window = false;
        for pool in &self.pools {
            for win in [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
            {
                has_window = true;
                if win.used_pct > 0.0 {
                    return false;
                }
            }
        }
        has_window
    }

    /// 是否包含在本地缓存中已跨过重置点的窗口（说明缓存尚未反映新周期真实用量）
    pub fn has_reset_elapsed_window(&self) -> bool {
        self.pools.iter().any(|pool| {
            [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
                .any(|win| win.reset_elapsed_in_cache)
        })
    }

    /// 按微签栏实际命中的 Antigravity 模型池返回别名后缀（避免单池回退时错标为另一池）
    pub fn resolved_edge_pool_suffix(&self, agy_pool: AgyPoolView) -> &'static str {
        let Some(pool) = self.resolve_pool_for_edge(agy_pool) else {
            return "";
        };
        let name = pool.pool_name.as_deref();
        if AgyPoolView::Claude.matches_pool_name(name) {
            AgyPoolView::Claude.short_suffix()
        } else if AgyPoolView::Gemini.matches_pool_name(name) {
            AgyPoolView::Gemini.short_suffix()
        } else {
            ""
        }
    }

    pub fn bottleneck(&self) -> Option<(Option<&str>, &QuotaWindow)> {
        bottleneck_in(&self.pools)
    }

    /// 返回贴边微签栏当前生效的模型池切片（Antigravity 限定所选池，其他服务商返回全部池）
    fn edge_pools(&self, agy_pool: AgyPoolView) -> &[QuotaPool] {
        self.resolve_pool_for_edge(agy_pool)
            .map(std::slice::from_ref)
            .unwrap_or(&self.pools)
    }

    /// 按索引解析单个模型池的同心圆环窗口
    pub fn resolve_concentric_windows_for_pool(
        &self,
        pool_idx: usize,
    ) -> (Option<&QuotaWindow>, Option<&QuotaWindow>) {
        self.pools
            .get(pool_idx)
            .map(|p| concentric_windows_in(std::slice::from_ref(p)))
            .unwrap_or((None, None))
    }

    /// 按索引解析单个模型池的环心百分比目标窗口
    pub fn resolve_center_window_for_pool(
        &self,
        pool_idx: usize,
        mode: CenterPctMode,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        center_window_in(std::slice::from_ref(self.pools.get(pool_idx)?), mode)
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
        concentric_windows_in(self.edge_pools(agy_pool))
    }

    /// 微签栏环心百分比窗口解析（`agy` 严格限定在当前选定模型池内）
    pub fn resolve_center_window_for_edge(
        &self,
        mode: CenterPctMode,
        agy_pool: AgyPoolView,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        center_window_in(self.edge_pools(agy_pool), mode)
    }

    /// 微签栏环下倒计时焦点窗口解析（`agy` 严格限定在当前选定模型池内）
    pub fn resolve_display_focus_window_for_edge(
        &self,
        mode: CenterPctMode,
        agy_pool: AgyPoolView,
        now_secs: i64,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        display_focus_window_in(self.edge_pools(agy_pool), mode, now_secs)
    }

    pub fn resolve_concentric_windows(&self) -> (Option<&QuotaWindow>, Option<&QuotaWindow>) {
        concentric_windows_in(&self.pools)
    }

    /// 按用户选择的圆环中心展示策略解析目标窗口
    pub fn resolve_center_window(
        &self,
        mode: CenterPctMode,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        center_window_in(&self.pools, mode)
    }

    /// 圆环与贴边微签栏环下倒计时统一焦点窗口：
    /// - `Bottleneck`：优先展示有实际消耗的瓶颈窗口，全满额时回退最快到期窗口；
    /// - `ShortCycle` / `LongCycle`：严格跟随所选短/长周期窗口（无该周期时自动回退另一周期）。
    pub fn resolve_display_focus_window(
        &self,
        mode: CenterPctMode,
        now_secs: i64,
    ) -> Option<(Option<&str>, &QuotaWindow)> {
        display_focus_window_in(&self.pools, mode, now_secs)
    }
}

/// 归类 Antigravity 等多模型池的规范池名（`keep_unknown = true` 时保留原始未知池名）
pub(crate) fn canonical_pool_name(raw: &str, keep_unknown: bool) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("gemini") {
        Some("Gemini".to_string())
    } else if lower.contains("claude") || lower.contains("gpt") {
        Some("Claude & GPT".to_string())
    } else if keep_unknown && !raw.trim().is_empty() {
        Some(raw.trim().to_string())
    } else {
        None
    }
}

/// 多模型池统一展示排序权重（Gemini -> Claude & GPT -> 默认池 -> 其他）
pub(crate) fn pool_sort_key(name: Option<&str>) -> u8 {
    match name {
        Some("Gemini") => 0,
        Some("Claude & GPT") => 1,
        None => 2,
        _ => 3,
    }
}

fn concentric_windows_in(pools: &[QuotaPool]) -> (Option<&QuotaWindow>, Option<&QuotaWindow>) {
    let mut short_worst: Option<&QuotaWindow> = None;
    let mut long_worst: Option<&QuotaWindow> = None;
    for pool in pools {
        if let Some(short_win) = pool.short_window.as_ref()
            && short_worst.is_none_or(|cur| short_win.used_pct > cur.used_pct)
        {
            short_worst = Some(short_win);
        }
        if let Some(long_win) = pool.long_window.as_ref()
            && long_worst.is_none_or(|cur| long_win.used_pct > cur.used_pct)
        {
            long_worst = Some(long_win);
        }
    }
    if short_worst.is_some() {
        (short_worst, long_worst)
    } else {
        (long_worst, None)
    }
}

fn bottleneck_in(pools: &[QuotaPool]) -> Option<(Option<&str>, &QuotaWindow)> {
    let mut worst: Option<(Option<&str>, &QuotaWindow)> = None;
    for pool in pools {
        for win in [&pool.short_window, &pool.long_window]
            .into_iter()
            .flatten()
        {
            if worst.is_none_or(|(_, cur)| win.used_pct > cur.used_pct) {
                worst = Some((pool.pool_name.as_deref(), win));
            }
        }
    }
    worst
}

fn center_window_in(
    pools: &[QuotaPool],
    mode: CenterPctMode,
) -> Option<(Option<&str>, &QuotaWindow)> {
    let pick_worst = |pick_short: bool| -> Option<(Option<&str>, &QuotaWindow)> {
        let mut worst: Option<(Option<&str>, &QuotaWindow)> = None;
        for pool in pools {
            let candidate = if pick_short {
                pool.short_window.as_ref()
            } else {
                pool.long_window.as_ref()
            };
            if let Some(win) = candidate
                && worst.is_none_or(|(_, cur)| win.used_pct > cur.used_pct)
            {
                worst = Some((pool.pool_name.as_deref(), win));
            }
        }
        worst
    };
    match mode {
        CenterPctMode::Bottleneck => bottleneck_in(pools),
        CenterPctMode::ShortCycle => pick_worst(true).or_else(|| pick_worst(false)),
        CenterPctMode::LongCycle => pick_worst(false).or_else(|| pick_worst(true)),
    }
}

fn display_focus_window_in(
    pools: &[QuotaPool],
    mode: CenterPctMode,
    now_secs: i64,
) -> Option<(Option<&str>, &QuotaWindow)> {
    if mode != CenterPctMode::Bottleneck {
        return center_window_in(pools, mode);
    }
    let bottleneck = bottleneck_in(pools);
    if let Some((pool, worst)) = bottleneck
        && worst.used_pct > 0.5
    {
        return Some((pool, worst));
    }
    let mut soonest: Option<(i64, Option<&str>, &QuotaWindow)> = None;
    for pool in pools {
        for win in [&pool.short_window, &pool.long_window]
            .into_iter()
            .flatten()
        {
            if let Some(reset_secs) = win.reset_at
                && reset_secs > now_secs
                && soonest.is_none_or(|(best, _, _)| reset_secs < best)
            {
                soonest = Some((reset_secs, pool.pool_name.as_deref(), win));
            }
        }
    }
    soonest.map(|(_, pool, win)| (pool, win)).or(bottleneck)
}

fn extract_leading_u64(text: &str) -> Option<u64> {
    let digits: String = text
        .trim_start()
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    (!digits.is_empty()).then(|| digits.parse().ok()).flatten()
}

pub(crate) fn parse_unit_suffix(lower: &str, suffix: char) -> Option<i64> {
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
