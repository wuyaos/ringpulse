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
    PanelDragEnded,
    GlobalHotkeyPressed,
    WakeExistingInstance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PhysicalRect {
    pub fn right(self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(self) -> i32 {
        self.y + self.height
    }
}

/// 按屏幕宽高比归一化四象限对角线距离选择最近吸附边（16:9/21:9 宽屏下横穿中线绝不误跳顶/底边，拖向上方立刻识别顶边）
pub fn detect_nearest_side_in_work_area(work: PhysicalRect, cur_x: i32, cur_y: i32) -> DockSide {
    let w = (work.width.max(1)) as f32;
    let h = (work.height.max(1)) as f32;
    let frac_left = ((cur_x - work.x).max(0) as f32) / w;
    let frac_right = ((work.right() - cur_x).max(0) as f32) / w;
    let frac_top = ((cur_y - work.y).max(0) as f32) / h;
    let frac_bottom = ((work.bottom() - cur_y).max(0) as f32) / h;

    let mut best = (frac_left, DockSide::Left);
    for candidate in [
        (frac_right, DockSide::Right),
        (frac_top, DockSide::Top),
        (frac_bottom, DockSide::Bottom),
    ] {
        if candidate.0 < best.0 {
            best = candidate;
        }
    }
    best.1
}

/// 归一化四象限 + 滞回防抖拖拽切边判定：
/// - 屏幕按真实对角线划分为上/下/左/右四个直观象限，拖到上方区域即刻自然识别为顶边（不再必须贴死最顶 64px 才切换）；
/// - 贴边微调（靠近当前边）与跨对角线边界保留温和滞回（归一化净差 `0.032` 或贴边 `<= 56px` 且物理近 `12px`），既跟手又不抖动。
pub fn detect_dock_side_with_hysteresis(
    work: PhysicalRect,
    cur_x: i32,
    cur_y: i32,
    current_side: DockSide,
    scale: f32,
) -> DockSide {
    let w = (work.width.max(1)) as f32;
    let h = (work.height.max(1)) as f32;

    let dist_left = (cur_x - work.x).max(0);
    let dist_right = (work.right() - cur_x).max(0);
    let dist_top = (cur_y - work.y).max(0);
    let dist_bottom = (work.bottom() - cur_y).max(0);

    let frac_for = |side: DockSide| -> f32 {
        match side {
            DockSide::Left => dist_left as f32 / w,
            DockSide::Right => dist_right as f32 / w,
            DockSide::Top => dist_top as f32 / h,
            DockSide::Bottom => dist_bottom as f32 / h,
        }
    };
    let dist_for = |side: DockSide| -> i32 {
        match side {
            DockSide::Left => dist_left,
            DockSide::Right => dist_right,
            DockSide::Top => dist_top,
            DockSide::Bottom => dist_bottom,
        }
    };

    let nearest = detect_nearest_side_in_work_area(work, cur_x, cur_y);
    if nearest == current_side {
        return current_side;
    }

    let nearest_dist = dist_for(nearest);
    let current_dist = dist_for(current_side);
    let bezel_band = (56.0 * scale).round().max(40.0) as i32;
    let bezel_margin = (12.0 * scale).round().max(8.0) as i32;
    // 1. 明确贴近某条目标屏幕边缘时直接响应
    if nearest_dist <= bezel_band && nearest_dist + bezel_margin < current_dist {
        return nearest;
    }

    // 2. 在工作区四象限内拖动：新象限归一化距离明显优于当前边（过对角线缓冲 0.032）即流畅切换
    let current_frac = frac_for(current_side);
    let nearest_frac = frac_for(nearest);
    const QUADRANT_HYSTERESIS: f32 = 0.032;
    if nearest_frac + QUADRANT_HYSTERESIS < current_frac {
        nearest
    } else {
        current_side
    }
}

pub fn detect_near_edge(hwnd: isize, threshold_px: f32) -> Option<DockSide> {
    let client = win32::get_client_screen_rect(hwnd)?;
    let work = win32::get_work_area(hwnd)?;
    let threshold = (threshold_px * win32::dpi_scale(hwnd)).round() as i32;
    let distances = [
        ((client.x - work.x).abs(), DockSide::Left),
        ((work.right() - client.right()).abs(), DockSide::Right),
        ((client.y - work.y).abs(), DockSide::Top),
        ((work.bottom() - client.bottom()).abs(), DockSide::Bottom),
    ];
    distances
        .into_iter()
        .filter(|(dist, _)| *dist <= threshold)
        .min_by_key(|(dist, _)| *dist)
        .map(|(_, side)| side)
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
    if side.is_horizontal() {
        let max_w = ((work.width as f32) * 0.88).round().max(120.0 * scale) as i32;
        let min_w = (96.0 * scale).round() as i32;
        let width = ((width_px * scale).round() as i32).clamp(min_w, max_w.max(min_w));
        let max_h = (work.height - gap * 2).max(40);
        let height =
            ((height_px * scale).round() as i32).clamp((40.0 * scale).round() as i32, max_h);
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
        let width = (width_px * scale).round() as i32;
        let max_h = ((work.height as f32) * 0.84).round() as i32;
        let min_h = (64.0 * scale).round() as i32;
        let height = ((height_px * scale).round() as i32).clamp(min_h, max_h.max(min_h));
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

/// 贴边微签栏矩形（支持四边横竖自适应与 `4px` 悬浮圆角边距）
pub fn compute_edge_dock_rect(
    hwnd: isize,
    side: DockSide,
    width_px: f32,
    height_px: f32,
    saved_x: Option<i32>,
    saved_y: Option<i32>,
) -> Option<PhysicalRect> {
    let work = win32::get_work_area(hwnd)?;
    let scale = win32::dpi_scale(hwnd);
    Some(compute_edge_dock_rect_in_work(
        work, scale, side, width_px, height_px, saved_x, saved_y,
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
        x: raw_x.clamp(work.x + margin, (work.right() - width - margin).max(work.x)),
        y: raw_y.clamp(
            work.y + margin,
            (work.bottom() - height - margin).max(work.y),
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
        x: raw_x.clamp(work.x + margin, (work.right() - tip_w - margin).max(work.x)),
        y: raw_y.clamp(
            work.y + margin,
            (work.bottom() - tip_h - margin).max(work.y),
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

/// 托盘快捷浮层矩形：主工作区右下角时钟上方 12px、右侧内缩 12px
pub fn compute_tray_flyout_rect(
    hwnd: isize,
    width_px: f32,
    height_px: f32,
) -> Option<PhysicalRect> {
    let work = win32::get_primary_work_area().or_else(|| win32::get_work_area(hwnd))?;
    let scale = win32::dpi_scale(hwnd);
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

/// 常规居中悬浮窗口矩形（用于独立主面板与 680×520 设置页，不与屏幕边缘微签栏重叠）
pub fn compute_centered_panel_rect(
    hwnd: isize,
    width_px: f32,
    height_px: f32,
) -> Option<PhysicalRect> {
    let work = win32::get_work_area(hwnd).or_else(win32::get_primary_work_area)?;
    let scale = win32::dpi_scale(hwnd);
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
