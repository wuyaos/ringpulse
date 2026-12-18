//! 设置页「网络与刷新」与「关于」子视图及通用卡片行组件（即点即生效）。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::*;

use crate::data::model::{CategoryPolicy, PanelMaterial, ProxyMode};
use crate::platform::system_integration::{open_external_url, open_folder_in_explorer};
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_app_brand_icon;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO_URL: &str = "https://github.com/wuyaos/ringpulse";
const RELEASES_URL: &str = "https://github.com/wuyaos/ringpulse/releases";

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
    div().w_full().h(px(1.0)).bg(theme::border_stroke())
}

pub(super) fn card_box(material: PanelMaterial, opacity_pct: u8) -> Div {
    div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(theme::CARD_RADIUS_PX))
        .bg(theme::card_surface(material, opacity_pct))
        .border_1()
        .border_color(theme::card_border_for_material(
            material,
            opacity_pct,
            false,
        ))
        .flex()
        .flex_col()
        .gap(px(8.0))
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
        .child(right)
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

    let proxy_banner =
        div()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(theme::CARD_RADIUS_PX))
            .bg(theme::card_surface(material, opacity_pct))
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
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(
                        if kettu_proxy.is_some() {
                            theme::status_healthy()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme::text_secondary())
                            .child(match kettu_proxy {
                                Some(url) => format!("Kettu 代理：{url}"),
                                None => "未检测到 Kettu 代理，将使用系统环境变量".to_string(),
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

fn platform_arch_label() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "Windows x64",
        "aarch64" => "Windows ARM64",
        other => other,
    }
}

fn compact_path_display(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.strip_prefix(r"\\?\").unwrap_or(&text);
    trimmed.to_string()
}

pub(super) fn render_about_section(
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (material, opacity_pct) = {
        let app = &view.store.read(cx).config.appearance;
        (app.material, app.backdrop_opacity_pct)
    };
    let arch_label = platform_arch_label();
    let version_summary = format!("v{APP_VERSION} · {arch_label}");
    let clipboard_summary = format!("RingPulse v{APP_VERSION} ({arch_label})");
    let config_dir = view.config_dir.clone();
    let config_dir_text = compact_path_display(&config_dir);
    let exe_dir = view.exe_dir.clone();
    let exe_dir_text = exe_dir
        .as_deref()
        .map(compact_path_display)
        .unwrap_or_else(|| "未知路径".to_string());

    let hero_card = card_box(material, opacity_pct).child(
        div()
            .py(px(4.0))
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(
                div()
                    .w(px(50.0))
                    .h(px(50.0))
                    .rounded(px(12.0))
                    .bg(theme::subtle_control_bg())
                    .border_1()
                    .border_color(theme::border_stroke())
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(render_app_brand_icon(34.0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(15.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_primary())
                                    .child("RingPulse"),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(theme::accent_blue().opacity(0.16))
                                    .border_1()
                                    .border_color(theme::accent_blue().opacity(0.38))
                                    .font_family(theme::FONT_MONO)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::accent_blue_text())
                                    .child(format!("v{APP_VERSION}")),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(theme::subtle_control_bg())
                                    .border_1()
                                    .border_color(theme::border_stroke())
                                    .text_size(px(10.0))
                                    .text_color(theme::text_muted())
                                    .child("MIT"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme::text_secondary())
                            .child("Windows 11 原生 AI Coding Plan 周期额度监控"),
                    )
                    .child(
                        div()
                            .font_family(theme::FONT_MONO)
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child(format!("Rust · GPUI · WinUI 3 Fluent · {arch_label}")),
                    ),
            ),
    );

    let about_info_row = |title: &'static str, subtitle: String, right: AnyElement| {
        div()
            .min_h(px(34.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.5))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme::text_primary())
                            .child(title),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(theme::FONT_MONO)
                            .text_size(px(10.5))
                            .text_color(theme::text_muted())
                            .child(subtitle),
                    ),
            )
            .child(div().flex_shrink_0().child(right))
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(hero_card)
        .child(section_label("版本与更新"))
        .child(
            card_box(material, opacity_pct)
                .child(about_info_row(
                    "当前版本",
                    version_summary,
                    Button::new("about-copy-version")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Copy)
                        .label("复制")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                clipboard_summary.clone(),
                            ));
                            this.show_toast("✓ 已复制版本信息", cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_divider())
                .child(setting_row_desc(
                    "检查更新",
                    "前往 GitHub Releases 查看更新日志与安装包",
                    Button::new("about-open-releases")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ExternalLink)
                        .label("Releases")
                        .on_click(cx.listener(|this, _, _, cx| {
                            open_external_url(RELEASES_URL);
                            this.show_toast("✓ 已在浏览器中打开发布页", cx);
                        })),
                ))
                .child(setting_divider())
                .child(setting_row_desc(
                    "开源仓库",
                    "github.com/wuyaos/ringpulse",
                    Button::new("about-open-repo")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Github)
                        .label("GitHub")
                        .on_click(cx.listener(|this, _, _, cx| {
                            open_external_url(REPO_URL);
                            this.show_toast("✓ 已打开项目仓库", cx);
                        })),
                )),
        )
        .child(section_label("本机目录"))
        .child(
            card_box(material, opacity_pct)
                .child(about_info_row(
                    "配置文件目录",
                    config_dir_text,
                    Button::new("about-open-config-dir")
                        .ghost()
                        .xsmall()
                        .icon(IconName::FolderOpen)
                        .label("打开目录")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            open_folder_in_explorer(config_dir.clone());
                            this.show_toast("✓ 已打开配置目录", cx);
                        }))
                        .into_any_element(),
                ))
                .child(setting_divider())
                .child(about_info_row(
                    "程序运行目录",
                    exe_dir_text,
                    Button::new("about-open-exe-dir")
                        .ghost()
                        .xsmall()
                        .icon(IconName::FolderOpen)
                        .label("打开位置")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(dir) = exe_dir.clone() {
                                open_folder_in_explorer(dir);
                                this.show_toast("✓ 已打开程序目录", cx);
                            }
                        }))
                        .into_any_element(),
                )),
        )
        .into_any_element()
}
