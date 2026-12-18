//! 应用内版本更新检测、代理下载、SHA-256 校验与安装形态自动识别。

use std::fs::{self, File};
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;

use crate::data::config::read_kettu_proxy;
use crate::data::model::{ProxyMode, UpdateConfig};
use crate::data::sha256::sha256_file;
use crate::platform::system_integration::{
    has_inno_uninstall_entry, launch_installer_upgrade, launch_portable_self_replace,
    read_windows_system_proxy,
};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/wuyaos/ringpulse";
pub const RELEASES_URL: &str = "https://github.com/wuyaos/ringpulse/releases";
const LATEST_RELEASE_API_URL: &str =
    "https://api.github.com/repos/wuyaos/ringpulse/releases/latest";
pub const AUTO_CHECK_INTERVAL_SECS: i64 = 24 * 3600;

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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// `true` 表示正式版（排序高于同版本号的预发布版）
    pub is_stable: bool,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        let (core, pre) = match trimmed.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (trimmed, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
        Some(Self {
            major,
            minor,
            patch,
            is_stable: pre.is_none(),
        })
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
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
        config: UpdateConfig,
        manual: bool,
    },
    DownloadAndApply {
        config: UpdateConfig,
        release: Box<ReleaseInfo>,
        install_kind: InstallKind,
        cancel: Arc<AtomicBool>,
    },
}

#[derive(Debug, Clone)]
pub enum UpdateEvent {
    Checking {
        manual: bool,
    },
    UpToDate {
        latest: String,
        checked_at: i64,
        via_proxy: Option<String>,
        manual: bool,
    },
    UpdateAvailable {
        release: Box<ReleaseInfo>,
        checked_at: i64,
        via_proxy: Option<String>,
        manual: bool,
    },
    CheckFailed {
        message: String,
        manual: bool,
    },
    DownloadProgress {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        stage: &'static str,
    },
    DownloadCancelled,
    DownloadFailed {
        message: String,
    },
    LaunchingInstaller {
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

/// 检测当前进程属于「安装版」还是「便携版」
pub fn detect_install_kind() -> InstallKind {
    let exe_path = std::env::current_exe().ok();
    detect_install_kind_from(exe_path.as_deref(), has_inno_uninstall_entry())
}

pub(crate) fn detect_install_kind_from(
    exe_path: Option<&std::path::Path>,
    has_uninstall_entry: bool,
) -> InstallKind {
    if let Some(path) = exe_path {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if lower.contains(r"\programs\ringpulse\")
            || lower.contains(r"\program files\ringpulse\")
            || lower.contains(r"\program files (x86)\ringpulse\")
        {
            return InstallKind::Installer;
        }
        // 开发调试路径或明显位于桌面/下载目录的独立可执行文件视为便携版
        if lower.contains(r"\target\") || lower.contains(r"\downloads\") {
            return InstallKind::Portable;
        }
    }
    if has_uninstall_entry {
        InstallKind::Installer
    } else {
        InstallKind::Portable
    }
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

/// 按更新配置解析最终代理地址：Kettu 代理 -> 环境变量 -> Windows 系统代理 -> 直连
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
                .find_map(|key| std::env::var(key).ok())
                .and_then(|val| normalize_proxy_url(&val))
            })
            .or_else(|| windows_proxy.and_then(normalize_proxy_url)),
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
            let lower = url.to_ascii_lowercase();
            if lower.starts_with("socks") {
                return Err(
                    "暂仅支持 HTTP/HTTPS 代理（如 http://127.0.0.1:7890），请在自定义代理中填写 HTTP 端口"
                        .to_string(),
                );
            }
            let proxy = reqwest::Proxy::all(url)
                .map_err(|err| format!("代理地址格式无效（{url}）: {err}"))?;
            builder = builder.proxy(proxy);
        }
        None => {
            builder = builder.no_proxy();
        }
    }

    builder
        .build()
        .map_err(|err| format!("初始化网络客户端失败: {err}"))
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
        .map_err(|err| format!("解析版本信息失败: {err}"))?;

    let version = payload
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let html_url = payload
        .html_url
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| format!("{RELEASES_URL}/tag/{}", payload.tag_name));

    let mut installer_asset = None;
    let mut portable_asset = None;
    let mut checksums_asset = None;
    for asset in payload.assets {
        let lower = asset.name.to_ascii_lowercase();
        let info = ReleaseAssetInfo {
            name: asset.name,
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
    if err.is_timeout() {
        match proxy_url {
            Some(proxy) => format!("通过代理 {proxy} 连接 GitHub 超时，请检查代理状态"),
            None => "直连 GitHub 超时，建议在下方开启系统代理或自定义代理后重试".to_string(),
        }
    } else if err.is_connect() {
        match proxy_url {
            Some(proxy) => format!("无法连接代理 {proxy}，请确认代理服务已启动"),
            None => "无法连接 GitHub，建议开启代理或前往浏览器查看 Releases".to_string(),
        }
    } else {
        format!("网络请求失败: {err}")
    }
}

/// 下载新版本资产、强制校验 SHA-256 并拉起安装器或便携版替换脚本
pub async fn download_and_apply_update(
    config: &UpdateConfig,
    release: &ReleaseInfo,
    install_kind: InstallKind,
    cancel: Arc<AtomicBool>,
    event_tx: &async_channel::Sender<UpdateEvent>,
) {
    let Some(asset) = release.preferred_asset(install_kind) else {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                message: "该版本未包含可用的 Windows 安装包或便携版产物".to_string(),
            })
            .await;
        return;
    };
    let effective_kind = if asset.name.to_ascii_lowercase().ends_with("-setup.exe") {
        InstallKind::Installer
    } else {
        InstallKind::Portable
    };

    let proxy_url = resolve_live_update_proxy(config);
    let client = match build_update_client(proxy_url.as_deref(), 600) {
        Ok(c) => c,
        Err(message) => {
            let _ = event_tx.send(UpdateEvent::DownloadFailed { message }).await;
            return;
        }
    };

    // 1. 拉取 SHA256SUMS.txt（发布页附带校验文件时严格 fail-closed，避免跳过完整性校验）
    let mut expected_sha256 = None;
    if let Some(sums_asset) = &release.checksums_asset {
        let _ = event_tx
            .send(UpdateEvent::DownloadProgress {
                downloaded_bytes: 0,
                total_bytes: (asset.size > 0).then_some(asset.size),
                stage: "获取校验文件",
            })
            .await;
        let sums_text = match client.get(&sums_asset.download_url).send().await {
            Ok(resp) if resp.status().is_success() => resp
                .text()
                .await
                .map_err(|err| format!("读取 SHA256SUMS.txt 失败: {err}")),
            Ok(resp) => Err(format!(
                "下载 SHA256SUMS.txt 失败（HTTP {}）",
                resp.status().as_u16()
            )),
            Err(err) => Err(format_network_error(err, proxy_url.as_deref())),
        };
        match sums_text {
            Ok(text) => match parse_sha256_for_file(&text, &asset.name) {
                Some(hash) => expected_sha256 = Some(hash),
                None => {
                    let _ = event_tx
                        .send(UpdateEvent::DownloadFailed {
                            message: format!("SHA256SUMS.txt 中未找到 {} 的校验值", asset.name),
                        })
                        .await;
                    return;
                }
            },
            Err(message) => {
                let _ = event_tx.send(UpdateEvent::DownloadFailed { message }).await;
                return;
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        let _ = event_tx.send(UpdateEvent::DownloadCancelled).await;
        return;
    }

    // 2. 确定临时下载路径
    let temp_dir = std::env::temp_dir().join("ringpulse-update");
    if let Err(err) = fs::create_dir_all(&temp_dir) {
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                message: format!("创建更新临时目录失败: {err}"),
            })
            .await;
        return;
    }
    let part_path = temp_dir.join(format!("{}.part", asset.name));
    let final_path = temp_dir.join(&asset.name);
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&final_path);

    let mut resp = match client.get(&asset.download_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    message: format!("下载安装包失败（HTTP {}）", r.status().as_u16()),
                })
                .await;
            return;
        }
        Err(err) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    message: format_network_error(err, proxy_url.as_deref()),
                })
                .await;
            return;
        }
    };

    let total_bytes = resp
        .content_length()
        .or_else(|| (asset.size > 0).then_some(asset.size));
    let mut file = match File::create(&part_path) {
        Ok(f) => f,
        Err(err) => {
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    message: format!("写入临时文件失败: {err}"),
                })
                .await;
            return;
        }
    };

    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            let _ = event_tx.send(UpdateEvent::DownloadCancelled).await;
            return;
        }
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if let Err(err) = file.write_all(&chunk) {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    let _ = event_tx
                        .send(UpdateEvent::DownloadFailed {
                            message: format!("磁盘写入失败: {err}"),
                        })
                        .await;
                    return;
                }
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if last_emit.elapsed() >= Duration::from_millis(120) {
                    last_emit = Instant::now();
                    let _ = event_tx
                        .send(UpdateEvent::DownloadProgress {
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
                        message: format_network_error(err, proxy_url.as_deref()),
                    })
                    .await;
                return;
            }
        }
    }
    let _ = file.flush();
    drop(file);

    // 3. 强制校验 SHA-256 完整性
    let _ = event_tx
        .send(UpdateEvent::DownloadProgress {
            downloaded_bytes: downloaded,
            total_bytes,
            stage: "校验 SHA-256",
        })
        .await;
    if let Some(expected) = expected_sha256 {
        let verify_path = part_path.clone();
        let actual = tokio::task::spawn_blocking(move || sha256_file(&verify_path))
            .await
            .ok()
            .and_then(Result::ok);
        if actual.as_deref() != Some(expected.as_str()) {
            let _ = fs::remove_file(&part_path);
            let _ = event_tx
                .send(UpdateEvent::DownloadFailed {
                    message: "安装包 SHA-256 校验未通过，已自动清理临时文件".to_string(),
                })
                .await;
            return;
        }
    }

    if let Err(err) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                message: format!("准备升级文件失败: {err}"),
            })
            .await;
        return;
    }

    let Ok(current_exe) = std::env::current_exe() else {
        let _ = fs::remove_file(&final_path);
        let _ = event_tx
            .send(UpdateEvent::DownloadFailed {
                message: "无法获取当前程序路径".to_string(),
            })
            .await;
        return;
    };

    let launch_res = match effective_kind {
        InstallKind::Installer => launch_installer_upgrade(&final_path, &current_exe),
        InstallKind::Portable => {
            // 优先将便携版暂存到目标同目录以保证同盘原子移动；无写权限则保留在 temp_dir
            let staged_path = current_exe
                .parent()
                .map(|dir| dir.join(format!("ringpulse-v{}.new.exe", release.version)))
                .filter(|dest| fs::rename(&final_path, dest).is_ok())
                .unwrap_or(final_path);
            launch_portable_self_replace(&staged_path, &current_exe)
        }
    };

    match launch_res {
        Ok(()) => {
            let _ = event_tx
                .send(UpdateEvent::LaunchingInstaller {
                    version: release.version.clone(),
                })
                .await;
        }
        Err(message) => {
            let _ = event_tx.send(UpdateEvent::DownloadFailed { message }).await;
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
    use std::path::Path;

    #[test]
    fn semver_compares_numerically_and_ranks_stable_above_prerelease() {
        assert!(is_newer_version("0.8.6", "0.8.7"));
        assert!(is_newer_version("v0.8.9", "v0.8.10"));
        assert!(is_newer_version("0.8.6-beta.1", "0.8.6"));
        assert!(!is_newer_version("0.8.6", "v0.8.6"));
        assert!(!is_newer_version("0.8.10", "0.8.9"));
        assert!(!is_newer_version("0.8.6", "invalid"));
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
    fn resolves_update_proxy_priority_install_kind_and_auto_check_throttle() {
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

        let sys = UpdateConfig::default();
        assert_eq!(
            resolve_update_proxy(
                &sys,
                Some("http://127.0.0.1:17890"),
                Some("http://127.0.0.1:7890")
            ),
            Some("http://127.0.0.1:17890".to_string())
        );

        assert_eq!(
            detect_install_kind_from(
                Some(Path::new(
                    r"C:\Users\test\AppData\Local\Programs\RingPulse\ringpulse.exe"
                )),
                false
            ),
            InstallKind::Installer
        );
        assert_eq!(
            detect_install_kind_from(
                Some(Path::new(r"C:\Users\test\Downloads\ringpulse.exe")),
                true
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
