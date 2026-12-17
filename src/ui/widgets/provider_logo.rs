//! 官方原始全彩提供商矢量 SVG 徽标 + 与 `.exe`/托盘 1:1 同源的应用品牌图标：
//! - 全量通过 `OnceLock<Arc<gpui_kit::Image>>` 全局仅初始化一次，渲染线程零磁盘 I/O 与重复解码。

use std::sync::{Arc, OnceLock};

use gpui_kit::*;

use crate::data::model::ProviderKind;
use crate::ui::theme;

static IMG_ANTIGRAVITY: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_CODEX: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_CLAUDE: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_OPENCODE: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_ZHIPU: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_ZAI: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_KIMI: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_MINIMAX: OnceLock<Arc<Image>> = OnceLock::new();
static IMG_APP_BRAND: OnceLock<Arc<Image>> = OnceLock::new();

fn cached_svg(slot: &OnceLock<Arc<Image>>, bytes: &'static [u8]) -> Arc<Image> {
    slot.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec())))
        .clone()
}

fn provider_svg_image(provider: ProviderKind) -> Arc<Image> {
    match provider {
        ProviderKind::Antigravity => cached_svg(
            &IMG_ANTIGRAVITY,
            include_bytes!("../../../assets/providers/antigravity.svg"),
        ),
        ProviderKind::Codex => cached_svg(
            &IMG_CODEX,
            include_bytes!("../../../assets/providers/codex.svg"),
        ),
        ProviderKind::ClaudeCode => cached_svg(
            &IMG_CLAUDE,
            include_bytes!("../../../assets/providers/claude.svg"),
        ),
        ProviderKind::OpenCodeGo => cached_svg(
            &IMG_OPENCODE,
            include_bytes!("../../../assets/providers/opencode.svg"),
        ),
        ProviderKind::ZhipuCn => cached_svg(
            &IMG_ZHIPU,
            include_bytes!("../../../assets/providers/zhipu.svg"),
        ),
        ProviderKind::ZaiGlobal => cached_svg(
            &IMG_ZAI,
            include_bytes!("../../../assets/providers/zai.svg"),
        ),
        ProviderKind::KimiCn | ProviderKind::KimiGlobal => cached_svg(
            &IMG_KIMI,
            include_bytes!("../../../assets/providers/kimi.svg"),
        ),
        ProviderKind::MiniMaxCn | ProviderKind::MiniMaxGlobal => cached_svg(
            &IMG_MINIMAX,
            include_bytes!("../../../assets/providers/minimax.svg"),
        ),
    }
}

/// 渲染与 `ringpulse.ico` / 托盘图标 1:1 同源的高清应用品牌图标
pub fn render_app_brand_icon(size_px: f32) -> AnyElement {
    let icon = IMG_APP_BRAND
        .get_or_init(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../assets/ringpulse_64.png").to_vec(),
            ))
        })
        .clone();
    img(icon)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .rounded(px((size_px * 0.22).max(3.0)))
        .into_any_element()
}

/// 渲染官方原版全彩服务商品牌 SVG 图标
pub fn render_provider_logo(
    provider: ProviderKind,
    size_px: f32,
    with_backdrop: bool,
) -> AnyElement {
    let icon_px = if with_backdrop {
        (size_px * 0.72).max(10.0)
    } else {
        size_px
    };
    let image_el = img(provider_svg_image(provider))
        .w(px(icon_px))
        .h(px(icon_px))
        .flex_shrink_0();

    if with_backdrop {
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .rounded(px((size_px * 0.28).max(4.0)))
            .bg(theme::logo_card_backdrop())
            .border_1()
            .border_color(theme::border_stroke())
            .flex()
            .items_center()
            .justify_center()
            .child(image_el)
            .into_any_element()
    } else {
        div()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(image_el)
            .into_any_element()
    }
}
