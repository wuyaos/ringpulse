use std::collections::HashSet;

use gpui_kit::rgba;

use crate::data::cache::normalize_expired_pools;
use crate::data::config::migrate_legacy_config;
use crate::data::fetch::{merge_kettu_identity_fields, resolve_l1_kettu_ttl_secs};
use crate::data::model::{
    AccountConfig, AccountQuota, AgyPoolView, AppConfig, CURRENT_CONFIG_VERSION, CenterPctMode,
    DEFAULT_BACKDROP_OPACITY_PCT, DataSourceTier, DockSide, EdgeCountdownMode, EdgeDockSize,
    EffectivePolicy, MotionMode, PanelMaterial, ProviderKind, ProxyMode, QuotaPool, QuotaWindow,
    ViewMode, WindowMode, resolve_account_identity,
};
use crate::platform::edge_autohide::{
    eval_damped_spring, eval_fluent_curve, eval_motion_curve, is_point_in_dock_wake_band,
    motion_window_duration_ms,
};
use crate::platform::{
    PhysicalRect, compute_edge_dock_rect_in_work, compute_edge_retracted_rect_in_work,
    compute_edge_tooltip_rect_in_work, detect_dock_side_with_hysteresis,
};
use crate::ui::color_ladder::resolve_slot_ambient_strip_color;
use crate::ui::format::{format_account_meta_line, format_account_meta_line_with_state};
use crate::ui::store::merge_single_account_quota_update;
use crate::ui::theme;
use crate::ui::views::context_menu::{ContextMenuSnapshot, compute_context_menu_height_px};
use crate::ui::views::edge_dock::{
    compute_edge_dock_logical_size_px, compute_slot_center_point_logical_px,
    hit_test_slot_at_logical_point,
};
use crate::ui::views::edge_tooltip::estimate_popover_card_height_px;
use crate::ui::views::settings_accounts::merge_discovered_kettu_accounts;
use crate::ui::widgets::quota_bar::collect_quota_bar_specs;

fn make_window(label: &str, used_pct: f32, reset_at: Option<i64>) -> QuotaWindow {
    QuotaWindow {
        label: label.to_string(),
        used_pct,
        used_count: Some(40.0),
        total_count: Some(100.0),
        unit: Some("次".into()),
        reset_at,
        reset_elapsed_in_cache: false,
    }
}

fn sample_quota(pools: Vec<QuotaPool>) -> AccountQuota {
    AccountQuota {
        account_id: "agy-1".into(),
        provider_title: "Antigravity".into(),
        badge_tag: Some("2077".into()),
        user_alias: None,
        instance_tag: Some("2077".into()),
        provider: ProviderKind::Antigravity,
        plan_label: None,
        plan_tier: None,
        tier_badge: Some("Ultra".into()),
        subtitle_override: None,
        masked_email: Some("abc***xy@gmail.com".into()),
        raw_email: Some("abcdefxy@gmail.com".into()),
        accent_hex: "#4cc2ff".into(),
        pools,
        source: DataSourceTier::KettuCache,
        via_proxy: false,
        synced_at: 1_000,
        error: None,
    }
}

#[test]
fn bottleneck_and_concentric_windows_pick_worst_per_cycle() {
    let quota = sample_quota(vec![
        QuotaPool {
            pool_name: Some("Gemini".into()),
            short_window: Some(make_window("5h", 32.0, Some(2000))),
            long_window: Some(make_window("7d", 48.0, Some(9000))),
        },
        QuotaPool {
            pool_name: Some("Claude & GPT".into()),
            short_window: Some(make_window("5h", 86.0, Some(1800))),
            long_window: Some(make_window("7d", 61.0, Some(8000))),
        },
    ]);

    let (pool_name, worst) = quota.bottleneck().expect("bottleneck exists");
    assert_eq!(pool_name, Some("Claude & GPT"));
    assert_eq!(worst.used_pct, 86.0);

    let (outer, inner) = quota.resolve_concentric_windows();
    assert_eq!(outer.expect("outer").used_pct, 86.0);
    assert_eq!(inner.expect("inner").used_pct, 61.0);
}

#[test]
fn expired_reset_at_normalizes_window_to_full_idle() {
    let mut pools = vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 92.0, Some(1_000))),
        long_window: Some(make_window("7d", 55.0, Some(9_000))),
    }];

    normalize_expired_pools(&mut pools, 1_500);

    let short_win = pools[0].short_window.as_ref().expect("short");
    assert_eq!(short_win.used_pct, 0.0);
    assert_eq!(short_win.used_count, Some(0.0));
    assert_eq!(short_win.reset_at, None);
    assert!(short_win.reset_elapsed_in_cache);

    let long_win = pools[0].long_window.as_ref().expect("long");
    assert_eq!(long_win.used_pct, 55.0);
    assert!(!long_win.reset_elapsed_in_cache);
}

#[test]
fn alias_and_brand_title_coexist_without_overwriting_brand() {
    let account = AccountConfig {
        id: "kettu-antigravity-2077".into(),
        name: "Antigravity".into(),
        alias: Some("主力".into()),
        provider: ProviderKind::Antigravity,
        instance_key: Some("antigravity~2077".into()),
        ..AccountConfig::new_blank(1)
    };
    let (title, badge, user_alias, instance_tag) = resolve_account_identity(&account);
    assert_eq!(title, "Antigravity");
    assert_eq!(badge.as_deref(), Some("主力"));
    assert_eq!(user_alias.as_deref(), Some("主力"));
    assert_eq!(instance_tag.as_deref(), Some("2077"));
}

#[test]
fn legacy_panel_mode_config_deserializes_cleanly() {
    let legacy_toml = r#"
[appearance]
material = "blurred"
animations = true
always_on_top = true
view_mode = "used"
panel_mode = "edge_docked"
dock_side = "right"
"#;
    let config: AppConfig = toml::from_str(legacy_toml).expect("parse legacy config");
    assert_eq!(config.appearance.config_version, 0);
    assert_eq!(config.appearance.window_mode, WindowMode::EdgeDock);
    assert_eq!(config.appearance.material, PanelMaterial::Acrylic);
    assert_eq!(config.appearance.view_mode, ViewMode::Used);
    assert_eq!(config.appearance.auto_poll_secs, 60);
    assert!(!config.appearance.edge_hover_peek);
    assert!(!config.appearance.global_hotkey);
}

#[test]
fn focus_window_respects_center_pct_mode_and_cycle_duration() {
    let quota = sample_quota(vec![
        QuotaPool {
            pool_name: Some("Gemini".into()),
            short_window: Some(make_window("5h", 10.0, Some(2_000))),
            long_window: Some(make_window("7d", 44.9, Some(80_000))),
        },
        QuotaPool {
            pool_name: Some("Claude & GPT".into()),
            short_window: Some(make_window("5h", 0.0, None)),
            long_window: Some(make_window("7d", 86.8, Some(150_000))),
        },
    ]);

    let (_, bottle) = quota
        .resolve_display_focus_window(CenterPctMode::Bottleneck, 1_000)
        .expect("bottleneck");
    assert_eq!(bottle.used_pct, 86.8);

    let (_, short_win) = quota
        .resolve_display_focus_window(CenterPctMode::ShortCycle, 1_000)
        .expect("short");
    assert_eq!(short_win.used_pct, 10.0);
    assert_eq!(short_win.cycle_duration_secs(), Some(5 * 3_600));

    let (_, long_win) = quota
        .resolve_display_focus_window(CenterPctMode::LongCycle, 1_000)
        .expect("long");
    assert_eq!(long_win.used_pct, 86.8);
    assert_eq!(long_win.cycle_duration_secs(), Some(7 * 86_400));

    assert_eq!(
        make_window("月度", 10.0, None).cycle_duration_secs(),
        Some(30 * 86_400)
    );
    assert_eq!(
        make_window("2 周", 10.0, None).cycle_duration_secs(),
        Some(14 * 86_400)
    );
}

#[test]
fn l1_cache_policy_prevents_oauth_penetration_and_preserves_kettu_email() {
    let oauth_account = AccountConfig {
        provider: ProviderKind::Codex,
        ..AccountConfig::new_blank(1)
    };
    let api_account = AccountConfig {
        provider: ProviderKind::ZaiGlobal,
        ..AccountConfig::new_blank(2)
    };
    let policy = EffectivePolicy {
        refresh_interval_secs: 300,
        cache_ttl_secs: 300,
        proxy_mode: ProxyMode::System,
        proxy_url: Some("http://127.0.0.1:7890".into()),
    };

    assert_eq!(resolve_l1_kettu_ttl_secs(&oauth_account, &policy), 300);
    assert_eq!(resolve_l1_kettu_ttl_secs(&api_account, &policy), 300);

    // 验证 API Key 分类策略节流、reset_at 跨点穿透、变更 Key 自动失效、失败退避以及 L1/L2 新鲜度择优
    let mut zai = api_account.clone();
    zai.id = "zai-throttle-test".into();
    zai.api_key = Some("1111aaaa.secret9999".into());
    let mut cached_quota = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 12.0, Some(10_500))),
        long_window: Some(make_window("7d", 4.0, Some(90_000))),
    }]);
    cached_quota.account_id = zai.id.clone();
    cached_quota.provider = ProviderKind::ZaiGlobal;
    cached_quota.plan_label = Some("Coding Max".into());
    cached_quota.raw_email = None;
    crate::data::fetch::seed_direct_quota_cache_for_test(&zai, &policy, cached_quota, 10_000);

    // 1. 60s / 240s 内命中分类策略 300s 节流缓存，不重复直连
    assert!(
        crate::data::fetch::read_fresh_direct_cache_for_test(
            &zai,
            "#22d3ee".into(),
            &policy,
            10_060
        )
        .is_some()
    );
    assert!(
        crate::data::fetch::read_fresh_direct_cache_for_test(
            &zai,
            "#22d3ee".into(),
            &policy,
            10_240
        )
        .is_some()
    );
    // 2. 超过 300s 刷新间隔后缓存过期，允许再次拉取
    assert!(
        crate::data::fetch::read_fresh_direct_cache_for_test(
            &zai,
            "#22d3ee".into(),
            &policy,
            10_300
        )
        .is_none()
    );
    // 3. 即使在 300s 间隔内，若窗口跨过 reset_at (10_500)，也立即穿透获取新周期
    let mut soon_reset = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 40.0, Some(10_120))),
        long_window: None,
    }]);
    soon_reset.account_id = zai.id.clone();
    assert!(!crate::data::fetch::is_direct_cache_fresh(
        10_000,
        10_120,
        300,
        &soon_reset
    ));
    // 4. 修改 API Key 或代理后指纹变更，缓存立即失效
    let mut rotated_zai = zai.clone();
    rotated_zai.api_key = Some("2222bbbb.secret8888".into());
    assert!(
        crate::data::fetch::read_fresh_direct_cache_for_test(
            &rotated_zai,
            "#22d3ee".into(),
            &policy,
            10_060
        )
        .is_none()
    );
    // 5. 失败冷却退避（60..300s）与 L1/L2 新鲜度择优
    assert!(crate::data::fetch::is_direct_retry_cooling_down(
        10_000, 10_120, 300
    ));
    assert!(!crate::data::fetch::is_direct_retry_cooling_down(
        10_000, 10_300, 300
    ));
    let mut l1 = sample_quota(Vec::new());
    l1.synced_at = 10_000;
    let mut l2 = sample_quota(Vec::new());
    l2.synced_at = 10_180;
    l2.source = DataSourceTier::LocalAgentCache;
    let picked = crate::data::fetch::pick_fresher_cache(Some(l1), Some(l2)).expect("picked");
    assert_eq!(picked.source, DataSourceTier::LocalAgentCache);

    let mut direct_quota = AccountQuota::empty(&oauth_account, "#10b981".into(), None);
    direct_quota.source = DataSourceTier::DirectApi;
    direct_quota.via_proxy = true;
    assert_eq!(
        direct_quota.source.friendly_label(direct_quota.via_proxy),
        "官方接口（经代理）"
    );
    assert_eq!(
        DataSourceTier::KettuCache.friendly_label(false),
        "Kettu 本地同步"
    );

    let kettu_meta = sample_quota(Vec::new());
    merge_kettu_identity_fields(&mut direct_quota, &kettu_meta);
    assert_eq!(
        direct_quota.masked_email.as_deref(),
        Some("abc***xy@gmail.com")
    );
    assert_eq!(
        direct_quota.raw_email.as_deref(),
        Some("abcdefxy@gmail.com")
    );
    assert_eq!(direct_quota.tier_badge.as_deref(), Some("Ultra"));
}

#[test]
fn kettu_account_respects_custom_title_tier_and_subtitle_overrides() {
    let custom_acc = AccountConfig {
        id: "kettu-antigravity-2077".into(),
        name: "Antigravity".into(),
        alias: Some("主力".into()),
        custom_title: Some("AG 个人主力".into()),
        tier_override: Some("Ultra 20x".into()),
        subtitle_override: Some("日常编码主力".into()),
        accent_color: Some("#a855f7".into()),
        provider: ProviderKind::Antigravity,
        instance_key: Some("antigravity~2077".into()),
        ..AccountConfig::new_blank(1)
    };

    let mut quota = sample_quota(Vec::new());
    quota.apply_account_metadata(&custom_acc, "#a855f7".into(), Some("Ultra".into()));

    assert_eq!(quota.provider_title, "AG 个人主力");
    assert_eq!(quota.badge_tag.as_deref(), Some("主力"));
    assert_eq!(quota.user_alias.as_deref(), Some("主力"));
    assert_eq!(quota.tier_badge.as_deref(), Some("Ultra 20x"));
    assert_eq!(quota.subtitle_override.as_deref(), Some("日常编码主力"));
    assert!(format_account_meta_line(&quota, 1_010).starts_with("日常编码主力 ·"));

    // 同步 Kettu 去重不得产生重复项，也不得覆盖用户已修改字段
    let mut accounts = vec![custom_acc.clone()];
    let discovered = vec![
        AccountConfig {
            id: "kettu-antigravity-2077-new".into(),
            name: "Antigravity".into(),
            provider: ProviderKind::Antigravity,
            instance_key: Some("antigravity~2077".into()),
            ..AccountConfig::new_blank(2)
        },
        AccountConfig {
            id: "kettu-codex".into(),
            name: "Codex".into(),
            provider: ProviderKind::Codex,
            instance_key: Some("codex".into()),
            ..AccountConfig::new_blank(3)
        },
    ];
    let added = merge_discovered_kettu_accounts(&mut accounts, discovered);
    assert_eq!(added, 1);
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].alias.as_deref(), Some("主力"));
    assert_eq!(accounts[0].custom_title.as_deref(), Some("AG 个人主力"));
    assert_eq!(accounts[0].tier_override.as_deref(), Some("Ultra 20x"));
    assert_eq!(
        accounts[0].subtitle_override.as_deref(),
        Some("日常编码主力")
    );
}

#[test]
fn four_edge_dock_and_retracted_geometry_clamps_within_work_area() {
    let work = PhysicalRect {
        x: 0,
        y: 0,
        width: 2560,
        height: 1380,
    };
    let scale = 1.5_f32;
    let gap = (4.0 * scale).round() as i32;

    let box_at = |x: i32, y: i32, w: i32, h: i32| PhysicalRect {
        x,
        y,
        width: w,
        height: h,
    };
    assert_eq!(
        detect_dock_side_with_hysteresis(
            work,
            12,
            700,
            box_at(0, 500, 102, 420),
            DockSide::Right,
            scale
        ),
        DockSide::Left
    );
    assert_eq!(
        detect_dock_side_with_hysteresis(
            work,
            2550,
            700,
            box_at(2458, 500, 102, 420),
            DockSide::Left,
            scale
        ),
        DockSide::Right
    );
    assert_eq!(
        detect_dock_side_with_hysteresis(
            work,
            1280,
            10,
            box_at(1230, 0, 102, 420),
            DockSide::Right,
            scale
        ),
        DockSide::Top
    );
    assert_eq!(
        detect_dock_side_with_hysteresis(
            work,
            1280,
            1370,
            box_at(1230, 960, 102, 420),
            DockSide::Right,
            scale
        ),
        DockSide::Bottom
    );

    for side in [
        DockSide::Left,
        DockSide::Right,
        DockSide::Top,
        DockSide::Bottom,
    ] {
        let (w_px, h_px) = if side.is_horizontal() {
            (460.0, 56.0)
        } else {
            (68.0, 380.0)
        };
        let dock = compute_edge_dock_rect_in_work(work, scale, side, w_px, h_px, None, None);
        assert!(dock.x >= work.x + gap);
        assert!(dock.y >= work.y + gap);
        assert!(dock.right() <= work.right() - gap);
        assert!(dock.bottom() <= work.bottom() - gap);

        let retracted =
            compute_edge_retracted_rect_in_work(work, scale, side, Some(dock), None, None);
        assert!(retracted.x >= work.x && retracted.right() <= work.right());
        assert!(retracted.y >= work.y && retracted.bottom() <= work.bottom());
        let expected_compact_len =
            (crate::platform::EDGE_RETRACTED_LENGTH_PX * scale).round() as i32;
        let expected_thickness = (crate::platform::EDGE_RETRACTED_THICKNESS_PX * scale)
            .round()
            .max(4.0) as i32;
        match side {
            DockSide::Left => {
                assert_eq!(retracted.x, work.x);
                assert_eq!(retracted.width, expected_thickness);
                assert_eq!(retracted.height, expected_compact_len);
                assert!(
                    (retracted.y + retracted.height / 2 - (dock.y + dock.height / 2)).abs() <= 1
                );
            }
            DockSide::Right => {
                assert_eq!(retracted.right(), work.right());
                assert_eq!(retracted.width, expected_thickness);
                assert_eq!(retracted.height, expected_compact_len);
                assert!(
                    (retracted.y + retracted.height / 2 - (dock.y + dock.height / 2)).abs() <= 1
                );
            }
            DockSide::Top => {
                assert_eq!(retracted.y, work.y);
                assert_eq!(retracted.height, expected_thickness);
                assert_eq!(retracted.width, expected_compact_len);
                assert!((retracted.x + retracted.width / 2 - (dock.x + dock.width / 2)).abs() <= 1);
            }
            DockSide::Bottom => {
                assert_eq!(retracted.bottom(), work.bottom());
                assert_eq!(retracted.height, expected_thickness);
                assert_eq!(retracted.width, expected_compact_len);
                assert!((retracted.x + retracted.width / 2 - (dock.x + dock.width / 2)).abs() <= 1);
            }
        }

        let pop = compute_edge_tooltip_rect_in_work(
            work,
            dock,
            scale,
            side,
            dock.x + dock.width / 2,
            dock.y + dock.height / 2,
            theme::EDGE_TOOLTIP_WIDTH_PX,
            118.0,
        );
        assert!(pop.x >= work.x && pop.right() <= work.right());
        assert!(pop.y >= work.y && pop.bottom() <= work.bottom());
    }
}

#[test]
fn config_v3_migrates_cleanly_to_v4_defaults() {
    let v3_toml = r#"
[appearance]
config_version = 3
material = "mica"
animations = true
motion_mode = "light"
always_on_top = true
view_mode = "remaining"
window_mode = "edge_dock"
dock_side = "right"
dock_size = "standard"
edge_countdown_mode = "dual_inline"
dock_y = 420

[[accounts]]
id = "codex-default"
name = "Codex"
provider = "codex"
enabled = true
instance_key = "codex"
"#;
    let mut config: AppConfig = toml::from_str(v3_toml).expect("parse v3 config");
    assert_eq!(config.appearance.config_version, 3);
    assert_eq!(
        config.appearance.backdrop_opacity_pct,
        DEFAULT_BACKDROP_OPACITY_PCT
    );
    assert_eq!(config.appearance.dock_x, None);
    assert_eq!(config.accounts[0].custom_title, None);
    assert_eq!(config.accounts[0].tier_override, None);
    assert_eq!(config.accounts[0].subtitle_override, None);

    let changed = migrate_legacy_config(&mut config, false);
    assert!(changed);
    assert_eq!(config.appearance.config_version, CURRENT_CONFIG_VERSION);
    assert_eq!(
        config.appearance.backdrop_opacity_pct,
        DEFAULT_BACKDROP_OPACITY_PCT
    );
    assert_eq!(
        config.appearance.edge_countdown_mode,
        EdgeCountdownMode::DualStacked
    );
    assert_eq!(config.appearance.motion_mode, MotionMode::Fluent);
    assert_eq!(config.appearance.agy_pool_view, AgyPoolView::Claude);
}

#[test]
fn agy_pool_view_switches_between_claude_and_gemini_cleanly() {
    let quota = sample_quota(vec![
        QuotaPool {
            pool_name: Some("Gemini".into()),
            short_window: None,
            long_window: Some(make_window("周期配额", 15.0, Some(9_000))),
        },
        QuotaPool {
            pool_name: Some("Claude & GPT".into()),
            short_window: None,
            long_window: Some(make_window("周期配额", 80.0, Some(5_000))),
        },
    ]);

    // 切到 Claude：微签仅展示 Claude & GPT 单环（不把 Gemini 混成内环）
    let (c_outer, c_inner) = quota.resolve_concentric_windows_for_edge(AgyPoolView::Claude);
    assert_eq!(c_outer.expect("claude outer").used_pct, 80.0);
    assert!(c_inner.is_none());
    let (c_pool, c_focus) = quota
        .resolve_display_focus_window_for_edge(
            CenterPctMode::Bottleneck,
            AgyPoolView::Claude,
            1_000,
        )
        .expect("claude focus");
    assert_eq!(c_pool, Some("Claude & GPT"));
    assert_eq!(c_focus.used_pct, 80.0);

    // 切到 Gemini：微签仅展示 Gemini 单环
    let (g_outer, g_inner) = quota.resolve_concentric_windows_for_edge(AgyPoolView::Gemini);
    assert_eq!(g_outer.expect("gemini outer").used_pct, 15.0);
    assert!(g_inner.is_none());
    let (g_pool, g_focus) = quota
        .resolve_display_focus_window_for_edge(
            CenterPctMode::Bottleneck,
            AgyPoolView::Gemini,
            1_000,
        )
        .expect("gemini focus");
    assert_eq!(g_pool, Some("Gemini"));
    assert_eq!(g_focus.used_pct, 15.0);

    // 主面板、托盘浮层与悬停单卡均完整保留全部双池，传入 None 时均等主权重无偏置；传入单池时仅高亮对应池
    let specs_all_equal = collect_quota_bar_specs(&quota, ViewMode::Remaining, None);
    assert_eq!(specs_all_equal.len(), 2);
    assert_eq!(specs_all_equal[0].title, "Gemini");
    assert_eq!(specs_all_equal[1].title, "Claude / GPT");
    assert!(!specs_all_equal[0].highlighted_pool && !specs_all_equal[1].highlighted_pool);

    let specs_claude =
        collect_quota_bar_specs(&quota, ViewMode::Remaining, Some(AgyPoolView::Claude));
    assert!(!specs_claude[0].highlighted_pool);
    assert!(specs_claude[1].highlighted_pool);

    let specs_gemini =
        collect_quota_bar_specs(&quota, ViewMode::Remaining, Some(AgyPoolView::Gemini));
    assert!(specs_gemini[0].highlighted_pool);
    assert!(!specs_gemini[1].highlighted_pool);
}

#[test]
fn damped_spring_invariants_hold() {
    assert_eq!(eval_damped_spring(0.0, 0.72), 0.0);
    assert_eq!(eval_damped_spring(1.0, 0.72), 1.0);
    let max_sample = (1..100)
        .map(|step| eval_damped_spring(step as f32 / 100.0, 0.72))
        .fold(0.0_f32, f32::max);
    // 欠阻尼二阶弹簧具备真实微弹性过冲 (> 1.0) 并最终精确收敛至 1.0
    assert!(max_sample > 1.01 && max_sample < 1.15);
}

#[test]
fn config_v4_migrates_cleanly_to_v5_defaults_and_preserves_custom_settings() {
    let v4_default_toml = r#"
[appearance]
config_version = 4
material = "mica"
backdrop_opacity_pct = 38
motion_mode = "light"
window_mode = "edge_dock"
edge_autohide_delay_ms = 400
"#;
    let mut cfg_default: AppConfig = toml::from_str(v4_default_toml).expect("parse v4 default");
    assert_eq!(cfg_default.appearance.motion_mode, MotionMode::Fluent);
    assert!(migrate_legacy_config(&mut cfg_default, false));
    assert_eq!(cfg_default.appearance.config_version, 5);
    assert_eq!(cfg_default.appearance.backdrop_opacity_pct, 72);
    assert_eq!(cfg_default.appearance.material, PanelMaterial::Acrylic);
    assert_eq!(cfg_default.appearance.edge_autohide_delay_ms, 320);

    // 用户手动调高至 65% 且选择 MicaAlt、full(Spring) 与 600ms 延迟时，V4 -> V5 应完整保留用户偏好
    let v4_custom_toml = r#"
[appearance]
config_version = 4
material = "mica_alt"
backdrop_opacity_pct = 65
motion_mode = "full"
edge_autohide_delay_ms = 600
"#;
    let mut cfg_custom: AppConfig = toml::from_str(v4_custom_toml).expect("parse v4 custom");
    assert_eq!(cfg_custom.appearance.motion_mode, MotionMode::Spring);
    assert!(migrate_legacy_config(&mut cfg_custom, false));
    assert_eq!(cfg_custom.appearance.config_version, 5);
    assert_eq!(cfg_custom.appearance.backdrop_opacity_pct, 65);
    assert_eq!(cfg_custom.appearance.material, PanelMaterial::MicaAlt);
    assert_eq!(cfg_custom.appearance.edge_autohide_delay_ms, 600);

    // V4 下 Solid 保持 Solid，同时 clear_acrylic 别名应兼容反序列化为 Mica
    let v4_solid_toml = r#"
[appearance]
config_version = 4
material = "solid"
backdrop_opacity_pct = 38
"#;
    let mut cfg_solid: AppConfig = toml::from_str(v4_solid_toml).expect("parse v4 solid");
    assert!(migrate_legacy_config(&mut cfg_solid, false));
    assert_eq!(cfg_solid.appearance.material, PanelMaterial::Solid);
    assert_eq!(cfg_solid.appearance.backdrop_opacity_pct, 72);

    let alias_toml = r#"
[appearance]
config_version = 5
material = "clear_acrylic"
"#;
    let cfg_alias: AppConfig = toml::from_str(alias_toml).expect("parse clear_acrylic alias");
    assert_eq!(cfg_alias.appearance.material, PanelMaterial::Mica);
}

#[test]
fn four_materials_optical_contrast_lock_invariants() {
    let dark_track = gpui_kit::Hsla::from(rgba(0x00000076));
    let solid_track = gpui_kit::Hsla::from(rgba(0x00000066));
    assert_eq!(theme::track_surface(), dark_track);
    assert_eq!(
        theme::ring_track_surface(PanelMaterial::Acrylic),
        dark_track
    );
    assert_eq!(theme::ring_track_surface(PanelMaterial::Mica), dark_track);
    assert_eq!(
        theme::ring_track_surface(PanelMaterial::MicaAlt),
        dark_track
    );
    assert_eq!(theme::ring_track_surface(PanelMaterial::Solid), solid_track);

    // 1. 0% 全透明悬浮模式：所有磨砂窗口根表面、卡片底色、悬浮弹窗与外框 Alpha 必须为 0（100% 直透桌面背景）
    for mat in [
        PanelMaterial::Acrylic,
        PanelMaterial::MicaAlt,
        PanelMaterial::Mica,
    ] {
        assert_eq!(theme::window_root_surface(mat, 0).a, 0.0);
        assert_eq!(theme::card_surface(mat, 0).a, 0.0);
        assert_eq!(theme::popover_card_surface(mat, 0).a, 0.0);
        assert_eq!(theme::edge_dock_border(mat, 0).a, 0.0);
        // 右键菜单即使在 0% 全透明悬浮模式下仍保持清晰可读衬底
        assert!(theme::context_menu_surface(mat, 0).a > 0.05);
    }

    // 2. 0% -> 25% -> 55% -> 88% 全程单调递增，彻底消除低于 55% 突变变黑的反常跳变
    for mat in [
        PanelMaterial::Acrylic,
        PanelMaterial::MicaAlt,
        PanelMaterial::Mica,
    ] {
        let a0 = theme::card_surface(mat, 0).a;
        let a25 = theme::card_surface(mat, 25).a;
        let a55 = theme::card_surface(mat, 55).a;
        let a88 = theme::card_surface(mat, 88).a;
        assert!(a0 < a25 && a25 < a55 && a55 < a88);

        let w0 = theme::window_root_surface(mat, 0).a;
        let w30 = theme::window_root_surface(mat, 30).a;
        let w80 = theme::window_root_surface(mat, 80).a;
        assert!(w0 < w30 && w30 < w80);
    }

    // 3. 纯色极夜（Solid）保持 100% 实色暗底
    assert_eq!(
        theme::card_surface(PanelMaterial::Solid, 0),
        gpui_kit::Hsla::from(rgba(0x272a31ff))
    );
}

#[test]
fn fluent_curve_and_asymmetric_motion_boundaries() {
    assert_eq!(eval_fluent_curve(0.0), 0.0);
    assert_eq!(eval_fluent_curve(1.0), 1.0);
    assert!(eval_fluent_curve(0.25) > 0.55);

    let mut prev = 0.0_f32;
    for step in 1..=100 {
        let t = step as f32 / 100.0;
        let val = eval_fluent_curve(t);
        assert!(val >= prev - 1e-5, "fluent curve must be monotonic");
        assert!(val <= 1.0, "fluent curve must not overshoot 1.0");
        prev = val;
    }

    // 非对称收回保护：即使 Spring 展开过冲，收回态统一无过冲 (<= 1.0)
    let spring_expand_max = (1..100)
        .map(|step| eval_motion_curve(step as f32 / 100.0, MotionMode::Spring, false))
        .fold(0.0_f32, f32::max);
    assert!(spring_expand_max > 1.01);

    for mode in [MotionMode::Fluent, MotionMode::Spring, MotionMode::Crisp] {
        let retract_max = (1..100)
            .map(|step| eval_motion_curve(step as f32 / 100.0, mode, true))
            .fold(0.0_f32, f32::max);
        assert!(
            retract_max <= 1.0,
            "retract curve must never overshoot for {mode:?}"
        );
    }

    assert_eq!(motion_window_duration_ms(MotionMode::Fluent, false), 200);
    assert_eq!(motion_window_duration_ms(MotionMode::Fluent, true), 150);
    assert_eq!(motion_window_duration_ms(MotionMode::Spring, false), 250);
    assert_eq!(motion_window_duration_ms(MotionMode::Spring, true), 165);
    assert_eq!(motion_window_duration_ms(MotionMode::Crisp, false), 110);
    assert_eq!(motion_window_duration_ms(MotionMode::Crisp, true), 95);
    assert_eq!(motion_window_duration_ms(MotionMode::Off, false), 0);

    // 紧凑胶囊短条精准唤醒带（±4px 轴向容差 + 0~5px 法向窄带 + 2px 外侧防任务栏误触）
    let work = PhysicalRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    };
    let compact_strip = PhysicalRect {
        x: 1915,
        y: 440,
        width: 5,
        height: 76,
    };
    assert!(is_point_in_dock_wake_band(
        1918,
        437,
        work,
        compact_strip,
        DockSide::Right,
        5.0,
        1.0
    ));
    assert!(!is_point_in_dock_wake_band(
        1918,
        430,
        work,
        compact_strip,
        DockSide::Right,
        5.0,
        1.0
    ));
    assert!(!is_point_in_dock_wake_band(
        1910,
        480,
        work,
        compact_strip,
        DockSide::Right,
        5.0,
        1.0
    ));
    // 严格超集不变量：停靠在顶部/底部边缘的光标既唤醒也必在展开保活区内，彻底杜绝反复弹出/收回
    let top_expanded = PhysicalRect {
        x: 720,
        y: 6,
        width: 480,
        height: 54,
    };
    let top_strip = PhysicalRect {
        x: 922,
        y: 0,
        width: 76,
        height: 5,
    };
    assert!(is_point_in_dock_wake_band(
        960,
        0,
        work,
        top_strip,
        DockSide::Top,
        5.0,
        1.0
    ));
    assert!(
        crate::platform::edge_autohide::is_point_in_expanded_dock_zone(
            960,
            0,
            work,
            top_expanded,
            DockSide::Top,
            1.0
        )
    );
    // 底边贴靠时深入任务栏 (y = 1044 / 1060) 绝不误唤醒
    let bottom_strip = PhysicalRect {
        x: 922,
        y: 1035,
        width: 76,
        height: 5,
    };
    assert!(!is_point_in_dock_wake_band(
        960,
        1044,
        work,
        bottom_strip,
        DockSide::Bottom,
        5.0,
        1.0
    ));
    assert!(!is_point_in_dock_wake_band(
        960,
        1060,
        work,
        bottom_strip,
        DockSide::Bottom,
        4.0,
        1.0
    ));

    // 物理外框 + 光标边缘吸附带切边验证：
    let v_box = |x: i32, y: i32| PhysicalRect {
        x,
        y,
        width: 68,
        height: 420,
    };
    let h_box = |x: i32, y: i32| PhysicalRect {
        x,
        y,
        width: 560,
        height: 60,
    };
    // 1. 沿右边垂直调整（含右上角微调）保持 Right 不误切
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            1880,
            200,
            v_box(1848, 4),
            DockSide::Right,
            1.0
        ),
        DockSide::Right
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            1890,
            35,
            v_box(1848, 4),
            DockSide::Right,
            1.0
        ),
        DockSide::Right
    );
    // 2. 拖到屏幕中央任意位置始终保持原方向不乱变
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            960,
            450,
            v_box(926, 240),
            DockSide::Right,
            1.0
        ),
        DockSide::Right
    );
    // 3. 长竖条抓中段上拖，即使鼠标仍在 y=230，只要胶囊顶部进入顶边 36px 内即刻切为 Top
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            960,
            230,
            v_box(926, 15),
            DockSide::Right,
            1.0
        ),
        DockSide::Top
    );
    // 4. 长横条抓中段右拖，即使鼠标仍在 x=1640，只要胶囊右边进入右边 36px 内即刻切为 Right
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            1640,
            420,
            h_box(1345, 390),
            DockSide::Top,
            1.0
        ),
        DockSide::Right
    );
    // 5. 贴右边时主动将竖条顶入顶边 >=28px，明确识别为切向 Top
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            1880,
            180,
            v_box(1848, -32),
            DockSide::Right,
            1.0
        ),
        DockSide::Top
    );
    // 6. 明确拖入左/底边吸附带即流畅切换
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            40,
            520,
            v_box(4, 310),
            DockSide::Right,
            1.0
        ),
        DockSide::Left
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(
            work,
            960,
            1000,
            v_box(926, 610),
            DockSide::Right,
            1.0
        ),
        DockSide::Bottom
    );
}

#[test]
fn single_account_refresh_merges_in_place_and_preserves_snapshot_on_error() {
    let mut q1 = sample_quota(vec![QuotaPool {
        pool_name: Some("Claude & GPT".into()),
        short_window: Some(make_window("5h", 40.0, Some(5_000))),
        long_window: None,
    }]);
    q1.account_id = "acc-1".into();

    let mut q2 = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 80.0, Some(6_000))),
        long_window: None,
    }]);
    q2.account_id = "acc-2".into();

    let mut quotas = vec![q1, q2];
    let mut retry_ids = HashSet::new();

    // 1. 网络失败/超时：严禁清空已有有效配额快照，仅标记 transient_retry
    let updated_on_err = merge_single_account_quota_update(
        &mut quotas,
        &mut retry_ids,
        "acc-1",
        None,
        Some("timeout".into()),
    );
    assert!(!updated_on_err);
    assert!(retry_ids.contains("acc-1"));
    assert_eq!(quotas.len(), 2);
    assert_eq!(quotas[0].account_id, "acc-1");
    assert_eq!(
        quotas[0].pools[0]
            .short_window
            .as_ref()
            .expect("w")
            .used_pct,
        40.0
    );
    assert!(
        format_account_meta_line_with_state(&quotas[0], 1_010, false, true).ends_with("· 重试")
    );
    assert!(
        format_account_meta_line_with_state(&quotas[0], 1_010, true, false)
            .ends_with("· 刷新中...")
    );

    // 2. 单账号刷新成功：原地替换 index 0，保持原序零闪烁并清除重试标记
    let mut fresh_q1 = sample_quota(vec![QuotaPool {
        pool_name: Some("Claude & GPT".into()),
        short_window: Some(make_window("5h", 12.0, Some(7_000))),
        long_window: None,
    }]);
    fresh_q1.account_id = "acc-1".into();
    let updated_ok = merge_single_account_quota_update(
        &mut quotas,
        &mut retry_ids,
        "acc-1",
        Some(fresh_q1),
        None,
    );
    assert!(updated_ok);
    assert!(!retry_ids.contains("acc-1"));
    assert_eq!(quotas.len(), 2);
    assert_eq!(quotas[0].account_id, "acc-1");
    assert_eq!(quotas[1].account_id, "acc-2");
    assert_eq!(
        quotas[0].pools[0]
            .short_window
            .as_ref()
            .expect("w")
            .used_pct,
        12.0
    );
    assert_eq!(
        quotas[1].pools[0]
            .short_window
            .as_ref()
            .expect("w")
            .used_pct,
        80.0
    );

    // 紧凑分段小长条：柔和微光映射对应圆环 5 级健康色阶（88% 翡翠绿 / 20% 预警橙 / 空数据中性银灰）
    assert_eq!(
        resolve_slot_ambient_strip_color(&quotas[0], AgyPoolView::Claude, 1_000),
        theme::ambient_strip_abundant()
    );
    assert_eq!(
        resolve_slot_ambient_strip_color(&quotas[1], AgyPoolView::Gemini, 1_000),
        theme::ambient_strip_warning()
    );
    let empty_quota = sample_quota(Vec::new());
    assert_eq!(
        resolve_slot_ambient_strip_color(&empty_quota, AgyPoolView::Claude, 1_000),
        theme::ambient_strip_idle()
    );

    // 右键菜单动态高度：带目标账号 + 贴边模式应严格高于基础托盘右键菜单
    let base_snap = ContextMenuSnapshot {
        material: PanelMaterial::Acrylic,
        backdrop_opacity_pct: 72,
        agy_pool_view: AgyPoolView::Claude,
        is_main_panel_visible: false,
        is_edge_dock_mode: false,
        edge_auto_hide: false,
        view_mode: ViewMode::Remaining,
        target_account: None,
    };
    let edge_slot_snap = ContextMenuSnapshot {
        is_edge_dock_mode: true,
        target_account: Some(("acc-1".into(), "主力".into())),
        ..base_snap.clone()
    };
    assert!(
        compute_context_menu_height_px(&edge_slot_snap)
            > compute_context_menu_height_px(&base_snap)
    );
}

#[test]
fn edge_dock_slot_centers_and_hit_testing_align_across_four_sides_and_sizes() {
    let q_dual = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 30.0, Some(5_000))),
        long_window: Some(make_window("7d", 40.0, Some(90_000))),
    }]);
    let mut q_single = sample_quota(vec![QuotaPool {
        pool_name: Some("Claude & GPT".into()),
        short_window: None,
        long_window: Some(make_window("周期配额", 20.0, Some(8_000))),
    }]);
    q_single.account_id = "agy-2".into();
    let visible = vec![&q_dual, &q_single];

    for side in [
        DockSide::Left,
        DockSide::Right,
        DockSide::Top,
        DockSide::Bottom,
    ] {
        for dock_size in [
            EdgeDockSize::Compact,
            EdgeDockSize::Standard,
            EdgeDockSize::Large,
        ] {
            let (w, h) = compute_edge_dock_logical_size_px(
                visible.len(),
                1,
                false,
                side,
                dock_size,
                EdgeCountdownMode::DualStacked,
            );
            for idx in 0..visible.len() {
                let (cx, cy) = compute_slot_center_point_logical_px(
                    &visible,
                    idx,
                    side,
                    dock_size,
                    EdgeCountdownMode::DualStacked,
                    AgyPoolView::Claude,
                );
                assert!(cx > 0.0 && cx < w, "slot center x out of bounds: {cx}/{w}");
                assert!(cy > 0.0 && cy < h, "slot center y out of bounds: {cy}/{h}");
                assert_eq!(
                    hit_test_slot_at_logical_point(
                        &visible,
                        cx,
                        cy,
                        side,
                        dock_size,
                        EdgeCountdownMode::DualStacked,
                        AgyPoolView::Claude,
                    ),
                    Some(idx)
                );
            }
        }
    }
}

#[test]
fn popover_error_height_expands_and_toast_keys_prune_when_oversized() {
    let mut empty_short_err = sample_quota(Vec::new());
    empty_short_err.error = Some("短报错".into());
    let mut empty_long_err = sample_quota(Vec::new());
    empty_long_err.error = Some(
        "接口刷新失败：上游返回 HTTP 503 服务暂时不可用，请检查代理配置与本地网络连接后重试".into(),
    );
    assert!(
        estimate_popover_card_height_px(&empty_long_err)
            > estimate_popover_card_height_px(&empty_short_err)
    );

    let q_active = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 50.0, Some(9_999))),
        long_window: None,
    }]);
    let mut keys: HashSet<String> = (0..300)
        .map(|i| format!("warn25:old-acc:5h:Some({i})"))
        .collect();
    keys.insert("warn25:agy-1:5h:Some(9999)".into());
    crate::platform::system_integration::dispatch_quota_toasts(
        std::slice::from_ref(&q_active),
        std::slice::from_ref(&q_active),
        &mut keys,
    );
    assert_eq!(keys.len(), 1);
    assert!(keys.contains("warn25:agy-1:5h:Some(9999)"));

    // 开机自启命令行格式化：剥离 Windows \\?\ 前缀并正确包裹带空格路径
    assert_eq!(
        crate::platform::system_integration::format_launch_at_login_command(std::path::Path::new(
            r"\\?\C:\Program Files\RingPulse\ringpulse.exe"
        )),
        "\"C:\\Program Files\\RingPulse\\ringpulse.exe\" --minimized"
    );
    assert_eq!(
        crate::platform::system_integration::format_launch_at_login_command(std::path::Path::new(
            r"C:\Users\User\AppData\Local\Programs\ringpulse\ringpulse.exe"
        )),
        "\"C:\\Users\\User\\AppData\\Local\\Programs\\ringpulse\\ringpulse.exe\" --minimized"
    );
}

#[test]
fn zai_tier_badge_maps_dynamic_level_and_masks_api_key() {
    for (raw_level, expected_badge) in [("max", "MAX"), ("pro", "Pro"), ("lite", "Lite")] {
        let payload = serde_json::json!({
            "data": {
                "level": raw_level,
                "limits": [
                    { "unit": 3, "number": 5, "usage": 28000, "currentValue": 205, "remaining": 27794, "percentage": 1 },
                    { "unit": 6, "number": 1, "usage": 140000, "currentValue": 205, "remaining": 139794, "percentage": 1 }
                ]
            }
        });
        let (_pool, plan_label) =
            crate::data::fetch::parse_zhipu_like(&payload).expect("zhipu/zai payload parses");
        let badge = crate::data::cache::build_tier_badge(plan_label.as_deref(), None);
        assert_eq!(badge.as_deref(), Some(expected_badge));
    }

    let mut acc = AccountConfig::new_blank(1);
    acc.id = "zai-main".into();
    acc.provider = ProviderKind::ZaiGlobal;
    acc.api_key = Some("1234567890abcdef.secret9876".into());
    let mut quota = AccountQuota::empty(&acc, "#22d3ee".into(), None);
    quota.apply_account_metadata(&acc, "#22d3ee".into(), Some("MAX".into()));
    assert_eq!(quota.tier_badge.as_deref(), Some("MAX"));
    assert_eq!(quota.masked_email.as_deref(), Some("1234***9876"));
    assert!(quota.raw_email.is_none());

    let toast_xml = crate::platform::system_integration::format_toast_xml(
        "RingPulse <Test>",
        "Claude & GPT '5h' \"OK\"",
    );
    assert!(toast_xml.contains("RingPulse &lt;Test&gt;"));
    assert!(toast_xml.contains("Claude &amp; GPT &apos;5h&apos; &quot;OK&quot;"));
}

#[test]
fn agy_cli_usage_parser_and_multi_instance_auth_isolation() {
    let agy_payload = serde_json::json!({
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            { "id": "3p-weekly", "window": "weekly", "remaining_fraction": 0.5677, "reset_time": "2026-12-24T06:58:55Z" },
                            { "id": "3p-5h", "window": "5h", "remaining_fraction": 1.0, "reset_time": "" }
                        ]
                    },
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.80, "reset_time": "2026-12-22T02:02:17Z" },
                            { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.975, "reset_time": "2026-12-18T08:50:16Z" }
                        ]
                    }
                ]
            }
        }
    });
    let pools = crate::data::fetch::parse_agy_usage_json(&agy_payload).expect("agy pools parsed");
    assert_eq!(pools.len(), 2);
    assert_eq!(pools[0].pool_name.as_deref(), Some("Gemini"));
    assert_eq!(pools[1].pool_name.as_deref(), Some("Claude & GPT"));
    assert!((pools[0].short_window.as_ref().unwrap().remaining_pct() - 97.5).abs() < 0.2);
    assert!((pools[0].long_window.as_ref().unwrap().remaining_pct() - 80.0).abs() < 0.2);
    assert!(pools[1].short_window.as_ref().unwrap().reset_at.is_none());
    assert!(pools[1].long_window.as_ref().unwrap().reset_at.is_some());

    // 命名多实例严格隔离，绝不回退默认主目录导致串号
    let base = std::path::Path::new(r"C:\Users\User");
    let isolated = crate::data::local_cache::resolve_agent_home_dirs_from(base, Some("codex~pa"));
    assert_eq!(isolated.len(), 1);
    assert!(
        isolated[0].ends_with(
            std::path::Path::new(".kettu")
                .join("agents")
                .join("codex~pa")
        )
    );

    // Codex auth.json 同时提取 access_token 与 account_id (ChatGPT-Account-Id)
    let codex_auth = serde_json::json!({
        "tokens": {
            "access_token": "tok_demo_123",
            "account_id": "acct_ws_456"
        }
    });
    let parsed_auth =
        crate::data::local_cache::parse_local_auth_json(&codex_auth).expect("auth parsed");
    assert_eq!(parsed_auth.token, "tok_demo_123");
    assert_eq!(parsed_auth.account_id.as_deref(), Some("acct_ws_456"));
}

#[test]
fn audit_regressions_parsers_cooldown_clock_rollback_and_reset_toast_unlock() {
    // 1. M4: parse_zhipu_like 遇到缺失 percentage 的无效限额项应跳过而非拖垮整份响应
    let zhipu_with_junk = serde_json::json!({
        "data": {
            "level": "max",
            "limits": [
                { "type": "TOOL_EXTRA", "usage": 0 },
                { "unit": 3, "number": 5, "usage": 28000, "currentValue": 2800, "nextResetTime": 0 },
                { "unit": 6, "number": 1, "usage": 140000, "currentValue": 7000, "nextResetTime": 1_800_000_000_000_i64 }
            ]
        }
    });
    let (z_pool, _) =
        crate::data::fetch::parse_zhipu_like(&zhipu_with_junk).expect("valid limits survive junk");
    assert!(z_pool.short_window.as_ref().unwrap().reset_at.is_none()); // reset_at==0 哨兵过滤
    assert_eq!(
        z_pool.long_window.as_ref().unwrap().reset_at,
        Some(1_800_000_000)
    );

    // 2. M5: parse_generic_quota_json 仅含 secondary/seven_day 时也能成功解析
    let secondary_only = serde_json::json!({
        "plan": "pro",
        "five_hour": null,
        "seven_day": { "used_percent": 32.0, "resets_at": "2026-12-24T00:00:00Z" }
    });
    let (g_pool, plan) =
        crate::data::cache::parse_generic_quota_json(&secondary_only).expect("secondary-only ok");
    assert!(g_pool.short_window.is_none());
    assert!(g_pool.long_window.is_some());
    assert_eq!(plan.as_deref(), Some("pro"));

    // 3. H4 + L3: 无历史缓存失败冷却生效且时钟回拨立即失效/解冷却
    let mut bad_acc = AccountConfig::new_blank(9);
    bad_acc.id = "bad-key-acc".into();
    bad_acc.provider = ProviderKind::ZaiGlobal;
    bad_acc.api_key = Some("bad_key_123456".into());
    let policy = EffectivePolicy {
        refresh_interval_secs: 300,
        cache_ttl_secs: 300,
        proxy_mode: ProxyMode::Direct,
        proxy_url: None,
    };
    crate::data::fetch::record_direct_failure_for_test(&bad_acc, &policy, "HTTP 401", 20_000);
    assert_eq!(
        crate::data::fetch::read_direct_failure_cooldown_for_test(&bad_acc, &policy, 20_060),
        Some(Some("HTTP 401".to_string()))
    );
    // 时钟回拨 (19_900 < 20_000) 立即解除冷却，绝不永久卡死
    assert_eq!(
        crate::data::fetch::read_direct_failure_cooldown_for_test(&bad_acc, &policy, 19_900),
        None
    );

    // 4. agy 同名池归并（两个均命中 Gemini 的分组应合并为一个 Gemini 池）
    let dup_agy = serde_json::json!({
        "status": "SUCCESS",
        "command": {
            "data": {
                "groups": [
                    { "name": "Gemini Pro", "buckets": [{ "window": "5h", "remaining_fraction": 0.9 }] },
                    { "name": "Gemini Flash", "buckets": [{ "window": "weekly", "remaining_fraction": 0.7 }] }
                ]
            }
        }
    });
    let merged = crate::data::fetch::parse_agy_usage_json(&dup_agy).expect("merged gemini");
    assert_eq!(merged.len(), 1);
    assert!(merged[0].short_window.is_some() && merged[0].long_window.is_some());

    // 5. M2: reset_at == None 的满血重置通知在新周期重新消耗(<80%)后自动解锁去重键
    let mut keys = std::collections::HashSet::new();
    keys.insert("reset:agy-1:5h:None".to_string());
    let prev_full = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 0.0, None)),
        long_window: None,
    }]);
    let next_used = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 35.0, Some(30_000))),
        long_window: None,
    }]);
    crate::platform::system_integration::dispatch_quota_toasts(
        std::slice::from_ref(&prev_full),
        std::slice::from_ref(&next_used),
        &mut keys,
    );
    assert!(
        !keys.iter().any(|k| k.starts_with("reset:agy-1:5h:")),
        "stale reset key should clear once window drops below 80% remaining"
    );
}

#[test]
fn ux_motion_invariants_retract_accelerate_gap_continuity_and_stable_keys() {
    use crate::platform::edge_autohide::eval_motion_curve;
    use crate::ui::theme::stable_id_hash;
    use crate::ui::views::edge_dock::{
        compute_slot_center_point_logical_px, hit_test_slot_at_logical_point,
    };

    // 1. 贴边收回曲线遵循 Fluent 2 Accelerate（前半段蓄力 < 0.35，单调递增且零过冲）
    for mode in [MotionMode::Fluent, MotionMode::Spring, MotionMode::Crisp] {
        let mid = eval_motion_curve(0.5, mode, true);
        assert!(
            mid < 0.35,
            "retract midpoint for {mode:?} should accelerate (< 0.35), got {mid}"
        );
        let mut prev = 0.0_f32;
        for step in 1..=10 {
            let v = eval_motion_curve(step as f32 / 10.0, mode, true);
            assert!(
                v >= prev && v <= 1.0,
                "retract curve must be monotonic [0,1]"
            );
            prev = v;
        }
        assert!((prev - 1.0).abs() < 1e-4);
    }
    // 展开入场保持 Decelerate（中点 > 0.70）
    assert!(eval_motion_curve(0.5, MotionMode::Fluent, false) > 0.70);

    // 2. 贴边微签槽间 4px 缝隙连续命中（横竖两向均无 None 闪烁空洞，两端外侧仍返回 None）
    let mut q1 = sample_quota(vec![QuotaPool {
        pool_name: None,
        short_window: Some(make_window("5h", 20.0, Some(9_000))),
        long_window: Some(make_window("7d", 10.0, Some(90_000))),
    }]);
    q1.account_id = "acc-a".into();
    let mut q2 = q1.clone();
    q2.account_id = "acc-b".into();
    let visible = vec![&q1, &q2];

    for side in [DockSide::Right, DockSide::Bottom] {
        let c0 = compute_slot_center_point_logical_px(
            &visible,
            0,
            side,
            EdgeDockSize::Standard,
            EdgeCountdownMode::DualStacked,
            AgyPoolView::Claude,
        );
        let c1 = compute_slot_center_point_logical_px(
            &visible,
            1,
            side,
            EdgeDockSize::Standard,
            EdgeCountdownMode::DualStacked,
            AgyPoolView::Claude,
        );
        // 两槽中点正落于 4px 缝隙中心，必须连续命中 0 或 1 而不是 None
        let mid_x = (c0.0 + c1.0) * 0.5;
        let mid_y = (c0.1 + c1.1) * 0.5;
        let hit_mid = hit_test_slot_at_logical_point(
            &visible,
            mid_x,
            mid_y,
            side,
            EdgeDockSize::Standard,
            EdgeCountdownMode::DualStacked,
            AgyPoolView::Claude,
        );
        assert!(
            matches!(hit_mid, Some(0 | 1)),
            "inter-slot gap on {side:?} must not drop to None, got {hit_mid:?}"
        );
        // 首槽外侧边缘仍应返回 None
        let hit_outside = hit_test_slot_at_logical_point(
            &visible,
            0.5,
            0.5,
            side,
            EdgeDockSize::Standard,
            EdgeCountdownMode::DualStacked,
            AgyPoolView::Claude,
        );
        assert_eq!(hit_outside, None);
    }

    // 3. 账号动画身份哈希稳定且不碰撞
    assert_eq!(
        stable_id_hash("codex-primary"),
        stable_id_hash("codex-primary")
    );
    assert_ne!(stable_id_hash("codex-primary"), stable_id_hash("agy-2077"));

    // 4. 设置页账号稳定置顶（已启用在前、已停用在后）与拖拽重排（含跨组自动启停）
    use crate::ui::views::settings_accounts::{
        reorder_accounts_by_id, sort_accounts_enabled_first,
    };
    let mut a1 = AccountConfig::new_blank(1);
    a1.id = "a1".into();
    a1.enabled = false;
    let mut a2 = AccountConfig::new_blank(2);
    a2.id = "a2".into();
    a2.enabled = true;
    let mut a3 = AccountConfig::new_blank(3);
    a3.id = "a3".into();
    a3.enabled = true;
    let mut list = vec![a1, a2, a3];
    sort_accounts_enabled_first(&mut list);
    let ids: Vec<&str> = list.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, vec!["a2", "a3", "a1"]);

    // 同组内拖动：a2 拖到 a3 位置 -> [a3, a2, a1]
    assert!(reorder_accounts_by_id(&mut list, "a2", "a3"));
    let ids: Vec<&str> = list.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, vec!["a3", "a2", "a1"]);

    // 跨组拖动：停用的 a1 拖到启用的 a3 上 -> 自动启用并置顶
    assert!(reorder_accounts_by_id(&mut list, "a1", "a3"));
    let ids: Vec<&str> = list.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, vec!["a1", "a3", "a2"]);
    assert!(list[0].enabled);

    // 5. Google AI Ultra + tier="5x" 完整保留为 "Ultra 5x"，直连合并与元数据重算不丢倍率
    let badge = crate::data::cache::build_tier_badge(Some("Google AI Ultra"), Some("5x"));
    assert_eq!(badge.as_deref(), Some("Ultra 5x"));
    let mut direct_q = AccountQuota::empty(&list[0], "#4cc2ff".into(), None);
    let mut kettu_q = AccountQuota::empty(&list[0], "#4cc2ff".into(), None);
    kettu_q.plan_label = Some("Google AI Ultra".into());
    kettu_q.plan_tier = Some("5x".into());
    kettu_q.tier_badge = badge;
    crate::data::fetch::merge_kettu_identity_fields(&mut direct_q, &kettu_q);
    assert_eq!(direct_q.plan_label.as_deref(), Some("Google AI Ultra"));
    assert_eq!(direct_q.plan_tier.as_deref(), Some("5x"));
    let recomputed = crate::data::cache::build_tier_badge(
        direct_q.plan_label.as_deref(),
        direct_q.plan_tier.as_deref(),
    );
    assert_eq!(recomputed.as_deref(), Some("Ultra 5x"));
}
