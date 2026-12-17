use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::Utc;
use reqwest::Client;
use serde_json::Value;

use crate::data::cache::{
    KettuAgentsSnapshot, build_tier_badge, load_kettu_agents_snapshot, normalize_expired_pools,
    normalize_unix_secs, parse_generic_quota_json, read_l1_kettu_cache,
    read_l1_kettu_cache_from_snapshot, read_l2_local_agent_cache, read_local_agent_token,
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
            let proxy = reqwest::Proxy::all(url).map_err(|err| format!("代理配置无效: {err}"))?;
            builder = builder.proxy(proxy);
        }
        None => {
            builder = builder.no_proxy();
        }
    }
    let client = builder
        .build()
        .map_err(|err| format!("构建 HTTP 客户端失败: {err}"))?;

    if let Ok(mut guard) = cache.lock() {
        guard.insert(policy.proxy_url.clone(), client.clone());
    }
    Ok(client)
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
            Ok(quota)
        }
        Err(DirectFetchError::MissingToken) => {
            if let Some(quota) = read_l1_kettu_cache(account, accent.clone(), u64::MAX / 2) {
                return Ok(quota);
            }
            if let Some(quota) = read_l2_local_agent_cache(account, accent, u64::MAX / 2) {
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

pub fn resolve_l1_kettu_ttl_secs(account: &AccountConfig, policy: &EffectivePolicy) -> u64 {
    if account.provider.is_api_key_provider() {
        policy.cache_ttl_secs
    } else {
        // 本地 OAuth 订阅由 Kettu 对话刷新 observed_at，常规轮询只要有非空池即直接复用，不因短 TTL 无故穿透远程接口
        u64::MAX / 2
    }
}

pub fn merge_kettu_identity_fields(target: &mut AccountQuota, kettu_fallback: &AccountQuota) {
    if target.masked_email.is_none() {
        target.masked_email = kettu_fallback.masked_email.clone();
    }
    if target.raw_email.is_none() {
        target.raw_email = kettu_fallback.raw_email.clone();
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
    let read_l1 = |ttl_secs: u64| -> Option<AccountQuota> {
        kettu_snapshot.and_then(|snap| {
            read_l1_kettu_cache_from_snapshot(snap, account, accent_hex.clone(), ttl_secs)
        })
    };

    if !force_direct {
        let l1_ttl = resolve_l1_kettu_ttl_secs(account, policy);
        if let Some(quota) = read_l1(l1_ttl) {
            return quota;
        }
        if let Some(quota) =
            read_l2_local_agent_cache(account, accent_hex.clone(), policy.cache_ttl_secs)
        {
            return quota;
        }
    }

    match fetch_l3_direct(account, accent_hex.clone(), policy).await {
        Ok(mut quota) => {
            if (quota.masked_email.is_none()
                || quota.raw_email.is_none()
                || quota.tier_badge.is_none())
                && let Some(kettu_meta) = read_l1(u64::MAX / 2)
            {
                merge_kettu_identity_fields(&mut quota, &kettu_meta);
            }
            quota
        }
        Err(DirectFetchError::MissingToken) => {
            if let Some(stale) = read_l1(u64::MAX / 2) {
                return stale;
            }
            if let Some(stale_l2) =
                read_l2_local_agent_cache(account, accent_hex.clone(), u64::MAX / 2)
            {
                return stale_l2;
            }
            let hint = if account.provider.is_api_key_provider() {
                "请在设置中填写 API Key".to_string()
            } else {
                "暂无本地配额缓存，请先在 Kettu 中使用该账号".to_string()
            };
            AccountQuota::empty(account, accent_hex, Some(hint))
        }
        Err(DirectFetchError::Failed(err)) => {
            if let Some(mut stale) = read_l1(u64::MAX / 2) {
                stale.error = Some(format!("接口刷新失败，展示本地缓存: {err}"));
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
    let token = read_local_agent_token(account).ok_or(DirectFetchError::MissingToken)?;
    let client = resolve_http_client(policy).map_err(DirectFetchError::Failed)?;

    let endpoint = account
        .custom_endpoint
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| resolve_default_endpoint(account.provider).to_string());

    let mut request = client.get(&endpoint).bearer_auth(&token);
    if matches!(account.provider, ProviderKind::ClaudeCode) {
        request = request.header("anthropic-beta", "oauth-2025-04-20");
    }

    let response = request
        .send()
        .await
        .map_err(|err| DirectFetchError::Failed(format!("网络请求失败: {err}")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(DirectFetchError::Failed(format!(
            "接口返回 HTTP {}",
            status.as_u16()
        )));
    }

    let json: Value = response
        .json()
        .await
        .map_err(|err| DirectFetchError::Failed(format!("响应 JSON 解析失败: {err}")))?;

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

        let used_pct = match (used_count, total_count) {
            (Some(used), Some(total)) if total > 0.0 => ((used / total) * 100.0) as f32,
            _ => item
                .get("percentage")
                .or_else(|| item.get("usedPercent"))
                .and_then(Value::as_f64)
                .map(|value| value as f32)?,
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
            .and_then(Value::as_i64)
            .map(normalize_unix_secs);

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
        reset_at: first
            .get("end_time")
            .and_then(Value::as_i64)
            .map(normalize_unix_secs),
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
                    .and_then(Value::as_i64)
                    .map(normalize_unix_secs),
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
