//! Win11 双栏设置页主壳（680×520，所有选项即时生效）：
//! - 所有外观、材质、磨砂不透明度滑块、四边停靠、微签尺寸/双倒计时、动效与网络开关均点击/拖动即刻生效；
//! - 所有账号显示类字段（别名、卡片标题、套餐档位、副标题备注）订阅 `InputEvent` 0ms 原地同步微签栏与主面板，
//!   凭据与刷新周期字段按字防抖落盘并于回车/失焦自动重刷，后台 60s 轮询绝不打断光标与输入法。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::motion::spring;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::model::{AccountConfig, MotionMode, ProviderKind, resolve_account_identity};
use crate::ui::store::{AppStore, PanelMode};
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_app_brand_icon;

use super::settings_about::render_about_section;
use super::settings_accounts::{
    account_scroll_child_index, render_account_editor_modal, render_accounts_section,
    sort_accounts_enabled_first,
};
use super::settings_appearance::render_appearance_section;
use super::settings_panels::render_network_section;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Accounts,
    Appearance,
    Network,
    About,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToastTone {
    Success,
    Warning,
}

#[derive(Debug, Clone)]
pub(super) struct SettingsToast {
    pub message: String,
    pub tone: ToastTone,
}

pub(super) fn is_valid_proxy_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
}

pub(super) fn is_valid_http_endpoint_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

pub struct SettingsView {
    pub store: Entity<AppStore>,
    pub(super) panel_focus_handle: FocusHandle,
    pub(super) modal_focus_handle: FocusHandle,
    pub(super) section: SettingsSection,
    pub(super) content_scroll: ScrollHandle,
    pub(super) pending_scroll_account_id: Option<String>,
    pub(super) account_filter: Option<ProviderKind>,
    pub(super) selected_account_idx: Option<usize>,
    pub(super) selected_account_id: Option<String>,
    pub(super) show_advanced_creds: bool,
    pub(super) pending_delete_account_id: Option<String>,
    delete_confirm_task: Option<Task<()>>,
    pub(super) last_deleted_account: Option<(usize, AccountConfig, String, Instant)>,
    undo_delete_clear_task: Option<Task<()>>,
    pub(super) loading_inputs_guard: bool,
    pub(super) connection_inputs_dirty: bool,
    pub(super) network_inputs_dirty: bool,
    pub(super) toast: Option<SettingsToast>,
    toast_clear_task: Option<Task<()>>,
    pub(super) opacity_slider: Entity<SliderState>,
    // 显示与身份信息（0ms 原地同步 quotas 元数据）
    pub(super) alias_input: Entity<InputState>,
    pub(super) custom_title_input: Entity<InputState>,
    pub(super) tier_override_input: Entity<InputState>,
    pub(super) subtitle_override_input: Entity<InputState>,
    // 数据源凭据与单账号刷新参数
    pub(super) account_refresh_mins_input: Entity<InputState>,
    pub(super) instance_key_input: Entity<InputState>,
    pub(super) api_key_input: Entity<InputState>,
    pub(super) endpoint_input: Entity<InputState>,
    pub(super) proxy_url_input: Entity<InputState>,
    // 分类默认刷新间隔
    pub(super) sub_mins_input: Entity<InputState>,
    pub(super) cn_mins_input: Entity<InputState>,
    pub(super) global_mins_input: Entity<InputState>,
    // 更新自定义代理地址输入框与关于页缓存目录（初始化时解析一次，render 期间零系统调用）
    pub(super) update_proxy_url_input: Entity<InputState>,
    pub(super) config_dir: PathBuf,
    pub(super) exe_dir: Option<PathBuf>,
}

impl SettingsView {
    pub fn new(
        store: Entity<AppStore>,
        panel_focus_handle: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 仅通知重绘配额摘要，绝不重新调用 load_account_inputs 打断正在编辑的输入框焦点与光标
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let (sub_secs, cn_secs, global_secs, initial_opacity, initial_update_proxy) = {
            let s = store.read(cx);
            let defaults = &s.config.defaults;
            (
                defaults.overseas_subscription.cache_ttl_secs,
                defaults.cn_api_plan.refresh_interval_secs,
                defaults.global_api_plan.refresh_interval_secs,
                s.config.appearance.backdrop_opacity_pct,
                s.config.update.custom_proxy_url.clone().unwrap_or_default(),
            )
        };

        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(initial_opacity as f32)
        });
        cx.subscribe(&opacity_slider, |this, _, event: &SliderEvent, cx| {
            let pct = match event {
                SliderEvent::Change(val) | SliderEvent::Release(val) => {
                    val.end().round().clamp(0.0, 100.0) as u8
                }
            };
            this.store.update(cx, |s, cx| {
                if s.config.appearance.backdrop_opacity_pct != pct {
                    s.mutate_appearance(cx, |app| app.backdrop_opacity_pct = pct);
                }
            });
        })
        .detach();

        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let mins = |secs: u64, window: &mut Window, cx: &mut Context<Self>| {
            let val = (secs / 60).max(1).to_string();
            cx.new(|cx| InputState::new(window, cx).default_value(val))
        };

        let alias_input = input("如 主力 / Work / 2077", window, cx);
        let custom_title_input = input("留空用默认品牌名，如 Codex 主力", window, cx);
        let tier_override_input = input("留空自动识别，如 Pro / Plus / Ultra", window, cx);
        let subtitle_override_input = input("留空显示脱敏邮箱，可填自定义备注", window, cx);
        let account_refresh_mins_input = input("继承默认", window, cx);
        let instance_key_input = input("如 antigravity~2077 或 codex", window, cx);
        let api_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("API Key / Token")
        });
        let endpoint_input = input("留空使用官方默认端点", window, cx);
        let proxy_url_input = input("http://127.0.0.1:7890", window, cx);
        let sub_mins_input = mins(sub_secs, window, cx);
        let cn_mins_input = mins(cn_secs, window, cx);
        let global_mins_input = mins(global_secs, window, cx);
        let update_proxy_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://127.0.0.1:7890")
                .default_value(initial_update_proxy)
        });
        cx.subscribe(
            &update_proxy_url_input,
            |this, _, event: &InputEvent, cx| {
                if matches!(
                    event,
                    InputEvent::Change | InputEvent::PressEnter { .. } | InputEvent::Blur
                ) {
                    this.flush_update_proxy_input(cx);
                }
            },
        )
        .detach();

        for display_input in [
            &alias_input,
            &custom_title_input,
            &tier_override_input,
            &subtitle_override_input,
        ] {
            cx.subscribe(display_input, |this, _, event: &InputEvent, cx| {
                if this.loading_inputs_guard {
                    return;
                }
                if matches!(
                    event,
                    InputEvent::Change | InputEvent::PressEnter { .. } | InputEvent::Blur
                ) {
                    this.sync_display_inputs_live(cx);
                }
            })
            .detach();
        }

        cx.subscribe_in(
            &account_refresh_mins_input,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if this.loading_inputs_guard {
                    return;
                }
                match event {
                    InputEvent::Change => this.sync_connection_inputs(false, false, cx),
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        this.normalize_account_refresh_input(window, cx);
                        this.sync_connection_inputs(true, false, cx);
                    }
                    InputEvent::Focus => {}
                }
            },
        )
        .detach();

        for conn_input in [
            &instance_key_input,
            &api_key_input,
            &endpoint_input,
            &proxy_url_input,
        ] {
            cx.subscribe(conn_input, |this, _, event: &InputEvent, cx| {
                if this.loading_inputs_guard {
                    return;
                }
                match event {
                    InputEvent::Change => this.sync_connection_inputs(false, false, cx),
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        this.sync_connection_inputs(true, false, cx)
                    }
                    InputEvent::Focus => {}
                }
            })
            .detach();
        }

        for net_input in [&sub_mins_input, &cn_mins_input, &global_mins_input] {
            cx.subscribe_in(
                net_input,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if this.loading_inputs_guard {
                        return;
                    }
                    match event {
                        InputEvent::Change => this.apply_network_interval_inputs(false, false, cx),
                        InputEvent::PressEnter { .. } | InputEvent::Blur => {
                            this.apply_network_interval_inputs(true, false, cx);
                            this.normalize_network_interval_inputs(window, cx);
                        }
                        InputEvent::Focus => {}
                    }
                },
            )
            .detach();
        }

        let config_dir = crate::data::config::config_path()
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from));

        Self {
            store,
            panel_focus_handle,
            modal_focus_handle: cx.focus_handle(),
            section: SettingsSection::Accounts,
            content_scroll: ScrollHandle::new(),
            pending_scroll_account_id: None,
            account_filter: None,
            selected_account_idx: None,
            selected_account_id: None,
            show_advanced_creds: false,
            pending_delete_account_id: None,
            delete_confirm_task: None,
            last_deleted_account: None,
            undo_delete_clear_task: None,
            loading_inputs_guard: false,
            connection_inputs_dirty: false,
            network_inputs_dirty: false,
            toast: None,
            toast_clear_task: None,
            opacity_slider,
            alias_input,
            custom_title_input,
            tier_override_input,
            subtitle_override_input,
            account_refresh_mins_input,
            instance_key_input,
            api_key_input,
            endpoint_input,
            proxy_url_input,
            sub_mins_input,
            cn_mins_input,
            global_mins_input,
            update_proxy_url_input,
            config_dir,
            exe_dir,
        }
    }

    fn push_toast(
        &mut self,
        msg: impl Into<String>,
        tone: ToastTone,
        duration_ms: u64,
        cx: &mut Context<Self>,
    ) {
        self.toast = Some(SettingsToast {
            message: msg.into(),
            tone,
        });
        cx.notify();
        self.toast_clear_task = Some(cx.spawn(async move |weak_view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(duration_ms))
                .await;
            let _ = weak_view.update(cx, |this, cx| {
                this.toast = None;
                this.toast_clear_task = None;
                cx.notify();
            });
        }));
    }

    pub(super) fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.push_toast(msg, ToastTone::Success, 2_600, cx);
    }

    pub(super) fn show_warning_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.push_toast(msg, ToastTone::Warning, 3_200, cx);
    }

    pub(super) fn record_deleted_account_for_undo(
        &mut self,
        orig_idx: usize,
        account: AccountConfig,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let deleted_at = Instant::now();
        self.last_deleted_account = Some((orig_idx, account, label, deleted_at));
        cx.notify();
        self.undo_delete_clear_task = Some(cx.spawn(async move |weak_view, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = weak_view.update(cx, |this, cx| {
                if this
                    .last_deleted_account
                    .as_ref()
                    .is_some_and(|(_, _, _, ts)| *ts == deleted_at)
                {
                    this.last_deleted_account = None;
                    this.undo_delete_clear_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn undo_last_deleted_account(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.undo_delete_clear_task = None;
        let Some((orig_idx, account, _label, deleted_at)) = self.last_deleted_account.take() else {
            return;
        };
        if deleted_at.elapsed() > Duration::from_secs(5) {
            self.show_warning_toast("撤销已超时（超过 5 秒）", cx);
            return;
        }
        let restored_id = account.id.clone();
        let (brand_title, badge_tag, _, _) = resolve_account_identity(&account);
        let label = match badge_tag {
            Some(tag) => format!("{brand_title} [{tag}]"),
            None => brand_title,
        };
        self.store.update(cx, |s, cx| {
            s.mutate_config_and_refresh(cx, |cfg| {
                let pos = orig_idx.min(cfg.accounts.len());
                cfg.accounts.insert(pos, account);
                sort_accounts_enabled_first(&mut cfg.accounts);
            });
        });
        self.focus_and_expand_account_by_id(&restored_id, window, cx);
        self.show_toast(format!("✓ 已恢复「{label}」"), cx);
    }

    pub(crate) fn focus_and_expand_account_by_id(
        &mut self,
        account_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_selected_account_inputs(false, cx);
        self.clear_delete_confirm();
        self.section = SettingsSection::Accounts;
        let found = {
            let accounts = &self.store.read(cx).config.accounts;
            accounts
                .iter()
                .enumerate()
                .find(|(_, acc)| acc.id == account_id)
                .map(|(idx, acc)| (idx, acc.provider))
        };
        if let Some((idx, provider)) = found {
            if self.account_filter.is_some_and(|kind| kind != provider) {
                self.account_filter = None;
            }
            self.load_account_inputs(idx, window, cx);
            self.focus_modal_initial_input(window, cx);
            self.pending_scroll_account_id = Some(account_id.to_string());
        }
        cx.notify();
    }

    pub(super) fn arm_delete_confirm(&mut self, account_id: String, cx: &mut Context<Self>) {
        self.pending_delete_account_id = Some(account_id.clone());
        cx.notify();
        self.delete_confirm_task = Some(cx.spawn(async move |weak_view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3_000))
                .await;
            let _ = weak_view.update(cx, |this, cx| {
                if this.pending_delete_account_id.as_deref() == Some(account_id.as_str()) {
                    this.pending_delete_account_id = None;
                    this.delete_confirm_task = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn clear_delete_confirm(&mut self) {
        self.pending_delete_account_id = None;
        self.delete_confirm_task = None;
    }

    /// 分层 Esc 处理：先取消待确认删除，再关闭账号编辑弹窗并回收焦点，最后才允许外部关闭整个设置窗
    pub fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.pending_delete_account_id.is_some() {
            self.clear_delete_confirm();
            cx.notify();
            return true;
        }
        if self.selected_account_idx.is_some() || self.selected_account_id.is_some() {
            self.close_account_editor(window, cx);
            return true;
        }
        false
    }

    fn normalize_account_refresh_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self
            .account_refresh_mins_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if raw.is_empty() {
            return;
        }
        let parsed = raw.parse::<u64>().ok();
        let invalid_or_clamped = !matches!(parsed, Some(mins) if (1..=10_080).contains(&mins));
        if !invalid_or_clamped {
            return;
        }
        let normalized = match parsed {
            Some(mins) => mins.clamp(1, 10_080).to_string(),
            None => self
                .resolve_selected_account_index(cx)
                .and_then(|idx| {
                    self.store
                        .read(cx)
                        .config
                        .accounts
                        .get(idx)
                        .and_then(|acc| acc.refresh_interval_secs)
                        .map(|secs| (secs / 60).max(1).to_string())
                })
                .unwrap_or_default(),
        };
        self.loading_inputs_guard = true;
        self.account_refresh_mins_input
            .update(cx, |state, cx| state.set_value(normalized, window, cx));
        self.loading_inputs_guard = false;
        self.show_warning_toast("刷新间隔需为 1–10080 分钟，已自动修正", cx);
    }

    fn normalize_network_interval_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sub_mins, cn_mins, global_mins) = {
            let defaults = &self.store.read(cx).config.defaults;
            (
                (defaults.overseas_subscription.cache_ttl_secs / 60).max(1),
                (defaults.cn_api_plan.refresh_interval_secs / 60).max(1),
                (defaults.global_api_plan.refresh_interval_secs / 60).max(1),
            )
        };
        let mut had_invalid = false;
        self.loading_inputs_guard = true;
        for (input, valid_mins) in [
            (&self.sub_mins_input, sub_mins),
            (&self.cn_mins_input, cn_mins),
            (&self.global_mins_input, global_mins),
        ] {
            let expected = valid_mins.to_string();
            let cur = input.read(cx).value().trim().to_string();
            let is_valid = cur
                .parse::<u64>()
                .ok()
                .is_some_and(|mins| (1..=10_080).contains(&mins));
            if !is_valid {
                had_invalid = true;
            }
            if cur != expected {
                input.update(cx, |state, cx| state.set_value(expected, window, cx));
            }
        }
        self.loading_inputs_guard = false;
        if had_invalid {
            self.show_warning_toast("刷新间隔需为 1–10080 分钟，已自动修正", cx);
        }
    }

    pub(super) fn resolve_selected_account_index(&self, cx: &App) -> Option<usize> {
        let accounts = &self.store.read(cx).config.accounts;
        if let Some(id) = self.selected_account_id.as_deref()
            && let Some(pos) = accounts.iter().position(|acc| acc.id == id)
        {
            return Some(pos);
        }
        self.selected_account_idx
            .filter(|&idx| idx < accounts.len())
    }

    fn focus_modal_initial_input(&self, window: &mut Window, cx: &mut App) {
        let alias_focus = self.alias_input.read(cx).focus_handle(cx);
        window.focus(&alias_focus, cx);
    }

    pub(super) fn restore_panel_focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.panel_focus_handle, cx);
    }

    pub(super) fn open_account_editor(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_selected_account_inputs(false, cx);
        self.clear_delete_confirm();
        self.load_account_inputs(idx, window, cx);
        self.focus_modal_initial_input(window, cx);
        cx.notify();
    }

    pub(super) fn close_account_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_selected_account_inputs(false, cx);
        self.selected_account_idx = None;
        self.selected_account_id = None;
        self.restore_panel_focus(window, cx);
        cx.notify();
    }

    pub(super) fn load_account_inputs(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.store.read(cx).config.accounts.get(idx).cloned();
        let Some(account) = account else {
            self.selected_account_idx = None;
            self.selected_account_id = None;
            return;
        };
        self.selected_account_idx = Some(idx);
        self.selected_account_id = Some(account.id.clone());
        self.show_advanced_creds = false;
        self.connection_inputs_dirty = false;
        self.loading_inputs_guard = true;

        let refresh_mins = account
            .refresh_interval_secs
            .map(|secs| (secs / 60).max(1).to_string());

        for (input, value) in [
            (&self.alias_input, account.alias),
            (&self.custom_title_input, account.custom_title),
            (&self.tier_override_input, account.tier_override),
            (&self.subtitle_override_input, account.subtitle_override),
            (&self.account_refresh_mins_input, refresh_mins),
            (&self.instance_key_input, account.instance_key),
            (&self.api_key_input, account.api_key),
            (&self.endpoint_input, account.custom_endpoint),
            (&self.proxy_url_input, account.proxy_url),
        ] {
            let text = value.unwrap_or_default();
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }

        self.loading_inputs_guard = false;
    }

    /// 切换账号服务商：同服务商直接忽略；跨服务商时清空旧凭据（API Key / 实例键 / 自定义端点）及对应输入框，绝不将旧密钥发给新服务商
    pub(super) fn switch_account_provider(
        &mut self,
        account_id: &str,
        kind: ProviderKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        self.store.update(cx, |s, cx| {
            let Some(item) = s
                .config
                .accounts
                .iter_mut()
                .find(|acc| acc.id == account_id)
            else {
                return;
            };
            if item.provider == kind {
                return;
            }
            item.provider = kind;
            item.api_key = None;
            item.instance_key = None;
            item.custom_endpoint = None;
            s.single_refresh_errors.remove(account_id);
            s.transient_retry_account_ids.remove(account_id);
            Arc::make_mut(&mut s.quotas).retain(|q| q.account_id != account_id);
            s.sync_quotas_metadata_from_config(None, cx);
            changed = true;
        });
        if !changed {
            return;
        }
        self.loading_inputs_guard = true;
        self.connection_inputs_dirty = false;
        for input in [
            &self.api_key_input,
            &self.instance_key_input,
            &self.endpoint_input,
        ] {
            input.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
            });
        }
        self.loading_inputs_guard = false;
        if self.account_filter.is_some_and(|filter| filter != kind) {
            self.account_filter = None;
        }
        self.show_toast("已切换服务商并清空旧凭据，请补充新凭据后刷新", cx);
        cx.notify();
    }

    /// 显示类字段打字 0ms 原地同步微签栏与主面板（零网络请求、永不丢字）
    pub(super) fn sync_display_inputs_live(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.resolve_selected_account_index(cx) else {
            return;
        };
        let read_opt = |input: &Entity<InputState>| {
            let val = input.read(cx).value().to_string();
            let trimmed = val.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let alias = read_opt(&self.alias_input);
        let custom_title = read_opt(&self.custom_title_input);
        let tier_override = read_opt(&self.tier_override_input);
        let subtitle_override = read_opt(&self.subtitle_override_input);

        self.store.update(cx, |s, cx| {
            let Some(account) = s.config.accounts.get_mut(idx) else {
                return;
            };
            let diff = account.alias != alias
                || account.custom_title != custom_title
                || account.tier_override != tier_override
                || account.subtitle_override != subtitle_override;
            if !diff {
                return;
            }
            let cleared_tier_id = if account.tier_override.is_some() && tier_override.is_none() {
                Some(account.id.clone())
            } else {
                None
            };
            account.alias = alias;
            account.custom_title = custom_title;
            account.tier_override = tier_override;
            account.subtitle_override = subtitle_override;
            s.sync_quotas_metadata_from_config(cleared_tier_id.as_deref(), cx);
        });
    }

    /// 连接与刷新参数字段按字即时落盘，失焦/回车/点保存时在实质变化后触发重刷
    pub(super) fn sync_connection_inputs(
        &mut self,
        trigger_refresh_if_dirty: bool,
        show_toast: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.resolve_selected_account_index(cx) else {
            return;
        };
        let read_opt = |input: &Entity<InputState>| {
            let val = input.read(cx).value().to_string();
            let trimmed = val.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let instance_key = read_opt(&self.instance_key_input);
        let api_key = read_opt(&self.api_key_input);
        let endpoint = read_opt(&self.endpoint_input);
        let proxy_url = read_opt(&self.proxy_url_input);
        let raw_refresh = self
            .account_refresh_mins_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        // 空字符串表示恢复继承默认，合法正整数更新间隔；输入非法字符时保留原值不静默清空
        let refresh_secs_update: Option<Option<u64>> = if raw_refresh.is_empty() {
            Some(None)
        } else {
            raw_refresh
                .parse::<u64>()
                .ok()
                .filter(|&mins| mins > 0)
                .map(|mins| Some(mins.clamp(1, 10_080).saturating_mul(60)))
        };

        let mut field_changed = false;
        self.store.update(cx, |s, cx| {
            let Some(account) = s.config.accounts.get_mut(idx) else {
                return;
            };
            let next_endpoint = if endpoint.as_deref().is_none_or(is_valid_http_endpoint_url) {
                endpoint
            } else {
                account.custom_endpoint.clone()
            };
            let next_proxy_url = if proxy_url.as_deref().is_none_or(is_valid_proxy_url) {
                proxy_url
            } else {
                account.proxy_url.clone()
            };
            let next_refresh = refresh_secs_update.unwrap_or(account.refresh_interval_secs);
            let diff = account.instance_key != instance_key
                || account.api_key != api_key
                || account.custom_endpoint != next_endpoint
                || account.proxy_url != next_proxy_url
                || account.refresh_interval_secs != next_refresh;
            if diff {
                account.instance_key = instance_key;
                account.api_key = api_key;
                account.custom_endpoint = next_endpoint;
                account.proxy_url = next_proxy_url;
                account.refresh_interval_secs = next_refresh;
                account.cache_ttl_secs = next_refresh;
                field_changed = true;
                s.sync_quotas_metadata_from_config(None, cx);
            }
        });

        if field_changed {
            self.connection_inputs_dirty = true;
        }
        let should_refresh =
            trigger_refresh_if_dirty && (self.connection_inputs_dirty || show_toast);
        if should_refresh {
            self.connection_inputs_dirty = false;
            self.store.update(cx, |s, cx| s.trigger_account_refresh(cx));
        }
        if show_toast {
            self.show_toast("✓ 账号配置已保存并触发刷新", cx);
        }
    }

    pub(super) fn test_and_refresh_selected_account(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.normalize_account_refresh_input(window, cx);
        self.sync_display_inputs_live(cx);
        self.sync_connection_inputs(false, false, cx);
        let Some(idx) = self.resolve_selected_account_index(cx) else {
            return;
        };
        let Some(account) = self.store.read(cx).config.accounts.get(idx).cloned() else {
            return;
        };
        if !account.enabled {
            self.show_warning_toast("请先启用此订阅账号后再测试刷新", cx);
            return;
        }
        if account.provider.is_api_key_provider()
            && account
                .api_key
                .as_deref()
                .is_none_or(|val| val.trim().is_empty())
            && account
                .instance_key
                .as_deref()
                .is_none_or(|val| val.trim().is_empty())
        {
            self.show_warning_toast("请先填写 API Key 后再测试刷新", cx);
            return;
        }
        if self
            .store
            .read(cx)
            .is_account_in_refresh_cooldown(&account.id)
        {
            self.show_warning_toast("刚刷新过，请 5 秒后再试", cx);
            return;
        }
        self.connection_inputs_dirty = false;
        let account_id = account.id.clone();
        self.store.update(cx, |s, cx| {
            s.trigger_single_account_refresh(account_id, cx);
        });
        self.show_toast("✓ 已触发单账号测试刷新", cx);
    }

    pub(super) fn flush_selected_account_inputs(
        &mut self,
        show_toast: bool,
        cx: &mut Context<Self>,
    ) {
        self.sync_display_inputs_live(cx);
        self.sync_connection_inputs(true, show_toast, cx);
    }

    pub(super) fn apply_network_interval_inputs(
        &mut self,
        trigger_refresh_if_dirty: bool,
        show_toast: bool,
        cx: &mut Context<Self>,
    ) {
        let parse_secs = |input: &Entity<InputState>| {
            input
                .read(cx)
                .value()
                .trim()
                .parse::<u64>()
                .ok()
                .map(|mins| mins.clamp(1, 10_080).saturating_mul(60))
        };
        let sub = parse_secs(&self.sub_mins_input);
        let cn = parse_secs(&self.cn_mins_input);
        let global = parse_secs(&self.global_mins_input);

        let mut changed = false;
        self.store.update(cx, |s, cx| {
            if let Some(secs) = sub
                && s.config.defaults.overseas_subscription.cache_ttl_secs != secs
            {
                s.config
                    .defaults
                    .overseas_subscription
                    .refresh_interval_secs = secs;
                s.config.defaults.overseas_subscription.cache_ttl_secs = secs;
                changed = true;
            }
            if let Some(secs) = cn
                && s.config.defaults.cn_api_plan.refresh_interval_secs != secs
            {
                s.config.defaults.cn_api_plan.refresh_interval_secs = secs;
                s.config.defaults.cn_api_plan.cache_ttl_secs = secs;
                changed = true;
            }
            if let Some(secs) = global
                && s.config.defaults.global_api_plan.refresh_interval_secs != secs
            {
                s.config.defaults.global_api_plan.refresh_interval_secs = secs;
                s.config.defaults.global_api_plan.cache_ttl_secs = secs;
                changed = true;
            }
            if changed {
                s.schedule_debounced_save(cx);
                cx.notify();
            }
        });
        if changed {
            self.network_inputs_dirty = true;
        }
        if trigger_refresh_if_dirty && (self.network_inputs_dirty || show_toast) {
            self.network_inputs_dirty = false;
            self.store.update(cx, |s, _| s.request_refresh(false));
        }
        if show_toast {
            self.show_toast("✓ 刷新间隔已即时生效", cx);
        }
    }

    pub(super) fn flush_update_proxy_input(&mut self, cx: &mut Context<Self>) {
        let raw = self
            .update_proxy_url_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        if !is_valid_proxy_url(&raw) {
            return;
        }
        let next = (!raw.is_empty()).then_some(raw);
        let changed = self.store.read(cx).config.update.custom_proxy_url != next;
        if changed {
            self.store.update(cx, |s, cx| {
                s.mutate_update_config(cx, |upd| upd.custom_proxy_url = next);
            });
        }
    }

    pub(crate) fn flush_pending_text_inputs(&mut self, cx: &mut Context<Self>) {
        self.flush_selected_account_inputs(false, cx);
        self.apply_network_interval_inputs(true, false, cx);
        self.flush_update_proxy_input(cx);
    }

    pub(crate) fn select_section(
        &mut self,
        section: SettingsSection,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.section != section {
            let had_modal =
                self.selected_account_idx.is_some() || self.selected_account_id.is_some();
            self.flush_pending_text_inputs(cx);
            self.clear_delete_confirm();
            self.selected_account_idx = None;
            self.selected_account_id = None;
            self.section = section;
            self.content_scroll.set_offset(point(px(0.0), px(0.0)));
            self.toast = None;
            self.toast_clear_task = None;
            if had_modal && let Some(win) = window {
                self.restore_panel_focus(win, cx);
            }
            cx.notify();
        }
    }

    fn render_nav_rail(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (material, opacity_pct, motion_mode, return_target, has_available_update) = {
            let s = self.store.read(cx);
            let app = &s.config.appearance;
            (
                app.material,
                app.backdrop_opacity_pct,
                app.motion_mode,
                s.settings_return_target,
                s.available_update_version().is_some(),
            )
        };
        let active_idx = match self.section {
            SettingsSection::Accounts => 0usize,
            SettingsSection::Appearance => 1,
            SettingsSection::Network => 2,
            SettingsSection::About => 3,
        };
        let target_indicator_top = (active_idx as f32) * 38.0 + 9.0;
        let indicator_top_px = if motion_mode == MotionMode::Off {
            target_indicator_top
        } else {
            spring(
                ("settings-nav-indicator", "top"),
                target_indicator_top,
                theme::slider_spring(motion_mode),
                window,
                cx,
            )
        };
        let back_label = match return_target {
            Some((PanelMode::Main, _)) => "返回主面板",
            _ => "完成",
        };
        let nav_items = [
            (SettingsSection::Accounts, IconName::CircleUser, "账户"),
            (SettingsSection::Appearance, IconName::Palette, "外观"),
            (SettingsSection::Network, IconName::Globe, "网络"),
            (SettingsSection::About, IconName::Info, "关于"),
        ];

        div()
            .w(px(theme::SETTINGS_NAV_WIDTH_PX))
            .h_full()
            .flex_shrink_0()
            .bg(theme::sidebar_surface(material, opacity_pct))
            .border_r_1()
            .border_color(theme::border_stroke())
            .p(px(10.0))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .h(px(30.0))
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .window_control_area(WindowControlArea::Drag)
                            .child(render_app_brand_icon(16.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text_primary())
                                    .child("设置"),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(0.0))
                                    .top(px(indicator_top_px))
                                    .w(px(3.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .bg(theme::accent_blue()),
                            )
                            .children(nav_items.into_iter().enumerate().map(
                                |(idx, (section, icon, title))| {
                                    let selected = self.section == section;
                                    let (row_bg, icon_color, label_color) = if selected {
                                        (
                                            theme::nav_item_selected_bg(),
                                            theme::accent_blue(),
                                            theme::text_primary(),
                                        )
                                    } else {
                                        (
                                            theme::transparent_surface(),
                                            theme::text_secondary(),
                                            theme::text_secondary(),
                                        )
                                    };
                                    div()
                                        .id(("settings-nav-item", idx))
                                        .h(px(34.0))
                                        .pl(px(12.0))
                                        .pr(px(8.0))
                                        .rounded(px(theme::CONTROL_RADIUS_PX))
                                        .cursor_pointer()
                                        .bg(row_bg)
                                        .hover(|style| style.bg(theme::subtle_control_bg()))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_section(section, Some(window), cx);
                                        }))
                                        .child(Icon::new(icon).xsmall().text_color(icon_color))
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_size(px(12.5))
                                                .font_weight(if selected {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
                                                .text_color(label_color)
                                                .child(title),
                                        )
                                        .when(
                                            section == SettingsSection::About
                                                && has_available_update,
                                            |row| {
                                                row.child(
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded_full()
                                                        .bg(theme::accent_blue()),
                                                )
                                            },
                                        )
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("settings-nav-version")
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(theme::CONTROL_RADIUS_PX))
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::subtle_control_bg()))
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_section(SettingsSection::About, Some(window), cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::text_muted())
                                    .child("RingPulse"),
                            )
                            .child(
                                div()
                                    .font_family(theme::FONT_MONO)
                                    .font_features(theme::tabular_nums())
                                    .text_size(px(10.5))
                                    .text_color(if self.section == SettingsSection::About {
                                        theme::accent_blue_text()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                            ),
                    )
                    .child(
                        div()
                            .pt(px(6.0))
                            .border_t_1()
                            .border_color(theme::border_stroke())
                            .child(
                                Button::new("settings-back-main")
                                    .ghost()
                                    .w_full()
                                    .icon(IconName::ArrowLeft)
                                    .label(back_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.flush_pending_text_inputs(cx);
                                        this.store.update(cx, |s, cx| s.return_from_settings(cx));
                                    })),
                            ),
                    ),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (material, opacity_pct) = {
            let app = &self.store.read(cx).config.appearance;
            (app.material, app.backdrop_opacity_pct)
        };
        let heading = match self.section {
            SettingsSection::Accounts => "账户",
            SettingsSection::Appearance => "外观",
            SettingsSection::Network => "网络",
            SettingsSection::About => "关于",
        };

        let scroll_content = if self.section == SettingsSection::Accounts {
            let items = render_accounts_section(self, window, cx);
            if let Some(target_id) = self.pending_scroll_account_id.take() {
                let child_ix = {
                    let accounts = &self.store.read(cx).config.accounts;
                    account_scroll_child_index(accounts, self.account_filter, &target_id)
                };
                if let Some(ix) = child_ix {
                    let scroll = self.content_scroll.clone();
                    window.on_next_frame(move |_window, _cx| {
                        scroll.scroll_to_item(ix);
                    });
                }
            }
            div()
                .id("settings-content-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&self.content_scroll)
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .children(items)
                .into_any_element()
        } else {
            let body = match self.section {
                SettingsSection::Appearance => render_appearance_section(self, cx),
                SettingsSection::Network => render_network_section(self, cx),
                SettingsSection::About => render_about_section(self, cx),
                SettingsSection::Accounts => unreachable!(),
            };
            div()
                .id("settings-content-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&self.content_scroll)
                .p(px(14.0))
                .child(body)
                .into_any_element()
        };

        let undo_pill: Option<AnyElement> = self
            .last_deleted_account
            .as_ref()
            .filter(|(_, _, _, ts)| ts.elapsed() <= Duration::from_secs(5))
            .map(|(_, _, label, _)| {
                div()
                    .flex_shrink_0()
                    .px(px(8.0))
                    .py(px(2.5))
                    .rounded_full()
                    .bg(theme::status_warning().opacity(0.15))
                    .border_1()
                    .border_color(theme::status_warning().opacity(0.42))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .max_w(px(150.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::status_warning())
                            .child(format!("已删除「{label}」")),
                    )
                    .child(
                        div()
                            .id("settings-undo-delete")
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme::subtle_control_hover())
                            .hover(|style| style.bg(theme::accent_blue_soft()))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_primary())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.undo_last_deleted_account(window, cx);
                            }))
                            .child("撤销"),
                    )
                    .into_any_element()
            });

        let status_pill: Option<AnyElement> = match &self.toast {
            Some(toast) => {
                let (bg, border, text_color) = match toast.tone {
                    ToastTone::Success => (
                        theme::status_healthy().opacity(0.14),
                        theme::status_healthy().opacity(0.36),
                        theme::status_healthy_text(),
                    ),
                    ToastTone::Warning => (
                        theme::status_warning().opacity(0.15),
                        theme::status_warning().opacity(0.42),
                        theme::status_warning(),
                    ),
                };
                Some(
                    div()
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(2.5))
                        .rounded_full()
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .max_w(px(220.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text_color)
                                .child(toast.message.clone()),
                        )
                        .into_any_element(),
                )
            }
            None if undo_pill.is_some() => None,
            None => Some(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child("自动保存")
                    .into_any_element(),
            ),
        };

        let header = div()
            .h(px(44.0))
            .flex_shrink_0()
            .px(px(16.0))
            .bg(theme::toolbar_surface(material, opacity_pct))
            .border_b_1()
            .border_color(theme::border_stroke())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text_primary())
                            .child(heading),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .children(undo_pill)
                    .children(status_pill)
                    .child(
                        Button::new("settings-close-x")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("关闭设置 (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.flush_pending_text_inputs(cx);
                                this.store.update(cx, |s, cx| s.hide_panel(cx));
                            })),
                    ),
            );

        let account_modal = if self.section == SettingsSection::Accounts {
            render_account_editor_modal(self, cx)
        } else {
            None
        };

        div()
            .id("settings-view-root")
            .relative()
            .size_full()
            .rounded(px(theme::WINDOW_CORNER_RADIUS_PX))
            .bg(theme::window_root_surface(material, opacity_pct))
            .border_1()
            .border_color(theme::edge_dock_border(material, opacity_pct))
            .flex()
            .overflow_hidden()
            .child(self.render_nav_rail(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(scroll_content),
            )
            .when_some(account_modal, |root, modal| root.child(modal))
    }
}
