//! 主面板与单卡悬浮窗统一权重订阅卡片：
//! - 官方原版全彩 SVG 品牌标 + 多实例精致身份圆点 + 品牌名/[别名] 胶囊 + 异常告警微点 + 套餐档位 + 右上角 26×26px SubtleButton 独立刷新按钮；
//! - 采用 双层光学反差锁（低阻光自适应暗衬）与 中性 WinUI 3 Fluent 2 描边。

use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{AccountQuota, CenterPctMode, MotionMode, PanelMaterial, ViewMode};
use crate::ui::format::{
    format_account_meta_line_with_state, format_account_tooltip, format_synced_freshness,
};
use crate::ui::theme;
use crate::ui::views::render_card_refresh_button;
use crate::ui::widgets::concentric_ring::{
    RingPoolScope, RingRenderOptions, render_concentric_ring,
};
use crate::ui::widgets::provider_logo::render_provider_logo;
use crate::ui::widgets::quota_bar::{render_empty_quota_notice, render_pool_quota_bars};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardLayoutMode {
    PanelList,
    TrayFlyout,
    EdgePopover,
}

pub type CardRefreshHandler = Box<dyn Fn(&mut Window, &mut App) + 'static>;
pub type CardActionCallback = Box<dyn Fn(&mut Window, &mut App) + 'static>;
pub type CardRightClickCallback = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;

/// 卡片可选快捷交互回调（与 `CardRenderParams` 解耦，保持既有调用方 0 破坏）
#[derive(Default)]
pub struct CardQuickActions {
    pub on_copy_status: Option<CardActionCallback>,
    pub on_edit_account: Option<CardActionCallback>,
    pub on_close: Option<CardActionCallback>,
    pub on_right_click: Option<CardRightClickCallback>,
    pub always_show_actions: bool,
}

impl CardQuickActions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_copy_status(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_copy_status = Some(Box::new(f));
        self
    }

    pub fn with_edit_account(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_edit_account = Some(Box::new(f));
        self
    }

    pub fn with_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Box::new(f));
        self
    }

    pub fn always_visible(mut self) -> Self {
        self.always_show_actions = true;
        self
    }

    pub fn with_right_click(
        mut self,
        f: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_right_click = Some(Box::new(f));
        self
    }
}

/// 估算 `EdgePopover` 底部独立异常告警条所需额外高度（供 `edge_tooltip::estimate_popover_card_height_px` 叠加防裁切）
pub fn estimate_popover_error_banner_extra_height_px(quota: &AccountQuota) -> f32 {
    if quota.pools.is_empty() {
        return 0.0;
    }
    let Some(err) = quota.error.as_deref() else {
        return 0.0;
    };
    let char_count = err.chars().count();
    // 7px 间距 + 9px 上下内边距 + 2px 边框 + 1~2 行 13.5px 文本
    if char_count > 17 { 45.0 } else { 32.0 }
}

pub struct CardRenderParams {
    pub view_mode: ViewMode,
    pub center_pct_mode: CenterPctMode,
    pub material: PanelMaterial,
    pub backdrop_opacity_pct: u8,
    pub motion_mode: MotionMode,
    pub layout_mode: CardLayoutMode,
    pub highlighted: bool,
    pub is_refreshing: bool,
    pub in_refresh_cooldown: bool,
    pub needs_retry_hint: bool,
    pub now_secs: i64,
    pub opacity: f32,
    pub offset_y_px: f32,
    pub on_refresh: Option<CardRefreshHandler>,
}

pub fn render_quota_card_with_actions(
    idx: usize,
    quota: &AccountQuota,
    params: CardRenderParams,
    actions: CardQuickActions,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let CardRenderParams {
        view_mode,
        center_pct_mode,
        material,
        backdrop_opacity_pct,
        motion_mode,
        layout_mode,
        highlighted,
        is_refreshing,
        in_refresh_cooldown,
        needs_retry_hint,
        now_secs,
        opacity,
        offset_y_px,
        on_refresh,
    } = params;

    let is_popover = layout_mode == CardLayoutMode::EdgePopover;
    let is_compact_card = layout_mode != CardLayoutMode::PanelList;
    let enable_tooltips = !is_popover;
    let is_exhausted = quota
        .bottleneck()
        .is_some_and(|(_, win)| win.is_exhausted());
    let identity_color = theme::parse_hex_color(&quota.accent_hex);
    let synced_short = format_synced_freshness(quota.synced_at, now_secs);
    let source_tooltip = format!(
        "数据来源：{} · 同步于 {synced_short}",
        quota.source.friendly_label(quota.via_proxy)
    );
    let ring_tooltip = format_account_tooltip(quota, view_mode, center_pct_mode, now_secs);

    let ring_id_prefix = match layout_mode {
        CardLayoutMode::EdgePopover => "popover-ring",
        CardLayoutMode::TrayFlyout => "flyout-ring",
        CardLayoutMode::PanelList => "floating-ring",
    };
    let bar_id_prefix = match layout_mode {
        CardLayoutMode::EdgePopover => "popover-quota-bar",
        CardLayoutMode::TrayFlyout => "flyout-quota-bar",
        CardLayoutMode::PanelList => "floating-quota-bar",
    };
    let multi_pool = quota.pools.len() >= 2;
    let ring_diameter = if is_compact_card {
        if multi_pool {
            40.0
        } else {
            theme::POPOVER_RING_SIZE_PX
        }
    } else if multi_pool {
        44.0
    } else {
        theme::CARD_RING_SIZE_PX
    };
    let ring_col_width = if is_compact_card { 46.0 } else { 52.0 };
    let ring_font_px = if ring_diameter <= 42.0 { 10.5 } else { 11.5 };

    // 全端统一按额度池逐行渲染「左侧圆环 ↔ 右侧该池进度条」严格水平居中对齐
    let mut pool_rows: Vec<AnyElement> = Vec::new();
    if quota.pools.is_empty() {
        let empty_ring = render_concentric_ring(
            ring_id_prefix,
            idx * 8,
            quota,
            view_mode,
            RingRenderOptions {
                diameter_px: ring_diameter,
                show_center_pct: true,
                center_pct_mode,
                pool_scope: RingPoolScope::All,
                material,
                motion_mode,
                center_font_override_px: Some(ring_font_px),
                corner_badge_provider: None,
                corner_badge_size_px: 0.0,
                show_error_dot: false,
            },
            window,
            cx,
        );
        pool_rows.push(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(if is_compact_card { 10.0 } else { 12.0 }))
                .child(
                    div()
                        .w(px(ring_col_width))
                        .flex_shrink_0()
                        .flex()
                        .justify_center()
                        .child(empty_ring),
                )
                .child(render_empty_quota_notice(
                    quota.error.as_deref(),
                    is_compact_card,
                ))
                .into_any_element(),
        );
    } else {
        for (pool_idx, pool) in quota.pools.iter().enumerate() {
            let ring_el = render_concentric_ring(
                ring_id_prefix,
                idx * 8 + pool_idx,
                quota,
                view_mode,
                RingRenderOptions {
                    diameter_px: ring_diameter,
                    show_center_pct: true,
                    center_pct_mode,
                    pool_scope: RingPoolScope::PoolIndex(pool_idx),
                    material,
                    motion_mode,
                    center_font_override_px: Some(ring_font_px),
                    corner_badge_provider: None,
                    corner_badge_size_px: 0.0,
                    show_error_dot: false,
                },
                window,
                cx,
            );
            let ring_tooltip_clone = ring_tooltip.clone();
            let ring_cell = div()
                .id((
                    match layout_mode {
                        CardLayoutMode::EdgePopover => "popover-ring-box",
                        CardLayoutMode::TrayFlyout => "flyout-ring-box",
                        CardLayoutMode::PanelList => "floating-ring-box",
                    },
                    idx * 8 + pool_idx,
                ))
                .w(px(ring_col_width))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.5))
                .when(enable_tooltips, |el| {
                    el.tooltip(move |window, cx| {
                        theme::build_wrapped_tooltip(ring_tooltip_clone.clone(), window, cx)
                    })
                })
                .child(ring_el)
                .when(multi_pool, |col| {
                    col.child(
                        div()
                            .text_size(px(9.0))
                            .line_height(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_muted())
                            .child(short_pool_ring_label(pool.pool_name.as_deref(), pool_idx)),
                    )
                });
            let bar_base_key = theme::stable_id_hash(&quota.account_id)
                .wrapping_mul(32)
                .wrapping_add(pool_idx * 4);
            let bars_el = render_pool_quota_bars(
                bar_id_prefix,
                bar_base_key,
                pool,
                view_mode,
                material,
                motion_mode,
                now_secs,
                is_compact_card,
                enable_tooltips,
                window,
                cx,
            );
            pool_rows.push(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(if is_compact_card { 10.0 } else { 12.0 }))
                    .child(ring_cell)
                    .child(bars_el)
                    .into_any_element(),
            );
        }
    }

    let tier_chip = quota.tier_badge.as_deref().map(render_tier_chip);
    let refresh_prefix = match layout_mode {
        CardLayoutMode::EdgePopover => "popover-single-refresh",
        CardLayoutMode::TrayFlyout => "flyout-single-refresh",
        CardLayoutMode::PanelList => "card-single-refresh",
    };
    let refresh_btn: Option<AnyElement> = on_refresh.map(|handler| {
        render_card_refresh_button(
            refresh_prefix,
            idx,
            is_refreshing,
            in_refresh_cooldown,
            motion_mode,
            move |window, cx| handler(window, cx),
            window,
            cx,
        )
        .into_any_element()
    });

    let CardQuickActions {
        on_copy_status,
        on_edit_account,
        on_close,
        on_right_click,
        always_show_actions,
    } = actions;

    let card_group_tag = match layout_mode {
        CardLayoutMode::EdgePopover => "popover",
        CardLayoutMode::TrayFlyout => "flyout",
        CardLayoutMode::PanelList => "panel",
    };
    let card_group_name: Option<SharedString> =
        (on_copy_status.is_some() || on_edit_account.is_some() || on_close.is_some())
            .then(|| SharedString::from(format!("qcard-{card_group_tag}-{idx}")));

    let quick_action_buttons: Vec<AnyElement> = {
        let mut btns = Vec::new();
        if let Some(group_name) = card_group_name.as_ref() {
            if let Some(copy_cb) = on_copy_status {
                btns.push(render_card_quick_icon_button(
                    "card-copy-status",
                    idx,
                    group_name.clone(),
                    IconName::Copy,
                    "复制账号配额摘要",
                    enable_tooltips,
                    always_show_actions,
                    copy_cb,
                ));
            }
            if let Some(edit_cb) = on_edit_account {
                btns.push(render_card_quick_icon_button(
                    "card-edit-account",
                    idx,
                    group_name.clone(),
                    IconName::Settings,
                    "编辑此订阅账号",
                    enable_tooltips,
                    always_show_actions,
                    edit_cb,
                ));
            }
            if let Some(close_cb) = on_close {
                btns.push(render_card_quick_icon_button(
                    "card-close-action",
                    idx,
                    group_name.clone(),
                    IconName::Close,
                    "取消固定并关闭",
                    enable_tooltips,
                    always_show_actions,
                    close_cb,
                ));
            }
        }
        btns
    };

    let meta_text =
        format_account_meta_line_with_state(quota, now_secs, is_refreshing, needs_retry_hint);
    let popover_error_banner: Option<AnyElement> = if is_popover && !quota.pools.is_empty() {
        quota.error.as_deref().map(|err| {
            div()
                .w_full()
                .px(px(7.5))
                .py(px(4.5))
                .rounded(px(theme::CONTROL_RADIUS_PX))
                .bg(theme::status_warning().opacity(0.12))
                .border_1()
                .border_color(theme::status_warning().opacity(0.34))
                .text_size(px(10.0))
                .line_height(px(13.5))
                .max_h(px(40.0))
                .overflow_hidden()
                .text_color(theme::status_warning())
                .child(format!("同步异常：{err}"))
                .into_any_element()
        })
    } else {
        None
    };
    let meta_tooltip = match quota.raw_email.as_deref() {
        Some(full_email) => format!("账号：{full_email}\n{source_tooltip}"),
        None => source_tooltip,
    };
    let meta_color = if is_refreshing {
        theme::accent_blue_text()
    } else {
        theme::text_muted()
    };
    let meta_node = div()
        .id((
            match layout_mode {
                CardLayoutMode::EdgePopover => "popover-meta",
                CardLayoutMode::TrayFlyout => "flyout-meta",
                CardLayoutMode::PanelList => "floating-meta",
            },
            idx,
        ))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(10.5))
        .text_color(meta_color)
        .when(enable_tooltips, |el| {
            el.tooltip(move |window, cx| {
                theme::build_wrapped_tooltip(meta_tooltip.clone(), window, cx)
            })
        })
        .child(meta_text);

    let card_bg: Background = if is_popover {
        if is_exhausted {
            theme::card_surface_exhausted(material).into()
        } else {
            theme::popover_card_surface(material, backdrop_opacity_pct).into()
        }
    } else if highlighted {
        theme::card_highlight_bg().into()
    } else if is_exhausted {
        theme::card_surface_exhausted(material).into()
    } else {
        theme::card_surface_gradient(material, backdrop_opacity_pct)
    };
    let card_border = if is_popover {
        if highlighted {
            theme::card_highlight_border()
        } else if is_exhausted {
            theme::border_stroke_exhausted()
        } else {
            theme::edge_dock_border(material, backdrop_opacity_pct)
        }
    } else if highlighted {
        theme::card_highlight_border()
    } else {
        theme::card_border_for_material(material, backdrop_opacity_pct, is_exhausted)
    };

    div()
        .id((
            match layout_mode {
                CardLayoutMode::EdgePopover => "edge-popover-card",
                CardLayoutMode::TrayFlyout => "flyout-card",
                CardLayoutMode::PanelList => "floating-card",
            },
            idx,
        ))
        .when_some(card_group_name, |el, group_name| el.group(group_name))
        .relative()
        .top(px(offset_y_px))
        .opacity(opacity)
        .when(is_popover, |el| el.size_full().overflow_hidden())
        .when(!is_popover, |el| {
            el.w_full().flex_shrink_0().overflow_hidden()
        })
        .px(px(if layout_mode == CardLayoutMode::TrayFlyout {
            11.0
        } else {
            12.0
        }))
        .py(px(match layout_mode {
            CardLayoutMode::TrayFlyout => 9.5,
            CardLayoutMode::EdgePopover => 11.0,
            CardLayoutMode::PanelList => 12.0,
        }))
        .rounded(px(if is_popover {
            theme::WINDOW_CORNER_RADIUS_PX
        } else {
            theme::CARD_RADIUS_PX
        }))
        .bg(card_bg)
        .border(px(if highlighted && !is_popover { 1.5 } else { 1.0 }))
        .border_color(card_border)
        .when(!is_popover, |el| {
            el.hover(move |style| {
                style
                    .bg(theme::card_surface_hover(material, backdrop_opacity_pct))
                    .border_color(if highlighted {
                        theme::card_highlight_border()
                    } else {
                        theme::border_stroke_hover()
                    })
                    .shadow(theme::card_hover_shadows())
            })
        })
        .when_some(on_right_click, |el, handler| {
            el.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                handler(event, window, cx)
            })
        })
        .flex()
        .flex_col()
        .gap(px(if is_compact_card { 7.0 } else { 8.0 }))
        // 顶边 1px 镜面高光棱
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(8.0))
                .right(px(8.0))
                .h(px(1.0))
                .bg(theme::specular_top_highlight(backdrop_opacity_pct)),
        )
        // 刷新态顶部 1.5px 亮冰蓝渐变加载条
        .when(is_refreshing, |el| {
            el.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(theme::accent_blue().opacity(0.25), 0.0),
                        linear_color_stop(theme::accent_blue(), 1.0),
                    )),
            )
        })
        .child(render_card_header(
            idx,
            quota,
            identity_color,
            tier_chip,
            quick_action_buttons,
            refresh_btn,
            meta_node,
            enable_tooltips,
        ))
        .child(
            div()
                .w_full()
                .h(px(1.0))
                .bg(theme::subtle_gradient_divider()),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(if is_compact_card { 8.0 } else { 9.0 }))
                .children(pool_rows),
        )
        .children(popover_error_banner)
}

#[allow(clippy::too_many_arguments)]
fn render_card_quick_icon_button(
    id_prefix: &'static str,
    idx: usize,
    card_group: SharedString,
    icon_name: IconName,
    tooltip_text: &'static str,
    enable_tooltips: bool,
    always_visible: bool,
    on_click: CardActionCallback,
) -> AnyElement {
    div()
        .id((id_prefix, idx))
        .w(px(22.0))
        .h(px(22.0))
        .flex_shrink_0()
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .opacity(if always_visible { 0.85 } else { 0.0 })
        .when(!always_visible, |el| {
            el.group_hover(card_group, |style| style.opacity(0.85))
        })
        .hover(|style| style.opacity(1.0).bg(theme::subtle_control_hover()))
        .when(enable_tooltips, |el| {
            el.tooltip(move |window, cx| theme::build_wrapped_tooltip(tooltip_text, window, cx))
        })
        .on_click(move |_event, window, cx| on_click(window, cx))
        .child(
            Icon::new(icon_name)
                .xsmall()
                .text_color(theme::text_secondary()),
        )
        .into_any_element()
}

fn short_pool_ring_label(pool_name: Option<&str>, pool_idx: usize) -> String {
    let raw = pool_name.unwrap_or("").trim();
    let lower = raw.to_ascii_lowercase();
    if lower.contains("gemini") {
        "Gemini".to_string()
    } else if lower.contains("claude") || lower.contains("gpt") {
        "Claude".to_string()
    } else if !raw.is_empty() {
        raw.chars().take(6).collect()
    } else {
        format!("池{}", pool_idx + 1)
    }
}

fn render_tier_chip(badge: &str) -> AnyElement {
    let (pill_bg, pill_border, pill_fg) = theme::resolve_tier_pill_palette(badge);
    div()
        .flex_shrink_0()
        .max_w(px(72.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(theme::CONTROL_RADIUS_PX))
        .bg(pill_bg)
        .border_1()
        .border_color(pill_border)
        .text_size(px(9.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(pill_fg)
        .child(badge.to_string())
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_card_header(
    idx: usize,
    quota: &AccountQuota,
    identity_color: Hsla,
    tier_chip: Option<AnyElement>,
    quick_action_buttons: Vec<AnyElement>,
    refresh_btn: Option<AnyElement>,
    meta_node: Stateful<Div>,
    enable_tooltips: bool,
) -> impl IntoElement {
    let has_custom_accent = !quota
        .accent_hex
        .eq_ignore_ascii_case(quota.provider.accent_color());
    let has_right_accessories =
        tier_chip.is_some() || !quick_action_buttons.is_empty() || refresh_btn.is_some();

    // 账号信息通栏两行：首行「图标 + 标题/别名 + 右侧档位/快捷操作/刷新按钮」，次行通栏「脱敏邮箱 · 同步时间」（彻底零截断）
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.5))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(render_provider_logo(quota.provider, 18.0, true))
                .when(has_custom_accent, |row| {
                    row.child(
                        div()
                            .w(px(5.5))
                            .h(px(5.5))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(identity_color),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_primary())
                        .child(quota.provider_title.clone()),
                )
                .when_some(quota.badge_tag.clone(), |row, tag| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(88.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .px(px(5.0))
                            .py(px(0.5))
                            .rounded(px(theme::CONTROL_RADIUS_PX))
                            .bg(theme::neutral_tag_bg())
                            .border_1()
                            .border_color(theme::neutral_tag_border())
                            .text_size(px(9.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_secondary())
                            .child(tag),
                    )
                })
                .when_some(quota.error.clone(), |row, err_msg| {
                    row.child(
                        div()
                            .id(("floating-error-dot", idx))
                            .w(px(6.0))
                            .h(px(6.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(theme::status_warning())
                            .when(enable_tooltips, |dot| {
                                dot.tooltip(move |window, cx| {
                                    theme::build_wrapped_tooltip(
                                        format!("同步异常：{err_msg}"),
                                        window,
                                        cx,
                                    )
                                })
                            }),
                    )
                })
                .when(has_right_accessories, |row| {
                    row.child(
                        div()
                            .ml_auto()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .children(quick_action_buttons)
                            .children(tier_chip)
                            .children(refresh_btn),
                    )
                }),
        )
        .child(meta_node)
}
