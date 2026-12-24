//! 贴边微签悬停弹出的紧凑单卡悬浮窗：
//! - 直接 1:1 复用主面板 `render_quota_card(..., CardLayoutMode::EdgePopover)`，一卡即一窗零双重套框；
//! - Win32 样式 `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT` + `DWMWCP_ROUND` 原生圆角高通透磨砂，
//!   支持上/下/左/右四边向屏幕内侧 `8px` 弹出且四向严格钳制于显示器工作区内。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::data::model::{AccountQuota, DockSide, MotionMode, PanelMaterial};
use crate::platform::win32;
use crate::ui::format::format_edge_alias;
use crate::ui::store::AppStore;
use crate::ui::theme;
use crate::ui::widgets::quota_card::{
    CardLayoutMode, CardQuickActions, CardRenderParams,
    estimate_popover_error_banner_extra_height_px, render_quota_card_with_actions,
};

static TOOLTIP_GLIDE_SEQ: AtomicU64 = AtomicU64::new(0);

fn tooltip_glide_duration_ms(motion_mode: MotionMode) -> f32 {
    match motion_mode {
        MotionMode::Fluent => 135.0,
        MotionMode::Spring => 175.0,
        MotionMode::Crisp => 80.0,
        MotionMode::Off => 0.0,
    }
}

fn tooltip_exit_duration_ms(motion_mode: MotionMode) -> f32 {
    match motion_mode {
        MotionMode::Fluent => 110.0,
        MotionMode::Spring => 125.0,
        MotionMode::Crisp => 70.0,
        MotionMode::Off => 0.0,
    }
}

pub struct EdgeTooltipPopup {
    store: Entity<AppStore>,
    last_material_gen: u64,
    last_visible: bool,
    last_account_id: Option<String>,
    last_side: DockSide,
    last_slot_x: i32,
    last_slot_y: i32,
    last_height_px: f32,
}

impl EdgeTooltipPopup {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (material_gen, side) = {
            let s = store.read(cx);
            (s.material_gen, s.config.appearance.dock_side)
        };
        cx.observe_in(&store, window, |this, _store, window, cx| {
            let was_visible = this.last_visible;
            this.sync_native_popup(window, cx);
            // 悬浮小卡未显示时彻底零重绘，仅在可见态或刚隐藏瞬间刷新
            if this.last_visible || was_visible {
                cx.notify();
            }
        })
        .detach();

        Self {
            store,
            last_material_gen: material_gen,
            last_visible: false,
            last_account_id: None,
            last_side: side,
            last_slot_x: 0,
            last_slot_y: 0,
            last_height_px: 0.0,
        }
    }

    fn sync_native_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tip_hwnd) = win32::tooltip_hwnd() else {
            return;
        };
        let store_snap = self.store.read(cx);
        let material = store_snap.config.appearance.material;
        let opacity_pct = store_snap.config.appearance.backdrop_opacity_pct;
        let material_gen = store_snap.material_gen;
        let side = store_snap.config.appearance.dock_side;
        let should_show = store_snap.edge_tooltip.visible
            && store_snap.edge_should_be_visible()
            && !store_snap.is_edge_retracted
            && !store_snap.fullscreen_hidden
            && !matches!(
                store_snap.panel_mode,
                crate::ui::store::PanelMode::Main | crate::ui::store::PanelMode::Settings
            );
        let account_id = store_snap.edge_tooltip.account_id.clone();
        let slot_x = store_snap.edge_tooltip.slot_center_x;
        let slot_y = store_snap.edge_tooltip.slot_center_y;
        let quota_opt = account_id
            .as_deref()
            .and_then(|id| store_snap.quotas.iter().find(|q| q.account_id == id))
            .cloned();

        let mat_changed = material_gen != self.last_material_gen;
        if mat_changed {
            self.last_material_gen = material_gen;
            window.set_background_appearance(theme::to_tool_window_bg_appearance(material));
        }

        let motion_mode = store_snap.config.appearance.motion_mode;
        let animate = motion_mode != MotionMode::Off;
        let was_already_visible = self.last_visible;
        if !should_show || quota_opt.is_none() {
            if self.last_visible {
                let exit_side = self.last_side;
                self.last_visible = false;
                self.last_account_id = None;
                let hide_seq = TOOLTIP_GLIDE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
                let bg_exec = cx.background_executor().clone();
                let exit_ms = tooltip_exit_duration_ms(motion_mode);
                cx.foreground_executor()
                    .spawn(async move {
                        if animate
                            && exit_ms > 0.0
                            && let Some(cur) = win32::get_client_screen_rect(tip_hwnd)
                        {
                            let end_rect =
                                nudge_rect_towards_edge(cur, exit_side, win32::dpi_scale(tip_hwnd));
                            if !glide_tooltip_window(
                                tip_hwnd,
                                cur,
                                end_rect,
                                exit_ms,
                                motion_mode,
                                true,
                                hide_seq,
                                &bg_exec,
                            )
                            .await
                            {
                                return;
                            }
                        }
                        if TOOLTIP_GLIDE_SEQ.load(Ordering::SeqCst) == hide_seq {
                            win32::hide_window(tip_hwnd);
                        }
                    })
                    .detach();
            }
            return;
        }

        let quota = quota_opt.expect("checked above");
        let height_px = estimate_popover_card_height_px(&quota);
        let need_reposition = !self.last_visible
            || mat_changed
            || self.last_side != side
            || self.last_account_id != account_id
            || (self.last_slot_x - slot_x).abs() > 2
            || (self.last_slot_y - slot_y).abs() > 2
            || (self.last_height_px - height_px).abs() > 1.0;
        if !need_reposition {
            return;
        }

        self.last_visible = true;
        self.last_account_id = account_id;
        self.last_side = side;
        self.last_slot_x = slot_x;
        self.last_slot_y = slot_y;
        self.last_height_px = height_px;
        let seq = TOOLTIP_GLIDE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let bg_exec = cx.background_executor().clone();
        let need_backdrop_update = !was_already_visible || mat_changed;

        cx.foreground_executor()
            .spawn(async move {
                if TOOLTIP_GLIDE_SEQ.load(Ordering::SeqCst) != seq {
                    return;
                }
                let Some(edge_hwnd) = win32::edge_hwnd() else {
                    return;
                };
                if need_backdrop_update {
                    win32::set_popover_no_activate_style(tip_hwnd);
                    win32::set_always_on_top(tip_hwnd, true);
                    // 首次仅 8px 轻柔滑出保持最终材质，避免结束后切回 Acrylic 产生亮度跳变
                    win32::apply_dwm_backdrop(tip_hwnd, material, opacity_pct, false, false);
                }
                if let Some(target) = win32::compute_edge_tooltip_rect(
                    edge_hwnd,
                    side,
                    slot_x,
                    slot_y,
                    theme::EDGE_TOOLTIP_WIDTH_PX,
                    height_px,
                ) {
                    if TOOLTIP_GLIDE_SEQ.load(Ordering::SeqCst) != seq {
                        return;
                    }
                    if animate
                        && was_already_visible
                        && let Some(cur) = win32::get_client_screen_rect(tip_hwnd)
                        && (cur.x != target.x || cur.y != target.y || cur.height != target.height)
                    {
                        let same_dims = cur.width == target.width && cur.height == target.height;
                        if !same_dims {
                            win32::set_client_screen_rect(
                                tip_hwnd,
                                win32::PhysicalRect {
                                    x: cur.x,
                                    y: cur.y,
                                    width: target.width,
                                    height: target.height,
                                },
                            );
                        }
                        win32::apply_dwm_backdrop(tip_hwnd, material, opacity_pct, false, true);
                        win32::show_window_no_activate(tip_hwnd);
                        if glide_tooltip_window(
                            tip_hwnd,
                            cur,
                            target,
                            tooltip_glide_duration_ms(motion_mode),
                            motion_mode,
                            false,
                            seq,
                            &bg_exec,
                        )
                        .await
                        {
                            win32::apply_dwm_backdrop(
                                tip_hwnd,
                                material,
                                opacity_pct,
                                false,
                                false,
                            );
                        }
                    } else if animate && !was_already_visible {
                        let start =
                            nudge_rect_towards_edge(target, side, win32::dpi_scale(edge_hwnd));
                        win32::set_client_screen_rect(tip_hwnd, start);
                        // 等待 1 个 VSync 让 GPUI 在隐身态绘完新卡片尺寸与内容，再无闪帧滑出
                        bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;
                        if TOOLTIP_GLIDE_SEQ.load(Ordering::SeqCst) != seq {
                            return;
                        }
                        win32::show_window_no_activate(tip_hwnd);
                        let _ = glide_tooltip_window(
                            tip_hwnd,
                            start,
                            target,
                            tooltip_glide_duration_ms(motion_mode),
                            motion_mode,
                            false,
                            seq,
                            &bg_exec,
                        )
                        .await;
                    } else {
                        win32::apply_dwm_backdrop(tip_hwnd, material, opacity_pct, false, false);
                        win32::set_client_screen_rect(tip_hwnd, target);
                        win32::show_window_no_activate(tip_hwnd);
                    }
                } else {
                    win32::show_window_no_activate(tip_hwnd);
                }
            })
            .detach();
    }
}

/// 按「通栏两行账号区 + 分割线 + 按池左圆环对齐右进度条」精确计算悬停单卡高度，零冗余与裁切
pub fn estimate_popover_card_height_px(quota: &AccountQuota) -> f32 {
    // 外框 2px + 上下内边距 22px + 顶部两行账号区 36px + 分割线与上下间距 15px
    const HEADER_CHROME_PX: f32 = 75.0;
    if quota.pools.is_empty() {
        let extra_lines = quota
            .error
            .as_deref()
            .map(|msg| (msg.chars().count() / 20).min(3) as f32)
            .unwrap_or(0.0);
        return HEADER_CHROME_PX + 44.0 + extra_lines * 15.0;
    }
    let multi_pool = quota.pools.len() >= 2;
    let pools_h: f32 = quota
        .pools
        .iter()
        .map(|pool| {
            let bars =
                usize::from(pool.short_window.is_some()) + usize::from(pool.long_window.is_some());
            let bars_h = if bars == 0 {
                44.0
            } else {
                (bars as f32) * 21.0 + (bars.saturating_sub(1) as f32) * 4.5
            };
            let ring_h = if multi_pool { 52.0 } else { 44.0 };
            bars_h.max(ring_h)
        })
        .sum();
    let pool_gaps_h = (quota.pools.len().saturating_sub(1) as f32) * 8.0;
    let error_banner_extra = estimate_popover_error_banner_extra_height_px(quota);
    // 预留 6px 紧急倒计时胶囊余量（防双行紧急胶囊微微撑高导致底部微裁切）
    const URGENT_PILL_MARGIN_PX: f32 = 6.0;
    (HEADER_CHROME_PX + pools_h + pool_gaps_h + error_banner_extra + 4.0 + URGENT_PILL_MARGIN_PX)
        .max(106.0)
}

impl Render for EdgeTooltipPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            material,
            opacity_pct,
            motion_mode,
            view_mode,
            center_pct_mode,
            now_secs,
            is_pinned,
            is_refreshing,
            in_refresh_cooldown,
            needs_retry_hint,
            same_provider_count,
            quota_opt,
        ) = {
            let store = self.store.read(cx);
            let quota = store
                .edge_tooltip
                .account_id
                .as_deref()
                .and_then(|id| store.quotas.iter().find(|q| q.account_id == id))
                .cloned();
            let (is_refreshing, in_cooldown, needs_retry_hint, same_provider_count) = quota
                .as_ref()
                .map(|q| {
                    let same_cnt = store
                        .quotas
                        .iter()
                        .filter(|item| item.provider == q.provider)
                        .count();
                    (
                        store.refreshing_account_ids.contains(&q.account_id),
                        store.is_account_in_refresh_cooldown(&q.account_id),
                        store.transient_retry_account_ids.contains(&q.account_id),
                        same_cnt,
                    )
                })
                .unwrap_or((false, false, false, 1));
            (
                store.config.appearance.material,
                store.config.appearance.backdrop_opacity_pct,
                store.config.appearance.motion_mode,
                store.config.appearance.view_mode,
                store.config.appearance.center_pct_mode,
                store.clock_now_secs,
                store.edge_tooltip.pinned,
                is_refreshing,
                in_cooldown,
                needs_retry_hint,
                same_provider_count,
                quota,
            )
        };

        let Some(quota) = quota_opt else {
            return div()
                .id("edge-tooltip-empty")
                .size_full()
                .bg(theme::transparent_surface())
                .into_any_element();
        };

        let weak_store_refresh = self.store.downgrade();
        let weak_store_ctx = self.store.downgrade();
        let weak_store_edit = self.store.downgrade();
        let weak_store_unpin = self.store.downgrade();
        let acc_id_refresh = quota.account_id.clone();
        let acc_id_ctx = quota.account_id.clone();
        let acc_id_edit = quota.account_id.clone();
        let alias_ctx = format_edge_alias(&quota, same_provider_count);

        let card = render_quota_card_with_actions(
            0,
            &quota,
            CardRenderParams {
                view_mode,
                center_pct_mode,
                material,
                backdrop_opacity_pct: opacity_pct,
                motion_mode,
                layout_mode: CardLayoutMode::EdgePopover,
                highlighted: is_pinned,
                is_refreshing,
                in_refresh_cooldown,
                needs_retry_hint,
                now_secs,
                opacity: 1.0,
                offset_y_px: 0.0,
                on_refresh: Some(Box::new(move |_window, cx| {
                    let _ = weak_store_refresh.update(cx, |s, cx| {
                        s.trigger_single_account_refresh(acc_id_refresh.clone(), cx)
                    });
                })),
            },
            {
                let mut actions =
                    CardQuickActions::new().with_right_click(move |_event, _window, cx| {
                        let _ = weak_store_ctx.update(cx, |s, cx| {
                            s.open_context_menu_at_cursor(
                                Some((acc_id_ctx.clone(), alias_ctx.clone())),
                                cx,
                            );
                        });
                    });
                if is_pinned {
                    actions = actions
                        .always_visible()
                        .with_edit_account(move |_window, cx| {
                            let _ = weak_store_edit.update(cx, |s, cx| {
                                s.hide_edge_tooltip(cx);
                                s.open_account_in_settings(acc_id_edit.clone(), cx);
                            });
                        })
                        .with_close(move |_window, cx| {
                            let _ = weak_store_unpin.update(cx, |s, cx| {
                                s.hide_edge_tooltip(cx);
                            });
                        });
                }
                actions
            },
            window,
            cx,
        );

        div()
            .id("edge-tooltip-shell")
            .relative()
            .size_full()
            .child(card)
            .into_any_element()
    }
}

/// 预创建隐藏的独立鼠标穿透紧凑单卡悬浮窗（零延迟切换展示与隐藏）
pub fn spawn_edge_tooltip_window(
    store: Entity<AppStore>,
    material: PanelMaterial,
    opacity_pct: u8,
    cx: &mut App,
) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(theme::EDGE_TOOLTIP_WIDTH_PX), px(116.0)),
            cx,
        ))),
        window_min_size: Some(size(px(4.0), px(4.0))),
        window_background: theme::to_tool_window_bg_appearance(material),
        window_decorations: Some(WindowDecorations::Client),
        focus: false,
        show: false,
        is_resizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some("ringpulse-tooltip".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        if let Ok(win_handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32_handle) = win_handle.as_raw()
        {
            let hwnd = win32_handle.hwnd.get();
            win32::store_tooltip_hwnd(hwnd);
            win32::install_edge_window_subclass(hwnd);
            cx.foreground_executor()
                .spawn(async move {
                    let scale = win32::dpi_scale(hwnd);
                    win32::set_popover_no_activate_style(hwnd);
                    win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false, false);
                    win32::set_client_screen_rect(
                        hwnd,
                        win32::PhysicalRect {
                            x: -2000,
                            y: -2000,
                            width: (theme::EDGE_TOOLTIP_WIDTH_PX * scale).round() as i32,
                            height: (96.0 * scale).round() as i32,
                        },
                    );
                    win32::hide_window(hwnd);
                })
                .detach();
        }
        cx.new(|cx| EdgeTooltipPopup::new(store, window, cx))
    })
    .detach();
}

fn nudge_rect_towards_edge(
    rect: win32::PhysicalRect,
    side: DockSide,
    scale: f32,
) -> win32::PhysicalRect {
    let nudge = (8.0 * scale).round() as i32;
    let (dx, dy) = match side {
        DockSide::Right => (nudge, 0),
        DockSide::Left => (-nudge, 0),
        DockSide::Bottom => (0, nudge),
        DockSide::Top => (0, -nudge),
    };
    win32::PhysicalRect {
        x: rect.x + dx,
        y: rect.y + dy,
        width: rect.width,
        height: rect.height,
    }
}

#[allow(clippy::too_many_arguments)]
async fn glide_tooltip_window(
    hwnd: isize,
    from: win32::PhysicalRect,
    to: win32::PhysicalRect,
    duration_ms: f32,
    motion_mode: MotionMode,
    is_retracting: bool,
    seq: u64,
    bg_exec: &gpui::BackgroundExecutor,
) -> bool {
    let started = Instant::now();
    let mut last_pos = (from.x, from.y);
    loop {
        if TOOLTIP_GLIDE_SEQ.load(Ordering::SeqCst) != seq {
            return false;
        }
        let progress = (started.elapsed().as_secs_f32() * 1000.0 / duration_ms).min(1.0);
        let frame =
            win32::interpolate_rect_by_motion(from, to, progress, motion_mode, is_retracting);
        if (frame.x, frame.y) != last_pos {
            win32::move_client_screen_pos(hwnd, frame.x, frame.y);
            last_pos = (frame.x, frame.y);
        }
        if progress >= 1.0 {
            return true;
        }
        bg_exec.spawn(async { win32::wait_dwm_vsync() }).await;
    }
}
