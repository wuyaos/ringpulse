use serde::{Deserialize, Serialize};

pub const CURRENT_CONFIG_VERSION: u8 = 5;
pub const DEFAULT_AUTO_POLL_SECS: u64 = 60;
pub const DEFAULT_AUTOHIDE_DELAY_MS: u64 = 600;
pub const DEFAULT_BACKDROP_OPACITY_PCT: u8 = 72;

/// 仅覆盖具备周期配额的 Coding Plan 工具与 API Key 套餐
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Codex,
    Antigravity,
    ClaudeCode,
    OpenCodeGo,
    ZhipuCn,
    KimiCn,
    MiniMaxCn,
    ZaiGlobal,
    KimiGlobal,
    MiniMaxGlobal,
}

impl ProviderKind {
    pub const ALL: &'static [ProviderKind] = &[
        Self::Codex,
        Self::Antigravity,
        Self::ClaudeCode,
        Self::OpenCodeGo,
        Self::ZhipuCn,
        Self::KimiCn,
        Self::MiniMaxCn,
        Self::ZaiGlobal,
        Self::KimiGlobal,
        Self::MiniMaxGlobal,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::ClaudeCode => "Claude Code",
            Self::OpenCodeGo => "OpenCode Go",
            Self::ZhipuCn => "智谱 BigModel (国内)",
            Self::KimiCn => "Kimi (国内)",
            Self::MiniMaxCn => "MiniMax (国内)",
            Self::ZaiGlobal => "Z.ai (海外)",
            Self::KimiGlobal => "Kimi (国际)",
            Self::MiniMaxGlobal => "MiniMax (国际)",
        }
    }

    pub fn brand_title(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::ClaudeCode => "Claude Code",
            Self::OpenCodeGo => "OpenCode",
            Self::ZhipuCn => "智谱 BigModel",
            Self::KimiCn => "Kimi",
            Self::MiniMaxCn => "MiniMax",
            Self::ZaiGlobal => "Z.ai",
            Self::KimiGlobal => "Kimi 国际",
            Self::MiniMaxGlobal => "MiniMax 国际",
        }
    }

    pub fn filter_label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "Antigravity",
            Self::ClaudeCode => "Claude",
            Self::OpenCodeGo => "OpenCode",
            Self::ZhipuCn => "智谱",
            Self::KimiCn => "Kimi",
            Self::MiniMaxCn => "MiniMax",
            Self::ZaiGlobal => "Z.ai",
            Self::KimiGlobal => "Kimi 国际",
            Self::MiniMaxGlobal => "MiniMax 国际",
        }
    }

    pub fn edge_short_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Antigravity => "AG",
            Self::ClaudeCode => "Claude",
            Self::OpenCodeGo => "OC",
            Self::ZhipuCn => "智谱",
            Self::KimiCn | Self::KimiGlobal => "Kimi",
            Self::MiniMaxCn | Self::MiniMaxGlobal => "MiniMax",
            Self::ZaiGlobal => "Z.ai",
        }
    }

    pub fn accent_color(self) -> &'static str {
        match self {
            Self::Codex => "#10b981",
            Self::Antigravity => "#4cc2ff",
            Self::ClaudeCode => "#f97316",
            Self::OpenCodeGo => "#a855f7",
            Self::ZhipuCn => "#3b82f6",
            Self::KimiCn => "#06b6d4",
            Self::MiniMaxCn => "#ec4899",
            Self::ZaiGlobal => "#eab308",
            Self::KimiGlobal => "#14b8a6",
            Self::MiniMaxGlobal => "#f43f5e",
        }
    }

    pub fn category(self) -> ProviderCategory {
        match self {
            Self::Codex | Self::Antigravity | Self::ClaudeCode | Self::OpenCodeGo => {
                ProviderCategory::OverseasSubscription
            }
            Self::ZhipuCn | Self::KimiCn | Self::MiniMaxCn => ProviderCategory::CnApiPlan,
            Self::ZaiGlobal | Self::KimiGlobal | Self::MiniMaxGlobal => {
                ProviderCategory::GlobalApiPlan
            }
        }
    }

    pub fn is_api_key_provider(self) -> bool {
        !matches!(self.category(), ProviderCategory::OverseasSubscription)
    }

    pub fn default_kettu_key(self) -> Option<&'static str> {
        match self {
            Self::Codex => Some("codex"),
            Self::Antigravity => Some("antigravity"),
            Self::ClaudeCode => Some("claude"),
            Self::OpenCodeGo => Some("opencode"),
            Self::ZhipuCn => Some("glm"),
            Self::KimiCn => Some("kimi"),
            Self::MiniMaxCn => Some("minimax"),
            Self::ZaiGlobal => Some("zai"),
            Self::KimiGlobal => Some("kimi-global"),
            Self::MiniMaxGlobal => Some("minimax-global"),
        }
    }
}

pub const MULTI_INSTANCE_PALETTE: &[&str] = &[
    "#4cc2ff", "#a855f7", "#f59e0b", "#10b981", "#ec4899", "#06b6d4",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCategory {
    OverseasSubscription,
    CnApiPlan,
    GlobalApiPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Direct,
    #[default]
    System,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Remaining,
    Used,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    #[serde(alias = "floating", alias = "tray_flyout")]
    FloatingPanel,
    #[serde(alias = "edge_docked")]
    EdgeDock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
}

impl DockSide {
    pub fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PanelMaterial {
    #[serde(alias = "clear_acrylic")]
    Mica,
    MicaAlt,
    #[default]
    #[serde(alias = "blurred")]
    Acrylic,
    #[serde(alias = "opaque")]
    Solid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EdgeDockSize {
    Compact,
    #[default]
    Standard,
    Large,
}

#[derive(Debug, Clone, Copy)]
pub struct EdgeDockMetrics {
    pub width_px: f32,
    pub ring_size_px: f32,
    pub center_font_px: f32,
    pub badge_size_px: f32,
    pub alias_font_px: f32,
    pub countdown_font_px: f32,
    pub slot_height_px: f32,
}

impl EdgeDockSize {
    pub fn metrics(self) -> EdgeDockMetrics {
        match self {
            Self::Compact => EdgeDockMetrics {
                width_px: 68.0,
                ring_size_px: 42.0,
                center_font_px: 9.5,
                badge_size_px: 13.5,
                alias_font_px: 10.0,
                countdown_font_px: 9.0,
                slot_height_px: 74.0,
            },
            Self::Standard => EdgeDockMetrics {
                width_px: 78.0,
                ring_size_px: 48.0,
                center_font_px: 10.5,
                badge_size_px: 16.0,
                alias_font_px: 11.0,
                countdown_font_px: 10.0,
                slot_height_px: 84.0,
            },
            Self::Large => EdgeDockMetrics {
                width_px: 86.0,
                ring_size_px: 56.0,
                center_font_px: 12.0,
                badge_size_px: 18.0,
                alias_font_px: 12.0,
                countdown_font_px: 10.5,
                slot_height_px: 96.0,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EdgeCountdownMode {
    #[default]
    DualStacked,
    DualInline,
    SingleFocus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgyPoolView {
    #[default]
    Claude,
    Gemini,
}

impl AgyPoolView {
    pub fn toggle(self) -> Self {
        match self {
            Self::Claude => Self::Gemini,
            Self::Gemini => Self::Claude,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Gemini => "Gemini",
        }
    }

    pub fn short_suffix(self) -> &'static str {
        match self {
            Self::Claude => "·C",
            Self::Gemini => "·G",
        }
    }

    pub fn matches_pool_name(self, pool_name: Option<&str>) -> bool {
        let lower = pool_name.unwrap_or("").to_ascii_lowercase();
        match self {
            Self::Claude => lower.contains("claude") || lower.contains("gpt"),
            Self::Gemini => lower.contains("gemini"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CenterPctMode {
    #[default]
    Bottleneck,
    ShortCycle,
    LongCycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MotionMode {
    #[default]
    #[serde(alias = "light")]
    Fluent,
    #[serde(alias = "full")]
    Spring,
    Crisp,
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryPolicy {
    pub refresh_interval_secs: u64,
    pub cache_ttl_secs: u64,
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub proxy_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultPolicies {
    pub overseas_subscription: CategoryPolicy,
    pub cn_api_plan: CategoryPolicy,
    pub global_api_plan: CategoryPolicy,
}

impl Default for DefaultPolicies {
    fn default() -> Self {
        Self {
            overseas_subscription: CategoryPolicy {
                refresh_interval_secs: 20 * 60,
                cache_ttl_secs: 20 * 60,
                proxy_mode: ProxyMode::System,
                proxy_url: None,
            },
            cn_api_plan: CategoryPolicy {
                refresh_interval_secs: 5 * 60,
                cache_ttl_secs: 5 * 60,
                proxy_mode: ProxyMode::Direct,
                proxy_url: None,
            },
            global_api_plan: CategoryPolicy {
                refresh_interval_secs: 5 * 60,
                cache_ttl_secs: 5 * 60,
                proxy_mode: ProxyMode::System,
                proxy_url: None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub tier_override: Option<String>,
    #[serde(default)]
    pub subtitle_override: Option<String>,
    #[serde(default)]
    pub accent_color: Option<String>,
    pub provider: ProviderKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub instance_key: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub custom_endpoint: Option<String>,
    #[serde(default)]
    pub refresh_interval_secs: Option<u64>,
    #[serde(default)]
    pub cache_ttl_secs: Option<u64>,
    #[serde(default)]
    pub proxy_mode: Option<ProxyMode>,
    #[serde(default)]
    pub proxy_url: Option<String>,
}

impl AccountConfig {
    /// 是否为 Kettu 命名隔离实例（`instance_key` 含 `~`，如 `antigravity~work`）
    pub fn is_isolated_instance(&self) -> bool {
        self.instance_key
            .as_deref()
            .is_some_and(|key| key.contains('~'))
    }

    pub fn new_blank(sequence_num: usize) -> Self {
        static BLANK_ACCOUNT_SEQ: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1);
        let seq = BLANK_ACCOUNT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            id: format!("acc-{}-{seq}", chrono::Utc::now().timestamp_millis()),
            name: format!("Coding Plan #{sequence_num}"),
            alias: None,
            custom_title: None,
            tier_override: None,
            subtitle_override: None,
            accent_color: None,
            provider: ProviderKind::ZhipuCn,
            enabled: true,
            instance_key: None,
            api_key: None,
            custom_endpoint: None,
            refresh_interval_secs: None,
            cache_ttl_secs: None,
            proxy_mode: None,
            proxy_url: None,
        }
    }

    pub fn effective_kettu_key(&self) -> Option<&str> {
        if let Some(key) = self
            .instance_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(key);
        }
        // 已手动填写独立 API Key 且未显式绑定 Kettu 实例键时，禁止借用服务商默认 Kettu 实例
        if self
            .api_key
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        {
            return None;
        }
        self.provider.default_kettu_key()
    }

    /// 连接凭据指纹：用于识别异步刷新在途期间账号连接配置是否已变更，防止旧回包覆盖新配置
    pub fn connection_fingerprint(&self) -> AccountConnectionFingerprint {
        let norm = |opt: &Option<String>| {
            opt.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToString::to_string)
        };
        AccountConnectionFingerprint {
            provider: self.provider,
            instance_key: norm(&self.instance_key),
            api_key: norm(&self.api_key),
            custom_endpoint: norm(&self.custom_endpoint),
            proxy_mode: self.proxy_mode,
            proxy_url: norm(&self.proxy_url),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountConnectionFingerprint {
    pub provider: ProviderKind,
    pub instance_key: Option<String>,
    pub api_key: Option<String>,
    pub custom_endpoint: Option<String>,
    pub proxy_mode: Option<ProxyMode>,
    pub proxy_url: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_auto_poll_secs() -> u64 {
    DEFAULT_AUTO_POLL_SECS
}

fn default_autohide_delay_ms() -> u64 {
    DEFAULT_AUTOHIDE_DELAY_MS
}

fn default_backdrop_opacity_pct() -> u8 {
    DEFAULT_BACKDROP_OPACITY_PCT
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppearanceConfig {
    #[serde(default)]
    pub config_version: u8,
    #[serde(default)]
    pub material: PanelMaterial,
    #[serde(default = "default_backdrop_opacity_pct")]
    pub backdrop_opacity_pct: u8,
    #[serde(default = "default_true", skip_serializing)]
    pub animations: bool,
    #[serde(default)]
    pub motion_mode: MotionMode,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default, alias = "panel_mode")]
    pub window_mode: WindowMode,
    #[serde(default)]
    pub dock_side: DockSide,
    #[serde(default)]
    pub dock_size: EdgeDockSize,
    #[serde(default)]
    pub edge_countdown_mode: EdgeCountdownMode,
    #[serde(default)]
    pub agy_pool_view: AgyPoolView,
    #[serde(default)]
    pub dock_x: Option<i32>,
    #[serde(default)]
    pub dock_y: Option<i32>,
    #[serde(default)]
    pub center_pct_mode: CenterPctMode,
    #[serde(default = "default_auto_poll_secs")]
    pub auto_poll_secs: u64,
    #[serde(default)]
    pub edge_auto_hide: bool,
    #[serde(default = "default_autohide_delay_ms")]
    pub edge_autohide_delay_ms: u64,
    #[serde(default = "default_true")]
    pub panel_auto_collapse_on_blur: bool,
    #[serde(default = "default_true")]
    pub quota_notifications: bool,
    #[serde(default)]
    pub collapse_idle_in_dock: bool,
    #[serde(default)]
    pub global_hotkey: bool,
    #[serde(default)]
    pub launch_at_login: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            config_version: CURRENT_CONFIG_VERSION,
            material: PanelMaterial::Acrylic,
            backdrop_opacity_pct: DEFAULT_BACKDROP_OPACITY_PCT,
            animations: true,
            motion_mode: MotionMode::Fluent,
            always_on_top: true,
            view_mode: ViewMode::Remaining,
            window_mode: WindowMode::FloatingPanel,
            dock_side: DockSide::Right,
            dock_size: EdgeDockSize::Standard,
            edge_countdown_mode: EdgeCountdownMode::DualStacked,
            agy_pool_view: AgyPoolView::Claude,
            dock_x: None,
            dock_y: None,
            center_pct_mode: CenterPctMode::Bottleneck,
            auto_poll_secs: DEFAULT_AUTO_POLL_SECS,
            edge_auto_hide: false,
            edge_autohide_delay_ms: DEFAULT_AUTOHIDE_DELAY_MS,
            panel_auto_collapse_on_blur: true,
            quota_notifications: true,
            collapse_idle_in_dock: false,
            global_hotkey: false,
            launch_at_login: false,
        }
    }
}

fn default_update_proxy_mode() -> ProxyMode {
    ProxyMode::System
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConfig {
    /// 启动后每 24 小时静默检查一次新版本
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// 版本检查与安装包下载使用的代理策略（默认跟随 Kettu / 系统代理）
    #[serde(default = "default_update_proxy_mode")]
    pub proxy_mode: ProxyMode,
    /// 自定义代理地址（仅 proxy_mode == Custom 时生效）
    #[serde(default)]
    pub custom_proxy_url: Option<String>,
    /// 上次检查成功的 UNIX 时间戳（秒），用于 24h 自动检查节流
    #[serde(default)]
    pub last_check_secs: Option<i64>,
    /// 用户主动跳过的版本号（例如 "0.8.7"）
    #[serde(default)]
    pub skipped_version: Option<String>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            proxy_mode: ProxyMode::System,
            custom_proxy_url: None,
            last_check_secs: None,
            skipped_version: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub defaults: DefaultPolicies,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            appearance: AppearanceConfig::default(),
            defaults: DefaultPolicies::default(),
            update: UpdateConfig::default(),
            accounts: vec![
                AccountConfig {
                    id: "codex-default".into(),
                    name: "Codex".into(),
                    provider: ProviderKind::Codex,
                    instance_key: Some("codex".into()),
                    ..AccountConfig::new_blank(1)
                },
                AccountConfig {
                    id: "antigravity-default".into(),
                    name: "Antigravity".into(),
                    provider: ProviderKind::Antigravity,
                    instance_key: Some("antigravity".into()),
                    ..AccountConfig::new_blank(2)
                },
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePolicy {
    pub refresh_interval_secs: u64,
    pub cache_ttl_secs: u64,
    pub proxy_mode: ProxyMode,
    pub proxy_url: Option<String>,
}

pub use crate::data::quota_model::{
    AccountQuota, DataSourceTier, QuotaPool, QuotaWindow, clean_display_name,
    resolve_account_identity,
};
