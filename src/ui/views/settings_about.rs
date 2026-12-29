//! 设置页「关于与更新」子视图：
//! - 支持应用内即时检测 GitHub 最新正式版、代理策略切换（系统/Kettu / 直连 / 自定义代理）；
//! - 发现新版本时内嵌更新摘要与一键代理下载升级（自动区分安装版 / 便携版并强制 SHA-256 校验）。

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::ProxyMode;
use crate::data::updater::{
    APP_VERSION, RELEASES_URL, REPO_URL, UpdateStatus, redact_url_for_display,
};
use crate::platform::system_integration::{open_external_url, open_folder_in_explorer};
use crate::ui::format::format_local_clock;
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_app_brand_icon;

use super::render_option_chip as render_chip;
use super::settings_panels::{
    card_box, section_label, setting_divider, setting_row, setting_row_desc,
};
use super::settings_view::{SettingsView, is_valid_proxy_url};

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

fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn render_about_info_row(
    title: &'static str,
    subtitle: String,
    right: AnyElement,
) -> impl IntoElement {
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
                        .font_features(theme::tabular_nums())
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child(subtitle),
                ),
        )
        .child(div().flex_shrink_0().child(right))
}

pub(super) fn render_about_section(
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (
        material,
        opacity_pct,
        install_kind,
        update_status,
        auto_check,
        proxy_mode,
        skipped_version,
        resolved_proxy,
    ) = {
        let s = view.store.read(cx);
        let app = &s.config.appearance;
        let upd = &s.config.update;
        (
            app.material,
            app.backdrop_opacity_pct,
            s.install_kind,
            s.update_status.clone(),
            upd.auto_check,
            upd.proxy_mode,
            upd.skipped_version.clone(),
            s.resolved_update_proxy_preview(),
        )
    };

    let arch_label = platform_arch_label();
    let kind_label = install_kind.label();
    let version_summary = format!("v{APP_VERSION} · {arch_label} · {kind_label}");
    let clipboard_summary = format!("RingPulse v{APP_VERSION} ({arch_label}, {kind_label})");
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
                            .gap(px(6.0))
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
                                    .font_features(theme::tabular_nums())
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
                                    .child(kind_label),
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

    let (status_desc, status_color, check_actions) =
        build_update_status_row(&update_status, &skipped_version, cx);
    let update_detail_banner = build_update_detail_banner(&update_status, &skipped_version, cx);

    let proxy_channel_text = match &resolved_proxy {
        Some(url) => format!("当前更新通道：代理 {}", redact_url_for_display(url)),
        None => match proxy_mode {
            ProxyMode::Custom => "自定义代理未填写，将按直连请求".to_string(),
            ProxyMode::Direct => "当前更新通道：直连 GitHub".to_string(),
            ProxyMode::System => "未检测到 Kettu / 系统代理，将尝试直连 GitHub".to_string(),
        },
    };
    let proxy_chips = div().flex().gap(px(4.0)).children(
        [
            (ProxyMode::System, "系统/Kettu"),
            (ProxyMode::Direct, "直连"),
            (ProxyMode::Custom, "自定义"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (mode, label))| {
            render_chip(
                "about-update-proxy",
                idx,
                label,
                proxy_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_update_config(cx, |upd| upd.proxy_mode = mode);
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
        .child(hero_card)
        .child(section_label("版本与更新"))
        .child(
            card_box(material, opacity_pct)
                .child(render_about_info_row(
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
                .child(
                    div()
                        .min_h(px(34.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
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
                                        .text_color(theme::text_primary())
                                        .child("应用内检查更新"),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .font_features(theme::tabular_nums())
                                        .text_size(px(10.8))
                                        .text_color(status_color)
                                        .child(status_desc),
                                ),
                        )
                        .child(div().flex_shrink_0().child(check_actions)),
                )
                .when_some(update_detail_banner, |card, banner| card.child(banner))
                .child(setting_divider())
                .child(setting_row_desc(
                    "启动时静默检查更新",
                    "每 24 小时后台检测一次 GitHub 最新正式版",
                    Switch::new("about-auto-check")
                        .checked(auto_check)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.store.update(cx, |s, cx| {
                                s.mutate_update_config(cx, |upd| upd.auto_check = val);
                            });
                        })),
                ))
                .child(setting_divider())
                .child(setting_row("更新代理策略", proxy_chips))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(6.0))
                                .h(px(6.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(if resolved_proxy.is_some() {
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
                                .font_family(theme::FONT_MONO)
                                .text_size(px(10.5))
                                .text_color(theme::text_muted())
                                .child(proxy_channel_text),
                        ),
                )
                .when(proxy_mode == ProxyMode::Custom, |card| {
                    let proxy_val = view.update_proxy_url_input.read(cx).value().to_string();
                    let invalid = !is_valid_proxy_url(&proxy_val);
                    card.child(
                        div()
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
                                            .flex_shrink_0()
                                            .text_size(px(11.5))
                                            .text_color(theme::text_secondary())
                                            .child("代理地址"),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&view.update_proxy_url_input).xsmall(),
                                        ),
                                    ),
                            )
                            .when(invalid, |col| {
                                col.child(
                                    div()
                                        .pl(px(56.0))
                                        .text_size(px(10.0))
                                        .text_color(theme::status_warning())
                                        .child(
                                            "需以 http://、https://、socks5:// 或 socks5h:// 开头",
                                        ),
                                )
                            }),
                    )
                })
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
                .child(render_about_info_row(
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
                .child(render_about_info_row(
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

fn build_update_status_row(
    status: &UpdateStatus,
    skipped_version: &Option<String>,
    cx: &mut Context<SettingsView>,
) -> (String, Hsla, AnyElement) {
    let releases_btn = Button::new("about-open-releases")
        .ghost()
        .xsmall()
        .icon(IconName::ExternalLink)
        .tooltip("在浏览器中打开 GitHub Releases")
        .label("Releases")
        .on_click(cx.listener(|this, _, _, cx| {
            open_external_url(RELEASES_URL);
            this.show_toast("✓ 已在浏览器中打开发布页", cx);
        }));

    let check_action_row = |id: &'static str,
                            label: Option<&'static str>,
                            tooltip: Option<&'static str>,
                            releases_btn: Button,
                            cx: &mut Context<SettingsView>|
     -> AnyElement {
        let mut btn = Button::new(id)
            .ghost()
            .xsmall()
            .icon(IconName::RefreshCw)
            .on_click(cx.listener(|this, _, _, cx| {
                this.flush_update_proxy_input(cx);
                this.store
                    .update(cx, |s, cx| s.trigger_update_check(true, cx));
            }));
        if let Some(text) = label {
            btn = btn.label(text);
        }
        if let Some(tip) = tooltip {
            btn = btn.tooltip(tip);
        }
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(btn)
            .child(releases_btn)
            .into_any_element()
    };

    match status {
        UpdateStatus::Idle => (
            "点击检测 GitHub 最新正式版，支持代理加速下载".to_string(),
            theme::text_muted(),
            check_action_row(
                "about-check-update",
                Some("检查更新"),
                None,
                releases_btn,
                cx,
            ),
        ),
        UpdateStatus::Checking => (
            "正在连接 GitHub Releases 检测最新版本...".to_string(),
            theme::accent_blue_text(),
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(3.0))
                        .text_size(px(11.0))
                        .text_color(theme::accent_blue_text())
                        .child("检测中..."),
                )
                .child(releases_btn)
                .into_any_element(),
        ),
        UpdateStatus::UpToDate {
            latest,
            checked_at,
            via_proxy,
        } => {
            let route = if via_proxy.is_some() {
                "代理"
            } else {
                "直连"
            };
            (
                format!(
                    "✓ 已是最新版本 v{latest} · {} 检测（{route}）",
                    format_local_clock(*checked_at)
                ),
                theme::status_healthy_text(),
                check_action_row(
                    "about-recheck-update",
                    Some("重新检测"),
                    None,
                    releases_btn,
                    cx,
                ),
            )
        }
        UpdateStatus::Available { release, via_proxy } => {
            let route = if via_proxy.is_some() {
                "代理"
            } else {
                "直连"
            };
            let skipped_tag = if skipped_version.as_deref() == Some(release.version.as_str()) {
                "（已跳过提醒）"
            } else {
                ""
            };
            (
                format!("发现新版本 v{}（{route}）{skipped_tag}", release.version),
                theme::accent_blue_text(),
                check_action_row(
                    "about-recheck-available",
                    None,
                    Some("重新检测"),
                    releases_btn,
                    cx,
                ),
            )
        }
        UpdateStatus::Downloading {
            version,
            downloaded_bytes,
            total_bytes,
            stage,
        } => {
            let progress_desc = match total_bytes {
                Some(total) if *total > 0 => {
                    let pct = ((*downloaded_bytes as f64 / *total as f64) * 100.0).min(100.0);
                    format!(
                        "{stage} v{version} · {} / {} ({pct:.0}%)",
                        format_mb(*downloaded_bytes),
                        format_mb(*total)
                    )
                }
                _ => format!("{stage} v{version} · {}", format_mb(*downloaded_bytes)),
            };
            let is_cancelling = *stage == "正在取消…";
            (
                progress_desc,
                theme::accent_blue_text(),
                Button::new("about-cancel-download")
                    .ghost()
                    .xsmall()
                    .disabled(is_cancelling)
                    .icon(IconName::Close)
                    .label(if is_cancelling {
                        "取消中…"
                    } else {
                        "取消"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, |s, cx| s.cancel_update_download(cx));
                    }))
                    .into_any_element(),
            )
        }
        UpdateStatus::Installing { version } => (
            format!("SHA-256 校验通过，正在启动 v{version} 升级程序..."),
            theme::status_healthy_text(),
            div().into_any_element(),
        ),
        UpdateStatus::Error { message } => (
            message.clone(),
            theme::status_exhausted_text(),
            check_action_row("about-retry-update", Some("重试"), None, releases_btn, cx),
        ),
    }
}

fn build_update_detail_banner(
    status: &UpdateStatus,
    skipped_version: &Option<String>,
    cx: &mut Context<SettingsView>,
) -> Option<AnyElement> {
    match status {
        UpdateStatus::Available { release, .. } => {
            let release_url = release.html_url.clone();
            let is_skipped = skipped_version.as_deref() == Some(release.version.as_str());
            let notes = if release.notes_summary.is_empty() {
                "已包含安装包、便携版与 SHA-256 校验文件，支持代理一键下载升级。".to_string()
            } else {
                release.notes_summary.clone()
            };
            Some(
                div()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(theme::CONTROL_RADIUS_PX))
                    .bg(theme::accent_blue().opacity(0.08))
                    .border_1()
                    .border_color(theme::accent_blue().opacity(0.32))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_secondary())
                            .child(notes),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Button::new("about-start-upgrade")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::ArrowDown)
                                            .label(format!("立即升级 v{}", release.version))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.flush_update_proxy_input(cx);
                                                this.store.update(cx, |s, cx| {
                                                    s.start_update_download(cx)
                                                });
                                            })),
                                    )
                                    .child(
                                        Button::new("about-view-changelog")
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::ExternalLink)
                                            .label("完整日志")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                open_external_url(release_url.clone());
                                                this.show_toast("✓ 已打开更新日志", cx);
                                            })),
                                    ),
                            )
                            .when(!is_skipped, |row| {
                                row.child(
                                    Button::new("about-skip-version")
                                        .ghost()
                                        .xsmall()
                                        .label("跳过此版本")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.store
                                                .update(cx, |s, cx| s.skip_available_update(cx));
                                            this.show_toast("已跳过该版本提醒", cx);
                                        })),
                                )
                            }),
                    )
                    .into_any_element(),
            )
        }
        UpdateStatus::Downloading {
            downloaded_bytes,
            total_bytes,
            ..
        } => {
            let ratio = match total_bytes {
                Some(total) if *total > 0 => {
                    (*downloaded_bytes as f32 / *total as f32).clamp(0.02, 1.0)
                }
                _ => 0.15,
            };
            Some(
                div()
                    .w_full()
                    .h(px(5.0))
                    .rounded_full()
                    .bg(theme::subtle_control_bg())
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(ratio))
                            .rounded_full()
                            .bg(theme::accent_blue()),
                    )
                    .into_any_element(),
            )
        }
        _ => None,
    }
}
