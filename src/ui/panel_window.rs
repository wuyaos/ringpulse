//! 独立主面板 / 设置页 / 托盘浮层窗口 `PanelWindow`：
//! - 与常驻 `EdgeDockWindow` 彻底双窗解耦：打开或关闭本窗绝不影响屏幕边微签栏；
//! - 严格遵循 材质调用顺序：先 `window.set_background_appearance(to_window_bg_appearance)`，再同步 DWM 属性。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::data::model::{AccountConfig, DockSide, EdgeDockSize, ViewMode, WindowMode};
use crate::platform::win32::{
    self, PanelSurfaceRequest, PanelTransitionParams, PlatformEvent, WindowShowAction,
};
use crate::ui::store::{AppStore, PanelMode};
use crate::ui::theme;
use crate::ui::views::context_menu::is_context_menu_open;
use crate::ui::views::floating_panel::{
    collect_provider_counts, filter_and_sort_quotas, render_floating_panel,
};
use crate::ui::views::settings_accounts::sort_accounts_enabled_first;
use crate::ui::views::settings_view::{SettingsSection, SettingsView};

static DEFERRED_BLUR_WATCH_SEQ: AtomicU64 = AtomicU64::new(0);

fn is_cursor_over_edge_window() -> bool {
    let Some(edge_hwnd) = win32::edge_hwnd() else {
        return false;
    };
    if !win32::is_window_visible(edge_hwnd) {
        return false;
    }
    let (Some(rect), Some((cx, cy))) = (
        win32::get_client_screen_rect(edge_hwnd),
        win32::get_cursor_screen_pos(),
    ) else {
        return false;
    };
    cx >= rect.x
        && cx <= rect.right()
        && cy >= rect.y
        && cy <= rect.bottom()
        && win32::is_window_at_point_unobstructed(edge_hwnd, cx, cy)
}

pub struct PanelWindow {
    pub store: Entity<AppStore>,
    focus_handle: FocusHandle,
    cards_scroll: ScrollHandle,
    pending_scroll_idx: Option<usize>,
    settings_view: Option<Entity<SettingsView>>,
    last_sync_gen: u64,
    last_focus_gen: u64,
    last_material_gen: u64,
    last_display_change_gen: u64,
    last_mode: PanelMode,
    last_side: DockSide,
    last_dock_size: EdgeDockSize,
    last_from_edge: bool,
}

impl PanelWindow {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let weak_store = store.downgrade();
        window.on_window_should_close(cx, move |_window, cx| {
            if crate::is_app_quitting() {
                return true;
            }
            let _ = weak_store.update(cx, |s, cx| s.hide_panel(cx));
            false
        });

        cx.observe_in(&store, window, |this, _store, window, cx| {
            let prev_mode = this.last_mode;
            this.sync_native_window(window, cx);
            // 隐藏态完全跳过无用渲染，仅在可见态或刚切换到隐藏态瞬间刷新一次
            if this.last_mode != PanelMode::Hidden || prev_mode != PanelMode::Hidden {
                cx.notify();
            }
        })
        .detach();

        let (initial_side, initial_dock_size) = {
            let s = store.read(cx);
            (s.config.appearance.dock_side, s.config.appearance.dock_size)
        };
        let mut view = Self {
            store,
            focus_handle,
            cards_scroll: ScrollHandle::new(),
            pending_scroll_idx: None,
            settings_view: None,
            last_sync_gen: 0,
            last_focus_gen: 0,
            last_material_gen: 0,
            last_display_change_gen: 0,
            last_mode: PanelMode::Hidden,
            last_side: initial_side,
            last_dock_size: initial_dock_size,
            last_from_edge: false,
        };
        view.sync_native_window(window, cx);
        view
    }

    fn sync_native_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hwnd) = win32::panel_hwnd() else {
            return;
        };
        let (
            mode,
            sync_gen,
            focus_gen,
            material_gen,
            display_change_gen,
            material,
            opacity_pct,
            side,
            dock_size,
            always_on_top,
            from_edge,
            edge_visible,
            blur_collapse,
        ) = {
            let s = self.store.read(cx);
            (
                s.panel_mode,
                s.panel_sync_gen,
                s.panel_focus_gen,
                s.material_gen,
                s.display_change_gen,
                s.config.appearance.material,
                s.config.appearance.backdrop_opacity_pct,
                s.config.appearance.dock_side,
                s.config.appearance.dock_size,
                s.config.appearance.always_on_top,
                s.panel_opened_from_edge,
                s.edge_should_be_visible(),
                s.config.appearance.panel_auto_collapse_on_blur,
            )
        };

        let mat_changed = material_gen != self.last_material_gen;
        if mat_changed {
            self.last_material_gen = material_gen;
        }

        if mode == PanelMode::Settings {
            if self.settings_view.is_none() {
                let store_clone = self.store.clone();
                let panel_focus = self.focus_handle.clone();
                self.settings_view =
                    Some(cx.new(|cx| SettingsView::new(store_clone, panel_focus, window, cx)));
            }
            let (requested_section, requested_edit_account_id) = self.store.update(cx, |s, _| {
                (
                    s.requested_settings_section.take(),
                    s.take_requested_edit_account_id(),
                )
            });
            if let (Some(section), Some(sv)) = (requested_section, self.settings_view.as_ref()) {
                sv.update(cx, |view, cx| {
                    view.select_section(section, Some(window), cx)
                });
            }
            if let (Some(account_id), Some(sv)) =
                (requested_edit_account_id, self.settings_view.as_ref())
            {
                sv.update(cx, |view, cx| {
                    view.focus_and_expand_account_by_id(&account_id, window, cx);
                });
            }
        } else if let Some(sv) = self.settings_view.take() {
            sv.update(cx, |view, cx| view.flush_pending_text_inputs(cx));
        }

        if mode == PanelMode::Main {
            let focused_id = self
                .store
                .update(cx, |s, _| s.focused_edge_account_id.take());
            if let Some(id) = focused_id {
                let s = self.store.read(cx);
                self.pending_scroll_idx =
                    filter_and_sort_quotas(&s.quotas, s.active_provider_filter, s.panel_sort_mode)
                        .into_iter()
                        .position(|q| q.account_id == id);
            }
        } else {
            self.pending_scroll_idx = None;
        }

        let mode_changed = mode != self.last_mode;
        let focus_changed = focus_gen != self.last_focus_gen;
        let display_changed = display_change_gen != self.last_display_change_gen;
        if !mode_changed
            && !mat_changed
            && !focus_changed
            && !display_changed
            && sync_gen == self.last_sync_gen
        {
            return;
        }
        let from_edge_changed = from_edge != self.last_from_edge;
        let anchor_changed =
            from_edge_changed || side != self.last_side || dock_size != self.last_dock_size;
        self.last_mode = mode;
        self.last_sync_gen = sync_gen;
        self.last_focus_gen = focus_gen;
        self.last_display_change_gen = display_change_gen;
        self.last_side = side;
        self.last_dock_size = dock_size;
        self.last_from_edge = from_edge;

        if mode == PanelMode::Hidden {
            let seq = win32::next_panel_geometry_seq();
            win32::set_panel_blur_watch(false);
            let bg_exec = cx.background_executor().clone();
            cx.foreground_executor()
                .spawn(async move {
                    if win32::current_panel_geometry_seq() != seq {
                        return;
                    }
                    win32::hide_window(hwnd);
                    bg_exec
                        .spawn(async { win32::trim_process_working_set() })
                        .detach();
                })
                .detach();
            return;
        }

        // 调用顺序铁律：先调用 GPUI 原生枚举，再异步同步 DWM
        if mat_changed || mode_changed {
            window.set_background_appearance(theme::to_window_bg_appearance(material));
        }

        // 避免在设置页拖动滑块/切换材质或主面板切视角时把用户拖走的窗口拉回屏幕中心：仅在形态、锚点或显示拓扑变化时重定位
        let request = match mode {
            PanelMode::Main if from_edge && edge_visible => {
                if mode_changed || anchor_changed || display_changed {
                    PanelSurfaceRequest::BesideEdge {
                        side,
                        width_px: theme::FLOATING_PANEL_WIDTH_PX,
                        height_px: theme::FLOATING_PANEL_HEIGHT_PX,
                    }
                } else {
                    PanelSurfaceRequest::KeepRect
                }
            }
            PanelMode::Main => {
                if mode_changed || from_edge_changed || display_changed {
                    PanelSurfaceRequest::Centered {
                        width_px: theme::FLOATING_PANEL_WIDTH_PX,
                        height_px: theme::FLOATING_PANEL_HEIGHT_PX,
                    }
                } else {
                    PanelSurfaceRequest::KeepRect
                }
            }
            PanelMode::Settings => {
                if mode_changed || display_changed {
                    PanelSurfaceRequest::Settings
                } else {
                    PanelSurfaceRequest::KeepRect
                }
            }
            PanelMode::Hidden => unreachable!(),
        };

        let watch_main_blur = mode == PanelMode::Main && blur_collapse;
        let show_action = if mode_changed || focus_changed {
            window.focus(&self.focus_handle, cx);
            WindowShowAction::ShowAndFocus
        } else {
            WindowShowAction::Keep
        };

        let params = PanelTransitionParams {
            seq: win32::next_panel_geometry_seq(),
            hwnd,
            use_tool_window: false,
            watch_main_blur,
            always_on_top,
            material,
            opacity_pct,
            request,
            show_action,
        };
        cx.foreground_executor()
            .spawn(async move {
                win32::apply_panel_surface_transition(params);
            })
            .detach();
        // 失焦收起主面板弹出后的防抖保护期（300ms）结束时复查前台状态，并在光标停留在微签/主面板或菜单打开期间持续守望，
        // 避免刚弹出瞬间切换其他窗口且光标恰好在微签上导致失焦消息被吞后主面板永久卡在桌面
        if matches!(show_action, WindowShowAction::ShowAndFocus) && watch_main_blur {
            let recheck_seq = DEFERRED_BLUR_WATCH_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
            cx.spawn(async move |weak_view, cx| {
                let mut delay_ms = 340u64;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(delay_ms))
                        .await;
                    if DEFERRED_BLUR_WATCH_SEQ.load(Ordering::SeqCst) != recheck_seq {
                        break;
                    }
                    let keep_watching = weak_view
                        .update(cx, |this, cx| {
                            let s = this.store.read(cx);
                            let still_watching = s.panel_mode == PanelMode::Main
                                && s.config.appearance.panel_auto_collapse_on_blur;
                            if !still_watching {
                                return false;
                            }
                            let Some(panel_hwnd) = win32::panel_hwnd() else {
                                return false;
                            };
                            if !win32::is_window_visible(panel_hwnd)
                                || win32::is_window_foreground(panel_hwnd)
                            {
                                return false;
                            }
                            if is_context_menu_open()
                                || is_cursor_over_edge_window()
                                || win32::is_cursor_inside_window(panel_hwnd)
                            {
                                return true;
                            }
                            this.store.update(cx, |store, cx| store.hide_panel(cx));
                            false
                        })
                        .unwrap_or(false);
                    if !keep_watching {
                        break;
                    }
                    delay_ms = 300;
                }
            })
            .detach();
        }
        window.refresh();
    }
}

impl Render for PanelWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.store.read(cx).panel_mode;
        if mode == PanelMode::Main
            && let Some(ix) = self.pending_scroll_idx.take()
        {
            self.cards_scroll.scroll_to_item(ix);
        }
        let content: AnyElement = match mode {
            PanelMode::Hidden => div().size_full().into_any_element(),
            PanelMode::Main => render_floating_panel(&self.store, &self.cards_scroll, window, cx)
                .into_any_element(),
            PanelMode::Settings => self
                .settings_view
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| {
                    render_floating_panel(&self.store, &self.cards_scroll, window, cx)
                        .into_any_element()
                }),
        };

        div()
            .id("panel-window-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let mods = event.keystroke.modifiers;
                let ctrl = mods.control;
                let ctrl_only = ctrl && !mods.alt && !mods.shift && !mods.platform;
                let no_mod = !mods.control && !mods.alt && !mods.shift && !mods.platform;
                let mode = this.store.read(cx).panel_mode;

                if key == "escape" {
                    if mode == PanelMode::Settings
                        && let Some(sv) = &this.settings_view
                        && sv.update(cx, |view, cx| view.handle_escape(window, cx))
                    {
                        return;
                    }
                    this.store.update(cx, |s, cx| s.hide_panel(cx));
                    return;
                }

                if mode == PanelMode::Main {
                    if (no_mod && key == "f5")
                        || (ctrl_only && key == "r")
                        || (no_mod && key == "r")
                    {
                        this.store.update(cx, |s, cx| s.trigger_force_refresh(cx));
                    } else if no_mod && key == "v" {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| {
                                app.view_mode = if app.view_mode == ViewMode::Remaining {
                                    ViewMode::Used
                                } else {
                                    ViewMode::Remaining
                                };
                            });
                        });
                    } else if no_mod && key == "p" {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| {
                                app.always_on_top = !app.always_on_top;
                            });
                        });
                    } else if no_mod && key == "d" {
                        this.store.update(cx, |s, cx| {
                            let next_mode = if s.edge_should_be_visible() {
                                WindowMode::FloatingPanel
                            } else {
                                s.edge_user_hidden = false;
                                WindowMode::EdgeDock
                            };
                            s.mutate_appearance(cx, |app| app.window_mode = next_mode);
                        });
                    } else if (ctrl_only || no_mod) && matches!(key, "," | "，") {
                        this.store.update(cx, |s, cx| s.open_settings_panel(cx));
                    } else if no_mod
                        && key.len() == 1
                        && let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10))
                        && (1..=9).contains(&digit)
                    {
                        this.store.update(cx, |s, cx| {
                            if digit == 1 {
                                s.set_provider_filter(None, cx);
                            } else {
                                let counts = collect_provider_counts(&s.quotas);
                                if let Some(&(kind, _)) = counts.get((digit - 2) as usize) {
                                    s.set_provider_filter(Some(kind), cx);
                                }
                            }
                        });
                    }
                } else if mode == PanelMode::Settings && ctrl_only {
                    match key {
                        "1" => {
                            if let Some(sv) = &this.settings_view {
                                sv.update(cx, |view, cx| {
                                    view.select_section(
                                        SettingsSection::Accounts,
                                        Some(window),
                                        cx,
                                    );
                                });
                            }
                        }
                        "2" => {
                            if let Some(sv) = &this.settings_view {
                                sv.update(cx, |view, cx| {
                                    view.select_section(
                                        SettingsSection::Appearance,
                                        Some(window),
                                        cx,
                                    );
                                });
                            }
                        }
                        "3" => {
                            if let Some(sv) = &this.settings_view {
                                sv.update(cx, |view, cx| {
                                    view.select_section(SettingsSection::Network, Some(window), cx);
                                });
                            }
                        }
                        "4" => {
                            if let Some(sv) = &this.settings_view {
                                sv.update(cx, |view, cx| {
                                    view.select_section(SettingsSection::About, Some(window), cx);
                                });
                            }
                        }
                        "n" => {
                            this.store.update(cx, |s, cx| {
                                let seq = s.config.accounts.len() + 1;
                                let new_acc = AccountConfig::new_blank(seq);
                                let id = new_acc.id.clone();
                                s.mutate_config_and_refresh(cx, |cfg| {
                                    cfg.accounts.push(new_acc);
                                    sort_accounts_enabled_first(&mut cfg.accounts);
                                });
                                s.requested_settings_section = Some(SettingsSection::Accounts);
                                s.requested_edit_account_id = Some(id);
                                cx.notify();
                            });
                        }
                        _ => {}
                    }
                }
            }))
            .child(content)
    }
}

/// 启动时创建独立主面板/设置/浮层窗口（贴边模式下预创建为隐藏态，零延迟响应点击/托盘/热键）
pub fn spawn_panel_window(
    store: Entity<AppStore>,
    platform_sender: async_channel::Sender<PlatformEvent>,
    cx: &mut App,
) {
    let (material, opacity_pct, show_now, always_on_top, global_hotkey) = {
        let s = store.read(cx);
        (
            s.config.appearance.material,
            s.config.appearance.backdrop_opacity_pct,
            s.panel_mode != PanelMode::Hidden,
            s.config.appearance.always_on_top,
            s.config.appearance.global_hotkey,
        )
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(
                px(theme::FLOATING_PANEL_WIDTH_PX),
                px(theme::FLOATING_PANEL_HEIGHT_PX),
            ),
            cx,
        ))),
        window_min_size: Some(size(px(360.0), px(240.0))),
        window_background: theme::to_window_bg_appearance(material),
        window_decorations: Some(WindowDecorations::Client),
        focus: show_now,
        show: show_now,
        titlebar: Some(TitlebarOptions {
            title: Some("ringpulse-panel".into()),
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
            win32::store_panel_hwnd(hwnd);
            win32::strip_native_caption_buttons(hwnd);
            let (raw_tx, raw_rx) = async_channel::unbounded::<PlatformEvent>();
            let forward_tx = platform_sender.clone();
            let bg_exec = cx.background_executor().clone();
            let bg_watch = bg_exec.clone();
            bg_exec
                .spawn(async move {
                    while let Ok(event) = raw_rx.recv().await {
                        // 跨窗点击防误关：开启「失焦收起」时若光标位于可见且未被遮挡的贴边栏内，忽略此次立即收起，
                        // 同时启动轻量 300ms 延迟守望：若主面板保持失焦且光标已离开微签/主面板/右键菜单，补发收起避免永久卡死。
                        if matches!(event, PlatformEvent::PanelMainDeactivated)
                            && is_cursor_over_edge_window()
                        {
                            let watch_seq =
                                DEFERRED_BLUR_WATCH_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
                            let watch_tx = forward_tx.clone();
                            let watch_exec = bg_watch.clone();
                            bg_watch
                                .spawn(async move {
                                    loop {
                                        watch_exec.timer(Duration::from_millis(300)).await;
                                        if DEFERRED_BLUR_WATCH_SEQ.load(Ordering::SeqCst)
                                            != watch_seq
                                        {
                                            break;
                                        }
                                        let Some(panel_hwnd) = win32::panel_hwnd() else {
                                            break;
                                        };
                                        if !win32::is_window_visible(panel_hwnd)
                                            || win32::is_window_foreground(panel_hwnd)
                                        {
                                            break;
                                        }
                                        if is_context_menu_open()
                                            || is_cursor_over_edge_window()
                                            || win32::is_cursor_inside_window(panel_hwnd)
                                        {
                                            continue;
                                        }
                                        let _ = watch_tx
                                            .send(PlatformEvent::PanelMainDeactivated)
                                            .await;
                                        break;
                                    }
                                })
                                .detach();
                            continue;
                        }
                        if forward_tx.send(event).await.is_err() {
                            break;
                        }
                    }
                })
                .detach();
            win32::install_panel_window_subclass(hwnd, raw_tx);
            win32::apply_window_icon(hwnd);
            win32::apply_dwm_backdrop(hwnd, material, opacity_pct, false);
            win32::set_always_on_top(hwnd, always_on_top);
            win32::set_global_hotkey(hwnd, global_hotkey);
        }
        cx.new(|cx| PanelWindow::new(store, window, cx))
    })
    .detach();
}
