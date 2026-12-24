//! Win32 双独立窗口（`EdgeDockWindow` + `PanelWindow`）与悬浮卡片窗子类化、独立异步几何队列及全局热键模块。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU64, Ordering};
use std::time::Instant;

pub use super::edge_autohide::{
    compute_context_menu_rect, get_cursor_screen_pos, get_work_area_at_point,
    interpolate_rect_by_motion, is_cursor_approaching_dock_edge, is_cursor_in_expanded_dock_zone,
    is_cursor_near_dock_edge, is_other_app_fullscreen_on_monitor, motion_window_duration_ms,
};
pub use super::win32_window::*;
pub use super::{
    PhysicalRect, PlatformEvent, compute_centered_panel_rect, compute_edge_dock_rect,
    compute_edge_retracted_rect, compute_edge_tooltip_rect, compute_panel_beside_edge_rect,
    compute_settings_rect, compute_tray_flyout_rect, detect_dock_side_with_hysteresis,
};
use crate::data::model::{DEFAULT_BACKDROP_OPACITY_PCT, DockSide, PanelMaterial};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowShowAction {
    Keep,
    Hide,
    ShowNoActivate,
    ShowAndFocus,
}

#[derive(Debug, Clone, Copy)]
pub enum EdgeSurfaceRequest {
    Dock {
        side: DockSide,
        width_px: f32,
        height_px: f32,
        dock_x: Option<i32>,
        dock_y: Option<i32>,
        prefer_cursor_monitor: bool,
    },
    Retracted {
        side: DockSide,
        expanded_hint: Option<PhysicalRect>,
        dock_x: Option<i32>,
        dock_y: Option<i32>,
    },
}

#[derive(Debug, Clone, Copy)]
pub enum PanelSurfaceRequest {
    KeepRect,
    Centered {
        width_px: f32,
        height_px: f32,
    },
    BesideEdge {
        side: DockSide,
        width_px: f32,
        height_px: f32,
    },
    TrayFlyout {
        width_px: f32,
        height_px: f32,
    },
    Settings,
}

#[derive(Debug, Clone, Copy)]
pub struct EdgeTransitionParams {
    pub seq: u64,
    pub hwnd: isize,
    pub is_retracted: bool,
    pub always_on_top: bool,
    pub material: PanelMaterial,
    pub opacity_pct: u8,
    pub request: EdgeSurfaceRequest,
    pub show_action: WindowShowAction,
}

#[derive(Debug, Clone, Copy)]
pub struct PanelTransitionParams {
    pub seq: u64,
    pub hwnd: isize,
    pub use_tool_window: bool,
    pub is_flyout: bool,
    pub watch_main_blur: bool,
    pub always_on_top: bool,
    pub material: PanelMaterial,
    pub opacity_pct: u8,
    pub request: PanelSurfaceRequest,
    pub show_action: WindowShowAction,
}

pub const WM_RINGPULSE_WAKE_MSG: u32 = 0x8001; // WM_APP (0x8000) + 1
const MIN_EDGE_WIDTH_PX: f32 = 4.0;
const MIN_EDGE_HEIGHT_PX: f32 = 4.0;
const GLOBAL_HOTKEY_ID: i32 = 0x5250;
const VIRTUAL_KEY_Q: u32 = 0x51;

static EDGE_HWND: AtomicIsize = AtomicIsize::new(0);
static PANEL_HWND: AtomicIsize = AtomicIsize::new(0);
static TOOLTIP_HWND: AtomicIsize = AtomicIsize::new(0);
static EDGE_GEOMETRY_SEQ: AtomicU64 = AtomicU64::new(0);
static PANEL_GEOMETRY_SEQ: AtomicU64 = AtomicU64::new(0);
static PANEL_MATERIAL_CODE: AtomicU8 = AtomicU8::new(encode_material(PanelMaterial::Acrylic));
static PANEL_OPACITY_PCT: AtomicU8 = AtomicU8::new(DEFAULT_BACKDROP_OPACITY_PCT);

static FLYOUT_ACTIVE: AtomicBool = AtomicBool::new(false);
static FLYOUT_GUARD_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static FLYOUT_DEACTIVATED_AT_MS: AtomicU64 = AtomicU64::new(0);
static PANEL_BLUR_WATCH: AtomicBool = AtomicBool::new(false);
static PANEL_GUARD_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static PLATFORM_SENDER: OnceLock<async_channel::Sender<PlatformEvent>> = OnceLock::new();

static MONOTONIC_EPOCH: OnceLock<Instant> = OnceLock::new();

pub fn now_epoch_ms() -> u64 {
    MONOTONIC_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
        + 1
}

pub fn store_edge_hwnd(hwnd: isize) {
    EDGE_HWND.store(hwnd, Ordering::SeqCst);
}

pub fn edge_hwnd() -> Option<isize> {
    let raw = EDGE_HWND.load(Ordering::SeqCst);
    (raw != 0).then_some(raw)
}

pub fn store_panel_hwnd(hwnd: isize) {
    PANEL_HWND.store(hwnd, Ordering::SeqCst);
}

pub fn panel_hwnd() -> Option<isize> {
    let raw = PANEL_HWND.load(Ordering::SeqCst);
    (raw != 0).then_some(raw)
}

pub fn store_tooltip_hwnd(hwnd: isize) {
    TOOLTIP_HWND.store(hwnd, Ordering::SeqCst);
}

pub fn tooltip_hwnd() -> Option<isize> {
    let raw = TOOLTIP_HWND.load(Ordering::SeqCst);
    (raw != 0).then_some(raw)
}

pub fn next_edge_geometry_seq() -> u64 {
    EDGE_GEOMETRY_SEQ.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn current_edge_geometry_seq() -> u64 {
    EDGE_GEOMETRY_SEQ.load(Ordering::SeqCst)
}

pub fn next_panel_geometry_seq() -> u64 {
    PANEL_GEOMETRY_SEQ.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn current_panel_geometry_seq() -> u64 {
    PANEL_GEOMETRY_SEQ.load(Ordering::SeqCst)
}

pub fn set_flyout_active(active: bool) {
    FLYOUT_ACTIVE.store(active, Ordering::SeqCst);
    if active {
        FLYOUT_GUARD_UNTIL_MS.store(now_epoch_ms().saturating_add(260), Ordering::SeqCst);
    }
}

pub fn set_panel_blur_watch(active: bool) {
    PANEL_BLUR_WATCH.store(active, Ordering::SeqCst);
    if active {
        PANEL_GUARD_UNTIL_MS.store(now_epoch_ms().saturating_add(300), Ordering::SeqCst);
    }
}

pub fn was_flyout_deactivated_recently(window_ms: u64) -> bool {
    let deactivated_ms = FLYOUT_DEACTIVATED_AT_MS.load(Ordering::SeqCst);
    deactivated_ms > 0 && now_epoch_ms().saturating_sub(deactivated_ms) <= window_ms
}

const fn encode_material(material: PanelMaterial) -> u8 {
    match material {
        PanelMaterial::Mica => 0,
        PanelMaterial::MicaAlt => 1,
        PanelMaterial::Acrylic => 2,
        PanelMaterial::Solid => 3,
    }
}

fn decode_material(code: u8) -> PanelMaterial {
    match code {
        1 => PanelMaterial::MicaAlt,
        2 => PanelMaterial::Acrylic,
        3 => PanelMaterial::Solid,
        _ => PanelMaterial::Mica,
    }
}

pub fn store_panel_backdrop_state(material: PanelMaterial, opacity_pct: u8) {
    PANEL_MATERIAL_CODE.store(encode_material(material), Ordering::SeqCst);
    PANEL_OPACITY_PCT.store(opacity_pct.min(100), Ordering::SeqCst);
}

/// 异步应用独立 `EdgeDockWindow` 的样式、高通透磨砂与几何，与 `PanelWindow` 彻底解耦互不干扰
pub fn apply_edge_surface_transition(params: EdgeTransitionParams) {
    if EDGE_GEOMETRY_SEQ.load(Ordering::SeqCst) != params.seq {
        return;
    }
    set_tool_window_style(params.hwnd, true);
    set_retracted_strip_style(params.hwnd, params.is_retracted);
    set_always_on_top(params.hwnd, params.always_on_top);
    let backdrop_material = if params.is_retracted {
        PanelMaterial::Solid
    } else {
        params.material
    };
    apply_dwm_backdrop(
        params.hwnd,
        backdrop_material,
        params.opacity_pct,
        params.is_retracted,
        false,
    );

    let target_rect = match params.request {
        EdgeSurfaceRequest::Dock {
            side,
            width_px,
            height_px,
            dock_x,
            dock_y,
            prefer_cursor_monitor,
        } => compute_edge_dock_rect(
            params.hwnd,
            side,
            width_px,
            height_px,
            dock_x,
            dock_y,
            prefer_cursor_monitor,
        ),
        EdgeSurfaceRequest::Retracted {
            side,
            expanded_hint,
            dock_x,
            dock_y,
        } => compute_edge_retracted_rect(params.hwnd, side, expanded_hint, dock_x, dock_y),
    };
    if let Some(rect) = target_rect {
        set_client_screen_rect(params.hwnd, rect);
    }
    apply_show_action(params.hwnd, params.show_action);
}

/// 异步应用独立 `PanelWindow`（主面板 / 设置页 / 托盘浮层）的样式、高通透磨砂与几何
pub fn apply_panel_surface_transition(params: PanelTransitionParams) {
    if PANEL_GEOMETRY_SEQ.load(Ordering::SeqCst) != params.seq {
        return;
    }
    if !params.is_flyout {
        set_flyout_active(false);
    }
    if !params.watch_main_blur {
        set_panel_blur_watch(false);
    }
    store_panel_backdrop_state(params.material, params.opacity_pct);
    set_tool_window_style(params.hwnd, params.use_tool_window);
    set_always_on_top(params.hwnd, params.always_on_top);
    apply_dwm_backdrop(
        params.hwnd,
        params.material,
        params.opacity_pct,
        false,
        false,
    );

    let target_rect = match params.request {
        PanelSurfaceRequest::KeepRect => None,
        PanelSurfaceRequest::Centered {
            width_px,
            height_px,
        } => compute_centered_panel_rect(params.hwnd, width_px, height_px),
        PanelSurfaceRequest::BesideEdge {
            side,
            width_px,
            height_px,
        } => compute_panel_beside_edge_rect(edge_hwnd(), params.hwnd, side, width_px, height_px),
        PanelSurfaceRequest::TrayFlyout {
            width_px,
            height_px,
        } => compute_tray_flyout_rect(params.hwnd, width_px, height_px),
        PanelSurfaceRequest::Settings => compute_settings_rect(params.hwnd),
    };
    if let Some(rect) = target_rect {
        set_client_screen_rect(params.hwnd, rect);
    }
    apply_show_action(params.hwnd, params.show_action);
    if params.is_flyout {
        set_flyout_active(true);
    }
    if params.watch_main_blur {
        set_panel_blur_watch(true);
    }
}

fn apply_show_action(hwnd: isize, action: WindowShowAction) {
    match action {
        WindowShowAction::Keep => {}
        WindowShowAction::Hide => hide_window(hwnd),
        WindowShowAction::ShowNoActivate => show_window_no_activate(hwnd),
        WindowShowAction::ShowAndFocus => show_and_focus_window(hwnd),
    }
}

#[cfg(target_os = "windows")]
mod subclass {
    use super::*;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
    };
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
        HTTOPRIGHT, IsWindowVisible, MINMAXINFO, SET_WINDOW_POS_FLAGS, SPI_SETWORKAREA, SWP_NOSIZE,
        WA_INACTIVE, WINDOWPOS, WM_ACTIVATE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENTERSIZEMOVE,
        WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_HOTKEY, WM_NCDESTROY, WM_NCHITTEST, WM_SETTINGCHANGE,
        WM_WINDOWPOSCHANGING,
    };

    fn notify_display_changed() {
        if let Some(sender) = PLATFORM_SENDER.get() {
            let _ = sender.try_send(PlatformEvent::DisplayChanged);
        }
    }

    const EDGE_SUBCLASS_UID: usize = 0x5250_0501;
    const PANEL_SUBCLASS_UID: usize = 0x5250_0502;

    fn to_hwnd(raw: isize) -> HWND {
        HWND(raw as *mut std::ffi::c_void)
    }

    /// 贴边微签栏专属子类化：始终解锁 4px~82px 窄窗最小尺寸并禁止鼠标边缘误拉伸
    unsafe extern "system" fn edge_subclass_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid_subclass: usize,
        _ref_data: usize,
    ) -> LRESULT {
        let raw_hwnd = hwnd.0 as isize;
        match message {
            WM_GETMINMAXINFO => {
                let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                if lparam.0 != 0 {
                    let scale = dpi_scale(raw_hwnd);
                    let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                    info.ptMinTrackSize.x = (MIN_EDGE_WIDTH_PX * scale).round().max(4.0) as i32;
                    info.ptMinTrackSize.y = (MIN_EDGE_HEIGHT_PX * scale).round().max(4.0) as i32;
                    return LRESULT(0);
                }
                result
            }
            WM_WINDOWPOSCHANGING => {
                if lparam.0 != 0 {
                    let (desired_x, desired_y, desired_w, desired_h) = {
                        let wp = unsafe { &*(lparam.0 as *const WINDOWPOS) };
                        (wp.x, wp.y, wp.cx, wp.cy)
                    };
                    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                    let scale = dpi_scale(raw_hwnd);
                    let min_w = (MIN_EDGE_WIDTH_PX * scale).round().max(4.0) as i32;
                    let min_h = (MIN_EDGE_HEIGHT_PX * scale).round().max(4.0) as i32;
                    let window_pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
                    if (window_pos.flags & SWP_NOSIZE) == SET_WINDOW_POS_FLAGS(0) {
                        if desired_w >= min_w && window_pos.cx > desired_w {
                            window_pos.cx = desired_w;
                            window_pos.x = desired_x;
                        }
                        if desired_h >= min_h && window_pos.cy > desired_h {
                            window_pos.cy = desired_h;
                            window_pos.y = desired_y;
                        }
                    }
                    return result;
                }
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_NCHITTEST => {
                // 单卡弹窗与贴边微签栏均按客户区响应点击/拖动，同时屏蔽边缘误拉伸命中
                let hit = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                if matches!(
                    hit.0 as u32,
                    HTLEFT
                        | HTRIGHT
                        | HTTOP
                        | HTBOTTOM
                        | HTTOPLEFT
                        | HTTOPRIGHT
                        | HTBOTTOMLEFT
                        | HTBOTTOMRIGHT
                ) {
                    return LRESULT(HTCLIENT as isize);
                }
                hit
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                if raw_hwnd == EDGE_HWND.load(Ordering::SeqCst) {
                    notify_display_changed();
                }
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
                if raw_hwnd == EDGE_HWND.load(Ordering::SeqCst) {
                    notify_display_changed();
                }
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_NCDESTROY => unsafe {
                let _ = EDGE_HWND.compare_exchange(raw_hwnd, 0, Ordering::SeqCst, Ordering::SeqCst);
                let _ =
                    TOOLTIP_HWND.compare_exchange(raw_hwnd, 0, Ordering::SeqCst, Ordering::SeqCst);
                let _ = RemoveWindowSubclass(hwnd, Some(edge_subclass_proc), uid_subclass);
                DefSubclassProc(hwnd, message, wparam, lparam)
            },
            _ => unsafe { DefSubclassProc(hwnd, message, wparam, lparam) },
        }
    }

    /// 独立主面板/设置/托盘浮层窗专属子类化：失焦收起、拖拽贴边吸附、全局热键与单实例唤醒
    unsafe extern "system" fn panel_subclass_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        uid_subclass: usize,
        _ref_data: usize,
    ) -> LRESULT {
        let raw_hwnd = hwnd.0 as isize;
        match message {
            WM_ACTIVATE => {
                let active_state = (wparam.0 & 0xFFFF) as u32;
                let now_ms = now_epoch_ms();
                if active_state == WA_INACTIVE {
                    if FLYOUT_ACTIVE.load(Ordering::SeqCst)
                        && now_ms >= FLYOUT_GUARD_UNTIL_MS.load(Ordering::SeqCst)
                    {
                        FLYOUT_ACTIVE.store(false, Ordering::SeqCst);
                        FLYOUT_DEACTIVATED_AT_MS.store(now_ms, Ordering::SeqCst);
                        if let Some(sender) = PLATFORM_SENDER.get() {
                            let _ = sender.try_send(PlatformEvent::FlyoutDeactivated);
                        }
                    } else if PANEL_BLUR_WATCH.load(Ordering::SeqCst)
                        && now_ms >= PANEL_GUARD_UNTIL_MS.load(Ordering::SeqCst)
                        && let Some(sender) = PLATFORM_SENDER.get()
                    {
                        let _ = sender.try_send(PlatformEvent::PanelMainDeactivated);
                    }
                }
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_ENTERSIZEMOVE => {
                // 拖拽期间临时切为 ACCENT_ENABLE_BLURBEHIND (3) 消除 Win11 Acrylic 拖拽掉帧
                let mat = decode_material(PANEL_MATERIAL_CODE.load(Ordering::SeqCst));
                let op = PANEL_OPACITY_PCT.load(Ordering::SeqCst);
                apply_dwm_backdrop(raw_hwnd, mat, op, false, true);
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_EXITSIZEMOVE => {
                let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
                let mat = decode_material(PANEL_MATERIAL_CODE.load(Ordering::SeqCst));
                let op = PANEL_OPACITY_PCT.load(Ordering::SeqCst);
                apply_dwm_backdrop(raw_hwnd, mat, op, false, false);
                result
            }
            WM_HOTKEY => {
                if wparam.0 as i32 == GLOBAL_HOTKEY_ID
                    && let Some(sender) = PLATFORM_SENDER.get()
                {
                    let _ = sender.try_send(PlatformEvent::GlobalHotkeyPressed);
                    return LRESULT(0);
                }
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            // 仅在全局显示拓扑/工作区变化时广播 DisplayChanged，避免单窗跨屏拖拽触发 WM_DPICHANGED 误清贴边栏全屏隐藏
            WM_DISPLAYCHANGE => {
                notify_display_changed();
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
                notify_display_changed();
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
            WM_RINGPULSE_WAKE_MSG => {
                if let Some(sender) = PLATFORM_SENDER.get() {
                    let _ = sender.try_send(PlatformEvent::WakeExistingInstance);
                }
                LRESULT(0)
            }
            WM_NCDESTROY => unsafe {
                let _ =
                    PANEL_HWND.compare_exchange(raw_hwnd, 0, Ordering::SeqCst, Ordering::SeqCst);
                let _ = UnregisterHotKey(hwnd, GLOBAL_HOTKEY_ID);
                let _ = RemoveWindowSubclass(hwnd, Some(panel_subclass_proc), uid_subclass);
                DefSubclassProc(hwnd, message, wparam, lparam)
            },
            _ => unsafe { DefSubclassProc(hwnd, message, wparam, lparam) },
        }
    }

    pub fn install_edge_window_subclass(raw: isize) {
        unsafe {
            let _ = SetWindowSubclass(to_hwnd(raw), Some(edge_subclass_proc), EDGE_SUBCLASS_UID, 0);
        }
    }

    pub fn install_panel_window_subclass(raw: isize, sender: async_channel::Sender<PlatformEvent>) {
        let _ = PLATFORM_SENDER.set(sender);
        unsafe {
            let _ = SetWindowSubclass(
                to_hwnd(raw),
                Some(panel_subclass_proc),
                PANEL_SUBCLASS_UID,
                0,
            );
        }
    }

    pub fn is_window_visible(raw: isize) -> bool {
        if raw == 0 {
            return false;
        }
        unsafe { IsWindowVisible(to_hwnd(raw)).as_bool() }
    }

    pub fn set_global_hotkey(raw: isize, enabled: bool) {
        let hwnd = to_hwnd(raw);
        unsafe {
            let _ = UnregisterHotKey(hwnd, GLOBAL_HOTKEY_ID);
            if enabled {
                let _ = RegisterHotKey(
                    hwnd,
                    GLOBAL_HOTKEY_ID,
                    MOD_ALT | MOD_NOREPEAT,
                    VIRTUAL_KEY_Q,
                );
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod subclass {
    use super::*;
    pub fn install_edge_window_subclass(_: isize) {}
    pub fn install_panel_window_subclass(_: isize, _: async_channel::Sender<PlatformEvent>) {}
    pub fn is_window_visible(_: isize) -> bool {
        false
    }
    pub fn set_global_hotkey(_: isize, _: bool) {}
}

pub use subclass::*;
