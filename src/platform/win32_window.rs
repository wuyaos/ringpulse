//! Win32 窗口样式、SetWindowCompositionAttribute 实时高斯磨砂 + DWMWCP_ROUND 原生圆角、高清 DPI 任务栏图标与工作区封装。

use std::sync::OnceLock;

use crate::data::model::PanelMaterial;

use super::PhysicalRect;

#[derive(Debug, Clone, Copy, Default)]
struct BorderInsets {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMSBT_AUTO, DWMSBT_NONE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        DWMWCP_ROUNDSMALL, DwmFlush, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST,
        MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
    };
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    use windows::Win32::UI::HiDpi::{
        GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClientRect, GetCursorPos,
        GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HWND_NOTOPMOST,
        HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsWindowVisible, LR_DEFAULTCOLOR,
        LR_SHARED, LoadImageW, SM_CXICON, SM_CXSMICON, SM_SWAPBUTTON, SW_HIDE, SW_RESTORE, SW_SHOW,
        SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_SETICON,
        WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WindowFromPoint,
    };
    use windows::core::{PCSTR, w};

    #[repr(C)]
    struct AccentPolicy {
        accent_state: i32,
        accent_flags: u32,
        gradient_color: u32, // AABBGGRR
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut AccentPolicy,
        cb_data: usize,
    }

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: i32 = 0;
    const ACCENT_ENABLE_BLURBEHIND: i32 = 3;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: i32 = 4;

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

    static SWCA_FN: OnceLock<Option<SetWindowCompositionAttributeFn>> = OnceLock::new();

    fn resolve_swca() -> Option<SetWindowCompositionAttributeFn> {
        *SWCA_FN.get_or_init(|| unsafe {
            let module = GetModuleHandleW(w!("user32.dll")).ok()?;
            let proc = GetProcAddress(
                module,
                PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()),
            )?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                SetWindowCompositionAttributeFn,
            >(proc))
        })
    }

    fn apply_accent_policy(hwnd: HWND, mut policy: AccentPolicy) {
        if let Some(swca) = resolve_swca() {
            let mut data = WindowCompositionAttribData {
                attrib: WCA_ACCENT_POLICY,
                pv_data: &raw mut policy,
                cb_data: std::mem::size_of::<AccentPolicy>(),
            };
            unsafe {
                let _ = swca(hwnd, &raw mut data);
            }
        }
    }

    fn to_hwnd(raw: isize) -> HWND {
        HWND(raw as *mut std::ffi::c_void)
    }

    /// 移除 Win32 原生非客户区系统按钮位，彻底消除右上角幽灵 `[×]`
    pub fn strip_native_caption_buttons(raw: isize) {
        let hwnd = to_hwnd(raw);
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let mask = (WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0) as isize;
            let next = current & !mask;
            if next != current {
                let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    /// 贴边微签栏收起为 4px 细条时切换纯 WS_POPUP（解除 Windows 内核对 WS_CAPTION 的 ~45px 最小高度限制，顶/底贴边精确收至 4px）；
    /// 展开时恢复 WS_CAPTION | WS_THICKFRAME 保留完整 Win11 原生柔和阴影与 Acrylic 磨砂圆角。
    pub fn set_retracted_strip_style(raw: isize, retracted: bool) {
        let hwnd = to_hwnd(raw);
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let frame_bits = (WS_CAPTION.0 | WS_THICKFRAME.0) as isize;
            let popup_bit = WS_POPUP.0 as isize;
            let button_bits = (WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0) as isize;
            let next = if retracted {
                (current & !(frame_bits | button_bits)) | popup_bit
            } else {
                ((current & !popup_bit) | frame_bits) & !button_bits
            };
            if next != current {
                let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    /// 贴边微签栏、托盘浮层与右键菜单窗启用 WS_EX_TOOLWINDOW 避免占用任务栏与 Alt+Tab
    pub fn set_tool_window_style(raw: isize, tool_window: bool) {
        strip_native_caption_buttons(raw);
        let hwnd = to_hwnd(raw);
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let tool_flag = WS_EX_TOOLWINDOW.0 as isize;
            let app_flag = WS_EX_APPWINDOW.0 as isize;
            let next = if tool_window {
                (current | tool_flag) & !app_flag
            } else {
                (current | app_flag) & !tool_flag
            };
            if next == current {
                return;
            }
            let was_visible = IsWindowVisible(hwnd).as_bool();
            if was_visible {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            if was_visible {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// 独立可交互单卡弹窗样式（`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`，显式清除 `WS_EX_TRANSPARENT`）：
    /// 允许鼠标直接移入点击单卡刷新按钮，同时绝不抢夺前台应用焦点、绝不占用任务栏。
    pub fn set_popover_no_activate_style(raw: isize) {
        strip_native_caption_buttons(raw);
        let hwnd = to_hwnd(raw);
        unsafe {
            let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let add_flags = (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as isize;
            let clear_flags = (WS_EX_APPWINDOW.0 | WS_EX_TRANSPARENT.0) as isize;
            let next = (current | add_flags) & !clear_flags;
            if next != current {
                let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }

    pub fn is_left_mouse_button_down() -> bool {
        let primary_vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
            VK_RBUTTON.0 as i32
        } else {
            VK_LBUTTON.0 as i32
        };
        unsafe { (GetAsyncKeyState(primary_vk) as u16 & 0x8000) != 0 }
    }

    pub fn is_right_mouse_button_down() -> bool {
        let secondary_vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
            VK_LBUTTON.0 as i32
        } else {
            VK_RBUTTON.0 as i32
        };
        unsafe { (GetAsyncKeyState(secondary_vk) as u16 & 0x8000) != 0 }
    }

    pub fn is_escape_key_down() -> bool {
        unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 }
    }

    pub fn is_window_foreground(raw: isize) -> bool {
        unsafe { GetForegroundWindow() == to_hwnd(raw) }
    }

    /// 精确按可见客户区（剔除 Win11 隐形 11px DWM 阴影框）判定光标是否停留在微签胶囊内
    pub fn is_cursor_inside_window(raw: isize) -> bool {
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor).is_err() } {
            return false;
        }
        let margin = (4.0 * dpi_scale(raw)).round().max(4.0) as i32;
        if let Some(client) = get_client_screen_rect(raw) {
            return cursor.x >= client.x - margin
                && cursor.x <= client.right() + margin
                && cursor.y >= client.y - margin
                && cursor.y <= client.bottom() + margin;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(to_hwnd(raw), &mut rect).is_err() } {
            return false;
        }
        cursor.x >= rect.left - margin
            && cursor.x <= rect.right + margin
            && cursor.y >= rect.top - margin
            && cursor.y <= rect.bottom + margin
    }

    /// 校验指定屏幕物理点下最顶层的可见窗口就是目标 `hwnd`（防止非置顶贴边栏被其他应用遮挡时误触发悬浮单卡）
    pub fn is_window_at_point_unobstructed(raw: isize, x: i32, y: i32) -> bool {
        let target = to_hwnd(raw);
        unsafe {
            let hit = WindowFromPoint(POINT { x, y });
            if hit.0.is_null() {
                return false;
            }
            if hit == target {
                return true;
            }
            GetAncestor(hit, GA_ROOT) == target
        }
    }

    /// Win32 DirectComposition 适配版高通透实时高斯磨砂 + 事后施加 DWMWCP_ROUND 原生抗锯齿圆角：
    /// - 关键修复：在 Win11 22H2~26H2 (Build 22621~26300) 的 DirectComposition 窗口上，必须设置 `DWMSBT_AUTO (0)`
    ///   且 `ACCENT_ENABLE_ACRYLICBLURBEHIND (4)` 的 `accent_flags = 0`（严禁设 `DWMSBT_NONE (1)` 或调用 `DwmExtendFrameIntoClientArea(-1)`，否则 DWM 会彻底关闭模糊合成！）；
    /// - 同时通过 `DWMWA_BORDER_COLOR = DWMWA_COLOR_NONE` 消除系统默认灰白硬边，由 GPUI 渲染磨砂高光边缘。
    pub fn apply_dwm_backdrop(
        raw: isize,
        material: PanelMaterial,
        opacity_pct: u8,
        compact_corners: bool,
        actively_dragging: bool,
    ) {
        let hwnd = to_hwnd(raw);
        let dark_mode: i32 = 1;
        let auto_backdrop: i32 = DWMSBT_AUTO.0;
        let none_backdrop: i32 = DWMSBT_NONE.0;
        let no_border: u32 = DWMWA_COLOR_NONE;
        let corner_pref = if compact_corners {
            DWMWCP_ROUNDSMALL
        } else {
            DWMWCP_ROUND
        };
        let op = opacity_pct.min(100) as u32;

        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark_mode).cast(),
                std::mem::size_of::<i32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const no_border).cast(),
                std::mem::size_of::<u32>() as u32,
            );

            match material {
                PanelMaterial::Solid => {
                    apply_accent_policy(
                        hwnd,
                        AccentPolicy {
                            accent_state: ACCENT_DISABLED,
                            accent_flags: 0,
                            gradient_color: 0,
                            animation_id: 0,
                        },
                    );
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_SYSTEMBACKDROP_TYPE,
                        (&raw const none_backdrop).cast(),
                        std::mem::size_of::<i32>() as u32,
                    );
                }
                PanelMaterial::Acrylic | PanelMaterial::Mica | PanelMaterial::MicaAlt => {
                    // 必须保持 DWMSBT_AUTO (0)，DirectComposition 透明交换链与 SWCA 实时磨砂才能正常合成
                    let _ = DwmSetWindowAttribute(
                        hwnd,
                        DWMWA_SYSTEMBACKDROP_TYPE,
                        (&raw const auto_backdrop).cast(),
                        std::mem::size_of::<i32>() as u32,
                    );
                    if op == 0 {
                        // 0% 全透明悬浮模式：完全关闭模糊与底色遮罩，100% 直透桌面背景
                        apply_accent_policy(
                            hwnd,
                            AccentPolicy {
                                accent_state: ACCENT_DISABLED,
                                accent_flags: 0,
                                gradient_color: 0,
                                animation_id: 0,
                            },
                        );
                    } else {
                        let (bgr, alpha_byte) = match material {
                            // 深邃磨砂：1%..=100% 单调线性缩放，低值真实通透无高底噪黑垫
                            PanelMaterial::Acrylic => {
                                (0x0024_2220_u32, (op * 224 / 100).clamp(2, 236))
                            }
                            // 云母深槽：1%..=100% 单调线性缩放
                            PanelMaterial::MicaAlt => {
                                (0x001B_1918_u32, (op * 242 / 100).clamp(4, 248))
                            }
                            // 清透冰晶：更高透光度的轻盈磨砂
                            PanelMaterial::Mica => {
                                (0x002B_2825_u32, (op * 155 / 100).clamp(1, 180))
                            }
                            PanelMaterial::Solid => unreachable!(),
                        };
                        let (accent_state, accent_flags) = if actively_dragging {
                            (ACCENT_ENABLE_BLURBEHIND, 2)
                        } else {
                            (ACCENT_ENABLE_ACRYLICBLURBEHIND, 0)
                        };
                        apply_accent_policy(
                            hwnd,
                            AccentPolicy {
                                accent_state,
                                accent_flags,
                                gradient_color: (alpha_byte << 24) | bgr,
                                animation_id: 0,
                            },
                        );
                    }
                }
            }

            // 必须在 SetWindowCompositionAttribute 之后施加圆角，保证硬件抗锯齿圆角与原生阴影裁切生效
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner_pref).cast(),
                std::mem::size_of_val(&corner_pref) as u32,
            );
        }
    }

    /// 等待下一次 DWM 硬件 VSync 合成边界（精准对齐 60/120/144/240Hz 显示器刷新率，消除 Windows 15.6ms 内核定时器抖动）；
    /// 须在后台线程调用；锁屏/RDP 等 DwmFlush 立即返回或失败场景自动回退 8ms 防空转。
    pub fn wait_dwm_vsync() {
        let started = std::time::Instant::now();
        let ok = unsafe { DwmFlush().is_ok() };
        if !ok || started.elapsed() < std::time::Duration::from_millis(2) {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }

    /// 空闲态温和修剪进程物理工作集（15s 节流防高频抖动），回收启动期与隐藏窗口的冷分页以降低常驻内存
    pub fn trim_process_working_set() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LAST_TRIM_MS: AtomicU64 = AtomicU64::new(0);
        let now_ms = crate::platform::win32::now_epoch_ms();
        let prev = LAST_TRIM_MS.load(Ordering::Relaxed);
        if prev > 0 && now_ms.saturating_sub(prev) < 15_000 {
            return;
        }
        LAST_TRIM_MS.store(now_ms, Ordering::Relaxed);
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }

    pub fn dpi_scale(raw: isize) -> f32 {
        let dpi = unsafe { GetDpiForWindow(to_hwnd(raw)) };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    }

    /// 读取指定物理屏幕点所在显示器的有效 DPI 缩放（多屏不同缩放下右键菜单与跨屏拖拽尺寸 100% 精准）
    pub fn dpi_scale_at_point(x: i32, y: i32, fallback_hwnd: isize) -> f32 {
        let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
            && dpi_x > 0
        {
            return dpi_x as f32 / 96.0;
        }
        dpi_scale(fallback_hwnd)
    }

    pub fn hide_window(raw: isize) {
        unsafe {
            let _ = ShowWindow(to_hwnd(raw), SW_HIDE);
        }
    }

    pub fn show_window_no_activate(raw: isize) {
        let hwnd = to_hwnd(raw);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    pub fn show_and_focus_window(raw: isize) {
        let hwnd = to_hwnd(raw);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }

    /// 按窗口实时 DPI 请求原生高清任务栏/Alt+Tab 图标帧（150% DPI 精确取 48x48 / 24x24）
    pub fn apply_window_icon(raw: isize) {
        let hwnd = to_hwnd(raw);
        unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            let instance: HINSTANCE = module.into();
            let dpi = match GetDpiForWindow(hwnd) {
                0 => 96,
                val => val,
            };
            let big_px = GetSystemMetricsForDpi(SM_CXICON, dpi).max(32);
            let small_px = GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16);
            for (slot, pixels) in [(ICON_BIG, big_px), (ICON_SMALL, small_px)] {
                if let Ok(icon) = LoadImageW(
                    instance,
                    windows::core::PCWSTR(1 as _),
                    IMAGE_ICON,
                    pixels,
                    pixels,
                    LR_DEFAULTCOLOR | LR_SHARED,
                ) {
                    let _ = SendMessageW(
                        hwnd,
                        WM_SETICON,
                        WPARAM(slot as usize),
                        LPARAM(icon.0 as isize),
                    );
                }
            }
        }
    }

    pub fn set_always_on_top(raw: isize, on_top: bool) {
        let insert_after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        unsafe {
            let _ = SetWindowPos(
                to_hwnd(raw),
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    fn read_border_insets(raw: isize) -> BorderInsets {
        let hwnd = to_hwnd(raw);
        let (mut window_rect, mut client_rect) = (RECT::default(), RECT::default());
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            if GetWindowRect(hwnd, &mut window_rect).is_err()
                || GetClientRect(hwnd, &mut client_rect).is_err()
                || !ClientToScreen(hwnd, &mut origin).as_bool()
            {
                return BorderInsets::default();
            }
        }
        BorderInsets {
            left: (origin.x - window_rect.left).max(0),
            top: (origin.y - window_rect.top).max(0),
            right: (window_rect.right - (origin.x + client_rect.right - client_rect.left)).max(0),
            bottom: (window_rect.bottom - (origin.y + client_rect.bottom - client_rect.top)).max(0),
        }
    }

    pub fn get_client_screen_rect(raw: isize) -> Option<PhysicalRect> {
        let hwnd = to_hwnd(raw);
        let mut client_rect = RECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            GetClientRect(hwnd, &mut client_rect).ok()?;
            if !ClientToScreen(hwnd, &mut origin).as_bool() {
                return None;
            }
        }
        Some(PhysicalRect {
            x: origin.x,
            y: origin.y,
            width: client_rect.right - client_rect.left,
            height: client_rect.bottom - client_rect.top,
        })
    }

    /// 设置客户区屏幕矩形（严禁在常规几何更新或动画帧中传 `SWP_FRAMECHANGED` 或同步 `UpdateWindow`，彻底消除 DWM 每帧重建模糊缓冲卡顿）
    pub fn set_client_screen_rect(raw: isize, client_rect: PhysicalRect) {
        let insets = read_border_insets(raw);
        let cur = get_client_screen_rect(raw);
        let same_size =
            cur.is_some_and(|r| r.width == client_rect.width && r.height == client_rect.height);
        let flags = if same_size {
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE
        } else {
            SWP_NOZORDER | SWP_NOACTIVATE
        };
        unsafe {
            let _ = SetWindowPos(
                to_hwnd(raw),
                HWND::default(),
                client_rect.x - insets.left,
                client_rect.y - insets.top,
                client_rect.width + insets.left + insets.right,
                client_rect.height + insets.top + insets.bottom,
                flags,
            );
        }
    }

    /// 120Hz 纯位移帧移动（锁定 `SWP_NOSIZE`，零 D3D11 交换链重分配、零 DWM 边框重算）
    pub fn move_client_screen_pos(raw: isize, client_x: i32, client_y: i32) {
        let insets = read_border_insets(raw);
        unsafe {
            let _ = SetWindowPos(
                to_hwnd(raw),
                HWND::default(),
                client_x - insets.left,
                client_y - insets.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn read_monitor_work_area(monitor: HMONITOR) -> Option<PhysicalRect> {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            return None;
        }
        let work = info.rcWork;
        Some(PhysicalRect {
            x: work.left,
            y: work.top,
            width: work.right - work.left,
            height: work.bottom - work.top,
        })
    }

    pub fn get_work_area(raw: isize) -> Option<PhysicalRect> {
        read_monitor_work_area(unsafe { MonitorFromWindow(to_hwnd(raw), MONITOR_DEFAULTTONEAREST) })
    }

    pub fn get_primary_work_area() -> Option<PhysicalRect> {
        read_monitor_work_area(unsafe {
            MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
        })
    }
}

#[cfg(not(target_os = "windows"))]
mod native {
    use super::*;
    pub fn strip_native_caption_buttons(_: isize) {}
    pub fn set_retracted_strip_style(_: isize, _: bool) {}
    pub fn set_tool_window_style(_: isize, _: bool) {}
    pub fn set_popover_no_activate_style(_: isize) {}
    pub fn is_left_mouse_button_down() -> bool {
        false
    }
    pub fn is_right_mouse_button_down() -> bool {
        false
    }
    pub fn is_escape_key_down() -> bool {
        false
    }
    pub fn is_window_foreground(_: isize) -> bool {
        false
    }
    pub fn is_cursor_inside_window(_: isize) -> bool {
        false
    }
    pub fn is_window_at_point_unobstructed(_: isize, _: i32, _: i32) -> bool {
        false
    }
    pub fn apply_dwm_backdrop(_: isize, _: PanelMaterial, _: u8, _: bool, _: bool) {}
    pub fn wait_dwm_vsync() {
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    pub fn trim_process_working_set() {}
    pub fn dpi_scale(_: isize) -> f32 {
        1.0
    }
    pub fn dpi_scale_at_point(_: i32, _: i32, _: isize) -> f32 {
        1.0
    }
    pub fn hide_window(_: isize) {}
    pub fn show_window_no_activate(_: isize) {}
    pub fn show_and_focus_window(_: isize) {}
    pub fn apply_window_icon(_: isize) {}
    pub fn set_always_on_top(_: isize, _: bool) {}
    pub fn get_client_screen_rect(_: isize) -> Option<PhysicalRect> {
        None
    }
    pub fn set_client_screen_rect(_: isize, _: PhysicalRect) {}
    pub fn move_client_screen_pos(_: isize, _: i32, _: i32) {}
    pub fn get_work_area(_: isize) -> Option<PhysicalRect> {
        None
    }
    pub fn get_primary_work_area() -> Option<PhysicalRect> {
        None
    }
}

pub use native::*;
