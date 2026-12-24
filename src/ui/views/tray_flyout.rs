//! 03 托盘快捷浮层视图（410px，仅左键托盘图标呼出，运行于 `PanelWindow` 且绝不隐藏常驻微签栏）：
//! - 直接复用统一 `render_quota_card_with_actions(..., CardLayoutMode::TrayFlyout)` 与主面板同源底栏，保持 100% 视觉统一。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{AccountQuota, MotionMode, WindowMode};
use crate::ui::format::format_status_bar;
use crate::ui::panel_window::PanelWindow;
use crate::ui::store::AppStore;
use crate::ui::theme;
use crate::ui::views::floating_panel::render_status_footer;
use crate::ui::views::{render_refresh_button, render_view_mode_segment, sample_stagger_entrance};
use crate::ui::widgets::provider_logo::render_app_brand_icon;
use crate::ui::widgets::quota_card::{
    CardLayoutMode, CardQuickActions, CardRenderParams, render_quota_card_with_actions,
};

fn estimate_flyout_card_height_px(quota: &AccountQuota) -> f32 {
    // 外框 2px + 上下内边距 22px + 顶部两行账号区 36px + 分割线与上下间距 15px
    const HEADER_CHROME_PX: f32 = 75.0;
    if quota.pools.is_empty() {
        let extra_lines = quota
            .error
            .as_deref()
            .map(|msg| (msg.chars().count() / 24).min(3) as f32)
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
    // TrayFlyout 不渲染仅 EdgePopover 才有的底部 error banner，仅预留 6px 紧急胶囊微调余量
    (HEADER_CHROME_PX + pools_h + pool_gaps_h + 6.0).max(106.0)
}

pub fn compute_tray_flyout_logical_height_px(
    quotas: &[AccountQuota],
    _fallback_count: usize,
) -> f32 {
    if quotas.is_empty() {
        return 220.0;
    }
    let body_h: f32 = quotas
        .iter()
        .take(4)
        .map(estimate_flyout_card_height_px)
        .sum();
    let gaps = (quotas.len().clamp(1, 4).saturating_sub(1) as f32) * 7.0;
    // 2px 根边框 + 40px 顶栏 + 16px 列表上下内边距 + 卡片与间距 + 28px 底栏
    (2.0 + 40.0 + 16.0 + body_h + gaps + 28.0).clamp(180.0, 580.0)
}

fn account_context_alias(quota: &AccountQuota) -> String {
    quota
        .user_alias
        .clone()
        .or_else(|| quota.badge_tag.clone())
        .unwrap_or_else(|| quota.provider_title.clone())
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
        status_flash,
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
            s.current_status_flash().map(ToString::to_string),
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

            let weak_refresh = store_entity.downgrade();
            let acc_id_refresh = quota.account_id.clone();
            let weak_copy = store_entity.downgrade();
            let acc_id_copy = quota.account_id.clone();
            let weak_edit = store_entity.downgrade();
            let acc_id_edit = quota.account_id.clone();
            let weak_ctx = store_entity.downgrade();
            let acc_id_ctx = quota.account_id.clone();
            let alias_ctx = account_context_alias(quota);

            render_quota_card_with_actions(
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
                        let _ = weak_refresh.update(cx, |s, cx| {
                            s.trigger_single_account_refresh(acc_id_refresh.clone(), cx)
                        });
                    })),
                },
                CardQuickActions::new()
                    .with_copy_status(move |_window, cx| {
                        let _ = weak_copy.update(cx, |s, cx| {
                            s.copy_account_status(&acc_id_copy, cx);
                        });
                    })
                    .with_edit_account(move |_window, cx| {
                        let _ = weak_edit.update(cx, |s, cx| {
                            s.open_account_in_settings(acc_id_edit.clone(), cx);
                        });
                    })
                    .with_right_click(move |_event, _window, cx| {
                        let _ = weak_ctx.update(cx, |s, cx| {
                            s.open_context_menu_at_cursor(
                                Some((acc_id_ctx.clone(), alias_ctx.clone())),
                                cx,
                            );
                        });
                    }),
                window,
                cx,
            )
            .into_any_element()
        })
        .collect();

    let just_synced =
        !refreshing && last_refresh_secs.is_some_and(|secs| (now_secs - secs).abs() <= 2);
    let header_status_pill: Option<AnyElement> = if refreshing {
        Some(
            div()
                .px(px(6.0))
                .py(px(1.5))
                .rounded_full()
                .bg(theme::accent_blue_soft())
                .border_1()
                .border_color(theme::accent_blue_border())
                .text_size(px(9.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::accent_blue_text())
                .child("同步中...")
                .into_any_element(),
        )
    } else if just_synced {
        Some(
            div()
                .px(px(6.0))
                .py(px(1.5))
                .rounded_full()
                .bg(theme::status_healthy().opacity(0.14))
                .border_1()
                .border_color(theme::status_healthy().opacity(0.36))
                .text_size(px(9.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::status_healthy_text())
                .child("✓ 已同步")
                .into_any_element(),
        )
    } else {
        None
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
                .absolute()
                .top_0()
                .left(px(10.0))
                .right(px(10.0))
                .h(px(1.0))
                .bg(theme::specular_top_highlight(opacity_pct)),
        )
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
                                .child("RingPulse"),
                        )
                        .children(header_status_pill),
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
                                    "停用常驻贴边微签栏 (D)"
                                } else {
                                    "开启常驻贴边微签栏 (D)"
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
                                .tooltip("打开设置 (,)")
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
        .child(render_status_footer(
            material,
            opacity_pct,
            status_flash,
            status_text,
            refreshing,
            just_synced,
            online_count,
        ))
}
