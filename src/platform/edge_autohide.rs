//! 贴边自动隐藏（全宽唤醒带 + 非对称物理曲线引擎）、同显示器全屏应用避让检测、屏幕光标读取与右键菜单防越界坐标计算。

use crate::data::model::{DockSide, MotionMode};

use super::PhysicalRect;

/// Fluent 平滑减速贝塞尔曲线 `cubic-bezier(0.16, 1.0, 0.3, 1.0)`（前段均匀提速、后段丝滑落位，消除过陡起跳顿挫感）
pub fn eval_fluent_curve(progress: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    const X1: f32 = 0.16;
    const Y1: f32 = 1.0;
    const X2: f32 = 0.3;
    const Y2: f32 = 1.0;

    let sample_x = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * X1 + 3.0 * inv * u * u * X2 + u * u * u
    };
    let sample_dx = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * X1 + 6.0 * inv * u * (X2 - X1) + 3.0 * u * u * (1.0 - X2)
    };
    let sample_y = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * Y1 + 3.0 * inv * u * u * Y2 + u * u * u
    };

    let mut u = t;
    let mut low = 0.0_f32;
    let mut high = 1.0_f32;
    for _ in 0..8 {
        let x = sample_x(u);
        let err = x - t;
        if err.abs() < 1e-6 {
            break;
        }
        if err < 0.0 {
            low = u;
        } else {
            high = u;
        }
        let dx = sample_dx(u);
        if dx.abs() > 1e-6 {
            let candidate = u - err / dx;
            if candidate > low && candidate < high {
                u = candidate;
                continue;
            }
        }
        u = 0.5 * (low + high);
    }
    sample_y(u).clamp(0.0, 1.0)
}

/// 四档动效与非对称收回窗口动画时长（毫秒）
pub fn motion_window_duration_ms(motion_mode: MotionMode, is_retracting: bool) -> u64 {
    match (motion_mode, is_retracting) {
        (MotionMode::Fluent, false) => 200,
        (MotionMode::Fluent, true) => 150,
        (MotionMode::Spring, false) => 250,
        (MotionMode::Spring, true) => 165,
        (MotionMode::Crisp, false) => 110,
        (MotionMode::Crisp, true) => 95,
        (MotionMode::Off, _) => 0,
    }
}

/// 按动效预设与进出方向采样曲线：
/// - 展开/入场：遵循 Fluent 2 Decelerate / Spring 物理回弹；
/// - 贴边收回：遵循 Fluent 2 Accelerate 加速离场曲线（轻起、利落缩回边缘，消除后半段慢爬拖沓）。
pub fn eval_motion_curve(progress: f32, motion_mode: MotionMode, is_retracting: bool) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 || motion_mode == MotionMode::Off {
        return 1.0;
    }
    if is_retracting {
        let power = match motion_mode {
            MotionMode::Crisp => 1.8_f32,
            MotionMode::Fluent | MotionMode::Spring => 2.2_f32,
            MotionMode::Off => unreachable!(),
        };
        return t.powf(power).clamp(0.0, 1.0);
    }
    match motion_mode {
        MotionMode::Fluent => eval_fluent_curve(t),
        MotionMode::Spring => eval_damped_spring(t, 0.72),
        MotionMode::Crisp => eval_damped_spring(t, 0.98).clamp(0.0, 1.0),
        MotionMode::Off => 1.0,
    }
}

/// 二阶欠阻尼谐振子解析位移采样（0.0 -> 1.0，支持真实的物理惯性初速度、微弹性过冲与柔和收敛）
pub fn eval_damped_spring(progress: f32, damping_ratio: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let zeta = damping_ratio.clamp(0.45, 0.99);
    let omega_n = 11.2_f32;
    let omega_d = omega_n * (1.0 - zeta * zeta).sqrt();
    let sample = |tau: f32| -> f32 {
        let decay = (-zeta * omega_n * tau).exp();
        let osc =
            (omega_d * tau).cos() + (zeta / (1.0 - zeta * zeta).sqrt()) * (omega_d * tau).sin();
        1.0 - decay * osc
    };
    let end_norm = sample(1.0).max(0.001);
    sample(t) / end_norm
}

/// 按动效预设与非对称进出方向进行 120Hz 窗口几何帧插值
pub fn interpolate_rect_by_motion(
    from: PhysicalRect,
    to: PhysicalRect,
    progress: f32,
    motion_mode: MotionMode,
    is_retracting: bool,
) -> PhysicalRect {
    let s = eval_motion_curve(progress, motion_mode, is_retracting);
    let lerp =
        |start: i32, end: i32| -> i32 { (start as f32 + (end - start) as f32 * s).round() as i32 };
    PhysicalRect {
        x: lerp(from.x, to.x),
        y: lerp(from.y, to.y),
        width: lerp(from.width, to.width).max(4),
        height: lerp(from.height, to.height).max(4),
    }
}

/// 纯几何贴边胶囊短条唤醒带命中判定（轴向紧贴可见胶囊 ±4px 容差，法向 0~threshold_px 且外侧溢出收紧至 2px 防任务栏/顶栏误触）
pub fn is_point_in_dock_wake_band(
    cursor_x: i32,
    cursor_y: i32,
    work: PhysicalRect,
    strip_rect: PhysicalRect,
    side: DockSide,
    threshold_px: f32,
    scale: f32,
) -> bool {
    let band = (threshold_px * scale).round().max(4.0) as i32;
    let outer_overshoot = (2.0 * scale).round().max(2.0) as i32;
    let axial_tol = (4.0 * scale).round().max(3.0) as i32;
    match side {
        DockSide::Left => {
            let in_band = cursor_x >= work.x - outer_overshoot && cursor_x <= work.x + band;
            let in_span =
                cursor_y >= strip_rect.y - axial_tol && cursor_y <= strip_rect.bottom() + axial_tol;
            in_band && in_span
        }
        DockSide::Right => {
            let in_band =
                cursor_x <= work.right() + outer_overshoot && cursor_x >= work.right() - band;
            let in_span =
                cursor_y >= strip_rect.y - axial_tol && cursor_y <= strip_rect.bottom() + axial_tol;
            in_band && in_span
        }
        DockSide::Top => {
            let in_band = cursor_y >= work.y - outer_overshoot && cursor_y <= work.y + band;
            let in_span =
                cursor_x >= strip_rect.x - axial_tol && cursor_x <= strip_rect.right() + axial_tol;
            in_band && in_span
        }
        DockSide::Bottom => {
            let in_band =
                cursor_y <= work.bottom() + outer_overshoot && cursor_y >= work.bottom() - band;
            let in_span =
                cursor_x >= strip_rect.x - axial_tol && cursor_x <= strip_rect.right() + axial_tol;
            in_band && in_span
        }
    }
}

/// 纯几何展开态保活区判定：在停靠边方向无缝延展至屏幕边缘（含外侧容差），保证唤醒带是展开保活区的严格子集，彻底杜绝边缘反复弹收
pub fn is_point_in_expanded_dock_zone(
    cursor_x: i32,
    cursor_y: i32,
    work: PhysicalRect,
    expanded_rect: PhysicalRect,
    side: DockSide,
    scale: f32,
) -> bool {
    let margin = (5.0 * scale).round().max(4.0) as i32;
    let edge_pad = (4.0 * scale).round().max(4.0) as i32;
    let mut left = expanded_rect.x - margin;
    let mut right = expanded_rect.right() + margin;
    let mut top = expanded_rect.y - margin;
    let mut bottom = expanded_rect.bottom() + margin;

    match side {
        DockSide::Left => left = left.min(work.x - edge_pad),
        DockSide::Right => right = right.max(work.right() + edge_pad),
        DockSide::Top => top = top.min(work.y - edge_pad),
        DockSide::Bottom => bottom = bottom.max(work.bottom() + edge_pad),
    }

    cursor_x >= left && cursor_x <= right && cursor_y >= top && cursor_y <= bottom
}

/// 计算右键快捷菜单弹出矩形：在锚点所在显示器工作区内自动防越界翻转（下方不足向上翻、右侧不足向左翻）
pub fn compute_context_menu_rect(
    anchor_x: i32,
    anchor_y: i32,
    width_px: f32,
    height_px: f32,
    scale: f32,
) -> PhysicalRect {
    let width = (width_px * scale).round() as i32;
    let height = (height_px * scale).round() as i32;
    let margin = (8.0 * scale).round() as i32;
    let work = get_work_area_at_point(anchor_x, anchor_y).unwrap_or(PhysicalRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    });

    let mut x = if anchor_x + width + margin <= work.right() {
        anchor_x + (4.0 * scale).round() as i32
    } else {
        anchor_x - width - (4.0 * scale).round() as i32
    };
    let mut y = if anchor_y + height + margin <= work.bottom() {
        anchor_y
    } else {
        anchor_y - height
    };

    x = x.clamp(work.x + margin, (work.right() - width - margin).max(work.x));
    y = y.clamp(
        work.y + margin,
        (work.bottom() - height - margin).max(work.y),
    );
    PhysicalRect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        MonitorFromWindow,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowRect, IsWindowVisible,
    };

    fn to_hwnd(raw: isize) -> HWND {
        HWND(raw as *mut std::ffi::c_void)
    }

    pub fn get_cursor_screen_pos() -> Option<(i32, i32)> {
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor).ok()? };
        Some((cursor.x, cursor.y))
    }

    fn read_monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            return None;
        }
        Some(info)
    }

    pub fn get_work_area_at_point(x: i32, y: i32) -> Option<PhysicalRect> {
        let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        let work = read_monitor_info(monitor)?.rcWork;
        Some(PhysicalRect {
            x: work.left,
            y: work.top,
            width: work.right - work.left,
            height: work.bottom - work.top,
        })
    }

    /// 精确可见小长条唤醒带检测（使用 `get_client_screen_rect` 彻底剔除 11px 隐形 DWM 阴影框，所见小长条即真实触发区）
    pub fn is_cursor_near_dock_edge(
        hwnd: isize,
        side: DockSide,
        expanded_rect: Option<PhysicalRect>,
        threshold_px: f32,
    ) -> bool {
        let Some((cursor_x, cursor_y)) = get_cursor_screen_pos() else {
            return false;
        };
        let monitor = unsafe { MonitorFromWindow(to_hwnd(hwnd), MONITOR_DEFAULTTONEAREST) };
        let Some(info) = read_monitor_info(monitor) else {
            return false;
        };
        let dpi = unsafe { GetDpiForWindow(to_hwnd(hwnd)) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let work_raw = info.rcWork;
        let work = PhysicalRect {
            x: work_raw.left,
            y: work_raw.top,
            width: work_raw.right - work_raw.left,
            height: work_raw.bottom - work_raw.top,
        };

        let client_rect = crate::platform::win32::get_client_screen_rect(hwnd);
        if let Some(client) = client_rect {
            let touch_pad = (1.0 * scale).round().max(1.0) as i32;
            if cursor_x >= client.x - touch_pad
                && cursor_x <= client.right() + touch_pad
                && cursor_y >= client.y - touch_pad
                && cursor_y <= client.bottom() + touch_pad
            {
                return true;
            }
        }

        let span_rect = client_rect
            .or_else(|| {
                expanded_rect.map(|exp| {
                    crate::platform::compute_edge_retracted_rect_in_work(
                        work,
                        scale,
                        side,
                        Some(exp),
                        None,
                        None,
                    )
                })
            })
            .unwrap_or(work);

        is_point_in_dock_wake_band(
            cursor_x,
            cursor_y,
            work,
            span_rect,
            side,
            threshold_px,
            scale,
        )
    }

    /// 展开态保活区检测：合并客户区与停靠侧屏幕边缝，确保唤醒后的停边光标不会因 4px 浮空边距被误判为离开
    pub fn is_cursor_in_expanded_dock_zone(hwnd: isize, side: DockSide) -> bool {
        let Some((cursor_x, cursor_y)) = get_cursor_screen_pos() else {
            return false;
        };
        let Some(client) = crate::platform::win32::get_client_screen_rect(hwnd) else {
            return crate::platform::win32::is_cursor_inside_window(hwnd);
        };
        let monitor = unsafe { MonitorFromWindow(to_hwnd(hwnd), MONITOR_DEFAULTTONEAREST) };
        let Some(info) = read_monitor_info(monitor) else {
            return crate::platform::win32::is_cursor_inside_window(hwnd);
        };
        let dpi = unsafe { GetDpiForWindow(to_hwnd(hwnd)) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let work_raw = info.rcWork;
        let work = PhysicalRect {
            x: work_raw.left,
            y: work_raw.top,
            width: work_raw.right - work_raw.left,
            height: work_raw.bottom - work_raw.top,
        };
        is_point_in_expanded_dock_zone(cursor_x, cursor_y, work, client, side, scale)
    }

    /// 判断光标是否接近目标贴边（用于缩进态 120ms / 24ms 自适应轮询节流，远离边缘时大幅降低 CPU 唤醒）
    pub fn is_cursor_approaching_dock_edge(hwnd: isize, side: DockSide, approach_px: f32) -> bool {
        let Some((cursor_x, cursor_y)) = get_cursor_screen_pos() else {
            return false;
        };
        let monitor = unsafe { MonitorFromWindow(to_hwnd(hwnd), MONITOR_DEFAULTTONEAREST) };
        let Some(info) = read_monitor_info(monitor) else {
            return false;
        };
        let dpi = unsafe { GetDpiForWindow(to_hwnd(hwnd)) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let band = (approach_px * scale).round().max(48.0) as i32;
        let work = info.rcWork;
        match side {
            DockSide::Left => {
                cursor_x >= work.left - band
                    && cursor_x <= work.left + band
                    && cursor_y >= work.top - band
                    && cursor_y <= work.bottom + band
            }
            DockSide::Right => {
                cursor_x >= work.right - band
                    && cursor_x <= work.right + band
                    && cursor_y >= work.top - band
                    && cursor_y <= work.bottom + band
            }
            DockSide::Top => {
                cursor_y >= work.top - band
                    && cursor_y <= work.top + band
                    && cursor_x >= work.left - band
                    && cursor_x <= work.right + band
            }
            DockSide::Bottom => {
                cursor_y >= work.bottom - band
                    && cursor_y <= work.bottom + band
                    && cursor_x >= work.left - band
                    && cursor_x <= work.right + band
            }
        }
    }

    /// 检测同显示器是否存在其他独占/无边框全屏应用（排除桌面与任务栏窗口）
    pub fn is_other_app_fullscreen_on_monitor(own_hwnd: isize) -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg.0.is_null() || fg.0 as isize == own_hwnd {
            return false;
        }
        if !unsafe { IsWindowVisible(fg).as_bool() } {
            return false;
        }

        let mut class_buf = [0u16; 128];
        let len = unsafe { GetClassNameW(fg, &mut class_buf) } as usize;
        if len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..len]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
                    | "NotifyIconOverflowWindow"
            ) {
                return false;
            }
        }

        let own_mon = unsafe { MonitorFromWindow(to_hwnd(own_hwnd), MONITOR_DEFAULTTONEAREST) };
        let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
        if own_mon != fg_mon {
            return false;
        }
        let Some(mon_info) = read_monitor_info(own_mon) else {
            return false;
        };
        let mut fg_rect = RECT::default();
        if unsafe { GetWindowRect(fg, &mut fg_rect).is_err() } {
            return false;
        }
        let full = mon_info.rcMonitor;
        fg_rect.left <= full.left
            && fg_rect.top <= full.top
            && fg_rect.right >= full.right
            && fg_rect.bottom >= full.bottom
    }
}

#[cfg(not(target_os = "windows"))]
mod native {
    use super::*;
    pub fn get_cursor_screen_pos() -> Option<(i32, i32)> {
        None
    }
    pub fn get_work_area_at_point(_: i32, _: i32) -> Option<PhysicalRect> {
        None
    }
    pub fn is_cursor_near_dock_edge(
        _: isize,
        _: DockSide,
        _: Option<PhysicalRect>,
        _: f32,
    ) -> bool {
        false
    }
    pub fn is_cursor_in_expanded_dock_zone(_: isize, _: DockSide) -> bool {
        false
    }
    pub fn is_cursor_approaching_dock_edge(_: isize, _: DockSide, _: f32) -> bool {
        false
    }
    pub fn is_other_app_fullscreen_on_monitor(_: isize) -> bool {
        false
    }
}

pub use native::*;
