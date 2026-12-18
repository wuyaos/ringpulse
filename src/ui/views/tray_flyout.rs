//! 03 托盘快捷浮层视图（410px，仅左键托盘图标呼出，运行于 `PanelWindow` 且绝不隐藏常驻微签栏）：
//! - 直接复用统一 `render_quota_card(..., CardLayoutMode::TrayFlyout)`，与主面板、悬停单卡保持 100% 一致的卡片排版结构。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{AccountQuota, MotionMode, WindowMode};
use crate::ui::format::{format_local_clock, format_status_bar};
use crate::ui::panel_window::PanelWindow;
use crate::ui::store::AppStore;
use crate::ui::theme;
use crate::ui::views::edge_tooltip::estimate_popover_card_height_px;
use crate::ui::views::{render_refresh_button, render_view_mode_segment, sample_stagger_entrance};
use crate::ui::widgets::provider_logo::render_app_brand_icon;
use crate::ui::widgets::quota_card::{CardLayoutMode, CardRenderParams, render_quota_card};

pub fn compute_tray_flyout_logical_height_px(
    quotas: &[AccountQuota],
    fallback_count: usize,
) -> f32 {
    if quotas.is_empty() {
        let rows = fallback_count.clamp(1, 5) as f32;
        return (40.0 + 16.0 + rows * 110.0 + 26.0).clamp(180.0, 560.0);
    }
    let body_h: f32 = quotas
        .iter()
        .take(4)
        .map(estimate_popover_card_height_px)
        .sum();
    let gaps = (quotas.len().clamp(1, 4).saturating_sub(1) as f32) * 7.0;
    (40.0 + 16.0 + body_h + gaps + 26.0).clamp(180.0, 580.0)
}

pub fn render_tray_flyout(
    store_entity: &Entity<AppStore>,
    window: &mut Window,
    cx: &mut Context<PanelWindow>,
) -> impl IntoElement {
    let (
        view_mode,
        center_pct_mode,
        material,
        opacity_pct,
        motion_mode,
        refreshing,
        refreshing_ids,
        retry_ids,
        now_secs,
        generation,
        quotas,
        last_refresh_secs,
        next_refresh_secs,
        is_edge_mode,
    ) = {
        let s = store_entity.read(cx);
        let app = &s.config.appearance;
        (
            app.view_mode,
            app.center_pct_mode,
            app.material,
            app.backdrop_opacity_pct,
            app.motion_mode,
            s.refreshing,
            s.refreshing_account_ids.clone(),
            s.transient_retry_account_ids.clone(),
            s.clock_now_secs,
            s.entrance_generation,
            s.quotas.clone(),
            s.last_refresh_secs,
            s.resolve_next_refresh_in_secs(),
            s.edge_should_be_visible(),
        )
    };
    let total_rows = quotas.len();
    let store_ref = store_entity.read(cx);
    let cooldown_flags: Vec<bool> = quotas
        .iter()
        .map(|q| store_ref.is_account_in_refresh_cooldown(&q.account_id))
        .collect();

    let rows: Vec<AnyElement> = quotas
        .iter()
        .enumerate()
        .map(|(idx, quota)| {
            let (opacity, offset_y_px) =
                if matches!(motion_mode, MotionMode::Fluent | MotionMode::Spring) {
                    sample_stagger_entrance(
                        "flyout-row-enter",
                        generation,
                        idx,
                        total_rows,
                        window,
                        cx,
                    )
                } else {
                    (1.0, 0.0)
                };
            let is_row_refreshing = refreshing_ids.contains(&quota.account_id);
            let in_refresh_cooldown = cooldown_flags.get(idx).copied().unwrap_or(false);
            let needs_retry_hint = retry_ids.contains(&quota.account_id);
            let weak_store = store_entity.downgrade();
            let acc_id = quota.account_id.clone();
            render_quota_card(
                idx,
                quota,
                CardRenderParams {
                    view_mode,
                    center_pct_mode,
                    material,
                    backdrop_opacity_pct: opacity_pct,
                    motion_mode,
                    layout_mode: CardLayoutMode::TrayFlyout,
                    highlighted: false,
                    is_refreshing: is_row_refreshing,
                    in_refresh_cooldown,
                    needs_retry_hint,
                    now_secs,
                    opacity,
                    offset_y_px,
                    on_refresh: Some(Box::new(move |_window, cx| {
                        let _ = weak_store.update(cx, |s, cx| {
                            s.trigger_single_account_refresh(acc_id.clone(), cx)
                        });
                    })),
                },
                window,
                cx,
            )
            .into_any_element()
        })
        .collect();

    let just_synced =
        !refreshing && last_refresh_secs.is_some_and(|secs| (now_secs - secs).abs() <= 2);
    let header_sync_text = if refreshing {
        "· 同步中...".to_string()
    } else if just_synced {
        "· ✓ 刚刚已同步".to_string()
    } else {
        last_refresh_secs
            .map(|secs| format!("· {} 刷新", format_local_clock(secs)))
            .unwrap_or_else(|| "· 同步中".to_string())
    };

    let online_count = quotas.iter().filter(|q| !q.pools.is_empty()).count();
    let status_text = if refreshing {
        "正在同步订阅额度...".to_string()
    } else {
        format_status_bar(last_refresh_secs, next_refresh_secs, online_count)
    };

    let weak_mode = store_entity.downgrade();
    let segment = render_view_mode_segment(
        "flyout-view-mode",
        view_mode,
        motion_mode,
        move |next_mode, _window, cx| {
            let _ = weak_mode.update(cx, |s, cx| {
                s.mutate_appearance(cx, |app| app.view_mode = next_mode);
            });
        },
        window,
        cx,
    );

    let weak_refresh = store_entity.downgrade();
    let refresh_btn = render_refresh_button(
        "flyout-refresh",
        refreshing,
        motion_mode,
        move |_window, cx| {
            let _ = weak_refresh.update(cx, |s, cx| s.trigger_force_refresh(cx));
        },
        window,
        cx,
    );

    div()
        .id("tray-flyout-root")
        .relative()
        .size_full()
        .rounded(px(theme::WINDOW_CORNER_RADIUS_PX))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(theme::window_root_surface(material, opacity_pct))
        .border_1()
        .border_color(theme::edge_dock_border(material, opacity_pct))
        .child(
            div()
                .h(px(40.0))
                .px(px(11.0))
                .bg(theme::toolbar_surface(material, opacity_pct))
                .border_b_1()
                .border_color(theme::border_stroke())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(render_app_brand_icon(16.0))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_primary())
                                .child("ringpulse"),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if just_synced {
                                    theme::status_healthy_text()
                                } else if refreshing {
                                    theme::accent_blue_text()
                                } else {
                                    theme::text_muted()
                                })
                                .child(header_sync_text),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(segment)
                        .child(refresh_btn)
                        .child(
                            Button::new("flyout-pin-main")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ExternalLink)
                                .tooltip("打开完整主面板")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.store.update(cx, |s, cx| s.open_main_panel(false, cx));
                                })),
                        )
                        .child(
                            Button::new("flyout-to-edge")
                                .ghost()
                                .xsmall()
                                .icon(if is_edge_mode {
                                    IconName::PanelRight
                                } else {
                                    IconName::PanelRightClose
                                })
                                .tooltip(if is_edge_mode {
                                    "停用常驻贴边微签栏"
                                } else {
                                    "开启常驻贴边微签栏"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.store.update(cx, |s, cx| {
                                        let next_mode = if s.edge_should_be_visible() {
                                            WindowMode::FloatingPanel
                                        } else {
                                            s.edge_user_hidden = false;
                                            WindowMode::EdgeDock
                                        };
                                        s.mutate_appearance(cx, |app| {
                                            app.window_mode = next_mode;
                                        });
                                        if next_mode == WindowMode::EdgeDock {
                                            s.hide_panel(cx);
                                        }
                                    });
                                })),
                        )
                        .child(
                            Button::new("flyout-open-settings")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Settings)
                                .tooltip("打开设置")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.store.update(cx, |s, cx| s.open_settings_panel(cx));
                                })),
                        ),
                ),
        )
        .child(
            div()
                .id("flyout-list-scroll")
                .flex_1()
                .w_full()
                .overflow_y_scroll()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .gap(px(7.0))
                .when(rows.is_empty(), |list| {
                    list.child(
                        div()
                            .py(px(24.0))
                            .flex()
                            .justify_center()
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child("暂无已启用的订阅账号"),
                    )
                })
                .children(rows),
        )
        .child(
            div()
                .h(px(26.0))
                .px(px(11.0))
                .bg(theme::toolbar_surface(material, opacity_pct))
                .border_t_1()
                .border_color(theme::border_stroke())
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(status_text),
                ),
        )
}
