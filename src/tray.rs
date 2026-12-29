//! 系统托盘模块：
//! - 直接复用与 `.exe` 1:1 同源的 `assets/ringpulse_48.rgba`，仅最低余量 <25% 时右下角叠加描边状态点；
//! - 彻底移除原生 GDI 白底右键菜单，左键弹托盘快捷浮层、右键发送屏幕坐标唤起 WinUI 3 材质菜单窗。

use std::cell::RefCell;

use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::data::model::AccountQuota;
use crate::platform::win32;

const TRAY_ICON_SIZE: u32 = 48;
const BASE_TRAY_RGBA: &[u8] = include_bytes!("../assets/ringpulse_48.rgba");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    ToggleMainPanel,
    OpenContextMenu { x: i32, y: i32 },
    RefreshSingleAccount(String),
    ToggleAgyPoolView,
    ShowMainPanel,
    ToggleEdgeDock,
    ToggleEdgeAutoHide,
    ToggleViewMode,
    ForceRefresh,
    OpenSettings,
    OpenAbout,
    HideToTray,
    QuitApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayHealthBadge {
    None,
    Warning,  // 10.0% ~ 24.9% 琥珀橙
    Critical, //  0.0% ~  9.9% 珊瑚红
}

thread_local! {
    static MAIN_TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    static LAST_BADGE: RefCell<TrayHealthBadge> = const { RefCell::new(TrayHealthBadge::None) };
}

pub fn init_system_tray(sender: async_channel::Sender<TrayAction>) {
    // 开机自启极早期任务栏可能仍在初始化，失败时短退避重试 3 次，防止丢失托盘图标
    let mut tray = None;
    for attempt in 0..3 {
        let icon = build_tray_icon(TrayHealthBadge::None);
        match TrayIconBuilder::new()
            .with_tooltip(concat!(
                "RingPulse v",
                env!("CARGO_PKG_VERSION"),
                " · Coding Plan 额度监控"
            ))
            .with_icon(icon)
            .build()
        {
            Ok(built) => {
                tray = Some(built);
                break;
            }
            Err(_) if attempt < 2 => {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(_) => break,
        }
    }

    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button,
            button_state: MouseButtonState::Up,
            position,
            ..
        } = event
        {
            match button {
                MouseButton::Left => {
                    let _ = sender.try_send(TrayAction::ToggleMainPanel);
                }
                MouseButton::Middle => {
                    let _ = sender.try_send(TrayAction::ForceRefresh);
                }
                MouseButton::Right => {
                    let (x, y) = win32::get_cursor_screen_pos()
                        .unwrap_or((position.x.round() as i32, position.y.round() as i32));
                    let _ = sender.try_send(TrayAction::OpenContextMenu { x, y });
                }
            }
        }
    }));

    MAIN_TRAY.with(|slot| {
        *slot.borrow_mut() = tray;
    });
}

pub fn update_tray_indicator(quotas: &[AccountQuota], tooltip: &str) {
    let min_remaining = quotas
        .iter()
        .filter_map(|quota| quota.bottleneck().map(|(_, win)| win.remaining_pct()))
        .reduce(f32::min);

    let badge = match min_remaining {
        Some(rem) if rem < 10.0 => TrayHealthBadge::Critical,
        Some(rem) if rem < 25.0 => TrayHealthBadge::Warning,
        _ => TrayHealthBadge::None,
    };

    let badge_changed = LAST_BADGE.with(|slot| {
        let mut guard = slot.borrow_mut();
        if *guard != badge {
            *guard = badge;
            true
        } else {
            false
        }
    });

    MAIN_TRAY.with(|slot| {
        if let Some(tray) = slot.borrow().as_ref() {
            if badge_changed {
                let _ = tray.set_icon(Some(build_tray_icon(badge)));
            }
            let _ = tray.set_tooltip(Some(tooltip));
        }
    });
}

/// 基于 48×48 同源 RGBA 帧合成系统托盘图标；仅在 <25% 异常态于右下角叠加抗锯齿描边状态圆点
fn build_tray_icon(badge: TrayHealthBadge) -> Icon {
    let mut pixels = BASE_TRAY_RGBA.to_vec();
    let dot_rgb = match badge {
        TrayHealthBadge::None => {
            return Icon::from_rgba(pixels, TRAY_ICON_SIZE, TRAY_ICON_SIZE)
                .expect("valid base tray icon");
        }
        TrayHealthBadge::Warning => [251.0_f32, 146.0, 60.0], // #fb923c
        TrayHealthBadge::Critical => [244.0_f32, 63.0, 94.0], // #f43f5e
    };
    let border_rgb = [22.0_f32, 23.0, 27.0]; // #16171b 2px 深色描边
    let center_x = 41.0_f32;
    let center_y = 41.0_f32;
    let inner_r = 4.2_f32;
    let outer_r = 6.2_f32;

    for y in 33..TRAY_ICON_SIZE {
        for x in 33..TRAY_ICON_SIZE {
            let mut sum_r = 0.0_f32;
            let mut sum_g = 0.0_f32;
            let mut sum_b = 0.0_f32;
            let mut sum_a = 0.0_f32;
            for sub_y in 0..4 {
                for sub_x in 0..4 {
                    let sx = x as f32 + (sub_x as f32 + 0.5) * 0.25;
                    let sy = y as f32 + (sub_y as f32 + 0.5) * 0.25;
                    let dist = ((sx - center_x).powi(2) + (sy - center_y).powi(2)).sqrt();
                    if dist <= inner_r {
                        sum_r += dot_rgb[0];
                        sum_g += dot_rgb[1];
                        sum_b += dot_rgb[2];
                        sum_a += 1.0;
                    } else if dist <= outer_r {
                        sum_r += border_rgb[0];
                        sum_g += border_rgb[1];
                        sum_b += border_rgb[2];
                        sum_a += 1.0;
                    }
                }
            }
            if sum_a > 0.0 {
                let coverage = (sum_a / 16.0).clamp(0.0, 1.0);
                let src_r = sum_r / sum_a;
                let src_g = sum_g / sum_a;
                let src_b = sum_b / sum_a;
                let offset = ((y * TRAY_ICON_SIZE + x) * 4) as usize;
                let dst_a = pixels[offset + 3] as f32 / 255.0;
                let out_a = coverage + dst_a * (1.0 - coverage);
                if out_a > 0.0 {
                    let blend = |src: f32, dst: u8| -> u8 {
                        ((src * coverage + dst as f32 * dst_a * (1.0 - coverage)) / out_a)
                            .clamp(0.0, 255.0) as u8
                    };
                    pixels[offset] = blend(src_r, pixels[offset]);
                    pixels[offset + 1] = blend(src_g, pixels[offset + 1]);
                    pixels[offset + 2] = blend(src_b, pixels[offset + 2]);
                    pixels[offset + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    Icon::from_rgba(pixels, TRAY_ICON_SIZE, TRAY_ICON_SIZE).expect("valid badged tray icon")
}
