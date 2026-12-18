//! WinUI 3 Fluent 2 `MenuFlyout` 材质圆角右键快捷菜单独立弹出窗：
//! - 贴边圆环右键时动态在首项渲染「刷新『{别名}』」，紧接「刷新全部配额」；
//! - 贴边模式下支持直接勾选/取消「贴边自动收起」，并按动态行数与分隔线数精确算高。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::data::model::{AgyPoolView, PanelMaterial, ViewMode};
use crate::platform::win32;
use crate::tray::TrayAction;
use crate::ui::store::AppStore;
use crate::ui::theme;

const MENU_ITEM_HEIGHT_PX: f32 = 30.0;
const MENU_GAP_PX: f32 = 2.0;
const MENU_PADDING_TOTAL_PX: f32 = 12.0;
const MENU_SEPARATOR_TOTAL_PX: f32 = 7.0;

static CONTEXT_MENU_OPEN_COUNT: AtomicUsize = AtomicUsize::new(0);

pub fn is_context_menu_open() -> bool {
    CONTEXT_MENU_OPEN_COUNT.load(Ordering::SeqCst) > 0
}

#[derive(Debug, Clone)]
pub struct ContextMenuSnapshot {
    pub material: PanelMaterial,
    pub backdrop_opacity_pct: u8,
    pub agy_pool_view: AgyPoolView,
    pub is_main_panel_visible: bool,
    pub is_edge_dock_mode: bool,
    pub edge_auto_hide: bool,
    pub view_mode: ViewMode,
    /// 存在未被跳过的可用新版本时透传版本号（如 `"0.8.7"`）
    pub available_update_version: Option<String>,
    /// 在贴边具体圆环槽位上右键时传入 `(account_id, display_alias)`
    pub target_account: Option<(String, String)>,
}

/// 按实际动态菜单行数与分隔线数精确计算窗口逻辑高度，零裁切零留白
pub fn compute_context_menu_height_px(snapshot: &ContextMenuSnapshot) -> f32 {
    let mut item_count = 9usize;
    if snapshot.target_account.is_some() {
        item_count += 1;
    }
    if snapshot.is_edge_dock_mode {
        item_count += 1;
    }
    let separator_count = 2usize;
    let total_children = item_count + separator_count;
    let rows_h = (item_count as f32) * MENU_ITEM_HEIGHT_PX;
    let seps_h = (separator_count as f32) * MENU_SEPARATOR_TOTAL_PX;
    let gaps_h = (total_children.saturating_sub(1) as f32) * MENU_GAP_PX;
    MENU_PADDING_TOTAL_PX + rows_h + seps_h + gaps_h + 2.0
}

#[derive(Clone)]
struct MenuItemSpec {
    id: &'static str,
    icon: IconName,
    label: SharedString,
    checked: bool,
    badge: Option<SharedString>,
    accent_badge: bool,
    danger: bool,
    action: TrayAction,
}

enum MenuRow {
    Item(MenuItemSpec),
    Separator,
}

fn build_menu_rows(snap: &ContextMenuSnapshot) -> Vec<MenuRow> {
    let view_badge: Option<SharedString> = match snap.view_mode {
        ViewMode::Remaining => Some("剩余".into()),
        ViewMode::Used => Some("已用".into()),
    };
    let mut rows = Vec::with_capacity(13);
    if let Some((account_id, alias)) = snap.target_account.clone() {
        rows.push(MenuRow::Item(MenuItemSpec {
            id: "ctx-refresh-single",
            icon: IconName::RefreshCw,
            label: format!("刷新「{alias}」").into(),
            checked: false,
            badge: None,
            accent_badge: false,
            danger: false,
            action: TrayAction::RefreshSingleAccount(account_id),
        }));
    }
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-refresh-all",
        icon: IconName::RefreshCw,
        label: "全部刷新".into(),
        checked: false,
        badge: None,
        accent_badge: false,
        danger: false,
        action: TrayAction::ForceRefresh,
    }));
    rows.push(MenuRow::Separator);
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-main-panel",
        icon: IconName::Maximize,
        label: "主面板".into(),
        checked: snap.is_main_panel_visible,
        badge: None,
        accent_badge: false,
        danger: false,
        action: TrayAction::ShowMainPanel,
    }));
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-edge-dock",
        icon: IconName::PanelRight,
        label: "贴边微签".into(),
        checked: snap.is_edge_dock_mode,
        badge: None,
        accent_badge: false,
        danger: false,
        action: TrayAction::ToggleEdgeDock,
    }));
    if snap.is_edge_dock_mode {
        rows.push(MenuRow::Item(MenuItemSpec {
            id: "ctx-edge-autohide",
            icon: IconName::Eye,
            label: "自动隐藏".into(),
            checked: snap.edge_auto_hide,
            badge: None,
            accent_badge: false,
            danger: false,
            action: TrayAction::ToggleEdgeAutoHide,
        }));
    }
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-agy-pool",
        icon: IconName::Palette,
        label: "模型池".into(),
        checked: false,
        badge: Some(snap.agy_pool_view.label().into()),
        accent_badge: false,
        danger: false,
        action: TrayAction::ToggleAgyPoolView,
    }));
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-view-mode",
        icon: IconName::ChartPie,
        label: "配额视图".into(),
        checked: false,
        badge: view_badge,
        accent_badge: false,
        danger: false,
        action: TrayAction::ToggleViewMode,
    }));
    rows.push(MenuRow::Separator);
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-settings",
        icon: IconName::Settings,
        label: "设置".into(),
        checked: false,
        badge: None,
        accent_badge: false,
        danger: false,
        action: TrayAction::OpenSettings,
    }));
    let (about_badge, has_update) = match snap.available_update_version.as_deref() {
        Some(ver) => (Some(format!("新 v{ver}").into()), true),
        None => (Some(concat!("v", env!("CARGO_PKG_VERSION")).into()), false),
    };
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-about",
        icon: IconName::Info,
        label: "关于".into(),
        checked: false,
        badge: about_badge,
        accent_badge: has_update,
        danger: false,
        action: TrayAction::OpenAbout,
    }));
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-hide-tray",
        icon: IconName::EyeOff,
        label: "隐藏至托盘".into(),
        checked: false,
        badge: None,
        accent_badge: false,
        danger: false,
        action: TrayAction::HideToTray,
    }));
    rows.push(MenuRow::Item(MenuItemSpec {
        id: "ctx-quit",
        icon: IconName::Close,
        label: "退出".into(),
        checked: false,
        badge: None,
        accent_badge: false,
        danger: true,
        action: TrayAction::QuitApp,
    }));
    rows
}

pub struct ContextMenuView {
    snapshot: ContextMenuSnapshot,
    sender: async_channel::Sender<TrayAction>,
    focus_handle: FocusHandle,
    highlighted_item_idx: Option<usize>,
    armed_for_blur: bool,
    counted_open: bool,
}

impl Drop for ContextMenuView {
    fn drop(&mut self) {
        self.mark_closed();
    }
}

impl ContextMenuView {
    fn mark_closed(&mut self) {
        if self.counted_open {
            self.counted_open = false;
            let _ = CONTEXT_MENU_OPEN_COUNT.try_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                Some(cur.saturating_sub(1))
            });
        }
    }

    fn new(
        snapshot: ContextMenuSnapshot,
        sender: async_channel::Sender<TrayAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        CONTEXT_MENU_OPEN_COUNT.fetch_add(1, Ordering::SeqCst);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        cx.observe_window_activation(window, |this, window, _cx| {
            if this.armed_for_blur && !window.is_window_active() {
                this.mark_closed();
                window.remove_window();
            }
        })
        .detach();

        cx.spawn_in(window, async move |weak_view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let _ = weak_view.update_in(cx, |this, window, _cx| {
                this.armed_for_blur = true;
                // 若在 160ms 守卫期内用户已经点击窗外失焦，此时立即收起菜单防止卡死在屏幕上
                if !window.is_window_active() {
                    this.mark_closed();
                    window.remove_window();
                }
            });
        })
        .detach();

        Self {
            snapshot,
            sender,
            focus_handle,
            highlighted_item_idx: None,
            armed_for_blur: false,
            counted_open: true,
        }
    }

    fn dispatch_and_close(&mut self, action: TrayAction, window: &mut Window) {
        self.mark_closed();
        let _ = self.sender.try_send(action);
        window.remove_window();
    }

    fn render_item(
        &self,
        item_idx: usize,
        item: MenuItemSpec,
        highlighted: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let icon_color = if item.danger {
            theme::status_exhausted_text()
        } else if item.checked {
            theme::accent_blue()
        } else {
            theme::text_secondary()
        };
        let label_color = if item.danger {
            theme::status_exhausted_text()
        } else {
            theme::text_primary()
        };
        let action = item.action;

        div()
            .id(item.id)
            .w_full()
            .h(px(MENU_ITEM_HEIGHT_PX))
            .px(px(9.0))
            .rounded(px(theme::CONTROL_RADIUS_PX))
            .cursor_pointer()
            .when(highlighted, |row| row.bg(theme::menu_item_hover()))
            .hover(|style| style.bg(theme::menu_item_hover()))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    if this.highlighted_item_idx != Some(item_idx) {
                        this.highlighted_item_idx = Some(item_idx);
                        cx.notify();
                    }
                } else if this.highlighted_item_idx == Some(item_idx) {
                    this.highlighted_item_idx = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, _cx| {
                this.dispatch_and_close(action.clone(), window);
            }))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(Icon::new(item.icon).xsmall().text_color(icon_color))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.5))
                            .font_weight(if item.checked {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(label_color)
                            .child(item.label),
                    ),
            )
            .when(item.checked, |row| {
                row.child(
                    Icon::new(IconName::Check)
                        .xsmall()
                        .text_color(theme::accent_blue()),
                )
            })
            .when_some(item.badge, |row, text| {
                let (bg, border, fg) = if item.accent_badge {
                    (
                        theme::accent_blue().opacity(0.18),
                        theme::accent_blue().opacity(0.45),
                        theme::accent_blue_text(),
                    )
                } else {
                    (
                        theme::subtle_control_bg(),
                        theme::border_stroke(),
                        theme::text_secondary(),
                    )
                };
                row.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(theme::CONTROL_RADIUS_PX))
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(fg)
                        .child(text),
                )
            })
    }
}

fn render_separator() -> impl IntoElement {
    div()
        .w_full()
        .h(px(1.0))
        .my(px(3.0))
        .bg(theme::menu_separator())
}

impl Render for ContextMenuView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.snapshot.clone();
        let rows = build_menu_rows(&snap);
        let actions: Vec<TrayAction> = rows
            .iter()
            .filter_map(|row| match row {
                MenuRow::Item(spec) => Some(spec.action.clone()),
                MenuRow::Separator => None,
            })
            .collect();
        let item_count = actions.len();

        let mut item_idx = 0usize;
        let children: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| match row {
                MenuRow::Separator => render_separator().into_any_element(),
                MenuRow::Item(spec) => {
                    let current = item_idx;
                    item_idx += 1;
                    self.render_item(
                        current,
                        spec,
                        self.highlighted_item_idx == Some(current),
                        cx,
                    )
                    .into_any_element()
                }
            })
            .collect();

        div()
            .id("context-menu-root")
            .relative()
            .track_focus(&self.focus_handle)
            .size_full()
            .rounded(px(theme::WINDOW_CORNER_RADIUS_PX))
            .overflow_hidden()
            .p(px(6.0))
            .bg(theme::context_menu_surface(
                snap.material,
                snap.backdrop_opacity_pct,
            ))
            .border_1()
            .border_color(theme::edge_dock_border(
                snap.material,
                snap.backdrop_opacity_pct.max(60),
            ))
            .flex()
            .flex_col()
            .gap(px(MENU_GAP_PX))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        this.mark_closed();
                        window.remove_window();
                    }
                    "down" if item_count > 0 => {
                        this.highlighted_item_idx = Some(match this.highlighted_item_idx {
                            Some(cur) => (cur + 1) % item_count,
                            None => 0,
                        });
                        cx.notify();
                    }
                    "up" if item_count > 0 => {
                        this.highlighted_item_idx = Some(match this.highlighted_item_idx {
                            Some(0) | None => item_count - 1,
                            Some(cur) => cur - 1,
                        });
                        cx.notify();
                    }
                    "enter" | "space" => {
                        if let Some(idx) = this.highlighted_item_idx
                            && let Some(action) = actions.get(idx)
                        {
                            this.dispatch_and_close(action.clone(), window);
                        }
                    }
                    _ => {}
                }
            }))
            .children(children)
    }
}

/// 在指定物理屏幕坐标打开 WinUI 3 材质圆角右键菜单独立工具窗，并将句柄回存至 AppStore 供连续右键重定位
pub fn open_context_menu_window(
    anchor_x: i32,
    anchor_y: i32,
    menu_gen: u64,
    snapshot: ContextMenuSnapshot,
    sender: async_channel::Sender<TrayAction>,
    weak_store: WeakEntity<AppStore>,
    cx: &mut App,
) {
    let menu_height_px = compute_context_menu_height_px(&snapshot);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(theme::CONTEXT_MENU_WIDTH_PX), px(menu_height_px)),
            cx,
        ))),
        window_min_size: Some(size(px(4.0), px(4.0))),
        window_background: theme::to_tool_window_bg_appearance(snapshot.material),
        window_decorations: Some(WindowDecorations::Client),
        focus: false,
        show: false,
        is_resizable: false,
        titlebar: Some(TitlebarOptions {
            title: Some("ringpulse-menu".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    };

    let material = snapshot.material;
    let effective_opacity_pct = snapshot.backdrop_opacity_pct.max(60);
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        if let Ok(win_handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win32_handle) = win_handle.as_raw()
        {
            let hwnd = win32_handle.hwnd.get();
            win32::install_edge_window_subclass(hwnd);
            let scale = win32::dpi_scale_at_point(anchor_x, anchor_y, hwnd);
            let target_rect = win32::compute_context_menu_rect(
                anchor_x,
                anchor_y,
                theme::CONTEXT_MENU_WIDTH_PX,
                menu_height_px,
                scale,
            );
            cx.foreground_executor()
                .spawn(async move {
                    win32::strip_native_caption_buttons(hwnd);
                    win32::set_tool_window_style(hwnd, true);
                    win32::set_always_on_top(hwnd, true);
                    win32::apply_dwm_backdrop(hwnd, material, effective_opacity_pct, false, false);
                    win32::set_client_screen_rect(hwnd, target_rect);
                    win32::show_and_focus_window(hwnd);
                })
                .detach();
        }
        cx.new(|cx| ContextMenuView::new(snapshot, sender, window, cx))
    });

    cx.spawn(async move |cx| {
        if let Ok((handle, _)) = task.await {
            let mut is_stale = true;
            let _ = weak_store.update(cx, |store, _| {
                if store.context_menu_gen == menu_gen {
                    store.context_menu_window = Some(handle);
                    is_stale = false;
                }
            });
            if is_stale {
                let _ = handle.update(cx, |_, window, _| {
                    window.remove_window();
                });
            }
        }
    })
    .detach();
}
