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
use crate::ui::format::format_account_meta_line_with_state;
use crate::ui::store::merge_single_account_quota_update;
use crate::ui::theme;
use crate::ui::views::context_menu::{ContextMenuSnapshot, compute_context_menu_height_px};
use crate::ui::views::edge_dock::{
    compute_edge_dock_logical_size_px, compute_slot_center_point_logical_px,
    hit_test_slot_at_logical_point,
};
use crate::ui::views::edge_tooltip::estimate_popover_card_height_px;
use crate::ui::views::settings_accounts::merge_discovered_kettu_accounts;
use crate::ui::widgets::quota_bar::collect_single_pool_bar_specs;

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
    assert!(
        format_account_meta_line_with_state(&quota, 1_010, false, false)
            .starts_with("日常编码主力 ·")
    );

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

    assert_eq!(
        detect_dock_side_with_hysteresis(work, 12, 700, DockSide::Right),
        DockSide::Left
    );
    assert_eq!(
        detect_dock_side_with_hysteresis(work, 2550, 700, DockSide::Left),
        DockSide::Right
    );
    assert_eq!(
        detect_dock_side_with_hysteresis(work, 1280, 10, DockSide::Right),
        DockSide::Top
    );
    assert_eq!(
        detect_dock_side_with_hysteresis(work, 1280, 1370, DockSide::Right),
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

    // 主面板、托盘浮层与悬停单卡按池收集进度条，双池标题规范且互不干扰
    let gemini_specs = collect_single_pool_bar_specs(&quota.pools[0], ViewMode::Remaining);
    let claude_specs = collect_single_pool_bar_specs(&quota.pools[1], ViewMode::Remaining);
    assert_eq!(gemini_specs.len(), 1);
    assert_eq!(gemini_specs[0].title, "Gemini");
    assert_eq!(claude_specs.len(), 1);
    assert_eq!(claude_specs[0].title, "Claude / GPT");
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
    assert_eq!(
        cfg_default.appearance.edge_autohide_delay_ms,
        crate::data::model::DEFAULT_AUTOHIDE_DELAY_MS
    );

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

    // 纯光标归一化 5 区贴边判定验证（中央 60%×60% 绝对稳态、四边 20% 吸附带、角落 3% 防抖）：
    // 1. 沿右边微调（含右上角）保持 Right 不误切
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 1880, 200, DockSide::Right),
        DockSide::Right
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 1890, 35, DockSide::Right),
        DockSide::Right
    );
    // 2. 拖经正中央稳态区，绝不横竖乱翻
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 960, 520, DockSide::Right),
        DockSide::Right
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 500, 460, DockSide::Right),
        DockSide::Right
    );
    // 3. 左右两边拖到「中上 / 偏右上 / 中下」即刻识别为 Top / Bottom，进入左/右 18% 带即切 Left / Right
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 960, 260, DockSide::Right),
        DockSide::Top
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 960, 280, DockSide::Left),
        DockSide::Top
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 1450, 220, DockSide::Right),
        DockSide::Top
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 960, 780, DockSide::Right),
        DockSide::Bottom
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 260, 520, DockSide::Right),
        DockSide::Left
    );
    assert_eq!(
        crate::platform::detect_dock_side_with_hysteresis(work, 1700, 520, DockSide::Top),
        DockSide::Right
    );
    // 4. 松手跨中线时允许同方向对边就近吸附（不意外翻转横竖）
    assert_eq!(
        crate::platform::resolve_release_dock_side(work, 500, 520, DockSide::Right),
        DockSide::Left
    );
    assert_eq!(
        crate::platform::resolve_release_dock_side(work, 960, 800, DockSide::Top),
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
        available_update_version: None,
        target_account: None,
        target_provider: None,
        notifications_enabled: true,
    };
    let edge_slot_snap = ContextMenuSnapshot {
        is_edge_dock_mode: true,
        target_account: Some(("acc-1".into(), "主力".into())),
        target_provider: Some(ProviderKind::ClaudeCode),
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

#[test]
fn quota_reset_toast_guards_against_unexpired_cycle_missing_percent_and_stale_regression() {
    use crate::data::cache::parse_kettu_limits_json_for_test;
    use crate::platform::system_integration::{collect_quota_toasts_at, is_confirmed_quota_reset};

    // 1. Kettu agents.json 缺失 usedPercent 时：state="reached" 按 100% 耗尽处理，非 reached 跳过，绝不伪造 100% 满血
    let kettu_limits = r#"[
        {
            "window": "seven_day_gemini_models",
            "label": "Weekly · Gemini Models",
            "usedPercent": null,
            "resetsAt": 1798117971000,
            "state": "reached",
            "observedAt": 1797774317519
        },
        {
            "window": "five_hour_gemini_models",
            "label": "5-hour · Gemini Models",
            "resetsAt": 1797791869000,
            "state": "ok",
            "observedAt": 1797774317519
        }
    ]"#;
    let pools = parse_kettu_limits_json_for_test(kettu_limits);
    assert_eq!(pools.len(), 1);
    let long_win = pools[0].long_window.as_ref().expect("reached 7d kept");
    assert_eq!(long_win.used_pct, 100.0);
    assert_eq!(long_win.remaining_pct(), 0.0);
    assert!(
        pools[0].short_window.is_none(),
        "missing usedPercent on non-reached window must be skipped instead of faking 100% remaining"
    );

    // 2. 复现 eloy-pinette 误报场景：Gemini 7d 实际 <1% 且 reset_at 仍在 4 天后
    let now_secs = 1_797_774_472;
    let future_reset = 1_798_117_971; // +3d 23h
    let mut prev = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 5.94, Some(now_secs + 17_400))),
        long_window: Some(make_window("7d", 99.55, Some(future_reset))),
    }]);
    prev.account_id = "kettu-antigravity-eloy-pinette".into();
    prev.badge_tag = Some("eloy-pinette".into());
    prev.synced_at = now_secs;

    // 2a. 同未到期周期突变为 100%（例如上游抖动或旧快照），严禁误发“额度已满血重置”
    let mut glitch_same_reset = prev.clone();
    glitch_same_reset.pools[0].long_window = Some(make_window("7d", 0.0, Some(future_reset)));
    glitch_same_reset.synced_at = now_secs + 30;
    assert!(!is_confirmed_quota_reset(
        prev.pools[0].long_window.as_ref().unwrap(),
        glitch_same_reset.pools[0].long_window.as_ref().unwrap(),
        now_secs + 30,
    ));
    let mut keys = HashSet::new();
    let toasts = collect_quota_toasts_at(
        std::slice::from_ref(&prev),
        std::slice::from_ref(&glitch_same_reset),
        &mut keys,
        now_secs + 30,
    );
    assert!(
        toasts.is_empty(),
        "same unexpired cycle must not fire reset toast"
    );
    assert!(
        keys.is_empty(),
        "false reset must not pollute notified_keys"
    );

    // 2b. reset_at 丢失变为 None 但旧 reset_at 仍在 4 天后（例如 disabled 桶或空响应），严禁误报
    let mut glitch_none_reset = prev.clone();
    glitch_none_reset.pools[0].long_window = Some(make_window("7d", 0.0, None));
    glitch_none_reset.synced_at = now_secs + 30;
    let toasts = collect_quota_toasts_at(
        std::slice::from_ref(&prev),
        std::slice::from_ref(&glitch_none_reset),
        &mut keys,
        now_secs + 30,
    );
    assert!(
        toasts.is_empty(),
        "missing reset_at before scheduled reset must not fire reset toast"
    );

    // 2c. 倒退时间戳快照（next.synced_at < prev.synced_at，如旧 L1 覆盖较新 L3）严禁触发任何通知
    let mut stale_older = prev.clone();
    stale_older.pools[0].long_window = Some(make_window("7d", 0.0, Some(future_reset + 86_400)));
    stale_older.synced_at = now_secs - 600;
    let toasts = collect_quota_toasts_at(
        std::slice::from_ref(&prev),
        std::slice::from_ref(&stale_older),
        &mut keys,
        now_secs + 30,
    );
    assert!(
        toasts.is_empty(),
        "backwards synced_at snapshot must not fire toast"
    );

    // 3. 真正到达 reset_at 后恢复至 100%：正常推送“额度已满血重置”
    let mut genuine_reset = prev.clone();
    genuine_reset.pools[0].long_window = Some(make_window("7d", 0.0, None));
    genuine_reset.synced_at = future_reset + 5;
    let toasts = collect_quota_toasts_at(
        std::slice::from_ref(&prev),
        std::slice::from_ref(&genuine_reset),
        &mut keys,
        future_reset + 5,
    );
    assert_eq!(toasts.len(), 1);
    assert!(toasts[0].0.contains("额度已满血重置"));
    assert!(toasts[0].1.contains("Gemini 7d 当前已恢复至 100%"));

    // 4. <1% 告急通知文案与界面对齐，显示 <1% 而非 0%
    let mut warn_prev = prev.clone();
    warn_prev.pools[0].long_window = Some(make_window("7d", 85.0, Some(future_reset)));
    let mut warn_next = prev.clone();
    warn_next.pools[0].long_window = Some(make_window("7d", 99.55, Some(future_reset)));
    warn_next.synced_at = now_secs + 10;
    let mut warn_keys = HashSet::new();
    let warn_toasts = collect_quota_toasts_at(
        std::slice::from_ref(&warn_prev),
        std::slice::from_ref(&warn_next),
        &mut warn_keys,
        now_secs + 10,
    );
    assert_eq!(warn_toasts.len(), 1);
    assert!(warn_toasts[0].1.contains("<1%"));
}

#[test]
fn fresher_direct_cache_wins_over_older_l1_within_ttl() {
    let mut l1_older = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 0.0, None)),
        long_window: Some(make_window("7d", 0.0, Some(1_798_117_971))),
    }]);
    l1_older.source = DataSourceTier::KettuCache;
    l1_older.synced_at = 1_797_774_000;

    let mut direct_newer = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 5.94, Some(1_797_791_869))),
        long_window: Some(make_window("7d", 99.55, Some(1_798_117_971))),
    }]);
    direct_newer.source = DataSourceTier::DirectApi;
    direct_newer.synced_at = 1_797_774_400;

    // 即使 L1 仍在 20min TTL 内，只要内存直连快照更新鲜，绝不倒退回旧 L1 的 100%
    let picked =
        crate::data::fetch::pick_fresher_cache(Some(l1_older), Some(direct_newer)).expect("picked");
    assert_eq!(picked.source, DataSourceTier::DirectApi);
    assert!(
        picked.pools[0]
            .long_window
            .as_ref()
            .unwrap()
            .remaining_pct()
            < 1.0,
        "must preserve newer <1% direct snapshot instead of regressing to stale L1 100%"
    );
}

struct TempTestDir(std::path::PathBuf);

impl TempTestDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ringpulse-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn agy_file_token_storage_and_missing_token_short_circuit() {
    use crate::data::fetch::{agy_oauth_token_path, resolve_agy_file_token_storage};

    let tmp = TempTestDir::new("agy-token-storage");
    let empty_dir = tmp.path().join("empty");
    let valid_dir = tmp.path().join("valid");
    let dir_as_token = tmp.path().join("dir-as-token");
    std::fs::create_dir_all(&empty_dir).expect("mkdir empty");
    let token_file = agy_oauth_token_path(&valid_dir);
    std::fs::create_dir_all(token_file.parent().expect("parent")).expect("mkdir token parent");
    std::fs::write(&token_file, "{}").expect("write token");
    // 同名目录而非文件时，is_file() 必须返回 false
    std::fs::create_dir_all(agy_oauth_token_path(&dir_as_token)).expect("mkdir dir_as_token");

    let mut iso_acc = AccountConfig::new_blank(1);
    iso_acc.provider = ProviderKind::Antigravity;
    iso_acc.instance_key = Some("antigravity~2077".into());
    assert_eq!(
        resolve_agy_file_token_storage(&iso_acc, &empty_dir),
        None,
        "isolated instance without token file must short-circuit before spawning agy.exe"
    );
    assert_eq!(
        resolve_agy_file_token_storage(&iso_acc, &dir_as_token),
        None,
        "directory at token path is not a file and must short-circuit"
    );
    assert_eq!(
        resolve_agy_file_token_storage(&iso_acc, &valid_dir),
        Some(true),
        "isolated instance with token file must force file token storage"
    );

    let mut default_acc = AccountConfig::new_blank(2);
    default_acc.provider = ProviderKind::Antigravity;
    default_acc.instance_key = Some("antigravity".into());
    assert_eq!(
        resolve_agy_file_token_storage(&default_acc, &empty_dir),
        Some(false),
        "default instance without token file allows Windows Credential Manager keyring"
    );
    assert_eq!(
        resolve_agy_file_token_storage(&default_acc, &valid_dir),
        Some(true),
        "default instance with explicit token file uses file token storage"
    );

    let mut none_key_acc = AccountConfig::new_blank(3);
    none_key_acc.provider = ProviderKind::Antigravity;
    none_key_acc.instance_key = None;
    assert_eq!(
        resolve_agy_file_token_storage(&none_key_acc, &empty_dir),
        Some(false),
        "account without instance_key behaves as default instance"
    );
}

#[test]
fn duplicate_provider_email_self_check_handles_boundaries_and_auto_clears() {
    use crate::ui::store::annotate_duplicate_provider_emails;

    let make_acc = |id: &str, provider: ProviderKind, tag: Option<&str>, email: Option<&str>| {
        let mut q = sample_quota(Vec::new());
        q.account_id = id.into();
        q.provider = provider;
        q.instance_tag = tag.map(ToString::to_string);
        q.badge_tag = tag.map(ToString::to_string);
        q.raw_email = email.map(ToString::to_string);
        q
    };

    // 1. 默认账号 + 2 个同邮箱隔离实例（含大小写与首尾空格）+ 1 个跨 Provider 同邮箱 + 1 个空白邮箱
    let mut list = vec![
        make_acc(
            "ag-default",
            ProviderKind::Antigravity,
            None,
            Some("alice@example.com"),
        ),
        make_acc(
            "ag-2077",
            ProviderKind::Antigravity,
            Some("2077"),
            Some(" ALICE@example.com "),
        ),
        make_acc(
            "ag-alt",
            ProviderKind::Antigravity,
            Some("alt"),
            Some("alice@example.com"),
        ),
        make_acc(
            "codex-main",
            ProviderKind::Codex,
            None,
            Some("alice@example.com"),
        ),
        make_acc(
            "ag-blank",
            ProviderKind::Antigravity,
            Some("blank"),
            Some("   "),
        ),
    ];
    list[2].error = Some("网络超时".into());

    annotate_duplicate_provider_emails(&mut list);
    assert!(
        list[0].error.is_none(),
        "primary default account stays clean"
    );
    assert!(
        list[1]
            .error
            .as_deref()
            .is_some_and(|m| m.contains("疑似串号") && m.contains("默认账号")),
        "duplicate isolated account should be flagged: {:?}",
        list[1].error
    );
    assert_eq!(
        list[2].error.as_deref(),
        Some("网络超时"),
        "existing real sync error must not be overwritten by duplicate warning"
    );
    assert!(
        list[3].error.is_none(),
        "cross-provider same email must not trigger warning"
    );
    assert!(list[4].error.is_none(), "blank email must be ignored");

    // 2. 重登分化邮箱后，串号告警自动清除；真实错误保持不变
    list[1].raw_email = Some("carol@example.com".into());
    annotate_duplicate_provider_emails(&mut list);
    assert!(list[1].error.is_none());
    assert_eq!(list[2].error.as_deref(), Some("网络超时"));

    // 3. 无默认账号时，多个隔离实例同邮箱：保留首个为主实例，后续提示引用首个 [tag]
    let mut iso_only = vec![
        make_acc(
            "ag-a",
            ProviderKind::Antigravity,
            Some("work"),
            Some("bob@example.com"),
        ),
        make_acc(
            "ag-b",
            ProviderKind::Antigravity,
            Some("team"),
            Some("BOB@example.com"),
        ),
    ];
    annotate_duplicate_provider_emails(&mut iso_only);
    assert!(iso_only[0].error.is_none());
    assert!(
        iso_only[1]
            .error
            .as_deref()
            .is_some_and(|m| m.contains("疑似串号") && m.contains("[work]")),
        "should reference primary isolated tag: {:?}",
        iso_only[1].error
    );
}

#[test]
fn physical_rect_intersects_and_tiny_high_dpi_clamp_never_panics() {
    use crate::platform::compute_edge_dock_physical_size;

    let main = PhysicalRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1040,
    };
    let left_neg = PhysicalRect {
        x: -1920,
        y: 0,
        width: 1920,
        height: 1080,
    };
    assert!(
        !main.intersects(left_neg),
        "touching edge must not intersect"
    );
    assert!(main.intersects(PhysicalRect {
        x: 100,
        y: 100,
        width: 50,
        height: 50,
    }));
    assert!(left_neg.intersects(PhysicalRect {
        x: -100,
        y: 10,
        width: 200,
        height: 40,
    }));

    // 高 DPI 极小工作区（原本会触发 i32::clamp min > max panic）
    let tiny = PhysicalRect {
        x: -320,
        y: 0,
        width: 320,
        height: 240,
    };
    for side in [
        DockSide::Left,
        DockSide::Right,
        DockSide::Top,
        DockSide::Bottom,
    ] {
        let (w, h) = compute_edge_dock_physical_size(tiny, 2.0, side, 600.0, 400.0);
        assert!(w > 0 && h > 0);
        let dock = compute_edge_dock_rect_in_work(tiny, 2.0, side, 600.0, 400.0, None, None);
        assert!(dock.width > 0 && dock.height > 0);
        let tip = compute_edge_tooltip_rect_in_work(tiny, dock, 2.0, side, -160, 120, 360.0, 300.0);
        assert!(tip.width > 0 && tip.height > 0);
    }
}

#[test]
fn config_save_seq_drops_stale_writes_and_system_proxy_skips_socks() {
    use crate::data::config::{resolve_system_proxy_from, save_config_to_path_with_seq};

    let tmp = TempTestDir::new("config-save-seq");
    let cfg_path = tmp.path().join("config.toml");
    let mut last_written = 0u64;

    let mut newer = AppConfig::default();
    newer.appearance.backdrop_opacity_pct = 88;
    save_config_to_path_with_seq(&cfg_path, &newer, &mut last_written, 2).expect("write seq 2");
    assert_eq!(last_written, 2);

    let mut stale = AppConfig::default();
    stale.appearance.backdrop_opacity_pct = 33;
    save_config_to_path_with_seq(&cfg_path, &stale, &mut last_written, 1).expect("skip seq 1");
    assert_eq!(last_written, 2);

    let persisted: AppConfig =
        toml::from_str(&std::fs::read_to_string(&cfg_path).expect("read")).expect("parse");
    assert_eq!(persisted.appearance.backdrop_opacity_pct, 88);

    // 统一系统代理回退：Kettu 优先且自动补 http://；socks5 自动跳过并按 env -> Windows 回退
    assert_eq!(
        resolve_system_proxy_from(Some("127.0.0.1:7890"), [], Some("http://127.0.0.1:8080")),
        Some("http://127.0.0.1:7890".to_string())
    );
    assert_eq!(
        resolve_system_proxy_from(
            Some("socks5://127.0.0.1:1080"),
            ["socks5h://127.0.0.1:1081"],
            Some("127.0.0.1:8080"),
        ),
        Some("http://127.0.0.1:8080".to_string())
    );
}

#[test]
fn short_window_reset_toast_suppressed_when_same_pool_long_window_at_or_below_1pct() {
    use crate::platform::system_integration::collect_quota_toasts_at;

    let now_secs = 1_797_800_000;
    let old_5h_reset = now_secs - 10; // 5h 窗口已真实到期重置
    let future_7d_reset = now_secs + 3 * 86_400;

    // 1. 同池 7d 剩余 0% / 0.45%(<1%) / 1.0%(边界) 时，5h 真实满血重置均被抑制
    for long_used_pct in [100.0_f32, 99.55, 99.0] {
        let mut prev = sample_quota(vec![QuotaPool {
            pool_name: Some("Gemini".into()),
            short_window: Some(make_window("5h", 92.0, Some(old_5h_reset))),
            long_window: Some(make_window("7d", long_used_pct, Some(future_7d_reset))),
        }]);
        prev.synced_at = now_secs - 60;

        let mut next = prev.clone();
        next.pools[0].short_window = Some(make_window("5h", 0.0, None));
        next.synced_at = now_secs;

        let mut keys = HashSet::new();
        let toasts = collect_quota_toasts_at(
            std::slice::from_ref(&prev),
            std::slice::from_ref(&next),
            &mut keys,
            now_secs,
        );
        assert!(
            toasts.is_empty(),
            "5h reset must be suppressed when same-pool 7d used_pct={long_used_pct}, got: {toasts:?}"
        );
        assert!(
            keys.is_empty(),
            "suppressed 5h reset must not pollute notified_keys"
        );
    }

    // 2. 跨池独立判定：Claude & GPT 7d=0% 仅抑制 Claude & GPT 5h，不影响 Gemini 5h（7d 剩余 20%）正常通知
    let mut prev_multi = sample_quota(vec![
        QuotaPool {
            pool_name: Some("Gemini".into()),
            short_window: Some(make_window("5h", 88.0, Some(old_5h_reset))),
            long_window: Some(make_window("7d", 80.0, Some(future_7d_reset))),
        },
        QuotaPool {
            pool_name: Some("Claude & GPT".into()),
            short_window: Some(make_window("5h", 95.0, Some(old_5h_reset))),
            long_window: Some(make_window("7d", 100.0, Some(future_7d_reset))),
        },
    ]);
    prev_multi.synced_at = now_secs - 60;

    let mut next_multi = prev_multi.clone();
    next_multi.pools[0].short_window = Some(make_window("5h", 0.0, None));
    next_multi.pools[1].short_window = Some(make_window("5h", 0.0, None));
    next_multi.synced_at = now_secs;

    let mut keys = HashSet::new();
    let toasts = collect_quota_toasts_at(
        std::slice::from_ref(&prev_multi),
        std::slice::from_ref(&next_multi),
        &mut keys,
        now_secs,
    );
    assert_eq!(
        toasts.len(),
        1,
        "only Gemini 5h reset should notify: {toasts:?}"
    );
    assert!(toasts[0].0.contains("额度已满血重置"));
    assert!(toasts[0].1.contains("Gemini 5h"));

    // 3. 7d 自身真正到期满血重置时照常通知
    let mut prev_7d = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 0.0, None)),
        long_window: Some(make_window("7d", 100.0, Some(now_secs - 5))),
    }]);
    prev_7d.synced_at = now_secs - 60;

    let mut next_7d = prev_7d.clone();
    next_7d.pools[0].long_window = Some(make_window("7d", 0.0, None));
    next_7d.synced_at = now_secs;

    let mut keys_7d = HashSet::new();
    let toasts_7d = collect_quota_toasts_at(
        std::slice::from_ref(&prev_7d),
        std::slice::from_ref(&next_7d),
        &mut keys_7d,
        now_secs,
    );
    assert_eq!(toasts_7d.len(), 1);
    assert!(toasts_7d[0].1.contains("Gemini 7d"));

    // 4. 紧邻 1% 上边界（7d used_pct=98.9 -> 剩余 1.1% > 1%）：5h 满血重置应正常通知
    let mut prev_above = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 92.0, Some(old_5h_reset))),
        long_window: Some(make_window("7d", 98.9, Some(future_7d_reset))),
    }]);
    prev_above.synced_at = now_secs - 60;
    let mut next_above = prev_above.clone();
    next_above.pools[0].short_window = Some(make_window("5h", 0.0, None));
    next_above.synced_at = now_secs;
    let mut keys_above = HashSet::new();
    let toasts_above = collect_quota_toasts_at(
        std::slice::from_ref(&prev_above),
        std::slice::from_ref(&next_above),
        &mut keys_above,
        now_secs,
    );
    assert_eq!(toasts_above.len(), 1);
    assert!(toasts_above[0].1.contains("Gemini 5h"));

    // 5. 同快照并发跳变：7d 从 85% 跌至 100%(耗尽) 且 5h 同时重置 -> 抑制 5h 重置，但 7d 耗尽照常提醒
    let mut prev_sim = sample_quota(vec![QuotaPool {
        pool_name: Some("Gemini".into()),
        short_window: Some(make_window("5h", 90.0, Some(old_5h_reset))),
        long_window: Some(make_window("7d", 85.0, Some(future_7d_reset))),
    }]);
    prev_sim.synced_at = now_secs - 60;
    let mut next_sim = prev_sim.clone();
    next_sim.pools[0].short_window = Some(make_window("5h", 0.0, None));
    next_sim.pools[0].long_window = Some(make_window("7d", 100.0, Some(future_7d_reset)));
    next_sim.synced_at = now_secs;
    let mut keys_sim = HashSet::new();
    let toasts_sim = collect_quota_toasts_at(
        std::slice::from_ref(&prev_sim),
        std::slice::from_ref(&next_sim),
        &mut keys_sim,
        now_secs,
    );
    assert_eq!(toasts_sim.len(), 1);
    assert!(toasts_sim[0].0.contains("额度已耗尽"));
    assert!(toasts_sim[0].1.contains("Gemini 7d"));

    // 6. 跨周期恢复闭环：5h 重置曾被抑制 -> 7d 恢复满血 -> 5h 再次消耗并重置应正常通知
    let t_recover = future_7d_reset + 10;
    let mut after_7d_recover = next_sim.clone();
    after_7d_recover.pools[0].long_window = Some(make_window("7d", 0.0, None));
    after_7d_recover.synced_at = t_recover;
    let _ = collect_quota_toasts_at(
        std::slice::from_ref(&next_sim),
        std::slice::from_ref(&after_7d_recover),
        &mut keys_sim,
        t_recover,
    );
    let mut next_5h_used = after_7d_recover.clone();
    next_5h_used.pools[0].short_window = Some(make_window("5h", 85.0, Some(t_recover + 18_000)));
    next_5h_used.synced_at = t_recover + 60;
    let _ = collect_quota_toasts_at(
        std::slice::from_ref(&after_7d_recover),
        std::slice::from_ref(&next_5h_used),
        &mut keys_sim,
        t_recover + 60,
    );
    let t_next_5h_reset = t_recover + 18_010;
    let mut next_5h_reset = next_5h_used.clone();
    next_5h_reset.pools[0].short_window = Some(make_window("5h", 0.0, None));
    next_5h_reset.synced_at = t_next_5h_reset;
    let toasts_recovered = collect_quota_toasts_at(
        std::slice::from_ref(&next_5h_used),
        std::slice::from_ref(&next_5h_reset),
        &mut keys_sim,
        t_next_5h_reset,
    );
    assert_eq!(toasts_recovered.len(), 1);
    assert!(toasts_recovered[0].0.contains("额度已满血重置"));
    assert!(toasts_recovered[0].1.contains("Gemini 5h"));
}

#[test]
fn quota_toast_clearly_identifies_default_and_tagged_accounts_with_email() {
    use crate::platform::system_integration::collect_quota_toasts_at;

    let now = 1_766_500_000_i64;
    let mut default_prev = sample_quota(vec![QuotaPool {
        pool_name: Some("Claude".into()),
        short_window: Some(make_window("5h", 80.0, Some(now + 3_600))),
        long_window: Some(make_window("7d", 40.0, Some(now + 86_400))),
    }]);
    default_prev.account_id = "agy-default".into();
    default_prev.provider = ProviderKind::Antigravity;
    default_prev.provider_title = "Antigravity".into();
    default_prev.badge_tag = None;
    default_prev.masked_email = Some("wff***@gmail.com".into());
    default_prev.synced_at = now;

    let mut default_next = default_prev.clone();
    default_next.pools[0].short_window = Some(make_window("5h", 95.0, Some(now + 3_600)));
    default_next.synced_at = now + 30;

    let mut yin_prev = default_prev.clone();
    yin_prev.account_id = "agy-yin".into();
    yin_prev.badge_tag = Some("yin".into());
    yin_prev.masked_email = Some("yin***la@gmail.com".into());

    let mut yin_next = yin_prev.clone();
    yin_next.pools[0].short_window = Some(make_window("5h", 100.0, Some(now + 3_600)));
    yin_next.synced_at = now + 30;

    let mut keys = HashSet::new();
    let toasts = collect_quota_toasts_at(
        &[default_prev, yin_prev],
        &[default_next, yin_next],
        &mut keys,
        now + 30,
    );
    assert_eq!(toasts.len(), 2);
    assert_eq!(toasts[0].0, "Antigravity [默认] 额度告急");
    assert!(toasts[0].1.starts_with("wff***@gmail.com · Claude 5h"));
    assert_eq!(toasts[1].0, "Antigravity [yin] 额度已耗尽");
    assert!(toasts[1].1.starts_with("yin***la@gmail.com · Claude 5h"));
}
