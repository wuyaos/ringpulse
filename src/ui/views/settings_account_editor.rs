//! 设置页单账号全量实时编辑抽屉：
//! - 完整开放微签短别名、卡片主标题、套餐档位标签、副标题/备注、单账号独立刷新间隔、身份色标、服务商、Kettu 实例键、API Key（掩码切换）、自定义端点与代理；
//! - 按服务商类型智能显隐凭据字段、URL 即时格式校验、双环色板选中态、快捷复制/上下移与单账号精准测试刷新。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable, Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{
    AccountConfig, AccountQuota, MULTI_INSTANCE_PALETTE, ProviderKind, ProxyMode,
};
use crate::ui::format::format_synced_freshness;
use crate::ui::theme;

use super::settings_accounts::{duplicate_account, move_account_step};
use super::settings_view::{SettingsView, is_valid_http_endpoint_url, is_valid_proxy_url};
use super::{
    render_labeled_input as render_field, render_masked_labeled_input as render_masked_field,
    render_option_chip as render_chip,
};

fn render_validated_url_field(
    label: &'static str,
    input: &Entity<InputState>,
    is_valid: bool,
    error_hint: &'static str,
) -> impl IntoElement {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child(label),
        )
        .child(Input::new(input).xsmall())
        .when(!is_valid, |col| {
            col.child(
                div()
                    .text_size(px(10.0))
                    .text_color(theme::status_warning())
                    .child(error_hint),
            )
        })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_account_detail_body(
    view: &SettingsView,
    idx: usize,
    account: &AccountConfig,
    quota: Option<&AccountQuota>,
    is_refreshing: bool,
    now_secs: i64,
    can_move_up: bool,
    can_move_down: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let account_id = account.id.clone();
    let active_accent = account.accent_color.clone();
    let active_proxy = account.proxy_mode;
    let active_provider = account.provider;
    let is_api_key_provider = active_provider.is_api_key_provider();

    let endpoint_val = view.endpoint_input.read(cx).value().to_string();
    let proxy_url_val = view.proxy_url_input.read(cx).value().to_string();
    let has_advanced_values = if is_api_key_provider {
        !endpoint_val.trim().is_empty()
            || !view.instance_key_input.read(cx).value().trim().is_empty()
    } else {
        !endpoint_val.trim().is_empty() || !view.api_key_input.read(cx).value().trim().is_empty()
    };
    let show_advanced = view.show_advanced_creds || has_advanced_values;

    let proxy_mode_selector = div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child("代理策略"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(4.0))
                .children(
                    [
                        (None, "继承"),
                        (Some(ProxyMode::Direct), "直连"),
                        (Some(ProxyMode::System), "系统"),
                        (Some(ProxyMode::Custom), "自定义"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(mode_idx, (mode, label))| {
                        let target_id = account_id.clone();
                        render_chip(
                            "settings-acc-proxy",
                            idx * 8 + mode_idx,
                            label,
                            active_proxy == mode,
                            cx.listener(move |this, _, _, cx| {
                                let id = target_id.clone();
                                this.store.update(cx, |s, cx| {
                                    s.mutate_config_and_refresh(cx, |cfg| {
                                        if let Some(item) =
                                            cfg.accounts.iter_mut().find(|acc| acc.id == id)
                                        {
                                            item.proxy_mode = mode;
                                        }
                                    });
                                });
                            }),
                        )
                    }),
                ),
        );

    let live_status_el: Option<AnyElement> = if is_refreshing {
        Some(
            div()
                .text_size(px(10.8))
                .text_color(theme::accent_blue_text())
                .child("刷新中…")
                .into_any_element(),
        )
    } else if let Some(err) = quota.and_then(|q| q.error.as_deref()) {
        let err_full = err.to_string();
        Some(
            div()
                .id(("settings-acc-err-summary", idx))
                .max_w(px(170.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(10.5))
                .text_color(theme::status_exhausted_text())
                .tooltip(move |window, cx| {
                    theme::build_wrapped_tooltip(err_full.clone(), window, cx)
                })
                .child(err.to_string())
                .into_any_element(),
        )
    } else {
        quota.filter(|q| !q.pools.is_empty()).map(|q| {
            div()
                .font_features(theme::tabular_nums())
                .text_size(px(10.5))
                .text_color(theme::text_muted())
                .child(format!(
                    "同步于 {}",
                    format_synced_freshness(q.synced_at, now_secs)
                ))
                .into_any_element()
        })
    };

    div()
        .w_full()
        .px(px(12.0))
        .pb(px(12.0))
        .pt(px(8.0))
        .border_t_1()
        .border_color(theme::border_stroke())
        .flex()
        .flex_col()
        .gap(px(9.0))
        // 1. 服务商类型选择行
        .child(
            div().flex().flex_wrap().gap(px(4.0)).children(
                ProviderKind::ALL
                    .iter()
                    .enumerate()
                    .map(|(kind_idx, &kind)| {
                        let target_id = account_id.clone();
                        render_chip(
                            "settings-provider-pick",
                            idx * 32 + kind_idx,
                            kind.filter_label(),
                            active_provider == kind,
                            cx.listener(move |this, _, _, cx| {
                                let id = target_id.clone();
                                this.store.update(cx, |s, cx| {
                                    s.mutate_config_and_refresh(cx, |cfg| {
                                        if let Some(item) =
                                            cfg.accounts.iter_mut().find(|acc| acc.id == id)
                                        {
                                            item.provider = kind;
                                        }
                                    });
                                });
                                if this.account_filter.is_some_and(|filter| filter != kind) {
                                    this.account_filter = None;
                                    cx.notify();
                                }
                            }),
                        )
                    }),
            ),
        )
        // 2. 显示与身份信息组（2×2 网格，0ms 实时预览）
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child("显示信息"),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(px(8.0))
                        .child(
                            div()
                                .min_w_0()
                                .child(render_field("短别名", &view.alias_input)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .child(render_field("主标题", &view.custom_title_input)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .child(render_field("档位标签", &view.tier_override_input)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .child(render_field("副标题", &view.subtitle_override_input)),
                        ),
                ),
        )
        // 3. 身份色标（双环选中态）与单账号独立刷新间隔
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .child("色标"),
                        )
                        .children(MULTI_INSTANCE_PALETTE.iter().enumerate().map(
                            |(color_idx, &hex)| {
                                let selected = active_accent.as_deref() == Some(hex);
                                let swatch_color = theme::parse_hex_color(hex);
                                let target_id = account_id.clone();
                                let on_pick = cx.listener(move |this, _, _, cx| {
                                    let id = target_id.clone();
                                    this.store.update(cx, |s, cx| {
                                        if let Some(item) =
                                            s.config.accounts.iter_mut().find(|acc| acc.id == id)
                                        {
                                            item.accent_color = Some(hex.to_string());
                                        }
                                        s.sync_quotas_metadata_from_config(None, cx);
                                    });
                                });
                                if selected {
                                    div()
                                        .id(("settings-swatch", idx * 16 + color_idx))
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .p(px(2.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(theme::text_primary())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(on_pick)
                                        .child(
                                            div().w_full().h_full().rounded_full().bg(swatch_color),
                                        )
                                        .into_any_element()
                                } else {
                                    div()
                                        .id(("settings-swatch", idx * 16 + color_idx))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(swatch_color)
                                        .border_1()
                                        .border_color(theme::border_stroke())
                                        .hover(|s| s.border_color(theme::border_stroke_hover()))
                                        .on_click(on_pick)
                                        .into_any_element()
                                }
                            },
                        ))
                        .child({
                            let target_id = account_id.clone();
                            render_chip(
                                "settings-swatch-reset",
                                idx,
                                "默认",
                                active_accent.is_none(),
                                cx.listener(move |this, _, _, cx| {
                                    let id = target_id.clone();
                                    this.store.update(cx, |s, cx| {
                                        if let Some(item) =
                                            s.config.accounts.iter_mut().find(|acc| acc.id == id)
                                        {
                                            item.accent_color = None;
                                        }
                                        s.sync_quotas_metadata_from_config(None, cx);
                                    });
                                }),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .child("刷新（分）"),
                        )
                        .child(
                            div()
                                .w(px(64.0))
                                .child(Input::new(&view.account_refresh_mins_input).xsmall()),
                        ),
                ),
        )
        // 4. 数据源凭据与代理组（按 Provider 类型智能聚焦核心字段 + 可折叠高级覆盖区）
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .pt(px(5.0))
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(theme::subtle_gradient_divider()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_muted())
                                .child(if is_api_key_provider {
                                    "连接凭据（API Key 套餐）"
                                } else {
                                    "连接凭据（本地订阅 / Kettu）"
                                }),
                        )
                        .child(
                            div()
                                .id(("settings-toggle-advanced-creds", idx))
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(theme::CONTROL_RADIUS_PX))
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::subtle_control_bg()))
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_advanced_creds = !this.show_advanced_creds;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme::text_muted())
                                        .child("高级覆盖"),
                                )
                                .child(
                                    Icon::new(if show_advanced {
                                        IconName::ChevronUp
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .xsmall()
                                    .text_color(theme::text_muted()),
                                ),
                        ),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(px(8.0))
                        .child(div().min_w_0().child(if is_api_key_provider {
                            render_masked_field("API Key（必填）", &view.api_key_input)
                                .into_any_element()
                        } else {
                            render_field("Kettu 实例键", &view.instance_key_input)
                                .into_any_element()
                        }))
                        .child(proxy_mode_selector),
                )
                .when(active_proxy == Some(ProxyMode::Custom), |container| {
                    container.child(render_validated_url_field(
                        "自定义代理地址",
                        &view.proxy_url_input,
                        is_valid_proxy_url(&proxy_url_val),
                        "需以 http://、https://、socks5:// 或 socks5h:// 开头",
                    ))
                })
                .when(show_advanced, |container| {
                    container.child(
                        div()
                            .p(px(8.0))
                            .rounded(px(theme::CONTROL_RADIUS_PX))
                            .bg(theme::subtle_control_bg())
                            .border_1()
                            .border_color(theme::border_stroke())
                            .grid()
                            .grid_cols(2)
                            .gap(px(8.0))
                            .child(render_validated_url_field(
                                "自定义端点（可选）",
                                &view.endpoint_input,
                                is_valid_http_endpoint_url(&endpoint_val),
                                "需以 http:// 或 https:// 开头",
                            ))
                            .child(div().min_w_0().child(if is_api_key_provider {
                                render_field("Kettu 实例键（可选）", &view.instance_key_input)
                                    .into_any_element()
                            } else {
                                render_masked_field("API Key（可选覆盖）", &view.api_key_input)
                                    .into_any_element()
                            })),
                    )
                }),
        )
        // 5. 底栏：左侧快捷排序/复制，右侧实时状态 + 单账号精准测试刷新
        .child(
            div()
                .w_full()
                .pt(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new(("settings-account-move-up", idx))
                                .ghost()
                                .xsmall()
                                .disabled(!can_move_up)
                                .icon(IconName::ArrowUp)
                                .label("上移")
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    move_account_step(this, idx, true, cx);
                                })),
                        )
                        .child(
                            Button::new(("settings-account-move-down", idx))
                                .ghost()
                                .xsmall()
                                .disabled(!can_move_down)
                                .icon(IconName::ArrowDown)
                                .label("下移")
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    move_account_step(this, idx, false, cx);
                                })),
                        )
                        .child(
                            Button::new(("settings-account-duplicate", idx))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Copy)
                                .label("复制")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    duplicate_account(this, idx, window, cx);
                                })),
                        ),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when_some(live_status_el, |row, el| row.child(el))
                        .child(
                            div().flex_shrink_0().child(
                                Button::new(("settings-save-account-btn", idx))
                                    .primary()
                                    .xsmall()
                                    .disabled(is_refreshing)
                                    .icon(IconName::RefreshCw)
                                    .label("立即测试并刷新")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.test_and_refresh_selected_account(window, cx);
                                    })),
                            ),
                        ),
                ),
        )
        .into_any_element()
}
