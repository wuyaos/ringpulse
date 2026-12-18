//! 设置页「账户与数据源」子视图（即时生效）：
//! - 启用开关、上下排序、删除与同步 Kettu 均直接写入 `AppStore` 即时同步微签栏与主面板；
//! - 展开单账号编辑抽屉内提供独立的「保存此账号配置」按钮（并在收起/切页时自动保存）。

use gpui_kit::base::motion::{MotionReveal, transition};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName, Sizable};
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

const GRIP_VERTICAL_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="5" r="1"/><circle cx="9" cy="12" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="19" r="1"/></svg>"#;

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

    let mut account_cards: Vec<AnyElement> = Vec::with_capacity(
        enabled_indices.len() + disabled_indices.len() + usize::from(!disabled_indices.is_empty()),
    );
    for &idx in &enabled_indices {
        let account = &config.accounts[idx];
        let accent_hex = resolve_account_accent(&config, account);
        account_cards.push(
            render_account_expander(
                view,
                idx,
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
            .into_any_element(),
        );
    }

    if !disabled_indices.is_empty() {
        account_cards.push(
            div()
                .w_full()
                .pt(px(6.0))
                .pb(px(2.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child(format!("已停用 ({})", disabled_indices.len())),
                )
                .child(div().flex_1().h(px(1.0)).bg(theme::border_stroke()))
                .into_any_element(),
        );
        for &idx in &disabled_indices {
            let account = &config.accounts[idx];
            let accent_hex = resolve_account_accent(&config, account);
            account_cards.push(
                render_account_expander(
                    view,
                    idx,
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
                .into_any_element(),
            );
        }
    }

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
                this.show_toast(format!("✓ 已从 Kettu 同步 {added_count} 个新实例"), cx);
            }
        });
    })
    .detach();
}

fn sync_selected_index_after_reorder(
    this: &mut SettingsView,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    if let Some(sel_id) = this.selected_account_id.clone() {
        let new_pos = this
            .store
            .read(cx)
            .config
            .accounts
            .iter()
            .position(|acc| acc.id == sel_id);
        if let Some(pos) = new_pos {
            this.load_account_inputs(pos, window, cx);
        } else {
            this.selected_account_idx = None;
            this.selected_account_id = None;
            this.last_expanded_idx = None;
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
    if let Some(new_idx) = this
        .store
        .read(cx)
        .config
        .accounts
        .iter()
        .position(|acc| acc.id == new_id)
    {
        this.load_account_inputs(new_idx, window, cx);
    }
    cx.notify();
}

fn reorder_account_by_drag(
    this: &mut SettingsView,
    dragged_id: &str,
    target_id: &str,
    window: &mut Window,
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
        sync_selected_index_after_reorder(this, window, cx);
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
        .when(!account.enabled, |card| card.opacity(0.76))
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
            cx.listener(move |this, dragged: &DraggedAccount, window, cx| {
                reorder_account_by_drag(
                    this,
                    &dragged.account_id,
                    &account_id_for_drop,
                    window,
                    cx,
                );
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
                                .on_click(cx.listener(move |this, checked: &bool, window, cx| {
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
                                    sync_selected_index_after_reorder(this, window, cx);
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
