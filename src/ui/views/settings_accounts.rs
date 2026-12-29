//! 设置页「账户与数据源」子视图（即时生效）：
//! - 启用开关、上下排序、删除与同步 Kettu 均直接写入 `AppStore` 即时同步微签栏与主面板；
//! - 展开单账号编辑抽屉内提供独立的「保存此账号配置」按钮（并在收起/切页时自动保存）。

use std::collections::HashSet;

use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::cache::discover_kettu_accounts;
use crate::data::config::resolve_account_accent;
use crate::data::model::{
    AccountConfig, AccountQuota, PanelMaterial, ProviderKind, resolve_account_identity,
};
use crate::ui::format::format_synced_freshness;
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_provider_logo;

use super::settings_account_editor::render_account_detail_body;
use super::settings_view::SettingsView;
use super::{render_option_chip as render_chip, render_title_subtitle};

const GRIP_VERTICAL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="5" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="19" r="1"/></svg>"#;
const EDIT_PENCIL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg>"#;

#[derive(Clone)]
struct DraggedAccount {
    account_id: String,
    title: String,
    provider: ProviderKind,
    accent_hex: String,
}

struct DraggedAccountGhost {
    title: String,
    provider: ProviderKind,
    accent_hex: String,
}

impl Render for DraggedAccountGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let dot_color = theme::parse_hex_color(&self.accent_hex);
        div()
            .px(px(12.0))
            .py(px(7.0))
            .rounded(px(theme::CARD_RADIUS_PX))
            .bg(theme::card_highlight_bg())
            .border_1()
            .border_color(theme::accent_blue())
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(dot_color),
            )
            .child(render_provider_logo(self.provider, 16.0, true))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::text_primary())
                    .child(self.title.clone()),
            )
    }
}

/// 稳定分区：所有已启用账号始终置顶，已停用账号沉底，各自保持原有相对顺序
pub fn sort_accounts_enabled_first(accounts: &mut [AccountConfig]) {
    accounts.sort_by_key(|account| !account.enabled);
}

/// 拖拽重排账号顺序：支持同组调序与跨组拖入（拖入已启用区自动启用，拖入已停用区自动停用）
pub fn reorder_accounts_by_id(
    accounts: &mut Vec<AccountConfig>,
    dragged_id: &str,
    target_id: &str,
) -> bool {
    if dragged_id == target_id {
        return false;
    }
    let Some(from_idx) = accounts.iter().position(|acc| acc.id == dragged_id) else {
        return false;
    };
    let Some(orig_to_idx) = accounts.iter().position(|acc| acc.id == target_id) else {
        return false;
    };
    let target_enabled = accounts[orig_to_idx].enabled;
    let mut item = accounts.remove(from_idx);
    let was_same_group = item.enabled == target_enabled;
    item.enabled = target_enabled;

    let insert_idx =
        if let Some(cur_target_idx) = accounts.iter().position(|acc| acc.id == target_id) {
            if was_same_group && from_idx < orig_to_idx {
                cur_target_idx + 1
            } else {
                cur_target_idx
            }
        } else {
            accounts.len()
        };
    accounts.insert(insert_idx.min(accounts.len()), item);
    sort_accounts_enabled_first(accounts);
    true
}

pub(super) fn account_scroll_child_index(
    accounts: &[AccountConfig],
    filter: Option<ProviderKind>,
    account_id: &str,
) -> Option<usize> {
    let mut enabled_ids = Vec::new();
    let mut disabled_ids = Vec::new();
    for acc in accounts {
        if filter.is_some_and(|kind| acc.provider != kind) {
            continue;
        }
        if acc.enabled {
            enabled_ids.push(acc.id.as_str());
        } else {
            disabled_ids.push(acc.id.as_str());
        }
    }
    // child 0 is the toolbar
    if let Some(pos) = enabled_ids.iter().position(|&id| id == account_id) {
        return Some(1 + pos);
    }
    if let Some(pos) = disabled_ids.iter().position(|&id| id == account_id) {
        // +1 for toolbar, +enabled_ids.len(), +1 for disabled divider
        return Some(1 + enabled_ids.len() + 1 + pos);
    }
    None
}

pub(super) fn render_accounts_section(
    view: &SettingsView,
    _window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Vec<AnyElement> {
    let (config, quotas, refreshing_ids, now_secs) = {
        let s = view.store.read(cx);
        (
            s.config.clone(),
            s.quotas.clone(),
            s.refreshing_account_ids.clone(),
            s.clock_now_secs,
        )
    };
    let material = config.appearance.material;
    let opacity_pct = config.appearance.backdrop_opacity_pct;
    let filter = view.account_filter;

    let mut providers: Vec<ProviderKind> = Vec::new();
    for account in &config.accounts {
        if !providers.contains(&account.provider) {
            providers.push(account.provider);
        }
    }

    let mut enabled_indices: Vec<usize> = Vec::new();
    let mut disabled_indices: Vec<usize> = Vec::new();
    for (idx, account) in config.accounts.iter().enumerate() {
        if filter.is_some_and(|kind| account.provider != kind) {
            continue;
        }
        if account.enabled {
            enabled_indices.push(idx);
        } else {
            disabled_indices.push(idx);
        }
    }

    let toolbar = div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(4.0))
                .child(render_chip(
                    "settings-filter-all",
                    0,
                    "全部",
                    filter.is_none(),
                    cx.listener(|this, _, _, cx| {
                        this.flush_selected_account_inputs(false, cx);
                        this.account_filter = None;
                        cx.notify();
                    }),
                ))
                .children(providers.into_iter().enumerate().map(|(idx, kind)| {
                    render_chip(
                        "settings-filter-prov",
                        idx,
                        kind.filter_label(),
                        filter == Some(kind),
                        cx.listener(move |this, _, _, cx| {
                            this.flush_selected_account_inputs(false, cx);
                            this.account_filter = Some(kind);
                            cx.notify();
                        }),
                    )
                })),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .flex_shrink_0()
                .child(
                    Button::new("settings-sync-kettu")
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .label("同步 Kettu")
                        .on_click(cx.listener(|this, _, _, cx| sync_kettu_async(this, cx))),
                )
                .child(
                    Button::new("settings-add-account")
                        .primary()
                        .xsmall()
                        .icon(IconName::Plus)
                        .label("添加订阅")
                        .on_click(cx.listener(add_new_account)),
                ),
        )
        .into_any_element();

    let mut items: Vec<AnyElement> = Vec::with_capacity(
        1 + enabled_indices.len()
            + disabled_indices.len()
            + usize::from(!disabled_indices.is_empty()),
    );
    items.push(toolbar);

    for &idx in &enabled_indices {
        let account = &config.accounts[idx];
        let accent_hex = resolve_account_accent(&config, account);
        items.push(
            render_account_row_card(
                view,
                idx,
                account,
                &quotas,
                &refreshing_ids,
                now_secs,
                accent_hex,
                material,
                opacity_pct,
                cx,
            )
            .into_any_element(),
        );
    }

    if !disabled_indices.is_empty() {
        items.push(
            div()
                .w_full()
                .flex_shrink_0()
                .pt(px(6.0))
                .pb(px(2.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(theme::tabular_nums())
                        .text_color(theme::text_muted())
                        .child(format!("已停用 ({})", disabled_indices.len())),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(1.0))
                        .bg(theme::subtle_gradient_divider()),
                )
                .into_any_element(),
        );
        for &idx in &disabled_indices {
            let account = &config.accounts[idx];
            let accent_hex = resolve_account_accent(&config, account);
            items.push(
                render_account_row_card(
                    view,
                    idx,
                    account,
                    &quotas,
                    &refreshing_ids,
                    now_secs,
                    accent_hex,
                    material,
                    opacity_pct,
                    cx,
                )
                .into_any_element(),
            );
        }
    }

    items
}

/// 按 effective_kettu_key 去重，100% 保留用户已修改的别名、标题、档位、备注、色标、开关与排序
pub fn merge_discovered_kettu_accounts(
    accounts: &mut Vec<AccountConfig>,
    discovered: Vec<AccountConfig>,
) -> usize {
    let mut added_count = 0usize;
    for account in discovered {
        let exists = accounts.iter().any(|existing| {
            existing.effective_kettu_key().is_some()
                && existing.effective_kettu_key() == account.effective_kettu_key()
        });
        if !exists {
            accounts.push(account);
            added_count += 1;
        }
    }
    added_count
}

fn sync_kettu_async(_this: &mut SettingsView, cx: &mut Context<SettingsView>) {
    cx.spawn(async move |weak_view, cx| {
        let discovered = cx
            .background_executor()
            .spawn(async { discover_kettu_accounts() })
            .await;
        let _ = weak_view.update(cx, |this, cx| {
            let mut added_count = 0usize;
            this.store.update(cx, |s, cx| {
                added_count = merge_discovered_kettu_accounts(&mut s.config.accounts, discovered);
                if added_count > 0 {
                    sort_accounts_enabled_first(&mut s.config.accounts);
                    s.edge_sync_gen = s.edge_sync_gen.wrapping_add(1);
                    s.schedule_debounced_save(cx);
                    s.refreshing = true;
                    s.request_refresh(false);
                    cx.notify();
                }
            });
            if added_count == 0 {
                this.show_toast("✓ 已是最新，无新增 Kettu 实例", cx);
            } else {
                sync_selected_index_after_reorder(this, cx);
                this.show_toast(format!("✓ 已从 Kettu 同步 {added_count} 个新实例"), cx);
            }
        });
    })
    .detach();
}

fn sync_selected_index_after_reorder(this: &mut SettingsView, cx: &mut Context<SettingsView>) {
    if let Some(sel_id) = this.selected_account_id.as_deref() {
        let new_pos = this
            .store
            .read(cx)
            .config
            .accounts
            .iter()
            .position(|acc| acc.id == sel_id);
        if let Some(pos) = new_pos {
            this.selected_account_idx = Some(pos);
        } else {
            this.selected_account_idx = None;
            this.selected_account_id = None;
        }
    }
}

fn add_new_account(
    this: &mut SettingsView,
    _event: &ClickEvent,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    this.flush_selected_account_inputs(false, cx);
    let active_filter = this.account_filter;
    let mut new_id = String::new();
    this.store.update(cx, |s, cx| {
        let next_num = s.config.accounts.len() + 1;
        let mut new_acc = AccountConfig::new_blank(next_num);
        if let Some(provider) = active_filter {
            new_acc.provider = provider;
        }
        new_id = new_acc.id.clone();
        s.config.accounts.push(new_acc);
        sort_accounts_enabled_first(&mut s.config.accounts);
        s.edge_sync_gen = s.edge_sync_gen.wrapping_add(1);
        s.schedule_debounced_save(cx);
        cx.notify();
    });
    if !new_id.is_empty() {
        this.focus_and_expand_account_by_id(&new_id, window, cx);
    }
    cx.notify();
}

pub(super) fn duplicate_account(
    this: &mut SettingsView,
    src_idx: usize,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    this.flush_selected_account_inputs(false, cx);
    let mut new_id = String::new();
    this.store.update(cx, |s, cx| {
        let Some(orig) = s.config.accounts.get(src_idx).cloned() else {
            return;
        };
        let next_num = s.config.accounts.len() + 1;
        let blank = AccountConfig::new_blank(next_num);
        let mut cloned = orig;
        cloned.id = blank.id;
        if let Some(alias) = cloned.alias.as_mut() {
            *alias = format!("{alias} 副本");
        } else if let Some(title) = cloned.custom_title.as_mut() {
            *title = format!("{title} 副本");
        } else {
            cloned.alias = Some("副本".to_string());
        }
        new_id = cloned.id.clone();
        s.mutate_config_and_refresh(cx, |cfg| {
            let insert_at = (src_idx + 1).min(cfg.accounts.len());
            cfg.accounts.insert(insert_at, cloned);
            sort_accounts_enabled_first(&mut cfg.accounts);
        });
    });
    if !new_id.is_empty() {
        this.focus_and_expand_account_by_id(&new_id, window, cx);
        this.show_toast("✓ 已复制账号配置", cx);
    }
}

pub(super) fn move_account_step(
    this: &mut SettingsView,
    idx: usize,
    move_up: bool,
    cx: &mut Context<SettingsView>,
) {
    this.flush_selected_account_inputs(false, cx);
    let filter = this.account_filter;
    let mut moved = false;
    this.store.update(cx, |s, cx| {
        let Some(target_enabled) = s.config.accounts.get(idx).map(|a| a.enabled) else {
            return;
        };
        let group_indices: Vec<usize> = s
            .config
            .accounts
            .iter()
            .enumerate()
            .filter(|(_, acc)| {
                acc.enabled == target_enabled && filter.is_none_or(|kind| acc.provider == kind)
            })
            .map(|(i, _)| i)
            .collect();
        let Some(pos) = group_indices.iter().position(|&i| i == idx) else {
            return;
        };
        let neighbor_idx = if move_up {
            pos.checked_sub(1)
                .and_then(|p| group_indices.get(p).copied())
        } else {
            group_indices.get(pos + 1).copied()
        };
        if let Some(other_idx) = neighbor_idx {
            s.mutate_config_and_refresh(cx, |cfg| {
                cfg.accounts.swap(idx, other_idx);
                sort_accounts_enabled_first(&mut cfg.accounts);
            });
            moved = true;
        }
    });
    if moved {
        sync_selected_index_after_reorder(this, cx);
        this.show_toast(
            if move_up {
                "✓ 已上移订阅顺序"
            } else {
                "✓ 已下移订阅顺序"
            },
            cx,
        );
    }
}

fn reorder_account_by_drag(
    this: &mut SettingsView,
    dragged_id: &str,
    target_id: &str,
    cx: &mut Context<SettingsView>,
) {
    this.flush_selected_account_inputs(false, cx);
    let mut moved = false;
    this.store.update(cx, |s, cx| {
        s.mutate_config_and_refresh(cx, |cfg| {
            moved = reorder_accounts_by_id(&mut cfg.accounts, dragged_id, target_id);
        });
    });
    if moved {
        sync_selected_index_after_reorder(this, cx);
        this.show_toast("✓ 已更新订阅排序", cx);
    }
}

fn delete_account(
    this: &mut SettingsView,
    del_idx: usize,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    this.clear_delete_confirm();
    this.flush_selected_account_inputs(false, cx);
    let removed = this.store.read(cx).config.accounts.get(del_idx).cloned();
    let Some(removed_account) = removed else {
        return;
    };
    let (brand_title, badge_tag, _, _) = resolve_account_identity(&removed_account);
    let label = match badge_tag {
        Some(tag) => format!("{brand_title} [{tag}]"),
        None => brand_title,
    };
    this.store.update(cx, |s, cx| {
        s.mutate_config_and_refresh(cx, |cfg| {
            if del_idx < cfg.accounts.len() {
                cfg.accounts.remove(del_idx);
            }
        });
    });
    match this.selected_account_idx {
        Some(sel) if sel == del_idx => {
            this.selected_account_idx = None;
            this.selected_account_id = None;
            this.restore_panel_focus(window, cx);
        }
        Some(sel) if sel > del_idx => {
            this.selected_account_idx = Some(sel - 1);
        }
        _ => {}
    }
    this.record_deleted_account_for_undo(del_idx, removed_account, label, cx);
}

fn format_account_meta_subtitle(
    quotas: &[AccountQuota],
    now_secs: i64,
    account: &AccountConfig,
) -> String {
    if let Some(quota) = quotas
        .iter()
        .find(|item| item.account_id == account.id && !item.pools.is_empty())
    {
        let mut parts = Vec::with_capacity(3);
        if let Some(sub) = quota.subtitle_override.as_deref() {
            parts.push(sub.to_string());
        } else if let Some(email) = quota.masked_email.as_deref() {
            parts.push(email.to_string());
        }
        if let Some(tier) = quota.tier_badge.as_deref() {
            parts.push(tier.to_string());
        }
        parts.push(format!(
            "{} 同步于 {}",
            quota.source.friendly_label(quota.via_proxy),
            format_synced_freshness(quota.synced_at, now_secs)
        ));
        return parts.join(" · ");
    }

    let missing_key = account
        .api_key
        .as_deref()
        .is_none_or(|val| val.trim().is_empty());
    if !account.enabled && missing_key {
        return if account.provider.is_api_key_provider() {
            "已停用 · 填写 API Key 后启用".to_string()
        } else {
            "已停用 · 开启后将读取本地缓存或 CLI 同步".to_string()
        };
    }
    match &account.instance_key {
        Some(key) => format!("{} · Kettu {key}", account.provider.display_name()),
        None => account.provider.display_name().to_string(),
    }
}

fn render_health_capsule(
    idx: usize,
    account: &AccountConfig,
    quota: Option<&AccountQuota>,
    is_refreshing: bool,
) -> Option<AnyElement> {
    if is_refreshing {
        return Some(
            div()
                .px(px(6.5))
                .py(px(1.5))
                .rounded_full()
                .bg(theme::accent_blue_soft())
                .border_1()
                .border_color(theme::accent_blue_border())
                .flex()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .child(
                    div()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded_full()
                        .bg(theme::accent_blue()),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::accent_blue_text())
                        .child("刷新中"),
                )
                .into_any_element(),
        );
    }

    if !account.enabled {
        return None;
    }

    let quota = quota?;
    if let Some(err) = quota.error.as_deref() {
        let err_tip = err.to_string();
        return Some(
            div()
                .id(("settings-account-health-err", idx))
                .px(px(6.5))
                .py(px(1.5))
                .rounded_full()
                .bg(theme::status_warning().opacity(0.15))
                .border_1()
                .border_color(theme::status_warning().opacity(0.42))
                .flex()
                .items_center()
                .gap(px(4.0))
                .flex_shrink_0()
                .tooltip(move |window, cx| {
                    theme::build_wrapped_tooltip(err_tip.clone(), window, cx)
                })
                .child(
                    div()
                        .w(px(5.0))
                        .h(px(5.0))
                        .rounded_full()
                        .bg(theme::status_warning()),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::status_warning())
                        .child("异常"),
                )
                .into_any_element(),
        );
    }

    let (_, bottleneck) = quota.bottleneck()?;
    let pct = bottleneck.remaining_pct().round().clamp(0.0, 100.0) as u32;
    let (dot_color, text_color, bg_color, border_color) = if pct >= 50 {
        (
            theme::status_healthy(),
            theme::status_healthy_text(),
            theme::status_healthy().opacity(0.12),
            theme::status_healthy().opacity(0.32),
        )
    } else if pct >= 20 {
        (
            theme::status_warning(),
            theme::status_warning(),
            theme::status_warning().opacity(0.14),
            theme::status_warning().opacity(0.38),
        )
    } else {
        (
            theme::status_exhausted_dot(),
            theme::status_exhausted_text(),
            theme::status_exhausted_dot().opacity(0.14),
            theme::status_exhausted_dot().opacity(0.38),
        )
    };

    Some(
        div()
            .px(px(6.5))
            .py(px(1.5))
            .rounded_full()
            .bg(bg_color)
            .border_1()
            .border_color(border_color)
            .flex()
            .items_center()
            .gap(px(4.0))
            .flex_shrink_0()
            .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(dot_color))
            .child(
                div()
                    .font_family(theme::FONT_MONO)
                    .font_features(theme::tabular_nums())
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text_color)
                    .child(format!("{pct}%")),
            )
            .into_any_element(),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_account_row_card(
    view: &SettingsView,
    idx: usize,
    account: &AccountConfig,
    quotas: &[AccountQuota],
    refreshing_ids: &HashSet<String>,
    now_secs: i64,
    accent_hex: String,
    material: PanelMaterial,
    opacity_pct: u8,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let is_editing = view.resolve_selected_account_index(cx) == Some(idx);
    let is_refreshing = refreshing_ids.contains(&account.id);
    let account_quota = quotas.iter().find(|item| item.account_id == account.id);
    let health_capsule = render_health_capsule(idx, account, account_quota, is_refreshing);
    let confirming_delete = view.pending_delete_account_id.as_deref() == Some(account.id.as_str());
    let account_id_for_delete = account.id.clone();
    let account_id_for_toggle = account.id.clone();
    let account_id_for_drag_over = account.id.clone();
    let account_id_for_drop = account.id.clone();
    let (brand_title, badge_tag, _, _) = resolve_account_identity(account);
    let title = match badge_tag {
        Some(tag) => format!("{brand_title} [{tag}]"),
        None => brand_title,
    };
    let subtitle = format_account_meta_subtitle(quotas, now_secs, account);
    let dot_color = theme::parse_hex_color(&accent_hex);
    let drag_payload = DraggedAccount {
        account_id: account.id.clone(),
        title: title.clone(),
        provider: account.provider,
        accent_hex: accent_hex.clone(),
    };
    let border_color = if is_editing {
        theme::accent_blue_border()
    } else {
        theme::card_border_for_material(material, opacity_pct, false)
    };

    div()
        .id(("settings-account-card", idx))
        .relative()
        .overflow_hidden()
        .w_full()
        .flex_shrink_0()
        .rounded(px(theme::CARD_RADIUS_PX))
        .bg(theme::card_surface_gradient(material, opacity_pct))
        .border_1()
        .border_color(border_color)
        .when(!account.enabled, |card| card.opacity(0.76))
        .child(
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(1.0))
                .bg(theme::specular_top_highlight(opacity_pct)),
        )
        .drag_over::<DraggedAccount>(move |style, dragged, _window, _cx| {
            if dragged.account_id != account_id_for_drag_over {
                style
                    .border_color(theme::accent_blue())
                    .bg(theme::accent_blue_soft())
            } else {
                style
            }
        })
        .on_drop(
            cx.listener(move |this, dragged: &DraggedAccount, _window, cx| {
                reorder_account_by_drag(this, &dragged.account_id, &account_id_for_drop, cx);
            }),
        )
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(12.0))
                .py(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .id(("settings-account-drag-handle", idx))
                                .flex_shrink_0()
                                .px(px(2.0))
                                .py(px(4.0))
                                .cursor_grab()
                                .tooltip(|window, cx| {
                                    theme::build_wrapped_tooltip("按住拖动调整顺序", window, cx)
                                })
                                .on_drag(drag_payload.clone(), |drag, _offset, _window, cx| {
                                    cx.new(|_| DraggedAccountGhost {
                                        title: drag.title.clone(),
                                        provider: drag.provider,
                                        accent_hex: drag.accent_hex.clone(),
                                    })
                                })
                                .child(
                                    Icon::default()
                                        .data(GRIP_VERTICAL_SVG)
                                        .xsmall()
                                        .text_color(theme::text_muted()),
                                ),
                        )
                        .child(
                            Switch::new(("settings-account-toggle", idx))
                                .checked(account.enabled)
                                .on_click(cx.listener(move |this, checked: &bool, _window, cx| {
                                    let val = *checked;
                                    this.flush_selected_account_inputs(false, cx);
                                    this.store.update(cx, |s, cx| {
                                        s.mutate_config_and_refresh(cx, |cfg| {
                                            if let Some(item) = cfg
                                                .accounts
                                                .iter_mut()
                                                .find(|acc| acc.id == account_id_for_toggle)
                                            {
                                                item.enabled = val;
                                            }
                                            sort_accounts_enabled_first(&mut cfg.accounts);
                                        });
                                    });
                                    sync_selected_index_after_reorder(this, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("settings-account-row-toggle", idx))
                                .flex_1()
                                .min_w_0()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .on_drag(drag_payload, |drag, _offset, _window, cx| {
                                    cx.new(|_| DraggedAccountGhost {
                                        title: drag.title.clone(),
                                        provider: drag.provider,
                                        accent_hex: drag.accent_hex.clone(),
                                    })
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_account_editor(idx, window, cx);
                                }))
                                .child(
                                    div()
                                        .w(px(8.0))
                                        .h(px(8.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(dot_color),
                                )
                                .child(render_provider_logo(account.provider, 20.0, true))
                                .child(render_title_subtitle(title, subtitle)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .flex_shrink_0()
                        .when_some(health_capsule, |row, pill| row.child(pill))
                        .child(
                            Button::new(("settings-account-edit", idx))
                                .ghost()
                                .xsmall()
                                .icon(Icon::default().data(EDIT_PENCIL_SVG).xsmall())
                                .tooltip("弹窗编辑订阅")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_account_editor(idx, window, cx);
                                })),
                        )
                        .child(div().ml(px(4.0)).child(if confirming_delete {
                            Button::new(("settings-account-delete-confirm", idx))
                                .danger()
                                .xsmall()
                                .label("确认删除")
                                .tooltip("再次点击将删除此账号（3 秒内有效）")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    delete_account(this, idx, window, cx);
                                }))
                        } else {
                            Button::new(("settings-account-delete", idx))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Delete)
                                .tooltip("删除订阅（需二次确认）")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.arm_delete_confirm(account_id_for_delete.clone(), cx);
                                }))
                        })),
                ),
        )
}

/// 设置窗内居中账号编辑模态弹窗（点击遮罩/关闭按钮/Esc 自动保存并关闭，不挤动背后列表）
pub(super) fn render_account_editor_modal(
    view: &SettingsView,
    cx: &mut Context<SettingsView>,
) -> Option<AnyElement> {
    let idx = view.resolve_selected_account_index(cx)?;
    let (config, quotas, refreshing_ids, now_secs) = {
        let s = view.store.read(cx);
        (
            s.config.clone(),
            s.quotas.clone(),
            s.refreshing_account_ids.clone(),
            s.clock_now_secs,
        )
    };
    let account = config.accounts.get(idx)?;
    let filter = view.account_filter;
    let group_indices: Vec<usize> = config
        .accounts
        .iter()
        .enumerate()
        .filter(|(_, acc)| {
            acc.enabled == account.enabled && filter.is_none_or(|kind| acc.provider == kind)
        })
        .map(|(i, _)| i)
        .collect();
    let group_pos = group_indices.iter().position(|&i| i == idx);
    let can_move_up = group_pos.is_some_and(|p| p > 0);
    let can_move_down = group_pos.is_some_and(|p| p + 1 < group_indices.len());

    let account_quota = quotas.iter().find(|item| item.account_id == account.id);
    let is_refreshing = refreshing_ids.contains(&account.id);
    let accent_hex = resolve_account_accent(&config, account);
    let dot_color = theme::parse_hex_color(&accent_hex);
    let (brand_title, badge_tag, _, _) = resolve_account_identity(account);
    let title = match badge_tag {
        Some(tag) => format!("{brand_title} [{tag}]"),
        None => brand_title,
    };

    let body = render_account_detail_body(
        view,
        idx,
        account,
        account_quota,
        is_refreshing,
        now_secs,
        can_move_up,
        can_move_down,
        cx,
    );

    Some(
        div()
            .id("settings-account-modal-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x0000008c))
            .flex()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_account_editor(window, cx);
                }),
            )
            .child(
                div()
                    .w(px(556.0))
                    .max_h(px(472.0))
                    .rounded(px(theme::WINDOW_CORNER_RADIUS_PX))
                    .bg(rgb(0x1e2128))
                    .border_1()
                    .border_color(theme::border_stroke_hover())
                    .shadow(theme::card_hover_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_mouse_down(MouseButton::Right, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .h(px(42.0))
                            .flex_shrink_0()
                            .px(px(14.0))
                            .bg(rgb(0x232730))
                            .border_b_1()
                            .border_color(theme::border_stroke())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(8.0))
                                            .h(px(8.0))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(dot_color),
                                    )
                                    .child(render_provider_logo(account.provider, 18.0, true))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::text_primary())
                                            .child(format!("编辑 · {title}")),
                                    ),
                            )
                            .child(
                                Button::new("settings-modal-close-x")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .tooltip("关闭编辑 (Esc)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_account_editor(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-account-modal-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .focus_trap("settings-account-modal-dialog", &view.modal_focus_handle),
            )
            .into_any_element(),
    )
}
