//! 设置页「外观与停靠」子视图（磨砂透明度滑块 + 四边直选 + 双倒计时零截断 + 即时生效）：
//! - 所有材质、磨砂不透明度滑块、四边停靠、微签栏尺寸、倒计时显示、视角与自动隐藏均点击/拖动即刻生效。

use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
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
                        div()
                            .id(("settings-material", idx))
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
                            .flex_col()
                            .gap(px(2.0))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.mutate_appearance(cx, |app| app.material = mat);
                                });
                            }))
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
                            )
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
                (WindowMode::FloatingPanel, DockSide::Right, "主面板"),
                (WindowMode::EdgeDock, DockSide::Left, "左"),
                (WindowMode::EdgeDock, DockSide::Right, "右"),
                (WindowMode::EdgeDock, DockSide::Top, "上"),
                (WindowMode::EdgeDock, DockSide::Bottom, "下"),
            ]
            .into_iter()
            .enumerate()
            .map(|(idx, (mode, side, label))| {
                let active = appearance.window_mode == mode
                    && (mode == WindowMode::FloatingPanel || appearance.dock_side == side);
                render_chip(
                    "settings-dock-mode",
                    idx,
                    label,
                    active,
                    cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| {
                                app.window_mode = mode;
                                if mode == WindowMode::EdgeDock {
                                    app.dock_side = side;
                                }
                            });
                        });
                    }),
                )
            }),
        );

    let size_chips = div().flex().gap(px(4.0)).children(
        [
            (EdgeDockSize::Compact, "紧凑 S"),
            (EdgeDockSize::Standard, "标准 M"),
            (EdgeDockSize::Large, "舒展 L"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (size_opt, label))| {
            render_chip(
                "settings-dock-size",
                idx,
                label,
                appearance.dock_size == size_opt,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_appearance(cx, |app| app.dock_size = size_opt);
                    });
                }),
            )
        }),
    );

    let countdown_chips = div().flex().gap(px(4.0)).children(
        [
            (EdgeCountdownMode::DualStacked, "双行"),
            (EdgeCountdownMode::DualInline, "单行"),
            (EdgeCountdownMode::SingleFocus, "主焦点"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (mode, label))| {
            render_chip(
                "settings-countdown-mode",
                idx,
                label,
                appearance.edge_countdown_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_appearance(cx, |app| app.edge_countdown_mode = mode);
                    });
                }),
            )
        }),
    );

    let agy_pool_chips = div().flex().gap(px(4.0)).children(
        [
            (AgyPoolView::Claude, "Claude"),
            (AgyPoolView::Gemini, "Gemini"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (pool_opt, label))| {
            render_chip(
                "settings-agy-pool",
                idx,
                label,
                appearance.agy_pool_view == pool_opt,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_appearance(cx, |app| app.agy_pool_view = pool_opt);
                    });
                }),
            )
        }),
    );

    let view_chips = div().flex().gap(px(4.0)).children(
        [(ViewMode::Remaining, "剩余"), (ViewMode::Used, "已用")]
            .into_iter()
            .enumerate()
            .map(|(idx, (mode, label))| {
                render_chip(
                    "settings-view-mode",
                    idx,
                    label,
                    appearance.view_mode == mode,
                    cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| app.view_mode = mode);
                        });
                    }),
                )
            }),
    );

    let center_chips = div().flex().gap(px(4.0)).children(
        [
            (CenterPctMode::Bottleneck, "最低"),
            (CenterPctMode::ShortCycle, "5h"),
            (CenterPctMode::LongCycle, "7d"),
        ]
        .into_iter()
        .enumerate()
        .map(|(idx, (mode, label))| {
            render_chip(
                "settings-center-mode",
                idx,
                label,
                appearance.center_pct_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.mutate_appearance(cx, |app| app.center_pct_mode = mode);
                    });
                }),
            )
        }),
    );

    let motion_chips = div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(4.0))
        .children(
            [
                (MotionMode::Fluent, "流畅"),
                (MotionMode::Spring, "弹簧"),
                (MotionMode::Crisp, "疾速"),
                (MotionMode::Off, "关闭"),
            ]
            .into_iter()
            .enumerate()
            .map(|(idx, (mode, label))| {
                render_chip(
                    "settings-motion-mode",
                    idx,
                    label,
                    appearance.motion_mode == mode,
                    cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| app.motion_mode = mode);
                        });
                    }),
                )
            }),
        );

    let autohide_delay_chips = div().flex().gap(px(4.0)).children(
        [(200u64, "200ms"), (320, "320ms"), (600, "600ms")]
            .into_iter()
            .enumerate()
            .map(|(idx, (ms, label))| {
                render_chip(
                    "settings-autohide-delay",
                    idx,
                    label,
                    appearance.edge_autohide_delay_ms == ms,
                    cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.mutate_appearance(cx, |app| app.edge_autohide_delay_ms = ms);
                        });
                    }),
                )
            }),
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
                        Switch::new("settings-edge-autohide")
                            .checked(appearance.edge_auto_hide)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                let val = *checked;
                                this.store.update(cx, |s, cx| {
                                    s.mutate_appearance(cx, |app| app.edge_auto_hide = val);
                                });
                            })),
                    ))
                    .when(appearance.edge_auto_hide, |card| {
                        card.child(setting_divider())
                            .child(setting_row("隐藏延迟", autohide_delay_chips))
                    })
                    .child(setting_divider())
                    .child(setting_row_desc(
                        "折叠满额账号",
                        "贴边栏隐藏 100% 闲置项",
                        Switch::new("settings-collapse-idle")
                            .checked(appearance.collapse_idle_in_dock)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                let val = *checked;
                                this.store.update(cx, |s, cx| {
                                    s.mutate_appearance(cx, |app| app.collapse_idle_in_dock = val);
                                });
                            })),
                    ))
                    .child(setting_divider())
                })
                .child(setting_row_desc(
                    "主面板失焦收起",
                    "点击外部区域自动关闭主面板",
                    Switch::new("settings-blur-collapse")
                        .checked(appearance.panel_auto_collapse_on_blur)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.store.update(cx, |s, cx| {
                                s.mutate_appearance(cx, |app| {
                                    app.panel_auto_collapse_on_blur = val
                                });
                            });
                        })),
                ))
                .child(setting_divider())
                .child(setting_row(
                    "窗口置顶",
                    Switch::new("settings-always-on-top")
                        .checked(appearance.always_on_top)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.store.update(cx, |s, cx| {
                                s.mutate_appearance(cx, |app| app.always_on_top = val);
                            });
                        })),
                ))
                .child(setting_divider())
                .child(setting_row_desc(
                    "全局热键",
                    "Alt + Q 呼出或隐藏主面板",
                    Switch::new("settings-global-hotkey")
                        .checked(appearance.global_hotkey)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.store.update(cx, |s, cx| {
                                s.mutate_appearance(cx, |app| app.global_hotkey = val);
                            });
                        })),
                ))
                .child(setting_divider())
                .child(setting_row_desc(
                    "开机自启",
                    "登录系统后静默驻留托盘",
                    Switch::new("settings-launch-login")
                        .checked(appearance.launch_at_login)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            let val = *checked;
                            this.store.update(cx, |s, cx| {
                                s.mutate_appearance(cx, |app| app.launch_at_login = val);
                            });
                        })),
                )),
        )
        .into_any_element()
}
