use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Deserialize;

/// 代理环境变量探测与子进程注入的统一键名列表
pub const PROXY_ENV_KEYS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

static CONFIG_SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static CONFIG_SAVE_LOCK: Mutex<u64> = Mutex::new(0);

/// 分配单调递增的配置保存序号，用于防止异步防抖写线程乱序覆盖新配置
pub fn next_config_save_seq() -> u64 {
    CONFIG_SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1
}

/// 规范化代理 URL（缺省协议时补全 `http://`）
pub fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        Some(trimmed.to_string())
    } else {
        Some(format!("http://{trimmed}"))
    }
}

/// 当前仅接受 HTTP / HTTPS 代理协议（reqwest 未启用 socks 特性）
pub fn is_supported_http_proxy(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

pub(crate) fn resolve_system_proxy_from<'a>(
    kettu_proxy: Option<&str>,
    env_candidates: impl IntoIterator<Item = &'a str>,
    windows_proxy: Option<&str>,
) -> Option<String> {
    let valid = |raw: &str| normalize_proxy_url(raw).filter(|url| is_supported_http_proxy(url));
    kettu_proxy
        .and_then(valid)
        .or_else(|| env_candidates.into_iter().find_map(valid))
        .or_else(|| windows_proxy.and_then(valid))
}

/// 统一系统代理回退解析链：Kettu 代理 -> 环境变量 -> Windows 系统代理（自动跳过不支持的 socks* 代理）
pub fn resolve_system_proxy(
    kettu_proxy: Option<&str>,
    windows_proxy: Option<&str>,
) -> Option<String> {
    let env_vals: Vec<String> = PROXY_ENV_KEYS
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .collect();
    resolve_system_proxy_from(
        kettu_proxy,
        env_vals.iter().map(String::as_str),
        windows_proxy,
    )
}

use crate::data::cache::{discover_kettu_accounts, read_kettu_agent_summary};
use crate::data::model::{
    AccountConfig, AppConfig, CURRENT_CONFIG_VERSION, CategoryPolicy, DEFAULT_AUTOHIDE_DELAY_MS,
    DEFAULT_BACKDROP_OPACITY_PCT, EdgeCountdownMode, EffectivePolicy, MULTI_INSTANCE_PALETTE,
    MotionMode, PanelMaterial, ProviderCategory, ProviderKind, ProxyMode, ViewMode, WindowMode,
    clean_display_name,
};

/// 配置文件路径：`%APPDATA%\ringpulse\config.toml`
pub fn config_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        PathBuf::from(appdata).join("ringpulse").join("config.toml")
    } else {
        PathBuf::from("ringpulse.toml")
    }
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        let mut config = AppConfig::default();
        // 全新安装若向导已勾选开机自启，则同步初始化为 true，避免首次启动对账误删安装器写入的自启项
        if crate::platform::system_integration::has_launch_at_login_registry_entry() {
            config.appearance.launch_at_login = true;
        }
        let discovered = discover_kettu_accounts();
        if !discovered.is_empty() {
            config.accounts = discovered;
        }
        let _ = save_config(&config);
        return config;
    };

    let mut config: AppConfig = match toml::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(_) => {
            // 防止手改损坏的 config.toml 被默认配置静默覆写导致 API Key 丢失：先保留 .bak 备份
            let backup_path = path.with_extension("toml.bak");
            let _ = fs::write(backup_path, &raw);
            AppConfig::default()
        }
    };
    let is_legacy_panel_mode = raw.contains("panel_mode") && !raw.contains("window_mode");
    if migrate_legacy_config(&mut config, is_legacy_panel_mode) {
        let _ = save_config(&config);
    }
    config
}

/// 平滑迁移旧版配置（V1 -> V5）：
/// 1. `config_version < 2` 时将视角校准为饱满「剩余」视角；
/// 2. `config_version < 3` 时关闭自动悬停滑出与全局热键；
/// 3. `config_version == 3` 时将旧截断 `DualInline` 平滑升级为 `DualStacked`；
/// 4. `config_version < 5` 时将 `<= 42%` 低阻光默认平滑升级至 `72%`（用户手动调高值保留），
///    且 `original_version == 4` 的旧蓝染 `Mica` 平滑迁至中性推荐 `Acrylic`；
/// 5. 泛化停用无本地配额且未填写凭据的 Kettu 自动导入项、清理名称冗余后缀。
pub(crate) fn migrate_legacy_config(config: &mut AppConfig, is_legacy_panel_mode: bool) -> bool {
    let mut changed = false;
    let kettu_meta = read_kettu_agent_summary();
    let original_version = config.appearance.config_version;

    if original_version < 2 {
        config.appearance.view_mode = ViewMode::Remaining;
        changed = true;
    }
    if original_version < 3 {
        config.appearance.global_hotkey = false;
        if !config.appearance.animations {
            config.appearance.motion_mode = MotionMode::Off;
        }
        changed = true;
    }
    if original_version < CURRENT_CONFIG_VERSION {
        if original_version == 3
            && config.appearance.edge_countdown_mode == EdgeCountdownMode::DualInline
        {
            config.appearance.edge_countdown_mode = EdgeCountdownMode::DualStacked;
        }
        if config.appearance.backdrop_opacity_pct <= 42 {
            config.appearance.backdrop_opacity_pct = DEFAULT_BACKDROP_OPACITY_PCT;
        }
        if original_version == 4 && config.appearance.material == PanelMaterial::Mica {
            config.appearance.material = PanelMaterial::Acrylic;
        }
        if config.appearance.edge_autohide_delay_ms == 400 {
            config.appearance.edge_autohide_delay_ms = DEFAULT_AUTOHIDE_DELAY_MS;
        }
        config.appearance.config_version = CURRENT_CONFIG_VERSION;
        changed = true;
    }

    let clamped_opacity = config.appearance.backdrop_opacity_pct.min(100);
    if clamped_opacity != config.appearance.backdrop_opacity_pct {
        config.appearance.backdrop_opacity_pct = clamped_opacity;
        changed = true;
    }

    if is_legacy_panel_mode {
        if config.appearance.dock_y == Some(0) {
            config.appearance.dock_y = None;
        }
        changed = true;
    }

    if config.appearance.window_mode == WindowMode::TrayFlyout {
        config.appearance.window_mode = WindowMode::FloatingPanel;
        changed = true;
    }

    for account in &mut config.accounts {
        if account.id == "kettu-glm"
            && account.provider == ProviderKind::ZhipuCn
            && account.name == ProviderKind::ZhipuCn.display_name()
            && let Some((Some(label), _)) = kettu_meta.get("glm")
            && label.to_ascii_lowercase().contains("z.ai")
        {
            account.provider = ProviderKind::ZaiGlobal;
            account.name = ProviderKind::ZaiGlobal.display_name().to_string();
            changed = true;
        }

        if let Some(key) = account.instance_key.as_deref()
            && !key.trim().is_empty()
        {
            if let Some((_, tag)) = key.split_once('~') {
                let cleaned = clean_display_name(&account.name, Some(tag));
                if cleaned != account.name {
                    account.name = cleaned;
                    changed = true;
                }
            }

            let missing_direct_creds = account
                .api_key
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
                && account
                    .custom_endpoint
                    .as_deref()
                    .is_none_or(|value| value.trim().is_empty());

            // 仅在 V1 一次性历史迁移中自动停用空限额导入项，绝不在后续启动时静默关闭用户手动启用的 OAuth/CLI 账号
            if original_version < 2
                && account.enabled
                && missing_direct_creds
                && kettu_meta
                    .get(key)
                    .is_some_and(|(_, has_limits)| !*has_limits)
            {
                account.enabled = false;
                changed = true;
            }
        }
    }

    changed
}

pub fn save_config(config: &AppConfig) -> Result<(), String> {
    save_config_with_seq(config, next_config_save_seq())
}

pub(crate) fn save_config_to_path_with_seq(
    path: &std::path::Path,
    config: &AppConfig,
    last_written: &mut u64,
    seq: u64,
) -> Result<(), String> {
    if seq < *last_written {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| format!("创建配置目录失败: {err}"))?;
    }
    let body = toml::to_string_pretty(config).map_err(|err| format!("序列化配置失败: {err}"))?;
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, &body).map_err(|err| format!("写入临时配置文件失败: {err}"))?;
    let mut renamed = false;
    for attempt in 0..3 {
        if fs::rename(&tmp_path, path).is_ok() {
            renamed = true;
            break;
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if !renamed {
        let res = fs::write(path, &body).map_err(|err| format!("写入配置文件失败: {err}"));
        let _ = fs::remove_file(&tmp_path);
        res?;
    }
    *last_written = seq;
    Ok(())
}

/// 带单调序号的线程安全原子落盘：若已有更新序号写入磁盘则跳过旧快照，并对 Windows rename 短锁做有限重试
pub fn save_config_with_seq(config: &AppConfig, seq: u64) -> Result<(), String> {
    let mut last_written = CONFIG_SAVE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = config_path();
    save_config_to_path_with_seq(&path, config, &mut last_written, seq)
}

#[derive(Debug, Deserialize)]
struct KettuSettings {
    proxy: Option<KettuProxy>,
}

#[derive(Debug, Deserialize)]
struct KettuProxy {
    mode: Option<String>,
    url: Option<String>,
}

/// 读取 Kettu 的代理设置（`%APPDATA%\Kettu\settings.json`）
pub fn read_kettu_proxy() -> Option<String> {
    let appdata = std::env::var_os("APPDATA")?;
    let path = PathBuf::from(appdata).join("Kettu").join("settings.json");
    let raw = fs::read_to_string(path).ok()?;
    let parsed: KettuSettings = serde_json::from_str(&raw).ok()?;
    let proxy = parsed.proxy?;
    match proxy.mode.as_deref() {
        Some("direct") | Some("off") | Some("none") => None,
        _ => proxy.url.filter(|url| !url.trim().is_empty()),
    }
}

pub fn resolve_default_policy(config: &AppConfig, category: ProviderCategory) -> &CategoryPolicy {
    match category {
        ProviderCategory::OverseasSubscription => &config.defaults.overseas_subscription,
        ProviderCategory::CnApiPlan => &config.defaults.cn_api_plan,
        ProviderCategory::GlobalApiPlan => &config.defaults.global_api_plan,
    }
}

/// 为账号解析有效主题色：优先单账号自定义色，否则同服务商多实例自动分配异色
pub fn resolve_account_accent(config: &AppConfig, account: &AccountConfig) -> String {
    if let Some(custom) = account
        .accent_color
        .as_deref()
        .filter(|hex| hex.starts_with('#'))
    {
        return custom.to_string();
    }
    let same_provider: Vec<&AccountConfig> = config
        .accounts
        .iter()
        .filter(|item| item.provider == account.provider)
        .collect();
    if same_provider.len() > 1
        && let Some(position) = same_provider.iter().position(|item| item.id == account.id)
    {
        return MULTI_INSTANCE_PALETTE[position % MULTI_INSTANCE_PALETTE.len()].to_string();
    }
    account.provider.accent_color().to_string()
}

/// 合并按类型默认策略 + 单账号覆盖（允许批量刷新复用一次读取的 Kettu 代理，避免重复磁盘 I/O）
pub fn resolve_effective_policy_with_kettu_proxy(
    config: &AppConfig,
    account: &AccountConfig,
    kettu_proxy: Option<&str>,
) -> EffectivePolicy {
    let base = resolve_default_policy(config, account.provider.category());
    let proxy_mode = account.proxy_mode.unwrap_or(base.proxy_mode);
    let proxy_url = match proxy_mode {
        ProxyMode::Direct => None,
        ProxyMode::Custom => account
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .or_else(|| {
                base.proxy_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
            })
            .map(ToString::to_string),
        ProxyMode::System => {
            let win_proxy = crate::platform::system_integration::read_windows_system_proxy();
            resolve_system_proxy(kettu_proxy, win_proxy.as_deref())
        }
    };

    EffectivePolicy {
        refresh_interval_secs: account
            .refresh_interval_secs
            .unwrap_or(base.refresh_interval_secs)
            .max(30),
        cache_ttl_secs: account
            .cache_ttl_secs
            .unwrap_or(base.cache_ttl_secs)
            .max(30),
        proxy_mode,
        proxy_url,
    }
}

/// 合并按类型默认策略 + 单账号覆盖
pub fn resolve_effective_policy(config: &AppConfig, account: &AccountConfig) -> EffectivePolicy {
    let kettu_proxy = read_kettu_proxy();
    resolve_effective_policy_with_kettu_proxy(config, account, kettu_proxy.as_deref())
}
