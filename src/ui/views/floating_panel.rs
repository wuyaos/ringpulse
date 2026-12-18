//! 01 标准主面板视图（440px，独立运行于 `PanelWindow`，与常驻贴边微签栏完全双窗解耦）：
//! - 点击微签栏某圆环打开时，对应账号卡片渲染 `1.5px` 亮冰蓝聚焦描边提示；
//! - 关闭本面板（`×`）仅隐藏 `PanelWindow`，屏幕边常驻的 `EdgeDockWindow` 保持不变。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const PIN_ACTIVE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/></svg>"#;
const PIN_OFF_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 17v5"/><path d="M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89"/><path d="m2 2 20 20"/><path d="M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"/></svg>"#;

use crate::data::model::{AccountQuota, MotionMode, PanelMaterial, ProviderKind, WindowMode};
use crate::ui::format::format_status_bar;
use crate::ui::panel_window::PanelWindow;
use crate::ui::store::AppStore;
use crate::ui::theme;
use crate::ui::views::{
    render_provider_filter_pill, render_refresh_button, render_view_mode_segment,
    sample_stagger_entrance,
};
use crate::ui::widgets::provider_logo::render_app_brand_icon;
use crate::ui::widgets::quota_card::{CardLayoutMode, CardRenderParams, render_quota_card};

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
        quotas,
        refreshing,
        refreshing_ids,
        retry_ids,
        last_refresh_secs,
        next_refresh_secs,
        always_on_top,
        is_edge_mode,
        highlighted_id,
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
            s.quotas.clone(),
            s.refreshing,
            s.refreshing_account_ids.clone(),
            s.transient_retry_account_ids.clone(),
            s.last_refresh_secs,
            s.resolve_next_refresh_in_secs(),
            app.always_on_top,
            s.edge_should_be_visible(),
            active_hl,
        )
    };

    let provider_counts = collect_provider_counts(&quotas);
    let filtered: Vec<&AccountQuota> = quotas
        .iter()
        .filter(|quota| active_filter.is_none_or(|provider| quota.provider == provider))
        .collect();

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
                    layout_mode: CardLayoutMode::PanelList,
                    highlighted: is_highlighted,
                    is_refreshing: is_card_refreshing,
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
            .child(render_empty_state(refreshing))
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
        .child(header)
        .child(filter_bar)
        .child(cards_scroll_container)
        .child(render_status_footer(
            material,
            opacity_pct,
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
                        .child("ringpulse"),
                )
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(10.0))
                        .text_color(theme::text_muted())
                        .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                ),
        )
        .child(
            div()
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
                            "停用常驻贴边微签栏"
                        } else {
                            "开启常驻贴边微签栏"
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
                            "已始终置顶（点击取消）"
                        } else {
                            "开启窗口置顶"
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
                        .tooltip("打开设置")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.open_settings_panel(cx));
                        })),
                )
                .child(
                    Button::new("floating-hide")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip(if is_edge_mode {
                            "收起主面板（保留贴边微签栏）"
                        } else {
                            "隐藏到系统托盘"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.hide_panel(cx));
                        })),
                ),
        )
}

fn render_empty_state(refreshing: bool) -> impl IntoElement {
    let headline = if refreshing {
        "正在同步订阅额度..."
    } else {
        "当前筛选下暂无已启用订阅"
    };
    div()
        .w_full()
        .py(px(36.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_secondary())
                .child(headline),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_muted())
                .child("可在右上角「设置」中同步 Kettu 实例或添加 API Key 套餐"),
        )
}

fn render_status_footer(
    material: PanelMaterial,
    opacity_pct: u8,
    status_text: String,
    refreshing: bool,
    just_synced: bool,
    online_count: usize,
) -> impl IntoElement {
    let dot_color = if refreshing {
        theme::accent_blue()
    } else if just_synced || online_count > 0 {
        theme::status_healthy()
    } else {
        theme::text_muted()
    };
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
        .child(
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
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(10.5))
                        .text_color(if refreshing {
                            theme::accent_blue_text()
                        } else {
                            theme::text_muted()
                        })
                        .child(status_text),
                ),
        )
        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_color))
}

fn collect_provider_counts(quotas: &[AccountQuota]) -> Vec<(ProviderKind, usize)> {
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
        .pt(px(8.0))
        .pb(px(4.0))
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(5.0))
        .child(all_pill)
        .children(provider_pills)
}
