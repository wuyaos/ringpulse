#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod data;
mod platform;
mod tray;
mod ui;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use gpui_kit::*;

use crate::data::config::{load_config, read_kettu_proxy};
use crate::data::fetch::{
    fetch_all_accounts, fetch_local_cache_boot_snapshot, fetch_single_account,
};
use crate::data::model::{AccountQuota, AppConfig, MotionMode};
use crate::platform::system_integration::{
    acquire_single_instance_lock, ensure_toast_identity_registered,
    reconcile_launch_at_login_on_startup,
};
use crate::platform::win32::PlatformEvent;
use crate::tray::{TrayAction, init_system_tray};
use crate::ui::edge_window::spawn_edge_dock_window;
use crate::ui::panel_window::spawn_panel_window;
use crate::ui::store::AppStore;
use crate::ui::theme::apply_winui_dark_theme;
use crate::ui::views::edge_tooltip::spawn_edge_tooltip_window;

static APP_QUITTING: AtomicBool = AtomicBool::new(false);

pub fn is_app_quitting() -> bool {
    APP_QUITTING.load(Ordering::SeqCst)
}

pub fn set_app_quitting(quitting: bool) {
    APP_QUITTING.store(quitting, Ordering::SeqCst);
}

#[derive(Clone)]
pub struct RefreshCommand {
    pub force_direct: bool,
    pub target_account_id: Option<String>,
    pub config: AppConfig,
}

#[derive(Debug, Clone)]
pub enum QuotaUpdatePayload {
    Full(Vec<AccountQuota>),
    Single {
        account_id: String,
        quota: Option<Box<AccountQuota>>,
        error: Option<String>,
    },
}

#[derive(Clone)]
pub struct AppChannels {
    pub cmd_tx: async_channel::Sender<RefreshCommand>,
    pub quota_rx: async_channel::Receiver<QuotaUpdatePayload>,
    pub tray_tx: async_channel::Sender<TrayAction>,
    pub tray_rx: async_channel::Receiver<TrayAction>,
    pub platform_rx: async_channel::Receiver<PlatformEvent>,
}

fn install_panic_log() {
    std::panic::set_hook(Box::new(|info| {
        let path = data::config::config_path()
            .parent()
            .map(|dir| dir.join("last_panic.log"))
            .unwrap_or_else(|| std::path::PathBuf::from("last_panic.log"));
        let _ = std::fs::write(path, format!("panic: {info}\n"));
    }));
}

fn main() {
    install_panic_log();
    if !acquire_single_instance_lock() {
        return;
    }
    let start_minimized = std::env::args().any(|arg| arg == "--minimized");
    let initial_config = load_config();
    let launch_at_login_enabled = initial_config.appearance.launch_at_login;
    std::thread::spawn(move || {
        ensure_toast_identity_registered();
        reconcile_launch_at_login_on_startup(launch_at_login_enabled);
    });
    let kettu_proxy = read_kettu_proxy();

    let (cmd_tx, cmd_rx) = async_channel::unbounded::<RefreshCommand>();
    let (quota_tx, quota_rx) = async_channel::unbounded::<QuotaUpdatePayload>();
    let (tray_tx, tray_rx) = async_channel::unbounded::<TrayAction>();
    let (platform_tx, platform_rx) = async_channel::unbounded::<PlatformEvent>();

    // 系统托盘须在主线程创建并存活至进程退出
    init_system_tray(tray_tx.clone());

    // 后台 tokio 采集运行时（支持设置页动态轮询间隔与睡眠唤醒 2.5s 自动重刷，UI 渲染线程零 I/O）
    spawn_background_worker(initial_config.clone(), cmd_rx, quota_tx);

    let channels = AppChannels {
        cmd_tx,
        quota_rx,
        tray_tx,
        tray_rx,
        platform_rx,
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let initial_material = initial_config.appearance.material;
            let initial_opacity = initial_config.appearance.backdrop_opacity_pct;
            apply_winui_dark_theme(initial_material, initial_opacity, cx);
            cx.set_reduce_motion(initial_config.appearance.motion_mode == MotionMode::Off);

            // 全局唯一响应式状态中心驱动双常驻窗 + 独立悬浮提示窗
            let store = cx.new(|cx| {
                AppStore::new(initial_config, kettu_proxy, channels, start_minimized, cx)
            });

            spawn_edge_dock_window(store.clone(), cx);
            spawn_panel_window(store.clone(), platform_tx, cx);
            spawn_edge_tooltip_window(store, initial_material, initial_opacity, cx);
        });
}

fn spawn_background_worker(
    initial_config: AppConfig,
    cmd_rx: async_channel::Receiver<RefreshCommand>,
    quota_tx: async_channel::Sender<QuotaUpdatePayload>,
) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to create tokio runtime");

        runtime.block_on(async move {
            let mut latest_config = initial_config;
            // 冷启动先 3ms 推一帧本地 L1/L2 快照点亮界面，避免后续慢速 CLI/网络查询阻塞首屏
            if let Some(boot_snapshot) = fetch_local_cache_boot_snapshot(&latest_config) {
                let _ = quota_tx.send(QuotaUpdatePayload::Full(boot_snapshot)).await;
            }
            let mut poll_secs = latest_config.appearance.auto_poll_secs.max(15);
            let mut sleep_start_wall = Utc::now().timestamp();
            let mut next_poll_at = tokio::time::Instant::now() + Duration::from_secs(poll_secs);

            loop {
                let (force_direct, target_account_id, woke_from_sleep) = tokio::select! {
                    cmd = cmd_rx.recv() => match cmd {
                        Ok(command) => {
                            let next_poll_secs = command.config.appearance.auto_poll_secs.max(15);
                            if next_poll_secs != poll_secs {
                                poll_secs = next_poll_secs;
                                sleep_start_wall = Utc::now().timestamp();
                                next_poll_at =
                                    tokio::time::Instant::now() + Duration::from_secs(poll_secs);
                            }
                            latest_config = command.config;
                            (command.force_direct, command.target_account_id, false)
                        }
                        Err(_) => break,
                    },
                    _ = tokio::time::sleep_until(next_poll_at) => {
                        let wall_delta = Utc::now().timestamp() - sleep_start_wall;
                        let slept_beyond = wall_delta >= poll_secs as i64 + 15;
                        (false, None, slept_beyond)
                    }
                };

                // 单账号定向刷新仅并发拉取该单个账号，绝不连带请求其余账号，也不重置后台自动轮询计时
                if let Some(account_id) = target_account_id {
                    let cfg = latest_config.clone();
                    let tx = quota_tx.clone();
                    tokio::spawn(async move {
                        let payload = match fetch_single_account(&cfg, &account_id).await {
                            Ok(quota) => QuotaUpdatePayload::Single {
                                account_id,
                                quota: Some(Box::new(quota)),
                                error: None,
                            },
                            Err(err) => QuotaUpdatePayload::Single {
                                account_id,
                                quota: None,
                                error: Some(err),
                            },
                        };
                        let _ = tx.send(payload).await;
                    });
                    continue;
                }

                // 检测系统睡眠/休眠唤醒（墙钟跨度超预期 >= 15s），等待 2.5s 待网卡与代理恢复后再重刷
                if woke_from_sleep {
                    tokio::time::sleep(Duration::from_millis(2_500)).await;
                }

                let results = fetch_all_accounts(&latest_config, force_direct).await;
                let _ = quota_tx.send(QuotaUpdatePayload::Full(results)).await;
                sleep_start_wall = Utc::now().timestamp();
                next_poll_at = tokio::time::Instant::now() + Duration::from_secs(poll_secs);
            }
        });
    });
}
