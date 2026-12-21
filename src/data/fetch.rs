use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::Client;
use serde_json::Value;

use crate::data::cache::{
    KettuAgentsSnapshot, build_tier_badge, load_kettu_agents_snapshot, normalize_expired_pools,
    parse_generic_quota_json, parse_reset_timestamp, read_l1_kettu_cache,
    read_l1_kettu_cache_from_snapshot, read_l2_local_agent_cache, read_local_agent_auth,
    resolve_agent_home_dirs,
};
use crate::data::config::{
    read_kettu_proxy, resolve_account_accent, resolve_effective_policy,
    resolve_effective_policy_with_kettu_proxy,
};
use crate::data::model::{
    AccountConfig, AccountQuota, AppConfig, DataSourceTier, EffectivePolicy, ProviderKind,
    QuotaPool, QuotaWindow,
};

static HTTP_CLIENTS: OnceLock<Mutex<HashMap<Option<String>, Client>>> = OnceLock::new();
static DIRECT_QUOTA_CACHE: OnceLock<Mutex<HashMap<String, DirectCacheEntry>>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectCacheFingerprint {
    provider: ProviderKind,
    instance_key: Option<String>,
    api_key: Option<String>,
    custom_endpoint: Option<String>,
    proxy_url: Option<String>,
}

impl DirectCacheFingerprint {
    fn from_account(account: &AccountConfig, policy: &EffectivePolicy) -> Self {
        Self {
            provider: account.provider,
            instance_key: account
                .instance_key
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string),
            api_key: account
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string),
            custom_endpoint: account
                .custom_endpoint
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToString::to_string),
            proxy_url: policy.proxy_url.clone(),
        }
    }
}

#[derive(Debug, Clone)]
struct DirectCacheEntry {
    fingerprint: DirectCacheFingerprint,
    quota: Option<AccountQuota>,
    fetched_at: i64,
    last_attempt_at: i64,
    last_error: Option<String>,
}

/// 检查缓存配额中是否有活跃窗口已跨过 reset_at 重置点（跨点后提前穿透拉取新周期数据）
pub(crate) fn has_window_crossed_reset(quota: &AccountQuota, now_secs: i64) -> bool {
    quota.pools.iter().any(|pool| {
        [&pool.short_window, &pool.long_window]
            .into_iter()
            .flatten()
            .any(|win| {
                win.reset_at
                    .is_some_and(|reset_secs| reset_secs <= now_secs)
            })
    })
}

/// 判断内存直连快照在当前分类策略/单账号刷新间隔内是否仍新鲜可复用（时钟回拨时按失效处理）
pub(crate) fn is_direct_cache_fresh(
    fetched_at: i64,
    now_secs: i64,
    refresh_interval_secs: u64,
    quota: &AccountQuota,
) -> bool {
    if now_secs < fetched_at {
        return false;
    }
    let interval = refresh_interval_secs.max(15) as i64;
    (now_secs - fetched_at) < interval && !has_window_crossed_reset(quota, now_secs)
}

/// 直连失败后的自动退避冷却（时钟回拨时立即解除冷却，手动刷新始终绕过冷却）
pub(crate) fn is_direct_retry_cooling_down(
    last_attempt_at: i64,
    now_secs: i64,
    refresh_interval_secs: u64,
) -> bool {
    if now_secs < last_attempt_at {
        return false;
    }
    let backoff = refresh_interval_secs.clamp(60, 300) as i64;
    (now_secs - last_attempt_at) < backoff
}

fn prepare_cached_quota(
    mut quota: AccountQuota,
    account: &AccountConfig,
    accent_hex: String,
    now_secs: i64,
) -> AccountQuota {
    normalize_expired_pools(&mut quota.pools, now_secs);
    let detected_tier = build_tier_badge(quota.plan_label.as_deref(), quota.plan_tier.as_deref());
    let has_custom_tier = account
        .tier_override
        .as_deref()
        .is_some_and(|val| !val.trim().is_empty());
    if !has_custom_tier && detected_tier.is_none() {
        quota.tier_badge = None;
    }
    quota.apply_account_metadata(account, accent_hex, detected_tier);
    quota
}

fn read_direct_cache(
    account: &AccountConfig,
    accent_hex: String,
    policy: &EffectivePolicy,
    now_secs: i64,
    require_fresh: bool,
) -> Option<AccountQuota> {
    let cache = DIRECT_QUOTA_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let fp = DirectCacheFingerprint::from_account(account, policy);
    let guard = cache.lock().ok()?;
    let entry = guard.get(&account.id)?;
    if entry.fingerprint != fp {
        return None;
    }
    let quota = entry.quota.as_ref()?;
    if require_fresh
        && !is_direct_cache_fresh(
            entry.fetched_at,
            now_secs,
            policy.refresh_interval_secs,
            quota,
        )
    {
        return None;
    }
    Some(prepare_cached_quota(
        quota.clone(),
        account,
        accent_hex,
        now_secs,
    ))
}

fn read_direct_failure_cooldown(
    account: &AccountConfig,
    policy: &EffectivePolicy,
    now_secs: i64,
) -> Option<Option<String>> {
    let cache = DIRECT_QUOTA_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let fp = DirectCacheFingerprint::from_account(account, policy);
    let guard = cache.lock().ok()?;
    let entry = guard.get(&account.id)?;
    if entry.fingerprint == fp
        && entry.last_attempt_at > entry.fetched_at
        && is_direct_retry_cooling_down(
            entry.last_attempt_at,
            now_secs,
            policy.refresh_interval_secs,
        )
    {
        Some(entry.last_error.clone())
    } else {
        None
    }
}

fn store_direct_cache_success(
    account: &AccountConfig,
    policy: &EffectivePolicy,
    quota: &AccountQuota,
    now_secs: i64,
) {
    let cache = DIRECT_QUOTA_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let fp = DirectCacheFingerprint::from_account(account, policy);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(
            account.id.clone(),
            DirectCacheEntry {
                fingerprint: fp,
                quota: Some(quota.clone()),
                fetched_at: now_secs,
                last_attempt_at: now_secs,
                last_error: None,
            },
        );
    }
}

fn record_direct_cache_failure(
    account: &AccountConfig,
    policy: &EffectivePolicy,
    err: &str,
    now_secs: i64,
) {
    let cache = DIRECT_QUOTA_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let fp = DirectCacheFingerprint::from_account(account, policy);
    if let Ok(mut guard) = cache.lock() {
        match guard.get_mut(&account.id) {
            Some(existing) if existing.fingerprint == fp => {
                existing.last_attempt_at = now_secs;
                existing.last_error = Some(err.to_string());
            }
            _ => {
                guard.insert(
                    account.id.clone(),
                    DirectCacheEntry {
                        fingerprint: fp,
                        quota: None,
                        fetched_at: 0,
                        last_attempt_at: now_secs,
                        last_error: Some(err.to_string()),
                    },
                );
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn record_direct_failure_for_test(
    account: &AccountConfig,
    policy: &EffectivePolicy,
    err: &str,
    now_secs: i64,
) {
    record_direct_cache_failure(account, policy, err, now_secs);
}

#[cfg(test)]
pub(crate) fn read_direct_failure_cooldown_for_test(
    account: &AccountConfig,
    policy: &EffectivePolicy,
    now_secs: i64,
) -> Option<Option<String>> {
    read_direct_failure_cooldown(account, policy, now_secs)
}

#[cfg(test)]
pub(crate) fn seed_direct_quota_cache_for_test(
    account: &AccountConfig,
    policy: &EffectivePolicy,
    quota: AccountQuota,
    fetched_at: i64,
) {
    store_direct_cache_success(account, policy, &quota, fetched_at);
}

#[cfg(test)]
pub(crate) fn read_fresh_direct_cache_for_test(
    account: &AccountConfig,
    accent_hex: String,
    policy: &EffectivePolicy,
    now_secs: i64,
) -> Option<AccountQuota> {
    read_direct_cache(account, accent_hex, policy, now_secs, true)
}

/// 比较 L1 Kettu 与 L2 本地 CLI 两份新鲜缓存，优先采用更新鲜的一份
pub(crate) fn pick_fresher_cache(
    l1: Option<AccountQuota>,
    l2: Option<AccountQuota>,
) -> Option<AccountQuota> {
    match (l1, l2) {
        (Some(a), Some(b)) => {
            if b.synced_at > a.synced_at {
                Some(b)
            } else {
                Some(a)
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// 按代理地址缓存复用 reqwest::Client 连接池，避免每轮刷新重复初始化 TLS
fn resolve_http_client(policy: &EffectivePolicy) -> Result<Client, String> {
    let cache = HTTP_CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(existing) = guard.get(&policy.proxy_url)
    {
        return Ok(existing.clone());
    }

    let mut builder = Client::builder()
        .timeout(Duration::from_secs(12))
        .pool_max_idle_per_host(1)
        .pool_idle_timeout(Duration::from_secs(30))
        .user_agent(concat!("ringpulse/", env!("CARGO_PKG_VERSION")));

    match &policy.proxy_url {
        Some(url) => {
            let proxy = reqwest::Proxy::all(url)
                .map_err(|err| format!("代理配置无效: {}", err.without_url()))?;
            builder = builder.proxy(proxy);
        }
        None => {
            builder = builder.no_proxy();
        }
    }
    let client = builder
        .build()
        .map_err(|err| format!("构建 HTTP 客户端失败: {}", err.without_url()))?;

    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 16 {
            guard.clear();
        }
        guard.insert(policy.proxy_url.clone(), client.clone());
    }
    Ok(client)
}

/// 冷启动极速热预热：零网络 I/O 读取已有 L1/L2 本地缓存，避免首屏等待慢速远程/CLI 查询
pub fn fetch_local_cache_boot_snapshot(config: &AppConfig) -> Option<Vec<AccountQuota>> {
    let kettu_snapshot = load_kettu_agents_snapshot();
    let mut results = Vec::new();
    let mut any_cached = false;
    for account in config.accounts.iter().filter(|item| item.enabled) {
        let accent = resolve_account_accent(config, account);
        let l1 = kettu_snapshot.as_ref().and_then(|snap| {
            read_l1_kettu_cache_from_snapshot(snap, account, accent.clone(), u64::MAX / 2)
        });
        let l2 = read_l2_local_agent_cache(account, accent.clone(), u64::MAX / 2);
        if let Some(quota) = pick_fresher_cache(l1, l2) {
            any_cached = true;
            results.push(quota);
        } else {
            results.push(AccountQuota::empty(account, accent, None));
        }
    }
    any_cached.then_some(results)
}

/// 对所有启用账号执行三级降级采集（L1 Kettu -> L2 本地 Agent -> L3 过期直连兜底；单轮共享 Kettu 文件与代理快照降 I/O）
pub async fn fetch_all_accounts(config: &AppConfig, force_direct: bool) -> Vec<AccountQuota> {
    let kettu_snapshot = load_kettu_agents_snapshot().map(Arc::new);
    let kettu_proxy = read_kettu_proxy();
    let mut tasks = Vec::new();
    for account in config.accounts.iter().filter(|item| item.enabled) {
        let policy =
            resolve_effective_policy_with_kettu_proxy(config, account, kettu_proxy.as_deref());
        let accent = resolve_account_accent(config, account);
        let account = account.clone();
        let snapshot = kettu_snapshot.clone();
        tasks.push(tokio::spawn(async move {
            fetch_account_quota_with_snapshot(
                &account,
                accent,
                &policy,
                force_direct,
                snapshot.as_deref(),
            )
            .await
        }));
    }

    let mut results = Vec::with_capacity(tasks.len());
    for handle in tasks {
        if let Ok(quota) = handle.await {
            results.push(quota);
        }
    }
    results
}

/// 定向独立拉取单个订阅账号（绝不连带请求其余账号；失败时返回 Err 以保护 UI 既有有效快照）
pub async fn fetch_single_account(
    config: &AppConfig,
    account_id: &str,
) -> Result<AccountQuota, String> {
    let account = config
        .accounts
        .iter()
        .find(|item| item.id == account_id)
        .ok_or_else(|| "未找到目标订阅账号".to_string())?;
    let policy = resolve_effective_policy(config, account);
    let accent = resolve_account_accent(config, account);

    match fetch_l3_direct(account, accent.clone(), &policy).await {
        Ok(mut quota) => {
            if (quota.masked_email.is_none()
                || quota.raw_email.is_none()
                || quota.tier_badge.is_none())
                && let Some(kettu_meta) = read_l1_kettu_cache(account, accent.clone(), u64::MAX / 2)
            {
                merge_kettu_identity_fields(&mut quota, &kettu_meta);
            }
            let finished_secs = Utc::now().timestamp();
            store_direct_cache_success(account, &policy, &quota, finished_secs);
            Ok(quota)
        }
        Err(DirectFetchError::MissingToken) => {
            let l1 = read_l1_kettu_cache(account, accent.clone(), u64::MAX / 2);
            let l2 = read_l2_local_agent_cache(account, accent, u64::MAX / 2);
            if let Some(quota) = pick_fresher_cache(l1, l2) {
                return Ok(quota);
            }
            let hint = if account.provider.is_api_key_provider() {
                "请在设置中填写 API Key".to_string()
            } else {
                "暂无本地配额缓存，请先在 Kettu 中使用该账号".to_string()
            };
            Err(hint)
        }
        Err(DirectFetchError::Failed(err)) => Err(err),
    }
}

/// 统一按分类策略/单账号 `cache_ttl_secs` 控制 L1 本地快照有效期（过期后由 L2/受节流 L3 兜底，无 Token 则平滑回退旧快照）
pub fn resolve_l1_kettu_ttl_secs(_account: &AccountConfig, policy: &EffectivePolicy) -> u64 {
    policy.cache_ttl_secs.max(15)
}

pub fn merge_kettu_identity_fields(target: &mut AccountQuota, kettu_fallback: &AccountQuota) {
    if target.masked_email.is_none() {
        target.masked_email = kettu_fallback.masked_email.clone();
    }
    if target.raw_email.is_none() {
        target.raw_email = kettu_fallback.raw_email.clone();
    }
    if target.plan_label.is_none() {
        target.plan_label = kettu_fallback.plan_label.clone();
    }
    if target.plan_tier.is_none() {
        target.plan_tier = kettu_fallback.plan_tier.clone();
    }
    if target.tier_badge.is_none() {
        target.tier_badge = kettu_fallback.tier_badge.clone();
    }
}

async fn fetch_account_quota_with_snapshot(
    account: &AccountConfig,
    accent_hex: String,
    policy: &EffectivePolicy,
    force_direct: bool,
    kettu_snapshot: Option<&KettuAgentsSnapshot>,
) -> AccountQuota {
    let now_secs = Utc::now().timestamp();
    let read_l1 = |ttl_secs: u64| -> Option<AccountQuota> {
        kettu_snapshot.and_then(|snap| {
            read_l1_kettu_cache_from_snapshot(snap, account, accent_hex.clone(), ttl_secs)
        })
    };

    let hydrate_direct_identity = |mut quota: AccountQuota| -> AccountQuota {
        if (quota.masked_email.is_none() || quota.raw_email.is_none() || quota.tier_badge.is_none())
            && let Some(kettu_meta) = read_l1(u64::MAX / 2)
        {
            merge_kettu_identity_fields(&mut quota, &kettu_meta);
        }
        quota
    };

    if !force_direct {
        // 1. 同时读取未过期的 L1 Kettu、L2 本地 CLI 与内存直连缓存，按 synced_at 择更新鲜的一份
        //    （防止刚完成的手动/L3 直连快照被长 TTL 内的旧 L1/L2 缓存倒退覆盖，进而误触满血重置通知）
        let l1_ttl = resolve_l1_kettu_ttl_secs(account, policy);
        let fresh_l1 = read_l1(l1_ttl);
        let fresh_l2 =
            read_l2_local_agent_cache(account, accent_hex.clone(), policy.cache_ttl_secs.max(15));
        let local_fresh = pick_fresher_cache(fresh_l1, fresh_l2);
        let fresh_direct = read_direct_cache(account, accent_hex.clone(), policy, now_secs, true)
            .map(hydrate_direct_identity);
        if let Some(freshest) = pick_fresher_cache(local_fresh, fresh_direct) {
            return freshest;
        }

        // 2. 若上次后台直连刚失败处于冷却期，在旧本地缓存与旧直连缓存中择更新鲜者返回，绝不倒退覆盖或轰炸故障接口
        if let Some(last_err) = read_direct_failure_cooldown(account, policy, now_secs) {
            let stale_local = pick_fresher_cache(
                read_l1(u64::MAX / 2),
                read_l2_local_agent_cache(account, accent_hex.clone(), u64::MAX / 2),
            );
            let stale_direct =
                read_direct_cache(account, accent_hex.clone(), policy, now_secs, false)
                    .map(hydrate_direct_identity);
            if let Some(stale) = pick_fresher_cache(stale_local, stale_direct) {
                return stale;
            }
            return AccountQuota::empty(account, accent_hex, last_err);
        }
    }

    match fetch_l3_direct(account, accent_hex.clone(), policy).await {
        Ok(quota) => {
            let quota = hydrate_direct_identity(quota);
            let finished_secs = Utc::now().timestamp();
            store_direct_cache_success(account, policy, &quota, finished_secs);
            quota
        }
        Err(DirectFetchError::MissingToken) => {
            let stale_local = pick_fresher_cache(
                read_l1(u64::MAX / 2),
                read_l2_local_agent_cache(account, accent_hex.clone(), u64::MAX / 2),
            );
            if let Some(stale) = stale_local {
                return stale;
            }
            let hint = if account.provider.is_api_key_provider() {
                "请在设置中填写 API Key".to_string()
            } else {
                "暂无本地配额缓存，请先在 Kettu 中使用该账号".to_string()
            };
            AccountQuota::empty(account, accent_hex, Some(hint))
        }
        Err(DirectFetchError::Failed(err)) => {
            let finished_secs = Utc::now().timestamp();
            record_direct_cache_failure(account, policy, &err, finished_secs);
            let stale_local = pick_fresher_cache(
                read_l1(u64::MAX / 2),
                read_l2_local_agent_cache(account, accent_hex.clone(), u64::MAX / 2),
            );
            let stale_direct =
                read_direct_cache(account, accent_hex.clone(), policy, finished_secs, false)
                    .map(hydrate_direct_identity);
            if let Some(mut stale) = pick_fresher_cache(stale_local, stale_direct) {
                stale.error = Some(format!("接口刷新失败，展示上次缓存: {err}"));
                return stale;
            }
            AccountQuota::empty(account, accent_hex, Some(err))
        }
    }
}

enum DirectFetchError {
    MissingToken,
    Failed(String),
}

async fn fetch_l3_direct(
    account: &AccountConfig,
    accent_hex: String,
    policy: &EffectivePolicy,
) -> Result<AccountQuota, DirectFetchError> {
    let has_custom_endpoint = account
        .custom_endpoint
        .as_deref()
        .is_some_and(|val| !val.trim().is_empty());
    if matches!(account.provider, ProviderKind::Antigravity) && !has_custom_endpoint {
        return fetch_antigravity_via_cli(account, accent_hex, policy).await;
    }

    let auth = read_local_agent_auth(account).ok_or(DirectFetchError::MissingToken)?;
    let client = resolve_http_client(policy).map_err(DirectFetchError::Failed)?;

    let endpoint = account
        .custom_endpoint
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| resolve_default_endpoint(account.provider).to_string());

    let mut request = client.get(&endpoint).bearer_auth(&auth.token);
    if matches!(account.provider, ProviderKind::ClaudeCode) {
        request = request.header("anthropic-beta", "oauth-2025-04-20");
    }
    if matches!(account.provider, ProviderKind::Codex)
        && let Some(account_id) = auth.account_id.as_deref()
    {
        request = request.header("ChatGPT-Account-Id", account_id);
    }

    let response = request
        .send()
        .await
        .map_err(|err| DirectFetchError::Failed(format!("网络请求失败: {}", err.without_url())))?;
    let status = response.status();
    if !status.is_success() {
        return Err(DirectFetchError::Failed(format!(
            "接口返回 HTTP {}",
            status.as_u16()
        )));
    }

    let json: Value = response.json().await.map_err(|err| {
        DirectFetchError::Failed(format!("响应 JSON 解析失败: {}", err.without_url()))
    })?;

    let (pool, plan_label) = parse_provider_response(account.provider, &json).ok_or_else(|| {
        DirectFetchError::Failed("接口响应中未找到可识别的周期配额字段".to_string())
    })?;

    let now_secs = Utc::now().timestamp();
    let mut pools = vec![pool];
    normalize_expired_pools(&mut pools, now_secs);
    let mut quota = AccountQuota::empty(account, accent_hex.clone(), None);
    let detected_tier = build_tier_badge(plan_label.as_deref(), None);
    quota.plan_label = plan_label;
    quota.pools = pools;
    quota.source = DataSourceTier::DirectApi;
    quota.via_proxy = policy.proxy_url.is_some();
    quota.synced_at = now_secs;
    quota.apply_account_metadata(account, accent_hex, detected_tier);
    Ok(quota)
}

pub fn resolve_default_endpoint(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::Codex => "https://chatgpt.com/backend-api/wham/usage",
        ProviderKind::Antigravity => {
            "https://cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels"
        }
        ProviderKind::ClaudeCode => "https://api.anthropic.com/api/oauth/usage",
        ProviderKind::OpenCodeGo => "https://opencode.ai/api/usage",
        ProviderKind::ZhipuCn => "https://open.bigmodel.cn/api/monitor/usage/quota/limit",
        ProviderKind::ZaiGlobal => "https://api.z.ai/api/monitor/usage/quota/limit",
        ProviderKind::KimiCn | ProviderKind::KimiGlobal => "https://api.kimi.com/coding/v1/usages",
        ProviderKind::MiniMaxCn => {
            "https://www.minimaxi.com/v1/api/openplatform/coding_plan/remains"
        }
        ProviderKind::MiniMaxGlobal => {
            "https://api.minimax.io/v1/api/openplatform/coding_plan/remains"
        }
    }
}

fn parse_provider_response(
    provider: ProviderKind,
    json: &Value,
) -> Option<(QuotaPool, Option<String>)> {
    match provider {
        ProviderKind::ZhipuCn | ProviderKind::ZaiGlobal => parse_zhipu_like(json),
        ProviderKind::MiniMaxCn | ProviderKind::MiniMaxGlobal => parse_minimax(json),
        ProviderKind::KimiCn | ProviderKind::KimiGlobal => parse_kimi(json),
        ProviderKind::Codex
        | ProviderKind::ClaudeCode
        | ProviderKind::OpenCodeGo
        | ProviderKind::Antigravity => parse_generic_quota_json(json),
    }
}

pub(crate) fn parse_zhipu_like(json: &Value) -> Option<(QuotaPool, Option<String>)> {
    let limits = json
        .pointer("/data/limits")
        .or_else(|| json.get("limits"))
        .and_then(Value::as_array)?;

    let level = json
        .pointer("/data/level")
        .or_else(|| json.get("level"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .map(|raw_level| {
            let mut chars = raw_level.chars();
            match chars.next() {
                Some(first) => {
                    format!(
                        "Coding {}{}",
                        first.to_ascii_uppercase(),
                        chars.as_str().to_ascii_lowercase()
                    )
                }
                None => "Coding Plan".into(),
            }
        })
        .unwrap_or_else(|| "Coding Plan".into());

    let mut short_window: Option<QuotaWindow> = None;
    let mut long_window: Option<QuotaWindow> = None;

    for item in limits {
        let total_count = item
            .get("usage")
            .or_else(|| item.get("limit"))
            .and_then(Value::as_f64);
        let remaining_count = item.get("remaining").and_then(Value::as_f64);
        let used_count = item
            .get("currentValue")
            .and_then(Value::as_f64)
            .or_else(|| match (total_count, remaining_count) {
                (Some(total), Some(remain)) => Some((total - remain).max(0.0)),
                _ => None,
            });

        let Some(used_pct) = (match (used_count, total_count) {
            (Some(used), Some(total)) if total > 0.0 => Some(((used / total) * 100.0) as f32),
            _ => item
                .get("percentage")
                .or_else(|| item.get("usedPercent"))
                .and_then(Value::as_f64)
                .map(|value| value as f32),
        }) else {
            continue;
        };

        let unit_code = item.get("unit").and_then(Value::as_u64);
        let amount = item.get("number").and_then(Value::as_u64).unwrap_or(1);
        let (label, is_long) = match unit_code {
            Some(3) => (format!("{amount}h"), false),
            Some(5) => (format!("{amount}d"), amount >= 7),
            Some(6) => (
                if amount == 1 {
                    "7d".to_string()
                } else {
                    format!("{amount} 周")
                },
                true,
            ),
            Some(7) => ("月度".to_string(), true),
            _ => {
                let raw = item
                    .get("name")
                    .or_else(|| item.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("周期配额");
                let clean = match raw {
                    "CREDIT_LIMIT" => "积分周期",
                    "TOKENS_LIMIT" => "Token 周期",
                    "TIME_LIMIT" => "次数周期",
                    other => other,
                };
                (clean.to_string(), false)
            }
        };

        let unit_text = match item.get("type").and_then(Value::as_str) {
            Some("CREDIT_LIMIT") => Some("积分".to_string()),
            Some("TOKENS_LIMIT") => Some("Tokens".to_string()),
            _ => Some("次".to_string()),
        };

        let reset_at = item
            .get("nextResetTime")
            .or_else(|| item.get("resetTime"))
            .and_then(parse_reset_timestamp);

        let quota_window = QuotaWindow {
            label,
            used_pct: used_pct.clamp(0.0, 100.0),
            used_count,
            total_count,
            unit: unit_text,
            reset_at,
            reset_elapsed_in_cache: false,
        };

        if is_long && long_window.is_none() {
            long_window = Some(quota_window);
        } else if short_window.is_none() {
            short_window = Some(quota_window);
        } else if long_window.is_none() {
            long_window = Some(quota_window);
        }
    }

    if short_window.is_none() && long_window.is_none() {
        return None;
    }
    Some((
        QuotaPool {
            pool_name: None,
            short_window,
            long_window,
        },
        Some(level),
    ))
}

fn parse_minimax(json: &Value) -> Option<(QuotaPool, Option<String>)> {
    let remains_list = json
        .get("model_remains")
        .or_else(|| json.pointer("/data/model_remains"))
        .and_then(Value::as_array)?;
    let first = remains_list.first()?;
    let total = first
        .get("current_interval_total_count")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let remain = first
        .get("current_interval_usage_count")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if total <= 0.0 {
        return parse_generic_quota_json(json);
    }
    let used = (total - remain).clamp(0.0, total);
    let short_window = QuotaWindow {
        label: "5h".into(),
        used_pct: ((used / total) * 100.0).clamp(0.0, 100.0) as f32,
        used_count: Some(used),
        total_count: Some(total),
        unit: Some("次".into()),
        reset_at: first.get("end_time").and_then(parse_reset_timestamp),
        reset_elapsed_in_cache: false,
    };
    Some((
        QuotaPool {
            pool_name: None,
            short_window: Some(short_window),
            long_window: None,
        },
        Some("Coding Plan".into()),
    ))
}

fn parse_kimi(json: &Value) -> Option<(QuotaPool, Option<String>)> {
    if let Some(usage) = json.get("usage").or_else(|| json.pointer("/data/usage")) {
        let used = usage.get("used").and_then(Value::as_f64).unwrap_or(0.0);
        let limit = usage.get("limit").and_then(Value::as_f64).unwrap_or(0.0);
        if limit > 0.0 {
            let short_window = QuotaWindow {
                label: "周期配额".into(),
                used_pct: ((used / limit) * 100.0).clamp(0.0, 100.0) as f32,
                used_count: Some(used),
                total_count: Some(limit),
                unit: Some("次".into()),
                reset_at: usage
                    .get("resetTime")
                    .or_else(|| usage.get("reset_at"))
                    .and_then(parse_reset_timestamp),
                reset_elapsed_in_cache: false,
            };
            let long_window = json
                .get("limits")
                .and_then(Value::as_array)
                .and_then(|list| list.first())
                .and_then(|item| {
                    parse_generic_quota_json(item).and_then(|(pool, _)| pool.short_window)
                });
            return Some((
                QuotaPool {
                    pool_name: None,
                    short_window: Some(short_window),
                    long_window,
                },
                Some("Kimi Coding".into()),
            ));
        }
    }
    parse_generic_quota_json(json)
}

/// 判定调用 `agy usage --json` 时是否应启用文件级 OAuth 令牌隔离（`AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`）：
/// - 命名隔离实例（`instance_key` 含 `~`，如 `antigravity~11` / `antigravity~ros`）：强制开启，
///   避免 `agy.exe` 默认读取全局 Windows 凭据管理器导致所有 Antigravity 账号串读成默认主号；
/// - 默认实例（无 `~`）：若其 `profile_dir/.gemini/antigravity-cli/antigravity-oauth-token` 存在则开启文件隔离，
///   否则显式移除该环境变量以正常读取系统凭据管理器中的默认主号。
pub(crate) fn should_force_agy_file_token_storage(
    account: &AccountConfig,
    profile_dir: &std::path::Path,
) -> bool {
    let is_isolated_instance = account
        .instance_key
        .as_deref()
        .is_some_and(|key| key.contains('~'));
    if is_isolated_instance {
        return true;
    }
    profile_dir
        .join(".gemini")
        .join("antigravity-cli")
        .join("antigravity-oauth-token")
        .is_file()
}

fn resolve_agy_cli_path() -> Option<PathBuf> {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let default_exe = local_app_data.join("agy").join("bin").join("agy.exe");
        if default_exe.is_file() {
            return Some(default_exe);
        }
    }
    Some(PathBuf::from("agy"))
}

/// 静默调用官方 `agy usage --json` 主动查询 Antigravity 双池实时额度（支持多实例隔离、代理注入与 15s 超时强杀）
async fn fetch_antigravity_via_cli(
    account: &AccountConfig,
    accent_hex: String,
    policy: &EffectivePolicy,
) -> Result<AccountQuota, DirectFetchError> {
    let exe = resolve_agy_cli_path().ok_or(DirectFetchError::MissingToken)?;
    let profile_dir = resolve_agent_home_dirs(account)
        .into_iter()
        .find(|dir| dir.is_dir())
        .ok_or(DirectFetchError::MissingToken)?;
    let force_file_token_storage = should_force_agy_file_token_storage(account, &profile_dir);
    let proxy_url = policy.proxy_url.clone();

    let raw_json = tokio::task::spawn_blocking(move || -> Result<Value, DirectFetchError> {
        let mut cmd = Command::new(&exe);
        cmd.args(["usage", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("USERPROFILE", &profile_dir)
            .env("HOME", &profile_dir);

        if force_file_token_storage {
            cmd.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
        } else {
            cmd.env_remove("AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
        }

        if let Some(proxy) = proxy_url.as_deref() {
            for key in [
                "HTTPS_PROXY",
                "HTTP_PROXY",
                "ALL_PROXY",
                "https_proxy",
                "http_proxy",
                "all_proxy",
            ] {
                cmd.env(key, proxy);
            }
        } else {
            for key in [
                "HTTPS_PROXY",
                "HTTP_PROXY",
                "ALL_PROXY",
                "https_proxy",
                "http_proxy",
                "all_proxy",
            ] {
                cmd.env_remove(key);
            }
        }

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                DirectFetchError::MissingToken
            } else {
                DirectFetchError::Failed(format!("启动 agy CLI 失败: {err}"))
            }
        })?;

        // 并发排空 stdout/stderr 管道，彻底杜绝 Windows 4KB 管道写满引发的双向死锁
        let stdout_handle = child.stdout.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });
        let stderr_handle = child.stderr.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                buf
            })
        });

        let deadline = Instant::now() + Duration::from_secs(15);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(80));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    // 超时强杀后不再阻塞 join() 管道读取线程，防止衍生子进程继承管道写端导致后台轮询永久挂起
                    drop(stdout_handle);
                    drop(stderr_handle);
                    return Err(DirectFetchError::Failed("agy 查询超时 (15s)".to_string()));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    drop(stdout_handle);
                    drop(stderr_handle);
                    return Err(DirectFetchError::Failed(format!("agy 进程状态异常: {err}")));
                }
            }
        };

        let stdout_bytes = stdout_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stderr_bytes = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let stdout_text = String::from_utf8_lossy(&stdout_bytes);
        let stderr_text = String::from_utf8_lossy(&stderr_bytes);
        let trimmed = stdout_text.trim();
        if trimmed.contains("Please sign in") || stderr_text.contains("Please sign in") {
            return Err(DirectFetchError::MissingToken);
        }
        if !status.success() || trimmed.is_empty() {
            let detail = stderr_text
                .lines()
                .chain(stdout_text.lines())
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("无输出");
            let short_detail: String = detail.chars().take(120).collect();
            return Err(DirectFetchError::Failed(format!(
                "agy 查询失败: {short_detail}"
            )));
        }
        serde_json::from_str::<Value>(trimmed)
            .map_err(|err| DirectFetchError::Failed(format!("agy JSON 解析失败: {err}")))
    })
    .await
    .map_err(|err| DirectFetchError::Failed(format!("agy 任务异常: {err}")))??;

    let mut pools = parse_agy_usage_json(&raw_json)
        .ok_or_else(|| DirectFetchError::Failed("agy 响应中未找到有效额度池".to_string()))?;
    let now_secs = Utc::now().timestamp();
    normalize_expired_pools(&mut pools, now_secs);

    let mut quota = AccountQuota::empty(account, accent_hex.clone(), None);
    quota.pools = pools;
    quota.source = DataSourceTier::DirectApi;
    quota.via_proxy = policy.proxy_url.is_some();
    quota.synced_at = now_secs;
    quota.apply_account_metadata(account, accent_hex, None);
    Ok(quota)
}

/// 解析官方 `agy usage --json` 响应，聚合为标准排序的 `Gemini` / `Claude & GPT` 双池结构
pub(crate) fn parse_agy_usage_json(json: &Value) -> Option<Vec<QuotaPool>> {
    if let Some(status) = json.get("status").and_then(Value::as_str)
        && !status.eq_ignore_ascii_case("SUCCESS")
    {
        return None;
    }
    let groups = json
        .pointer("/command/data/groups")
        .and_then(Value::as_array)?;
    let mut ordered_names: Vec<Option<String>> = Vec::with_capacity(groups.len());
    let mut pools_map: HashMap<Option<String>, QuotaPool> = HashMap::new();

    for group in groups {
        let raw_name = group.get("name").and_then(Value::as_str).unwrap_or("");
        let lower_name = raw_name.to_ascii_lowercase();
        let pool_name = if lower_name.contains("gemini") {
            Some("Gemini".to_string())
        } else if lower_name.contains("claude") || lower_name.contains("gpt") {
            Some("Claude & GPT".to_string())
        } else if !raw_name.trim().is_empty() {
            Some(raw_name.trim().to_string())
        } else {
            None
        };

        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };

        for bucket in buckets {
            let Some(rem_frac) = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let used_pct = ((1.0 - rem_frac.clamp(0.0, 1.0)) * 100.0) as f32;
            let reset_at = bucket.get("reset_time").and_then(parse_reset_timestamp);

            let win_tag = bucket
                .get("window")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_short = win_tag.contains("5h") || win_tag.contains("five");
            let is_long = win_tag.contains("week") || win_tag.contains("7d");
            let label = if is_short {
                "5h".to_string()
            } else if is_long {
                "7d".to_string()
            } else {
                bucket
                    .get("window")
                    .and_then(Value::as_str)
                    .filter(|val| !val.trim().is_empty())
                    .unwrap_or("周期配额")
                    .to_string()
            };

            let win = QuotaWindow {
                label,
                used_pct: used_pct.clamp(0.0, 100.0),
                used_count: None,
                total_count: None,
                unit: None,
                reset_at,
                reset_elapsed_in_cache: false,
            };

            if !pools_map.contains_key(&pool_name) {
                ordered_names.push(pool_name.clone());
                pools_map.insert(
                    pool_name.clone(),
                    QuotaPool {
                        pool_name: pool_name.clone(),
                        short_window: None,
                        long_window: None,
                    },
                );
            }
            if let Some(pool) = pools_map.get_mut(&pool_name) {
                if is_short {
                    pool.short_window = Some(win);
                } else if is_long {
                    pool.long_window = Some(win);
                } else if pool.short_window.is_none() {
                    pool.short_window = Some(win);
                } else {
                    pool.long_window = Some(win);
                }
            }
        }
    }

    if pools_map.is_empty() {
        return None;
    }
    ordered_names.sort_by_key(|name| match name.as_deref() {
        Some("Gemini") => 0,
        Some("Claude & GPT") => 1,
        None => 2,
        _ => 3,
    });
    let pools: Vec<QuotaPool> = ordered_names
        .into_iter()
        .filter_map(|name| pools_map.remove(&name))
        .collect();
    (!pools.is_empty()).then_some(pools)
}
