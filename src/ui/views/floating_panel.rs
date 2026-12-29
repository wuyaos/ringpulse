//! 01 标准主面板视图（440px，独立运行于 `PanelWindow`，与常驻贴边微签栏完全双窗解耦）：
//! - 点击微签栏某圆环或顶部瓶颈摘要打开时，对应账号卡片渲染 `1.5px` 亮冰蓝聚焦描边提示；
//! - 关闭本面板（`×`）仅隐藏 `PanelWindow`，屏幕边常驻的 `EdgeDockWindow` 保持不变。

use std::cmp::Ordering;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const PIN_ACTIVE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>"#;
const PIN_OFF_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"/><path d="M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89"/><path d="m2 2 20 20"/><path d="M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"/></svg>"#;
const SORT_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m21 16-4 4-4-4"/><path d="M17 20V4"/><path d="m3 8 4-4 4 4"/><path d="M7 4v16"/></svg>"#;

use crate::data::model::{AccountQuota, MotionMode, PanelMaterial, ProviderKind, WindowMode};
use crate::ui::format::format_status_bar;
use crate::ui::panel_window::PanelWindow;
use crate::ui::store::{AppStore, PanelSortMode};
use crate::ui::theme;
use crate::ui::views::{
    render_provider_filter_pill, render_refresh_button, render_view_mode_segment,
    sample_stagger_entrance,
};
use crate::ui::widgets::provider_logo::render_app_brand_icon;
use crate::ui::widgets::quota_card::{
    CardLayoutMode, CardQuickActions, CardRenderParams, render_quota_card_with_actions,
};

pub fn collect_provider_counts(quotas: &[AccountQuota]) -> Vec<(ProviderKind, usize)> {
    let mut counts: Vec<(ProviderKind, usize)> = Vec::new();
    for quota in quotas {
        if let Some((_, count)) = counts.iter_mut().find(|(kind, _)| *kind == quota.provider) {
            *count += 1;
        } else {
            counts.push((quota.provider, 1));
        }
    }
    counts
}

fn earliest_reset_at(quota: &AccountQuota) -> i64 {
    quota
        .pools
        .iter()
        .flat_map(|pool| [&pool.short_window, &pool.long_window])
        .flatten()
        .filter(|win| !win.is_unused_idle())
        .filter_map(|win| win.reset_at)
        .min()
        .unwrap_or(i64::MAX)
}

fn lowest_remaining_pct(quota: &AccountQuota) -> f32 {
    quota
        .bottleneck()
        .map(|(_, win)| win.remaining_pct())
        .unwrap_or(f32::INFINITY)
}

/// 按当前筛选条件与排序模式返回展示列表（主面板渲染与滚动定位共享同一顺序）
pub fn filter_and_sort_quotas<'a>(
    quotas: &'a [AccountQuota],
    active_filter: Option<ProviderKind>,
    sort_mode: PanelSortMode,
) -> Vec<&'a AccountQuota> {
    let mut filtered: Vec<&'a AccountQuota> = quotas
        .iter()
        .filter(|quota| active_filter.is_none_or(|provider| quota.provider == provider))
        .collect();
    match sort_mode {
        PanelSortMode::Custom => {}
        PanelSortMode::LowestRemaining => {
            filtered.sort_by(|a, b| {
                lowest_remaining_pct(a)
                    .partial_cmp(&lowest_remaining_pct(b))
                    .unwrap_or(Ordering::Equal)
            });
        }
        PanelSortMode::SoonestReset => {
            filtered.sort_by_key(|q| earliest_reset_at(q));
        }
    }
    filtered
}

fn account_context_alias(quota: &AccountQuota) -> String {
    quota
        .user_alias
        .clone()
        .or_else(|| quota.badge_tag.clone())
        .unwrap_or_else(|| quota.provider_title.clone())
}

pub fn render_floating_panel(
    store_entity: &Entity<AppStore>,
    cards_scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut Context<PanelWindow>,
) -> impl IntoElement {
    let (
        view_mode,
        center_pct_mode,
        material,
        opacity_pct,
        motion_mode,
        now_secs,
        generation,
        active_filter,
        sort_mode,
        quotas,
        refreshing,
        refreshing_ids,
        retry_ids,
        last_refresh_secs,
        next_refresh_secs,
        always_on_top,
        is_edge_mode,
        highlighted_id,
        status_flash,
    ) = {
        let s = store_entity.read(cx);
        let app = &s.config.appearance;
        let active_hl = s
            .highlighted_account_id
            .clone()
            .filter(|id| s.is_account_highlighted(id));
        (
            app.view_mode,
            app.center_pct_mode,
            app.material,
            app.backdrop_opacity_pct,
            app.motion_mode,
            s.clock_now_secs,
            s.entrance_generation,
            s.active_provider_filter,
            s.panel_sort_mode,
            s.quotas.clone(),
            s.refreshing,
            s.refreshing_account_ids.clone(),
            s.transient_retry_account_ids.clone(),
            s.last_refresh_secs,
            s.resolve_next_refresh_in_secs(),
            app.always_on_top,
            s.edge_should_be_visible(),
            active_hl,
            s.current_status_flash().map(ToString::to_string),
        )
    };

    let provider_counts = collect_provider_counts(&quotas);
    let filtered = filter_and_sort_quotas(&quotas, active_filter, sort_mode);

    let total_visible = filtered.len();
    let store_ref = store_entity.read(cx);
    let cooldown_flags: Vec<bool> = filtered
        .iter()
        .map(|q| store_ref.is_account_in_refresh_cooldown(&q.account_id))
        .collect();
    let cards: Vec<AnyElement> = filtered
        .iter()
        .enumerate()
        .map(|(idx, quota)| {
            let (opacity, offset_y_px) =
                if matches!(motion_mode, MotionMode::Fluent | MotionMode::Spring) {
                    sample_stagger_entrance(
                        "floating-card-enter",
                        generation,
                        idx,
                        total_visible,
                        window,
                        cx,
                    )
                } else {
                    (1.0, 0.0)
                };
            let is_highlighted = highlighted_id.as_deref() == Some(quota.account_id.as_str());
            let is_card_refreshing = refreshing_ids.contains(&quota.account_id);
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
                    layout_mode: CardLayoutMode::PanelList,
                    highlighted: is_highlighted,
                    is_refreshing: is_card_refreshing,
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

    let online_count = quotas.iter().filter(|q| !q.pools.is_empty()).count();
    let just_synced =
        !refreshing && last_refresh_secs.is_some_and(|secs| (now_secs - secs).abs() <= 2);
    let status_text = if refreshing {
        "正在同步订阅额度...".to_string()
    } else {
        format_status_bar(last_refresh_secs, next_refresh_secs, online_count)
    };

    let header = render_header(
        store_entity,
        view_mode,
        material,
        opacity_pct,
        motion_mode,
        always_on_top,
        is_edge_mode,
        refreshing,
        window,
        cx,
    );
    let health_summary = (!quotas.is_empty())
        .then(|| render_health_summary_bar(store_entity, &quotas, sort_mode, cx));
    let filter_bar = render_filter_bar(
        store_entity,
        quotas.len(),
        &provider_counts,
        active_filter,
        motion_mode,
        window,
        cx,
    );

    let viewport_width: f32 = window.viewport_size().width.into();
    let use_two_cols = viewport_width >= 760.0 && cards.len() >= 2;
    let cards_scroll_container: AnyElement = if cards.is_empty() {
        div()
            .id("floating-cards-scroll")
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(cards_scroll)
            .px(px(12.0))
            .py(px(8.0))
            .child(render_empty_state(
                store_entity,
                refreshing,
                !quotas.is_empty() && active_filter.is_some(),
            ))
            .into_any_element()
    } else if use_two_cols {
        div()
            .id("floating-cards-scroll")
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(cards_scroll)
            .px(px(12.0))
            .py(px(8.0))
            .grid()
            .grid_cols(2)
            .gap(px(10.0))
            .children(cards)
            .into_any_element()
    } else {
        div()
            .id("floating-cards-scroll")
            .flex_1()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(cards_scroll)
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            .children(cards)
            .into_any_element()
    };

    div()
        .id("floating-panel-root")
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
        .child(header)
        .children(health_summary)
        .child(filter_bar)
        .child(cards_scroll_container)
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

#[allow(clippy::too_many_arguments)]
fn render_header(
    store_entity: &Entity<AppStore>,
    view_mode: crate::data::model::ViewMode,
    material: PanelMaterial,
    opacity_pct: u8,
    motion_mode: MotionMode,
    always_on_top: bool,
    is_edge_mode: bool,
    refreshing: bool,
    window: &mut Window,
    cx: &mut Context<PanelWindow>,
) -> impl IntoElement + use<> {
    let weak_mode = store_entity.downgrade();
    let segment = render_view_mode_segment(
        "floating-view-mode",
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
        "floating-refresh",
        refreshing,
        motion_mode,
        move |_window, cx| {
            let _ = weak_refresh.update(cx, |s, cx| s.trigger_force_refresh(cx));
        },
        window,
        cx,
    );

    div()
        .h(px(44.0))
        .px(px(12.0))
        .bg(theme::toolbar_surface(material, opacity_pct))
        .border_b_1()
        .border_color(theme::border_stroke())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .h_full()
                .flex()
                .items_center()
                .gap(px(8.0))
                .window_control_area(WindowControlArea::Drag)
                .child(render_app_brand_icon(18.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child("RingPulse"),
                )
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(theme::subtle_control_bg())
                        .border_1()
                        .border_color(theme::border_stroke())
                        .font_family(theme::FONT_MONO)
                        .text_size(px(9.5))
                        .text_color(theme::text_muted())
                        .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(segment)
                .child(refresh_btn)
                .child(
                    Button::new("floating-toggle-dock")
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.store.update(cx, |s, cx| {
                                let next_mode = if s.edge_should_be_visible() {
                                    WindowMode::FloatingPanel
                                } else {
                                    s.edge_user_hidden = false;
                                    WindowMode::EdgeDock
                                };
                                s.mutate_appearance(cx, |app| app.window_mode = next_mode);
                            });
                        })),
                )
                .child(
                    Button::new("floating-toggle-pin")
                        .ghost()
                        .xsmall()
                        .icon(if always_on_top {
                            Icon::default()
                                .data(PIN_ACTIVE_SVG)
                                .text_color(theme::accent_blue())
                        } else {
                            Icon::default().data(PIN_OFF_SVG)
                        })
                        .tooltip(if always_on_top {
                            "已始终置顶（点击取消 · P）"
                        } else {
                            "开启窗口置顶 (P)"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| {
                                s.mutate_appearance(cx, |app| {
                                    app.always_on_top = !app.always_on_top
                                });
                            });
                        })),
                )
                .child(
                    Button::new("floating-open-settings")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Settings)
                        .tooltip("打开设置 (,)")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.open_settings_panel(cx));
                        })),
                )
                .child(
                    div()
                        .w(px(1.0))
                        .h(px(14.0))
                        .mx(px(1.0))
                        .bg(theme::border_stroke()),
                )
                .child(
                    Button::new("floating-hide")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(if is_edge_mode {
                            "收起主面板（保留贴边微签栏 · Esc）"
                        } else {
                            "隐藏到系统托盘 (Esc)"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.hide_panel(cx));
                        })),
                ),
        )
}

fn bottleneck_health_color(rem_pct: f32) -> Hsla {
    if rem_pct < 10.0 {
        theme::status_exhausted_dot()
    } else if rem_pct < 25.0 {
        theme::status_warning()
    } else {
        theme::status_healthy()
    }
}

/// 顶部紧凑全局健康摘要条（28px）：左侧「在线数 + 自适应最低余量定位胶囊」，右侧「异常徽章 + 排序切换」
fn render_health_summary_bar(
    store_entity: &Entity<AppStore>,
    quotas: &[AccountQuota],
    sort_mode: PanelSortMode,
    _cx: &mut Context<PanelWindow>,
) -> impl IntoElement + use<> {
    let total_count = quotas.len();
    let online_count = quotas.iter().filter(|q| !q.pools.is_empty()).count();
    let error_count = quotas
        .iter()
        .filter(|q| q.error.is_some() || q.pools.is_empty())
        .count();

    let global_lowest = quotas
        .iter()
        .filter(|q| !q.pools.is_empty())
        .filter_map(|q| {
            let (pool_name, win) = q.bottleneck()?;
            let pool_short = pool_name
                .and_then(|name| name.split_whitespace().next())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            Some((
                q.account_id.clone(),
                account_context_alias(q),
                pool_short,
                win.label.clone(),
                win.remaining_pct(),
            ))
        })
        .min_by(|a, b| a.4.partial_cmp(&b.4).unwrap_or(Ordering::Equal));

    let weak_focus = store_entity.downgrade();
    let is_custom_sort = sort_mode == PanelSortMode::Custom;
    let weak_sort = store_entity.downgrade();
    let sort_pill = div()
        .id("floating-sort-pill")
        .flex_shrink_0()
        .px(px(6.5))
        .py(px(1.5))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .bg(if is_custom_sort {
            theme::transparent_surface()
        } else {
            theme::accent_blue_soft()
        })
        .border_color(if is_custom_sort {
            theme::border_stroke()
        } else {
            theme::accent_blue_border()
        })
        .hover(|style| {
            style
                .bg(theme::subtle_control_hover())
                .border_color(theme::border_stroke_hover())
        })
        .tooltip(|window, cx| {
            theme::build_wrapped_tooltip("点击切换排序：默认顺序 / 剩余最低 / 最快重置", window, cx)
        })
        .on_click(move |_, _, cx| {
            let _ = weak_sort.update(cx, |s, cx| s.cycle_panel_sort_mode(cx));
        })
        .flex()
        .items_center()
        .gap(px(3.5))
        .child(
            Icon::default()
                .data(SORT_SVG)
                .size(px(10.0))
                .text_color(if is_custom_sort {
                    theme::text_muted()
                } else {
                    theme::accent_blue()
                }),
        )
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(if is_custom_sort {
                    FontWeight::NORMAL
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if is_custom_sort {
                    theme::text_secondary()
                } else {
                    theme::accent_blue_text()
                })
                .child(sort_mode.label()),
        );

    div()
        .w_full()
        .h(px(28.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(theme::border_stroke())
        .bg(theme::subtle_control_bg())
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(10.5))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .w(px(5.5))
                        .h(px(5.5))
                        .rounded_full()
                        .bg(if online_count > 0 {
                            theme::status_healthy()
                        } else {
                            theme::text_muted()
                        }),
                )
                .child(
                    div()
                        .font_features(theme::tabular_nums())
                        .text_color(theme::text_secondary())
                        .child(format!("{online_count}/{total_count}")),
                ),
        )
        .when_some(
            global_lowest,
            |row, (acc_id, alias, pool_short, win_label, rem_pct)| {
                let dot_color = bottleneck_health_color(rem_pct);
                let pct_text = if rem_pct <= 0.1 {
                    "已耗尽".to_string()
                } else {
                    format!("{}%", rem_pct.round() as i32)
                };
                let target_scope = match pool_short {
                    Some(pool) => format!("{alias} {pool} {win_label}"),
                    None => format!("{alias} {win_label}"),
                };
                let label_text = format!("最低 · {target_scope} {pct_text}");
                let pill_bg = if rem_pct < 10.0 {
                    theme::status_exhausted_dot().opacity(0.12)
                } else if rem_pct < 25.0 {
                    theme::status_warning().opacity(0.12)
                } else {
                    theme::transparent_surface()
                };
                let pill_border = if rem_pct < 10.0 {
                    theme::status_exhausted_dot().opacity(0.32)
                } else if rem_pct < 25.0 {
                    theme::status_warning().opacity(0.30)
                } else {
                    theme::border_stroke()
                };
                row.child(
                    div()
                        .id("floating-global-bottleneck")
                        .min_w_0()
                        .px(px(6.5))
                        .py(px(1.5))
                        .rounded_full()
                        .bg(pill_bg)
                        .border_1()
                        .border_color(pill_border)
                        .cursor_pointer()
                        .hover(|style| {
                            style
                                .bg(theme::subtle_control_hover())
                                .border_color(theme::border_stroke_hover())
                        })
                        .tooltip(|window, cx| {
                            theme::build_wrapped_tooltip(
                                "全局剩余额度最低窗口 · 点击滚动并高亮该账号卡片",
                                window,
                                cx,
                            )
                        })
                        .on_click(move |_, _, cx| {
                            let _ = weak_focus.update(cx, |s, cx| {
                                let from_edge = s.panel_opened_from_edge;
                                s.open_main_panel_focused(acc_id.clone(), from_edge, cx);
                            });
                        })
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .child(
                            div()
                                .w(px(5.0))
                                .h(px(5.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(dot_color),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_features(theme::tabular_nums())
                                .text_size(px(10.0))
                                .text_color(if rem_pct < 10.0 {
                                    theme::status_exhausted_text()
                                } else if rem_pct < 25.0 {
                                    theme::status_warning()
                                } else {
                                    theme::text_secondary()
                                })
                                .child(label_text),
                        ),
                )
            },
        )
        .child(
            div()
                .ml_auto()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                .when(error_count > 0, |right| {
                    right.child(
                        div()
                            .flex_shrink_0()
                            .px(px(5.5))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(theme::status_warning().opacity(0.14))
                            .border_1()
                            .border_color(theme::status_warning().opacity(0.36))
                            .font_features(theme::tabular_nums())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::status_warning())
                            .child(format!("异常 {error_count}")),
                    )
                })
                .child(sort_pill),
        )
}

fn render_empty_state(
    store_entity: &Entity<AppStore>,
    refreshing: bool,
    filtered_empty: bool,
) -> impl IntoElement + use<> {
    let headline = if refreshing {
        "正在同步订阅额度..."
    } else if filtered_empty {
        "当前服务商筛选下暂无在线订阅"
    } else {
        "暂无已启用的订阅账号"
    };
    let subtitle = if filtered_empty {
        "可切换回「全部」查看其他服务商，或前往设置添加订阅"
    } else {
        "在设置中一键同步 Kettu 实例，或手动添加 API Key Coding Plan"
    };
    let weak_settings = store_entity.downgrade();
    let weak_action = store_entity.downgrade();

    div()
        .w_full()
        .py(px(40.0))
        .px(px(20.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(52.0))
                .h(px(52.0))
                .rounded(px(14.0))
                .bg(theme::subtle_control_bg())
                .border_1()
                .border_color(theme::border_stroke())
                .flex()
                .items_center()
                .justify_center()
                .child(render_app_brand_icon(30.0)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(headline),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .child(subtitle),
                ),
        )
        .child(
            div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Button::new("empty-open-settings")
                        .primary()
                        .small()
                        .icon(IconName::Settings)
                        .label("打开设置")
                        .on_click(move |_, _, cx| {
                            let _ = weak_settings.update(cx, |s, cx| s.open_settings_panel(cx));
                        }),
                )
                .child(if filtered_empty {
                    Button::new("empty-reset-filter")
                        .ghost()
                        .small()
                        .label("查看全部")
                        .on_click(move |_, _, cx| {
                            let _ = weak_action.update(cx, |s, cx| s.set_provider_filter(None, cx));
                        })
                } else {
                    Button::new("empty-sync-now")
                        .ghost()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("立即同步")
                        .on_click(move |_, _, cx| {
                            let _ = weak_action.update(cx, |s, cx| s.trigger_force_refresh(cx));
                        })
                }),
        )
}

/// 主面板与托盘浮层共享底栏：优先展示翡翠绿状态 Flash，常态展示同步状态与呼吸绿点
pub fn render_status_footer(
    material: PanelMaterial,
    opacity_pct: u8,
    status_flash: Option<String>,
    status_text: String,
    refreshing: bool,
    just_synced: bool,
    online_count: usize,
) -> impl IntoElement {
    let has_flash = status_flash.is_some();
    let dot_color = if has_flash {
        theme::status_healthy()
    } else if refreshing {
        theme::accent_blue()
    } else if just_synced || online_count > 0 {
        theme::status_healthy()
    } else {
        theme::text_muted()
    };
    let show_halo = has_flash || refreshing || just_synced || online_count > 0;

    div()
        .h(px(28.0))
        .px(px(12.0))
        .bg(theme::toolbar_surface(material, opacity_pct))
        .border_t_1()
        .border_color(theme::border_stroke())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(if let Some(flash_msg) = status_flash {
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::status_healthy_text())
                .child(flash_msg)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(just_synced, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::status_healthy_text())
                            .child("✓ 刚刚已同步"),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(theme::FONT_MONO)
                        .font_features(theme::tabular_nums())
                        .text_size(px(10.5))
                        .text_color(if refreshing {
                            theme::accent_blue_text()
                        } else {
                            theme::text_muted()
                        })
                        .child(status_text),
                )
                .into_any_element()
        })
        .child(
            div()
                .w(px(10.0))
                .h(px(10.0))
                .flex_shrink_0()
                .rounded_full()
                .when(show_halo, |el| el.bg(dot_color.opacity(0.24)))
                .flex()
                .items_center()
                .justify_center()
                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color)),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_filter_bar(
    store_entity: &Entity<AppStore>,
    total_count: usize,
    provider_counts: &[(ProviderKind, usize)],
    active_filter: Option<ProviderKind>,
    motion_mode: MotionMode,
    window: &mut Window,
    cx: &mut Context<PanelWindow>,
) -> impl IntoElement + use<> {
    let weak_all = store_entity.downgrade();
    let all_pill = render_provider_filter_pill(
        "floating-filter-all",
        0,
        None,
        "全部",
        total_count,
        active_filter.is_none(),
        motion_mode,
        window,
        cx,
    )
    .on_click(move |_, _, cx| {
        let _ = weak_all.update(cx, |s, cx| s.set_provider_filter(None, cx));
    });
    let provider_pills: Vec<AnyElement> = provider_counts
        .iter()
        .enumerate()
        .map(|(idx, &(kind, count))| {
            let weak_prov = store_entity.downgrade();
            render_provider_filter_pill(
                "floating-filter-provider",
                idx,
                Some(kind),
                kind.filter_label(),
                count,
                active_filter == Some(kind),
                motion_mode,
                window,
                cx,
            )
            .on_click(move |_, _, cx| {
                let _ = weak_prov.update(cx, |s, cx| s.set_provider_filter(Some(kind), cx));
            })
            .into_any_element()
        })
        .collect();

    div()
        .w_full()
        .px(px(12.0))
        .pt(px(7.0))
        .pb(px(3.0))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(5.0))
        .child(all_pill)
        .children(provider_pills)
}
