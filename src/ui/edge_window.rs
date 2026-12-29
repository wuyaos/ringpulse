//! 独立常驻贴边微签栏窗口 `EdgeDockWindow`：
//! - 只要处于贴边模式就始终常驻在屏幕边缘，打开主面板、设置页或托盘浮层时绝不隐藏或变形消失；
//! - 内聚处理 5px 物理位移拖拽死区、单击具体圆环聚焦定位、内侧 `EdgeTooltipPopup` 坐标计算、4px 自动隐藏与全屏避让。

use std::time::{Duration, Instant};

use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::data::model::{DockSide, MotionMode, PanelMaterial, ProviderKind, ViewMode};
use crate::platform::win32::{
    self, EdgeSurfaceRequest, EdgeTransitionParams, PhysicalRect, WindowShowAction,
};
use crate::ui::store::{AppStore, PanelMode};
use crate::ui::theme;
use crate::ui::views::context_menu::is_context_menu_open;
use crate::ui::views::edge_dock::{
    compute_edge_dock_logical_size_px, compute_slot_center_point_logical_px,
    filter_edge_dock_accounts, hit_test_slot_at_logical_point, render_edge_dock,
};

const EDGE_DRAG_DEADZONE_PX: f32 = 5.0;
const EDGE_SIDE_FLIP_COOLDOWN_MS: u64 = 180;
const EDGE_WAKE_DWELL_MS: u64 = 110;
const POST_RETRACT_WAKE_COOLDOWN_MS: u64 = 450;
const HOVER_TOOLTIP_ENTER_DELAY_MS: u64 = 160;
const HOVER_SAFE_TRIANGLE_DELAY_MS: u64 = 120;
const HOVER_TOOLTIP_LEAVE_GRACE_MS: u64 = 240;
const DOUBLE_CLICK_WINDOW_MS: u64 = 300;
const WHEEL_ACTION_THROTTLE_MS: u64 = 110;
const AUTOHIDE_POLL_MS: u64 = 30;
const AUTOHIDE_FAR_RETRACTED_POLL_MS: u64 = 120;
const AUTOHIDE_APPROACH_RETRACTED_POLL_MS: u64 = 24;
const AUTOHIDE_WAKE_DWELL_POLL_MS: u64 = 16;
const AUTOHIDE_FULLSCREEN_POLL_MS: u64 = 600;
const FULLSCREEN_CHECK_INTERVAL_MS: u64 = 1500;
const HOVER_SYNC_FAST_POLL_MS: u64 = 45;
const HOVER_SYNC_IDLE_POLL_MS: u64 = 200;

#[derive(Debug, Clone, Copy)]
struct EdgeDragState {
    press_screen_x: i32,
    press_screen_y: i32,
    last_cursor_x: i32,
    last_cursor_y: i32,
    initial_dock_x: i32,
    initial_dock_y: i32,
    initial_side: DockSide,
    orig_dock_x: Option<i32>,
    orig_dock_y: Option<i32>,
    current_side: DockSide,
    last_side_flip_at: Option<Instant>,
    dragging: bool,
}

#[derive(Debug, Clone, Copy)]
enum DragWin32Op {
    None,
    MovePos {
        hwnd: isize,
        x: i32,
        y: i32,
        enter_drag_backdrop: Option<(PanelMaterial, u8)>,
    },
    ResizeRect {
        hwnd: isize,
        rect: PhysicalRect,
        enter_drag_backdrop: Option<(PanelMaterial, u8)>,
    },
    RestoreCancelled {
        hwnd: isize,
        rect: Option<PhysicalRect>,
        material: PanelMaterial,
        opacity_pct: u8,
    },
}

fn compute_offscreen_tucked_rect(
    work: PhysicalRect,
    dock_rect: PhysicalRect,
    side: DockSide,
    peek_px: i32,
) -> PhysicalRect {
    match side {
        DockSide::Right => PhysicalRect {
            x: work.right() - peek_px,
            y: dock_rect.y,
            width: dock_rect.width,
            height: dock_rect.height,
        },
        DockSide::Left => PhysicalRect {
            x: work.x - dock_rect.width + peek_px,
            y: dock_rect.y,
            width: dock_rect.width,
            height: dock_rect.height,
        },
        DockSide::Bottom => PhysicalRect {
            x: dock_rect.x,
            y: work.bottom() - peek_px,
            width: dock_rect.width,
            height: dock_rect.height,
        },
        DockSide::Top => PhysicalRect {
            x: dock_rect.x,
            y: work.y - dock_rect.height + peek_px,
            width: dock_rect.width,
            height: dock_rect.height,
        },
    }
}

pub struct EdgeDockWindow {
    pub store: Entity<AppStore>,
    items_scroll: ScrollHandle,
    drag: Option<EdgeDragState>,
    pressed_account_id: Option<String>,
    pending_right_click_account: Option<(String, String)>,
    last_click: Option<(String, Instant)>,
    last_wheel_at: Option<Instant>,
    hovered_slot_idx: Option<usize>,
    last_hover_cursor: Option<(i32, i32)>,
    moving_toward_tooltip: bool,
    last_sync_gen: u64,
    last_material_gen: u64,
    last_visible: bool,
    last_retracted: bool,
    last_side: DockSide,
    visual_side_override: Option<DockSide>,
    last_expanded_rect: Option<PhysicalRect>,
    edge_wake_dwell_since: Option<Instant>,
    retract_cooldown_until: Option<Instant>,
    require_leave_wake_band: bool,
    active_anim_seq: Option<u64>,
    autohide_task: Option<Task<()>>,
    hover_sync_task: Option<Task<()>>,
    hover_show_task: Option<Task<()>>,
    hover_hide_task: Option<Task<()>>,
    drag_poll_task: Option<Task<()>>,
    fullscreen_task: Option<Task<()>>,
}

impl EdgeDockWindow {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let weak_store = store.downgrade();
        window.on_window_should_close(cx, move |_window, cx| {
            if crate::is_app_quitting() {
                return true;
            }
            let _ = weak_store.update(cx, |s, cx| {
                s.edge_user_hidden = true;
                s.edge_sync_gen = s.edge_sync_gen.wrapping_add(1);
                s.hide_edge_tooltip(cx);
                s.sync_clock_ticker(cx);
                cx.notify();
            });
            false
        });

        cx.observe_in(&store, window, |this, store, window, cx| {
            let was_visible = this.last_visible;
            this.sync_native_window(window, cx);
            let s = store.read(cx);
            if (this.last_visible && !s.fullscreen_hidden) || was_visible != this.last_visible {
                cx.notify();
            }
        })
        .detach();

        let initial_side = store.read(cx).config.appearance.dock_side;
        let mut view = Self {
            store,
            items_scroll: ScrollHandle::new(),
            drag: None,
            pressed_account_id: None,
            pending_right_click_account: None,
            last_click: None,
            last_wheel_at: None,
            hovered_slot_idx: None,
            last_hover_cursor: None,
            moving_toward_tooltip: false,
            last_sync_gen: 0,
            last_material_gen: 0,
            last_visible: false,
            last_retracted: false,
            last_side: initial_side,
            visual_side_override: None,
            last_expanded_rect: None,
            edge_wake_dwell_since: None,
            retract_cooldown_until: None,
            require_leave_wake_band: false,
            active_anim_seq: None,
            autohide_task: None,
            hover_sync_task: None,
            hover_show_task: None,
            hover_hide_task: None,
            drag_poll_task: None,
            fullscreen_task: None,
        };
        view.sync_native_window(window, cx);
        view
    }

    pub fn hovered_slot_idx(&self) -> Option<usize> {
        self.hovered_slot_idx
    }

    pub fn items_scroll(&self) -> &ScrollHandle {
        &self.items_scroll
    }

    /// 结合槽位上限与实际物理视口压缩情况判断是否应启用滚动（避免小屏/高 DPI 压窄微签栏后右侧/底部账号被裁掉）
    pub fn is_items_scrollable(&self, visible_count: usize, side: DockSide, cx: &App) -> bool {
        if crate::ui::views::edge_dock::is_edge_dock_scrollable(visible_count, side) {
            return true;
        }
        let (desired_w, desired_h) = self.compute_current_geometry(cx);
        if let Some(hwnd) = win32::edge_hwnd()
            && let Some(rect) = win32::get_client_screen_rect(hwnd)
        {
            let scale = win32::dpi_scale(hwnd).max(0.5);
            let actual_w = rect.width as f32 / scale;
            let actual_h = rect.height as f32 / scale;
            if side.is_horizontal() {
                return actual_w > 1.0 && desired_w > actual_w + 2.0;
            }
            return actual_h > 1.0 && desired_h > actual_h + 2.0;
        }
        false
    }

    pub fn effective_dock_side(&self, configured_side: DockSide) -> DockSide {
        self.visual_side_override.unwrap_or(configured_side)
    }

    pub fn is_slot_pressed(&self, account_id: &str) -> bool {
        self.pressed_account_id.as_deref() == Some(account_id)
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.dragging)
    }

    pub fn on_collapsed_pill_click(&mut self, cx: &mut Context<Self>) {
        self.cancel_hover_tasks();
        self.hovered_slot_idx = None;
        self.store.update(cx, |s, cx| {
            s.hide_edge_tooltip(cx);
            s.open_main_panel(true, cx);
        });
    }

    fn cancel_hover_tasks(&mut self) {
        self.hover_show_task = None;
        self.hover_hide_task = None;
    }

    fn clear_hover_immediately(&mut self, cx: &mut Context<Self>) {
        self.cancel_hover_tasks();
        self.moving_toward_tooltip = false;
        self.last_hover_cursor = None;
        let is_pinned = self.store.read(cx).edge_tooltip.pinned;
        if self.hovered_slot_idx.is_some()
            || (!is_pinned && self.store.read(cx).edge_tooltip.visible)
        {
            self.hovered_slot_idx = None;
            if !is_pinned {
                self.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
            }
            cx.notify();
        }
    }

    /// 鼠标离开微签槽位或单卡后，启动 240ms 从容缓冲延迟（期间若移回则无缝取消，否则交由单卡执行反向滑出动画）
    fn schedule_hover_hide(&mut self, cx: &mut Context<Self>) {
        self.hover_show_task = None;
        self.moving_toward_tooltip = false;
        if self.hovered_slot_idx.is_some() {
            self.hovered_slot_idx = None;
            cx.notify();
        }
        let (tip_visible, tip_pinned) = {
            let tip = &self.store.read(cx).edge_tooltip;
            (tip.visible, tip.pinned)
        };
        if !tip_visible || tip_pinned || self.hover_hide_task.is_some() {
            return;
        }
        self.hover_hide_task = Some(cx.spawn(async move |weak_view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(HOVER_TOOLTIP_LEAVE_GRACE_MS))
                .await;
            let _ = weak_view.update(cx, |this, cx| {
                this.hover_hide_task = None;
                let still_inside = win32::edge_hwnd()
                    .and_then(win32::get_client_screen_rect)
                    .zip(win32::get_cursor_screen_pos())
                    .is_some_and(|(er, (px, py))| {
                        let on_edge =
                            px >= er.x && px <= er.right() && py >= er.y && py <= er.bottom();
                        on_edge || this.is_cursor_in_popover_or_bridge(er, px, py, cx)
                    });
                if !still_inside && !this.store.read(cx).edge_tooltip.pinned {
                    this.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
                }
            });
        }));
    }

    /// 判定物理光标是否位于悬停单卡窗口内，或正在穿过贴边微签与单卡之间的 12px 过渡走廊
    fn is_cursor_in_popover_or_bridge(
        &self,
        edge_rect: PhysicalRect,
        cur_x: i32,
        cur_y: i32,
        cx: &App,
    ) -> bool {
        if !self.store.read(cx).edge_tooltip.visible {
            return false;
        }
        let Some(tip_hwnd) = win32::tooltip_hwnd() else {
            return false;
        };
        let Some(tip_rect) = win32::get_client_screen_rect(tip_hwnd) else {
            return false;
        };
        let pad = (6.0 * win32::dpi_scale(tip_hwnd)).round().max(4.0) as i32;
        let inside_tip = cur_x >= tip_rect.x - pad
            && cur_x <= tip_rect.right() + pad
            && cur_y >= tip_rect.y - pad
            && cur_y <= tip_rect.bottom() + pad;
        if inside_tip {
            return true;
        }
        let side = self.store.read(cx).config.appearance.dock_side;
        if side.is_horizontal() {
            let min_y = edge_rect.y.min(tip_rect.y);
            let max_y = edge_rect.bottom().max(tip_rect.bottom());
            cur_y >= min_y
                && cur_y <= max_y
                && cur_x >= tip_rect.x - pad
                && cur_x <= tip_rect.right() + pad
        } else {
            let min_x = edge_rect.x.min(tip_rect.x);
            let max_x = edge_rect.right().max(tip_rect.right());
            cur_x >= min_x
                && cur_x <= max_x
                && cur_y >= tip_rect.y - pad
                && cur_y <= tip_rect.bottom() + pad
        }
    }

    fn compute_slot_screen_center(&self, idx: usize, cx: &App) -> Option<(i32, i32)> {
        let hwnd = win32::edge_hwnd()?;
        let edge_rect = win32::get_client_screen_rect(hwnd)?;
        let scale = win32::dpi_scale(hwnd);
        let s = self.store.read(cx);
        let side = s.config.appearance.dock_side;
        let (visible, _) =
            filter_edge_dock_accounts(&s.quotas, s.config.appearance.collapse_idle_in_dock);
        let (base_x, base_y) = compute_slot_center_point_logical_px(
            &visible,
            idx,
            side,
            s.config.appearance.dock_size,
            s.config.appearance.edge_countdown_mode,
            s.config.appearance.agy_pool_view,
        );
        // GPUI ScrollHandle::offset() 范围为 [-scroll_max, 0]，直接叠加即为可见区域内的逻辑坐标
        let scroll_offset = self.items_scroll.offset();
        let (offset_x, offset_y) = if side.is_horizontal() {
            (base_x + f32::from(scroll_offset.x), base_y)
        } else {
            (base_x, base_y + f32::from(scroll_offset.y))
        };
        let screen_x =
            (edge_rect.x + (offset_x * scale).round() as i32).clamp(edge_rect.x, edge_rect.right());
        let screen_y = (edge_rect.y + (offset_y * scale).round() as i32)
            .clamp(edge_rect.y, edge_rect.bottom());
        Some((screen_x, screen_y))
    }

    fn compute_geometry_for_side(&self, side: DockSide, cx: &App) -> (f32, f32) {
        let store = self.store.read(cx);
        let appearance = &store.config.appearance;
        let enabled_fallback = store
            .config
            .accounts
            .iter()
            .filter(|account| account.enabled)
            .count()
            .max(1);
        let (visible_count, dual_slot_count, has_idle_pill) = if store.quotas.is_empty() {
            (enabled_fallback, enabled_fallback, false)
        } else {
            let (visible, idle_count) =
                filter_edge_dock_accounts(&store.quotas, appearance.collapse_idle_in_dock);
            let dual_cnt = visible
                .iter()
                .filter(|quota| {
                    let (short_w, long_w) =
                        quota.resolve_concentric_windows_for_edge(appearance.agy_pool_view);
                    short_w.is_some() && long_w.is_some()
                })
                .count();
            (visible.len().max(1), dual_cnt, idle_count > 0)
        };
        compute_edge_dock_logical_size_px(
            visible_count,
            dual_slot_count,
            has_idle_pill,
            side,
            appearance.dock_size,
            appearance.edge_countdown_mode,
        )
    }

    fn compute_current_geometry(&self, cx: &App) -> (f32, f32) {
        let side = self.store.read(cx).config.appearance.dock_side;
        self.compute_geometry_for_side(side, cx)
    }

    fn sync_native_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hwnd) = win32::edge_hwnd() else {
            return;
        };
        let (
            should_show,
            sync_gen,
            material_gen,
            material,
            opacity_pct,
            side,
            dock_x,
            dock_y,
            always_on_top,
            is_retracted,
            fullscreen_hidden,
        ) = {
            let s = self.store.read(cx);
            (
                s.edge_should_be_visible(),
                s.edge_sync_gen,
                s.material_gen,
                s.config.appearance.material,
                s.config.appearance.backdrop_opacity_pct,
                s.config.appearance.dock_side,
                s.config.appearance.dock_x,
                s.config.appearance.dock_y,
                s.config.appearance.always_on_top,
                s.is_edge_retracted,
                s.fullscreen_hidden,
            )
        };

        if material_gen != self.last_material_gen || is_retracted != self.last_retracted {
            self.last_material_gen = material_gen;
            let bg_mat = if is_retracted {
                PanelMaterial::Solid
            } else {
                material
            };
            window.set_background_appearance(theme::to_tool_window_bg_appearance(bg_mat));
        }

        if !should_show {
            if self.last_visible || sync_gen != self.last_sync_gen {
                self.last_visible = false;
                self.last_sync_gen = sync_gen;
                self.autohide_task = None;
                self.hover_sync_task = None;
                self.cancel_hover_tasks();
                self.drag_poll_task = None;
                self.drag = None;
                self.active_anim_seq = None;
                self.visual_side_override = None;
                self.fullscreen_task = None;
                let seq = win32::next_edge_geometry_seq();
                cx.foreground_executor()
                    .spawn(async move {
                        if win32::current_edge_geometry_seq() != seq {
                            return;
                        }
                        win32::hide_window(hwnd);
                    })
                    .detach();
            }
            return;
        }

        // 抽屉动画或拖拽期间延后应用几何更新，但绝不吞掉 last_sync_gen，待结束瞬间自动补齐最新设置与账号变化
        if self.is_animating() || self.drag.as_ref().is_some_and(|d| d.dragging) {
            self.sync_watchers(window, cx);
            return;
        }

        let need_apply = !self.last_visible || sync_gen != self.last_sync_gen;
        let was_retracted = self.last_retracted;
        let prev_side = self.last_side;
        self.last_retracted = is_retracted;
        self.last_side = side;
        if need_apply {
            let was_visible = self.last_visible;
            self.last_visible = true;
            self.last_sync_gen = sync_gen;
            if was_visible && was_retracted && !is_retracted && !fullscreen_hidden {
                self.animate_retract_transition(false, window, cx);
                self.sync_watchers(window, cx);
                return;
            }
            let motion_mode = self.store.read(cx).config.appearance.motion_mode;
            if was_visible
                && !was_retracted
                && !is_retracted
                && !fullscreen_hidden
                && side != prev_side
                && motion_mode != MotionMode::Off
            {
                self.animate_side_switch_transition(prev_side, side, window, cx);
                self.sync_watchers(window, cx);
                return;
            }
            let prefer_cursor_monitor = self.store.update(cx, |s, _| {
                std::mem::take(&mut s.edge_snap_to_cursor_monitor)
            });
            let (width_px, height_px) = self.compute_current_geometry(cx);
            let computed_dock = win32::compute_edge_dock_rect(
                hwnd,
                side,
                width_px,
                height_px,
                dock_x,
                dock_y,
                prefer_cursor_monitor,
            );
            if computed_dock.is_some() {
                self.last_expanded_rect = computed_dock;
            }
            let expanded_hint = computed_dock.or(self.last_expanded_rect);
            let request = if is_retracted {
                EdgeSurfaceRequest::Retracted {
                    side,
                    expanded_hint,
                    dock_x,
                    dock_y,
                }
            } else {
                EdgeSurfaceRequest::Dock {
                    side,
                    width_px,
                    height_px,
                    dock_x,
                    dock_y,
                    prefer_cursor_monitor,
                }
            };
            let show_action = if fullscreen_hidden {
                WindowShowAction::Hide
            } else {
                WindowShowAction::ShowNoActivate
            };
            let params = EdgeTransitionParams {
                seq: win32::next_edge_geometry_seq(),
                hwnd,
                is_retracted,
                always_on_top,
                material,
                opacity_pct,
                request,
                show_action,
            };
            cx.foreground_executor()
                .spawn(async move {
                    win32::apply_edge_surface_transition(params);
                })
                .detach();
            window.refresh();
        }
        self.sync_watchers(window, cx);
    }

    /// 左键按下记录起点物理坐标，并启动唯一 DWM 硬件 VSync 光标拖拽泵
    /// （严格在 `weak_view.update` 借用期外执行 `SetWindowPos`，换边变形后立即 `window.refresh()` 保证横竖排版零错帧！）
    pub fn on_slot_mouse_down(
        &mut self,
        account_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_hover_tasks();
        if self.store.read(cx).is_edge_retracted || self.is_animating() || self.drag.is_some() {
            return;
        }
        let (current_side, orig_dock_x, orig_dock_y) = {
            let app = &self.store.read(cx).config.appearance;
            (app.dock_side, app.dock_x, app.dock_y)
        };
        if let (Some(hwnd), Some((press_x, press_y))) =
            (win32::edge_hwnd(), win32::get_cursor_screen_pos())
            && let Some(rect) = win32::get_client_screen_rect(hwnd)
        {
            self.pressed_account_id = account_id;
            cx.notify();
            self.drag = Some(EdgeDragState {
                press_screen_x: press_x,
                press_screen_y: press_y,
                last_cursor_x: press_x,
                last_cursor_y: press_y,
                initial_dock_x: rect.x,
                initial_dock_y: rect.y,
                initial_side: current_side,
                orig_dock_x,
                orig_dock_y,
                current_side,
                last_side_flip_at: None,
                dragging: false,
            });
            self.drag_poll_task = Some(cx.spawn_in(window, async move |weak_view, cx| {
                let bg_exec = cx.background_executor().clone();
                loop {
                    bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;
                    let lmb_down = win32::is_left_mouse_button_down();
                    let esc_down = win32::is_escape_key_down();
                    let cursor_pos = win32::get_cursor_screen_pos();
                    let mut keep_polling = false;
                    let mut win32_op = DragWin32Op::None;
                    let alive = weak_view
                        .update(cx, |this, cx| {
                            if this.drag.is_none() {
                                return;
                            }
                            if esc_down && this.drag.as_ref().is_some_and(|d| d.dragging) {
                                win32_op = this.cancel_drag(cx);
                            } else if lmb_down {
                                if let Some((cur_x, cur_y)) = cursor_pos {
                                    win32_op = this.step_drag_frame(cur_x, cur_y, cx);
                                }
                                keep_polling = this.drag.is_some();
                            } else {
                                this.on_drag_release(cx);
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                    // 在完全退出 App/Window 借用后再执行 Win32 移位/变形，GPUI 可同步无损处理 WM_SIZE/WM_MOVE
                    let mut resized = false;
                    match win32_op {
                        DragWin32Op::None => {}
                        DragWin32Op::MovePos {
                            hwnd,
                            x,
                            y,
                            enter_drag_backdrop,
                        } => {
                            let _ = enter_drag_backdrop;
                            win32::move_client_screen_pos(hwnd, x, y);
                        }
                        DragWin32Op::ResizeRect {
                            hwnd,
                            rect,
                            enter_drag_backdrop,
                        } => {
                            let _ = enter_drag_backdrop;
                            win32::set_client_screen_rect(hwnd, rect);
                            resized = true;
                        }
                        DragWin32Op::RestoreCancelled {
                            hwnd,
                            rect,
                            material,
                            opacity_pct,
                        } => {
                            if let Some(r) = rect {
                                win32::set_client_screen_rect(hwnd, r);
                                resized = true;
                            }
                            win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
                        }
                    }
                    if resized {
                        let _ = weak_view.update_in(cx, |_this, window, cx| {
                            window.refresh();
                            cx.notify();
                        });
                    }
                    if !keep_polling {
                        break;
                    }
                }
            }));
        }
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) -> DragWin32Op {
        self.drag_poll_task = None;
        self.pressed_account_id = None;
        let Some(drag) = self.drag.take() else {
            return DragWin32Op::None;
        };
        let (material, opacity_pct) = {
            let app = &self.store.read(cx).config.appearance;
            (app.material, app.backdrop_opacity_pct)
        };
        self.last_side = drag.initial_side;
        self.store.update(cx, |s, cx| {
            s.config.appearance.dock_side = drag.initial_side;
            s.config.appearance.dock_x = drag.orig_dock_x;
            s.config.appearance.dock_y = drag.orig_dock_y;
            cx.notify();
        });
        cx.notify();
        let Some(hwnd) = win32::edge_hwnd() else {
            return DragWin32Op::None;
        };
        let _ = win32::next_edge_geometry_seq();
        let (edge_w, edge_h) = self.compute_geometry_for_side(drag.initial_side, cx);
        let rect = win32::compute_edge_dock_rect(
            hwnd,
            drag.initial_side,
            edge_w,
            edge_h,
            drag.orig_dock_x,
            drag.orig_dock_y,
            false,
        );
        if rect.is_some() {
            self.last_expanded_rect = rect;
        }
        DragWin32Op::RestoreCancelled {
            hwnd,
            rect,
            material,
            opacity_pct,
        }
    }

    fn is_animating(&self) -> bool {
        self.active_anim_seq.is_some()
    }

    fn finish_anim(&mut self, seq: u64) -> bool {
        if self.active_anim_seq == Some(seq) {
            self.active_anim_seq = None;
            self.visual_side_override = None;
            true
        } else {
            false
        }
    }

    fn compute_physical_size_for_side(
        &self,
        side: DockSide,
        work: PhysicalRect,
        scale: f32,
        cx: &App,
    ) -> (i32, i32) {
        let (logical_w, logical_h) = self.compute_geometry_for_side(side, cx);
        crate::platform::compute_edge_dock_physical_size(work, scale, side, logical_w, logical_h)
    }

    /// 纯计算单帧四边拖拽几何（物理外框碰边 + 推边 + 光标吸附带，不直接调用 SetWindowPos，交由 VSync 泵在借用期外执行）
    fn step_drag_frame(&mut self, cur_x: i32, cur_y: i32, cx: &mut Context<Self>) -> DragWin32Op {
        let Some(mut drag) = self.drag else {
            return DragWin32Op::None;
        };
        let Some(hwnd) = win32::edge_hwnd() else {
            return DragWin32Op::None;
        };
        if drag.dragging && cur_x == drag.last_cursor_x && cur_y == drag.last_cursor_y {
            return DragWin32Op::None;
        }
        let scale = win32::dpi_scale_at_point(cur_x, cur_y, hwnd);
        let deadzone = (EDGE_DRAG_DEADZONE_PX * scale).round() as i32;
        let dx = cur_x - drag.press_screen_x;
        let dy = cur_y - drag.press_screen_y;
        let mut enter_drag_backdrop = None;
        if !drag.dragging && (dx.abs() + dy.abs()) >= deadzone {
            drag.dragging = true;
            self.pressed_account_id = None;
            self.cancel_hover_tasks();
            let (material, opacity_pct) = {
                let s = self.store.read(cx);
                (
                    s.config.appearance.material,
                    s.config.appearance.backdrop_opacity_pct,
                )
            };
            enter_drag_backdrop = Some((material, opacity_pct));
            self.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
            cx.notify();
        }
        if !drag.dragging {
            self.drag = Some(drag);
            return DragWin32Op::None;
        }
        drag.last_cursor_x = cur_x;
        drag.last_cursor_y = cur_y;

        let mut op = DragWin32Op::None;
        if let Some(work) =
            win32::get_work_area_at_point(cur_x, cur_y).or_else(|| win32::get_work_area(hwnd))
        {
            let flip_cooling = drag
                .last_side_flip_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(EDGE_SIDE_FLIP_COOLDOWN_MS));
            let nearest_side = if flip_cooling {
                drag.current_side
            } else {
                win32::detect_dock_side_with_hysteresis(work, cur_x, cur_y, drag.current_side)
            };
            let side_changed = nearest_side != drag.current_side;
            let orientation_changed =
                side_changed && nearest_side.is_horizontal() != drag.current_side.is_horizontal();
            if side_changed {
                drag.current_side = nearest_side;
                drag.last_side_flip_at = Some(Instant::now());
                self.last_side = nearest_side;
                self.store.update(cx, |s, cx| {
                    s.config.appearance.dock_side = nearest_side;
                    cx.notify();
                });
            }
            let (width, height) =
                self.compute_physical_size_for_side(nearest_side, work, scale, cx);
            let (raw_x, raw_y) = if orientation_changed {
                (cur_x - width / 2, cur_y - height / 2)
            } else {
                (drag.initial_dock_x + dx, drag.initial_dock_y + dy)
            };
            let max_x = (work.right() - width).max(work.x);
            let max_y = (work.bottom() - height).max(work.y);
            let clamped_x = raw_x.clamp(work.x, max_x);
            let clamped_y = raw_y.clamp(work.y, max_y);
            let target_rect = PhysicalRect {
                x: clamped_x,
                y: clamped_y,
                width,
                height,
            };
            let _ = win32::next_edge_geometry_seq();
            // 换向或顶墙钳制时立即重锚基准坐标，彻底消除贴边回拉空程
            if orientation_changed || clamped_x != raw_x {
                drag.initial_dock_x = clamped_x;
                drag.press_screen_x = cur_x;
            }
            if orientation_changed || clamped_y != raw_y {
                drag.initial_dock_y = clamped_y;
                drag.press_screen_y = cur_y;
            }
            if orientation_changed {
                op = DragWin32Op::ResizeRect {
                    hwnd,
                    rect: target_rect,
                    enter_drag_backdrop,
                };
            } else {
                op = DragWin32Op::MovePos {
                    hwnd,
                    x: target_rect.x,
                    y: target_rect.y,
                    enter_drag_backdrop,
                };
            }
        }
        self.drag = Some(drag);
        op
    }

    /// 左键松开时位移 <5px 视为单击（或 300ms 内同圆环双击直达主面板聚焦）；否则触发 DWM VSync 磁吸滑归目标边并恢复磨砂
    pub fn on_drag_release(&mut self, cx: &mut Context<Self>) {
        self.drag_poll_task = None;
        let pressed_id = self.pressed_account_id.take();
        let Some(drag) = self.drag.take() else {
            if pressed_id.is_some() {
                cx.notify();
            }
            return;
        };
        cx.notify();
        if !drag.dragging {
            if let Some(acc_id) = pressed_id {
                let is_double_click = self.last_click.as_ref().is_some_and(|(prev_id, at)| {
                    prev_id == &acc_id
                        && at.elapsed() <= Duration::from_millis(DOUBLE_CLICK_WINDOW_MS)
                });
                if is_double_click {
                    self.last_click = None;
                    self.cancel_hover_tasks();
                    self.hovered_slot_idx = None;
                    self.store.update(cx, |s, cx| {
                        s.hide_edge_tooltip(cx);
                        s.open_main_panel_focused(acc_id, true, cx);
                    });
                    return;
                }
                self.last_click = Some((acc_id.clone(), Instant::now()));
                let slot_idx = {
                    let s = self.store.read(cx);
                    let (visible, _) = filter_edge_dock_accounts(
                        &s.quotas,
                        s.config.appearance.collapse_idle_in_dock,
                    );
                    visible.iter().position(|q| q.account_id == acc_id)
                };
                if let Some(idx) = slot_idx
                    && let Some((cx_pos, cy_pos)) = self.compute_slot_screen_center(idx, cx)
                {
                    self.store.update(cx, |s, cx| {
                        s.toggle_pin_edge_tooltip(acc_id, cx_pos, cy_pos, cx);
                    });
                }
            } else {
                self.last_click = None;
                if self.store.read(cx).edge_tooltip.pinned {
                    self.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
                }
            }
            return;
        }
        self.last_click = None;
        if let Some(hwnd) = win32::edge_hwnd() {
            let (material, opacity_pct, motion_mode) = {
                let s = self.store.read(cx);
                (
                    s.config.appearance.material,
                    s.config.appearance.backdrop_opacity_pct,
                    s.config.appearance.motion_mode,
                )
            };
            let current_rect = win32::get_client_screen_rect(hwnd);
            let release_cursor = win32::get_cursor_screen_pos();
            let target_work = release_cursor
                .and_then(|(cur_x, cur_y)| win32::get_work_area_at_point(cur_x, cur_y))
                .or_else(|| win32::get_work_area(hwnd));
            // 保持当前横/竖姿态所见即所得，若跨中线松手则就近吸附至同方向对边（左↔右 / 上↔下）
            let side = match (target_work, release_cursor) {
                (Some(work), Some((cx_pos, cy_pos))) => crate::platform::resolve_release_dock_side(
                    work,
                    cx_pos,
                    cy_pos,
                    drag.current_side,
                ),
                _ => drag.current_side,
            };
            self.last_side = side;
            let (edge_w, edge_h) = self.compute_geometry_for_side(side, cx);
            let scale = release_cursor
                .map(|(x, y)| win32::dpi_scale_at_point(x, y, hwnd))
                .unwrap_or_else(|| win32::dpi_scale(hwnd));
            let (dock_x, dock_y) = if side.is_horizontal() {
                (current_rect.map(|r| r.x), None)
            } else {
                (None, current_rect.map(|r| r.y))
            };
            self.store.update(cx, |s, cx| {
                s.set_dock_position(side, dock_x, dock_y, cx);
                self.last_sync_gen = s.edge_sync_gen;
            });

            let target = target_work
                .map(|work| {
                    crate::platform::compute_edge_dock_rect_in_work(
                        work, scale, side, edge_w, edge_h, dock_x, dock_y,
                    )
                })
                .or_else(|| {
                    win32::compute_edge_dock_rect(hwnd, side, edge_w, edge_h, dock_x, dock_y, false)
                });
            if let Some(target) = target {
                self.last_expanded_rect = Some(target);
                let work_bounds = target_work.or_else(|| win32::get_work_area(hwnd));
                let start = current_rect.unwrap_or(target);
                let seq = win32::next_edge_geometry_seq();
                self.active_anim_seq = Some(seq);
                // 磁吸落边始终采用无过冲的流畅减速曲线，贴合物理边界不反弹卡顿
                let snap_mode = if motion_mode == MotionMode::Off {
                    MotionMode::Off
                } else {
                    MotionMode::Fluent
                };
                let snap_ms = win32::motion_window_duration_ms(snap_mode, false);
                cx.spawn(async move |weak_view, cx| {
                    let bg_exec = cx.background_executor().clone();
                    if start.width != target.width || start.height != target.height {
                        win32::set_client_screen_rect(
                            hwnd,
                            PhysicalRect {
                                x: start.x,
                                y: start.y,
                                width: target.width,
                                height: target.height,
                            },
                        );
                    }
                    let completed = if snap_ms > 0 && (start.x != target.x || start.y != target.y) {
                        run_vsync_slide(
                            hwnd,
                            seq,
                            start,
                            target,
                            snap_ms as f32,
                            snap_mode,
                            false,
                            work_bounds,
                            &bg_exec,
                        )
                        .await
                    } else {
                        win32::move_client_screen_pos(hwnd, target.x, target.y);
                        win32::current_edge_geometry_seq() == seq
                    };
                    if completed && win32::current_edge_geometry_seq() == seq {
                        win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
                    }
                    let _ = weak_view.update(cx, |this, cx| {
                        if !this.finish_anim(seq) {
                            return;
                        }
                        if this.store.read(cx).edge_sync_gen != this.last_sync_gen {
                            this.store.update(cx, |_, cx| cx.notify());
                        } else {
                            this.sync_hover_from_win32_cursor(cx);
                        }
                    });
                })
                .detach();
            } else {
                win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
            }
        }
    }

    /// 中键按下圆环槽位：直接触发该账号独立刷新
    pub fn on_slot_middle_click(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.store.read(cx).is_edge_retracted || self.is_animating() || self.drag.is_some() {
            return;
        }
        self.store.update(cx, |s, cx| {
            s.trigger_single_account_refresh(account_id, cx);
        });
    }

    /// 非滚动态贴边胶囊滚轮交互：
    /// - 单卡固定态：滚轮无缝切换上/下一个账号单卡并同步定位；
    /// - 未固定态且无需滚动：有 Antigravity 账号时循环切换 `AgyPoolView`，否则切换 `ViewMode`（剩余 ↔ 已用）。
    pub fn on_dock_scroll_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if self.store.read(cx).is_edge_retracted
            || self.is_animating()
            || self.drag.is_some()
            || is_context_menu_open()
        {
            return;
        }
        if self
            .last_wheel_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(WHEEL_ACTION_THROTTLE_MS))
        {
            return;
        }
        let delta_px = event.delta.pixel_delta(px(24.0));
        let dy = f32::from(delta_px.y);
        let dx = f32::from(delta_px.x);
        let primary = if dy.abs() >= dx.abs() { dy } else { dx };
        if primary.abs() < 0.5 {
            return;
        }
        let step: isize = if primary > 0.0 { -1 } else { 1 };

        let (is_pinned, pinned_account_id, visible_ids, is_scrollable, has_agy) = {
            let s = self.store.read(cx);
            let (visible, _) =
                filter_edge_dock_accounts(&s.quotas, s.config.appearance.collapse_idle_in_dock);
            let ids: Vec<String> = visible.iter().map(|q| q.account_id.clone()).collect();
            let scrollable = self.is_items_scrollable(ids.len(), s.config.appearance.dock_side, cx);
            let agy = s
                .quotas
                .iter()
                .any(|q| q.provider == ProviderKind::Antigravity);
            (
                s.edge_tooltip.pinned && s.edge_tooltip.visible,
                s.edge_tooltip.account_id.clone(),
                ids,
                scrollable,
                agy,
            )
        };

        if is_pinned {
            if visible_ids.len() >= 2 {
                let cur_idx = pinned_account_id
                    .as_deref()
                    .and_then(|id| visible_ids.iter().position(|item| item == id))
                    .unwrap_or(0);
                let next_idx =
                    (cur_idx as isize + step).rem_euclid(visible_ids.len() as isize) as usize;
                let next_id = visible_ids[next_idx].clone();
                if let Some((cx_pos, cy_pos)) = self.compute_slot_screen_center(next_idx, cx) {
                    self.last_wheel_at = Some(Instant::now());
                    cx.stop_propagation();
                    self.store.update(cx, |s, cx| {
                        s.toggle_pin_edge_tooltip(next_id, cx_pos, cy_pos, cx);
                    });
                }
            }
            return;
        }

        if !is_scrollable {
            self.last_wheel_at = Some(Instant::now());
            cx.stop_propagation();
            if has_agy {
                self.store.update(cx, |s, cx| {
                    s.mutate_appearance(cx, |app| {
                        app.agy_pool_view = app.agy_pool_view.toggle();
                    });
                });
            } else {
                self.store.update(cx, |s, cx| {
                    s.mutate_appearance(cx, |app| {
                        app.view_mode = if app.view_mode == ViewMode::Remaining {
                            ViewMode::Used
                        } else {
                            ViewMode::Remaining
                        };
                    });
                });
            }
        }
    }

    /// 悬停第 idx 个账号圆环时，仅唤起单卡预览悬浮窗（首次 160ms 防划过抖动，斜向朝单卡移动加 120ms Safe Triangle 防误切，离开后 240ms 缓冲再动画收起）
    pub fn on_slot_hover(
        &mut self,
        idx: usize,
        account_id: String,
        hovered: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !hovered {
            if self.hovered_slot_idx == Some(idx) {
                self.schedule_hover_hide(cx);
            }
            return;
        }
        if self.drag.is_some() || self.is_animating() || is_context_menu_open() {
            return;
        }
        let panel_blocking = matches!(
            self.store.read(cx).panel_mode,
            PanelMode::Main | PanelMode::Settings
        );
        if panel_blocking {
            self.clear_hover_immediately(cx);
            return;
        }
        self.apply_hovered_slot(idx, account_id, cx);
    }

    fn show_tooltip_for_slot_now(
        &mut self,
        idx: usize,
        account_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some((slot_center_x, slot_center_y)) = self.compute_slot_screen_center(idx, cx) else {
            return;
        };
        self.store.update(cx, |s, cx| {
            s.show_edge_tooltip(account_id, slot_center_x, slot_center_y, cx)
        });
    }

    fn update_hover_cursor_direction(&mut self, cur_x: i32, cur_y: i32, cx: &App) {
        if let Some((prev_x, prev_y)) = self.last_hover_cursor {
            let dx = cur_x - prev_x;
            let dy = cur_y - prev_y;
            if dx != 0 || dy != 0 {
                let (tip_visible, side) = {
                    let s = self.store.read(cx);
                    (s.edge_tooltip.visible, s.config.appearance.dock_side)
                };
                self.moving_toward_tooltip = tip_visible
                    && match side {
                        DockSide::Right => dx < 0,
                        DockSide::Left => dx > 0,
                        DockSide::Top => dy > 0,
                        DockSide::Bottom => dy < 0,
                    };
            } else {
                self.moving_toward_tooltip = false;
            }
        }
        self.last_hover_cursor = Some((cur_x, cur_y));
    }

    fn apply_hovered_slot(&mut self, idx: usize, account_id: String, cx: &mut Context<Self>) {
        self.hover_hide_task = None;
        if let Some((cur_x, cur_y)) = win32::get_cursor_screen_pos()
            && self.last_hover_cursor != Some((cur_x, cur_y))
        {
            self.update_hover_cursor_direction(cur_x, cur_y, cx);
        }
        let slot_changed = self.hovered_slot_idx != Some(idx);
        let (tooltip_already_visible, tooltip_pinned, same_tooltip_account) = {
            let tip = &self.store.read(cx).edge_tooltip;
            (
                tip.visible,
                tip.pinned,
                tip.account_id.as_deref() == Some(account_id.as_str()),
            )
        };
        if slot_changed {
            self.hovered_slot_idx = Some(idx);
            cx.notify();
        }
        // 单卡已固定时，悬停其他圆环不强行抢占，需再次单击切换或点击外部解除固定
        if tooltip_pinned {
            return;
        }
        if !slot_changed && tooltip_already_visible && same_tooltip_account {
            return;
        }
        if !slot_changed && self.hover_show_task.is_some() {
            return;
        }
        if tooltip_already_visible {
            if !same_tooltip_account && self.moving_toward_tooltip {
                // Safe Triangle 防误切：光标正斜向移向单卡按钮时，跨槽切换加 120ms 防抖
                self.hover_show_task = Some(cx.spawn(async move |weak_view, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(HOVER_SAFE_TRIANGLE_DELAY_MS))
                        .await;
                    let _ = weak_view.update(cx, |this, cx| {
                        this.hover_show_task = None;
                        let blocked = this.drag.is_some()
                            || this.is_animating()
                            || is_context_menu_open()
                            || this.store.read(cx).edge_tooltip.pinned
                            || matches!(
                                this.store.read(cx).panel_mode,
                                PanelMode::Main | PanelMode::Settings
                            );
                        if !blocked && this.hovered_slot_idx == Some(idx) {
                            this.show_tooltip_for_slot_now(idx, account_id, cx);
                        }
                    });
                }));
            } else {
                self.hover_show_task = None;
                self.show_tooltip_for_slot_now(idx, account_id, cx);
            }
        } else if slot_changed || self.hover_show_task.is_none() {
            self.hover_show_task = Some(cx.spawn(async move |weak_view, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(HOVER_TOOLTIP_ENTER_DELAY_MS))
                    .await;
                let _ = weak_view.update(cx, |this, cx| {
                    this.hover_show_task = None;
                    let blocked = this.drag.is_some()
                        || this.is_animating()
                        || is_context_menu_open()
                        || matches!(
                            this.store.read(cx).panel_mode,
                            PanelMode::Main | PanelMode::Settings
                        );
                    if !blocked && this.hovered_slot_idx == Some(idx) {
                        this.show_tooltip_for_slot_now(idx, account_id, cx);
                    }
                });
            }));
        }
    }

    /// Win32 物理光标实时兜底同步（返回 `true` 表示光标位于微签附近/悬停态，需保持 45ms 高频轮询；远离时自动降频至 200ms）：
    /// 1. 自动收起滑出到静止光标下、或关闭主面板/菜单后无需晃动鼠标即刻弹出对应单卡小窗；
    /// 2. 校验 `WindowFromPoint` 未被其他应用遮挡（非置顶模式下绝不隔窗误弹幽灵悬浮卡）；
    /// 3. 光标一旦移出贴边栏立即关闭单卡小窗，彻底根除无焦点工具窗漏发 `on_hover(false)` 导致小窗卡住与自动收起死锁！
    fn sync_hover_from_win32_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        if self.drag.is_some() || self.is_animating() || is_context_menu_open() {
            self.clear_hover_immediately(cx);
            return false;
        }
        let (should_track, side, dock_size, cd_mode, agy_pool, collapse_idle) = {
            let s = self.store.read(cx);
            let active = s.edge_should_be_visible()
                && !s.is_edge_retracted
                && !s.fullscreen_hidden
                && !matches!(s.panel_mode, PanelMode::Main | PanelMode::Settings);
            (
                active,
                s.config.appearance.dock_side,
                s.config.appearance.dock_size,
                s.config.appearance.edge_countdown_mode,
                s.config.appearance.agy_pool_view,
                s.config.appearance.collapse_idle_in_dock,
            )
        };
        if !should_track {
            self.clear_hover_immediately(cx);
            return false;
        }
        let (Some(hwnd), Some((cur_x, cur_y))) =
            (win32::edge_hwnd(), win32::get_cursor_screen_pos())
        else {
            return false;
        };
        let Some(rect) = win32::get_client_screen_rect(hwnd) else {
            return false;
        };
        self.update_hover_cursor_direction(cur_x, cur_y, cx);
        let inside_edge =
            cur_x >= rect.x && cur_x <= rect.right() && cur_y >= rect.y && cur_y <= rect.bottom();
        let in_popover = self.is_cursor_in_popover_or_bridge(rect, cur_x, cur_y, cx);
        let is_pinned = self.store.read(cx).edge_tooltip.pinned;

        // 固定单卡态：按 Esc 或在微签栏+单卡外部点击鼠标任意键立即收起单卡
        if is_pinned {
            if win32::is_escape_key_down() {
                self.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
                return false;
            }
            if !inside_edge
                && !in_popover
                && (win32::is_left_mouse_button_down() || win32::is_right_mouse_button_down())
            {
                self.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
                return false;
            }
        }

        if in_popover && !inside_edge {
            self.hover_hide_task = None;
            self.hover_show_task = None;
            if self.hovered_slot_idx.is_some() {
                self.hovered_slot_idx = None;
                cx.notify();
            }
            return true;
        }

        if !inside_edge || !win32::is_window_at_point_unobstructed(hwnd, cur_x, cur_y) {
            self.schedule_hover_hide(cx);
            let near_pad = (48.0 * win32::dpi_scale(hwnd)).round() as i32;
            let near_dock = cur_x >= rect.x - near_pad
                && cur_x <= rect.right() + near_pad
                && cur_y >= rect.y - near_pad
                && cur_y <= rect.bottom() + near_pad;
            return near_dock || is_pinned || self.hover_hide_task.is_some();
        }
        let scale = win32::dpi_scale(hwnd).max(0.5);
        let lx = (cur_x - rect.x) as f32 / scale;
        let ly = (cur_y - rect.y) as f32 / scale;
        let (needs_scroll, hit) = {
            let s = self.store.read(cx);
            let (visible, _) = filter_edge_dock_accounts(&s.quotas, collapse_idle);
            let scrollable = self.is_items_scrollable(visible.len(), side, cx);
            let found = if scrollable {
                None
            } else {
                hit_test_slot_at_logical_point(&visible, lx, ly, side, dock_size, cd_mode, agy_pool)
                    .and_then(|idx| visible.get(idx).map(|q| (idx, q.account_id.clone())))
            };
            (scrollable, found)
        };
        if !needs_scroll {
            match hit {
                Some((idx, acc_id)) => self.apply_hovered_slot(idx, acc_id, cx),
                None => self.schedule_hover_hide(cx),
            }
        }
        true
    }

    pub fn on_root_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if !hovered {
            self.schedule_hover_hide(cx);
        }
    }

    pub fn on_slot_right_click(&mut self, account_id: String, alias: String) {
        self.pending_right_click_account = Some((account_id, alias));
    }

    pub fn on_right_click(&mut self, cx: &mut Context<Self>) {
        if self.is_dragging() {
            self.pending_right_click_account = None;
            return;
        }
        self.cancel_hover_tasks();
        self.hovered_slot_idx = None;
        cx.notify();
        let target_account = self.pending_right_click_account.take();
        self.store.update(cx, |s, cx| {
            s.open_context_menu_at_cursor(target_account, cx)
        });
    }

    pub fn wake_retracted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.store.read(cx).is_edge_retracted || self.is_animating() {
            return;
        }
        self.edge_wake_dwell_since = None;
        self.retract_cooldown_until = None;
        self.require_leave_wake_band = false;
        self.animate_retract_transition(false, window, cx);
    }

    fn retract_to_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let can_retract = {
            let s = self.store.read(cx);
            let panel_locked = s.panel_mode == PanelMode::Main && s.panel_opened_from_edge;
            !s.is_edge_retracted
                && !self.is_animating()
                && s.edge_should_be_visible()
                && s.config.appearance.edge_auto_hide
                && !panel_locked
                && self.drag.is_none()
                && !is_context_menu_open()
        };
        if !can_retract {
            return;
        }
        if let Some(hwnd) = win32::edge_hwnd()
            && let Some(rect) = win32::get_client_screen_rect(hwnd)
        {
            self.last_expanded_rect = Some(rect);
        }
        self.cancel_hover_tasks();
        self.hovered_slot_idx = None;
        self.edge_wake_dwell_since = None;
        self.store.update(cx, |s, cx| s.hide_edge_tooltip(cx));
        self.animate_retract_transition(true, window, cx);
    }

    /// 固定尺寸硬件 VSync 抽屉滑移（Drawer Slide）：
    /// - 全程使用 `DwmFlush()` 锁帧 + `BlurBehind` 消除 Win11 Acrylic 移动 15fps 顿挫，保持完整胶囊尺寸仅做 `SWP_NOSIZE` 平移；
    /// - 收起到位后**严格在退出 `update_in` 借用期之后**再执行 `set_client_screen_rect(strip_rect)`，确保 GPUI 完整收到 `WM_SIZE` 并将 `viewport_size` 切为精确 `4px` 长条！
    fn animate_retract_transition(
        &mut self,
        to_retracted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hwnd) = win32::edge_hwnd() else {
            return;
        };
        let (side, dock_x, dock_y, material, opacity_pct, motion_mode) = {
            let s = self.store.read(cx);
            (
                s.config.appearance.dock_side,
                s.config.appearance.dock_x,
                s.config.appearance.dock_y,
                s.config.appearance.material,
                s.config.appearance.backdrop_opacity_pct,
                s.config.appearance.motion_mode,
            )
        };
        let (edge_w, edge_h) = self.compute_current_geometry(cx);
        let Some(dock_rect) =
            win32::compute_edge_dock_rect(hwnd, side, edge_w, edge_h, dock_x, dock_y, false)
        else {
            return;
        };
        self.last_expanded_rect = Some(dock_rect);
        let Some(work) = win32::get_work_area(hwnd) else {
            return;
        };
        // 收起与呼出均先在屏外 (0px) 完成换尺与 1 帧渲染就绪，再顺滑切入，彻底消除旧 SwapChain 残影
        let tucked_pos = compute_offscreen_tucked_rect(work, dock_rect, side, 0);
        let strip_rect =
            win32::compute_edge_retracted_rect(hwnd, side, Some(dock_rect), dock_x, dock_y)
                .unwrap_or(tucked_pos);
        let offscreen_strip = compute_offscreen_tucked_rect(work, strip_rect, side, 0);

        let seq = win32::next_edge_geometry_seq();
        self.active_anim_seq = Some(seq);
        if !to_retracted {
            self.last_retracted = false;
            window.set_background_appearance(theme::to_tool_window_bg_appearance(material));
            self.store
                .update(cx, |s, cx| s.set_edge_retracted(false, cx));
            window.refresh();
        }

        let duration_ms = win32::motion_window_duration_ms(motion_mode, to_retracted);
        let (slide_from, slide_to) = if to_retracted {
            let cur = win32::get_client_screen_rect(hwnd).unwrap_or(dock_rect);
            let start = if cur.width == dock_rect.width && cur.height == dock_rect.height {
                cur
            } else {
                dock_rect
            };
            (start, tucked_pos)
        } else {
            (tucked_pos, dock_rect)
        };

        cx.spawn_in(window, async move |weak_view, cx| {
            let bg_exec = cx.background_executor().clone();
            if win32::current_edge_geometry_seq() != seq {
                let _ = weak_view.update_in(cx, |this, window, cx| {
                    if this.finish_anim(seq)
                        && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                    {
                        this.sync_native_window(window, cx);
                    }
                });
                return;
            }
            let animate = duration_ms > 0 && motion_mode != MotionMode::Off;
            if !to_retracted {
                // 唤醒展开前先让 8px 胶囊短条轻滑隐入边缘，衔接大胶囊滑出，消除瞬间跳变感
                if animate
                    && let Some(cur_strip) = win32::get_client_screen_rect(hwnd)
                    && cur_strip.width == strip_rect.width
                    && cur_strip.height == strip_rect.height
                {
                    let tuck_ms = match motion_mode {
                        MotionMode::Crisp => 45.0_f32,
                        MotionMode::Fluent | MotionMode::Spring => 65.0_f32,
                        MotionMode::Off => 0.0_f32,
                    };
                    if tuck_ms > 0.0
                        && !run_vsync_slide(
                            hwnd,
                            seq,
                            cur_strip,
                            offscreen_strip,
                            tuck_ms,
                            motion_mode,
                            true,
                            None,
                            &bg_exec,
                        )
                        .await
                    {
                        let _ = weak_view.update_in(cx, |this, window, cx| {
                            if this.finish_anim(seq)
                                && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                            {
                                this.sync_native_window(window, cx);
                            }
                        });
                        return;
                    }
                }
                win32::set_retracted_strip_style(hwnd, false);
            }
            if !to_retracted {
                win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
            }
            if !to_retracted {
                win32::set_client_screen_rect(hwnd, if animate { slide_from } else { dock_rect });
                if animate {
                    // 等待 1 个硬件 VSync 让 GPUI 屏外完整绘制展开态胶囊，再无闪烁滑入
                    bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;
                }
            }
            if animate {
                if !run_vsync_slide(
                    hwnd,
                    seq,
                    slide_from,
                    slide_to,
                    duration_ms as f32,
                    motion_mode,
                    to_retracted,
                    None,
                    &bg_exec,
                )
                .await
                {
                    let _ = weak_view.update_in(cx, |this, window, cx| {
                        if this.finish_anim(seq)
                            && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                        {
                            this.sync_native_window(window, cx);
                        }
                    });
                    return;
                }
            } else if to_retracted {
                win32::move_client_screen_pos(hwnd, slide_to.x, slide_to.y);
            }

            // 第一步：仅在 update_in 内更新 GPUI 状态，保持动画锁直至原生窗口落位（第三步统一释放），彻底消除落位前误唤醒竞态
            let mut commit_strip = false;
            let mut commit_expanded = false;
            let mut needs_resync = false;
            let _ = weak_view.update_in(cx, |this, window, cx| {
                if win32::current_edge_geometry_seq() != seq {
                    needs_resync = this.store.read(cx).edge_sync_gen != this.last_sync_gen;
                    return;
                }
                let still_autohide = {
                    let s = this.store.read(cx);
                    s.config.appearance.edge_auto_hide && s.edge_should_be_visible()
                };
                if to_retracted && still_autohide {
                    this.last_retracted = true;
                    window.set_background_appearance(theme::to_tool_window_bg_appearance(
                        PanelMaterial::Solid,
                    ));
                    this.store
                        .update(cx, |s, cx| s.set_edge_retracted(true, cx));
                    this.sync_watchers(window, cx);
                    window.refresh();
                    commit_strip = true;
                } else {
                    commit_expanded = true;
                    this.sync_watchers(window, cx);
                    this.sync_hover_from_win32_cursor(cx);
                }
                needs_resync = this.store.read(cx).edge_sync_gen != this.last_sync_gen;
            });

            // 第二步：退出 update_in 释放 Window/App 借用后再执行 SetWindowPos，确保 GPUI 完整处理 WM_SIZE 更新 viewport_size
            if win32::current_edge_geometry_seq() == seq {
                if commit_strip {
                    win32::set_retracted_strip_style(hwnd, true);
                    win32::apply_dwm_backdrop(hwnd, PanelMaterial::Solid, 100, true);
                    // 先在屏外切为 8px 胶囊尺寸并等 1 个 VSync 让 GPUI 绘完分段长条，再轻柔滑入屏幕边缘
                    win32::set_client_screen_rect(hwnd, offscreen_strip);
                    bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;
                    if win32::current_edge_geometry_seq() == seq {
                        let strip_enter_ms = match motion_mode {
                            MotionMode::Fluent => 115.0_f32,
                            MotionMode::Spring => 135.0_f32,
                            MotionMode::Crisp => 75.0_f32,
                            MotionMode::Off => 0.0_f32,
                        };
                        if strip_enter_ms > 0.0 {
                            let _ = run_vsync_slide(
                                hwnd,
                                seq,
                                offscreen_strip,
                                strip_rect,
                                strip_enter_ms,
                                motion_mode,
                                false,
                                None,
                                &bg_exec,
                            )
                            .await;
                        } else {
                            win32::move_client_screen_pos(hwnd, strip_rect.x, strip_rect.y);
                        }
                        if win32::current_edge_geometry_seq() == seq {
                            win32::move_client_screen_pos(hwnd, strip_rect.x, strip_rect.y);
                            bg_exec
                                .spawn(async { win32::trim_process_working_set() })
                                .detach();
                        }
                    }
                } else if commit_expanded {
                    win32::move_client_screen_pos(hwnd, dock_rect.x, dock_rect.y);
                    win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
                }
            }

            // 第三步：原生窗口彻底落位后再解除动画锁，并对刚收起态加装防抖冷却与“离开唤醒带再武装”门锁
            let _ = weak_view.update_in(cx, |this, window, cx| {
                if !this.finish_anim(seq) {
                    return;
                }
                if commit_strip {
                    this.edge_wake_dwell_since = None;
                    this.retract_cooldown_until =
                        Some(Instant::now() + Duration::from_millis(POST_RETRACT_WAKE_COOLDOWN_MS));
                    this.require_leave_wake_band = win32::is_cursor_near_dock_edge(
                        hwnd,
                        side,
                        this.last_expanded_rect,
                        crate::platform::EDGE_RETRACTED_THICKNESS_PX,
                    );
                } else if commit_expanded {
                    this.retract_cooldown_until = None;
                    this.require_leave_wake_band = false;
                }
                if needs_resync || this.store.read(cx).edge_sync_gen != this.last_sync_gen {
                    this.sync_native_window(window, cx);
                }
            });
        })
        .detach();
    }

    /// 两段式硬件 VSync 换边抽屉动效（点击设置页「左/右/上/下贴边」时触发）：
    /// 1. 阶段一（~90ms）：以原尺寸平滑滑出旧边缘（BlurBehind + SWP_NOSIZE 零缩放抖动）；
    /// 2. 屏外无感换尺：在新边缘外侧一次性完成横/竖换尺并等待 1 帧渲染就绪（零错位闪帧）；
    /// 3. 阶段二（~170ms）：新姿态胶囊沿新边缘丝滑滑入并恢复完整 Acrylic 磨砂！
    fn animate_side_switch_transition(
        &mut self,
        from_side: DockSide,
        to_side: DockSide,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hwnd) = win32::edge_hwnd() else {
            return;
        };
        let (dock_x, dock_y, material, opacity_pct, motion_mode, always_on_top) = {
            let s = self.store.read(cx);
            (
                s.config.appearance.dock_x,
                s.config.appearance.dock_y,
                s.config.appearance.material,
                s.config.appearance.backdrop_opacity_pct,
                s.config.appearance.motion_mode,
                s.config.appearance.always_on_top,
            )
        };
        let (to_w, to_h) = self.compute_geometry_for_side(to_side, cx);
        let Some(target_dock) =
            win32::compute_edge_dock_rect(hwnd, to_side, to_w, to_h, dock_x, dock_y, false)
        else {
            return;
        };
        let Some(work) = win32::get_work_area(hwnd) else {
            return;
        };
        let cur_rect = win32::get_client_screen_rect(hwnd).unwrap_or(target_dock);
        let exit_rect = compute_offscreen_tucked_rect(work, cur_rect, from_side, 0);
        let enter_rect = compute_offscreen_tucked_rect(work, target_dock, to_side, 0);

        self.last_expanded_rect = Some(target_dock);
        let seq = win32::next_edge_geometry_seq();
        self.active_anim_seq = Some(seq);
        // 阶段一退出滑移期间锁定旧方向排版，避免在旧窗口尺寸内提前翻转为新方向导致挤压闪帧
        self.visual_side_override = Some(from_side);
        window.refresh();
        let exit_ms = (win32::motion_window_duration_ms(motion_mode, true) * 3 / 5).max(75);
        let enter_ms = win32::motion_window_duration_ms(motion_mode, false).max(120);

        cx.spawn_in(window, async move |weak_view, cx| {
            let bg_exec = cx.background_executor().clone();
            if win32::current_edge_geometry_seq() != seq {
                let _ = weak_view.update_in(cx, |this, window, cx| {
                    if this.finish_anim(seq)
                        && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                    {
                        this.sync_native_window(window, cx);
                    }
                });
                return;
            }
            win32::set_tool_window_style(hwnd, true);
            win32::set_retracted_strip_style(hwnd, false);
            win32::set_always_on_top(hwnd, always_on_top);
            win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);

            // 阶段一：旧边丝滑收出
            if !run_vsync_slide(
                hwnd,
                seq,
                cur_rect,
                exit_rect,
                exit_ms as f32,
                motion_mode,
                true,
                None,
                &bg_exec,
            )
            .await
            {
                let _ = weak_view.update_in(cx, |this, window, cx| {
                    if this.finish_anim(seq)
                        && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                    {
                        this.sync_native_window(window, cx);
                    }
                });
                return;
            }

            // 解除方向锁定并通知 GPUI 重排，随后在借用期外屏外一次性完成新方向换尺并等待 1 个 VSync
            let _ = weak_view.update_in(cx, |this, window, cx| {
                if this.active_anim_seq == Some(seq) {
                    this.visual_side_override = None;
                    window.refresh();
                    cx.notify();
                }
            });
            if win32::current_edge_geometry_seq() != seq {
                let _ = weak_view.update_in(cx, |this, window, cx| {
                    if this.finish_anim(seq)
                        && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                    {
                        this.sync_native_window(window, cx);
                    }
                });
                return;
            }
            win32::set_client_screen_rect(hwnd, enter_rect);
            bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;

            // 阶段二：新边丝滑滑入（保留屏外起始坐标与 Spring 轻微回弹，绝不被工作区提前截断为瞬移）
            if !run_vsync_slide(
                hwnd,
                seq,
                enter_rect,
                target_dock,
                enter_ms as f32,
                motion_mode,
                false,
                None,
                &bg_exec,
            )
            .await
            {
                let _ = weak_view.update_in(cx, |this, window, cx| {
                    if this.finish_anim(seq)
                        && this.store.read(cx).edge_sync_gen != this.last_sync_gen
                    {
                        this.sync_native_window(window, cx);
                    }
                });
                return;
            }

            if win32::current_edge_geometry_seq() == seq {
                win32::move_client_screen_pos(hwnd, target_dock.x, target_dock.y);
                win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
            }

            let _ = weak_view.update_in(cx, |this, window, cx| {
                if !this.finish_anim(seq) {
                    return;
                }
                if this.store.read(cx).edge_sync_gen != this.last_sync_gen {
                    this.sync_native_window(window, cx);
                } else {
                    this.sync_hover_from_win32_cursor(cx);
                }
            });
        })
        .detach();
    }

    fn sync_watchers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen_task.is_none() {
            self.fullscreen_task = Some(cx.spawn_in(window, async move |weak_view, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(FULLSCREEN_CHECK_INTERVAL_MS))
                        .await;
                    let mut win_action: Option<(isize, bool)> = None;
                    let alive = weak_view
                        .update_in(cx, |this, window, cx| {
                            let should_show = this.store.read(cx).edge_should_be_visible();
                            if !should_show {
                                return;
                            }
                            let Some(hwnd) = win32::edge_hwnd() else {
                                return;
                            };
                            let other_fs = win32::is_other_app_fullscreen_on_monitor(hwnd);
                            let currently_hidden = this.store.read(cx).fullscreen_hidden;
                            if other_fs && !currently_hidden {
                                this.store
                                    .update(cx, |s, cx| s.set_fullscreen_hidden(true, cx));
                                win_action = Some((hwnd, false));
                                this.sync_watchers(window, cx);
                            } else if !other_fs && currently_hidden {
                                this.store
                                    .update(cx, |s, cx| s.set_fullscreen_hidden(false, cx));
                                win_action = Some((hwnd, true));
                                this.sync_watchers(window, cx);
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                    // 严禁在 GPUI update_in 借用期内同步调 ShowWindow（防 WndProc 重入 RefCell Borrow Panic）
                    if let Some((hwnd, show)) = win_action {
                        if show {
                            win32::show_window_no_activate(hwnd);
                        } else {
                            win32::hide_window(hwnd);
                        }
                    }
                }
            }));
        }

        // 缩进态或全屏避让态彻底停用光标悬停轮询（0 唤醒）；展开态按光标距离在 45ms / 200ms 间自适应节流
        let need_hover_sync = {
            let s = self.store.read(cx);
            s.edge_should_be_visible() && !s.is_edge_retracted && !s.fullscreen_hidden
        };
        if !need_hover_sync {
            self.hover_sync_task = None;
        } else if self.hover_sync_task.is_none() {
            self.hover_sync_task = Some(cx.spawn(async move |weak_view, cx| {
                let mut next_poll_ms = HOVER_SYNC_FAST_POLL_MS;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(next_poll_ms))
                        .await;
                    let mut fast_mode = false;
                    let alive = weak_view
                        .update(cx, |this, cx| {
                            fast_mode = this.sync_hover_from_win32_cursor(cx);
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                    next_poll_ms = if fast_mode {
                        HOVER_SYNC_FAST_POLL_MS
                    } else {
                        HOVER_SYNC_IDLE_POLL_MS
                    };
                }
            }));
        }

        let need_autohide = self.store.read(cx).config.appearance.edge_auto_hide;
        if !need_autohide {
            self.autohide_task = None;
            self.edge_wake_dwell_since = None;
            return;
        }
        if self.autohide_task.is_none() {
            self.autohide_task = Some(cx.spawn_in(window, async move |weak_view, cx| {
                let mut outside_ms = 0u64;
                let mut poll_ms = AUTOHIDE_POLL_MS;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(poll_ms))
                        .await;
                    let mut next_poll_ms = AUTOHIDE_POLL_MS;
                    let alive = weak_view
                        .update_in(cx, |this, window, cx| {
                            let (
                                enabled,
                                retracted,
                                fs_hidden,
                                panel_locked,
                                side,
                                dock_x,
                                dock_y,
                                delay_ms,
                            ) = {
                                let s = this.store.read(cx);
                                (
                                    s.edge_should_be_visible()
                                        && s.config.appearance.edge_auto_hide,
                                    s.is_edge_retracted,
                                    s.fullscreen_hidden,
                                    s.panel_mode == PanelMode::Main && s.panel_opened_from_edge,
                                    s.config.appearance.dock_side,
                                    s.config.appearance.dock_x,
                                    s.config.appearance.dock_y,
                                    s.config.appearance.edge_autohide_delay_ms,
                                )
                            };
                            if !enabled || fs_hidden || this.is_animating() {
                                outside_ms = 0;
                                this.edge_wake_dwell_since = None;
                                if fs_hidden {
                                    next_poll_ms = AUTOHIDE_FULLSCREEN_POLL_MS;
                                }
                                return;
                            }
                            let Some(hwnd) = win32::edge_hwnd() else {
                                return;
                            };
                            if retracted {
                                outside_ms = 0;
                                // 45ms 精准贴边驻留防误触门控（严格对齐可见 5px 胶囊短条，左键按下拖拽滚动条/窗口时绝不误弹）
                                let expanded_rect = this.last_expanded_rect.or_else(|| {
                                    let (edge_w, edge_h) = this.compute_current_geometry(cx);
                                    win32::compute_edge_dock_rect(
                                        hwnd, side, edge_w, edge_h, dock_x, dock_y, false,
                                    )
                                });
                                let cursor_in_wake_band = win32::is_cursor_near_dock_edge(
                                    hwnd,
                                    side,
                                    expanded_rect,
                                    crate::platform::EDGE_RETRACTED_THICKNESS_PX,
                                );
                                if cursor_in_wake_band {
                                    let lmb_down = win32::is_left_mouse_button_down();
                                    let cooling_down = this
                                        .retract_cooldown_until
                                        .is_some_and(|until| Instant::now() < until);
                                    // 冷却期结束后允许原地静驻再次呼出，杜绝光标停在短条上被永久死锁
                                    if !cooling_down {
                                        this.require_leave_wake_band = false;
                                    }
                                    if lmb_down || this.require_leave_wake_band || cooling_down {
                                        this.edge_wake_dwell_since = None;
                                        next_poll_ms = AUTOHIDE_APPROACH_RETRACTED_POLL_MS;
                                    } else {
                                        next_poll_ms = AUTOHIDE_WAKE_DWELL_POLL_MS;
                                        let since = *this
                                            .edge_wake_dwell_since
                                            .get_or_insert_with(Instant::now);
                                        if since.elapsed()
                                            >= Duration::from_millis(EDGE_WAKE_DWELL_MS)
                                        {
                                            this.edge_wake_dwell_since = None;
                                            this.wake_retracted(window, cx);
                                        }
                                    }
                                } else {
                                    // 光标明确离开唤醒带后立即解除门锁并清空冷却，反悔回移时 110ms 秒出不罚站
                                    this.require_leave_wake_band = false;
                                    this.retract_cooldown_until = None;
                                    // 三级距边自适应降频：远离贴边 120ms 极低唤醒，进入 120px 接近带提速至 24ms 保证一碰即出
                                    next_poll_ms = if win32::is_cursor_approaching_dock_edge(
                                        hwnd, side, 120.0,
                                    ) {
                                        AUTOHIDE_APPROACH_RETRACTED_POLL_MS
                                    } else {
                                        AUTOHIDE_FAR_RETRACTED_POLL_MS
                                    };
                                    this.edge_wake_dwell_since = None;
                                }
                            } else {
                                this.edge_wake_dwell_since = None;
                                this.require_leave_wake_band = false;
                                let tip_pinned = this.store.read(cx).edge_tooltip.pinned;
                                let tip_visible = this.store.read(cx).edge_tooltip.visible;
                                let cursor_on_popover = tip_visible
                                    && win32::get_client_screen_rect(hwnd)
                                        .zip(win32::get_cursor_screen_pos())
                                        .is_some_and(|(er, (px, py))| {
                                            this.is_cursor_in_popover_or_bridge(er, px, py, cx)
                                        });
                                let cursor_inside =
                                    win32::is_cursor_in_expanded_dock_zone(hwnd, side)
                                        || cursor_on_popover;
                                if !cursor_inside && tip_visible && !tip_pinned {
                                    this.schedule_hover_hide(cx);
                                }
                                if panel_locked
                                    || tip_pinned
                                    || cursor_inside
                                    || this.drag.is_some()
                                    || is_context_menu_open()
                                {
                                    outside_ms = 0;
                                } else {
                                    outside_ms = outside_ms.saturating_add(poll_ms);
                                    if outside_ms >= delay_ms {
                                        outside_ms = 0;
                                        this.retract_to_strip(window, cx);
                                    }
                                }
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                    poll_ms = next_poll_ms;
                }
            }));
        }
    }
}

impl Render for EdgeDockWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        render_edge_dock(self, window, cx)
    }
}

/// 启动时创建独立常驻的贴边微签栏窗口（在非贴边模式时创建为隐藏态，随设置实时切换秒显）
pub fn spawn_edge_dock_window(store: Entity<AppStore>, cx: &mut App) {
    let material = store.read(cx).config.appearance.material;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(68.0), px(360.0)),
            cx,
        ))),
        window_min_size: Some(size(px(4.0), px(4.0))),
        window_background: theme::to_tool_window_bg_appearance(material),
        window_decorations: Some(WindowDecorations::Client),
        focus: false,
        // 先隐藏建窗，待 sync_native_window 应用 WS_EX_TOOLWINDOW + 贴边几何后再无焦点显现，消除开机自启居中闪屏
        show: false,
        is_resizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some("ringpulse-edge".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32_handle) = handle.as_raw()
        {
            let hwnd = win32_handle.hwnd.get();
            win32::store_edge_hwnd(hwnd);
            win32::strip_native_caption_buttons(hwnd);
            win32::install_edge_window_subclass(hwnd);
            win32::set_tool_window_style(hwnd, true);
        }
        cx.new(|cx| EdgeDockWindow::new(store, window, cx))
    })
    .detach();
}

/// 统一硬件 VSync 窗口滑移循环：按 `seq` 守卫取消，返回 `true` 表示完整跑完，`false` 表示被更新的几何请求抢占
#[allow(clippy::too_many_arguments)]
async fn run_vsync_slide(
    hwnd: isize,
    seq: u64,
    from: PhysicalRect,
    to: PhysicalRect,
    duration_ms: f32,
    motion_mode: MotionMode,
    is_retracting: bool,
    clamp_work: Option<PhysicalRect>,
    bg_exec: &gpui::BackgroundExecutor,
) -> bool {
    let started = Instant::now();
    let mut last_pos = (from.x, from.y);
    loop {
        if win32::current_edge_geometry_seq() != seq {
            return false;
        }
        let progress = (started.elapsed().as_secs_f32() * 1000.0 / duration_ms).min(1.0);
        let frame =
            win32::interpolate_rect_by_motion(from, to, progress, motion_mode, is_retracting);
        let (fx, fy) = if let Some(work) = clamp_work {
            (
                frame.x.clamp(work.x, (work.right() - to.width).max(work.x)),
                frame
                    .y
                    .clamp(work.y, (work.bottom() - to.height).max(work.y)),
            )
        } else {
            (frame.x, frame.y)
        };
        if (fx, fy) != last_pos {
            win32::move_client_screen_pos(hwnd, fx, fy);
            last_pos = (fx, fy);
        }
        if progress >= 1.0 {
            return true;
        }
        bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;
    }
}
