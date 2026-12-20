use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;

use chrono::Utc;
use serde::Deserialize;

pub use crate::data::local_cache::{
    parse_generic_quota_json, read_l2_local_agent_cache, read_local_agent_auth,
    resolve_agent_home_dirs,
};

use crate::data::model::{
    AccountConfig, AccountQuota, DataSourceTier, ProviderKind, QuotaPool, QuotaWindow,
};

pub fn normalize_unix_secs(timestamp: i64) -> i64 {
    if timestamp > 10_000_000_000 {
        timestamp / 1000
    } else {
        timestamp
    }
}

/// 统一解析上游重置时间戳：过滤 `<= 0` 哨兵值，自动兼容秒/毫秒整型与 RFC3339 字符串
pub fn parse_reset_timestamp(value: &serde_json::Value) -> Option<i64> {
    if let Some(raw) = value.as_i64() {
        return (raw > 0).then(|| normalize_unix_secs(raw));
    }
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map(|parsed| parsed.timestamp())
        .filter(|&secs| secs > 0)
}

pub fn kettu_agents_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| {
        PathBuf::from(dir)
            .join("Kettu")
            .join("state")
            .join("agents.json")
    })
}

#[derive(Debug, Deserialize)]
struct KettuAgentsFile {
    #[serde(default)]
    agents: BTreeMap<String, KettuAgentEntry>,
}

#[derive(Debug, Deserialize)]
struct KettuAgentEntry {
    account: Option<KettuAccountInfo>,
    #[serde(default)]
    limits: Vec<KettuLimitItem>,
}

#[derive(Debug, Deserialize)]
struct KettuAccountInfo {
    label: Option<String>,
    tier: Option<String>,
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KettuLimitItem {
    window: Option<String>,
    label: Option<String>,
    used_percent: Option<f32>,
    resets_at: Option<i64>,
    observed_at: Option<i64>,
    state: Option<String>,
}

#[derive(Debug)]
pub struct KettuAgentsSnapshot {
    file: KettuAgentsFile,
    file_mtime_secs: i64,
}

fn read_kettu_agents_file_with_mtime() -> Option<(KettuAgentsFile, i64)> {
    let path = kettu_agents_path()?;
    let mtime_secs = fs::metadata(&path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0);
    let raw = fs::read_to_string(&path).ok()?;
    let parsed = serde_json::from_str(&raw).ok()?;
    Some((parsed, mtime_secs))
}

fn read_kettu_agents_file() -> Option<KettuAgentsFile> {
    read_kettu_agents_file_with_mtime().map(|(file, _)| file)
}

/// 批量刷新专用：单轮轮询仅读取并反序列化一次 `%APPDATA%\Kettu\state\agents.json`
pub fn load_kettu_agents_snapshot() -> Option<KettuAgentsSnapshot> {
    read_kettu_agents_file_with_mtime().map(|(file, file_mtime_secs)| KettuAgentsSnapshot {
        file,
        file_mtime_secs,
    })
}

pub fn read_kettu_agent_summary() -> HashMap<String, (Option<String>, bool)> {
    let mut summary = HashMap::new();
    let Some(parsed) = read_kettu_agents_file() else {
        return summary;
    };
    for (key, entry) in parsed.agents {
        let label = entry.account.and_then(|account| account.label);
        summary.insert(key, (label, !entry.limits.is_empty()));
    }
    summary
}

/// 脱敏邮箱：前缀保留 3 字符 + *** + 末尾 2 字符 + @域名
pub fn mask_email(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return trimmed.to_string();
    };
    let chars: Vec<char> = local.chars().collect();
    if chars.len() <= 2 {
        let head: String = chars.iter().take(1).collect();
        format!("{head}***@{domain}")
    } else if chars.len() <= 5 {
        let head: String = chars.iter().take(2).collect();
        format!("{head}***@{domain}")
    } else {
        let head: String = chars.iter().take(3).collect();
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("{head}***{tail}@{domain}")
    }
}

/// 脱敏 API Key：仅保留前后数位，绝不向界面或 Tooltip 暴露完整密钥
pub fn mask_api_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        "***".to_string()
    } else if chars.len() <= 10 {
        let head: String = chars.iter().take(2).collect();
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("{head}***{tail}")
    } else {
        let head: String = chars.iter().take(4).collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}***{tail}")
    }
}

pub fn build_tier_badge(label: Option<&str>, tier: Option<&str>) -> Option<String> {
    let lower = label.unwrap_or("").trim().to_ascii_lowercase();
    let tier_text = tier.unwrap_or("").trim();
    let base = if lower.contains("ultra") {
        Some("Ultra")
    } else if lower.contains("max") {
        Some("MAX")
    } else if lower.contains("pro") {
        Some("Pro")
    } else if lower.contains("plus") {
        Some("Plus")
    } else if lower.contains("lite") {
        Some("Lite")
    } else if lower.contains("team") {
        Some("Team")
    } else if lower.contains("enterprise") {
        Some("Enterprise")
    } else if lower.contains("coding") {
        Some("Coding Plan")
    } else {
        None
    };
    match (base, (!tier_text.is_empty()).then_some(tier_text)) {
        (Some(base_tier), Some(extra)) if !base_tier.eq_ignore_ascii_case(extra) => {
            Some(format!("{base_tier} {extra}"))
        }
        (Some(base_tier), _) => Some(base_tier.to_string()),
        (None, Some(extra)) => Some(extra.to_string()),
        (None, None) => None,
    }
}

pub fn discover_kettu_accounts() -> Vec<AccountConfig> {
    let Some(parsed) = read_kettu_agents_file() else {
        return Vec::new();
    };
    let mut discovered = Vec::new();
    for (key, entry) in parsed.agents {
        let account_label = entry.account.as_ref().and_then(|acc| acc.label.as_deref());
        let Some(provider) = map_kettu_key_to_provider(&key, account_label) else {
            continue;
        };
        if entry.limits.is_empty() && entry.account.is_none() {
            continue;
        }
        discovered.push(AccountConfig {
            id: format!("kettu-{}", key.replace('~', "-")),
            name: provider.display_name().to_string(),
            provider,
            enabled: !entry.limits.is_empty(),
            instance_key: Some(key),
            ..AccountConfig::new_blank(0)
        });
    }
    discovered
}

fn map_kettu_key_to_provider(key: &str, account_label: Option<&str>) -> Option<ProviderKind> {
    let base = key.split('~').next().unwrap_or(key).to_ascii_lowercase();
    let label_lower = account_label.unwrap_or("").to_ascii_lowercase();
    match base.as_str() {
        "codex" => Some(ProviderKind::Codex),
        "antigravity" => Some(ProviderKind::Antigravity),
        "claude" | "claude-code" | "claudecode" => Some(ProviderKind::ClaudeCode),
        "opencode" | "opencode-go" => Some(ProviderKind::OpenCodeGo),
        "glm" | "zhipu" => Some(if label_lower.contains("z.ai") {
            ProviderKind::ZaiGlobal
        } else {
            ProviderKind::ZhipuCn
        }),
        "zai" => Some(ProviderKind::ZaiGlobal),
        "kimi" => Some(ProviderKind::KimiCn),
        "minimax" => Some(ProviderKind::MiniMaxCn),
        _ => None,
    }
}

/// 将缓存池中 reset_at <= now_secs 的过期窗口纠偏为满血待调用态
pub fn normalize_expired_pools(pools: &mut [QuotaPool], now_secs: i64) {
    for pool in pools {
        if let Some(short_win) = pool.short_window.as_mut() {
            short_win.normalize_expired_reset(now_secs);
        }
        if let Some(long_win) = pool.long_window.as_mut() {
            long_win.normalize_expired_reset(now_secs);
        }
    }
}

/// 一级缓存（基于预加载快照，零重复磁盘读取与 JSON 反序列化）
pub fn read_l1_kettu_cache_from_snapshot(
    snapshot: &KettuAgentsSnapshot,
    account: &AccountConfig,
    accent_hex: String,
    cache_ttl_secs: u64,
) -> Option<AccountQuota> {
    let parsed = &snapshot.file;
    let key = account
        .instance_key
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| account.provider.default_kettu_key())?;

    let entry = parsed.agents.get(key)?;
    if entry.limits.is_empty() {
        return None;
    }

    let now_secs = Utc::now().timestamp();
    let newest_observed_secs = entry
        .limits
        .iter()
        .filter_map(|item| {
            item.observed_at
                .filter(|&ts| ts > 0)
                .map(normalize_unix_secs)
        })
        .max()
        .unwrap_or(snapshot.file_mtime_secs);
    let ignore_ttl = cache_ttl_secs >= u64::MAX / 4;
    if !ignore_ttl {
        let age = now_secs - newest_observed_secs;
        if age < -30 || age > cache_ttl_secs as i64 {
            return None;
        }
    }

    let mut pools = group_limits_into_pools(&entry.limits);
    if pools.is_empty() {
        return None;
    }
    normalize_expired_pools(&mut pools, now_secs);

    let plan_label = entry.account.as_ref().and_then(|info| info.label.clone());
    let plan_tier = entry
        .account
        .as_ref()
        .and_then(|info| info.tier.clone())
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty());
    let detected_tier = build_tier_badge(plan_label.as_deref(), plan_tier.as_deref());
    let raw_email = entry
        .account
        .as_ref()
        .and_then(|info| info.email.clone())
        .filter(|email| !email.trim().is_empty());
    let masked_email = raw_email.as_deref().map(mask_email);

    let mut quota = AccountQuota::empty(account, accent_hex.clone(), None);
    quota.plan_label = plan_label;
    quota.plan_tier = plan_tier;
    quota.masked_email = masked_email;
    quota.raw_email = raw_email;
    quota.pools = pools;
    quota.source = DataSourceTier::KettuCache;
    quota.via_proxy = false;
    quota.synced_at = newest_observed_secs;
    quota.apply_account_metadata(account, accent_hex, detected_tier);
    Some(quota)
}

/// 一级缓存：读取 Kettu `agents.json`（完整提取多模型池、脱敏邮箱与自动过期重置纠偏）
pub fn read_l1_kettu_cache(
    account: &AccountConfig,
    accent_hex: String,
    cache_ttl_secs: u64,
) -> Option<AccountQuota> {
    let snapshot = load_kettu_agents_snapshot()?;
    read_l1_kettu_cache_from_snapshot(&snapshot, account, accent_hex, cache_ttl_secs)
}

fn group_limits_into_pools(limits: &[KettuLimitItem]) -> Vec<QuotaPool> {
    let mut ordered_names: Vec<Option<String>> = Vec::new();
    let mut pools_map: HashMap<Option<String>, QuotaPool> = HashMap::new();

    for item in limits {
        let raw_window = item.window.as_deref().unwrap_or("");
        let raw_label = item.label.as_deref().unwrap_or("");
        let combined = format!("{raw_window} {raw_label}").to_ascii_lowercase();

        let pool_name = if combined.contains("gemini") {
            Some("Gemini".to_string())
        } else if combined.contains("claude") || combined.contains("gpt") {
            Some("Claude & GPT".to_string())
        } else {
            None
        };

        let is_short = combined.contains("five_hour")
            || combined.contains("5-hour")
            || combined.contains("5 小时")
            || combined.contains("5h")
            || combined.contains("daily");
        let is_long = combined.contains("seven_day")
            || combined.contains("weekly")
            || combined.contains("每周")
            || combined.contains("7d")
            || combined.contains("month");

        let window_label = if is_short {
            "5h".to_string()
        } else if combined.contains("month") {
            "月度".to_string()
        } else if is_long {
            "7d".to_string()
        } else {
            raw_label
                .split('·')
                .next()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("周期配额")
                .to_string()
        };

        let is_reached = item
            .state
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("reached"));
        let Some(raw_used_pct) = (match item.used_percent {
            Some(pct) if is_reached && (!pct.is_finite() || pct <= 0.0) => Some(100.0),
            Some(pct) if pct.is_finite() => Some(pct),
            None if is_reached => Some(100.0),
            _ => None,
        }) else {
            continue;
        };

        let quota_window = QuotaWindow {
            label: window_label,
            used_pct: raw_used_pct.clamp(0.0, 100.0),
            used_count: None,
            total_count: None,
            unit: None,
            reset_at: item.resets_at.filter(|&ts| ts > 0).map(normalize_unix_secs),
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
                pool.short_window = Some(quota_window);
            } else if is_long {
                pool.long_window = Some(quota_window);
            } else if pool.short_window.is_none() {
                pool.short_window = Some(quota_window);
            } else {
                pool.long_window = Some(quota_window);
            }
        }
    }

    ordered_names.sort_by_key(|name| match name.as_deref() {
        Some("Gemini") => 0,
        Some("Claude & GPT") => 1,
        None => 2,
        _ => 3,
    });
    ordered_names
        .into_iter()
        .filter_map(|name| pools_map.remove(&name))
        .collect()
}

#[cfg(test)]
pub(crate) fn parse_kettu_limits_json_for_test(raw_json: &str) -> Vec<QuotaPool> {
    let items: Vec<KettuLimitItem> = serde_json::from_str(raw_json).expect("valid kettu limits");
    group_limits_into_pools(&items)
}
