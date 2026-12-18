//! 设置页单账号全量实时编辑抽屉：
//! - 完整开放微签短别名、卡片主标题、套餐档位标签、副标题/备注、单账号独立刷新间隔、身份色标、服务商、Kettu 实例键、API Key（掩码切换）、自定义端点与代理；
//! - 所有显示字段打字 0ms 原地刷新微签栏与主面板且永不丢字。

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{AccountConfig, MULTI_INSTANCE_PALETTE, ProviderKind, ProxyMode};
use crate::ui::theme;

use super::settings_view::SettingsView;
use super::{
    render_labeled_input as render_field, render_masked_labeled_input as render_masked_field,
    render_option_chip as render_chip,
};

pub(super) fn render_account_detail_body(
    view: &SettingsView,
    idx: usize,
    account: &AccountConfig,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let active_accent = account.accent_color.clone();
    let active_proxy = account.proxy_mode;
    let active_provider = account.provider;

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
                        render_chip(
                            "settings-provider-pick",
                            idx * 32 + kind_idx,
                            kind.filter_label(),
                            active_provider == kind,
                            cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.mutate_config_and_refresh(cx, |cfg| {
                                        if let Some(item) = cfg.accounts.get_mut(idx) {
                                            item.provider = kind;
                                        }
                                    });
                                });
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
                        .child(render_field("短别名", &view.alias_input))
                        .child(render_field("主标题", &view.custom_title_input))
                        .child(render_field("档位标签", &view.tier_override_input))
                        .child(render_field("副标题", &view.subtitle_override_input)),
                ),
        )
        // 3. 身份色标与单账号独立刷新间隔
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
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
                                let border = if selected {
                                    theme::text_primary()
                                } else {
                                    theme::border_stroke()
                                };
                                div()
                                    .id(("settings-swatch", idx * 16 + color_idx))
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(theme::parse_hex_color(hex))
                                    .border_1()
                                    .border_color(border)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.store.update(cx, |s, cx| {
                                            if let Some(item) = s.config.accounts.get_mut(idx) {
                                                item.accent_color = Some(hex.to_string());
                                            }
                                            s.sync_quotas_metadata_from_config(None, cx);
                                        });
                                    }))
                            },
                        ))
                        .child(render_chip(
                            "settings-swatch-reset",
                            idx,
                            "默认",
                            active_accent.is_none(),
                            cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |s, cx| {
                                    if let Some(item) = s.config.accounts.get_mut(idx) {
                                        item.accent_color = None;
                                    }
                                    s.sync_quotas_metadata_from_config(None, cx);
                                });
                            }),
                        )),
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
        // 4. 数据源凭据与代理组（2×2 网格）
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .pt(px(4.0))
                .border_t_1()
                .border_color(theme::border_stroke())
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child("连接与代理"),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(px(8.0))
                        .child(render_field("Kettu 实例键", &view.instance_key_input))
                        .child(render_masked_field("API Key", &view.api_key_input))
                        .child(render_field("自定义端点", &view.endpoint_input))
                        .child(
                            div()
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
                                            .map(
                                                |(mode_idx, (mode, label))| {
                                                    render_chip(
                                                        "settings-acc-proxy",
                                                        idx * 8 + mode_idx,
                                                        label,
                                                        active_proxy == mode,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.store.update(cx, |s, cx| {
                                                                s.mutate_config_and_refresh(
                                                                    cx,
                                                                    |cfg| {
                                                                        if let Some(item) = cfg
                                                                            .accounts
                                                                            .get_mut(idx)
                                                                        {
                                                                            item.proxy_mode = mode;
                                                                        }
                                                                    },
                                                                );
                                                            });
                                                        }),
                                                    )
                                                },
                                            ),
                                        ),
                                ),
                        ),
                ),
        )
        .when(active_proxy == Some(ProxyMode::Custom), |container| {
            container.child(render_field("自定义代理地址", &view.proxy_url_input))
        })
        .child(
            div().w_full().pt(px(2.0)).flex().justify_end().child(
                Button::new(("settings-save-account-btn", idx))
                    .primary()
                    .xsmall()
                    .label("立即测试并刷新")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.flush_selected_account_inputs(true, cx);
                    })),
            ),
        )
        .into_any_element()
}
