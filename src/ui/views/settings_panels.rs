//! 设置页「网络与刷新」子视图与通用卡片行组件（即点即生效）。

use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::*;

use crate::data::model::{CategoryPolicy, PanelMaterial, ProxyMode};
use crate::ui::theme;

use super::settings_view::SettingsView;
use super::{render_option_chip as render_chip, render_title_subtitle};

pub(super) fn section_label(title: &'static str) -> impl IntoElement {
    div()
        .pl(px(2.0))
        .pt(px(2.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(title)
}

pub(super) fn setting_divider() -> impl IntoElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(theme::subtle_gradient_divider())
}

pub(super) fn card_box(material: PanelMaterial, opacity_pct: u8) -> Div {
    div()
        .relative()
        .overflow_hidden()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(theme::CARD_RADIUS_PX))
        .bg(theme::card_surface_gradient(material, opacity_pct))
        .border_1()
        .border_color(theme::card_border_for_material(
            material,
            opacity_pct,
            false,
        ))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(1.0))
                .bg(theme::specular_top_highlight(opacity_pct)),
        )
}

pub(super) fn setting_row(label: &'static str, right: impl IntoElement) -> impl IntoElement {
    div()
        .min_h(px(28.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(12.5))
                .font_weight(FontWeight::NORMAL)
                .text_color(theme::text_primary())
                .child(label),
        )
        .child(div().min_w_0().child(right))
}

pub(super) fn setting_row_desc(
    title: &'static str,
    desc: &'static str,
    right: impl IntoElement,
) -> impl IntoElement {
    div()
        .min_h(px(34.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(render_title_subtitle(title, desc))
        .child(div().flex_shrink_0().child(right))
}

pub(super) fn render_network_section(
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (material, opacity_pct, kettu_proxy, poll_secs, notifications, defaults) = {
        let s = view.store.read(cx);
        (
            s.config.appearance.material,
            s.config.appearance.backdrop_opacity_pct,
            s.detected_kettu_proxy.clone(),
            s.config.appearance.auto_poll_secs,
            s.config.appearance.quota_notifications,
            s.config.defaults.clone(),
        )
    };

    let proxy_banner = div()
        .relative()
        .overflow_hidden()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(theme::CARD_RADIUS_PX))
        .bg(theme::card_surface_gradient(material, opacity_pct))
        .border_1()
        .border_color(theme::card_border_for_material(
            material,
            opacity_pct,
            false,
        ))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(1.0))
                .bg(theme::specular_top_highlight(opacity_pct)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(if kettu_proxy.is_some() {
                            theme::status_healthy()
                        } else {
                            theme::text_muted()
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.5))
                        .text_color(theme::text_secondary())
                        .child(match kettu_proxy {
                            Some(url) => format!(
                                "Kettu 代理：{}",
                                crate::data::updater::redact_url_for_display(&url)
                            ),
                            None => "未检测到 Kettu 代理，将使用系统代理或环境变量".to_string(),
                        }),
                ),
        );

    let poll_chips = div().flex().gap(px(4.0)).children(
        [
            (30u64, "30 秒"),
            (60, "60 秒"),
            (120, "2 分钟"),
            (300, "5 分钟"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (secs, label))| {
            render_chip(
                "settings-poll-secs",
                idx,
                label,
                poll_secs == secs,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_appearance(cx, |app| app.auto_poll_secs = secs);
                    });
                }),
            )
        }),
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(proxy_banner)
        .child(section_label("同步与通知"))
        .child(
            card_box(material, opacity_pct)
                .child(setting_row("自动同步周期", poll_chips))
                .child(setting_divider())
                .child(setting_row_desc(
                    "配额桌面通知",
                    "低余量预警与重置提醒",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("settings-test-toast")
                                .ghost()
                                .xsmall()
                                .label("测试通知")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    crate::platform::system_integration::send_test_notification();
                                    this.show_toast("✓ 已发送测试通知", cx);
                                })),
                        )
                        .child(
                            Switch::new("settings-quota-toast")
                                .checked(notifications)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    let val = *checked;
                                    this.store.update(cx, |s, cx| {
                                        s.mutate_appearance(cx, |app| {
                                            app.quota_notifications = val
                                        });
                                    });
                                })),
                        ),
                )),
        )
        .child(section_label("分类策略"))
        .child(render_policy_card(
            "settings-policy-sub",
            "海外订阅",
            "Codex · Antigravity · Claude · OpenCode",
            &defaults.overseas_subscription,
            &view.sub_mins_input,
            material,
            opacity_pct,
            |cfg, mode| cfg.defaults.overseas_subscription.proxy_mode = mode,
            cx,
        ))
        .child(render_policy_card(
            "settings-policy-cn",
            "国内 API",
            "智谱 · Kimi · MiniMax",
            &defaults.cn_api_plan,
            &view.cn_mins_input,
            material,
            opacity_pct,
            |cfg, mode| cfg.defaults.cn_api_plan.proxy_mode = mode,
            cx,
        ))
        .child(render_policy_card(
            "settings-policy-global",
            "海外 API",
            "Z.ai · Kimi Global · MiniMax Global",
            &defaults.global_api_plan,
            &view.global_mins_input,
            material,
            opacity_pct,
            |cfg, mode| cfg.defaults.global_api_plan.proxy_mode = mode,
            cx,
        ))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_policy_card(
    id_prefix: &'static str,
    title: &'static str,
    subtitle: &'static str,
    policy: &CategoryPolicy,
    mins_input: &Entity<InputState>,
    material: PanelMaterial,
    opacity_pct: u8,
    on_proxy: impl Fn(&mut crate::data::model::AppConfig, ProxyMode) + Clone + 'static,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    card_box(material, opacity_pct)
        .child(render_title_subtitle(title, subtitle))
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
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme::text_secondary())
                                .child("间隔（分）"),
                        )
                        .child(div().w(px(58.0)).child(Input::new(mins_input).xsmall())),
                )
                .child(
                    div().flex().gap(px(4.0)).children(
                        [
                            (ProxyMode::Direct, "直连"),
                            (ProxyMode::System, "系统/Kettu"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (mode, label))| {
                            let update_proxy = on_proxy.clone();
                            render_chip(
                                id_prefix,
                                idx,
                                label,
                                policy.proxy_mode == mode,
                                cx.listener(move |this, _, _, cx| {
                                    let updater = update_proxy.clone();
                                    this.store.update(cx, |s, cx| {
                                        s.mutate_config_and_refresh(cx, |cfg| updater(cfg, mode));
                                    });
                                }),
                            )
                        }),
                    ),
                ),
        )
}
