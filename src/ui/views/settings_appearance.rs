//! 设置页「外观与停靠」子视图（磨砂透明度滑块 + 四边直选 + 双倒计时零截断 + 即时生效）：
//! - 所有材质、磨砂不透明度滑块、四边停靠、微签栏尺寸、倒计时显示、视角与自动隐藏均点击/拖动即刻生效。

use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{
    AgyPoolView, CenterPctMode, DockSide, EdgeCountdownMode, EdgeDockSize, MotionMode,
    PanelMaterial, ProviderKind, ViewMode, WindowMode,
};
use crate::ui::theme;

use super::render_option_chip as render_chip;
use super::settings_panels::{
    card_box, section_label, setting_divider, setting_row, setting_row_desc,
};
use super::settings_view::SettingsView;

const PANEL_TOP_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/></svg>"#;
const FLOATING_WINDOW_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="18" height="14" x="3" y="5" rx="2"/><path d="M3 10h18"/></svg>"#;

pub(super) fn render_appearance_section(
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (appearance, has_antigravity_account) = {
        let cfg = &view.store.read(cx).config;
        (
            cfg.appearance.clone(),
            cfg.accounts
                .iter()
                .any(|acc| acc.provider == ProviderKind::Antigravity),
        )
    };
    let material = appearance.material;
    let opacity_pct = appearance.backdrop_opacity_pct;
    let is_solid = material == PanelMaterial::Solid;
    let is_edge_dock = appearance.window_mode == WindowMode::EdgeDock;

    let materials = [
        (PanelMaterial::Acrylic, "亚克力", "中性磨砂（推荐）"),
        (PanelMaterial::MicaAlt, "深云母", "沉稳深色雾面"),
        (PanelMaterial::Mica, "轻玻璃", "高透轻盈通透"),
        (PanelMaterial::Solid, "纯色", "不透明深底"),
    ];

    let preview_opacity = opacity_pct.max(48);
    let material_cards =
        div()
            .grid()
            .grid_cols(2)
            .gap(px(8.0))
            .children(
                materials
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (mat, name, desc))| {
                        let active = appearance.material == mat;
                        let (tile_bg, tile_border, title_color) = if active {
                            (
                                theme::accent_blue_soft(),
                                theme::accent_blue_border(),
                                theme::accent_blue_text(),
                            )
                        } else {
                            (
                                theme::subtle_control_bg(),
                                theme::border_stroke(),
                                theme::text_primary(),
                            )
                        };
                        let mat_opacity = if mat == PanelMaterial::Solid {
                            100
                        } else {
                            preview_opacity
                        };
                        let mini_preview = div()
                            .relative()
                            .w(px(32.0))
                            .h(px(22.0))
                            .flex_shrink_0()
                            .rounded(px(4.0))
                            .overflow_hidden()
                            .bg(theme::window_root_surface(mat, mat_opacity))
                            .border_1()
                            .border_color(theme::edge_dock_border(mat, mat_opacity))
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .bg(theme::card_surface_gradient(mat, mat_opacity)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(0.0))
                                    .left(px(0.0))
                                    .right(px(0.0))
                                    .h(px(1.0))
                                    .bg(theme::specular_top_highlight(mat_opacity)),
                            )
                            .child(
                                div()
                                    .relative()
                                    .size_full()
                                    .px(px(4.0))
                                    .py(px(4.5))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(3.5))
                                            .rounded_full()
                                            .bg(theme::bar_track_surface(mat))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(0.76))
                                                    .rounded_full()
                                                    .bg(theme::accent_blue()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(3.5))
                                            .rounded_full()
                                            .bg(theme::bar_track_surface(mat))
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(0.48))
                                                    .rounded_full()
                                                    .bg(theme::status_healthy()),
                                            ),
                                    ),
                            );

                        div()
                            .id(("settings-material", idx))
                            .relative()
                            .p(px(9.0))
                            .rounded(px(theme::CONTROL_RADIUS_PX))
                            .cursor_pointer()
                            .bg(tile_bg)
                            .border_1()
                            .border_color(tile_border)
                            .when(!active, |card| {
                                card.hover(|style| {
                                    style
                                        .bg(theme::subtle_control_hover())
                                        .border_color(theme::border_stroke_hover())
                                })
                            })
                            .flex()
                            .items_center()
                            .gap(px(9.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.mutate_appearance(cx, |app| app.material = mat);
                                });
                            }))
                            .child(mini_preview)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(title_color)
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(theme::text_muted())
                                            .child(desc),
                                    ),
                            )
                            .when(active, |card| {
                                card.child(
                                    div()
                                        .absolute()
                                        .top(px(5.0))
                                        .right(px(5.0))
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .rounded_full()
                                        .bg(theme::accent_blue().opacity(0.22))
                                        .border_1()
                                        .border_color(theme::accent_blue_border())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            Icon::new(IconName::Check)
                                                .xsmall()
                                                .text_color(theme::accent_blue_text()),
                                        ),
                                )
                            })
                    }),
            );

    let opacity_presets = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(4.0))
        .children(
            [(0u8, "0%"), (30, "30%"), (72, "72%"), (90, "90%")]
                .into_iter()
                .enumerate()
                .map(|(idx, (pct, label))| {
                    render_chip(
                        "settings-opacity-preset",
                        idx,
                        label,
                        !is_solid && opacity_pct == pct,
                        cx.listener(move |this, _, window, cx| {
                            this.store.update(cx, |s, cx| {
                                s.mutate_appearance(cx, |app| {
                                    if app.material == PanelMaterial::Solid {
                                        app.material = PanelMaterial::Acrylic;
                                    }
                                    app.backdrop_opacity_pct = pct;
                                });
                            });
                            this.opacity_slider
                                .update(cx, |slider, cx| slider.set_value(pct as f32, window, cx));
                        }),
                    )
                }),
        );

    let opacity_control = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .pt(px(4.0))
        .border_t_1()
        .border_color(theme::border_stroke())
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(if is_solid {
                            theme::text_disabled()
                        } else {
                            theme::text_primary()
                        })
                        .child(if is_solid {
                            "背景浓度（纯色模式不可调）"
                        } else {
                            "背景浓度"
                        }),
                )
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .font_features(theme::tabular_nums())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if is_solid {
                            theme::text_disabled()
                        } else {
                            theme::accent_blue_text()
                        })
                        .child(if is_solid {
                            "100%".to_string()
                        } else if opacity_pct == 0 {
                            "0% 全透".to_string()
                        } else {
                            format!("{opacity_pct}%")
                        }),
                ),
        )
        .child(
            div().w_full().px(px(2.0)).child(
                Slider::new(&view.opacity_slider)
                    .horizontal()
                    .disabled(is_solid),
            ),
        )
        .when(!is_solid, |col| col.child(opacity_presets));

    let dock_chips = div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(4.0))
        .children(
            [
                (
                    WindowMode::FloatingPanel,
                    DockSide::Right,
                    None,
                    Some(FLOATING_WINDOW_SVG),
                    "主面板",
                ),
                (
                    WindowMode::EdgeDock,
                    DockSide::Left,
                    Some(IconName::PanelLeft),
                    None,
                    "左",
                ),
                (
                    WindowMode::EdgeDock,
                    DockSide::Right,
                    Some(IconName::PanelRight),
                    None,
                    "右",
                ),
                (
                    WindowMode::EdgeDock,
                    DockSide::Top,
                    None,
                    Some(PANEL_TOP_SVG),
                    "上",
                ),
                (
                    WindowMode::EdgeDock,
                    DockSide::Bottom,
                    Some(IconName::PanelBottom),
                    None,
                    "下",
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(idx, (mode, side, icon_opt, svg_opt, label))| {
                let active = appearance.window_mode == mode
                    && (mode == WindowMode::FloatingPanel || appearance.dock_side == side);
                let (background, border, text_color) = if active {
                    (
                        theme::accent_blue_soft(),
                        theme::accent_blue_border(),
                        theme::accent_blue_text(),
                    )
                } else {
                    (
                        theme::subtle_control_bg(),
                        theme::border_stroke(),
                        theme::text_secondary(),
                    )
                };
                let icon_el = match (icon_opt, svg_opt) {
                    (Some(name), _) => Icon::new(name).xsmall().text_color(text_color),
                    (None, Some(svg)) => Icon::default().data(svg).xsmall().text_color(text_color),
                    (None, None) => Icon::default()
                        .data(PANEL_TOP_SVG)
                        .xsmall()
                        .text_color(text_color),
                };
                div()
                    .id(("settings-dock-mode", idx))
                    .px(px(8.0))
                    .py(px(3.5))
                    .rounded(px(theme::CONTROL_RADIUS_PX))
                    .cursor_pointer()
                    .border_1()
                    .bg(background)
                    .border_color(border)
                    .hover(move |style| {
                        if active {
                            style
                        } else {
                            style.border_color(theme::border_stroke_hover())
                        }
                    })
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(text_color)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| {
                                app.window_mode = mode;
                                if mode == WindowMode::EdgeDock {
                                    app.dock_side = side;
                                }
                            });
                        });
                    }))
                    .child(icon_el)
                    .child(label)
            }),
        );

    let size_chips = appearance_chips(
        "settings-dock-size",
        &[
            (EdgeDockSize::Compact, "紧凑 S"),
            (EdgeDockSize::Standard, "标准 M"),
            (EdgeDockSize::Large, "舒展 L"),
        ],
        appearance.dock_size,
        false,
        |app, val| app.dock_size = val,
        cx,
    );
    let countdown_chips = appearance_chips(
        "settings-countdown-mode",
        &[
            (EdgeCountdownMode::DualStacked, "双行"),
            (EdgeCountdownMode::DualInline, "单行"),
            (EdgeCountdownMode::SingleFocus, "主焦点"),
        ],
        appearance.edge_countdown_mode,
        false,
        |app, val| app.edge_countdown_mode = val,
        cx,
    );
    let agy_pool_chips = appearance_chips(
        "settings-agy-pool",
        &[
            (AgyPoolView::Claude, "Claude"),
            (AgyPoolView::Gemini, "Gemini"),
        ],
        appearance.agy_pool_view,
        false,
        |app, val| app.agy_pool_view = val,
        cx,
    );
    let view_chips = appearance_chips(
        "settings-view-mode",
        &[(ViewMode::Remaining, "剩余"), (ViewMode::Used, "已用")],
        appearance.view_mode,
        false,
        |app, val| app.view_mode = val,
        cx,
    );
    let center_chips = appearance_chips(
        "settings-center-mode",
        &[
            (CenterPctMode::Bottleneck, "最低"),
            (CenterPctMode::ShortCycle, "5h"),
            (CenterPctMode::LongCycle, "7d"),
        ],
        appearance.center_pct_mode,
        false,
        |app, val| app.center_pct_mode = val,
        cx,
    );
    let motion_chips = appearance_chips(
        "settings-motion-mode",
        &[
            (MotionMode::Fluent, "流畅"),
            (MotionMode::Spring, "弹簧"),
            (MotionMode::Crisp, "疾速"),
            (MotionMode::Off, "关闭"),
        ],
        appearance.motion_mode,
        true,
        |app, val| app.motion_mode = val,
        cx,
    );
    let autohide_delay_chips = appearance_chips(
        "settings-autohide-delay",
        &[(300u64, "300ms"), (600, "600ms"), (1000, "1.0s")],
        appearance.edge_autohide_delay_ms,
        false,
        |app, val| app.edge_autohide_delay_ms = val,
        cx,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(section_label("材质与通透度"))
        .child(
            card_box(material, opacity_pct)
                .child(material_cards)
                .child(opacity_control),
        )
        .child(section_label("贴边与显示"))
        .child(
            card_box(material, opacity_pct)
                .child(setting_row("停靠位置", dock_chips))
                .when(is_edge_dock, |card| {
                    card.child(setting_divider())
                        .child(setting_row("微签尺寸", size_chips))
                        .child(setting_divider())
                        .child(setting_row("倒计时样式", countdown_chips))
                        .when(has_antigravity_account, |card| {
                            card.child(setting_divider())
                                .child(setting_row("Antigravity 微签池", agy_pool_chips))
                        })
                })
                .child(setting_divider())
                .child(setting_row("配额视图", view_chips))
                .child(setting_divider())
                .child(setting_row("环心数值", center_chips))
                .child(setting_divider())
                .child(setting_row("动效风格", motion_chips)),
        )
        .child(section_label("交互与系统"))
        .child(
            card_box(material, opacity_pct)
                .when(is_edge_dock, |card| {
                    card.child(setting_row_desc(
                        "贴边自动隐藏",
                        "离开后缩为 8px 胶囊条，悬停呼出",
                        appearance_switch(
                            "settings-edge-autohide",
                            appearance.edge_auto_hide,
                            |app, val| app.edge_auto_hide = val,
                            cx,
                        ),
                    ))
                    .when(appearance.edge_auto_hide, |card| {
                        card.child(setting_divider())
                            .child(setting_row("隐藏延迟", autohide_delay_chips))
                    })
                    .child(setting_divider())
                    .child(setting_row_desc(
                        "折叠满额账号",
                        "贴边栏隐藏 100% 闲置项",
                        appearance_switch(
                            "settings-collapse-idle",
                            appearance.collapse_idle_in_dock,
                            |app, val| app.collapse_idle_in_dock = val,
                            cx,
                        ),
                    ))
                    .child(setting_divider())
                })
                .child(setting_row_desc(
                    "主面板失焦收起",
                    "点击外部区域自动关闭主面板",
                    appearance_switch(
                        "settings-blur-collapse",
                        appearance.panel_auto_collapse_on_blur,
                        |app, val| app.panel_auto_collapse_on_blur = val,
                        cx,
                    ),
                ))
                .child(setting_divider())
                .child(setting_row(
                    "窗口置顶",
                    appearance_switch(
                        "settings-always-on-top",
                        appearance.always_on_top,
                        |app, val| app.always_on_top = val,
                        cx,
                    ),
                ))
                .child(setting_divider())
                .child(setting_row_desc(
                    "全局热键",
                    "Alt + Q 呼出或隐藏主面板",
                    appearance_switch(
                        "settings-global-hotkey",
                        appearance.global_hotkey,
                        |app, val| app.global_hotkey = val,
                        cx,
                    ),
                ))
                .child(setting_divider())
                .child(setting_row_desc(
                    "开机自启",
                    "登录系统后静默驻留托盘",
                    appearance_switch(
                        "settings-launch-login",
                        appearance.launch_at_login,
                        |app, val| app.launch_at_login = val,
                        cx,
                    ),
                )),
        )
        .into_any_element()
}

fn appearance_chips<T: Copy + PartialEq + 'static>(
    id_prefix: &'static str,
    options: &[(T, &'static str)],
    current: T,
    wrap: bool,
    setter: fn(&mut crate::data::model::AppearanceConfig, T),
    cx: &mut Context<SettingsView>,
) -> Div {
    div()
        .flex()
        .when(wrap, |el| el.flex_wrap().justify_end())
        .gap(px(4.0))
        .children(options.iter().enumerate().map(|(idx, &(value, label))| {
            render_chip(
                id_prefix,
                idx,
                label,
                current == value,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_appearance(cx, |app| setter(app, value));
                    });
                }),
            )
        }))
}

fn appearance_switch(
    id: &'static str,
    checked: bool,
    setter: fn(&mut crate::data::model::AppearanceConfig, bool),
    cx: &mut Context<SettingsView>,
) -> Switch {
    Switch::new(id)
        .checked(checked)
        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
            let val = *checked;
            this.store.update(cx, |s, cx| {
                s.mutate_appearance(cx, |app| setter(app, val));
            });
        }))
}
