//! Windows 11 原生系统集成：单实例互斥锁、HKCU 开机静默自启注册表读写 + WinRT 原生 Toast 桌面通知。

#[cfg(target_os = "windows")]
mod native {
    use std::path::PathBuf;
    use std::sync::Once;
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError,
        LPARAM, WPARAM,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_DWORD,
        REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
        RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
    use windows::core::{HSTRING, PCWSTR};

    use crate::platform::win32::WM_RINGPULSE_WAKE_MSG;

    const SINGLE_INSTANCE_MUTEX: &str = "Local\\RingPulseSingleInstance_v1";
    const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const STARTUP_APPROVED_RUN_SUBKEY: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
    const APP_VALUE_NAME: &str = "ringpulse";
    const APP_USER_MODEL_ID: &str = "RingPulse.App";
    const AUMID_REG_SUBKEY: &str = "Software\\Classes\\AppUserModelId\\RingPulse.App";
    const FALLBACK_AUMID: &str =
        "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe";
    const INTERNET_SETTINGS_SUBKEY: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
    const INNO_UNINSTALL_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{9E5A3D4B-7C12-4F81-A6B4-5E2C8D19F0A7}_is1";
    const TOAST_ICON_PNG: &[u8] = include_bytes!("../../assets/ringpulse_64.png");

    static INSTANCE_MUTEX_HANDLE: AtomicIsize = AtomicIsize::new(0);
    static TOAST_IDENTITY_ONCE: Once = Once::new();

    /// 进程主线程建窗/创建托盘前同步绑定显式 AppUserModelID（避免后台线程竞态）
    pub fn set_process_app_user_model_id() {
        let aumid_wide = to_wide_null(APP_USER_MODEL_ID);
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(aumid_wide.as_ptr())) };
    }

    pub fn has_launch_at_login_registry_entry() -> bool {
        read_launch_at_login_command().is_some()
    }

    fn to_wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// 进程单实例互斥保护：防止多开产生重叠贴边栏、双托盘图标与热键争用；若已运行则唤醒现有实例浮层。
    pub fn acquire_single_instance_lock() -> bool {
        let wide_name = to_wide_null(SINGLE_INSTANCE_MUTEX);
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide_name.as_ptr())) };
        let Ok(mutex) = handle else {
            return true;
        };
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_running {
            for title_str in ["ringpulse-panel", "ringpulse"] {
                let title = to_wide_null(title_str);
                if let Ok(existing_hwnd) =
                    unsafe { FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) }
                    && !existing_hwnd.0.is_null()
                {
                    unsafe {
                        let _ = PostMessageW(
                            existing_hwnd,
                            WM_RINGPULSE_WAKE_MSG,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                    break;
                }
            }
            unsafe {
                let _ = CloseHandle(mutex);
            }
            return false;
        }
        INSTANCE_MUTEX_HANDLE.store(mutex.0 as isize, Ordering::SeqCst);
        true
    }

    /// 读取当前 HKCU\...\Run\ringpulse 注册表自启命令行（未注册返回 None）
    pub fn read_launch_at_login_command() -> Option<String> {
        let subkey = to_wide_null(RUN_SUBKEY);
        let value_name = to_wide_null(APP_VALUE_NAME);
        let mut hkey = HKEY::default();
        let open_res = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if open_res != ERROR_SUCCESS {
            return None;
        }
        let mut reg_type = REG_VALUE_TYPE::default();
        let mut byte_len: u32 = 0;
        let query_len = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut reg_type),
                None,
                Some(&mut byte_len),
            )
        };
        if query_len != ERROR_SUCCESS || byte_len < 2 {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let query_val = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&mut byte_len),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if query_val != ERROR_SUCCESS {
            return None;
        }
        let u16_len = (byte_len as usize / 2).min(buf.len());
        let trimmed = &buf[..u16_len];
        let end = trimmed
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(trimmed.len());
        Some(String::from_utf16_lossy(&trimmed[..end]))
    }

    fn clear_startup_approved_override() {
        let subkey = to_wide_null(STARTUP_APPROVED_RUN_SUBKEY);
        let value_name = to_wide_null(APP_VALUE_NAME);
        let mut hkey = HKEY::default();
        let open_res = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if open_res == ERROR_SUCCESS {
            let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr())) };
            unsafe {
                let _ = RegCloseKey(hkey);
            }
        }
    }

    /// 同步写入或移除 HKCU\Software\Microsoft\Windows\CurrentVersion\Run 自启项
    pub fn sync_launch_at_login(enabled: bool) -> Result<(), String> {
        let subkey = to_wide_null(RUN_SUBKEY);
        let value_name = to_wide_null(APP_VALUE_NAME);
        let mut hkey = HKEY::default();
        let open_res = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if open_res != ERROR_SUCCESS {
            return Err(format!("打开自启注册表失败: {:?}", open_res));
        }

        let result = if enabled {
            match std::env::current_exe() {
                Ok(exe_path) => {
                    let command = super::format_launch_at_login_command(&exe_path);
                    let wide_cmd = to_wide_null(&command);
                    let bytes = unsafe {
                        std::slice::from_raw_parts(
                            wide_cmd.as_ptr().cast::<u8>(),
                            wide_cmd.len() * 2,
                        )
                    };
                    let set_res = unsafe {
                        RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes))
                    };
                    if set_res == ERROR_SUCCESS {
                        clear_startup_approved_override();
                        Ok(())
                    } else {
                        Err(format!("写入自启注册表失败: {:?}", set_res))
                    }
                }
                Err(err) => Err(format!("获取程序路径失败: {err}")),
            }
        } else {
            let del_res = unsafe { RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr())) };
            if del_res == ERROR_SUCCESS || del_res == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("移除自启注册表失败: {:?}", del_res))
            }
        };

        unsafe {
            let _ = RegCloseKey(hkey);
        }
        result
    }

    /// 启动时自动核验并自愈注册表自启项（处理 Debug->Release 路径迁移或手动修改 config.toml 后的不一致）
    pub fn reconcile_launch_at_login_on_startup(enabled: bool) {
        let current_reg = read_launch_at_login_command();
        if enabled {
            let expected = std::env::current_exe()
                .ok()
                .map(|path| super::format_launch_at_login_command(&path));
            if current_reg != expected {
                let _ = sync_launch_at_login(true);
            }
        } else if current_reg.is_some() {
            let _ = sync_launch_at_login(false);
        }
    }

    fn set_reg_sz(hkey: HKEY, name: &str, value: &str) {
        let name_wide = to_wide_null(name);
        let value_wide = to_wide_null(value);
        let bytes = unsafe {
            std::slice::from_raw_parts(value_wide.as_ptr().cast::<u8>(), value_wide.len() * 2)
        };
        let _ = unsafe { RegSetValueExW(hkey, PCWSTR(name_wide.as_ptr()), 0, REG_SZ, Some(bytes)) };
    }

    fn ensure_toast_icon_file() -> Option<PathBuf> {
        let base_dir = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|dir| dir.join("ringpulse"))?;
        let _ = std::fs::create_dir_all(&base_dir);
        let icon_path = base_dir.join("ringpulse_toast.png");
        let needs_write = std::fs::metadata(&icon_path)
            .map(|meta| meta.len() != TOAST_ICON_PNG.len() as u64)
            .unwrap_or(true);
        if needs_write {
            let _ = std::fs::write(&icon_path, TOAST_ICON_PNG);
        }
        icon_path.exists().then_some(icon_path)
    }

    /// 注册当前用户级 `RingPulse.App` AUMID（免管理员权限，每进程仅执行一次磁盘与注册表写入）
    pub fn ensure_toast_identity_registered() {
        TOAST_IDENTITY_ONCE.call_once(|| {
            let subkey = to_wide_null(AUMID_REG_SUBKEY);
            let mut hkey = HKEY::default();
            let create_res = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(subkey.as_ptr()),
                    0,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut hkey,
                    None,
                )
            };
            if create_res != ERROR_SUCCESS {
                return;
            }
            set_reg_sz(hkey, "DisplayName", "RingPulse");
            set_reg_sz(hkey, "IconBackgroundColor", "FF181A20");
            if let Some(icon_path) = ensure_toast_icon_file() {
                let raw = icon_path.display().to_string();
                let normalized = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
                set_reg_sz(hkey, "IconUri", normalized);
            }
            unsafe {
                let _ = RegCloseKey(hkey);
            }
        });
    }

    /// 异步推送 Win11 原生 Toast 通知（优先使用已注册的 RingPulse 身份与图标，零阻塞 UI 渲染）
    pub fn send_windows_toast(title: String, body: String) {
        std::thread::spawn(move || {
            ensure_toast_identity_registered();
            let xml = super::format_toast_xml(&title, &body);
            let Ok(doc) = XmlDocument::new() else {
                return;
            };
            if doc.LoadXml(&HSTRING::from(xml)).is_err() {
                return;
            }
            let Ok(notification) = ToastNotification::CreateToastNotification(&doc) else {
                return;
            };
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
                APP_USER_MODEL_ID,
            ))
            .or_else(|_| {
                ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(FALLBACK_AUMID))
            });
            if let Ok(notifier) = notifier {
                let _ = notifier.Show(&notification);
            }
        });
    }

    /// 读取 Windows 系统代理（Clash / v2rayN 等工具开启「系统代理」时写入的 Internet Settings）
    pub fn read_windows_system_proxy() -> Option<String> {
        let subkey = to_wide_null(INTERNET_SETTINGS_SUBKEY);
        let mut hkey = HKEY::default();
        let open_res = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if open_res != ERROR_SUCCESS {
            return None;
        }

        let enable_name = to_wide_null("ProxyEnable");
        let mut reg_type = REG_VALUE_TYPE::default();
        let mut enabled: u32 = 0;
        let mut dword_len = std::mem::size_of::<u32>() as u32;
        let enable_res = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(enable_name.as_ptr()),
                None,
                Some(&mut reg_type),
                Some((&mut enabled as *mut u32).cast::<u8>()),
                Some(&mut dword_len),
            )
        };
        if enable_res != ERROR_SUCCESS || reg_type != REG_DWORD || enabled == 0 {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return None;
        }

        let server_name = to_wide_null("ProxyServer");
        let mut byte_len: u32 = 0;
        let query_len = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(server_name.as_ptr()),
                None,
                Some(&mut reg_type),
                None,
                Some(&mut byte_len),
            )
        };
        if query_len != ERROR_SUCCESS || !matches!(reg_type, REG_SZ | REG_EXPAND_SZ) || byte_len < 2
        {
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return None;
        }
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let query_val = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(server_name.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&mut byte_len),
            )
        };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if query_val != ERROR_SUCCESS || !matches!(reg_type, REG_SZ | REG_EXPAND_SZ) {
            return None;
        }
        let u16_len = (byte_len as usize / 2).min(buf.len());
        let trimmed = &buf[..u16_len];
        let end = trimmed
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(trimmed.len());
        let raw = String::from_utf16_lossy(&trimmed[..end]);
        super::parse_windows_proxy_server(&raw)
    }

    /// 读取 Inno Setup 卸载注册表项记录的 `InstallLocation`（用于精确区分安装版与便携版）
    pub fn read_inno_install_location() -> Option<PathBuf> {
        let subkey = to_wide_null(INNO_UNINSTALL_SUBKEY);
        let value_name = to_wide_null("InstallLocation");
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let mut hkey = HKEY::default();
            let res =
                unsafe { RegOpenKeyExW(root, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey) };
            if res != ERROR_SUCCESS {
                continue;
            }
            let mut reg_type = REG_VALUE_TYPE::default();
            let mut byte_len: u32 = 0;
            let qlen = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR(value_name.as_ptr()),
                    None,
                    Some(&mut reg_type),
                    None,
                    Some(&mut byte_len),
                )
            };
            if qlen != ERROR_SUCCESS || !matches!(reg_type, REG_SZ | REG_EXPAND_SZ) || byte_len < 2
            {
                unsafe {
                    let _ = RegCloseKey(hkey);
                }
                continue;
            }
            let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
            let qval = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR(value_name.as_ptr()),
                    None,
                    Some(&mut reg_type),
                    Some(buf.as_mut_ptr().cast::<u8>()),
                    Some(&mut byte_len),
                )
            };
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            if qval != ERROR_SUCCESS || !matches!(reg_type, REG_SZ | REG_EXPAND_SZ) {
                continue;
            }
            let u16_len = (byte_len as usize / 2).min(buf.len());
            let trimmed = &buf[..u16_len];
            let end = trimmed
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(trimmed.len());
            let raw = String::from_utf16_lossy(&trimmed[..end]);
            let clean = raw.trim();
            if !clean.is_empty() {
                return Some(PathBuf::from(clean));
            }
        }
        None
    }
}

#[cfg(not(target_os = "windows"))]
mod native {
    use std::path::PathBuf;

    pub fn acquire_single_instance_lock() -> bool {
        true
    }

    pub fn sync_launch_at_login(_enabled: bool) -> Result<(), String> {
        Ok(())
    }

    pub fn reconcile_launch_at_login_on_startup(_enabled: bool) {}

    pub fn set_process_app_user_model_id() {}

    pub fn has_launch_at_login_registry_entry() -> bool {
        false
    }

    pub fn ensure_toast_identity_registered() {}

    pub fn send_windows_toast(_title: String, _body: String) {}

    pub fn read_windows_system_proxy() -> Option<String> {
        None
    }

    pub fn read_inno_install_location() -> Option<PathBuf> {
        None
    }
}

pub use native::*;

fn escape_toast_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub fn format_toast_xml(title: &str, body: &str) -> String {
    format!(
        "<toast duration=\"short\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape_toast_xml(title),
        escape_toast_xml(body)
    )
}

/// 从设置页手动触发一条原生测试通知
pub fn send_test_notification() {
    send_windows_toast(
        "RingPulse 通知测试".to_string(),
        "桌面通知已就绪，低余量预警与满血重置提醒将通过此处推送".to_string(),
    );
}

/// 构造 Windows Run 自启命令行（自动剥离 `\\?\` 扩展路径前缀并包裹双引号）
pub fn format_launch_at_login_command(exe_path: &std::path::Path) -> String {
    let raw = exe_path.display().to_string();
    let normalized = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    format!("\"{normalized}\" --minimized")
}

/// 在系统默认浏览器中异步打开外部链接（强制校验 `http(s)://` 协议白名单，绝不阻塞渲染线程）
pub fn open_external_url(url: impl Into<String>) {
    let url = url.into();
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return;
    }
    let safe_url = trimmed.to_string();
    std::thread::spawn(move || {
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("explorer.exe")
                .arg(&safe_url)
                .spawn();
        }
    });
}

/// 在 Windows 文件资源管理器中异步打开指定目录
pub fn open_folder_in_explorer(dir: std::path::PathBuf) {
    std::thread::spawn(move || {
        #[cfg(target_os = "windows")]
        {
            let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
        }
    });
}

/// 解析 Windows `ProxyServer` 注册表值（兼容 `127.0.0.1:7890` 与 `http=...;https=...` 多协议格式）
pub fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        for part in trimmed.split(';') {
            if let Some((scheme, addr)) = part.split_once('=') {
                let s = scheme.trim().to_ascii_lowercase();
                let a = addr.trim();
                if a.is_empty() {
                    continue;
                }
                if s == "https" {
                    https_val = Some(a);
                } else if s == "http" {
                    http_val = Some(a);
                }
            }
        }
        https_val.or(http_val)?
    } else {
        trimmed
    };
    if candidate.contains("://") {
        Some(candidate.to_string())
    } else {
        Some(format!("http://{candidate}"))
    }
}

fn normalize_windows_path_for_env(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

/// 拉起 Inno Setup 安装包静默覆盖升级并在完成后自动重启（全程通过环境变量传参，彻底免疫引号/特殊字符；失败时自动拉起原程序兜底）
pub fn launch_installer_upgrade(
    installer_path: &std::path::Path,
    preferred_launch_exe: &std::path::Path,
    fallback_exe: &std::path::Path,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let pid = std::process::id();
        let script = format!(
            "$ErrorActionPreference='SilentlyContinue'; \
             Wait-Process -Id {pid} -Timeout 15; \
             $p = Start-Process -FilePath $env:RP_INST -ArgumentList '/SILENT','/CLOSEAPPLICATIONS','/NORESTART' -Wait -PassThru; \
             Remove-Item -LiteralPath $env:RP_INST -Force; \
             if ($p -and $p.ExitCode -eq 0 -and (Test-Path -LiteralPath $env:RP_TARGET)) {{ \
               Start-Process -FilePath $env:RP_TARGET; \
             }} elseif (Test-Path -LiteralPath $env:RP_FALLBACK) {{ \
               Start-Process -FilePath $env:RP_FALLBACK; \
             }}"
        );
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .env("RP_INST", normalize_windows_path_for_env(installer_path))
            .env(
                "RP_TARGET",
                normalize_windows_path_for_env(preferred_launch_exe),
            )
            .env("RP_FALLBACK", normalize_windows_path_for_env(fallback_exe))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| format!("启动安装程序失败: {err}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (installer_path, preferred_launch_exe, fallback_exe);
        Err("仅支持 Windows 平台自动升级".to_string())
    }
}

/// 便携版安全替换升级：等待当前进程退出后覆盖原 exe 并拉起新版（全程通过环境变量传参，失败时清理暂存文件并拉起原程序兜底）
pub fn launch_portable_self_replace(
    staged_exe: &std::path::Path,
    target_exe: &std::path::Path,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let pid = std::process::id();
        let script = format!(
            "$ErrorActionPreference='SilentlyContinue'; \
             Wait-Process -Id {pid} -Timeout 15; \
             $moved = $false; \
             for ($i = 0; $i -lt 24; $i++) {{ \
               try {{ Move-Item -LiteralPath $env:RP_STAGED -Destination $env:RP_TARGET -Force -ErrorAction Stop; $moved = $true; break }} \
               catch {{ Start-Sleep -Milliseconds 250 }} \
             }}; \
             if (-not $moved) {{ Remove-Item -LiteralPath $env:RP_STAGED -Force }}; \
             if (Test-Path -LiteralPath $env:RP_TARGET) {{ \
               Start-Process -FilePath $env:RP_TARGET; \
             }}"
        );
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .env("RP_STAGED", normalize_windows_path_for_env(staged_exe))
            .env("RP_TARGET", normalize_windows_path_for_env(target_exe))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|err| format!("启动便携版替换脚本失败: {err}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (staged_exe, target_exe);
        Err("仅支持 Windows 平台自动升级".to_string())
    }
}

use std::collections::HashSet;

use crate::data::model::{AccountQuota, QuotaWindow};
use crate::ui::format::format_account_heading;

/// 满血重置校验的本地时钟漂移容差（秒）
const RESET_CLOCK_SKEW_SECS: i64 = 60;
/// 未到旧周期重置点时，仅当新 reset_at 明确跨越至少 30 分钟进入下一周期才视为真实提前重置
const RESET_NEW_CYCLE_MIN_ADVANCE_SECS: i64 = 1_800;

/// 格式化通知文案中的剩余百分比，与界面 `format_compact_pct` 保持一致（`0 < rem < 1` 显示 `<1%`）
fn format_toast_remaining_pct(rem: f32) -> String {
    if rem > 0.0 && rem < 1.0 {
        "<1%".to_string()
    } else {
        format!("{rem:.0}%")
    }
}

/// 校验从低余量（<=30%）跃升至高余量（>=90%）是否为真实的周期重置，防止未到期同周期的脏数据/缺失字段/禁用桶误报「额度已满血重置」
pub(crate) fn is_confirmed_quota_reset(
    prev_win: &QuotaWindow,
    next_win: &QuotaWindow,
    now_secs: i64,
) -> bool {
    let Some(prev_reset) = prev_win.reset_at else {
        return true;
    };
    if now_secs >= prev_reset - RESET_CLOCK_SKEW_SECS {
        return true;
    }
    next_win
        .reset_at
        .is_some_and(|next_reset| next_reset > prev_reset + RESET_NEW_CYCLE_MIN_ADVANCE_SECS)
}

/// 比对前后两次配额快照，触发低额度预警与满血重置提醒（E2）
pub fn dispatch_quota_toasts(
    prev_list: &[AccountQuota],
    next_list: &[AccountQuota],
    notified_keys: &mut HashSet<String>,
) {
    let now_secs = chrono::Utc::now().timestamp();
    for (title, body) in collect_quota_toasts_at(prev_list, next_list, notified_keys, now_secs) {
        send_windows_toast(title, body);
    }
}

/// 纯函数收集待推送配额通知（支持确定性时间戳单测，无桌面弹窗副作用）
pub(crate) fn collect_quota_toasts_at(
    prev_list: &[AccountQuota],
    next_list: &[AccountQuota],
    notified_keys: &mut HashSet<String>,
    now_secs: i64,
) -> Vec<(String, String)> {
    let mut toasts = Vec::new();
    // 防止长期常驻运行后已过期周期去重键无限累积（不盲目保留历史 None 键）
    if notified_keys.len() > 256 {
        let active_resets: HashSet<String> = next_list
            .iter()
            .flat_map(|q| q.pools.iter())
            .flat_map(|p| [&p.short_window, &p.long_window].into_iter().flatten())
            .filter_map(|w| w.reset_at.map(|ts| format!("Some({ts})")))
            .collect();
        notified_keys.retain(|key| active_resets.iter().any(|suffix| key.ends_with(suffix)));
    }
    for next_quota in next_list {
        let Some(prev_quota) = prev_list
            .iter()
            .find(|item| item.account_id == next_quota.account_id)
        else {
            continue;
        };
        // 严禁基于时间倒退的旧缓存快照触发任何阈值预警或满血重置提醒
        if prev_quota.synced_at > 0
            && next_quota.synced_at > 0
            && next_quota.synced_at < prev_quota.synced_at
        {
            continue;
        }
        let heading = format_account_heading(next_quota);
        for next_pool in &next_quota.pools {
            let Some(prev_pool) = prev_quota
                .pools
                .iter()
                .find(|pool| pool.pool_name == next_pool.pool_name)
            else {
                continue;
            };
            for (prev_opt, next_opt) in [
                (&prev_pool.short_window, &next_pool.short_window),
                (&prev_pool.long_window, &next_pool.long_window),
            ] {
                if let (Some(prev_win), Some(next_win)) = (prev_opt, next_opt) {
                    check_window_toast(
                        notified_keys,
                        &mut toasts,
                        &next_quota.account_id,
                        &heading,
                        next_pool.pool_name.as_deref(),
                        prev_win,
                        next_win,
                        now_secs,
                    );
                }
            }
        }
    }
    toasts
}

/// 四阶额度桌面通知：与 5 级健康色阶对齐（25% 注意 / 10% 告急 / 0% 耗尽 / 满血重置恢复）
#[allow(clippy::too_many_arguments)]
fn check_window_toast(
    notified_keys: &mut HashSet<String>,
    toasts: &mut Vec<(String, String)>,
    account_id: &str,
    heading: &str,
    pool_name: Option<&str>,
    prev_win: &QuotaWindow,
    next_win: &QuotaWindow,
    now_secs: i64,
) {
    let scope = match pool_name {
        Some(pool) => format!("{pool} {}", next_win.label),
        None => next_win.label.clone(),
    };
    let prev_rem = prev_win.remaining_pct();
    let next_rem = next_win.remaining_pct();
    let next_rem_label = format_toast_remaining_pct(next_rem);

    // 当窗口重新进入消耗态（<80%）时释放旧周期满血重置去重键，确保下一周期 reset_at==None 也能正常通知
    if next_rem < 80.0 {
        let reset_prefix = format!("reset:{account_id}:{scope}:");
        notified_keys.retain(|key| !key.starts_with(&reset_prefix));
    }

    if prev_rem > 0.1 && next_rem <= 0.1 {
        let key = format!("exhausted:{account_id}:{scope}:{:?}", next_win.reset_at);
        if notified_keys.insert(key) {
            toasts.push((
                format!("{heading} 额度已耗尽"),
                format!("{scope} 剩余 0%，请切换其他订阅继续使用"),
            ));
        }
    } else if prev_rem > 10.0 && next_rem <= 10.0 {
        let key = format!("critical:{account_id}:{scope}:{:?}", next_win.reset_at);
        if notified_keys.insert(key) {
            toasts.push((
                format!("{heading} 额度告急"),
                format!("{scope} 仅剩 {next_rem_label}，即将耗尽"),
            ));
        }
    } else if prev_rem > 25.0 && next_rem <= 25.0 {
        let key = format!("warn25:{account_id}:{scope}:{:?}", next_win.reset_at);
        if notified_keys.insert(key) {
            toasts.push((
                format!("{heading} 额度注意"),
                format!("{scope} 剩余 {next_rem_label}，请注意控制消耗节奏"),
            ));
        }
    } else if prev_rem <= 30.0
        && next_rem >= 90.0
        && is_confirmed_quota_reset(prev_win, next_win, now_secs)
    {
        let cycle_marker = prev_win.reset_at.or(next_win.reset_at);
        let key = format!("reset:{account_id}:{scope}:{cycle_marker:?}");
        if notified_keys.insert(key) {
            toasts.push((
                format!("{heading} 额度已满血重置"),
                format!("{scope} 当前已恢复至 {next_rem_label}"),
            ));
        }
    }
}
