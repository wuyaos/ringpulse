//! 全局唯一响应式状态中心 `Entity<AppStore>`：
//! - 统一持有配置、实时配额、高亮定位账号、双窗状态、悬浮卡片状态与后台通道泵；
//! - 所有设置项支持 Win11 原生 Instant Apply：即时驱动 `EdgeDockWindow` / `PanelWindow` / `EdgeTooltipPopup` 并 300ms 防抖异步落盘。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::data::cache::build_tier_badge;
use crate::data::config::{read_kettu_proxy, resolve_account_accent};
use crate::data::model::{
    AccountQuota, AgyPoolView, AppConfig, AppearanceConfig, CenterPctMode, DockSide,
    EdgeCountdownMode, MotionMode, ProviderKind, QuotaWindow, UpdateConfig, ViewMode, WindowMode,
};
use crate::data::updater::{
    InstallKind, ReleaseInfo, UpdateCancelToken, UpdateCommand, UpdateEvent, UpdateStatus,
    now_update_epoch_secs, resolve_update_proxy, should_auto_check_now,
};
use crate::platform::system_integration::{
    dispatch_quota_toasts, read_windows_system_proxy, send_windows_toast, sync_launch_at_login,
};
use crate::platform::win32::{self, PlatformEvent};
use crate::tray::{TrayAction, update_tray_indicator};
use crate::ui::color_ladder::resolve_countdown_tone;
use crate::ui::format::{
    format_account_clipboard_summary, format_compact_dual_line, format_tray_tooltip,
    format_ultra_short_unit, now_unix_secs,
};
use crate::ui::theme;
use crate::ui::views::context_menu::{
    ContextMenuSnapshot, is_context_menu_open, open_context_menu_window,
};
use crate::ui::views::edge_dock::filter_edge_dock_accounts;
use crate::ui::views::settings_view::SettingsSection;
use crate::{AppChannels, QuotaUpdatePayload, RefreshCommand};

const SINGLE_REFRESH_COOLDOWN_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClockTickMode {
    Stopped,
    EdgeOnChange,
    LiveSeconds,
}

fn edge_window_display_changed(
    win: &QuotaWindow,
    inline: bool,
    prev_secs: i64,
    next_secs: i64,
) -> bool {
    if resolve_countdown_tone(win, prev_secs) != resolve_countdown_tone(win, next_secs) {
        return true;
    }
    if inline {
        format_ultra_short_unit(win, prev_secs) != format_ultra_short_unit(win, next_secs)
    } else {
        format_compact_dual_line(win, prev_secs) != format_compact_dual_line(win, next_secs)
    }
}

/// 检测是否有活跃窗口在 `prev_secs -> next_secs` 之间刚好跨过重置点（单次触发新周期拉取）
pub(crate) fn has_window_crossed_reset_between(
    quotas: &[AccountQuota],
    prev_secs: i64,
    next_secs: i64,
) -> bool {
    if next_secs <= prev_secs {
        return false;
    }
    quotas.iter().any(|quota| {
        quota.pools.iter().any(|pool| {
            [&pool.short_window, &pool.long_window]
                .into_iter()
                .flatten()
                .any(|win| {
                    !win.is_unused_idle()
                        && win.reset_at.is_some_and(|reset_secs| {
                            prev_secs < reset_secs && reset_secs <= next_secs
                        })
                })
        })
    })
}

/// 判断微签栏或设置页的可见时间文案/色阶是否在 `prev_secs -> next_secs` 之间发生实际变化，
/// 实现分钟级倒计时零延迟翻页且无变化时零 D3D11 重绘
pub(crate) fn has_edge_clock_display_changed(
    quotas: &[AccountQuota],
    agy_pool_view: AgyPoolView,
    countdown_mode: EdgeCountdownMode,
    center_pct_mode: CenterPctMode,
    settings_open: bool,
    prev_secs: i64,
    next_secs: i64,
) -> bool {
    if next_secs == prev_secs {
        return false;
    }
    if (next_secs - prev_secs).abs() >= 60 {
        return true;
    }
    if settings_open && prev_secs / 60 != next_secs / 60 {
        return true;
    }
    let inline = countdown_mode == EdgeCountdownMode::DualInline;
    for quota in quotas {
        match countdown_mode {
            EdgeCountdownMode::DualStacked | EdgeCountdownMode::DualInline => {
                let (short_opt, long_opt) =
                    quota.resolve_concentric_windows_for_edge(agy_pool_view);
                if let (Some(short_w), Some(long_w)) = (short_opt, long_opt) {
                    if edge_window_display_changed(short_w, inline, prev_secs, next_secs)
                        || edge_window_display_changed(long_w, inline, prev_secs, next_secs)
                    {
                        return true;
                    }
                    continue;
                }
            }
            EdgeCountdownMode::SingleFocus => {}
        }
        let prev_focus = quota
            .resolve_display_focus_window_for_edge(center_pct_mode, agy_pool_view, prev_secs)
            .map(|(_, win)| win);
        let next_focus = quota
            .resolve_display_focus_window_for_edge(center_pct_mode, agy_pool_view, next_secs)
            .map(|(_, win)| win);
        if prev_focus != next_focus {
            return true;
        }
        if let Some(win) = next_focus
            && edge_window_display_changed(win, false, prev_secs, next_secs)
        {
            return true;
        }
    }
    false
}

/// 单账号刷新原地合并与失败无损保底（纯逻辑，供 AppStore 与单元测试共用）
pub fn merge_single_account_quota_update(
    quotas: &mut Vec<AccountQuota>,
    transient_retry_ids: &mut HashSet<String>,
    account_id: &str,
    incoming: Option<AccountQuota>,
    error: Option<String>,
) -> bool {
    if let Some(new_quota) = incoming
        && !new_quota.pools.is_empty()
        && error.is_none()
    {
        transient_retry_ids.remove(account_id);
        if let Some(existing) = quotas.iter_mut().find(|item| item.account_id == account_id) {
            *existing = new_quota;
        } else {
            quotas.push(new_quota);
        }
        return true;
    }

    transient_retry_ids.insert(account_id.to_string());
    if let Some(existing) = quotas.iter_mut().find(|item| item.account_id == account_id) {
        // 既有有效配额快照严禁清空或覆盖；仅在尚无任何有效池数据时记录报错提示
        if existing.pools.is_empty()
            && let Some(err_msg) = error
        {
            existing.error = Some(err_msg);
        }
    }
    false
}

const DUPLICATE_EMAIL_WARNING_PREFIX: &str = "疑似串号：";

/// 同服务商重复邮箱自检：当多个启用实例解析出相同 `raw_email`（例如旧版串号覆盖了隔离目录 Token）时，
/// 保留主实例（优先默认无后缀实例）正常展示，为其余重复实例附加橙色告警提示；重登分化后自动清除。
pub(crate) fn annotate_duplicate_provider_emails(list: &mut [AccountQuota]) {
    for quota in list.iter_mut() {
        if quota
            .error
            .as_deref()
            .is_some_and(|msg| msg.starts_with(DUPLICATE_EMAIL_WARNING_PREFIX))
        {
            quota.error = None;
        }
    }

    let mut groups: HashMap<(ProviderKind, String), Vec<usize>> = HashMap::new();
    for (idx, quota) in list.iter().enumerate() {
        let Some(email) = quota
            .raw_email
            .as_deref()
            .map(str::trim)
            .filter(|val| !val.is_empty())
        else {
            continue;
        };
        groups
            .entry((quota.provider, email.to_ascii_lowercase()))
            .or_default()
            .push(idx);
    }

    for indices in groups.into_values() {
        if indices.len() < 2 {
            continue;
        }
        let primary_idx = indices
            .iter()
            .copied()
            .find(|&idx| list[idx].instance_tag.is_none())
            .unwrap_or(indices[0]);
        let primary_label = list[primary_idx]
            .instance_tag
            .as_deref()
            .map(|tag| format!("[{tag}]"))
            .unwrap_or_else(|| "默认账号".to_string());
        let warning = format!(
            "{DUPLICATE_EMAIL_WARNING_PREFIX}与{primary_label}同邮箱，请在 Kettu 重新登录该实例"
        );
        for idx in indices {
            if idx != primary_idx && list[idx].error.is_none() {
                list[idx].error = Some(warning.clone());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelMode {
    Hidden,
    Main,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanelSortMode {
    #[default]
    Custom,
    LowestRemaining,
    SoonestReset,
}

impl PanelSortMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Custom => "默认顺序",
            Self::LowestRemaining => "剩余最低",
            Self::SoonestReset => "最快重置",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Custom => Self::LowestRemaining,
            Self::LowestRemaining => Self::SoonestReset,
            Self::SoonestReset => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EdgeTooltipState {
    pub visible: bool,
    pub pinned: bool,
    pub account_id: Option<String>,
    pub slot_center_x: i32,
    pub slot_center_y: i32,
}

pub struct AppStore {
    pub config: AppConfig,
    pub quotas: Arc<Vec<AccountQuota>>,
    pub refreshing: bool,
    pub refreshing_account_ids: HashSet<String>,
    pub transient_retry_account_ids: HashSet<String>,
    pub single_refresh_errors: HashMap<String, String>,
    single_refresh_cooldown_ms: HashMap<String, u64>,
    last_full_refresh_seq: u64,
    in_flight_single_seq: HashMap<String, u64>,
    account_applied_seq: HashMap<String, u64>,
    pub active_provider_filter: Option<ProviderKind>,
    pub panel_sort_mode: PanelSortMode,
    pub clock_now_secs: i64,
    pub last_refresh_secs: Option<i64>,
    pub entrance_generation: u64,
    pub highlighted_account_id: Option<String>,
    pub focused_edge_account_id: Option<String>,
    pub highlight_until_ms: u64,
    pub panel_mode: PanelMode,
    pub panel_opened_from_edge: bool,
    pub settings_return_target: Option<(PanelMode, bool)>,
    pub requested_settings_section: Option<SettingsSection>,
    pub requested_edit_account_id: Option<String>,
    pub status_flash: Option<(String, Instant)>,
    status_flash_seq: u64,
    pub edge_user_hidden: bool,
    pub is_edge_retracted: bool,
    pub fullscreen_hidden: bool,
    pub edge_tooltip: EdgeTooltipState,
    pub detected_kettu_proxy: Option<String>,
    pub detected_windows_proxy: Option<String>,
    pub install_kind: InstallKind,
    pub update_status: UpdateStatus,
    update_op_id: u64,
    update_cancel_token: Option<UpdateCancelToken>,
    pub update_cancelling: bool,
    last_available_release: Option<(Box<ReleaseInfo>, Option<String>)>,
    pub channels: AppChannels,
    pub edge_sync_gen: u64,
    pub panel_sync_gen: u64,
    pub display_change_gen: u64,
    pub edge_snap_to_cursor_monitor: bool,
    pub panel_focus_gen: u64,
    pub material_gen: u64,
    pub context_menu_gen: u64,
    pub context_menu_window: Option<AnyWindowHandle>,
    last_save_seq: u64,
    saved_seq: Arc<std::sync::atomic::AtomicU64>,
    save_debounce_task: Option<Task<()>>,
    highlight_clear_task: Option<Task<()>>,
    status_flash_task: Option<Task<()>>,
    ticker_task: Option<Task<()>>,
    ticker_mode: ClockTickMode,
    has_initial_quota_snapshot: bool,
    notified_keys: HashSet<String>,
}

impl AppStore {
    pub fn new(
        initial_config: AppConfig,
        detected_kettu_proxy: Option<String>,
        detected_windows_proxy: Option<String>,
        install_kind: InstallKind,
        channels: AppChannels,
        start_minimized: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_panel_mode = match initial_config.appearance.window_mode {
            WindowMode::EdgeDock => PanelMode::Hidden,
            WindowMode::FloatingPanel => {
                if start_minimized {
                    PanelMode::Hidden
                } else {
                    PanelMode::Main
                }
            }
        };

        spawn_store_pump(channels.quota_rx.clone(), cx, Self::on_quotas_updated);
        spawn_store_pump(channels.update_rx.clone(), cx, Self::on_update_event);
        spawn_store_pump(channels.tray_rx.clone(), cx, Self::handle_tray_action);
        spawn_store_pump(
            channels.platform_rx.clone(),
            cx,
            Self::handle_platform_event,
        );

        // 启动 12 秒后由 AppStore 统一按实时配置触发 24h 节流静默检查（遵循用户最新开关/代理并走状态机守卫）
        cx.spawn(async move |weak_store, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(12))
                .await;
            let _ = weak_store.update(cx, |this, cx| {
                if should_auto_check_now(&this.config.update, now_update_epoch_secs()) {
                    this.trigger_update_check(false, cx);
                }
            });
        })
        .detach();

        let initial_retracted = start_minimized
            && initial_config.appearance.window_mode == WindowMode::EdgeDock
            && initial_config.appearance.edge_auto_hide;
        let mut store = Self {
            config: initial_config,
            quotas: Arc::new(Vec::new()),
            refreshing: true,
            refreshing_account_ids: HashSet::new(),
            transient_retry_account_ids: HashSet::new(),
            single_refresh_errors: HashMap::new(),
            single_refresh_cooldown_ms: HashMap::new(),
            last_full_refresh_seq: 0,
            in_flight_single_seq: HashMap::new(),
            account_applied_seq: HashMap::new(),
            active_provider_filter: None,
            panel_sort_mode: PanelSortMode::default(),
            clock_now_secs: now_unix_secs(),
            last_refresh_secs: None,
            entrance_generation: 1,
            highlighted_account_id: None,
            focused_edge_account_id: None,
            highlight_until_ms: 0,
            panel_mode: initial_panel_mode,
            panel_opened_from_edge: false,
            settings_return_target: None,
            requested_settings_section: None,
            requested_edit_account_id: None,
            status_flash: None,
            status_flash_seq: 0,
            edge_user_hidden: false,
            is_edge_retracted: initial_retracted,
            fullscreen_hidden: false,
            edge_tooltip: EdgeTooltipState::default(),
            detected_kettu_proxy,
            detected_windows_proxy,
            install_kind,
            update_status: UpdateStatus::Idle,
            update_op_id: 0,
            update_cancel_token: None,
            update_cancelling: false,
            last_available_release: None,
            channels,
            edge_sync_gen: 1,
            panel_sync_gen: 1,
            display_change_gen: 0,
            edge_snap_to_cursor_monitor: false,
            panel_focus_gen: 1,
            material_gen: 1,
            context_menu_gen: 0,
            context_menu_window: None,
            last_save_seq: 0,
            saved_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            save_debounce_task: None,
            highlight_clear_task: None,
            status_flash_task: None,
            ticker_task: None,
            ticker_mode: ClockTickMode::Stopped,
            has_initial_quota_snapshot: false,
            notified_keys: HashSet::new(),
        };
        store.sync_clock_ticker(cx);
        store.request_refresh(false);
        store
    }

    /// 当前是否应显示独立常驻的贴边微签栏（打开主面板、设置页或托盘浮层时均保持为 true！）
    pub fn edge_should_be_visible(&self) -> bool {
        self.config.appearance.window_mode == WindowMode::EdgeDock && !self.edge_user_hidden
    }

    pub fn is_account_highlighted(&self, account_id: &str) -> bool {
        self.highlighted_account_id.as_deref() == Some(account_id)
            && win32::now_epoch_ms() < self.highlight_until_ms
    }

    pub fn is_account_in_refresh_cooldown(&self, account_id: &str) -> bool {
        let now_ms = win32::now_epoch_ms();
        self.single_refresh_cooldown_ms
            .get(account_id)
            .is_some_and(|&last_ms| now_ms.saturating_sub(last_ms) < SINGLE_REFRESH_COOLDOWN_MS)
    }

    pub fn resolve_next_refresh_in_secs(&self) -> u64 {
        let poll_secs = self.config.appearance.auto_poll_secs.max(15);
        let Some(last_secs) = self.last_refresh_secs else {
            return poll_secs;
        };
        let elapsed = (self.clock_now_secs - last_secs).max(0) as u64;
        poll_secs.saturating_sub(elapsed)
    }

    fn compute_edge_geometry_signature(&self) -> (usize, usize, bool) {
        let app = &self.config.appearance;
        let (visible, idle_count) =
            filter_edge_dock_accounts(&self.quotas, app.collapse_idle_in_dock);
        let dual_cnt = visible
            .iter()
            .filter(|quota| {
                let (short_w, long_w) =
                    quota.resolve_concentric_windows_for_edge(app.agy_pool_view);
                short_w.is_some() && long_w.is_some()
            })
            .count();
        (visible.len(), dual_cnt, idle_count > 0)
    }

    fn next_refresh_seq(&self) -> u64 {
        crate::next_refresh_request_seq()
    }

    pub fn request_refresh(&mut self, force_direct: bool) {
        let seq = self.next_refresh_seq();
        self.last_full_refresh_seq = seq;
        let _ = self.channels.cmd_tx.try_send(RefreshCommand {
            request_seq: seq,
            force_direct,
            config_only: false,
            target_account_id: None,
            config: self.config.clone(),
        });
    }

    /// 将最新配置静默同步给后台采集协程（不触发网络请求，防止 60s 轮询用旧配置覆盖用户元数据修改）
    pub fn sync_config_to_worker(&mut self) {
        let seq = self.next_refresh_seq();
        let _ = self.channels.cmd_tx.try_send(RefreshCommand {
            request_seq: seq,
            force_direct: false,
            config_only: true,
            target_account_id: None,
            config: self.config.clone(),
        });
    }

    pub fn trigger_force_refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshing = true;
        self.request_refresh(true);
        cx.notify();
    }

    /// 独立触发单个订阅账号刷新（含 5s 防连点冷却，仅拉取该单个账号）
    pub fn trigger_single_account_refresh(&mut self, account_id: String, cx: &mut Context<Self>) {
        if self.refreshing_account_ids.contains(&account_id) {
            return;
        }
        let now_ms = win32::now_epoch_ms();
        if let Some(&last_ms) = self.single_refresh_cooldown_ms.get(&account_id)
            && now_ms.saturating_sub(last_ms) < SINGLE_REFRESH_COOLDOWN_MS
        {
            return;
        }
        let seq = self.next_refresh_seq();
        self.single_refresh_cooldown_ms
            .insert(account_id.clone(), now_ms);
        self.refreshing_account_ids.insert(account_id.clone());
        self.in_flight_single_seq.insert(account_id.clone(), seq);
        self.transient_retry_account_ids.remove(&account_id);
        self.single_refresh_errors.remove(&account_id);
        let _ = self.channels.cmd_tx.try_send(RefreshCommand {
            request_seq: seq,
            force_direct: true,
            config_only: false,
            target_account_id: Some(account_id),
            config: self.config.clone(),
        });
        cx.notify();
    }

    /// Win11 原生 Instant Apply —— 任何外观/停靠/通知开关点击立即生效并 300ms 防抖异步落盘
    pub fn mutate_appearance(
        &mut self,
        cx: &mut Context<Self>,
        mutator: impl FnOnce(&mut AppearanceConfig),
    ) {
        let prev = self.config.appearance.clone();
        mutator(&mut self.config.appearance);
        self.config.appearance.backdrop_opacity_pct =
            self.config.appearance.backdrop_opacity_pct.min(100);
        let next = self.config.appearance.clone();

        if next.material != prev.material || next.backdrop_opacity_pct != prev.backdrop_opacity_pct
        {
            theme::sync_theme_background(next.material, next.backdrop_opacity_pct, cx);
            self.material_gen = self.material_gen.wrapping_add(1);
        }
        if next.motion_mode != prev.motion_mode {
            cx.set_reduce_motion(next.motion_mode == MotionMode::Off);
        }
        if next.global_hotkey != prev.global_hotkey
            && let Some(hwnd) = win32::panel_hwnd()
        {
            win32::set_global_hotkey(hwnd, next.global_hotkey);
        }
        if next.launch_at_login != prev.launch_at_login {
            let enabled = next.launch_at_login;
            std::thread::spawn(move || {
                let _ = sync_launch_at_login(enabled);
            });
        }
        if next.window_mode != prev.window_mode {
            if next.window_mode == WindowMode::EdgeDock {
                self.edge_user_hidden = false;
                self.is_edge_retracted = false;
            } else {
                self.edge_tooltip.visible = false;
            }
        }
        if !next.edge_auto_hide && self.is_edge_retracted {
            self.is_edge_retracted = false;
        }
        if next.view_mode != prev.view_mode {
            update_tray_indicator(
                &self.quotas,
                &format_tray_tooltip(&self.quotas, next.view_mode),
            );
        }
        if next.auto_poll_secs != prev.auto_poll_secs {
            self.request_refresh(false);
        }

        self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
        self.panel_sync_gen = self.panel_sync_gen.wrapping_add(1);
        self.schedule_debounced_save(cx);
        self.sync_clock_ticker(cx);
        cx.notify();
    }

    /// 按当前 `config.accounts` 过滤停用/已删账号、重排顺序、刷新元数据并重算同服务商重复邮箱自检
    fn reconcile_quotas_with_config(
        config: &AppConfig,
        list: &mut Vec<AccountQuota>,
        cleared_tier_account_id: Option<&str>,
    ) {
        let enabled_order: HashMap<&str, usize> = config
            .accounts
            .iter()
            .filter(|item| item.enabled)
            .enumerate()
            .map(|(idx, item)| (item.id.as_str(), idx))
            .collect();
        list.retain(|quota| {
            enabled_order.contains_key(quota.account_id.as_str())
                && config
                    .accounts
                    .iter()
                    .find(|item| item.id == quota.account_id)
                    .is_some_and(|account| account.provider == quota.provider)
        });
        list.sort_by_key(|quota| {
            enabled_order
                .get(quota.account_id.as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
        for quota in list.iter_mut() {
            if let Some(account) = config
                .accounts
                .iter()
                .find(|item| item.id == quota.account_id)
            {
                let accent = resolve_account_accent(config, account);
                let detected_tier =
                    build_tier_badge(quota.plan_label.as_deref(), quota.plan_tier.as_deref());
                let has_custom_tier = account
                    .tier_override
                    .as_deref()
                    .is_some_and(|val| !val.trim().is_empty());
                if cleared_tier_account_id == Some(account.id.as_str()) {
                    quota.tier_badge = detected_tier.clone();
                } else if !has_custom_tier && detected_tier.is_none() {
                    quota.tier_badge = None;
                }
                quota.apply_account_metadata(account, accent, detected_tier);
            }
        }
        annotate_duplicate_provider_emails(list);
    }

    /// 将账号显示元数据、启停与顺序变更 0 延迟原地同步到内存 `quotas`（微签栏、主面板与托盘提示实时生效，无需等待网络请求）
    pub fn sync_quotas_metadata_from_config(
        &mut self,
        cleared_tier_account_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        Self::reconcile_quotas_with_config(
            &self.config,
            Arc::make_mut(&mut self.quotas),
            cleared_tier_account_id,
        );
        if let Some(filter_kind) = self.active_provider_filter
            && !self.quotas.iter().any(|q| q.provider == filter_kind)
        {
            self.active_provider_filter = None;
        }
        update_tray_indicator(
            &self.quotas,
            &format_tray_tooltip(&self.quotas, self.config.appearance.view_mode),
        );
        self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
        self.sync_config_to_worker();
        self.schedule_debounced_save(cx);
        cx.notify();
    }

    pub fn trigger_account_refresh(&mut self, cx: &mut Context<Self>) {
        self.refreshing = true;
        self.request_refresh(false);
        cx.notify();
    }

    /// 账号增删改/排序或网络策略更新：即时写回配置、原地元数据同步、防抖落盘并触发重刷
    pub fn mutate_config_and_refresh(
        &mut self,
        cx: &mut Context<Self>,
        mutator: impl FnOnce(&mut AppConfig),
    ) {
        mutator(&mut self.config);
        self.sync_quotas_metadata_from_config(None, cx);
        self.refreshing = true;
        self.request_refresh(false);
        cx.notify();
    }

    pub fn schedule_debounced_save(&mut self, cx: &mut Context<Self>) {
        let seq = crate::data::config::next_config_save_seq();
        self.last_save_seq = seq;
        let saved_seq = Arc::clone(&self.saved_seq);
        self.save_debounce_task = Some(cx.spawn(async move |weak_store, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let config_to_save = weak_store
                .update(cx, |this, _| {
                    (this.last_save_seq == seq).then(|| this.config.clone())
                })
                .ok()
                .flatten();
            if let Some(config) = config_to_save {
                std::thread::spawn(move || {
                    if crate::data::config::save_config_with_seq(&config, seq).is_ok() {
                        saved_seq.fetch_max(seq, std::sync::atomic::Ordering::SeqCst);
                    }
                });
            }
        }));
    }

    /// 退出前同步落盘尚未完成或未触发 300ms 防抖的配置修改，防止热重启或立即退出时丢配置
    pub fn flush_config_save_now(&mut self) {
        self.save_debounce_task = None;
        if self.saved_seq.load(std::sync::atomic::Ordering::SeqCst) < self.last_save_seq {
            let seq = crate::data::config::next_config_save_seq();
            self.last_save_seq = seq;
            if crate::data::config::save_config_with_seq(&self.config, seq).is_ok() {
                self.saved_seq
                    .fetch_max(seq, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    fn set_highlighted_account(&mut self, account_id: Option<String>, cx: &mut Context<Self>) {
        self.highlighted_account_id = account_id;
        if self.highlighted_account_id.is_some() {
            self.highlight_until_ms = win32::now_epoch_ms().saturating_add(1_800);
            self.highlight_clear_task = Some(cx.spawn(async move |weak_store, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1_850))
                    .await;
                let _ = weak_store.update(cx, |this, cx| {
                    if win32::now_epoch_ms() >= this.highlight_until_ms {
                        this.highlighted_account_id = None;
                        cx.notify();
                    }
                });
            }));
        } else {
            self.highlight_until_ms = 0;
            self.highlight_clear_task = None;
        }
    }

    /// 悬停圆环仅在完整主面板/设置未展开且未固定单卡时显示独立单卡小弹窗，杜绝双窗叠弹混乱
    pub fn show_edge_tooltip(
        &mut self,
        account_id: String,
        slot_center_x: i32,
        slot_center_y: i32,
        cx: &mut Context<Self>,
    ) {
        if is_context_menu_open()
            || self.is_edge_retracted
            || self.fullscreen_hidden
            || self.edge_tooltip.pinned
            || matches!(self.panel_mode, PanelMode::Main | PanelMode::Settings)
        {
            return;
        }
        let unchanged = self.edge_tooltip.visible
            && self.edge_tooltip.account_id.as_deref() == Some(account_id.as_str())
            && (self.edge_tooltip.slot_center_x - slot_center_x).abs() <= 2
            && (self.edge_tooltip.slot_center_y - slot_center_y).abs() <= 2;
        if unchanged {
            return;
        }
        self.edge_tooltip = EdgeTooltipState {
            visible: true,
            pinned: false,
            account_id: Some(account_id),
            slot_center_x,
            slot_center_y,
        };
        self.sync_clock_ticker(cx);
        cx.notify();
    }

    /// 左键单击贴边微签圆环：固定或取消固定该账号的紧凑单卡（不弹整个主面板）
    pub fn toggle_pin_edge_tooltip(
        &mut self,
        account_id: String,
        slot_center_x: i32,
        slot_center_y: i32,
        cx: &mut Context<Self>,
    ) {
        if is_context_menu_open()
            || self.is_edge_retracted
            || self.fullscreen_hidden
            || matches!(self.panel_mode, PanelMode::Main | PanelMode::Settings)
        {
            return;
        }
        if self.edge_tooltip.visible
            && self.edge_tooltip.pinned
            && self.edge_tooltip.account_id.as_deref() == Some(account_id.as_str())
        {
            self.hide_edge_tooltip(cx);
            return;
        }
        self.edge_tooltip = EdgeTooltipState {
            visible: true,
            pinned: true,
            account_id: Some(account_id),
            slot_center_x,
            slot_center_y,
        };
        self.sync_clock_ticker(cx);
        cx.notify();
    }

    pub fn hide_edge_tooltip(&mut self, cx: &mut Context<Self>) {
        if self.edge_tooltip.visible || self.edge_tooltip.pinned {
            self.edge_tooltip.visible = false;
            self.edge_tooltip.pinned = false;
            self.sync_clock_ticker(cx);
            cx.notify();
        }
    }

    /// 关闭当前残留的独立右键快捷菜单窗，并递增代数取消任何在途异步弹出
    pub fn close_context_menu(&mut self, cx: &mut Context<Self>) {
        self.context_menu_gen = self.context_menu_gen.wrapping_add(1);
        if let Some(handle) = self.context_menu_window.take() {
            cx.spawn(async move |_, cx| {
                let _ = handle.update(cx, |_, window, _| {
                    window.remove_window();
                });
            })
            .detach();
        }
    }

    /// 关闭独立 PanelWindow（仅隐藏自身，绝不影响屏幕边常驻的 EdgeDockWindow！）
    pub fn hide_panel(&mut self, cx: &mut Context<Self>) {
        self.close_context_menu(cx);
        self.panel_mode = PanelMode::Hidden;
        self.panel_opened_from_edge = false;
        self.settings_return_target = None;
        self.requested_settings_section = None;
        self.requested_edit_account_id = None;
        self.highlighted_account_id = None;
        self.focused_edge_account_id = None;
        self.panel_sync_gen = self.panel_sync_gen.wrapping_add(1);
        self.sync_clock_ticker(cx);
        cx.notify();
    }

    fn activate_panel(
        &mut self,
        mode: PanelMode,
        from_edge: bool,
        bump_entrance: bool,
        cx: &mut Context<Self>,
    ) {
        self.close_context_menu(cx);
        self.hide_edge_tooltip(cx);
        self.panel_mode = mode;
        self.panel_opened_from_edge = from_edge;
        self.focused_edge_account_id = None;
        self.set_highlighted_account(None, cx);
        if bump_entrance {
            self.entrance_generation = self.entrance_generation.wrapping_add(1);
        }
        self.panel_sync_gen = self.panel_sync_gen.wrapping_add(1);
        self.panel_focus_gen = self.panel_focus_gen.wrapping_add(1);
        self.sync_clock_ticker(cx);
        self.refresh_detected_proxies_async(cx);
        cx.notify();
    }

    pub fn open_main_panel(&mut self, from_edge: bool, cx: &mut Context<Self>) {
        let bump_entrance = self.panel_mode != PanelMode::Main;
        self.activate_panel(PanelMode::Main, from_edge, bump_entrance, cx);
    }

    /// 打开/激活主面板并滚动聚焦 + 脉冲高亮指定账号卡片
    pub fn open_main_panel_focused(
        &mut self,
        account_id: String,
        from_edge: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(filter_kind) = self.active_provider_filter
            && self
                .quotas
                .iter()
                .find(|q| q.account_id == account_id)
                .is_some_and(|q| q.provider != filter_kind)
        {
            self.active_provider_filter = None;
        }
        let bump_entrance = self.panel_mode != PanelMode::Main;
        self.activate_panel(PanelMode::Main, from_edge, bump_entrance, cx);
        self.focused_edge_account_id = Some(account_id.clone());
        self.set_highlighted_account(Some(account_id), cx);
        cx.notify();
    }

    pub fn open_settings_panel(&mut self, cx: &mut Context<Self>) {
        if self.panel_mode != PanelMode::Settings {
            self.settings_return_target = match self.panel_mode {
                PanelMode::Main => Some((PanelMode::Main, self.panel_opened_from_edge)),
                PanelMode::Hidden | PanelMode::Settings => None,
            };
        }
        self.activate_panel(PanelMode::Settings, false, false, cx);
    }

    /// 跳转到设置页「账号管理」并预选指定账号进入编辑态
    pub fn open_account_in_settings(&mut self, account_id: String, cx: &mut Context<Self>) {
        self.requested_settings_section = Some(SettingsSection::Accounts);
        self.requested_edit_account_id = Some(account_id);
        self.open_settings_panel(cx);
    }

    pub fn take_requested_edit_account_id(&mut self) -> Option<String> {
        self.requested_edit_account_id.take()
    }

    pub fn cycle_panel_sort_mode(&mut self, cx: &mut Context<Self>) {
        self.panel_sort_mode = self.panel_sort_mode.next();
        self.entrance_generation = self.entrance_generation.wrapping_add(1);
        cx.notify();
    }

    pub fn current_status_flash(&self) -> Option<&str> {
        let (msg, deadline) = self.status_flash.as_ref()?;
        (Instant::now() < *deadline).then_some(msg.as_str())
    }

    pub fn flash_status(
        &mut self,
        msg: impl Into<String>,
        duration: Duration,
        cx: &mut Context<Self>,
    ) {
        let deadline = Instant::now() + duration;
        self.status_flash_seq = self.status_flash_seq.wrapping_add(1);
        let seq = self.status_flash_seq;
        self.status_flash = Some((msg.into(), deadline));
        self.status_flash_task = Some(cx.spawn(async move |weak_store, cx| {
            cx.background_executor()
                .timer(duration + Duration::from_millis(50))
                .await;
            let _ = weak_store.update(cx, |this, cx| {
                if this.status_flash_seq == seq {
                    this.status_flash = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub fn copy_account_status(&mut self, account_id: &str, cx: &mut Context<Self>) {
        let Some(quota) = self.quotas.iter().find(|q| q.account_id == account_id) else {
            return;
        };
        let text = format_account_clipboard_summary(quota, self.config.appearance.view_mode);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.flash_status("✓ 已复制额度摘要", Duration::from_secs(2), cx);
    }

    pub fn toggle_notifications_enabled(&mut self, cx: &mut Context<Self>) {
        let mut next_enabled = false;
        self.mutate_appearance(cx, |app| {
            app.quota_notifications = !app.quota_notifications;
            next_enabled = app.quota_notifications;
        });
        let msg = if next_enabled {
            "已开启桌面通知"
        } else {
            "已静音桌面通知"
        };
        self.flash_status(msg, Duration::from_secs(2), cx);
    }

    pub fn open_about_panel(&mut self, cx: &mut Context<Self>) {
        self.requested_settings_section = Some(SettingsSection::About);
        self.open_settings_panel(cx);
    }

    /// 退出设置页时沿来源路径返回（主面板 / 托盘浮层 / 直接收起）
    pub fn return_from_settings(&mut self, cx: &mut Context<Self>) {
        match self.settings_return_target.take() {
            Some((PanelMode::Main, from_edge)) => self.open_main_panel(from_edge, cx),
            _ => self.hide_panel(cx),
        }
    }

    /// 右键快捷菜单支持在已打开态于新位置立即重定位，并可选绑定贴边右键命中的单账号
    pub fn open_context_menu_at(
        &mut self,
        x: i32,
        y: i32,
        target_account: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.hide_edge_tooltip(cx);
        let prev_handle = self.context_menu_window.take();
        let target_provider = target_account.as_ref().and_then(|(id, _)| {
            self.quotas
                .iter()
                .find(|q| q.account_id == *id)
                .map(|q| q.provider)
                .or_else(|| {
                    self.config
                        .accounts
                        .iter()
                        .find(|a| a.id == *id)
                        .map(|a| a.provider)
                })
        });
        let snapshot = ContextMenuSnapshot {
            material: self.config.appearance.material,
            backdrop_opacity_pct: self.config.appearance.backdrop_opacity_pct,
            agy_pool_view: self.config.appearance.agy_pool_view,
            is_main_panel_visible: self.panel_mode == PanelMode::Main,
            is_edge_dock_mode: self.config.appearance.window_mode == WindowMode::EdgeDock
                && !self.edge_user_hidden,
            edge_auto_hide: self.config.appearance.edge_auto_hide,
            view_mode: self.config.appearance.view_mode,
            available_update_version: self.available_update_version().map(ToString::to_string),
            target_account,
            target_provider,
            notifications_enabled: self.config.appearance.quota_notifications,
        };
        self.context_menu_gen = self.context_menu_gen.wrapping_add(1);
        let menu_gen = self.context_menu_gen;
        let weak_store = cx.entity().downgrade();
        open_context_menu_window(
            x,
            y,
            menu_gen,
            snapshot,
            self.channels.tray_tx.clone(),
            weak_store,
            cx,
        );
        // 先打开新右键菜单使 CONTEXT_MENU_OPEN_COUNT 递增后再移除旧窗，消除 is_context_menu_open() 归零空窗
        if let Some(old_handle) = prev_handle {
            cx.spawn(async move |weak_store, cx| {
                for _ in 0..20 {
                    let ready = weak_store
                        .update(cx, |store, _| {
                            store.context_menu_gen != menu_gen
                                || store.context_menu_window.is_some()
                        })
                        .unwrap_or(true);
                    if ready {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                }
                let _ = old_handle.update(cx, |_, window, _| {
                    window.remove_window();
                });
            })
            .detach();
        }
    }

    pub fn open_context_menu_at_cursor(
        &mut self,
        target_account: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if let Some((x, y)) = win32::get_cursor_screen_pos() {
            self.open_context_menu_at(x, y, target_account, cx);
        }
    }

    pub fn set_provider_filter(&mut self, provider: Option<ProviderKind>, cx: &mut Context<Self>) {
        if self.active_provider_filter != provider {
            self.active_provider_filter = provider;
            self.entrance_generation = self.entrance_generation.wrapping_add(1);
            cx.notify();
        }
    }

    pub fn set_dock_position(
        &mut self,
        side: DockSide,
        dock_x: Option<i32>,
        dock_y: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        self.config.appearance.dock_side = side;
        if side.is_horizontal() {
            if let Some(x) = dock_x {
                self.config.appearance.dock_x = Some(x);
            }
        } else if let Some(y) = dock_y {
            self.config.appearance.dock_y = Some(y);
        }
        self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
        self.sync_config_to_worker();
        self.schedule_debounced_save(cx);
        cx.notify();
    }

    pub fn set_edge_retracted(&mut self, retracted: bool, cx: &mut Context<Self>) {
        if self.is_edge_retracted != retracted {
            self.is_edge_retracted = retracted;
            if retracted {
                self.edge_tooltip.visible = false;
                self.edge_tooltip.pinned = false;
            }
            self.sync_clock_ticker(cx);
            cx.notify();
        }
    }

    pub fn set_fullscreen_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.fullscreen_hidden != hidden {
            self.fullscreen_hidden = hidden;
            if hidden {
                self.edge_tooltip.visible = false;
                self.edge_tooltip.pinned = false;
            }
            self.sync_clock_ticker(cx);
            cx.notify();
        }
    }

    /// 自适应多级时钟节流：
    /// - 隐藏态 / 全屏避让态 / 缩进态：彻底停表（0 唤醒）；
    /// - 微签栏展开或设置页打开：立即校时，并每秒轻量检测，仅在实际倒计时文案/色阶翻页时触发重绘（0s 延迟且无冗余 D3D11 重绘）；
    /// - 主面板 / 托盘浮层 / 悬停单卡激活态：立即校时并保持 1s/次 实时刷新。
    pub fn sync_clock_ticker(&mut self, cx: &mut Context<Self>) {
        let edge_active =
            self.edge_should_be_visible() && !self.is_edge_retracted && !self.fullscreen_hidden;
        let panel_live = self.panel_mode == PanelMode::Main;
        let settings_open = self.panel_mode == PanelMode::Settings;
        let desired_mode = if panel_live || (edge_active && self.edge_tooltip.visible) {
            ClockTickMode::LiveSeconds
        } else if edge_active || settings_open {
            ClockTickMode::EdgeOnChange
        } else {
            ClockTickMode::Stopped
        };
        if desired_mode == ClockTickMode::Stopped {
            self.ticker_task = None;
            self.ticker_mode = ClockTickMode::Stopped;
            return;
        }
        // 只要处于可见态（尤其从自动隐藏/全屏/睡眠唤醒时），立即将 clock_now_secs 对齐当前墙钟；若期间跨过重置点顺手补刷
        let prev_wall = self.clock_now_secs;
        let now_wall = now_unix_secs();
        self.clock_now_secs = now_wall;
        if has_window_crossed_reset_between(&self.quotas, prev_wall, now_wall) && !self.refreshing {
            self.request_refresh(false);
        }
        if self.ticker_task.is_some() && self.ticker_mode == desired_mode {
            return;
        }
        self.ticker_mode = desired_mode;
        self.ticker_task = Some(cx.spawn(async move |weak_store, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let alive = weak_store
                    .update(cx, |this, cx| {
                        let prev = this.clock_now_secs;
                        let now = now_unix_secs();
                        this.clock_now_secs = now;
                        if has_window_crossed_reset_between(&this.quotas, prev, now)
                            && !this.refreshing
                        {
                            this.request_refresh(false);
                        }
                        let should_notify = match desired_mode {
                            ClockTickMode::LiveSeconds => true,
                            ClockTickMode::EdgeOnChange => has_edge_clock_display_changed(
                                &this.quotas,
                                this.config.appearance.agy_pool_view,
                                this.config.appearance.edge_countdown_mode,
                                this.config.appearance.center_pct_mode,
                                this.panel_mode == PanelMode::Settings,
                                prev,
                                now,
                            ),
                            ClockTickMode::Stopped => false,
                        };
                        if should_notify {
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
    }

    fn on_quotas_updated(&mut self, payload: QuotaUpdatePayload, cx: &mut Context<Self>) {
        let prev_len = self.quotas.len();
        let prev_edge_sig = self.compute_edge_geometry_signature();
        match payload {
            QuotaUpdatePayload::BootWarmup(mut list) => {
                // 冷启动预热仅用于首屏点亮既有本地快照，不置 has_initial_quota_snapshot、不停止刷新动画
                if !self.has_initial_quota_snapshot && self.quotas.is_empty() {
                    Self::reconcile_quotas_with_config(&self.config, &mut list, None);
                    update_tray_indicator(
                        &list,
                        &format_tray_tooltip(&list, self.config.appearance.view_mode),
                    );
                    self.quotas = Arc::new(list);
                }
            }
            QuotaUpdatePayload::Full {
                quotas: list,
                request_seq,
                fingerprints,
            } => {
                // 逐账号校验连接配置指纹与请求序号：防止旧全量回包覆盖已切换凭据或刚完成单卡刷新的账号
                let prev_by_id: HashMap<&str, &AccountQuota> = self
                    .quotas
                    .iter()
                    .map(|q| (q.account_id.as_str(), q))
                    .collect();
                let mut filtered_list = Vec::with_capacity(list.len());
                for item in list {
                    let current_fp = self
                        .config
                        .accounts
                        .iter()
                        .find(|acc| acc.id == item.account_id)
                        .map(|acc| acc.connection_fingerprint());
                    let fp_stale = current_fp
                        .as_ref()
                        .zip(fingerprints.get(&item.account_id))
                        .is_some_and(|(cur, snap)| cur != snap);
                    let seq_stale = request_seq > 0
                        && self
                            .account_applied_seq
                            .get(&item.account_id)
                            .copied()
                            .unwrap_or(0)
                            > request_seq;
                    if fp_stale || seq_stale {
                        if let Some(prev_q) = prev_by_id.get(item.account_id.as_str()) {
                            filtered_list.push((*prev_q).clone());
                        }
                        continue;
                    }
                    if request_seq > 0 {
                        self.account_applied_seq
                            .insert(item.account_id.clone(), request_seq);
                    }
                    if !item.pools.is_empty() && item.error.is_none() {
                        self.transient_retry_account_ids.remove(&item.account_id);
                        self.single_refresh_errors.remove(&item.account_id);
                    }
                    filtered_list.push(item);
                }
                let mut list = filtered_list;
                Self::reconcile_quotas_with_config(&self.config, &mut list, None);
                if self.has_initial_quota_snapshot && self.config.appearance.quota_notifications {
                    dispatch_quota_toasts(&self.quotas, &list, &mut self.notified_keys);
                }
                self.has_initial_quota_snapshot = true;
                update_tray_indicator(
                    &list,
                    &format_tray_tooltip(&list, self.config.appearance.view_mode),
                );
                self.quotas = Arc::new(list);
                if request_seq >= self.last_full_refresh_seq {
                    self.refreshing = false;
                }
                self.clock_now_secs = now_unix_secs();
                self.last_refresh_secs = Some(self.clock_now_secs);
            }
            QuotaUpdatePayload::Single {
                account_id,
                request_seq,
                fingerprint,
                quota,
                error,
            } => {
                if self.in_flight_single_seq.get(&account_id).copied() == Some(request_seq) {
                    self.in_flight_single_seq.remove(&account_id);
                    self.refreshing_account_ids.remove(&account_id);
                }
                let active_account = self
                    .config
                    .accounts
                    .iter()
                    .find(|item| item.id == account_id && item.enabled)
                    .cloned();
                let Some(account) = active_account else {
                    cx.notify();
                    return;
                };
                // 若在途期间用户修改了账号凭据，或已有更新序号结果落地，直接丢弃过期回包
                let fp_stale = fingerprint
                    .as_ref()
                    .is_some_and(|snap| snap != &account.connection_fingerprint());
                let seq_stale = request_seq > 0
                    && self
                        .account_applied_seq
                        .get(&account_id)
                        .copied()
                        .unwrap_or(0)
                        > request_seq;
                if fp_stale || seq_stale {
                    cx.notify();
                    return;
                }
                if request_seq > 0 {
                    self.account_applied_seq
                        .insert(account_id.clone(), request_seq);
                }
                let prepared_quota = quota.map(|mut boxed| {
                    let accent = resolve_account_accent(&self.config, &account);
                    let detected_tier =
                        build_tier_badge(boxed.plan_label.as_deref(), boxed.plan_tier.as_deref());
                    boxed.apply_account_metadata(&account, accent, detected_tier);
                    *boxed
                });
                let err_for_editor = error
                    .clone()
                    .or_else(|| prepared_quota.as_ref().and_then(|q| q.error.clone()));
                let prev_snapshot = Arc::clone(&self.quotas);
                let quotas_mut = Arc::make_mut(&mut self.quotas);
                let updated = merge_single_account_quota_update(
                    quotas_mut,
                    &mut self.transient_retry_account_ids,
                    &account_id,
                    prepared_quota,
                    error,
                );
                self.clock_now_secs = now_unix_secs();
                if updated {
                    self.single_refresh_errors.remove(&account_id);
                    annotate_duplicate_provider_emails(quotas_mut.as_mut_slice());
                    if self.has_initial_quota_snapshot && self.config.appearance.quota_notifications
                    {
                        dispatch_quota_toasts(
                            &prev_snapshot,
                            &self.quotas,
                            &mut self.notified_keys,
                        );
                    }
                    update_tray_indicator(
                        &self.quotas,
                        &format_tray_tooltip(&self.quotas, self.config.appearance.view_mode),
                    );
                } else if let Some(err_msg) = err_for_editor {
                    self.single_refresh_errors.insert(account_id, err_msg);
                }
            }
        }
        let next_edge_sig = self.compute_edge_geometry_signature();
        if prev_len != self.quotas.len() || next_edge_sig != prev_edge_sig {
            self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
        }
        cx.notify();
    }

    fn handle_tray_action(&mut self, action: TrayAction, cx: &mut Context<Self>) {
        match action {
            // 左键托盘图标直接切换完整主面板（带失焦防抖，防止刚失焦收起瞬间又被托盘点击重弹）
            TrayAction::ToggleMainPanel => {
                if win32::was_panel_deactivated_recently(320) {
                    return;
                }
                if self.panel_mode == PanelMode::Main {
                    self.hide_panel(cx);
                } else {
                    self.open_main_panel(false, cx);
                }
            }
            TrayAction::OpenContextMenu { x, y } => self.open_context_menu_at(x, y, None, cx),
            TrayAction::RefreshSingleAccount(account_id) => {
                self.trigger_single_account_refresh(account_id, cx);
            }
            TrayAction::ToggleAgyPoolView => {
                self.mutate_appearance(cx, |app| {
                    app.agy_pool_view = app.agy_pool_view.toggle();
                });
            }
            TrayAction::ShowMainPanel => {
                if self.panel_mode == PanelMode::Main {
                    self.hide_panel(cx);
                } else {
                    self.open_main_panel(false, cx);
                }
            }
            TrayAction::ToggleEdgeDock => {
                let next_is_edge = !(self.config.appearance.window_mode == WindowMode::EdgeDock
                    && !self.edge_user_hidden);
                if next_is_edge {
                    self.edge_user_hidden = false;
                    self.edge_snap_to_cursor_monitor = true;
                    self.mutate_appearance(cx, |app| {
                        app.window_mode = WindowMode::EdgeDock;
                    });
                } else {
                    self.mutate_appearance(cx, |app| {
                        app.window_mode = WindowMode::FloatingPanel;
                    });
                    self.open_main_panel(false, cx);
                }
            }
            TrayAction::ToggleEdgeAutoHide => {
                self.mutate_appearance(cx, |app| {
                    app.edge_auto_hide = !app.edge_auto_hide;
                });
            }
            TrayAction::ToggleViewMode => {
                self.mutate_appearance(cx, |app| {
                    app.view_mode = if app.view_mode == ViewMode::Remaining {
                        ViewMode::Used
                    } else {
                        ViewMode::Remaining
                    };
                });
            }
            TrayAction::ForceRefresh => self.trigger_force_refresh(cx),
            TrayAction::OpenSettings => self.open_settings_panel(cx),
            TrayAction::OpenAbout => self.open_about_panel(cx),
            TrayAction::HideToTray => {
                self.edge_user_hidden = true;
                self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
                self.hide_edge_tooltip(cx);
                self.hide_panel(cx);
            }
            TrayAction::QuitApp => {
                crate::set_app_quitting(true);
                self.flush_config_save_now();
                cx.quit();
            }
        }
    }

    /// 存在未被用户跳过的可用新版本时返回版本号（驱动设置页红点与右键「关于」徽标）
    pub fn available_update_version(&self) -> Option<&str> {
        if let UpdateStatus::Available { release, .. } = &self.update_status
            && self.config.update.skipped_version.as_deref() != Some(release.version.as_str())
        {
            return Some(release.version.as_str());
        }
        None
    }

    /// 渲染期零 I/O 预览当前生效的更新代理通道
    pub fn resolved_update_proxy_preview(&self) -> Option<String> {
        resolve_update_proxy(
            &self.config.update,
            self.detected_kettu_proxy.as_deref(),
            self.detected_windows_proxy.as_deref(),
        )
    }

    pub fn mutate_update_config(
        &mut self,
        cx: &mut Context<Self>,
        mutator: impl FnOnce(&mut UpdateConfig),
    ) {
        mutator(&mut self.config.update);
        self.schedule_debounced_save(cx);
        cx.notify();
    }

    /// 异步刷新 Kettu 代理与 Windows 系统代理快照，避免开机自启后再开代理时 UI 预览过期
    pub fn refresh_detected_proxies_async(&mut self, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn(async move |weak_store, cx| {
            let (kettu, win) = bg
                .spawn(async { (read_kettu_proxy(), read_windows_system_proxy()) })
                .await;
            let _ = weak_store.update(cx, |this, cx| {
                if this.detected_kettu_proxy != kettu || this.detected_windows_proxy != win {
                    this.detected_kettu_proxy = kettu;
                    this.detected_windows_proxy = win;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn trigger_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_status,
            UpdateStatus::Checking
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::Installing { .. }
        ) {
            return;
        }
        self.update_op_id = self.update_op_id.wrapping_add(1);
        let op_id = self.update_op_id;
        if manual {
            self.update_status = UpdateStatus::Checking;
        }
        let _ = self.channels.update_tx.try_send(UpdateCommand::Check {
            op_id,
            config: self.config.update.clone(),
            manual,
        });
        cx.notify();
    }

    pub fn start_update_download(&mut self, cx: &mut Context<Self>) {
        let release = match &self.update_status {
            UpdateStatus::Available { release, .. } => release.clone(),
            _ => return,
        };
        if let Some(prev) = self.update_cancel_token.take() {
            prev.cancel();
        }
        self.update_op_id = self.update_op_id.wrapping_add(1);
        let op_id = self.update_op_id;
        let cancel = UpdateCancelToken::new();
        self.update_cancel_token = Some(cancel.clone());
        self.update_cancelling = false;
        let total_bytes = release
            .preferred_asset(self.install_kind)
            .and_then(|asset| (asset.size > 0).then_some(asset.size));
        self.update_status = UpdateStatus::Downloading {
            version: release.version.clone(),
            downloaded_bytes: 0,
            total_bytes,
            stage: "连接下载中",
        };
        let _ = self
            .channels
            .update_tx
            .try_send(UpdateCommand::DownloadAndApply {
                op_id,
                config: self.config.update.clone(),
                release,
                install_kind: self.install_kind,
                cancel,
            });
        cx.notify();
    }

    pub fn cancel_update_download(&mut self, cx: &mut Context<Self>) {
        if self.update_cancelling || !matches!(self.update_status, UpdateStatus::Downloading { .. })
        {
            return;
        }
        if let Some(token) = self.update_cancel_token.as_ref() {
            token.cancel();
        }
        // 不提前递增 update_op_id：等待后台回执 DownloadCancelled / DownloadFailed / LaunchingInstaller，
        // 彻底避免校验完成后正在拉起安装脚本时漏接 LaunchingInstaller 导致未退出冲突
        self.update_cancelling = true;
        if let UpdateStatus::Downloading {
            version,
            downloaded_bytes,
            total_bytes,
            ..
        } = &self.update_status
        {
            self.update_status = UpdateStatus::Downloading {
                version: version.clone(),
                downloaded_bytes: *downloaded_bytes,
                total_bytes: *total_bytes,
                stage: "正在取消…",
            };
        }
        cx.notify();
    }

    pub fn skip_available_update(&mut self, cx: &mut Context<Self>) {
        if let UpdateStatus::Available { release, .. } = &self.update_status {
            let ver = release.version.clone();
            self.config.update.skipped_version = Some(ver);
            self.schedule_debounced_save(cx);
            cx.notify();
        }
    }

    fn on_update_event(&mut self, event: UpdateEvent, cx: &mut Context<Self>) {
        if event.op_id() != self.update_op_id {
            return;
        }

        let is_busy_transfer = matches!(
            self.update_status,
            UpdateStatus::Downloading { .. } | UpdateStatus::Installing { .. }
        );

        match event {
            UpdateEvent::Checking { manual, .. } => {
                if manual && !is_busy_transfer {
                    self.update_status = UpdateStatus::Checking;
                    cx.notify();
                }
            }
            UpdateEvent::UpToDate {
                latest,
                checked_at,
                via_proxy,
                manual,
                ..
            } => {
                self.config.update.last_check_secs = Some(checked_at);
                self.schedule_debounced_save(cx);
                self.refresh_detected_proxies_async(cx);
                if manual {
                    self.last_available_release = None;
                    self.update_status = UpdateStatus::UpToDate {
                        latest,
                        checked_at,
                        via_proxy,
                    };
                    cx.notify();
                } else if !is_busy_transfer
                    && !matches!(
                        self.update_status,
                        UpdateStatus::Checking | UpdateStatus::Available { .. }
                    )
                {
                    self.update_status = UpdateStatus::UpToDate {
                        latest,
                        checked_at,
                        via_proxy,
                    };
                    cx.notify();
                }
            }
            UpdateEvent::UpdateAvailable {
                release,
                checked_at,
                via_proxy,
                manual,
                ..
            } => {
                self.config.update.last_check_secs = Some(checked_at);
                if manual
                    && self.config.update.skipped_version.as_deref()
                        == Some(release.version.as_str())
                {
                    self.config.update.skipped_version = None;
                }
                let skipped =
                    self.config.update.skipped_version.as_deref() == Some(release.version.as_str());
                let notify_ver = release.version.clone();
                self.last_available_release = Some((release.clone(), via_proxy.clone()));
                self.schedule_debounced_save(cx);
                self.refresh_detected_proxies_async(cx);
                if manual
                    || (!is_busy_transfer && !matches!(self.update_status, UpdateStatus::Checking))
                {
                    self.update_status = UpdateStatus::Available { release, via_proxy };
                }
                if !manual && !skipped && self.config.appearance.quota_notifications {
                    send_windows_toast(
                        format!("RingPulse 发现新版本 v{notify_ver}"),
                        "可在右键「关于」或设置页一键代理下载升级".to_string(),
                    );
                }
                cx.notify();
            }
            UpdateEvent::CheckFailed {
                message, manual, ..
            } => {
                if manual && !is_busy_transfer {
                    self.update_status = UpdateStatus::Error { message };
                    cx.notify();
                }
            }
            UpdateEvent::DownloadProgress {
                downloaded_bytes,
                total_bytes,
                stage,
                ..
            } => {
                if !self.update_cancelling
                    && let UpdateStatus::Downloading { version, .. } = &self.update_status
                {
                    let version = version.clone();
                    self.update_status = UpdateStatus::Downloading {
                        version,
                        downloaded_bytes,
                        total_bytes,
                        stage,
                    };
                    cx.notify();
                }
            }
            UpdateEvent::DownloadCancelled { .. } => {
                self.update_cancel_token = None;
                self.update_cancelling = false;
                if let Some((release, via_proxy)) = self.last_available_release.clone() {
                    self.update_status = UpdateStatus::Available { release, via_proxy };
                } else {
                    self.update_status = UpdateStatus::Idle;
                }
                cx.notify();
            }
            UpdateEvent::DownloadFailed { message, .. } => {
                self.update_cancel_token = None;
                self.update_cancelling = false;
                self.update_status = UpdateStatus::Error { message };
                cx.notify();
            }
            UpdateEvent::LaunchingInstaller { version, .. } => {
                self.update_cancel_token = None;
                self.update_cancelling = false;
                self.update_status = UpdateStatus::Installing { version };
                cx.notify();
                crate::set_app_quitting(true);
                self.flush_config_save_now();
                cx.quit();
            }
        }
    }

    fn handle_platform_event(&mut self, event: PlatformEvent, cx: &mut Context<Self>) {
        match event {
            PlatformEvent::PanelMainDeactivated
                if self.panel_mode == PanelMode::Main
                    && self.config.appearance.panel_auto_collapse_on_blur
                    && !is_context_menu_open() =>
            {
                self.hide_panel(cx);
            }
            // Alt+Q：已在前台则收起，被其他窗口遮挡时先置前激活（非贴边模式下跟随光标屏居中），隐藏态则打开主面板
            PlatformEvent::GlobalHotkeyPressed => {
                if self.panel_mode == PanelMode::Main {
                    if win32::panel_hwnd().is_some_and(win32::is_window_foreground) {
                        self.hide_panel(cx);
                    } else {
                        if !self.panel_opened_from_edge || !self.edge_should_be_visible() {
                            self.display_change_gen = self.display_change_gen.wrapping_add(1);
                        }
                        self.panel_focus_gen = self.panel_focus_gen.wrapping_add(1);
                        cx.notify();
                    }
                } else {
                    self.open_main_panel(self.edge_should_be_visible(), cx);
                }
            }
            // 显示器/虚拟屏热插拔、分辨率或工作区变更：立即重算贴边栏与弹窗几何、隐藏可能错位的悬浮卡、解除潜在误隐藏并恢复时钟定时器
            PlatformEvent::DisplayChanged => {
                self.fullscreen_hidden = false;
                self.hide_edge_tooltip(cx);
                self.display_change_gen = self.display_change_gen.wrapping_add(1);
                self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
                if self.panel_mode != PanelMode::Hidden {
                    self.panel_sync_gen = self.panel_sync_gen.wrapping_add(1);
                }
                self.sync_clock_ticker(cx);
                cx.notify();
            }
            // 单实例重复打开唤醒主面板或恢复贴边栏（绝不弹托盘浮层；远控虚拟屏异步跟随光标所在屏）
            PlatformEvent::WakeExistingInstance => {
                if self.config.appearance.window_mode == WindowMode::EdgeDock {
                    self.edge_snap_to_cursor_monitor = true;
                    self.edge_user_hidden = false;
                    self.is_edge_retracted = false;
                    self.edge_sync_gen = self.edge_sync_gen.wrapping_add(1);
                    self.open_main_panel(true, cx);
                } else {
                    self.open_main_panel(false, cx);
                }
            }
            _ => {}
        }
    }
}

fn spawn_store_pump<T: Send + 'static>(
    receiver: async_channel::Receiver<T>,
    cx: &mut Context<AppStore>,
    handler: fn(&mut AppStore, T, &mut Context<AppStore>),
) {
    cx.spawn(async move |weak_store, cx| {
        while let Ok(payload) = receiver.recv().await {
            if weak_store
                .update(cx, |this, cx| handler(this, payload, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{has_edge_clock_display_changed, has_window_crossed_reset_between};
    use crate::data::model::{
        AccountConfig, AccountQuota, AgyPoolView, CenterPctMode, DataSourceTier, EdgeCountdownMode,
        ProviderKind, QuotaPool, QuotaWindow,
    };
    use crate::platform::system_integration::collect_quota_toasts_at;
    use crate::ui::views::edge_dock::filter_edge_dock_accounts;

    fn make_quota(short: Option<QuotaWindow>, long: Option<QuotaWindow>) -> AccountQuota {
        AccountQuota {
            account_id: "codex-1".into(),
            provider_title: "Codex".into(),
            badge_tag: None,
            user_alias: None,
            instance_tag: None,
            provider: ProviderKind::Codex,
            plan_label: None,
            plan_tier: None,
            tier_badge: None,
            subtitle_override: None,
            masked_email: None,
            raw_email: None,
            accent_hex: "#4cc2ff".into(),
            pools: vec![QuotaPool {
                pool_name: None,
                short_window: short,
                long_window: long,
            }],
            source: DataSourceTier::KettuCache,
            via_proxy: false,
            synced_at: 0,
            error: None,
        }
    }

    fn make_window(label: &str, used_pct: f32, reset_at: Option<i64>) -> QuotaWindow {
        QuotaWindow {
            label: label.into(),
            used_pct,
            used_count: None,
            total_count: None,
            unit: None,
            reset_at,
            reset_elapsed_in_cache: false,
        }
    }

    #[test]
    fn edge_clock_change_triggers_only_on_visible_flip_or_jump() {
        let base = 1_766_000_000_i64;
        // 剩余 121s -> 120s 均为 "2m"（且 7d 远离整点），不重绘；跨过 120s -> 119s ("2m" -> "1m") 立即触发重绘
        let quotas = vec![make_quota(
            Some(make_window("5h", 40.0, Some(base + 121))),
            Some(make_window("7d", 20.0, Some(base + 3 * 86_400 + 7_230))),
        )];
        assert!(!has_edge_clock_display_changed(
            &quotas,
            AgyPoolView::Gemini,
            EdgeCountdownMode::DualStacked,
            CenterPctMode::Bottleneck,
            false,
            base,
            base + 1,
        ));
        assert!(has_edge_clock_display_changed(
            &quotas,
            AgyPoolView::Gemini,
            EdgeCountdownMode::DualStacked,
            CenterPctMode::Bottleneck,
            false,
            base + 1,
            base + 2,
        ));
        // 满血未使用窗口锁定周期不翻页
        let idle_quotas = vec![make_quota(
            Some(make_window("5h", 0.0, Some(base + 121))),
            Some(make_window("7d", 0.0, Some(base + 3 * 86_400))),
        )];
        assert!(!has_edge_clock_display_changed(
            &idle_quotas,
            AgyPoolView::Gemini,
            EdgeCountdownMode::DualStacked,
            CenterPctMode::Bottleneck,
            false,
            base + 1,
            base + 2,
        ));
        // 休眠唤醒跨度 >= 60s 强制触发同步
        assert!(has_edge_clock_display_changed(
            &idle_quotas,
            AgyPoolView::Gemini,
            EdgeCountdownMode::DualStacked,
            CenterPctMode::Bottleneck,
            false,
            base,
            base + 65,
        ));
    }

    #[test]
    fn codex_audit_invariants_kettu_key_reset_cross_collapse_suffix_and_second_cycle_toast() {
        // P1-04: 手动填写 API Key 且未绑定 instance_key 时不借用默认 Kettu 实例
        let mut custom_glm = AccountConfig::new_blank(1);
        custom_glm.provider = ProviderKind::ZhipuCn;
        custom_glm.api_key = Some("sk-custom".into());
        assert_eq!(custom_glm.effective_kettu_key(), None);
        custom_glm.instance_key = Some("glm".into());
        assert_eq!(custom_glm.effective_kettu_key(), Some("glm"));

        // P1-03: 仅在活跃窗口真正跨过 reset_at 的那一刻返回 true
        let base = 1_766_000_000_i64;
        let active = vec![make_quota(
            Some(make_window("5h", 80.0, Some(base + 10))),
            None,
        )];
        assert!(!has_window_crossed_reset_between(&active, base, base + 9));
        assert!(has_window_crossed_reset_between(
            &active,
            base + 9,
            base + 10
        ));
        assert!(!has_window_crossed_reset_between(
            &active,
            base + 10,
            base + 11
        ));

        // P2-03: Antigravity 单池回退时后缀按实际命中的池名生成
        let mut agy_only_gemini = make_quota(Some(make_window("5h", 20.0, None)), None);
        agy_only_gemini.provider = ProviderKind::Antigravity;
        agy_only_gemini.pools[0].pool_name = Some("Gemini".into());
        assert_eq!(
            agy_only_gemini.resolved_edge_pool_suffix(AgyPoolView::Claude),
            "·G"
        );

        // P2-04: 折叠满额账号绝不隐藏异常/空池账号，且 0.2% 轻度使用也不算满额
        let mut active_q = make_quota(Some(make_window("5h", 0.2, None)), None);
        active_q.account_id = "active".into();
        let mut err_q = make_quota(None, None);
        err_q.account_id = "err".into();
        err_q.pools.clear();
        err_q.error = Some("授权失效".into());
        let mut idle_q = make_quota(Some(make_window("5h", 0.0, None)), None);
        idle_q.account_id = "idle".into();
        let list = vec![active_q, err_q, idle_q];
        let (visible, collapsed) = filter_edge_dock_accounts(&list, true);
        assert_eq!(collapsed, 1);
        assert_eq!(visible.len(), 2);
        assert!(visible.iter().any(|q| q.account_id == "err"));
        assert!(visible.iter().any(|q| q.account_id == "active"));

        // P2-09: reset_at == None 的窗口在确认重置进入第二周期后再次跌破 25% 仍正常通知
        let mut keys = HashSet::new();
        let mut q_high = make_quota(Some(make_window("5h", 60.0, None)), None);
        q_high.synced_at = base;
        let mut q_low = make_quota(Some(make_window("5h", 80.0, None)), None);
        q_low.synced_at = base + 30;
        let t1 = collect_quota_toasts_at(&[q_high.clone()], &[q_low.clone()], &mut keys, base + 30);
        assert_eq!(t1.len(), 1);
        let mut q_reset = make_quota(Some(make_window("5h", 0.0, None)), None);
        q_reset.synced_at = base + 60;
        let t_reset =
            collect_quota_toasts_at(&[q_low.clone()], &[q_reset.clone()], &mut keys, base + 60);
        assert_eq!(t_reset.len(), 1);
        let t2 = collect_quota_toasts_at(&[q_high], &[q_low], &mut keys, base + 90);
        assert_eq!(t2.len(), 1);
    }
}
