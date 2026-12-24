//! WinUI 3 Dark Fluent 2 中性无偏色四材质、双层光学反差锁与四档动效设计 Token 唯一收口处。

use std::time::Duration;

use gpui_kit::base::motion::{Spring, Transition};
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

use crate::data::model::{MotionMode, PanelMaterial};

// 逻辑像素尺寸常量（显式 _PX 后缀）
pub const FLOATING_PANEL_WIDTH_PX: f32 = 440.0;
pub const FLOATING_PANEL_HEIGHT_PX: f32 = 620.0;
pub const TRAY_FLYOUT_WIDTH_PX: f32 = 410.0;
pub const SETTINGS_NAV_WIDTH_PX: f32 = 148.0;
pub const CONTEXT_MENU_WIDTH_PX: f32 = 216.0;
pub const EDGE_TOOLTIP_WIDTH_PX: f32 = 296.0;

// Win11 Fluent 2 三级圆角体系（窗口 8px / 卡片 6px / 控件 4px）
pub const WINDOW_CORNER_RADIUS_PX: f32 = 8.0;
pub const CARD_RADIUS_PX: f32 = 6.0;
pub const CONTROL_RADIUS_PX: f32 = 4.0;
pub const CARD_RING_SIZE_PX: f32 = 50.0;
pub const POPOVER_RING_SIZE_PX: f32 = 44.0;

// 动效时长常量（显式 _MS 后缀）
pub const ENTRANCE_DURATION_MS: u64 = 180;
pub const STAGGER_INTERVAL_MS: u64 = 22;
pub const REVEAL_DURATION_MS: u64 = 200;
pub const SPINNER_CYCLE_MS: u64 = 850;

pub const FONT_SANS: &str = "Segoe UI Variable Text";
pub const FONT_MONO: &str = "Cascadia Mono";

/// 启用 OpenType `tnum` 等宽数字特性（缓存共享 Arc，零每帧堆分配）
pub fn tabular_nums() -> FontFeatures {
    static TNUM: std::sync::LazyLock<std::sync::Arc<Vec<(String, u32)>>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(vec![("tnum".to_string(), 1)]));
    FontFeatures(TNUM.clone())
}

/// FNV-1a 确定性字符串哈希，为账号圆环/进度条弹簧绑定稳定身份键（筛选或重排不串味）
pub fn stable_id_hash(key: &str) -> usize {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in key.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash as usize
}

pub fn reveal_transition(motion_mode: MotionMode) -> Transition {
    let ms = match motion_mode {
        MotionMode::Off => 0,
        MotionMode::Crisp => 110,
        MotionMode::Fluent | MotionMode::Spring => REVEAL_DURATION_MS,
    };
    Transition::new(Duration::from_millis(ms))
}

/// 分段胶囊滑块、导航条与筛选胶囊弹簧（按四档 MotionMode 动态匹配阻尼与时长）
pub fn slider_spring(motion_mode: MotionMode) -> Spring {
    match motion_mode {
        MotionMode::Fluent => Spring::new(Duration::from_millis(200))
            .with_damping(0.96)
            .with_epsilon(0.02),
        MotionMode::Spring => Spring::new(Duration::from_millis(240))
            .with_damping(0.74)
            .with_epsilon(0.02),
        MotionMode::Crisp => Spring::new(Duration::from_millis(110))
            .with_damping(0.98)
            .with_epsilon(0.02),
        MotionMode::Off => Spring::new(Duration::from_millis(1))
            .with_damping(1.0)
            .with_epsilon(0.1),
    }
}

/// 同心双环弧度与进度条物理阻尼弹簧（Fluent 240ms/0.96 · Spring 340ms/0.74 · Crisp 130ms/0.98）
pub fn gauge_spring(motion_mode: MotionMode) -> Spring {
    match motion_mode {
        MotionMode::Fluent => Spring::new(Duration::from_millis(240))
            .with_damping(0.96)
            .with_epsilon(0.05),
        MotionMode::Spring => Spring::new(Duration::from_millis(340))
            .with_damping(0.74)
            .with_epsilon(0.05),
        MotionMode::Crisp => Spring::new(Duration::from_millis(130))
            .with_damping(0.98)
            .with_epsilon(0.05),
        MotionMode::Off => Spring::new(Duration::from_millis(1))
            .with_damping(1.0)
            .with_epsilon(0.1),
    }
}

/// 微签圆环触觉交互弹簧
pub fn tactile_spring(motion_mode: MotionMode) -> Spring {
    match motion_mode {
        MotionMode::Fluent => Spring::new(Duration::from_millis(170))
            .with_damping(0.95)
            .with_epsilon(0.01),
        MotionMode::Spring => Spring::new(Duration::from_millis(185))
            .with_damping(0.68)
            .with_epsilon(0.01),
        MotionMode::Crisp => Spring::new(Duration::from_millis(100))
            .with_damping(0.98)
            .with_epsilon(0.01),
        MotionMode::Off => Spring::new(Duration::from_millis(1))
            .with_damping(1.0)
            .with_epsilon(0.1),
    }
}

/// 初始化 WinUI 3 Dark 原生组件主题（SystemAccentColorLight2 `#60CDFF`）
pub fn apply_winui_dark_theme(material: PanelMaterial, opacity_pct: u8, cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.sheet.margin_top = px(0.);
        theme.font_family = FONT_SANS.into();
        theme.mono_font_family = FONT_MONO.into();
        theme.colors.background = window_root_surface(material, opacity_pct);
        theme.colors.popover = rgb(0x23252a).into();
        theme.colors.border = border_stroke();
        theme.colors.primary = accent_blue();
        theme.colors.primary_foreground = rgb(0x111111).into();
        theme.colors.button_primary = accent_blue();
        theme.colors.button_primary_hover = rgb(0x7ad6ff).into();
        theme.colors.button_primary_active = rgb(0x47bbed).into();
        theme.colors.button_primary_foreground = rgb(0x0d0d0d).into();
        theme.colors.secondary = rgb(0x2b2b2b).into();
        theme.colors.accent = accent_blue_soft();
        theme.radius = px(CONTROL_RADIUS_PX);
    });
}

pub fn sync_theme_background(material: PanelMaterial, opacity_pct: u8, cx: &mut App) {
    Theme::update(cx, |theme| {
        theme.colors.background = window_root_surface(material, opacity_pct);
    });
}

/// 磨砂窗口统一使用 GPUI Transparent 清空交换链底色，由 Win32 SWCA 渲染实时高斯磨砂；Solid 使用 Opaque
pub fn to_window_bg_appearance(material: PanelMaterial) -> WindowBackgroundAppearance {
    match material {
        PanelMaterial::Mica | PanelMaterial::MicaAlt | PanelMaterial::Acrylic => {
            WindowBackgroundAppearance::Transparent
        }
        PanelMaterial::Solid => WindowBackgroundAppearance::Opaque,
    }
}

pub fn to_tool_window_bg_appearance(material: PanelMaterial) -> WindowBackgroundAppearance {
    to_window_bg_appearance(material)
}

pub fn parse_hex_color(hex: &str) -> Hsla {
    let stripped = hex.trim().trim_start_matches('#');
    let parsed = u32::from_str_radix(stripped, 16).unwrap_or(0x60cdff);
    rgb(parsed).into()
}

pub fn transparent_surface() -> Hsla {
    rgba(0x00000000).into()
}

fn scale_rgba(rgb_hex: u32, max_alpha: u8, opacity_pct: u8) -> Hsla {
    let pct = opacity_pct.min(100) as u32;
    if pct == 0 {
        return transparent_surface();
    }
    let alpha = ((max_alpha as u32 * pct + 50) / 100).clamp(1, 255);
    rgba((rgb_hex << 8) | alpha).into()
}

/// Win11 Fluent 2 中性无偏色四材质窗口表层（0%..=100% 单调线性缩放，0% 彻底全透明直透桌面背景）
pub fn window_root_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    match material {
        PanelMaterial::Acrylic => scale_rgba(0x202226, 0x30, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0x14161a, 0x4c, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0x1c2026, 0x1a, opacity_pct),
        PanelMaterial::Solid => rgba(0x1e2025ff).into(),
    }
}

pub fn toolbar_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    match material {
        PanelMaterial::Acrylic => scale_rgba(0x1c1e22, 0x2e, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0x101216, 0x4e, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0x14161a, 0x1e, opacity_pct),
        PanelMaterial::Solid => rgba(0x23262dff).into(),
    }
}

pub fn sidebar_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    match material {
        PanelMaterial::Acrylic => scale_rgba(0x14161a, 0x28, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0x0c0e12, 0x52, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0x12141a, 0x1c, opacity_pct),
        PanelMaterial::Solid => rgba(0x191b20ff).into(),
    }
}

/// 内部卡片表面层（随 `opacity_pct` 0%..=100% 单调线性缩放，彻底消除低于 55% 突变黑底的反常现象；0% 时完全透明）
#[cfg(test)]
pub fn card_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    match material {
        PanelMaterial::Solid => rgba(0x272a31ff).into(),
        PanelMaterial::Acrylic => scale_rgba(0xffffff, 0x12, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0xffffff, 0x16, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0xffffff, 0x0e, opacity_pct),
    }
}

/// 内部卡片 180° 微妙垂直光学渐变（顶部略亮、底部沉稳，0% 全透明直透桌面）
pub fn card_surface_gradient(material: PanelMaterial, opacity_pct: u8) -> Background {
    let (top, bottom) = match material {
        PanelMaterial::Solid => (rgba(0x2c3038ff).into(), rgba(0x23262dff).into()),
        PanelMaterial::Acrylic => (
            scale_rgba(0xffffff, 0x17, opacity_pct),
            scale_rgba(0xffffff, 0x0b, opacity_pct),
        ),
        PanelMaterial::MicaAlt => (
            scale_rgba(0xffffff, 0x1c, opacity_pct),
            scale_rgba(0xffffff, 0x10, opacity_pct),
        ),
        PanelMaterial::Mica => (
            scale_rgba(0xffffff, 0x13, opacity_pct),
            scale_rgba(0xffffff, 0x09, opacity_pct),
        ),
    };
    linear_gradient(
        180.0,
        linear_color_stop(top, 0.0),
        linear_color_stop(bottom, 1.0),
    )
}

/// 卡片/弹窗顶边 1px 镜面高光棱（90° 水平渐变，随不透明度比例缩放）
pub fn specular_top_highlight(opacity_pct: u8) -> Background {
    let peak = scale_rgba(0xffffff, 0x26, opacity_pct);
    let fade = scale_rgba(0xffffff, 0x05, opacity_pct);
    linear_gradient(
        90.0,
        linear_color_stop(peak, 0.0),
        linear_color_stop(fade, 1.0),
    )
}

/// 90° 水平渐隐细分割线（替代硬直实线，增强玻璃面板层次感）
pub fn subtle_gradient_divider() -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(rgba(0xffffff1c), 0.0),
        linear_color_stop(rgba(0xffffff04), 1.0),
    )
}

/// 卡片 Hover 态柔和浮起阴影
pub fn card_hover_shadows() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x00000038).into(),
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(12.0),
            spread_radius: px(-2.0),
            inset: false,
        },
        BoxShadow {
            color: rgba(0x00000022).into(),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(3.0),
            spread_radius: px(0.0),
            inset: false,
        },
    ]
}

/// 卡片 Hover 态同步单调线性缩放（0% 全透明模式下也保留极克制的微光悬停反馈）
pub fn card_surface_hover(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    if material != PanelMaterial::Solid && opacity_pct == 0 {
        return rgba(0xffffff0d).into();
    }
    match material {
        PanelMaterial::Solid => rgba(0x31353eff).into(),
        PanelMaterial::Acrylic => scale_rgba(0xffffff, 0x1e, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0xffffff, 0x24, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0xffffff, 0x18, opacity_pct),
    }
}

pub fn card_surface_exhausted(material: PanelMaterial) -> Hsla {
    match material {
        PanelMaterial::Solid => rgb(0x322027).into(),
        PanelMaterial::MicaAlt | PanelMaterial::Mica | PanelMaterial::Acrylic => {
            rgba(0xf43f5e24).into()
        }
    }
}

pub fn card_highlight_bg() -> Hsla {
    rgba(0x60cdff1e).into()
}

pub fn card_highlight_border() -> Hsla {
    rgba(0x60cdffd8).into()
}

/// 内部卡片描边收敛为中性 `rgba(0xffffff14)`（0% 全透明模式下按比例淡去边框）
pub fn card_border_for_material(
    material: PanelMaterial,
    opacity_pct: u8,
    is_exhausted: bool,
) -> Hsla {
    if is_exhausted {
        return border_stroke_exhausted();
    }
    if material == PanelMaterial::Solid {
        return border_stroke();
    }
    scale_rgba(0xffffff, 0x1a, opacity_pct)
}

pub fn edge_dock_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    window_root_surface(material, opacity_pct)
}

/// 窗口外框统一采用 Win11 中性 `SurfaceStrokeColorFlyout`（0% 全透明模式下同步隐去外框，仅留悬浮圆环与文字）
pub fn edge_dock_border(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    match material {
        PanelMaterial::Acrylic => scale_rgba(0xffffff, 0x28, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0xffffff, 0x22, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0xffffff, 0x30, opacity_pct),
        PanelMaterial::Solid => rgba(0xffffff18).into(),
    }
}

/// 单卡悬浮弹窗根容器（0%..=100% 单调线性通透，无任何反向变黑阈值）
pub fn popover_card_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    match material {
        PanelMaterial::Solid => rgba(0x24272eff).into(),
        PanelMaterial::Acrylic => scale_rgba(0x202226, 0x38, opacity_pct),
        PanelMaterial::MicaAlt => scale_rgba(0x14161a, 0x52, opacity_pct),
        PanelMaterial::Mica => scale_rgba(0x1c2026, 0x22, opacity_pct),
    }
}

/// 右键快捷菜单保持至少 60% 磨砂可读衬底，确保在 0% 全透明悬浮微签模式下菜单文字依然清晰
pub fn context_menu_surface(material: PanelMaterial, opacity_pct: u8) -> Hsla {
    popover_card_surface(material, opacity_pct.max(60))
}

pub fn nav_item_selected_bg() -> Hsla {
    rgba(0xffffff10).into()
}

pub fn menu_item_hover() -> Hsla {
    rgba(0xffffff14).into()
}

pub fn menu_separator() -> Hsla {
    rgba(0xffffff16).into()
}

pub fn subtle_control_bg() -> Hsla {
    rgba(0xffffff0c).into()
}

pub fn subtle_control_hover() -> Hsla {
    rgba(0xffffff16).into()
}

pub fn segmented_pill_bg() -> Hsla {
    rgba(0x60cdff2e).into()
}

pub fn neutral_tag_bg() -> Hsla {
    rgba(0xffffff12).into()
}

pub fn neutral_tag_border() -> Hsla {
    rgba(0xffffff1e).into()
}

pub fn filter_count_bg(active: bool) -> Hsla {
    if active {
        rgba(0x60cdff38).into()
    } else {
        rgba(0xffffff14).into()
    }
}

/// 双层光学反差锁：圆环未填充暗槽（Solid 下 `0x00000066`，磨砂材质下 `0x00000076`）
pub fn ring_track_surface(material: PanelMaterial) -> Hsla {
    match material {
        PanelMaterial::Solid => rgba(0x00000066).into(),
        PanelMaterial::Acrylic | PanelMaterial::Mica | PanelMaterial::MicaAlt => track_surface(),
    }
}

/// 双层光学反差锁：进度条与磨砂圆环统一高反差深色凹槽
pub fn track_surface() -> Hsla {
    rgba(0x00000076).into()
}

pub fn bar_track_surface(material: PanelMaterial) -> Hsla {
    ring_track_surface(material)
}

pub fn border_stroke() -> Hsla {
    rgba(0xffffff14).into()
}

pub fn border_stroke_hover() -> Hsla {
    rgba(0xffffff24).into()
}

pub fn border_stroke_exhausted() -> Hsla {
    rgba(0xf43f5e70).into()
}

// 高可读文字对比度阶梯
pub fn text_primary() -> Hsla {
    rgba(0xffffffff).into()
}

pub fn text_secondary() -> Hsla {
    rgba(0xd8dde6eb).into()
}

pub fn text_muted() -> Hsla {
    rgba(0xa2a9b8d8).into()
}

pub fn text_disabled() -> Hsla {
    rgba(0xffffff5c).into()
}

// Win11 Dark 标准 SystemAccentColorLight2 (#60CDFF)
pub fn accent_blue() -> Hsla {
    rgb(0x60cdff).into()
}

pub fn accent_blue_soft() -> Hsla {
    rgba(0x60cdff24).into()
}

pub fn accent_blue_border() -> Hsla {
    rgba(0x60cdff66).into()
}

pub fn accent_blue_text() -> Hsla {
    rgb(0x99e0ff).into()
}

// 8px 高辨识度胶囊收起短条配色（深浅壁纸与顶栏上均清晰醒目）
pub fn ambient_strip_track_bg() -> Hsla {
    rgba(0x14171eff).into()
}

pub fn ambient_strip_track_border() -> Hsla {
    rgba(0xffffff42).into()
}

pub fn ambient_strip_idle() -> Hsla {
    rgba(0x9aa8bfcc).into()
}

pub fn ambient_strip_abundant() -> Hsla {
    rgba(0x34d399f0).into()
}

pub fn ambient_strip_good() -> Hsla {
    rgba(0x38bdf8f0).into()
}

pub fn ambient_strip_notice() -> Hsla {
    rgba(0xf5c842f0).into()
}

pub fn ambient_strip_warning() -> Hsla {
    rgba(0xfb923cf5).into()
}

pub fn ambient_strip_critical() -> Hsla {
    rgba(0xfb7185fa).into()
}

pub fn status_healthy() -> Hsla {
    rgb(0x34d399).into()
}

pub fn status_healthy_text() -> Hsla {
    rgb(0x6ee7b7).into()
}

pub fn status_warning() -> Hsla {
    rgb(0xf59e0b).into()
}

pub fn status_exhausted_dot() -> Hsla {
    rgb(0xfb7185).into()
}

pub fn status_exhausted_text() -> Hsla {
    rgb(0xfda4af).into()
}

pub fn logo_corner_backdrop() -> Hsla {
    rgba(0x16171bff).into()
}

pub fn logo_corner_border() -> Hsla {
    rgba(0xffffff24).into()
}

pub fn logo_card_backdrop() -> Hsla {
    rgba(0x16171bcc).into()
}

pub fn tooltip_popup_bg() -> Hsla {
    rgba(0x1e2026f5).into()
}

/// 零装饰色铁律：套餐档位胶囊采用克制中性 WinUI Badge 配色
pub fn resolve_tier_pill_palette(_badge: &str) -> (Hsla, Hsla, Hsla) {
    (neutral_tag_bg(), neutral_tag_border(), text_secondary())
}

/// 主面板与托盘浮层内自动折行 Tooltip（限制最大宽 290px，杜绝超长报错横向溢出窗口）
struct WrappedTooltipView(SharedString);

impl Render for WrappedTooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(290.0))
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(CONTROL_RADIUS_PX))
            .bg(tooltip_popup_bg())
            .border_1()
            .border_color(border_stroke_hover())
            .shadow_md()
            .font_family(FONT_SANS)
            .text_size(px(11.0))
            .line_height(px(15.5))
            .text_color(text_primary())
            .child(self.0.clone())
    }
}

pub fn build_wrapped_tooltip(
    text: impl Into<SharedString>,
    _window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let content = text.into();
    cx.new(|_| WrappedTooltipView(content)).into()
}
