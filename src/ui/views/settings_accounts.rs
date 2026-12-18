//! 设置页「账户与数据源」子视图（即时生效）：
//! - 启用开关、上下排序、删除与同步 Kettu 均直接写入 `AppStore` 即时同步微签栏与主面板；
//! - 展开单账号编辑抽屉内提供独立的「保存此账号配置」按钮（并在收起/切页时自动保存）。

use gpui_kit::base::Disableable;
use gpui_kit::base::motion::{MotionReveal, transition};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::data::cache::discover_kettu_accounts;
use crate::data::config::resolve_account_accent;
use crate::data::model::{
    AccountConfig, AccountQuota, MotionMode, PanelMaterial, ProviderKind, resolve_account_identity,
};
use crate::ui::format::format_synced_freshness;
use crate::ui::theme;
use crate::ui::widgets::provider_logo::render_provider_logo;

use super::settings_account_editor::render_account_detail_body;
use super::settings_view::SettingsView;
use super::{render_option_chip as render_chip, render_title_subtitle};

pub(super) fn render_accounts_section(
    view: &SettingsView,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let (config, quotas, now_secs) = {
        let s = view.store.read(cx);
        (s.config.clone(), s.quotas.clone(), s.clock_now_secs)
    };
    let material = config.appearance.material;
    let opacity_pct = config.appearance.backdrop_opacity_pct;
    let motion_mode = config.appearance.motion_mode;
    let filter = view.account_filter;

    let mut providers: Vec<ProviderKind> = Vec::new();
    for account in &config.accounts {
        if !providers.contains(&account.provider) {
            providers.push(account.provider);
        }
    }

    let visible_indices: Vec<usize> = config
        .accounts
        .iter()
        .enumerate()
        .filter(|(_, account)| filter.is_none_or(|kind| account.provider == kind))
        .map(|(idx, _)| idx)
        .collect();
    let visible_total = visible_indices.len();

    let account_cards: Vec<AnyElement> = visible_indices
        .iter()
        .enumerate()
        .map(|(vis_pos, &idx)| {
            let account = &config.accounts[idx];
            let accent_hex = resolve_account_accent(&config, account);
            let can_move_up = vis_pos > 0;
            let can_move_down = vis_pos + 1 < visible_total;
            render_account_expander(
                view,
                idx,
                can_move_up,
                can_move_down,
                account,
                &quotas,
                now_secs,
                accent_hex,
                material,
                opacity_pct,
                motion_mode,
                window,
                cx,
            )
            .into_any_element()
        })
        .collect();

    let toolbar = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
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
        );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(toolbar)
        .children(account_cards)
        .into_any_element()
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
                this.show_toast(format!("✓ 已从 Kettu 同步 {added_count} 个新实例"), cx);
            }
        });
    })
    .detach();
}

fn add_new_account(
    this: &mut SettingsView,
    _event: &ClickEvent,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    this.flush_selected_account_inputs(false, cx);
    let active_filter = this.account_filter;
    let mut new_idx = 0usize;
    this.store.update(cx, |s, cx| {
        let next_num = s.config.accounts.len() + 1;
        let mut new_acc = AccountConfig::new_blank(next_num);
        if let Some(provider) = active_filter {
            new_acc.provider = provider;
        }
        s.config.accounts.push(new_acc);
        new_idx = s.config.accounts.len() - 1;
        s.edge_sync_gen = s.edge_sync_gen.wrapping_add(1);
        s.schedule_debounced_save(cx);
        cx.notify();
    });
    this.load_account_inputs(new_idx, window, cx);
    cx.notify();
}

fn move_account(
    this: &mut SettingsView,
    idx: usize,
    move_up: bool,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    this.flush_selected_account_inputs(false, cx);
    let filter = this.account_filter;
    let target = {
        let accounts = &this.store.read(cx).config.accounts;
        if idx >= accounts.len() {
            return;
        }
        if move_up {
            (0..idx)
                .rev()
                .find(|&i| filter.is_none_or(|kind| accounts[i].provider == kind))
        } else {
            ((idx + 1)..accounts.len())
                .find(|&i| filter.is_none_or(|kind| accounts[i].provider == kind))
        }
    };
    let Some(target) = target else {
        return;
    };
    this.store.update(cx, |s, cx| {
        s.mutate_config_and_refresh(cx, |cfg| cfg.accounts.swap(idx, target));
    });
    if let Some(selected) = this.selected_account_idx {
        let next_sel = if selected == idx {
            target
        } else if selected == target {
            idx
        } else {
            selected
        };
        this.load_account_inputs(next_sel, window, cx);
    }
    cx.notify();
}

fn delete_account(
    this: &mut SettingsView,
    del_idx: usize,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    this.clear_delete_confirm();
    this.flush_selected_account_inputs(false, cx);
    if del_idx >= this.store.read(cx).config.accounts.len() {
        return;
    }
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
            this.last_expanded_idx = None;
        }
        Some(sel) if sel > del_idx => {
            this.load_account_inputs(sel - 1, window, cx);
        }
        None => {
            this.last_expanded_idx = None;
        }
        _ => {}
    }
    this.show_toast("✓ 已删除订阅账号", cx);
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

#[allow(clippy::too_many_arguments)]
fn render_account_expander(
    view: &SettingsView,
    idx: usize,
    can_move_up: bool,
    can_move_down: bool,
    account: &AccountConfig,
    quotas: &[AccountQuota],
    now_secs: i64,
    accent_hex: String,
    material: PanelMaterial,
    opacity_pct: u8,
    motion_mode: MotionMode,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let is_expanded = view.selected_account_idx == Some(idx);
    let reveal_progress = if motion_mode == MotionMode::Off {
        if is_expanded { 1.0_f32 } else { 0.0_f32 }
    } else {
        transition(
            (ElementId::from(("settings-account-reveal", idx)), "height"),
            if is_expanded { 1.0_f32 } else { 0.0_f32 },
            theme::reveal_transition(motion_mode),
            window,
            cx,
        )
    };
    let show_body = (is_expanded || reveal_progress > 0.01) && view.last_expanded_idx == Some(idx);
    let confirming_delete = view.pending_delete_account_id.as_deref() == Some(account.id.as_str());
    let account_id_for_delete = account.id.clone();
    let (brand_title, badge_tag, _, _) = resolve_account_identity(account);
    let title = match badge_tag {
        Some(tag) => format!("{brand_title} [{tag}]"),
        None => brand_title,
    };
    let subtitle = format_account_meta_subtitle(quotas, now_secs, account);
    let dot_color = theme::parse_hex_color(&accent_hex);
    let (border_color, expand_icon) = if is_expanded {
        (theme::accent_blue_border(), IconName::ChevronUp)
    } else {
        (
            theme::card_border_for_material(material, opacity_pct, false),
            IconName::ChevronDown,
        )
    };

    div()
        .id(("settings-account-card", idx))
        .w_full()
        .rounded(px(theme::CARD_RADIUS_PX))
        .bg(theme::card_surface(material, opacity_pct))
        .border_1()
        .border_color(border_color)
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(14.0))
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
                        .gap(px(8.0))
                        .child(
                            Switch::new(("settings-account-toggle", idx))
                                .checked(account.enabled)
                                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                    let val = *checked;
                                    this.store.update(cx, |s, cx| {
                                        s.mutate_config_and_refresh(cx, |cfg| {
                                            if let Some(item) = cfg.accounts.get_mut(idx) {
                                                item.enabled = val;
                                            }
                                        });
                                    });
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
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_account_expand(idx, window, cx);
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
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .child(
                            Button::new(("settings-account-up", idx))
                                .ghost()
                                .xsmall()
                                .disabled(!can_move_up)
                                .icon(IconName::ArrowUp)
                                .tooltip("上移排序")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    move_account(this, idx, true, window, cx);
                                })),
                        )
                        .child(
                            Button::new(("settings-account-down", idx))
                                .ghost()
                                .xsmall()
                                .disabled(!can_move_down)
                                .icon(IconName::ArrowDown)
                                .tooltip("下移排序")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    move_account(this, idx, false, window, cx);
                                })),
                        )
                        .child(
                            Button::new(("settings-account-expand", idx))
                                .ghost()
                                .xsmall()
                                .icon(expand_icon)
                                .tooltip(if is_expanded {
                                    "收起编辑"
                                } else {
                                    "展开编辑"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.toggle_account_expand(idx, window, cx);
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
        .when(show_body, |card| {
            let body = render_account_detail_body(view, idx, account, cx);
            card.child(MotionReveal::new(
                ("settings-reveal-box", idx),
                reveal_progress,
                body,
            ))
        })
}
