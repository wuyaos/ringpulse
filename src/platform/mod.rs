pub mod edge_autohide;
pub mod system_integration;
pub mod win32;
mod win32_window;

use crate::data::model::DockSide;

pub const SETTINGS_WIDTH_PX: f32 = 680.0;
pub const SETTINGS_HEIGHT_PX: f32 = 520.0;
pub const EDGE_DOCK_SCREEN_GAP_PX: f32 = 4.0;
pub const EDGE_RETRACTED_THICKNESS_PX: f32 = 8.0;
pub const EDGE_RETRACTED_LENGTH_PX: f32 = 92.0;
const EDGE_DOCK_BOTTOM_OFFSET_PX: f32 = 64.0;
const TRAY_FLYOUT_MARGIN_PX: f32 = 12.0;
const PANEL_BESIDE_EDGE_GAP_PX: f32 = 12.0;
const EDGE_TOOLTIP_GAP_PX: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformEvent {
    FlyoutDeactivated,
    PanelMainDeactivated,
    GlobalHotkeyPressed,
    WakeExistingInstance,
    DisplayChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PhysicalRect {
    pub fn intersects(self, other: Self) -> bool {
        self.x < other.right()
            && self.right() > other.x
            && self.y < other.bottom()
            && self.bottom() > other.y
    }

    pub fn right(self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(self) -> i32 {
        self.y + self.height
    }
}

/// 纯光标归一化非对称 5 区贴边判定（与窗口尺寸彻底解耦，杜绝变形后反向振荡）：
/// - 上/下各 `30%`（覆盖「中上 / 中下」自然拖入区，匹配高竖条中段拖起高度），左/右各 `18%`，正中央保持绝对稳态不乱翻；
/// - 仅当光标仍停留在原贴边带内（四角微调）时才施加 `3%` 角落滞回；一旦拖离原贴边带进入目标边吸附区立即顺滑切换。
pub fn detect_dock_side_with_hysteresis(
    work: PhysicalRect,
    cur_x: i32,
    cur_y: i32,
    current_side: DockSide,
) -> DockSide {
    const LEFT_RIGHT_ZONE_FRAC: f32 = 0.18;
    const TOP_BOTTOM_ZONE_FRAC: f32 = 0.30;
    const CORNER_HYSTERESIS_FRAC: f32 = 0.03;

    let w = (work.width.max(1)) as f32;
    let h = (work.height.max(1)) as f32;
    let frac_left = ((cur_x - work.x).clamp(0, work.width) as f32) / w;
    let frac_right = ((work.right() - cur_x).clamp(0, work.width) as f32) / w;
    let frac_top = ((cur_y - work.y).clamp(0, work.height) as f32) / h;
    let frac_bottom = ((work.bottom() - cur_y).clamp(0, work.height) as f32) / h;

    let frac_for = |side: DockSide| -> f32 {
        match side {
            DockSide::Left => frac_left,
            DockSide::Right => frac_right,
            DockSide::Top => frac_top,
            DockSide::Bottom => frac_bottom,
        }
    };
    let zone_for = |side: DockSide| -> f32 {
        if side.is_horizontal() {
            TOP_BOTTOM_ZONE_FRAC
        } else {
            LEFT_RIGHT_ZONE_FRAC
        }
    };

    // 仅在进入某条目标边吸附带的候选中，按归一化到边距离选取最贴近的一条边
    let mut best_in_zone: Option<(f32, DockSide)> = None;
    for candidate in [
        DockSide::Left,
        DockSide::Right,
        DockSide::Top,
        DockSide::Bottom,
    ] {
        let frac = frac_for(candidate);
        if frac <= zone_for(candidate) && best_in_zone.is_none_or(|(best_f, _)| frac < best_f) {
            best_in_zone = Some((frac, candidate));
        }
    }

    let Some((nearest_frac, nearest_side)) = best_in_zone else {
        // 正中央稳态区：绝不横竖乱翻
        return current_side;
    };
    if nearest_side == current_side {
        return current_side;
    }

    let current_frac = frac_for(current_side);
    let still_in_current_zone = current_frac <= zone_for(current_side);
    if !still_in_current_zone || nearest_frac + CORNER_HYSTERESIS_FRAC < current_frac {
        nearest_side
    } else {
        current_side
    }
}

/// 松手时若仍处于中央稳态区且跨过屏幕中线，允许在同方向对边间就近吸附（左↔右或上↔下，绝不意外翻转横竖）
pub fn resolve_release_dock_side(
    work: PhysicalRect,
    cur_x: i32,
    cur_y: i32,
    drag_side: DockSide,
) -> DockSide {
    let mid_x = work.x + work.width / 2;
    let mid_y = work.y + work.height / 2;
    let margin_x = (work.width as f32 * 0.05).round() as i32;
    let margin_y = (work.height as f32 * 0.05).round() as i32;
    match drag_side {
        DockSide::Right if cur_x < mid_x - margin_x => DockSide::Left,
        DockSide::Left if cur_x > mid_x + margin_x => DockSide::Right,
        DockSide::Top if cur_y > mid_y + margin_y => DockSide::Bottom,
        DockSide::Bottom if cur_y < mid_y - margin_y => DockSide::Top,
        other => other,
    }
}

/// Windows 隐藏子进程控制台窗口标志（供 `CommandExt::creation_flags` 统一复用）
#[cfg(target_os = "windows")]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 纯几何：计算展开态贴边微签栏在工作区内的裁剪后物理尺寸（供停靠定位与拖拽预计算共用）
pub fn compute_edge_dock_physical_size(
    work: PhysicalRect,
    scale: f32,
    side: DockSide,
    width_px: f32,
    height_px: f32,
) -> (i32, i32) {
    let gap = (EDGE_DOCK_SCREEN_GAP_PX * scale).round() as i32;
    if side.is_horizontal() {
        let max_w = ((work.width as f32) * 0.88).round().max(120.0 * scale) as i32;
        let min_w = (96.0 * scale).round() as i32;
        let width = ((width_px * scale).round() as i32).clamp(min_w, max_w.max(min_w));
        let min_h = (40.0 * scale).round() as i32;
        let max_h = (work.height - gap * 2).max(min_h);
        let height = ((height_px * scale).round() as i32).clamp(min_h, max_h);
        (width, height)
    } else {
        let width = (width_px * scale).round() as i32;
        let max_h = ((work.height as f32) * 0.84).round() as i32;
        let min_h = (64.0 * scale).round() as i32;
        let height = ((height_px * scale).round() as i32).clamp(min_h, max_h.max(min_h));
        (width, height)
    }
}

/// 纯几何：计算四边展开态微签栏矩形（含 `4px` 悬浮圆角边距，横竖自适应，严格钳制于 rcWork 内）
pub fn compute_edge_dock_rect_in_work(
    work: PhysicalRect,
    scale: f32,
    side: DockSide,
    width_px: f32,
    height_px: f32,
    saved_x: Option<i32>,
    saved_y: Option<i32>,
) -> PhysicalRect {
    let gap = (EDGE_DOCK_SCREEN_GAP_PX * scale).round() as i32;
    let (width, height) = compute_edge_dock_physical_size(work, scale, side, width_px, height_px);
    if side.is_horizontal() {
        let min_x = work.x + gap;
        let max_x = (work.right() - width - gap).max(min_x);
        let default_x = (work.x + (work.width - width) / 2).clamp(min_x, max_x);
        let x = saved_x
            .map(|stored| stored.clamp(min_x, max_x))
            .unwrap_or(default_x);
        let y = match side {
            DockSide::Top => work.y + gap,
            DockSide::Bottom => (work.bottom() - height - gap).max(work.y + gap),
            _ => unreachable!(),
        };
        PhysicalRect {
            x,
            y,
            width,
            height,
        }
    } else {
        let x = match side {
            DockSide::Left => work.x + gap,
            DockSide::Right => (work.right() - width - gap).max(work.x + gap),
            _ => unreachable!(),
        };
        let min_y = work.y + gap;
        let max_y = (work.bottom() - height - gap).max(min_y);
        let default_y =
            (work.bottom() - height - (EDGE_DOCK_BOTTOM_OFFSET_PX * scale).round() as i32)
                .clamp(min_y, max_y);
        let y = saved_y
            .map(|stored| stored.clamp(min_y, max_y))
            .unwrap_or(default_y);
        PhysicalRect {
            x,
            y,
            width,
            height,
        }
    }
}

/// 优先解析当前鼠标光标所在显示器的工作区与 DPI（多屏 / 远程控制虚拟屏弹窗跟随光标），不可用时回退窗口屏与主屏
fn active_cursor_work_and_scale(fallback_hwnd: isize) -> Option<(PhysicalRect, f32)> {
    if let Some((cx, cy)) = win32::get_cursor_screen_pos()
        && let Some(work) = win32::get_work_area_at_point(cx, cy)
    {
        let scale = win32::dpi_scale_at_point(cx, cy, fallback_hwnd);
        return Some((work, scale));
    }
    let work = win32::get_work_area(fallback_hwnd).or_else(win32::get_primary_work_area)?;
    Some((work, win32::dpi_scale(fallback_hwnd)))
}

/// 贴边微签栏矩形（支持四边横竖自适应与 `4px` 悬浮圆角边距；`prefer_cursor_monitor` 或屏外时自动迁至光标所在屏，并丢弃跨屏失配的旧坐标）
pub fn compute_edge_dock_rect(
    hwnd: isize,
    side: DockSide,
    width_px: f32,
    height_px: f32,
    saved_x: Option<i32>,
    saved_y: Option<i32>,
    prefer_cursor_monitor: bool,
) -> Option<PhysicalRect> {
    let (work, scale) = if !prefer_cursor_monitor
        && let Some(work) = win32::get_work_area(hwnd)
        && win32::get_client_screen_rect(hwnd).is_some_and(|rect| rect.intersects(work))
    {
        (work, win32::dpi_scale(hwnd))
    } else {
        active_cursor_work_and_scale(hwnd)?
    };
    // 跨屏迁移时，旧屏保存的绝对物理坐标不在目标工作区内则回退新屏默认居中位置，避免被硬钳到边缘死角
    let eff_x = saved_x.filter(|&x| x >= work.x && x < work.right());
    let eff_y = saved_y.filter(|&y| y >= work.y && y < work.bottom());
    Some(compute_edge_dock_rect_in_work(
        work, scale, side, width_px, height_px, eff_x, eff_y,
    ))
}

/// 纯几何：四边自动隐藏缩进态矩形（0px 贴死边缘，收敛为居中对齐原胶囊中轴的 5×76px 精致小长条）
pub fn compute_edge_retracted_rect_in_work(
    work: PhysicalRect,
    scale: f32,
    side: DockSide,
    expanded_hint: Option<PhysicalRect>,
    saved_x: Option<i32>,
    saved_y: Option<i32>,
) -> PhysicalRect {
    let thickness = (EDGE_RETRACTED_THICKNESS_PX * scale).round().max(4.0) as i32;
    let compact_length = (EDGE_RETRACTED_LENGTH_PX * scale).round() as i32;

    if side.is_horizontal() {
        let desired_w = expanded_hint.map_or(compact_length, |rect| rect.width.min(compact_length));
        let width = desired_w.min(work.width).max(thickness);
        let height = thickness;
        let max_x = (work.right() - width).max(work.x);
        let anchor_x = expanded_hint
            .map(|rect| rect.x + (rect.width - width) / 2)
            .or(saved_x)
            .unwrap_or(work.x + (work.width - width) / 2);
        let x = anchor_x.clamp(work.x, max_x);
        let y = match side {
            DockSide::Top => work.y,
            DockSide::Bottom => work.bottom() - height,
            _ => unreachable!(),
        };
        PhysicalRect {
            x,
            y,
            width,
            height,
        }
    } else {
        let desired_h =
            expanded_hint.map_or(compact_length, |rect| rect.height.min(compact_length));
        let width = thickness;
        let height = desired_h.min(work.height).max(thickness);
        let x = match side {
            DockSide::Left => work.x,
            DockSide::Right => work.right() - width,
            _ => unreachable!(),
        };
        let max_y = (work.bottom() - height).max(work.y);
        let default_y =
            (work.bottom() - height - (EDGE_DOCK_BOTTOM_OFFSET_PX * scale).round() as i32)
                .clamp(work.y, max_y);
        let anchor_y = expanded_hint
            .map(|rect| rect.y + (rect.height - height) / 2)
            .or(saved_y)
            .unwrap_or(default_y);
        let y = anchor_y.clamp(work.y, max_y);
        PhysicalRect {
            x,
            y,
            width,
            height,
        }
    }
}

/// 贴边自动隐藏缩进态矩形：0px 贴死四边（左右 4×136 / 上下 136×4）
pub fn compute_edge_retracted_rect(
    hwnd: isize,
    side: DockSide,
    expanded_hint: Option<PhysicalRect>,
    saved_x: Option<i32>,
    saved_y: Option<i32>,
) -> Option<PhysicalRect> {
    let work = win32::get_work_area(hwnd)?;
    let scale = win32::dpi_scale(hwnd);
    Some(compute_edge_retracted_rect_in_work(
        work,
        scale,
        side,
        expanded_hint,
        saved_x,
        saved_y,
    ))
}

/// 在常驻贴边微签栏内侧 12px 处打开独立主面板（支持四边向屏幕内侧展开，绝不遮挡微签栏）
pub fn compute_panel_beside_edge_rect(
    edge_hwnd: Option<isize>,
    panel_hwnd: isize,
    side: DockSide,
    width_px: f32,
    height_px: f32,
) -> Option<PhysicalRect> {
    let anchor_hwnd = edge_hwnd.unwrap_or(panel_hwnd);
    let work = win32::get_work_area(anchor_hwnd).or_else(win32::get_primary_work_area)?;
    let scale = win32::dpi_scale(anchor_hwnd);
    let margin = (10.0 * scale).round() as i32;
    let gap = (PANEL_BESIDE_EDGE_GAP_PX * scale).round() as i32;
    let width = ((width_px * scale).round() as i32).min((work.width - margin * 2).max(320));
    let height = ((height_px * scale).round() as i32).min((work.height as f32 * 0.86) as i32);

    let (raw_x, raw_y) = if let Some(edge_rect) = edge_hwnd.and_then(win32::get_client_screen_rect)
    {
        match side {
            DockSide::Right => (
                edge_rect.x - width - gap,
                edge_rect.y + (edge_rect.height - height) / 2,
            ),
            DockSide::Left => (
                edge_rect.right() + gap,
                edge_rect.y + (edge_rect.height - height) / 2,
            ),
            DockSide::Top => (
                edge_rect.x + (edge_rect.width - width) / 2,
                edge_rect.bottom() + gap,
            ),
            DockSide::Bottom => (
                edge_rect.x + (edge_rect.width - width) / 2,
                edge_rect.y - height - gap,
            ),
        }
    } else {
        let inset = (80.0 * scale).round() as i32;
        match side {
            DockSide::Right => (
                work.right() - width - inset,
                work.y + (work.height - height) / 2,
            ),
            DockSide::Left => (work.x + inset, work.y + (work.height - height) / 2),
            DockSide::Top => (work.x + (work.width - width) / 2, work.y + inset),
            DockSide::Bottom => (
                work.x + (work.width - width) / 2,
                work.bottom() - height - inset,
            ),
        }
    };
    Some(PhysicalRect {
        x: raw_x.clamp(
            work.x + margin,
            (work.right() - width - margin).max(work.x + margin),
        ),
        y: raw_y.clamp(
            work.y + margin,
            (work.bottom() - height - margin).max(work.y + margin),
        ),
        width,
        height,
    })
}

/// 纯几何：四边向屏幕内侧弹出的紧凑单卡悬浮窗定位（四向严格钳制于显示器 rcWork 内）
#[allow(clippy::too_many_arguments)]
pub fn compute_edge_tooltip_rect_in_work(
    work: PhysicalRect,
    edge_rect: PhysicalRect,
    scale: f32,
    side: DockSide,
    slot_center_x: i32,
    slot_center_y: i32,
    width_px: f32,
    height_px: f32,
) -> PhysicalRect {
    let gap = (EDGE_TOOLTIP_GAP_PX * scale).round() as i32;
    let margin = (12.0 * scale).round() as i32;
    let tip_w = ((width_px * scale).round() as i32).min((work.width - margin * 2).max(200));
    let tip_h = ((height_px * scale).round() as i32).min((work.height - margin * 2).max(76));

    let (raw_x, raw_y) = match side {
        DockSide::Left => {
            let x = if edge_rect.right() + gap + tip_w <= work.right() - margin {
                edge_rect.right() + gap
            } else {
                edge_rect.x - tip_w - gap
            };
            (x, slot_center_y - tip_h / 2)
        }
        DockSide::Right => {
            let x = if edge_rect.x - gap - tip_w >= work.x + margin {
                edge_rect.x - tip_w - gap
            } else {
                edge_rect.right() + gap
            };
            (x, slot_center_y - tip_h / 2)
        }
        DockSide::Top => {
            let y = if edge_rect.bottom() + gap + tip_h <= work.bottom() - margin {
                edge_rect.bottom() + gap
            } else {
                edge_rect.y - tip_h - gap
            };
            (slot_center_x - tip_w / 2, y)
        }
        DockSide::Bottom => {
            let y = if edge_rect.y - gap - tip_h >= work.y + margin {
                edge_rect.y - tip_h - gap
            } else {
                edge_rect.bottom() + gap
            };
            (slot_center_x - tip_w / 2, y)
        }
    };

    PhysicalRect {
        x: raw_x.clamp(
            work.x + margin,
            (work.right() - tip_w - margin).max(work.x + margin),
        ),
        y: raw_y.clamp(
            work.y + margin,
            (work.bottom() - tip_h - margin).max(work.y + margin),
        ),
        width: tip_w,
        height: tip_h,
    }
}

/// 独立无焦点微签栏单卡悬浮窗定位（四边向屏幕内侧 8px 弹出 + 四向严格钳制于显示器 rcWork 内）
pub fn compute_edge_tooltip_rect(
    edge_hwnd: isize,
    side: DockSide,
    slot_center_x: i32,
    slot_center_y: i32,
    width_px: f32,
    height_px: f32,
) -> Option<PhysicalRect> {
    let edge_rect = win32::get_client_screen_rect(edge_hwnd)?;
    let work = win32::get_work_area(edge_hwnd)?;
    let scale = win32::dpi_scale(edge_hwnd);
    Some(compute_edge_tooltip_rect_in_work(
        work,
        edge_rect,
        scale,
        side,
        slot_center_x,
        slot_center_y,
        width_px,
        height_px,
    ))
}

/// 托盘快捷浮层矩形：优先跟随当前光标所在显示器（兼容远控虚拟屏）右下角，回退主屏
pub fn compute_tray_flyout_rect(
    hwnd: isize,
    width_px: f32,
    height_px: f32,
) -> Option<PhysicalRect> {
    let (work, scale) = active_cursor_work_and_scale(hwnd)?;
    let margin = (TRAY_FLYOUT_MARGIN_PX * scale).round() as i32;
    let width = ((width_px * scale).round() as i32).min((work.width - margin * 2).max(300));
    let height = ((height_px * scale).round() as i32).min((work.height as f32 * 0.78) as i32);
    Some(PhysicalRect {
        x: (work.right() - width - margin).max(work.x),
        y: (work.bottom() - height - margin).max(work.y),
        width,
        height,
    })
}

/// 常规居中悬浮窗口矩形（用于独立主面板与 680×520 设置页，优先跟随当前光标所在显示器）
pub fn compute_centered_panel_rect(
    hwnd: isize,
    width_px: f32,
    height_px: f32,
) -> Option<PhysicalRect> {
    let (work, scale) = active_cursor_work_and_scale(hwnd)?;
    let width = ((width_px * scale).round() as i32).min(work.width);
    let height = ((height_px * scale).round() as i32).min((work.height as f32 * 0.88) as i32);
    Some(PhysicalRect {
        x: work.x + (work.width - width) / 2,
        y: work.y + (work.height - height) / 2,
        width,
        height,
    })
}

/// 680 × 520 Win11 双栏设置页矩形（主屏居中，让右侧/左侧常驻贴边微签栏完全露出便于实时预览）
pub fn compute_settings_rect(hwnd: isize) -> Option<PhysicalRect> {
    compute_centered_panel_rect(hwnd, SETTINGS_WIDTH_PX, SETTINGS_HEIGHT_PX)
}
