#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod data;
mod platform;
mod tray;
mod ui;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use chrono::Utc;
use gpui_kit::*;

use crate::data::config::{load_config, read_kettu_proxy};
use crate::data::fetch::{
    fetch_all_accounts, fetch_local_cache_boot_snapshot, fetch_single_account,
};
use crate::data::model::{AccountQuota, AppConfig, MotionMode};
use crate::data::updater::{
    APP_VERSION, UpdateCommand, UpdateEvent, check_latest_release, detect_install_kind,
    download_and_apply_update, is_newer_version, now_update_epoch_secs,
};
use crate::platform::system_integration::{
    acquire_single_instance_lock, ensure_toast_identity_registered, read_windows_system_proxy,
    reconcile_launch_at_login_on_startup, set_process_app_user_model_id,
};
use crate::platform::win32::PlatformEvent;
use crate::tray::{TrayAction, init_system_tray};
use crate::ui::edge_window::spawn_edge_dock_window;
use crate::ui::panel_window::spawn_panel_window;
use crate::ui::store::AppStore;
use crate::ui::theme::apply_winui_dark_theme;
use crate::ui::views::edge_tooltip::spawn_edge_tooltip_window;

static APP_QUITTING: AtomicBool = AtomicBool::new(false);
static REFRESH_REQUEST_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn next_refresh_request_seq() -> u64 {
    loop {
        let seq = REFRESH_REQUEST_SEQ.fetch_add(1, Ordering::SeqCst);
        if seq != 0 {
            return seq;
        }
    }
}

pub fn is_app_quitting() -> bool {
    APP_QUITTING.load(Ordering::SeqCst)
}

pub fn set_app_quitting(quitting: bool) {
    APP_QUITTING.store(quitting, Ordering::SeqCst);
}

#[derive(Clone)]
pub struct RefreshCommand {
    pub request_seq: u64,
    pub force_direct: bool,
    pub config_only: bool,
    pub target_account_id: Option<String>,
    pub config: AppConfig,
}

#[derive(Debug, Clone)]
pub enum QuotaUpdatePayload {
    BootWarmup(Vec<AccountQuota>),
    Full {
        quotas: Vec<AccountQuota>,
        request_seq: u64,
        fingerprints: std::collections::HashMap<String, data::model::AccountConnectionFingerprint>,
    },
    Single {
        account_id: String,
        request_seq: u64,
        fingerprint: Option<data::model::AccountConnectionFingerprint>,
        quota: Option<Box<AccountQuota>>,
        error: Option<String>,
    },
}

#[derive(Clone)]
pub struct AppChannels {
    pub cmd_tx: async_channel::Sender<RefreshCommand>,
    pub quota_rx: async_channel::Receiver<QuotaUpdatePayload>,
    pub update_tx: async_channel::Sender<UpdateCommand>,
    pub update_rx: async_channel::Receiver<UpdateEvent>,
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
    // 建窗与初始化托盘前在主线程同步声明进程 AppUserModelID，消除与 UI 线程的竞态
    set_process_app_user_model_id();
    let start_minimized = std::env::args().any(|arg| arg == "--minimized");
    let initial_config = load_config();
    let launch_at_login_enabled = initial_config.appearance.launch_at_login;
    std::thread::spawn(move || {
        ensure_toast_identity_registered();
        reconcile_launch_at_login_on_startup(launch_at_login_enabled);
    });
    let kettu_proxy = read_kettu_proxy();
    let windows_proxy = read_windows_system_proxy();
    let install_kind = detect_install_kind();

    let (cmd_tx, cmd_rx) = async_channel::unbounded::<RefreshCommand>();
    let (quota_tx, quota_rx) = async_channel::unbounded::<QuotaUpdatePayload>();
    let (update_cmd_tx, update_cmd_rx) = async_channel::unbounded::<UpdateCommand>();
    let (update_event_tx, update_event_rx) = async_channel::unbounded::<UpdateEvent>();
    let (tray_tx, tray_rx) = async_channel::unbounded::<TrayAction>();
    let (platform_tx, platform_rx) = async_channel::unbounded::<PlatformEvent>();

    // 系统托盘须在主线程创建并存活至进程退出
    init_system_tray(tray_tx.clone());

    // 后台 tokio 采集与更新运行时（支持设置页动态轮询间隔、睡眠唤醒 2.5s 自动重刷与应用内代理更新，UI 渲染线程零 I/O）
    spawn_background_worker(
        initial_config.clone(),
        cmd_rx,
        quota_tx,
        update_cmd_rx,
        update_event_tx,
    );

    let channels = AppChannels {
        cmd_tx,
        quota_rx,
        update_tx: update_cmd_tx,
        update_rx: update_event_rx,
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
                AppStore::new(
                    initial_config,
                    kettu_proxy,
                    windows_proxy,
                    install_kind,
                    channels,
                    start_minimized,
                    cx,
                )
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
    update_cmd_rx: async_channel::Receiver<UpdateCommand>,
    update_event_tx: async_channel::Sender<UpdateEvent>,
) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to create tokio runtime");

        runtime.block_on(async move {
            // 独立的异步更新通道协程：与配额轮询共用同一 Tokio 线程，下载任务按单活管理（新下载自动中止旧任务）
            tokio::spawn(async move {
                let mut active_download: Option<tokio::task::JoinHandle<()>> = None;
                while let Ok(command) = update_cmd_rx.recv().await {
                    let tx = update_event_tx.clone();
                    match command {
                        UpdateCommand::Check {
                            op_id,
                            config,
                            manual,
                        } => {
                            tokio::spawn(async move {
                                run_update_check(op_id, config, manual, &tx).await;
                            });
                        }
                        UpdateCommand::DownloadAndApply {
                            op_id,
                            config,
                            release,
                            install_kind,
                            cancel,
                        } => {
                            if let Some(prev) = active_download.take() {
                                prev.abort();
                            }
                            active_download = Some(tokio::spawn(async move {
                                download_and_apply_update(
                                    op_id,
                                    &config,
                                    &release,
                                    install_kind,
                                    cancel,
                                    &tx,
                                )
                                .await;
                            }));
                        }
                    }
                }
            });

            let mut latest_config = initial_config;
            // 冷启动先 3ms 推一帧本地 L1/L2 预热快照点亮界面（不触发通知也不提前结束首轮刷新态）
            if let Some(boot_snapshot) = fetch_local_cache_boot_snapshot(&latest_config) {
                let _ = quota_tx
                    .send(QuotaUpdatePayload::BootWarmup(boot_snapshot))
                    .await;
            }
            let mut poll_secs = latest_config.appearance.auto_poll_secs.max(15);
            let mut sleep_start_wall = Utc::now().timestamp();
            let mut next_poll_at = tokio::time::Instant::now() + Duration::from_secs(poll_secs);

            loop {
                let (
                    mut force_direct,
                    mut need_full_fetch,
                    mut full_request_seq,
                    target_account,
                    woke_from_sleep,
                ) = tokio::select! {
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
                            let is_full = !command.config_only && command.target_account_id.is_none();
                            (
                                command.force_direct,
                                is_full,
                                if is_full { command.request_seq } else { 0 },
                                command.target_account_id.map(|id| (id, command.request_seq)),
                                false,
                            )
                        }
                        Err(_) => break,
                    },
                    _ = tokio::time::sleep_until(next_poll_at) => {
                        let wall_delta = Utc::now().timestamp() - sleep_start_wall;
                        let slept_beyond = wall_delta >= poll_secs as i64 + 15;
                        (false, true, next_refresh_request_seq(), None, slept_beyond)
                    }
                };

                let spawn_single = |account_id: String,
                                    request_seq: u64,
                                    cfg: AppConfig,
                                    tx: async_channel::Sender<QuotaUpdatePayload>| {
                    let fingerprint = cfg
                        .accounts
                        .iter()
                        .find(|acc| acc.id == account_id)
                        .map(|acc| acc.connection_fingerprint());
                    tokio::spawn(async move {
                        let payload = match fetch_single_account(&cfg, &account_id).await {
                            Ok(quota) => QuotaUpdatePayload::Single {
                                account_id,
                                request_seq,
                                fingerprint,
                                quota: Some(Box::new(quota)),
                                error: None,
                            },
                            Err(err) => QuotaUpdatePayload::Single {
                                account_id,
                                request_seq,
                                fingerprint,
                                quota: None,
                                error: Some(err),
                            },
                        };
                        let _ = tx.send(payload).await;
                    });
                };

                // 单账号定向刷新仅并发拉取该单个账号，绝不连带请求其余账号，也不重置后台自动轮询计时
                if let Some((account_id, req_seq)) = target_account {
                    spawn_single(account_id, req_seq, latest_config.clone(), quota_tx.clone());
                    continue;
                }

                // 合并通道内堆积的后续配置同步/全量刷新指令，避免设置页连续点击触发多次重复全量拉取
                while let Ok(next_cmd) = cmd_rx.try_recv() {
                    let next_poll_secs = next_cmd.config.appearance.auto_poll_secs.max(15);
                    if next_poll_secs != poll_secs {
                        poll_secs = next_poll_secs;
                        sleep_start_wall = Utc::now().timestamp();
                        next_poll_at =
                            tokio::time::Instant::now() + Duration::from_secs(poll_secs);
                    }
                    latest_config = next_cmd.config;
                    if let Some(account_id) = next_cmd.target_account_id {
                        spawn_single(
                            account_id,
                            next_cmd.request_seq,
                            latest_config.clone(),
                            quota_tx.clone(),
                        );
                    } else if !next_cmd.config_only {
                        need_full_fetch = true;
                        force_direct |= next_cmd.force_direct;
                        full_request_seq = full_request_seq.max(next_cmd.request_seq);
                    }
                }

                if !need_full_fetch {
                    continue;
                }

                // 检测系统睡眠/休眠唤醒（墙钟跨度超预期 >= 15s），等待 2.5s 待网卡与代理恢复后再重刷
                if woke_from_sleep {
                    tokio::time::sleep(Duration::from_millis(2_500)).await;
                }

                let fingerprints: std::collections::HashMap<_, _> = latest_config
                    .accounts
                    .iter()
                    .map(|acc| (acc.id.clone(), acc.connection_fingerprint()))
                    .collect();
                let results = fetch_all_accounts(&latest_config, force_direct).await;
                let _ = quota_tx
                    .send(QuotaUpdatePayload::Full {
                        quotas: results,
                        request_seq: full_request_seq,
                        fingerprints,
                    })
                    .await;
                sleep_start_wall = Utc::now().timestamp();
                next_poll_at = tokio::time::Instant::now() + Duration::from_secs(poll_secs);
            }
        });
    });
}

async fn run_update_check(
    op_id: u64,
    config: crate::data::model::UpdateConfig,
    manual: bool,
    tx: &async_channel::Sender<UpdateEvent>,
) {
    let _ = tx.send(UpdateEvent::Checking { op_id, manual }).await;
    match check_latest_release(&config).await {
        Ok((release, via_proxy)) => {
            let checked_at = now_update_epoch_secs();
            if is_newer_version(APP_VERSION, &release.version) {
                let _ = tx
                    .send(UpdateEvent::UpdateAvailable {
                        op_id,
                        release: Box::new(release),
                        checked_at,
                        via_proxy,
                        manual,
                    })
                    .await;
            } else {
                let _ = tx
                    .send(UpdateEvent::UpToDate {
                        op_id,
                        latest: release.version,
                        checked_at,
                        via_proxy,
                        manual,
                    })
                    .await;
            }
        }
        Err(message) => {
            let _ = tx
                .send(UpdateEvent::CheckFailed {
                    op_id,
                    message,
                    manual,
                })
                .await;
        }
    }
}
