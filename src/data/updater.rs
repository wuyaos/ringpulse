//! 应用内版本更新检测、代理下载、强制 SHA-256 校验、URL/文件名清洗与安装形态自动识别。

use std::cmp::Ordering as CmpOrdering;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::Notify;

use crate::data::config::read_kettu_proxy;
use crate::data::model::{ProxyMode, UpdateConfig};
use crate::data::sha256::sha256_file;
use crate::platform::system_integration::{
    launch_installer_upgrade, launch_portable_self_replace, read_inno_install_location,
    read_windows_system_proxy,
};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/wuyaos/ringpulse";
pub const RELEASES_URL: &str = "https://github.com/wuyaos/ringpulse/releases";
const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/wuyaos/ringpulse/releases/latest";
pub const AUTO_CHECK_INTERVAL_SECS: i64 = 24 * 3600;
const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
const ALLOWED_GITHUB_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

/// 可立即唤醒异步 `tokio::select!` 的更新取消令牌（解决网络挂起与校验阶段取消竞态）
#[derive(Debug, Clone, Default)]
pub struct UpdateCancelToken {
    flag: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl UpdateCancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let notified = self.notify.notified();
        if self.is_cancelled() {
            return;
        }
        notified.await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    Installer,
    Portable,
}

impl InstallKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Installer => "安装版",
            Self::Portable => "便携版",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreIdent {
    Numeric(u64),
    Alpha(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Alpha(_)) => CmpOrdering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => CmpOrdering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Option<Vec<PreIdent>>,
}

impl SemVer {
    /// 遵循 SemVer 2.0：先剥离 `+build` 元数据，仅接受 2~3 段主版本号，并保留点分预发布标识符排序
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        let without_build = trimmed.split_once('+').map_or(trimmed, |(base, _)| base);
        let (core, pre_raw) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre_raw {
            Some(text) => {
                let mut idents = Vec::new();
                for seg in text.split('.') {
                    if seg.is_empty() {
                        return None;
                    }
                    if let Ok(num) = seg.parse::<u64>() {
                        idents.push(PreIdent::Numeric(num));
                    } else {
                        idents.push(PreIdent::Alpha(seg.to_string()));
                    }
                }
                Some(idents)
            }
            None => None,
        };
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => CmpOrdering::Equal,
                (None, Some(_)) => CmpOrdering::Greater,
                (Some(_), None) => CmpOrdering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// 剥离 URL 中的 `userinfo@` 认证凭据与 `?query` / `#fragment`，防止敏感信息在 UI 或报错中明文暴露
pub fn redact_url_for_display(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let Some(scheme_end) = without_query.find("://") else {
        return without_query.to_string();
    };
    let scheme = &without_query[..scheme_end + 3];
    let rest = &without_query[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let path = &rest[authority_end..];
    if let Some((_, host_part)) = authority.rsplit_once('@') {
        format!("{scheme}***@{host_part}{path}")
    } else {
        without_query.to_string()
    }
}

pub(crate) fn is_allowed_github_https_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    ALLOWED_GITHUB_HOSTS.iter().any(|allowed| host == *allowed)
}

pub(crate) fn sanitize_asset_filename(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.contains(':')
        || trimmed.chars().any(|c| c.is_control())
    {
        return None;
    }
    Path::new(trimmed)
        .file_name()
        .and_then(|os| os.to_str())
        .filter(|base| *base == trimmed)
        .map(ToString::to_string)
}

pub(crate) fn sanitize_version_token(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "latest".to_string()
    } else {
        cleaned
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub html_url: String,
    pub notes_summary: String,
    pub installer_asset: Option<ReleaseAssetInfo>,
    pub portable_asset: Option<ReleaseAssetInfo>,
    pub checksums_asset: Option<ReleaseAssetInfo>,
}

impl ReleaseInfo {
    pub fn preferred_asset(&self, kind: InstallKind) -> Option<&ReleaseAssetInfo> {
        match kind {
            InstallKind::Installer => self
                .installer_asset
                .as_ref()
                .or(self.portable_asset.as_ref()),
            InstallKind::Portable => self
                .portable_asset
                .as_ref()
                .or(self.installer_asset.as_ref()),
        }
    }
}

#[derive(Debug, Clone)]
pub enum UpdateCommand {
    Check {
        op_id: u64,
        config: UpdateConfig,
        manual: bool,
    },
    DownloadAndApply {
        op_id: u64,
        config: UpdateConfig,
        release: Box<ReleaseInfo>,
        install_kind: InstallKind,
        cancel: UpdateCancelToken,
    },
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Checking {
        op_id: u64,
        manual: bool,
    },
    UpToDate {
        op_id: u64,
        latest: String,
        checked_at: i64,
        via_proxy: Option<String>,
        manual: bool,
    },
    UpdateAvailable {
        op_id: u64,
        release: Box<ReleaseInfo>,
        checked_at: i64,
        via_proxy: Option<String>,
        manual: bool,
    },
    CheckFailed {
        op_id: u64,
        message: String,
        manual: bool,
    },
    DownloadProgress {
        op_id: u64,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        stage: &'static str,
    },
    DownloadCancelled {
        op_id: u64,
    },
    DownloadFailed {
        op_id: u64,
        message: String,
    },
    LaunchingInstaller {
        op_id: u64,
        version: String,
    },
}

#[derive(Debug, Clone, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        latest: String,
        checked_at: i64,
        via_proxy: Option<String>,
    },
    Available {
        release: Box<ReleaseInfo>,
        via_proxy: Option<String>,
    },
    Downloading {
        version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        stage: &'static str,
    },
    Installing {
        version: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
    html_url: Option<String>,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAssetResponse>,
}

#[derive(Debug, Deserialize)]
struct GithubAssetResponse {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// 精确检测当前进程属于「安装版」还是「便携版」（比对实际 `InstallLocation` 或同目录 `unins000.exe`，绝不误判桌面便携版）
pub fn detect_install_kind() -> InstallKind {
    let exe_path = std::env::current_exe().ok();
    let install_loc = read_inno_install_location();
    let has_local_uninstaller = exe_path
        .as_deref()
        .and_then(Path::parent)
        .is_some_and(|dir| dir.join("unins000.exe").exists());
    detect_install_kind_from(
        exe_path.as_deref(),
        install_loc.as_deref(),
        has_local_uninstaller,
    )
}

pub(crate) fn detect_install_kind_from(
    exe_path: Option<&Path>,
    inno_install_location: Option<&Path>,
    has_local_uninstaller: bool,
) -> InstallKind {
    let Some(path) = exe_path else {
        return InstallKind::Portable;
    };
    if has_local_uninstaller {
        return InstallKind::Installer;
    }
    let exe_dir_key = path.parent().map(normalize_path_key).unwrap_or_default();
    if let Some(loc) = inno_install_location {
        let loc_key = normalize_path_key(loc);
        if !loc_key.is_empty() && exe_dir_key == loc_key {
            return InstallKind::Installer;
        }
    }
    let lower = normalize_path_key(path);
    if lower.contains(r"\programs\ringpulse\")
        || lower.contains(r"\program files\ringpulse\")
        || lower.contains(r"\program files (x86)\ringpulse\")
    {
        return InstallKind::Installer;
    }
    InstallKind::Portable
}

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

pub fn is_supported_http_proxy(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// 按更新配置解析最终代理地址：`System` 模式自动跳过不支持的 `socks*` 环境变量并回退至 Windows HTTP 系统代理
pub fn resolve_update_proxy(
    config: &UpdateConfig,
    kettu_proxy: Option<&str>,
    windows_proxy: Option<&str>,
) -> Option<String> {
    match config.proxy_mode {
        ProxyMode::Direct => None,
        ProxyMode::Custom => config
            .custom_proxy_url
            .as_deref()
            .and_then(normalize_proxy_url),
        ProxyMode::System => kettu_proxy
            .and_then(normalize_proxy_url)
            .filter(|url| is_supported_http_proxy(url))
            .or_else(|| {
                [
                    "HTTPS_PROXY",
                    "https_proxy",
                    "HTTP_PROXY",
                    "http_proxy",
                    "ALL_PROXY",
                    "all_proxy",
                ]
                .into_iter()
                .find_map(|key| {
                    std::env::var(key)
                        .ok()
                        .and_then(|val| normalize_proxy_url(&val))
                        .filter(|url| is_supported_http_proxy(url))
                })
            })
            .or_else(|| {
                windows_proxy
                    .and_then(normalize_proxy_url)
                    .filter(|url| is_supported_http_proxy(url))
            }),
    }
}

pub fn resolve_live_update_proxy(config: &UpdateConfig) -> Option<String> {
    let kettu = read_kettu_proxy();
    let win = read_windows_system_proxy();
    resolve_update_proxy(config, kettu.as_deref(), win.as_deref())
}

fn build_update_client(proxy_url: Option<&str>, timeout_secs: u64) -> Result<Client, String> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(format!("RingPulse/{APP_VERSION}"));

    match proxy_url {
        Some(url) => {
            if !is_supported_http_proxy(url) {
                return Err(
                    "暂仅支持 HTTP/HTTPS 代理（如 http://127.0.0.1:7890），请在自定义代理中填写 HTTP 端口"
                        .to_string(),
                );
            }
            let proxy = reqwest::Proxy::all(url).map_err(|err| {
                format!(
                    "代理地址格式无效（{}）: {}",
                    redact_url_for_display(url),
                    err.without_url()
                )
            })?;
            builder = builder.proxy(proxy);
        }
        None => {
            builder = builder.no_proxy();
        }
    }

    builder
        .build()
        .map_err(|err| format!("初始化网络客户端失败: {}", err.without_url()))
}

pub(crate) fn summarize_release_notes(body: Option<&str>) -> String {
    let Some(raw) = body else {
        return String::new();
    };
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("<!--") {
            continue;
        }
        let cleaned = trimmed
            .trim_start_matches('#')
            .trim()
            .replace("**", "")
            .replace('`', "");
        if cleaned.is_empty() {
            continue;
        }
        lines.push(cleaned);
        if lines.len() >= 4 {
            break;
        }
    }
    lines.join("\n")
}

/// 解析 `SHA256SUMS.txt` 中指定文件名的 64 位十六进制 SHA-256 摘要
pub(crate) fn parse_sha256_for_file(checksums_text: &str, filename: &str) -> Option<String> {
    let target = filename.trim().to_ascii_lowercase();
    for line in checksums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let name_clean = name_raw.trim_start_matches('*').to_ascii_lowercase();
        let base_name = name_clean.rsplit(['/', '\\']).next().unwrap_or(&name_clean);
        if base_name == target
            && hash_raw.len() == 64
            && hash_raw.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(hash_raw.to_ascii_lowercase());
        }
    }
    None
}

/// 请求 GitHub Releases API 检测最新版本
pub async fn check_latest_release(
    config: &UpdateConfig,
) -> Result<(ReleaseInfo, Option<String>), String> {
    let proxy_url = resolve_live_update_proxy(config);
    let client = build_update_client(proxy_url.as_deref(), 15)?;

    let resp = client
        .get(LATEST_RELEASE_API_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|err| format_network_error(err, proxy_url.as_deref()))?;

    let status = resp.status();
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return Err(
            "GitHub API 触发速率限制，请切换代理后重试或打开 Releases 页面查看".to_string(),
        );
    }
    if !status.is_success() {
        return Err(format!("检测失败（HTTP {}）", status.as_u16()));
    }

    let payload: GithubReleaseResponse = resp
        .json()
        .await
        .map_err(|err| format!("解析版本信息失败: {}", err.without_url()))?;

    let version = sanitize_version_token(&payload.tag_name);
    let html_url = payload
        .html_url
        .filter(|u| is_allowed_github_https_url(u))
        .unwrap_or_else(|| format!("{RELEASES_URL}/tag/v{version}"));

    let mut installer_asset = None;
    let mut portable_asset = None;
    let mut checksums_asset = None;
    for asset in payload.assets {
        let Some(clean_name) = sanitize_asset_filename(&asset.name) else {
            continue;
        };
        if !is_allowed_github_https_url(&asset.browser_download_url) {
            continue;
        }
        let lower = clean_name.to_ascii_lowercase();
        let info = ReleaseAssetInfo {
            name: clean_name,
            download_url: asset.browser_download_url,
            size: asset.size,
        };
        if lower.ends_with("-setup.exe") {
            installer_asset = Some(info);
        } else if lower.ends_with("-portable.exe") {
            portable_asset = Some(info);
        } else if lower == "sha256sums.txt" {
            checksums_asset = Some(info);
        }
    }

    Ok((
        ReleaseInfo {
            tag_name: payload.tag_name,
            version,
            html_url,
            notes_summary: summarize_release_notes(payload.body.as_deref()),
            installer_asset,
            portable_asset,
            checksums_asset,
        },
        proxy_url,
    ))
}

fn format_network_error(err: reqwest::Error, proxy_url: Option<&str>) -> String {
    let safe_proxy = proxy_url.map(redact_url_for_display);
    if err.is_timeout() {
        match safe_proxy {
            Some(proxy) => format!("通过代理 {proxy} 连接 GitHub 超时，请检查代理状态"),
            None => "直连 GitHub 超时，建议在下方开启系统代理或自定义代理后重试".to_string(),
        }
    } else if err.is_connect() {
        match safe_proxy {
            Some(proxy) => format!("无法连接代理 {proxy}，请确认代理服务已启动"),
            None => "无法连接 GitHub，建议开启代理或前往浏览器查看 Releases".to_string(),
        }
    } else {
        format!("网络请求失败: {}", err.without_url())
    }
}

fn cleanup_stale_update_files(temp_dir: &Path) {
    let Ok(entries) = fs::read_dir(temp_dir) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(10 * 60))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|mtime| mtime < cutoff)
        {
            let _ = fs::remove_file(path);
        }
    }
}

/// 将便携版安全暂存至目标同目录（同卷 rename、跨卷 copy+删源），不可写时直接失败不盲目退出
fn stage_portable_binary(
    downloaded_exe: &Path,
    target_exe: &Path,
    version: &str,
    op_id: u64,
) -> Result<PathBuf, String> {
    let Some(target_dir) = target_exe.parent() else {
        return Err("无法解析当前程序所在目录".to_string());
    };
    let safe_ver = sanitize_version_token(version);
    let staged_path = target_dir.join(format!("ringpulse-v{safe_ver}.{op_id}.new.exe"));
    let _ = fs::remove_file(&staged_path);
    if fs::rename(downloaded_exe, &staged_path).is_ok() {
        return Ok(staged_path);
    }
    match fs::copy(downloaded_exe, &staged_path) {
        Ok(_) => {
            let _ = fs::remove_file(downloaded_exe);
            Ok(staged_path)
        }
        Err(_) => {
            let _ = fs::remove_file(&staged_path);
            let _ = fs::remove_file(downloaded_exe);
            Err("当前程序目录无写入权限，无法自动覆盖更新，请通过 Releases 手动替换".to_string())
        }
    }
}

/// 下载新版本资产、强制 SHA-256 校验（Fail-Closed）、响应即时取消并拉起安全升级脚本
pub async fn download_and_apply_update(
    op_id: u64,
    config: &UpdateConfig,
    release: &ReleaseInfo,
    install_kind: InstallKind,
    cancel: UpdateCancelToken,
    event_tx: &async_channel::Sender<UpdateEvent>,
) {
    let Some(asset) = release.preferred_asset(install_kind) else {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "该版本未包含可用的 Windows 安装包或便携版产物".to_string(),
            })
            .await;
        return;
    };
    let Some(clean_name) = sanitize_asset_filename(&asset.name) else {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "安装包文件名校验失败，已中止升级".to_string(),
            })
            .await;
        return;
    };
    if !is_allowed_github_https_url(&asset.download_url) {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "下载地址不在受信任的 GitHub 域名白名单内，已中止升级".to_string(),
            })
            .await;
        return;
    }

    // Fail-Closed：缺少 SHA256SUMS.txt 严禁静默跳过校验直接执行二进制
    let Some(sums_asset) = &release.checksums_asset else {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "该版本缺少 SHA256SUMS.txt 校验文件，为保障安全已中止自动升级".to_string(),
            })
            .await;
        return;
    };
    if !is_allowed_github_https_url(&sums_asset.download_url) {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "校验文件地址不在 GitHub 域名白名单内，已中止升级".to_string(),
            })
            .await;
        return;
    }
    if asset.size > MAX_UPDATE_DOWNLOAD_BYTES {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "安装包体积超出安全上限（256 MB），已中止下载".to_string(),
            })
            .await;
        return;
    }

    let effective_kind = if clean_name.to_ascii_lowercase().ends_with("-setup.exe") {
        InstallKind::Installer
    } else {
        InstallKind::Portable
    };

    let proxy_url = resolve_live_update_proxy(config);
    let client = match build_update_client(proxy_url.as_deref(), 600) {
        Ok(c) => c,
        Err(message) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed { op_id, message })
                .await;
            return;
        }
    };

    // 1. 拉取并解析 SHA256SUMS.txt（支持即时取消）
    let _ = event_tx
        .send(UpdateEvent::DownloadProgress {
            op_id,
            downloaded_bytes: 0,
            total_bytes: (asset.size > 0).then_some(asset.size),
            stage: "获取校验文件",
        })
        .await;
    let sums_resp = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = event_tx.send(UpdateEvent::DownloadCancelled { op_id }).await;
            return;
        }
        res = client.get(&sums_asset.download_url).send() => res,
    };
    let sums_text = match sums_resp {
        Ok(resp) if resp.status().is_success() => tokio::select! {
            _ = cancel.cancelled() => {
                let _ = event_tx.send(UpdateEvent::DownloadCancelled { op_id }).await;
                return;
            }
            res = resp.text() => res.map_err(|err| format!("读取 SHA256SUMS.txt 失败: {}", err.without_url())),
        },
        Ok(resp) => Err(format!(
            "下载 SHA256SUMS.txt 失败（HTTP {}）",
            resp.status().as_u16()
        )),
        Err(err) => Err(format_network_error(err, proxy_url.as_deref())),
    };
    let expected_sha256 = match sums_text {
        Ok(text) => match parse_sha256_for_file(&text, &clean_name) {
            Some(hash) => hash,
            None => {
                let _ = event_tx
                    .send(UpdateEvent::DownloadFailed {
                        op_id,
                        message: format!("SHA256SUMS.txt 中未找到 {clean_name} 的校验值"),
                    })
                    .await;
                return;
            }
        },
        Err(message) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed { op_id, message })
                .await;
            return;
        }
    };

    // 2. 准备按 op_id 隔离的临时文件并清理历史残留
    let temp_dir = std::env::temp_dir().join("ringpulse-update");
    if let Err(err) = fs::create_dir_all(&temp_dir) {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: format!("创建更新临时目录失败: {err}"),
            })
            .await;
        return;
    }
    cleanup_stale_update_files(&temp_dir);
    let part_path = temp_dir.join(format!("{clean_name}.{op_id}.part"));
    let final_path = temp_dir.join(format!("{clean_name}.{op_id}.exe"));
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&final_path);

    let download_resp = tokio::select! {
        _ = cancel.cancelled() => {
            let _ = event_tx.send(UpdateEvent::DownloadCancelled { op_id }).await;
            return;
        }
        res = client.get(&asset.download_url).send() => res,
    };
    let mut resp = match download_resp {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    op_id,
                    message: format!("下载安装包失败（HTTP {}）", r.status().as_u16()),
                })
                .await;
            return;
        }
        Err(err) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    op_id,
                    message: format_network_error(err, proxy_url.as_deref()),
                })
                .await;
            return;
        }
    };

    let total_bytes = resp
        .content_length()
        .or_else(|| (asset.size > 0).then_some(asset.size));
    if total_bytes.is_some_and(|len| len > MAX_UPDATE_DOWNLOAD_BYTES) {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "响应内容体积超出安全上限（256 MB），已中止下载".to_string(),
            })
            .await;
        return;
    }

    let mut file = match File::create(&part_path) {
        Ok(f) => f,
        Err(err) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    op_id,
                    message: format!("写入临时文件失败: {err}"),
                })
                .await;
            return;
        }
    };

    let mut downloaded: u64 = 0;
    let mut last_emit: Option<Instant> = None;
    loop {
        let next_chunk = tokio::select! {
            _ = cancel.cancelled() => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                let _ = event_tx.send(UpdateEvent::DownloadCancelled { op_id }).await;
                return;
            }
            res = resp.chunk() => res,
        };
        match next_chunk {
            Ok(Some(chunk)) => {
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if downloaded > MAX_UPDATE_DOWNLOAD_BYTES {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    let _ = event_tx
                        .send(UpdateEvent::DownloadFailed {
                            op_id,
                            message: "下载体积超出安全上限（256 MB），已清理临时文件".to_string(),
                        })
                        .await;
                    return;
                }
                if let Err(err) = file.write_all(&chunk) {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    let _ = event_tx
                        .send(UpdateEvent::DownloadFailed {
                            op_id,
                            message: format!("磁盘写入失败: {err}"),
                        })
                        .await;
                    return;
                }
                if last_emit.is_none_or(|ts| ts.elapsed() >= Duration::from_millis(120)) {
                    last_emit = Some(Instant::now());
                    let _ = event_tx
                        .send(UpdateEvent::DownloadProgress {
                            op_id,
                            downloaded_bytes: downloaded,
                            total_bytes,
                            stage: "下载中",
                        })
                        .await;
                }
            }
            Ok(None) => break,
            Err(err) => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                let _ = event_tx
                    .send(UpdateEvent::DownloadFailed {
                        op_id,
                        message: format_network_error(err, proxy_url.as_deref()),
                    })
                    .await;
                return;
            }
        }
    }
    if downloaded == 0 {
        drop(file);
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "下载内容为空，已中止升级".to_string(),
            })
            .await;
        return;
    }
    if let Err(err) = file.flush() {
        drop(file);
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: format!("刷新临时文件落盘失败: {err}"),
            })
            .await;
        return;
    }
    drop(file);

    // 3. 强制 SHA-256 校验（并在校验前后复核取消状态，防止取消后强行升级退出）
    if cancel.is_cancelled() {
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadCancelled { op_id })
            .await;
        return;
    }
    let _ = event_tx
        .send(UpdateEvent::DownloadProgress {
            op_id,
            downloaded_bytes: downloaded,
            total_bytes,
            stage: "校验 SHA-256",
        })
        .await;
    let verify_path = part_path.clone();
    let actual = tokio::task::spawn_blocking(move || sha256_file(&verify_path))
        .await
        .ok()
        .and_then(Result::ok);
    if cancel.is_cancelled() {
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadCancelled { op_id })
            .await;
        return;
    }
    if actual.as_deref() != Some(expected_sha256.as_str()) {
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "安装包 SHA-256 校验未通过，已自动清理临时文件".to_string(),
            })
            .await;
        return;
    }

    if let Err(err) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: format!("准备升级文件失败: {err}"),
            })
            .await;
        return;
    }

    let Ok(current_exe) = std::env::current_exe() else {
        let _ = fs::remove_file(&final_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                op_id,
                message: "无法获取当前程序路径".to_string(),
            })
            .await;
        return;
    };

    if cancel.is_cancelled() {
        let _ = fs::remove_file(&final_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadCancelled { op_id })
            .await;
        return;
    }

    let launch_res = match effective_kind {
        InstallKind::Installer => {
            let preferred_launch_exe = read_inno_install_location()
                .map(|dir| dir.join("ringpulse.exe"))
                .unwrap_or_else(|| current_exe.clone());
            let res = launch_installer_upgrade(&final_path, &preferred_launch_exe, &current_exe);
            if res.is_err() {
                let _ = fs::remove_file(&final_path);
            }
            res
        }
        InstallKind::Portable => {
            match stage_portable_binary(&final_path, &current_exe, &release.version, op_id) {
                Ok(staged_path) => {
                    if cancel.is_cancelled() {
                        let _ = fs::remove_file(&staged_path);
                        let _ = event_tx
                            .send(UpdateEvent::DownloadCancelled { op_id })
                            .await;
                        return;
                    }
                    let res = launch_portable_self_replace(&staged_path, &current_exe);
                    if res.is_err() {
                        let _ = fs::remove_file(&staged_path);
                    }
                    res
                }
                Err(msg) => Err(msg),
            }
        }
    };

    match launch_res {
        Ok(()) => {
            let _ = event_tx
                .send(UpdateEvent::LaunchingInstaller {
                    op_id,
                    version: release.version.clone(),
                })
                .await;
        }
        Err(message) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed { op_id, message })
                .await;
        }
    }
}

pub fn should_auto_check_now(config: &UpdateConfig, now_secs: i64) -> bool {
    if !config.auto_check {
        return false;
    }
    match config.last_check_secs {
        Some(last) if now_secs >= last => (now_secs - last) >= AUTO_CHECK_INTERVAL_SECS,
        _ => true,
    }
}

pub fn now_update_epoch_secs() -> i64 {
    Utc::now().timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::system_integration::parse_windows_proxy_server;

    #[test]
    fn semver_handles_build_metadata_prerelease_order_and_rejects_four_part() {
        assert!(is_newer_version("0.8.6", "0.8.7"));
        assert!(is_newer_version("v0.8.9", "v0.8.10"));
        assert!(is_newer_version("0.8.6", "v0.8.7+20261218"));
        assert!(is_newer_version("0.8.7-beta.1", "0.8.7-beta.2"));
        assert!(is_newer_version("0.8.7-beta.2", "0.8.7-rc.1"));
        assert!(is_newer_version("0.8.7-rc.1", "0.8.7"));
        assert!(!is_newer_version("0.8.6", "v0.8.6"));
        assert!(!is_newer_version("0.8.10", "0.8.9"));
        assert!(!is_newer_version("0.8.6", "0.8.7.1"));
        assert!(!is_newer_version("0.8.6", "invalid"));
    }

    #[test]
    fn sanitizes_urls_filenames_and_redacts_proxy_credentials() {
        assert!(is_allowed_github_https_url(
            "https://github.com/wuyaos/ringpulse/releases/download/v0.8.7/a.exe"
        ));
        assert!(is_allowed_github_https_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo"
        ));
        assert!(!is_allowed_github_https_url("http://github.com/foo"));
        assert!(!is_allowed_github_https_url(
            "https://evil.example.com/github.com/a.exe"
        ));
        assert!(!is_allowed_github_https_url(
            "https://github.com@evil.example.com/a.exe"
        ));

        assert_eq!(
            sanitize_asset_filename("ringpulse-v0.8.7-win64-setup.exe"),
            Some("ringpulse-v0.8.7-win64-setup.exe".to_string())
        );
        assert_eq!(sanitize_asset_filename("../evil.exe"), None);
        assert_eq!(sanitize_asset_filename("dir/evil.exe"), None);
        assert_eq!(sanitize_version_token("v0.8.7/evil"), "0.8.7evil");

        assert_eq!(
            redact_url_for_display("http://alice:s3cr3t@127.0.0.1:7890/path?token=xyz"),
            "http://***@127.0.0.1:7890/path"
        );
        assert_eq!(
            redact_url_for_display("http://127.0.0.1:17890"),
            "http://127.0.0.1:17890"
        );
    }

    #[test]
    fn parses_sha256sums_and_windows_proxy_formats() {
        let hash = "a".repeat(64);
        let text = format!(
            "# release checksums\n\
             {hash}  ringpulse-v0.8.7-win64-setup.exe\n\
             {} *dist/ringpulse-v0.8.7-win64-portable.exe\n",
            "B".repeat(64)
        );
        assert_eq!(
            parse_sha256_for_file(&text, "ringpulse-v0.8.7-win64-setup.exe"),
            Some(hash)
        );
        assert_eq!(
            parse_sha256_for_file(&text, "ringpulse-v0.8.7-win64-portable.exe"),
            Some("b".repeat(64))
        );
        assert_eq!(parse_sha256_for_file(&text, "other.exe"), None);

        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7890"),
            Some("http://127.0.0.1:7890".to_string())
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:17890"),
            Some("http://127.0.0.1:17890".to_string())
        );
        assert_eq!(parse_windows_proxy_server("   "), None);
    }

    #[test]
    fn resolves_update_proxy_skips_socks_and_distinguishes_desktop_portable() {
        let sys = UpdateConfig::default();
        // Kettu 是 socks5 时自动跳过并回退至 Windows HTTP 代理
        assert_eq!(
            resolve_update_proxy(
                &sys,
                Some("socks5://127.0.0.1:7890"),
                Some("http://127.0.0.1:17890")
            ),
            Some("http://127.0.0.1:17890".to_string())
        );

        let direct = UpdateConfig {
            proxy_mode: ProxyMode::Direct,
            ..UpdateConfig::default()
        };
        assert_eq!(
            resolve_update_proxy(
                &direct,
                Some("http://127.0.0.1:17890"),
                Some("http://127.0.0.1:7890")
            ),
            None
        );

        let custom = UpdateConfig {
            proxy_mode: ProxyMode::Custom,
            custom_proxy_url: Some("127.0.0.1:8888".into()),
            ..UpdateConfig::default()
        };
        assert_eq!(
            resolve_update_proxy(&custom, Some("http://127.0.0.1:17890"), None),
            Some("http://127.0.0.1:8888".to_string())
        );

        let inno_loc = Path::new(r"C:\Users\test\AppData\Local\Programs\RingPulse");
        assert_eq!(
            detect_install_kind_from(
                Some(Path::new(
                    r"C:\Users\test\AppData\Local\Programs\RingPulse\ringpulse.exe"
                )),
                Some(inno_loc),
                false
            ),
            InstallKind::Installer
        );
        // 即使注册表存在安装记录，桌面/自定义目录运行的便携版也必须判定为便携版
        assert_eq!(
            detect_install_kind_from(
                Some(Path::new(r"C:\Users\test\Desktop\ringpulse.exe")),
                Some(inno_loc),
                false
            ),
            InstallKind::Portable
        );
        assert_eq!(
            detect_install_kind_from(
                Some(Path::new(r"D:\Tools\RingPulse\ringpulse.exe")),
                Some(inno_loc),
                false
            ),
            InstallKind::Portable
        );

        let mut cfg = UpdateConfig {
            auto_check: true,
            last_check_secs: Some(1_000_000),
            ..UpdateConfig::default()
        };
        assert!(!should_auto_check_now(&cfg, 1_000_000 + 3600));
        assert!(should_auto_check_now(
            &cfg,
            1_000_000 + AUTO_CHECK_INTERVAL_SECS
        ));
        cfg.auto_check = false;
        assert!(!should_auto_check_now(
            &cfg,
            1_000_000 + AUTO_CHECK_INTERVAL_SECS * 2
        ));
    }
}
