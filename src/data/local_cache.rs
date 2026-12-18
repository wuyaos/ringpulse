use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde_json::Value;

use crate::data::cache::{build_tier_badge, normalize_expired_pools, normalize_unix_secs};
use crate::data::model::{
    AccountConfig, AccountQuota, DataSourceTier, ProviderKind, QuotaPool, QuotaWindow,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAgentAuth {
    pub token: String,
    pub account_id: Option<String>,
}

/// 按多实例隔离规则解析 Agent 根目录：
/// - 命名实例（含 `~`，如 `antigravity~2077` / `codex~pa`）严格只查 `~/.kettu/agents/<key>`，绝不串读默认主目录；
/// - 默认实例优先查 `~/.kettu/agents/<key>`（若存在），其次回退 `%USERPROFILE%`。
pub(crate) fn resolve_agent_home_dirs_from(
    base_home: &Path,
    instance_key: Option<&str>,
) -> Vec<PathBuf> {
    let key = instance_key.map(str::trim).filter(|val| !val.is_empty());
    if let Some(k) = key {
        let isolated = base_home.join(".kettu").join("agents").join(k);
        if k.contains('~') {
            return vec![isolated];
        }
        let mut dirs = Vec::with_capacity(2);
        if isolated.is_dir() {
            dirs.push(isolated);
        }
        dirs.push(base_home.to_path_buf());
        return dirs;
    }
    vec![base_home.to_path_buf()]
}

pub fn resolve_agent_home_dirs(account: &AccountConfig) -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return Vec::new();
    };
    resolve_agent_home_dirs_from(&home, account.instance_key.as_deref())
}

/// 二级缓存：读取本机其他 Agent 的本地状态/缓存文件（含多实例隔离与过期重置纠偏）
pub fn read_l2_local_agent_cache(
    account: &AccountConfig,
    accent_hex: String,
    cache_ttl_secs: u64,
) -> Option<AccountQuota> {
    let homes = resolve_agent_home_dirs(account);
    let mut candidates: Vec<PathBuf> = Vec::new();
    for home in homes {
        match account.provider {
            ProviderKind::Codex => {
                candidates.push(home.join(".codex").join("rate_limits.json"));
                candidates.push(home.join(".codex").join("usage.json"));
            }
            ProviderKind::ClaudeCode => {
                candidates.push(home.join(".claude").join("usage.json"));
                candidates.push(home.join(".claude").join("rate_limits.json"));
            }
            ProviderKind::Antigravity => {
                candidates.push(home.join(".gemini").join("antigravity").join("quota.json"));
                candidates.push(home.join(".antigravity").join("quota.json"));
            }
            ProviderKind::OpenCodeGo => {
                candidates.push(home.join(".opencode").join("quota.json"));
                candidates.push(home.join(".config").join("opencode").join("quota.json"));
            }
            _ => return None,
        }
    }

    let now_secs = Utc::now().timestamp();
    for path in candidates {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let modified_secs = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|dur| dur.as_secs() as i64)
            .unwrap_or(0);
        if now_secs.saturating_sub(modified_secs) > cache_ttl_secs as i64 {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some((pool, plan_label)) = parse_generic_quota_json(&json) {
            let mut pools = vec![pool];
            normalize_expired_pools(&mut pools, now_secs);
            let mut quota = AccountQuota::empty(account, accent_hex.clone(), None);
            let detected_tier = build_tier_badge(plan_label.as_deref(), None);
            quota.plan_label = plan_label;
            quota.pools = pools;
            quota.source = DataSourceTier::LocalAgentCache;
            quota.synced_at = modified_secs;
            quota.apply_account_metadata(account, accent_hex, detected_tier);
            return Some(quota);
        }
    }
    None
}

pub(crate) fn parse_local_auth_json(value: &Value) -> Option<LocalAgentAuth> {
    let token = [
        "/tokens/access_token",
        "/access_token",
        "/claudeAiOauth/accessToken",
        "/oauth/accessToken",
        "/api_key",
        "/OPENAI_API_KEY",
    ]
    .into_iter()
    .find_map(|pointer| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|val| !val.is_empty())
            .map(ToString::to_string)
    })?;

    let account_id = ["/tokens/account_id", "/account_id", "/chatgpt_account_id"]
        .into_iter()
        .find_map(|pointer| {
            value
                .pointer(pointer)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|val| !val.is_empty())
                .map(ToString::to_string)
        });

    Some(LocalAgentAuth { token, account_id })
}

pub fn read_local_agent_auth(account: &AccountConfig) -> Option<LocalAgentAuth> {
    if let Some(key) = account
        .api_key
        .as_ref()
        .filter(|val| !val.trim().is_empty())
    {
        return Some(LocalAgentAuth {
            token: key.trim().to_string(),
            account_id: None,
        });
    }
    let homes = resolve_agent_home_dirs(account);
    let mut paths: Vec<PathBuf> = Vec::new();
    for home in homes {
        match account.provider {
            ProviderKind::Codex => paths.push(home.join(".codex").join("auth.json")),
            ProviderKind::ClaudeCode => {
                paths.push(home.join(".claude").join(".credentials.json"));
            }
            ProviderKind::OpenCodeGo => {
                paths.push(
                    home.join(".local")
                        .join("share")
                        .join("opencode")
                        .join("auth.json"),
                );
                paths.push(home.join(".opencode").join("auth.json"));
            }
            _ => return None,
        }
    }

    for path in paths {
        let Ok(raw) = fs::read_to_string(path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(auth) = parse_local_auth_json(&value) {
            return Some(auth);
        }
    }
    None
}

pub fn parse_generic_quota_json(json: &Value) -> Option<(QuotaPool, Option<String>)> {
    let plan = json
        .get("plan")
        .or_else(|| json.get("plan_type"))
        .or_else(|| json.get("tier"))
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let primary_obj = json
        .get("primary")
        .or_else(|| json.get("five_hour"))
        .or_else(|| json.pointer("/rate_limit/primary_window"));
    let secondary_obj = json
        .get("secondary")
        .or_else(|| json.get("seven_day"))
        .or_else(|| json.pointer("/rate_limit/secondary_window"));

    if let Some(primary) = primary_obj.and_then(|node| parse_window_obj(node, "5h")) {
        let secondary = secondary_obj.and_then(|node| parse_window_obj(node, "7d"));
        return Some((
            QuotaPool {
                pool_name: None,
                short_window: Some(primary),
                long_window: secondary,
            },
            plan,
        ));
    }

    parse_window_obj(json, "周期配额").map(|primary| {
        (
            QuotaPool {
                pool_name: None,
                short_window: Some(primary),
                long_window: None,
            },
            plan,
        )
    })
}

fn parse_window_obj(node: &Value, default_label: &str) -> Option<QuotaWindow> {
    let used_count = node
        .get("used")
        .or_else(|| node.get("currentUsage"))
        .and_then(Value::as_f64);
    let total_count = node
        .get("total")
        .or_else(|| node.get("limit"))
        .or_else(|| node.get("quota"))
        .and_then(Value::as_f64);

    let used_pct = node
        .get("used_percent")
        .or_else(|| node.get("usedPercent"))
        .or_else(|| node.get("utilization"))
        .and_then(Value::as_f64)
        .map(|value| value as f32)
        .or_else(|| {
            let used = used_count?;
            let total = total_count?;
            (total > 0.0).then_some(((used / total) * 100.0) as f32)
        })?;

    let label = node
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or(default_label)
        .to_string();

    let reset_at = node
        .get("reset_at")
        .or_else(|| node.get("resets_at"))
        .or_else(|| node.get("resetsAt"))
        .and_then(|value| {
            value.as_i64().map(normalize_unix_secs).or_else(|| {
                value
                    .as_str()
                    .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
                    .map(|parsed| parsed.timestamp())
            })
        });

    Some(QuotaWindow {
        label,
        used_pct: used_pct.clamp(0.0, 100.0),
        used_count,
        total_count,
        unit: None,
        reset_at,
        reset_elapsed_in_cache: false,
    })
}
