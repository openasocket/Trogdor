#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod accounts;
mod appearance;
mod burnination;
mod capacity;
mod celebrations;
mod charts;
mod flame;
mod fluid;
mod handoff;
mod icon;
mod layout;
mod maestro_view;
mod menu;
mod monitoring;
mod music;
mod projections;
mod providers;
mod resets;
mod routing;
mod settings;
mod setup;
mod stats;
mod status_window;
mod views;
use clap::Parser;
use iced::{Element, Subscription, Task, widget::text_editor};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use trogdor::{conversation, model::*, now_ms, profiles, refresh, service, store::Store};

#[derive(Parser, Clone)]
#[command(version, about = "Trogdor account control")]
struct Args {
    #[command(subcommand)]
    command: Option<trogdor::cli::Commands>,
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Update handover: wait for the previous window and monitor to shut down.
    #[arg(long, hide = true, conflicts_with_all = ["capture", "demo"])]
    wait_for_desktop_lock: bool,
    /// Explicitly manage private Trogdor accounts even if Crew is installed.
    #[arg(long, conflicts_with = "crew_dir")]
    standalone: bool,
    /// Observe this Crew configuration directory (without importing credentials).
    #[arg(long)]
    crew_dir: Option<PathBuf>,
    #[arg(long, hide = true, requires = "capture")]
    capture_home: Option<PathBuf>,
    #[arg(long, hide = true, requires = "capture")]
    capture_openrouter: Option<PathBuf>,
    #[arg(long, hide = true, requires = "capture")]
    capture_openrouter_model: Option<String>,
    /// Explicit read-only cloud access through the real desktop task path during capture.
    #[arg(long, hide = true, requires = "capture", conflicts_with_all = ["capture_openrouter", "capture_home", "demo"])]
    capture_live_openrouter: bool,
    /// Explicit read-only live quota proof; offline fixture captures never probe providers.
    #[arg(long, requires="capture", conflicts_with_all=["demo","capture_home"])]
    capture_live_quotas: bool,
    #[arg(long, requires = "capture_account")]
    capture_removal: bool,
    #[arg(long, hide = true, requires = "capture")]
    capture_add_account: bool,
    #[arg(long, hide = true, requires = "capture")]
    capture_menu: bool,
    #[arg(long, hide = true, requires = "capture")]
    capture_client_policy: bool,
    #[arg(long, hide = true, requires = "capture")]
    capture_route_review: bool,
    #[arg(long, hide = true, requires = "capture")]
    capture_refresh_provider: Option<String>,
    #[arg(long, hide = true, requires = "capture")]
    capture_account: Option<String>,
    #[arg(long, value_enum, hide = true, requires = "capture")]
    capture_account_detail: Option<accounts::Detail>,
    #[arg(long, hide = true, requires = "capture")]
    capture_account_page: Option<usize>,
    #[arg(long, hide = true, requires = "capture")]
    capture_status_view: Option<String>,
    #[arg(long, hide = true, requires = "capture")]
    capture_provider: Option<String>,
    #[arg(long, hide = true, requires = "capture")]
    capture_provider_page: Option<usize>,
    #[arg(long, value_enum, hide = true, requires = "capture")]
    capture_crew_status: Option<CaptureCrewStatus>,
    #[arg(long, value_enum, hide = true, requires = "capture")]
    capture_routing_switch: Option<RoutingMode>,
    /// Show sample accounts in a separate, empty data directory.
    #[arg(long, requires = "data_dir")]
    demo: bool,
    /// Render a hidden window to PNG, then exit (offline unless cloud access is explicitly enabled).
    #[arg(long, requires = "data_dir")]
    capture: Option<PathBuf>,
    #[arg(long, requires = "capture", hide = true)]
    capture_view: Option<CaptureView>,
    #[arg(long, requires = "capture", hide = true)]
    capture_splash: Option<f32>,
    #[arg(long, requires = "capture", hide = true)]
    capture_timeframe: Option<String>,
    #[arg(long, requires = "capture", hide = true)]
    capture_viz: Option<String>,
    #[arg(long, requires = "capture", hide = true)]
    capture_series_mode: Option<String>,
    #[arg(long, requires = "capture", hide = true)]
    capture_fire_stage: Option<usize>,
    #[arg(long, value_enum, requires = "capture", hide = true)]
    capture_stick: Option<fluid::CaptureStick>,
    #[arg(long, requires = "capture", hide = true)]
    capture_flame_fullscreen: bool,
    #[arg(long, requires = "capture", hide = true)]
    capture_wind: Option<String>,
    #[arg(long, requires = "capture", hide = true)]
    capture_handoff_dest: Option<String>,
    #[arg(long, requires = "capture", hide = true)]
    capture_reset_credits: bool,
    #[arg(long, requires = "capture", hide = true)]
    capture_shim_needs_path: bool,
    #[arg(long, requires = "capture", hide = true)]
    capture_shim_active: bool,
    #[arg(long, requires = "capture", hide = true)]
    capture_shim_configured: bool,
    /// In-memory Maestro card for captures. Does not read Maestro's data directory.
    #[arg(long, value_enum, requires = "capture", hide = true)]
    capture_maestro: Option<CaptureMaestro>,
    /// Draw Settings → About as if a newer release is available. No network.
    #[arg(long, hide = true, requires = "capture")]
    capture_update_available: bool,
    /// Draw the empty public release feed without a network request.
    #[arg(
        long,
        hide = true,
        requires = "capture",
        conflicts_with = "capture_update_available"
    )]
    capture_update_no_release: bool,
    #[arg(long, value_enum, requires = "capture", hide = true)]
    capture_limit_banner: Option<CaptureLimitBanner>,
    #[arg(long, value_enum, requires = "capture", hide = true)]
    capture_rotation_modal: Option<RoutingProvider>,
    #[arg(long, requires = "capture", hide = true)]
    capture_handoff_modal: bool,
    #[arg(long, value_enum)]
    theme: Option<DesktopTheme>,
    #[arg(long, requires = "capture", default_value_t = 1100, value_parser = clap::value_parser!(u16).range(480..=3840))]
    capture_width: u16,
    #[arg(long, requires = "capture", default_value_t = 720, value_parser = clap::value_parser!(u16).range(640..=2160))]
    capture_height: u16,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CaptureLimitBanner {
    NeedsRefresh,
    NoOther,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CaptureCrewStatus {
    Running,
    Stopped,
    Missing,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum CaptureMaestro {
    Connected,
    Disconnected,
    Partial,
    Missing,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CaptureView {
    Providers,
    Settings,
    SettingsMusic,
    SettingsShims,
    SettingsUninstall,
    SettingsAbout,
    Usage,
    UsageModels,
    Stats,
    StatsCelebrations,
    StatsLog,
    Dashboard,
    Inspector,
    BudgetEditor,
    SetupWizard,
    Discover,
    SetupAccounts,
    SetupRouting,
    Policy,
    PoliciesMaestro,
    Maestro,
    HandoffDefaults,
    Activity,
    Accounts,
    Resets,
    Routing,
    Conversation,
    Continue,
    StatusPanel,
    Burnination,
    CelebrationCottages,
    CelebrationPersonalBest,
    CelebrationPlasma,
    CelebrationPhoenix,
    CelebrationRelay,
    CelebrationRunway,
    CelebrationForgeGlint,
    CelebrationStreak,
    CelebrationConvection,
    CelebrationCooldownSteam,
}
impl CaptureView {
    fn celebration_kind(self) -> Option<celebrations::CelebrationKind> {
        match self {
            Self::CelebrationCottages => Some(celebrations::CelebrationKind::ThatchedRoofCottages),
            Self::CelebrationPersonalBest => Some(celebrations::CelebrationKind::PersonalBest),
            Self::CelebrationPlasma => Some(celebrations::CelebrationKind::PlasmaOverdrive),
            Self::CelebrationPhoenix => Some(celebrations::CelebrationKind::PhoenixRebirth),
            Self::CelebrationRelay => Some(celebrations::CelebrationKind::IgnitionRelay),
            Self::CelebrationRunway => Some(celebrations::CelebrationKind::RunwayIgnition),
            Self::CelebrationForgeGlint => Some(celebrations::CelebrationKind::ForgeGlint),
            Self::CelebrationStreak => Some(celebrations::CelebrationKind::StreakUpgrade),
            Self::CelebrationConvection => Some(celebrations::CelebrationKind::ThermalConvection),
            Self::CelebrationCooldownSteam => Some(celebrations::CelebrationKind::CooldownSteam),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Providers,
    Settings,
    Usage,
    Stats,
    Accounts,
    Resets,
    Maestro,
    Conversation,
    Routing,
}
#[derive(Debug, Clone)]
enum Message {
    ProviderInspect(Option<String>),
    ProvidersPage(usize),
    ProviderAccounts(String),
    ProviderAccountLimits(String),
    InventoryLoaded(
        bool,
        Result<trogdor::crew::Snapshot, String>,
        Option<trogdor::openrouter::Activity>,
    ),
    OpenRouterLoaded(trogdor::openrouter::Overview),
    QuotasLoaded(
        bool,
        Result<trogdor::crew::Snapshot, String>,
        Option<Result<(), String>>,
        accounts::QuotaRefreshScope,
    ),
    PoolQuotasLoaded(Box<PoolQuotaPayload>),
    CheckAccountQuota(bool, String),
    AuthorizeQuotaAccess(bool, String),
    RefreshQuotas,
    StandbyQuotaInterval(u64),
    AutoRefreshSessions(bool),
    OpenRouterModelSelected(accounts::ModelChoice),
    AccountTab(accounts::Detail),
    RemoveAccount(String),
    ConfirmRemoval,
    CancelRemoval,
    ShowRemoved(bool),
    RestoreAccount(String),
    ModelFilter(String),
    ModelPage(usize),
    UseCrewRouting(bool),
    RoutingChanged(Result<std::sync::Arc<routing::Transition>, String>),
    CrewAvailability(trogdor::crew::Availability),
    MusicEnabled(bool),
    SettingsTab(settings::SettingsTab),
    OpenHomestarUrl,
    HomestarOpened(Result<(), String>),
    RefreshResetTrackers,
    ResetTrackersLoaded(trogdor::resets::ResetTrackerCache),
    ToggleResetPredictorHarvest(bool),
    OpenResetTrackerUrl(String),
    ResetTrackerUrlOpened(Result<(), String>),
    CopyHomestarUrl,
    CheckForUpdates,
    AutoCheckUpdates(bool),
    IncludeReleaseCandidates(bool),
    InstallUpdate,
    RelaunchUpdate,
    OpenReleaseNotes,
    ReleaseNotesOpened(Result<(), String>),
    UpdateChecked(u64, trogdor::updater::UpdateCheckState),
    UpdateInstalled(u64, Result<trogdor::updater::InstallOutcome, String>),
    UpdateRelaunched(Result<(), String>),
    FirePreviewStage(Option<usize>),
    FlameFullscreen(bool),
    FlameWind(fluid::Wind3D),
    MusicScrub(f32),
    MusicSeekCommit,
    MusicResetPosition,
    MusicTick,
    UsageTimeframe(trogdor::analytics::Timeframe),
    AccountTimeframe(trogdor::analytics::Timeframe),
    ViewProviderUsage(String),
    OllamaDiscovered(trogdor::ollama::OllamaCatalog),
    OllamaContextLoaded(String, Option<u64>),
    SelectHandoffOpenRouterModel(accounts::ModelChoice),
    SelectHandoffOllamaModel(String),
    HandoffCompactMode(bool),
    RefreshProvider(String),
    RefreshUsage(String),
    RefreshQuota(String),
    SaveRefresh,
    ResetRefresh,
    FireThreshold(usize, String),
    SaveFire,
    MenuBar(bool),
    BurninationSplash(bool),
    PreviewBurnination,
    DismissBurnination,
    DisableBurninationSplash,
    BurninationExpired(u64),
    CelebrationLevelChanged(trogdor::model::CelebrationLevel),
    DragonBreathHearth(bool),
    PreviewCelebration(celebrations::CelebrationKind),
    StatsTab(stats::StatsTab),
    DismissCelebration,
    CelebrationExpired(u64),
    MusicTrack(MusicTrack),
    MusicVolume(u8),
    CrewLoaded(u64, Result<trogdor::crew::Snapshot, String>),
    StandaloneUsage(u64, Result<trogdor::crew::Snapshot, String>),
    MonitorReady(Result<(), String>),
    UsageProvider(String),
    UsageAccount(String),
    UsageDetail(monitoring::Detail),
    UsageBurnViz(trogdor::model::TimeSeriesViz),
    UsageSeriesMode(trogdor::model::UsageSeriesMode),
    UsageModelsViz(trogdor::model::ModelMixViz),
    AccountUsageViz(trogdor::model::TimeSeriesViz),
    AccountModelsViz(trogdor::model::ModelMixViz),
    AccountDetailsViz(trogdor::model::AccountDetailsViz),
    CloudUsageViz(trogdor::model::TimeSeriesViz),
    Navigate(Page),
    Appearance(DesktopTheme),
    AppearanceSaved(Result<(), String>),
    AccountsPage(usize),
    EventsPage(usize),
    RoutingDecisions(bool),
    ReviewHandoff(String),
    Filter(String),
    Inspect(String),
    CloseInspector,
    CancelBudget,
    ResetRouting,
    Dismiss,
    CopyNotice,
    ChatInput(text_editor::Action),
    ChatTurnPage(usize),
    EditBudget(String),
    BudgetValue(String),
    SaveBudget,
    OpenSetup,
    ConfigureProviders,
    RoutingClients(bool),
    RuleClient(ClientKind),
    RuleSource(Provider),
    ProviderIncluded(Provider, bool),
    RuleTarget(Provider, bool),
    RuleConfirm(bool),
    ChatClient(ClientKind),
    ChatPreview,
    ChatPlanned(Result<trogdor::routing::RoutePlan, String>),
    CancelTransfer,
    Setup(setup::Message),
    OpenChat,
    ChatId(String),
    ChatWorkspace(String),
    ChatProvider(Provider),
    ChatSend,
    ChatReview,
    ChatRecover,
    ChatApprove,
    ChatCopy,
    ChatDone(Result<conversation::Turn, String>),
    ChatLoaded(Result<Option<conversation::Conversation>, String>),
    RescanSessions,
    SessionsScanned(u64, Vec<trogdor::harvest::LiveSession>),
    CliInstalledChecked([bool; 4], bool),
    SelectSession(usize),
    SelectHandoffDest(handoff::DestChoice),
    ToggleHandoffPreview,
    HandoffPreviewReady(
        u64,
        u64,
        String,
        String,
        Result<trogdor::harvest::HarvestedContext, String>,
    ),
    LaunchHandoff,
    HandoffLaunched(
        u64,
        Result<trogdor::handoff::LaunchOutcome, String>,
        Option<(trogdor::shim::ShimTool, Result<(), String>)>,
    ),
    CopyHandoff,
    CopyHandoffForMaestro,
    HandoffCopyReady(u64, u64, String, String, Result<String, String>),
    BuildSmartSummary,
    SmartSummaryReady(
        u64,
        u64,
        String,
        String,
        trogdor::handoff::SmartSummaryOutcome,
    ),
    OpenHandoffDefaults,
    HandoffPolicy(routing::HandoffPolicyAction),
    ClearHandoffStatus,
    BannerSwitch(String, trogdor::harvest::Harness, String),
    DismissLimitBanner(String),
    DismissReauthBanner(String),
    ReauthAccount(String),
    InspectReauthAccount(String),
    ToggleAdvancedRunner(bool),
    RefreshShimStatus,
    ShimStatusLoaded(
        u64,
        Option<(trogdor::shim::ShimSystemStatus, Option<std::ffi::OsString>)>,
    ),
    ShimInstall,
    ShimFixPath,
    ShimUninstall,
    ShimCopyPathSnippet,
    ShimCopyReloadSnippet,
    ShimCopyBypassSnippet,
    ShimSetDefaultNow(trogdor::shim::ShimTool, trogdor::shim::ToolDefault),
    ShimQueueDrain(trogdor::shim::ShimTool, trogdor::shim::ToolDefault),
    ShimPromptSwitch(Option<String>),
    ShimFlipNow(trogdor::shim::ShimTool),
    ShimCancelDrain(trogdor::shim::ShimTool),
    ShimClearDefault(trogdor::shim::ShimTool),
    ShimActionDone(
        Result<
            (
                String,
                trogdor::shim::ShimSystemStatus,
                Option<std::ffi::OsString>,
            ),
            String,
        >,
    ),
    MaestroStatusLoaded(u64, Result<trogdor::maestro::MaestroShimStatus, String>),
    MaestroConnect,
    MaestroDisconnect,
    MaestroActionDone(
        u64,
        Result<(String, trogdor::maestro::MaestroShimStatus), String>,
    ),
    Maestro(maestro_view::MaestroAction),
    UninstallPreview,
    UninstallPreviewLoaded(trogdor::setup_wizard::UninstallPlan),
    UninstallTogglePurgeDefaults(bool),
    UninstallConfirm,
    UninstallDone(Result<trogdor::setup_wizard::UninstallOutcome, String>),
    UninstallCancel,
    UninstallCopyReloadHint,
    ResetSystemPreview,
    ResetSystemPreviewLoaded(trogdor::setup_wizard::ResetSystemPlan),
    ResetSystemToggleExtraProfiles(bool),
    ResetSystemToggleExtraKeychain(bool),
    ResetSystemConfirm,
    ResetSystemDone(Result<trogdor::setup_wizard::ResetSystemOutcome, String>),
    ResetSystemCancel,
    ResetSystemCopyReloadHint,
    ShimDrainCommitted(
        trogdor::shim::ShimTool,
        Result<
            (
                String,
                trogdor::shim::ShimSystemStatus,
                Option<std::ffi::OsString>,
            ),
            String,
        >,
    ),
    OpenShimSettings,
    ToggleHandoffSetDefault(bool),
    Poll,
    Frame,
    Icon,
    MenuTick,
    TrayAction(menu::Action),
    TrayView(trogdor::model::StatusBarView),
    StatusBarDefault(trogdor::model::StatusBarView),
    TrayPage(usize),
    CloseTrayPanel,
    NextRoutes(u64, Result<menu::NextRoutes, String>),
    Loaded(u64, Result<Snapshot, String>),
    Finished(Result<String, String>),
    Refresh,
    Start,
    Stop,
    Threshold(String),
    Strategy(Strategy),
    Window(String),
    Save,
    Pause,
    Select(String),
    Toggle(String, bool),
    LaunchLogin(String),
    OpenNativeClaude(bool, String),
    LoginLaunched(Result<trogdor::onboarding::LoginLaunchOutcome, String>),
    VerifyAuth(String),
    AuthVerified(Result<trogdor::onboarding::AuthVerification, String>),
    WaitingAuthChecked(
        String,
        Result<trogdor::onboarding::AuthVerification, String>,
    ),
    Login(String),
    Launch(String),
    AccountLaunch(String, trogdor::account_launch::LaunchKind),
    AccountLaunched(Result<trogdor::account_launch::LaunchOutcome, String>),
    AddAccountToggle(bool),
    AddAccountProvider(Provider),
    AddAccountName(String),
    AddAccountBudget(String),
    AddAccountSubmit,
    AddAccountFinished(
        Result<
            (
                Provider,
                String,
                Result<trogdor::onboarding::LoginLaunchOutcome, String>,
            ),
            String,
        >,
    ),
    AddAccountLaunchLogin(String),
    AddAccountVerify(String),
    AddAccountCopyLogin(String),
    PrivateAccountsLoaded(u64, Result<Vec<Account>, String>),
    RemovedAccountsLoaded(Result<std::collections::BTreeSet<String>, String>),
    DefaultClaudeUuidLoaded(std::path::PathBuf, Option<String>),
    RoutingModal(routing::RoutingModalAction),
    RoutingPolicySaved(Result<(Policy, String), String>),
    PolicyRefreshed(Policy),
    Motion(bool),
    Event(iced::window::Id, iced::Event),
    Capture,
    LayoutChecked(Result<(), String>),
    Captured(iced::window::Screenshot),
}
type ScopedQuotaSnapshot = (trogdor::crew::Snapshot, accounts::QuotaRefreshScope);
type PoolQuotaPayload = (Option<ScopedQuotaSnapshot>, Option<ScopedQuotaSnapshot>);
const WAIT_AUTH_TIMEOUT: Duration = Duration::from_secs(5 * 60);

struct App {
    mode: RoutingMode,
    cached_os_home: Option<PathBuf>,
    cached_default_claude_uuid: Option<String>,
    usage_memo: std::sync::Mutex<monitoring::UsageMemoState>,
    last_menu_tick_key: Option<u64>,
    menu_tick_rebuilds: u64,
    crew_candidate: Option<trogdor::crew::Locations>,
    crew_availability: trogdor::crew::Availability,
    availability_polling: bool,
    routing_target: Option<RoutingMode>,
    mode_epoch: u64,
    monitor_starting: bool,
    music: MusicPreferences,
    music_status: music::PlaybackStatus,
    music_scrub_ms: Option<u64>,
    music_seek_seq: u64,
    fire: FirePreferences,
    fire_draft: [String; 4],
    fire_preview_stage: Option<usize>,
    flame_fullscreen: bool,
    flame_wind: fluid::Wind3D,
    settings_tab: settings::SettingsTab,
    refresh: refresh::Settings,
    standby_quota_secs: u64,
    auto_refresh_sessions: bool,
    refresh_provider: String,
    refresh_usage: String,
    refresh_quota: String,
    quota_polling: bool,
    quota_authorizing: Option<(bool, String)>,
    // Crew/native, then private. Keep a forced request until that inventory is available.
    quota_refresh_pending: [bool; 2],
    quota_reload_pending: bool,
    auto_standby_refresh_at: BTreeMap<trogdor::harvest::Harness, i64>,
    reset_tracker_cache: trogdor::resets::ResetTrackerCache,
    reset_tracker_polling: bool,
    native_quotas: Option<trogdor::crew::Snapshot>,
    private_quotas: Option<trogdor::crew::Snapshot>,
    activity_polled: Option<Instant>,
    menu_bar_enabled: bool,
    status_bar_view: trogdor::model::StatusBarView,
    burnination_splash: bool,
    celebration_level: trogdor::model::CelebrationLevel,
    milestone_records: trogdor::model::MilestoneRecords,
    stats_tab: stats::StatsTab,
    auto_check_updates: bool,
    update_channel: trogdor::updater::UpdateChannel,
    update_state: trogdor::updater::UpdateCheckState,
    update_generation: u64,
    update_offer: Option<trogdor::updater::UpdateInfo>,
    update_installable: bool,
    update_verified_path: Option<PathBuf>,
    burnination: burnination::Burnination,
    celebrations: celebrations::CelebrationState,
    milestones_seeded: bool,
    convection_armed: bool,
    plasma_armed: bool,
    pending_celebration: Option<(
        celebrations::CelebrationKind,
        celebrations::CelebrationPayload,
        Instant,
    )>,
    prior_exhausted_accounts: std::collections::BTreeSet<String>,
    prior_unhealthy_reauth_count: Option<usize>,
    prior_reset_credit_counts: BTreeMap<String, u32>,
    prior_cooldown_accounts: std::collections::BTreeSet<String>,
    tray_pulse_until: Option<Instant>,
    tray_pulse_step: Option<u8>,
    cached_live_burn: Option<f64>,
    player: Option<music::Player>,
    crew_locations: Option<trogdor::crew::Locations>,
    quota_collector: std::sync::Arc<tokio::sync::Mutex<trogdor::quota::Collector>>,
    crew_observer: std::sync::Arc<std::sync::Mutex<trogdor::crew::Observer>>,
    crew_snapshot: Option<trogdor::crew::Snapshot>,
    crew_inventory: Option<trogdor::crew::Snapshot>,
    private_inventory: Option<trogdor::crew::Snapshot>,
    private_accounts: Vec<Account>,
    private_observer: std::sync::Arc<std::sync::Mutex<trogdor::crew::Observer>>,
    inventory_polling: bool,
    inventory_refresh_pending: bool,
    openrouter: trogdor::openrouter::Overview,
    openrouter_models: accounts::ModelPicker,
    openrouter_activity: trogdor::openrouter::Activity,
    openrouter_polling: bool,
    openrouter_polled: Option<Instant>,
    account_tab: accounts::Detail,
    removal: Option<String>,
    show_removed: bool,
    removed_accounts: std::collections::BTreeSet<String>,
    model_filter: String,
    model_page: usize,
    usage_polling: bool,
    usage_refresh_pending: bool,
    embedded: Option<service::Embedded>,
    usage_provider: String,
    provider_selected: Option<String>,
    provider_page: usize,
    usage_account: String,
    usage_detail: monitoring::Detail,
    usage_timeframe: trogdor::analytics::Timeframe,
    account_timeframe: trogdor::analytics::Timeframe,
    account_timeframe_manual: bool,
    charts: trogdor::model::ChartPreferences,
    dock_heat: Option<(u8, DesktopTheme)>,
    main_window: iced::window::Id,
    tray_window: Option<iced::window::Id>,
    tray_view: trogdor::model::StatusBarView,
    tray_page: usize,
    capture_status_panel: bool,
    next_routes: Option<menu::NextRoutes>,
    routes_polling: bool,
    route_warning_keys: std::collections::BTreeSet<String>,
    page: Page,
    theme: DesktopTheme,
    preferences_saving: bool,
    preferences_dirty: bool,
    account_page: usize,
    event_page: usize,
    routing_decisions: bool,
    account_filter: String,
    inspected: Option<String>,
    budget_edit: Option<(String, String)>,
    setup: Option<setup::Setup>,
    setup_checked: bool,
    wordmark: iced::widget::image::Handle,
    chat_id: String,
    chat_workspace: String,
    chat_provider: Provider,
    chat_client: ClientKind,
    chat_plan: Option<trogdor::routing::RoutePlan>,
    client_controls: bool,
    rule_client: ClientKind,
    rule_source: Provider,
    chat_request: text_editor::Content,
    chat_saved: Option<conversation::Conversation>,
    chat_review: bool,
    chat_turn_page: usize,
    live_sessions: Vec<trogdor::harvest::LiveSession>,
    sessions_scanning: bool,
    sessions_scanned_once: bool,
    cli_installed: [bool; 4],
    ollama_cli_installed: bool,
    selected_session_idx: usize,
    selected_handoff_dest: Option<String>,
    handoff_openrouter_model: Option<accounts::ModelChoice>,
    handoff_ollama_model: Option<String>,
    handoff_compact_mode: bool,
    ollama: trogdor::ollama::OllamaCatalog,
    ollama_polling: bool,
    handoff_preview: Option<trogdor::harvest::HarvestedContext>,
    handoff_compacted: Option<trogdor::harvest::CompactedContext>,
    handoff_ai_summary: Option<(String, String, trogdor::handoff::SmartSummaryOutcome)>,
    handoff_summarizing: bool,
    handoff_gen: u64,
    handoff_preview_expanded: bool,
    handoff_busy: bool,
    handoff_status: Option<(bool, String)>,
    dismissed_limit_alerts: std::collections::BTreeSet<String>,
    dismissed_reauth_alerts: std::collections::BTreeSet<String>,
    /// Active CLI re-auth flow `(full_key, label, started_at_ms, last_probe_ms)` so Trogdor
    /// watches for completed sign-in and confirms once quota succeeds.
    reauth_watching: Option<(String, String, i64, i64)>,
    advanced_runner: bool,
    shim_status: Option<trogdor::shim::ShimSystemStatus>,
    shim_inherited_path: Option<std::ffi::OsString>,
    shim_generation: u64,
    shim_loading: bool,
    shim_busy: bool,
    shim_error: Option<String>,
    shim_path_copied: bool,
    shim_reload_copied: bool,
    shim_bypass_copied: bool,
    pending_drains:
        std::collections::BTreeMap<trogdor::shim::ShimTool, trogdor::shim::PendingDrain>,
    shim_confirm_account: Option<String>,
    maestro_status: Option<trogdor::maestro::MaestroShimStatus>,
    maestro_generation: u64,
    maestro_loading: bool,
    maestro_busy: bool,
    maestro_connecting: bool,
    maestro_error: Option<String>,
    maestro_switch_error_sticky: bool,
    maestro_fleet: Option<trogdor::maestro::MaestroFleetSnapshot>,
    maestro_fleet_loading: bool,
    maestro_fleet_polled: Option<Instant>,
    maestro_pending_switches: BTreeMap<String, trogdor::maestro::PendingMaestroSwitch>,
    maestro_failed_switches: BTreeMap<String, String>,
    maestro_switch_history: Vec<trogdor::maestro::MaestroSwitchHistoryEntry>,
    maestro_switch_busy: std::collections::BTreeSet<String>,
    maestro_auto_switch_enabled: bool,
    maestro_filter: maestro_view::MaestroFilter,
    maestro_provider_filter: String,
    maestro_search: String,
    maestro_sub_tab: maestro_view::MaestroSubTab,
    maestro_page: usize,
    maestro_switch_picker_agent: Option<String>,
    maestro_confirm_cross_switch: Option<(String, trogdor::maestro::PendingMaestroSwitch)>,
    uninstall_plan: Option<trogdor::setup_wizard::UninstallPlan>,
    uninstall_outcome: Option<trogdor::setup_wizard::UninstallOutcome>,
    uninstall_purge_defaults: bool,
    uninstall_busy: bool,
    uninstall_error: Option<String>,
    uninstall_reload_copied: bool,
    reset_plan: Option<trogdor::setup_wizard::ResetSystemPlan>,
    reset_outcome: Option<trogdor::setup_wizard::ResetSystemOutcome>,
    reset_remove_extra_profiles: bool,
    reset_remove_extra_keychain: bool,
    reset_busy: bool,
    reset_error: Option<String>,
    reset_reload_copied: bool,
    handoff_set_system_default: bool,
    account_launching: bool,
    add_account_open: bool,
    add_account_provider: Provider,
    add_account_name: String,
    add_account_budget: String,
    add_account_busy: bool,
    add_account_error: Option<String>,
    add_account_status: Option<String>,
    add_account_created: Option<(Provider, String)>,
    pub(crate) waiting_auth: Option<(String, Instant)>,
    waiting_auth_polling: bool,
    pub(crate) private_auth_details: BTreeMap<String, trogdor::onboarding::AuthVerification>,
    private_accounts_polling: bool,
    private_accounts_gen: u64,
    policy: Policy,
    policies_tab: routing::PoliciesTab,
    handoff_draft: HandoffPolicy,
    handoff_draft_dirty: bool,
    routing_modal: Option<routing::RoutingModal>,
    store: Store,
    snapshot: Option<Snapshot>,
    error: Option<String>,
    notice: Option<String>,
    busy: bool,
    pending: Option<Pending>,
    polling: bool,
    threshold: String,
    strategy: Strategy,
    window: String,
    policy_edited: bool,
    motion: bool,
    focused: bool,
    started: Instant,
    elapsed: f32,
    args: Args,
}
enum Pending {
    ChatUpdate,
    Recovery,
    Budget,
    Save,
    RemoveAccount(String),
    RestoreAccount(String),
}
fn parse_capture_wind(raw: Option<&str>) -> fluid::Wind3D {
    match raw.map(str::to_ascii_lowercase).as_deref() {
        Some("left") => fluid::Wind3D::from_direction(270.0, 0.0, 0.55),
        Some("right") => fluid::Wind3D::from_direction(90.0, 0.0, 0.55),
        Some("toward") => fluid::Wind3D::from_direction(0.0, 0.0, 0.65),
        Some("away") => fluid::Wind3D::from_direction(180.0, 0.0, 0.65),
        Some("nw-down") => fluid::Wind3D::from_direction(315.0, 25.0, 0.55),
        Some("se-up") => fluid::Wind3D::from_direction(135.0, -25.0, 0.55),
        _ => fluid::Wind3D::CALM,
    }
}

fn main_window_settings(args: &Args) -> iced::window::Settings {
    let hidden = args.capture.is_some();
    let status_capture = matches!(args.capture_view, Some(CaptureView::StatusPanel));
    let size = if status_capture {
        iced::Size::new(480., 680.)
    } else if hidden {
        iced::Size::new(args.capture_width as f32, args.capture_height as f32)
    } else {
        iced::Size::new(1100., 720.)
    };
    iced::window::Settings {
        size,
        min_size: Some(if status_capture {
            iced::Size::new(480., 680.)
        } else {
            iced::Size::new(980., 640.)
        }),
        visible: !hidden,
        exit_on_close_request: false,
        icon: iced::window::icon::from_rgba(
            icon::pixels(0., 0., DesktopTheme::Graphite),
            icon::ICON_SIZE,
            icon::ICON_SIZE,
        )
        .ok(),
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "dev.trogdor.Trogdor".into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn tray_panel_settings() -> iced::window::Settings {
    iced::window::Settings {
        size: iced::Size::new(480., 680.),
        resizable: false,
        decorations: false,
        level: iced::window::Level::AlwaysOnTop,
        exit_on_close_request: false,
        icon: iced::window::icon::from_rgba(
            icon::pixels(0., 0., DesktopTheme::Graphite),
            icon::ICON_SIZE,
            icon::ICON_SIZE,
        )
        .ok(),
        #[cfg(target_os = "windows")]
        platform_specific: iced::window::settings::PlatformSpecific {
            skip_taskbar: true,
            // CornerPreference lives in the Windows platform module; settings does not re-export it.
            corner_preference: iced::window::settings::platform::CornerPreference::Round,
            ..Default::default()
        },
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "dev.trogdor.Trogdor".into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

const HOMESTAR_URL: &str = "https://homestarrunner.com";

fn validate_opener_url(url: &str) -> Result<(), String> {
    if url.len() > 2048
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err("That link is not allowed.".into());
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "That link is not allowed.".to_string())?;
    let host = parsed.host_str().unwrap_or("");
    if parsed.scheme() != "https"
        || !matches!(
            host,
            "github.com"
                | "homestarrunner.com"
                | "antigravityreset.com"
                | "codex-reset.com"
                | "claude-resets.com"
                | "costgoat.com"
        )
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("That link is not allowed.".into());
    }
    Ok(())
}

/// Launch a fixed allowlisted HTTPS URL via the OS opener. No shell.
fn open_allowlisted_https(url: &str) -> Result<(), String> {
    validate_opener_url(url)?;
    spawn_opener(url)
}

fn open_homestar_website() -> Result<(), String> {
    open_allowlisted_https(HOMESTAR_URL)
}

fn spawn_opener(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("/usr/bin/open");
        trogdor::profiles::scrub_environment(&mut cmd);
        let mut child = cmd
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let bin = trogdor::profiles::executable_named("xdg-open").map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(bin);
        trogdor::profiles::scrub_environment(&mut cmd);
        let mut child = cmd
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let op: Vec<u16> = std::ffi::OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let url: Vec<u16> = std::ffi::OsStr::new(url)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let code = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            ) as isize
        };
        if code > 32 {
            Ok(())
        } else {
            Err(format!("ShellExecuteW failed ({code})"))
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Err("Opening external URLs is not supported on this platform.".into())
    }
}

fn one_line_update(message: &str) -> String {
    let clean = trogdor::updater::sanitize_release_notes(message);
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return "Update check failed.".to_string();
    }
    if clean.len() <= 240 {
        return clean;
    }
    let mut end = 240;
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &clean[..end])
}

fn verified_archive_notice(path: &std::path::Path) -> String {
    match path.to_str() {
        Some(text)
            if text.len() <= 512 && !text.chars().any(|c| c.is_control()) && !text.is_empty() =>
        {
            format!("Verified archive saved to {text}")
        }
        _ => "Verified archive saved in the Trogdor data directory.".into(),
    }
}

pub(crate) fn parse_optional_daily_budget(raw: &str) -> Result<Option<u64>, String> {
    let trimmed = raw.trim().replace([',', '_'], "");
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = trimmed
        .parse::<u64>()
        .map_err(|_| "Daily token budget must be a whole number.".to_string())?;
    if parsed == 0 || parsed > 1_000_000_000_000 {
        return Err("Daily token budget must be between 1 and 1,000,000,000,000.".into());
    }
    Ok(Some(parsed))
}

fn theme_cli_value(theme: DesktopTheme) -> &'static str {
    match theme {
        DesktopTheme::Graphite => "graphite",
        DesktopTheme::Paper => "paper",
        DesktopTheme::Midnight => "midnight",
        DesktopTheme::DreSynth => "dre-synth",
        DesktopTheme::Pedurple => "pedurple",
    }
}

fn relaunch_arg_list(args: &Args) -> Vec<std::ffi::OsString> {
    let mut out = vec![std::ffi::OsString::from("--wait-for-desktop-lock")];
    if let Some(dir) = &args.data_dir {
        out.push(std::ffi::OsString::from("--data-dir"));
        out.push(dir.as_os_str().to_os_string());
    }
    if args.standalone {
        out.push(std::ffi::OsString::from("--standalone"));
    }
    if let Some(dir) = &args.crew_dir {
        out.push(std::ffi::OsString::from("--crew-dir"));
        out.push(dir.as_os_str().to_os_string());
    }
    if let Some(theme) = args.theme {
        out.push(std::ffi::OsString::from("--theme"));
        out.push(std::ffi::OsString::from(theme_cli_value(theme)));
    }
    out
}

fn main() -> anyhow::Result<()> {
    let mut args = Args::parse();
    if let Some(command) = args.command.take() {
        let rt = tokio::runtime::Runtime::new()?;
        let code = rt.block_on(trogdor::cli::run_exit_code(trogdor::cli::Cli {
            data_dir: args.data_dir,
            standalone: args.standalone,
            command,
        }));
        std::process::exit(i32::from(code));
    }
    let root = args
        .data_dir
        .clone()
        .map(Ok)
        .unwrap_or_else(profiles::default_data_dir)?;
    let store = Store::open(root)?;
    if args.demo {
        service::seed_demo(&store)?;
    }
    args.demo = store.is_demo()?;
    let hidden = args.capture.is_some();
    let _instance = if hidden {
        None
    } else {
        Some(service::desktop_lock_with_wait(
            &store,
            if args.wait_for_desktop_lock {
                Duration::from_secs(30)
            } else {
                Duration::ZERO
            },
        )?)
    };
    #[cfg(target_os = "macos")]
    if hidden {
        icon::prepare_capture();
    }
    iced::daemon(
        move || App::new(store.clone(), args.clone()),
        App::update,
        App::window_view,
    )
    .title(App::window_title)
    .settings(iced::Settings {
        default_text_size: 14.into(),
        ..Default::default()
    })
    .theme(|app: &App, _| appearance::theme(app.theme))
    .subscription(App::subscription)
    .run()?;
    menu::shutdown();
    Ok(())
}

impl App {
    fn window_title(&self, id: iced::window::Id) -> String {
        if self.tray_window == Some(id) || self.capture_status_panel {
            "Trogdor · Status".into()
        } else {
            "Trogdor · Account control".into()
        }
    }
    fn window_view(&self, id: iced::window::Id) -> Element<'_, Message> {
        if self.tray_window == Some(id) || self.capture_status_panel {
            self.status_panel_view()
        } else {
            self.view()
        }
    }
    fn toggle_tray_panel(&mut self) -> Task<Message> {
        if let Some(id) = self.tray_window.take() {
            return iced::window::close(id);
        }
        self.tray_view = self.status_bar_view;
        self.tray_page = 0;
        let (id, open) = iced::window::open(tray_panel_settings());
        self.tray_window = Some(id);
        Task::batch([open.discard(), iced::window::gain_focus(id)])
    }
    fn close_tray_panel(&mut self) -> Task<Message> {
        if let Some(id) = self.tray_window.take() {
            iced::window::close(id)
        } else {
            Task::none()
        }
    }
    fn new(store: Store, mut args: Args) -> (Self, Task<Message>) {
        if (args.capture_update_available || args.capture_update_no_release)
            && args.capture_view.is_none()
        {
            args.capture_view = Some(CaptureView::SettingsAbout);
        }
        let capture = args.capture.is_some();
        let capture_status_panel = matches!(args.capture_view, Some(CaptureView::StatusPanel));
        let (main_window, open_window) = iced::window::open(main_window_settings(&args));
        let (preferences, mut preference_error) = match store.desktop_preferences() {
            Ok(p) => (p, None),
            Err(_) => {
                // A missing key migrates to on. An unreadable value must not.
                (
                    DesktopPreferences {
                        auto_check_updates: false,
                        ..DesktopPreferences::default()
                    },
                    Some(
                        "Appearance could not be loaded. Choose a theme to save fresh preferences."
                            .into(),
                    ),
                )
            }
        };
        let crew_candidate = if !args.demo {
            trogdor::crew::Locations::system().ok().map(|mut l| {
                if let Some(config) = &args.crew_dir {
                    l = trogdor::crew::Locations::new(l.home, config.clone());
                }
                l
            })
        } else {
            None
        };
        let crew_candidate = if let Some(home) = &args.capture_home {
            Some(trogdor::crew::Locations::new(
                home.clone(),
                args.crew_dir
                    .clone()
                    .unwrap_or_else(|| home.join(".config/crew")),
            ))
        } else {
            crew_candidate
        };
        let cached_os_home = args
            .capture_home
            .clone()
            .or_else(trogdor::shim::os_home_dir)
            .map(|h| trogdor::handoff::precanonicalize_safe_path_blocking(&h));
        let crew_candidate = crew_candidate.map(|mut l| {
            l.home = trogdor::handoff::precanonicalize_safe_path_blocking(&l.home);
            l
        });
        let crew_availability = trogdor::crew::Availability {
            detected: crew_candidate.as_ref().is_some_and(|l| l.detected()),
            running: None,
        };
        let saved_mode = store.routing_mode().unwrap_or_else(|_| {
            preference_error = Some(
                "Saved routing mode could not be read. Choose an engine in Routing or Settings."
                    .into(),
            );
            // Invalid preferences must not unexpectedly start independent routing.
            Some(RoutingMode::Crew)
        });
        let launch_check = preferences.background_update_check(args.demo, capture);
        let mode = routing::initial_mode(
            args.standalone || args.demo,
            args.crew_dir.is_some(),
            saved_mode,
            crew_availability.detected,
        );
        let crew_locations = (mode == RoutingMode::Crew)
            .then(|| crew_candidate.clone())
            .flatten();
        let embedded = None;
        let mut collector = trogdor::quota::Collector::default();
        if !args.demo
            && !capture
            && let Ok(persisted) = store.load_quota_cache()
        {
            collector.load_persisted(persisted);
        }
        let initial_policy = store.policy().unwrap_or_default();
        let initial_handoff = initial_policy.handoff.clone();
        let reset_tracker_cache = if args.demo || capture {
            trogdor::resets::demo_cache(now_ms())
        } else {
            store.load_reset_tracker_cache().unwrap_or_default()
        };
        let mut app = Self {
            mode,
            cached_os_home,
            cached_default_claude_uuid: None,
            usage_memo: Default::default(),
            last_menu_tick_key: None,
            menu_tick_rebuilds: 0,
            crew_candidate,
            crew_availability,
            availability_polling: false,
            routing_target: None,
            mode_epoch: 0,
            monitor_starting: !capture && !args.demo,
            music: preferences.music,
            music_status: music::PlaybackStatus {
                playing: false,
                track: preferences.music.track,
                pos_ms: 0,
                duration_ms: music::track_duration(preferences.music.track).as_millis() as u64,
                applied_seek_seq: 0,
            },
            music_scrub_ms: None,
            music_seek_seq: 0,
            fire: preferences.fire,
            fire_draft: preferences.fire.thresholds.map(|n| n.to_string()),
            fire_preview_stage: args.capture_fire_stage.filter(|&i| i < 4),
            flame_fullscreen: args.capture_flame_fullscreen,
            flame_wind: parse_capture_wind(args.capture_wind.as_deref()),
            settings_tab: if args.capture_refresh_provider.is_some() {
                settings::SettingsTab::Refresh
            } else if matches!(
                args.capture_view,
                Some(CaptureView::SettingsShims | CaptureView::SettingsUninstall)
            ) {
                settings::SettingsTab::Shims
            } else if matches!(args.capture_view, Some(CaptureView::SettingsAbout)) {
                settings::SettingsTab::About
            } else if matches!(args.capture_view, Some(CaptureView::SettingsMusic)) {
                settings::SettingsTab::Music
            } else {
                settings::SettingsTab::Appearance
            },
            refresh_provider: "claude".into(),
            refresh_usage: preferences.refresh.get("claude").usage_secs.to_string(),
            refresh_quota: preferences.refresh.get("claude").quota_secs.to_string(),
            refresh: preferences.refresh.clone(),
            standby_quota_secs: preferences.standby_quota_secs,
            auto_refresh_sessions: preferences.auto_refresh_sessions,
            quota_polling: false,
            quota_authorizing: None,
            quota_refresh_pending: [true; 2],
            quota_reload_pending: false,
            auto_standby_refresh_at: BTreeMap::new(),
            reset_tracker_cache,
            reset_tracker_polling: false,
            native_quotas: None,
            private_quotas: None,
            activity_polled: None,
            menu_bar_enabled: preferences.menu_bar,
            status_bar_view: preferences.status_bar_view,
            burnination_splash: preferences.burnination_splash,
            celebration_level: preferences.celebration_level,
            milestone_records: preferences.milestone_records,
            stats_tab: stats::StatsTab::Overview,
            auto_check_updates: preferences.auto_check_updates,
            update_channel: preferences.update_channel,
            update_state: trogdor::updater::UpdateCheckState::Idle,
            update_generation: 0,
            update_offer: None,
            update_installable: false,
            update_verified_path: None,
            burnination: burnination::Burnination::new(Instant::now()),
            celebrations: celebrations::CelebrationState::new(Instant::now()),
            milestones_seeded: false,
            convection_armed: false,
            plasma_armed: false,
            pending_celebration: None,
            prior_exhausted_accounts: Default::default(),
            prior_unhealthy_reauth_count: None,
            prior_reset_credit_counts: BTreeMap::new(),
            prior_cooldown_accounts: Default::default(),
            tray_pulse_until: None,
            tray_pulse_step: None,
            cached_live_burn: None,
            player: if capture {
                None
            } else {
                music::Player::new().ok()
            },
            crew_locations,
            crew_observer: Default::default(),
            quota_collector: std::sync::Arc::new(tokio::sync::Mutex::new(collector)),
            crew_snapshot: None,
            crew_inventory: None,
            private_inventory: None,
            private_accounts: store.accounts().unwrap_or_default(),
            private_observer: Default::default(),
            inventory_polling: false,
            inventory_refresh_pending: false,
            openrouter: args
                .capture_openrouter
                .as_ref()
                .and_then(|p| trogdor::profiles::read_bounded(p, 8 * 1024 * 1024).ok())
                .and_then(|b| serde_json::from_slice(&b).ok())
                .unwrap_or_default(),
            openrouter_activity: Default::default(),
            openrouter_models: Default::default(),
            openrouter_polling: false,
            openrouter_polled: None,
            removal: None,
            show_removed: false,
            removed_accounts: store.removed_accounts().unwrap_or_default(),
            account_tab: args.capture_account_detail.unwrap_or(
                if args.capture_account.as_deref() == Some("openrouter") {
                    accounts::Detail::Models
                } else {
                    accounts::Detail::Limits
                },
            ),
            model_filter: String::new(),
            model_page: 0,
            usage_polling: false,
            usage_refresh_pending: false,
            embedded,
            usage_provider: "All providers".into(),
            provider_selected: args.capture_provider.clone(),
            provider_page: args.capture_provider_page.unwrap_or(0),
            usage_account: "All accounts".into(),
            usage_detail: monitoring::Detail::Usage,
            usage_timeframe: match args.capture_timeframe.as_deref() {
                Some("24h") => trogdor::analytics::Timeframe::Hours24,
                Some("7d") => trogdor::analytics::Timeframe::Days7,
                Some("30d") => trogdor::analytics::Timeframe::Days30,
                Some("90d") => trogdor::analytics::Timeframe::Days90,
                Some("1y") => trogdor::analytics::Timeframe::Year1,
                _ => trogdor::analytics::Timeframe::Hour1,
            },
            account_timeframe: match args.capture_timeframe.as_deref() {
                Some("24h") => trogdor::analytics::Timeframe::Hours24,
                Some("7d") => trogdor::analytics::Timeframe::Days7,
                Some("30d") => trogdor::analytics::Timeframe::Days30,
                Some("90d") => trogdor::analytics::Timeframe::Days90,
                Some("1y") => trogdor::analytics::Timeframe::Year1,
                _ => trogdor::analytics::Timeframe::Hour1,
            },
            account_timeframe_manual: args.capture_timeframe.is_some(),
            charts: {
                let mut ch = preferences.charts;
                if let Some(v) = args.capture_viz.as_deref() {
                    match v {
                        "bars" => {
                            ch.usage_burn = trogdor::model::TimeSeriesViz::Bars;
                            ch.account_usage = trogdor::model::TimeSeriesViz::Bars;
                            ch.cloud_usage = trogdor::model::TimeSeriesViz::Bars;
                            ch.usage_models = trogdor::model::ModelMixViz::Bars;
                            ch.account_models = trogdor::model::ModelMixViz::Bars;
                            ch.account_details = trogdor::model::AccountDetailsViz::Bars;
                        }
                        "area" => {
                            ch.usage_burn = trogdor::model::TimeSeriesViz::Area;
                            ch.account_usage = trogdor::model::TimeSeriesViz::Area;
                            ch.cloud_usage = trogdor::model::TimeSeriesViz::Area;
                        }
                        "lollipop" => {
                            ch.usage_burn = trogdor::model::TimeSeriesViz::Lollipop;
                            ch.account_usage = trogdor::model::TimeSeriesViz::Lollipop;
                            ch.cloud_usage = trogdor::model::TimeSeriesViz::Lollipop;
                        }
                        "donut" => {
                            ch.usage_models = trogdor::model::ModelMixViz::Donut;
                            ch.account_models = trogdor::model::ModelMixViz::Donut;
                        }
                        "share" => {
                            ch.usage_models = trogdor::model::ModelMixViz::Share;
                            ch.account_models = trogdor::model::ModelMixViz::Share;
                        }
                        "gauges" => {
                            ch.account_details = trogdor::model::AccountDetailsViz::Gauges;
                        }
                        "breakdown" => {
                            ch.account_details = trogdor::model::AccountDetailsViz::Breakdown;
                        }
                        _ => {}
                    }
                }
                if let Some(mode) = args.capture_series_mode.as_deref() {
                    match mode.to_ascii_lowercase().as_str() {
                        "actual" => {
                            ch.usage_series_mode = trogdor::model::UsageSeriesMode::Actual;
                        }
                        "rolling" | "rolling-avg" => {
                            ch.usage_series_mode = trogdor::model::UsageSeriesMode::RollingAvg;
                        }
                        _ => {}
                    }
                }
                ch
            },
            dock_heat: None,
            main_window,
            tray_window: None,
            tray_view: args
                .capture_status_view
                .as_deref()
                .and_then(trogdor::model::StatusBarView::parse)
                .unwrap_or(preferences.status_bar_view),
            tray_page: 0,
            capture_status_panel,
            next_routes: None,
            routes_polling: false,
            route_warning_keys: Default::default(),
            page: if args.capture_flame_fullscreen {
                Page::Usage
            } else {
                Page::Accounts
            },
            theme: args.theme.unwrap_or(preferences.theme),
            preferences_saving: false,
            preferences_dirty: false,
            account_page: args.capture_account_page.unwrap_or(0),
            event_page: 0,
            routing_decisions: false,
            account_filter: String::new(),
            inspected: None,
            budget_edit: None,
            setup: None,
            setup_checked: false,
            wordmark: icon::mark(),
            chat_provider: Provider::Codex,
            chat_client: ClientKind::Trogdor,
            chat_plan: None,
            client_controls: args.capture_client_policy,
            rule_client: ClientKind::Trogdor,
            rule_source: Provider::Claude,
            chat_id: "work".into(),
            chat_workspace: std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            chat_request: text_editor::Content::new(),
            chat_saved: None,
            chat_review: false,
            chat_turn_page: 0,
            live_sessions: Vec::new(),
            sessions_scanning: false,
            sessions_scanned_once: false,
            cli_installed: [false; 4],
            ollama_cli_installed: false,
            selected_session_idx: 0,
            selected_handoff_dest: args.capture_handoff_dest.clone(),
            handoff_openrouter_model: None,
            handoff_ollama_model: None,
            handoff_compact_mode: initial_handoff.context_mode == HandoffContextMode::SmartSummary,
            ollama: Default::default(),
            ollama_polling: false,
            handoff_preview: None,
            handoff_compacted: None,
            handoff_ai_summary: None,
            handoff_summarizing: false,
            handoff_gen: 0,
            handoff_preview_expanded: initial_handoff.expand_preview,
            handoff_busy: false,
            handoff_status: None,
            dismissed_limit_alerts: Default::default(),
            dismissed_reauth_alerts: Default::default(),
            reauth_watching: None,
            advanced_runner: false,
            shim_status: None,
            shim_inherited_path: None,
            shim_generation: 0,
            shim_loading: false,
            shim_busy: false,
            shim_error: None,
            shim_path_copied: false,
            shim_reload_copied: false,
            shim_bypass_copied: false,
            pending_drains: Default::default(),
            shim_confirm_account: None,
            maestro_status: None,
            maestro_generation: 0,
            maestro_loading: false,
            maestro_busy: false,
            maestro_connecting: false,
            maestro_error: None,
            maestro_switch_error_sticky: false,
            maestro_fleet: None,
            maestro_fleet_loading: false,
            maestro_fleet_polled: None,
            maestro_pending_switches: BTreeMap::new(),
            maestro_failed_switches: BTreeMap::new(),
            maestro_switch_history: Vec::new(),
            maestro_switch_busy: std::collections::BTreeSet::new(),
            maestro_auto_switch_enabled: true,
            maestro_filter: maestro_view::MaestroFilter::All,
            maestro_provider_filter: "All providers".into(),
            maestro_search: String::new(),
            maestro_sub_tab: maestro_view::MaestroSubTab::Agents,
            maestro_page: 0,
            maestro_switch_picker_agent: None,
            maestro_confirm_cross_switch: None,
            uninstall_plan: None,
            uninstall_outcome: None,
            uninstall_purge_defaults: false,
            uninstall_busy: false,
            uninstall_error: None,
            uninstall_reload_copied: false,
            reset_plan: None,
            reset_outcome: None,
            reset_remove_extra_profiles: true,
            reset_remove_extra_keychain: true,
            reset_busy: false,
            reset_error: None,
            reset_reload_copied: false,
            handoff_set_system_default: initial_handoff.update_system_default,
            account_launching: false,
            add_account_open: args.capture_add_account,
            add_account_provider: Provider::Claude,
            add_account_name: String::new(),
            add_account_budget: String::new(),
            add_account_busy: false,
            add_account_error: None,
            add_account_status: None,
            add_account_created: None,
            waiting_auth: None,
            waiting_auth_polling: false,
            private_auth_details: BTreeMap::new(),
            private_accounts_polling: false,
            private_accounts_gen: 0,
            policy: initial_policy,
            policies_tab: routing::PoliciesTab::Rules,
            handoff_draft: initial_handoff,
            handoff_draft_dirty: false,
            routing_modal: None,
            store,
            snapshot: None,
            error: preference_error,
            notice: None,
            busy: false,
            pending: None,
            polling: false,
            threshold: "90".into(),
            strategy: Strategy::FillThenSwitch,
            window: "All windows".into(),
            policy_edited: false,
            motion: preferences.motion,
            focused: true,
            started: Instant::now(),
            elapsed: 2.5,
            args,
        };

        app.update_installable = trogdor::updater::in_place_install_target().is_some();
        if app.args.capture_update_available {
            let info = trogdor::updater::capture_available_fixture();
            app.update_offer = Some(info.clone());
            app.update_state = trogdor::updater::UpdateCheckState::Available(Box::new(info));
        } else if app.args.capture_update_no_release {
            app.update_state = trogdor::updater::UpdateCheckState::NoPublishedRelease;
        } else if app.args.capture.is_some() {
            app.update_state = trogdor::updater::UpdateCheckState::UpToDate;
        }
        if let Some(provider) = app.args.capture_refresh_provider.clone() {
            app.edit_refresh_provider(provider);
        }
        if app.args.capture_rotation_modal.is_some() || app.args.capture_handoff_modal {
            app.page = Page::Routing;
            if app.policy.multi_provider_policies.is_empty() {
                app.policy
                    .multi_provider_policies
                    .push(MultiProviderPolicy {
                        id: "full-cascade".into(),
                        name: "AGY → Claude → Codex → Grok".into(),
                        stages: vec![
                            ProviderStage {
                                provider: RoutingProvider::Antigravity,
                                exhaustion: ExhaustionRule::AllAccounts,
                            },
                            ProviderStage {
                                provider: RoutingProvider::Claude,
                                exhaustion: ExhaustionRule::MaxAccounts(2),
                            },
                            ProviderStage {
                                provider: RoutingProvider::Codex,
                                exhaustion: ExhaustionRule::AllAccounts,
                            },
                            ProviderStage {
                                provider: RoutingProvider::Grok,
                                exhaustion: ExhaustionRule::AllAccounts,
                            },
                        ],
                        require_confirmation: true,
                        fallback: ExhaustionFallback::None,
                    });
                let mut agy = app.policy.provider_policy(RoutingProvider::Antigravity);
                agy.handoff = HandoffScope::MultiProvider {
                    policy_id: "full-cascade".into(),
                };
                app.policy
                    .provider_policies
                    .insert(RoutingProvider::Antigravity, agy);
            }
            if let Some(provider) = app.args.capture_rotation_modal {
                app.open_rotation_modal(provider);
            } else if app.args.capture_handoff_modal {
                app.open_handoff_chain_modal(Some(RoutingProvider::Antigravity));
            }
        }
        app.openrouter_models.refresh(&app.openrouter.models);
        app.select_capture_model();
        if let Some(player) = &app.player {
            player.update(app.music);
        }
        let load = app.load(false);
        let routes = app.load_routes();
        let capture = if capture {
            Task::perform(
                async {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                },
                |_| Message::Capture,
            )
        } else {
            Task::none()
        };
        let monitor = if app.args.capture.is_none() && !app.args.demo {
            let store = app.store.clone();
            Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        if store.snapshot(now_ms())?.service_running() {
                            service::stop(&store)?;
                        }
                        Ok::<_, anyhow::Error>(())
                    })
                    .await
                    .map_err(|_| "Monitor migration could not finish.".to_string())?
                    .map_err(|e| e.to_string())
                },
                Message::MonitorReady,
            )
        } else {
            Task::none()
        };
        let availability = app.check_crew();
        let inventory = app.load_inventory(false);
        let private_usage = if app.routing_mode() == RoutingMode::Standalone {
            app.initial_private_usage(false)
        } else {
            Task::none()
        };
        let cloud = app.load_openrouter(false);
        let cli_probe = if app.args.capture.is_none() {
            app.probe_cli_installs()
        } else {
            Task::none()
        };
        let shim_load = if app.args.capture.is_some() {
            if app.args.capture_shim_needs_path {
                app.shim_status = Some(Self::capture_shim_needs_path_fixture());
            } else if app.args.capture_shim_configured {
                let mut configured = Self::capture_shim_needs_path_fixture();
                configured.master = trogdor::shim::MasterShimState::ShellConfigured;
                configured.path_diagnostic = Some("Shell PATH is configured. This app inherited a different PATH. Reload older terminal tabs; check routing there with 'trogdor shims status'.".into());
                app.shim_status = Some(configured);
            } else if app.args.capture_shim_active {
                let mut active = Self::capture_shim_needs_path_fixture();
                active.master = trogdor::shim::MasterShimState::Active;
                active.path_diagnostic = None;
                for t in &mut active.tools {
                    t.path_state = trogdor::shim::PathResolutionState::Shimmed;
                    if t.real_binary.is_none() {
                        t.real_binary = Some(PathBuf::from(format!(
                            "/opt/homebrew/bin/{}",
                            t.tool.binary_name()
                        )));
                    }
                }
                app.shim_status = Some(active);
            } else if let Some(home) = app.shim_home() {
                app.shim_status = Some(trogdor::shim::inspect_status(
                    &app.store.root,
                    &home,
                    std::env::var_os("PATH").as_deref(),
                ));
            }
            Task::none()
        } else {
            app.load_shim_status()
        };
        // Capture never reads Maestro's data directory. `--capture-maestro` only
        // selects an in-memory pill. Live loads stay off the UI thread.
        let maestro_load = if app.args.capture.is_some() {
            app.maestro_status = Some(Self::capture_maestro_fixture(app.args.capture_maestro));
            if matches!(app.args.capture_view, Some(CaptureView::Maestro)) {
                let (fleet, history) = maestro_view::demo_maestro_fleet(now_ms());
                app.maestro_fleet = Some(fleet);
                app.maestro_switch_history = history;
            }
            Task::none()
        } else if app.args.demo {
            app.maestro_status = Some(Self::capture_maestro_fixture(Some(
                CaptureMaestro::Connected,
            )));
            let (fleet, history) = maestro_view::demo_maestro_fleet(now_ms());
            app.maestro_fleet = Some(fleet);
            app.maestro_switch_history = history;
            Task::none()
        } else {
            app.load_maestro_status()
        };
        let switch = app
            .args
            .capture_routing_switch
            .map_or_else(Task::none, |mode| {
                Task::done(Message::UseCrewRouting(mode == RoutingMode::Crew))
            });
        if matches!(app.args.capture_view, Some(CaptureView::SettingsUninstall)) {
            app.uninstall_plan = Some(Self::capture_uninstall_plan_fixture());
        }
        let auto_setup_task = if app.routing_mode() == RoutingMode::Standalone
            && trogdor::setup_wizard::should_auto_launch_wizard(
                &app.store,
                app.args.demo,
                app.args.capture.is_some(),
            ) {
            let mut setup = setup::Setup::new(Some(&app.policy));
            setup.auto_launched = true;
            let scan = setup
                .update(setup::Message::Scan, &app.store)
                .map(Message::Setup);
            app.setup = Some(setup);
            scan
        } else {
            Task::none()
        };
        let update_check = if launch_check {
            app.start_update_check()
        } else {
            Task::none()
        };
        let reset_trackers = app.refresh_reset_trackers(false);
        (
            app,
            Task::batch([
                open_window.discard(),
                load,
                capture,
                monitor,
                availability,
                switch,
                inventory,
                cloud,
                private_usage,
                routes,
                cli_probe,
                shim_load,
                maestro_load,
                auto_setup_task,
                update_check,
                reset_trackers,
            ]),
        )
    }
    fn invalidate_handoff_caches(&mut self) {
        self.handoff_gen = self.handoff_gen.wrapping_add(1);
        self.handoff_preview = None;
        self.handoff_compacted = None;
        self.handoff_ai_summary = None;
        self.handoff_summarizing = false;
    }

    fn apply_policy_update(&mut self, next: Policy, from_save: bool) -> bool {
        let handoff_changed = next.handoff != self.policy.handoff;
        self.policy = next.clone();
        if from_save || !self.handoff_draft_dirty {
            self.handoff_draft = next.handoff.clone();
            if from_save {
                self.handoff_draft_dirty = false;
            }
        }
        if handoff_changed {
            // Invalidate cached previews & bump generation so in-flight workers can never
            // resurrect previously harvested layers after policy restrictions tighten.
            self.invalidate_handoff_caches();
            self.handoff_compact_mode =
                next.handoff.context_mode == HandoffContextMode::SmartSummary;
            self.handoff_set_system_default = next.handoff.update_system_default;
            self.handoff_preview_expanded = next.handoff.expand_preview;
        }
        handoff_changed
    }

    fn load(&mut self, force: bool) -> Task<Message> {
        if self.polling || self.routing_target.is_some() {
            return Task::none();
        }
        self.polling = true;
        let epoch = self.mode_epoch;
        if self.routing_mode() == RoutingMode::Crew {
            let Some(locations) = self.crew_locations.clone() else {
                return Task::done(Message::CrewLoaded(epoch, Err("Crew’s configuration location is unavailable. Select an engine in Routing or Settings.".into())));
            };
            let observer = self.crew_observer.clone();
            let settings = self.refresh.clone();
            let crew_task = Task::perform(
                accounts::read_observed(observer, locations, settings, force, true),
                move |result| Message::CrewLoaded(epoch, result),
            );
            if !self.args.demo
                && self.args.capture_rotation_modal.is_none()
                && !self.args.capture_handoff_modal
            {
                let store = self.store.clone();
                let policy_task = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || store.policy().ok())
                            .await
                            .ok()
                            .flatten()
                    },
                    |p| match p {
                        Some(policy) => Message::PolicyRefreshed(policy),
                        None => Message::Frame,
                    },
                );
                return Task::batch([crew_task, policy_task]);
            }
            return crew_task;
        }

        let store = self.store.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || store.snapshot(now_ms()))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            },
            move |result| Message::Loaded(epoch, result),
        )
    }
    fn inspected_local_metrics(&self, key: &str) -> Option<&trogdor::analytics::Metrics> {
        if let Some(k) = key.strip_prefix("crew:") {
            self.crew_inventory
                .as_ref()
                .or(self.crew_snapshot.as_ref())
                .and_then(|s| s.accounts.iter().find(|a| a.key == k))
                .map(|a| &a.metrics)
        } else if let Some(k) = key.strip_prefix("private:") {
            self.private_inventory
                .as_ref()
                .and_then(|s| s.accounts.iter().find(|a| a.key == k || a.id == k))
                .map(|a| &a.metrics)
        } else {
            self.private_inventory
                .as_ref()
                .and_then(|s| s.accounts.iter().find(|a| a.id == key || a.key == key))
                .or_else(|| {
                    self.crew_inventory
                        .as_ref()
                        .or(self.crew_snapshot.as_ref())
                        .and_then(|s| s.accounts.iter().find(|a| a.key == key || a.id == key))
                })
                .map(|a| &a.metrics)
        }
    }
    fn sync_account_timeframe(&mut self) {
        if self.account_timeframe_manual {
            return;
        }
        let Some(key) = self.inspected.clone() else {
            return;
        };
        let Some(m) = self.inspected_local_metrics(&key) else {
            return;
        };
        let preferred = self.usage_timeframe;
        if m.window(preferred).tokens > 0 {
            self.account_timeframe = preferred;
            return;
        }
        if let Some(nonempty) = trogdor::analytics::Timeframe::ALL
            .into_iter()
            .find(|&tf| m.window(tf).tokens > 0)
        {
            self.account_timeframe = nonempty;
        } else {
            self.account_timeframe = preferred;
        }
    }
    fn action(
        &mut self,
        pending: Option<Pending>,
        f: impl FnOnce(Store) -> anyhow::Result<String> + Send + 'static,
    ) -> Task<Message> {
        if self.args.demo {
            self.error =
                Some("Demo mode is read-only. Restart without --demo to save changes.".into());
            return Task::none();
        }
        if self.busy {
            return Task::none();
        }
        self.busy = true;
        self.pending = pending;
        self.error = None;
        let store = self.store.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || f(store))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            },
            Message::Finished,
        )
    }
    fn load_removed_accounts(&self) -> Task<Message> {
        let store = self.store.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || store.removed_accounts())
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            },
            Message::RemovedAccountsLoaded,
        )
    }
    fn refresh_cached_default_claude_uuid(&mut self) -> Task<Message> {
        let Some(entry) = self
            .shim_status
            .as_ref()
            .and_then(|s| s.defaults.get(trogdor::shim::ShimTool::Claude))
        else {
            self.cached_default_claude_uuid = None;
            return Task::none();
        };
        if let Some(known) = [
            self.private_inventory.as_ref(),
            self.crew_inventory.as_ref(),
            self.crew_snapshot.as_ref(),
        ]
        .into_iter()
        .flatten()
        .flat_map(|s| s.accounts.iter())
        .find(|a| {
            a.harness == "claude"
                && trogdor::handoff::paths_match_in_memory(&a.root, &entry.config_root)
        })
        .and_then(|a| {
            a.account_uuid
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
        }) {
            self.cached_default_claude_uuid = Some(known.to_string());
            return Task::none();
        }
        if self.args.demo || self.args.capture.is_some() {
            return Task::none();
        }
        let root = entry.config_root.clone();
        let home = self.shim_home();
        Task::perform(
            async move {
                let r = root.clone();
                let uuid = tokio::task::spawn_blocking(move || {
                    trogdor::handoff::resolve_claude_uuid_blocking(&r, home.as_deref())
                })
                .await
                .ok()
                .flatten();
                (root, uuid)
            },
            |(root, uuid)| Message::DefaultClaudeUuidLoaded(root, uuid),
        )
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        if self.routing_target.is_some()
            && !matches!(
                &message,
                Message::InventoryLoaded(_, _, _)
                    | Message::QuotasLoaded(_, _, _, _)
                    | Message::PoolQuotasLoaded(_)
                    | Message::OpenRouterLoaded(_)
                    | Message::RoutingChanged(_)
                    | Message::RoutingPolicySaved(_)
                    | Message::PolicyRefreshed(_)
                    | Message::CrewAvailability(_)
                    | Message::CrewLoaded(_, _)
                    | Message::Loaded(_, _)
                    | Message::StandaloneUsage(_, _)
                    | Message::Poll
                    | Message::Frame
                    | Message::Icon
                    | Message::MenuTick
                    | Message::TrayAction(_)
                    | Message::TrayView(_)
                    | Message::StatusBarDefault(_)
                    | Message::TrayPage(_)
                    | Message::CloseTrayPanel
                    | Message::NextRoutes(_, _)
                    | Message::Event(_, _)
                    | Message::Navigate(_)
                    | Message::AppearanceSaved(_)
                    | Message::SessionsScanned(_, _)
                    | Message::CliInstalledChecked(_, _)
                    | Message::HandoffPreviewReady(_, _, _, _, _)
                    | Message::HandoffLaunched(_, _, _)
                    | Message::AccountLaunched(_)
                    | Message::AddAccountFinished(_)
                    | Message::PrivateAccountsLoaded(_, _)
                    | Message::RemovedAccountsLoaded(_)
                    | Message::DefaultClaudeUuidLoaded(_, _)
                    | Message::LoginLaunched(_)
                    | Message::AuthVerified(_)
                    | Message::WaitingAuthChecked(_, _)
                    | Message::HandoffCopyReady(_, _, _, _, _)
                    | Message::SmartSummaryReady(_, _, _, _, _)
                    | Message::ShimStatusLoaded(_, _)
                    | Message::ShimActionDone(_)
                    | Message::ShimDrainCommitted(_, _)
                    | Message::MaestroStatusLoaded(_, _)
                    | Message::MaestroActionDone(_, _)
                    | Message::Maestro(
                        maestro_view::MaestroAction::FleetLoaded(_)
                            | maestro_view::MaestroAction::AgentAutoSwitchDone(_, _)
                            | maestro_view::MaestroAction::RouteCleared(_, _)
                            | maestro_view::MaestroAction::SwitchDone(_, _),
                    )
                    | Message::UninstallPreviewLoaded(_)
                    | Message::UninstallDone(_)
                    | Message::OllamaDiscovered(_)
                    | Message::OllamaContextLoaded(_, _)
                    | Message::HomestarOpened(_)
                    | Message::ResetTrackersLoaded(_)
                    | Message::ResetTrackerUrlOpened(_)
                    | Message::ReleaseNotesOpened(_)
                    | Message::UpdateChecked(_, _)
                    | Message::UpdateInstalled(_, _)
                    | Message::UpdateRelaunched(_)
                    | Message::MusicTick
                    | Message::DismissBurnination
                    | Message::DisableBurninationSplash
                    | Message::BurninationExpired(_)
                    | Message::CelebrationLevelChanged(_)
                    | Message::DismissCelebration
                    | Message::CelebrationExpired(_)
                    | Message::Capture
                    | Message::LayoutChecked(_)
                    | Message::Captured(_)
            )
        {
            return Task::none();
        }
        if self.routing_mode() == RoutingMode::Crew
            && matches!(
                &message,
                Message::Start
                    | Message::Stop
                    | Message::OpenSetup
                    | Message::ConfigureProviders
                    | Message::Setup(_)
                    | Message::ChatSend
                    | Message::ChatRecover
                    | Message::ChatApprove
                    | Message::SaveBudget
                    | Message::Save
                    | Message::Pause
                    | Message::Select(_)
                    | Message::Toggle(_, _)
                    | Message::Launch(_)
            )
        {
            self.error=Some("Crew owns account routing. Manage accounts in Crew; Trogdor observes this setup without changing it.".into());
            return Task::none();
        }
        if let Some(account) = self.args.capture_account.clone() {
            self.inspected = Some(account.clone());
            self.sync_account_timeframe();
            if self.args.capture_removal {
                self.removal = Some(account);
            }
            self.page = Page::Accounts;
        }
        match message {
            Message::InventoryLoaded(crew, result, activity) => {
                self.inventory_polling = false;
                let rerun = if self.inventory_refresh_pending && self.routing_target.is_none() {
                    self.inventory_refresh_pending = false;
                    self.load_inventory(true)
                } else {
                    Task::none()
                };
                if let Some(activity) = activity {
                    self.openrouter_activity = activity;
                }
                match result {
                    Ok(s) => {
                        if crew {
                            let mut s = s;
                            if let Some(quotas) = &self.native_quotas {
                                accounts::merge_quotas(&mut s, quotas);
                            }
                            self.crew_inventory = Some(s);
                            self.sync_account_timeframe();
                            let burn_task = self.evaluate_burnination();
                            let celeb_task = self.evaluate_celebrations();
                            let drain_task = self.evaluate_pending_drains();
                            let quotas = self.load_quotas(false);
                            let sessions = if !self.sessions_scanned_once
                                && self.args.capture.is_none()
                                && !self.args.demo
                            {
                                self.scan_live_sessions()
                            } else {
                                Task::none()
                            };
                            return Task::batch([
                                burn_task, celeb_task, drain_task, quotas, sessions, rerun,
                            ]);
                        } else {
                            let mut s = s;
                            if let Some(quotas) = &self.private_quotas {
                                accounts::merge_quotas(&mut s, quotas);
                            }
                            self.private_inventory = Some(s);
                            self.apply_capture_reset_credits_fixture();
                            self.sync_account_timeframe();
                            let burn_task = self.evaluate_burnination();
                            let celeb_task = self.evaluate_celebrations();
                            let drain_task = self.evaluate_pending_drains();
                            let quotas = self.load_quotas(false);
                            return Task::batch([burn_task, celeb_task, drain_task, quotas, rerun]);
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                        return rerun;
                    }
                }
            }
            Message::QuotasLoaded(crew_owner, result, authorization, scope) => {
                self.quota_polling = false;
                let authorizing = self.quota_authorizing.take();
                match result {
                    Ok(quotas) => {
                        if let Some((owner, key)) = authorizing
                            && owner == crew_owner
                            && let Some(account) = quotas.accounts.iter().find(|a| a.key == key)
                        {
                            if authorization == Some(Ok(())) {
                                self.error = None;
                                self.notice = Some(format!(
                                    "{}: access approved and quota updated.",
                                    account.label
                                ));
                            } else {
                                let error =
                                    authorization.and_then(Result::err).unwrap_or_else(|| {
                                        "No authorization result was returned.".into()
                                    });
                                let outcome = if trogdor::quota::is_rate_limited(&error) {
                                    "credentials read successfully"
                                } else {
                                    "quota check did not complete"
                                };
                                self.error = Some(format!("{}: {outcome}. {error}", account.label));
                            }
                        }
                        self.apply_quotas_scoped(crew_owner, &quotas, &scope);
                        self.store_cached_quotas_scoped(crew_owner, quotas, &scope);
                        self.reconcile_reauth_state();
                    }
                    Err(error) => self.error = Some(error),
                }
                let celeb_task = self.evaluate_celebrations();
                let next_q = self.resume_quotas();
                let auto_h = self.evaluate_auto_handoffs();
                let maestro_sw = self.evaluate_maestro_switches();
                return Task::batch([celeb_task, next_q, auto_h, maestro_sw]);
            }
            Message::PoolQuotasLoaded(loaded) => {
                self.quota_polling = false;
                let (crew_quotas, private_quotas) = *loaded;
                if let Some((quotas, scope)) = crew_quotas {
                    self.apply_quotas_scoped(true, &quotas, &scope);
                    self.store_cached_quotas_scoped(true, quotas, &scope);
                }
                if let Some((quotas, scope)) = private_quotas {
                    self.apply_quotas_scoped(false, &quotas, &scope);
                    self.store_cached_quotas_scoped(false, quotas, &scope);
                }
                self.reconcile_reauth_state();
                let celeb_task = self.evaluate_celebrations();
                let next_q = self.resume_quotas();
                let auto_h = self.evaluate_auto_handoffs();
                let maestro_sw = self.evaluate_maestro_switches();
                return Task::batch([celeb_task, next_q, auto_h, maestro_sw]);
            }
            Message::AuthorizeQuotaAccess(crew_owner, key) => {
                return self.authorize_account_quota(crew_owner, key);
            }
            Message::CheckAccountQuota(crew_owner, key) => {
                return self.load_account_quota(crew_owner, key);
            }
            Message::RefreshQuotas => {
                return self.refresh_screen_quotas();
            }
            Message::StandbyQuotaInterval(secs) => {
                if trogdor::model::validate_standby_quota_secs(secs).is_ok() {
                    self.standby_quota_secs = secs;
                    self.notice = Some(format!(
                        "Standby account checks set to every {}.",
                        monitoring::standby_cadence_label(secs)
                    ));
                    return self.persist_preferences();
                }
            }
            Message::AutoRefreshSessions(enabled) => {
                self.auto_refresh_sessions = enabled;
                self.notice = Some(if enabled {
                    "Background session keep-alive enabled. Expiring 60m sessions will refresh silently (~5 min before expiry)."
                        .into()
                } else {
                    "Background session keep-alive disabled. Quota monitoring remains strictly read-only."
                        .into()
                });
                let save = self.persist_preferences();
                if enabled && !self.args.demo && self.args.capture.is_none() {
                    let refresh = self.load_quotas(false);
                    return Task::batch([save, refresh]);
                }
                return save;
            }
            Message::OpenRouterLoaded(s) => {
                self.openrouter_polling = false;
                self.openrouter_models.refresh(&s.models);
                self.openrouter = s;
                self.select_capture_model();
                self.refresh_handoff_compaction();
            }
            Message::OpenRouterModelSelected(choice) => self.openrouter_models.select(choice),
            Message::RemoveAccount(key) => {
                if !self.busy {
                    self.removal = Some(key);
                }
            }
            Message::CancelRemoval => self.removal = None,
            Message::ShowRemoved(show) => {
                self.show_removed = show;
                self.inspected = None;
                self.removal = None;
            }
            Message::ConfirmRemoval => {
                if let Some(key) = self.removal.take() {
                    self.inspected = None;
                    let removed_id = key.rsplit(':').next().unwrap_or(&key);
                    if self
                        .waiting_auth
                        .as_ref()
                        .is_some_and(|(id, _)| id == removed_id || id == &key)
                    {
                        self.waiting_auth = None;
                    }
                    self.private_auth_details.remove(removed_id);
                    let pending_key = key.clone();
                    return self.action(Some(Pending::RemoveAccount(pending_key)), move |s| { s.remove_account(&key)?; Ok("Removed from Trogdor. Credentials and history are retained; restore it from Removed accounts.".into()) });
                }
            }
            Message::RestoreAccount(key) => {
                let pending_key = key.clone();
                return self.action(Some(Pending::RestoreAccount(pending_key)), move |s| {
                    s.restore_account(&key)?;
                    Ok(
                        "Account restored. Managed accounts remain disabled until you enable them."
                            .into(),
                    )
                });
            }
            Message::AccountTab(tab) => {
                self.account_tab = tab;
                self.model_page = 0;
                if matches!(tab, accounts::Detail::Usage | accounts::Detail::Models) {
                    self.sync_account_timeframe();
                }
            }
            Message::ModelFilter(value) => {
                self.model_filter = value;
                self.model_page = 0;
            }
            Message::ModelPage(page) => self.model_page = page,
            Message::UseCrewRouting(enabled) => return self.change_routing(enabled),
            Message::CrewAvailability(availability) => {
                self.availability_polling = false;
                self.crew_availability = availability;
            }
            Message::RoutingChanged(result) => {
                match result {
                    Ok(outcome)
                        if outcome.epoch == self.mode_epoch && self.routing_target.is_some() =>
                    {
                        self.embedded = outcome.monitor.lock().ok().and_then(|mut m| m.take());
                        self.mode = outcome.mode;
                        self.crew_locations = if outcome.mode == RoutingMode::Crew {
                            self.crew_candidate.clone()
                        } else {
                            None
                        };
                        self.routing_target = None;
                        self.busy = false;
                        self.error = outcome.error.clone();
                        self.notice = self
                            .error
                            .is_none()
                            .then(|| match outcome.mode {
                                RoutingMode::Crew => "Crew owns routing and context handoffs. Trogdor is monitoring.".into(),
                                RoutingMode::Standalone => "Trogdor owns routing and context handoffs for managed conversations. Connect accounts if setup is needed.".into(),
                            });
                        self.snapshot = None;
                        self.crew_snapshot = None;
                        self.cached_live_burn = None;

                        self.polling = false;
                        self.usage_polling = false;
                        self.inventory_refresh_pending = false;
                        self.usage_refresh_pending = false;
                        self.inspected = None;
                        self.account_page = 0;
                        self.event_page = 0;
                        self.usage_provider = "All providers".into();
                        self.usage_account = "All accounts".into();
                        self.usage_detail = monitoring::Detail::Usage;
                        self.setup_checked = true;
                        self.dock_heat = None;
                        self.next_routes = None;
                        self.routes_polling = false;
                        self.sessions_scanning = false;
                        self.sessions_scanned_once = false;
                        self.invalidate_handoff_caches();
                        return self.update(Message::Poll);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        self.error = Some(error); /* Keep mutations locked until restart. */
                    }
                }
            }
            Message::SettingsTab(tab) => {
                if tab != settings::SettingsTab::Appearance {
                    self.fire_preview_stage = None;
                }
                if tab == settings::SettingsTab::Music
                    && let Some(player) = &self.player
                {
                    self.music_status = player.status();
                }
                self.settings_tab = tab;
                if tab == settings::SettingsTab::Shims && !self.shim_busy {
                    let shim = self.load_shim_status();
                    let maestro = self.load_maestro_status();
                    return Task::batch([shim, maestro]);
                }
            }
            Message::OpenHomestarUrl => {
                if self.args.capture.is_some() {
                    return Task::none();
                }
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(open_homestar_website)
                            .await
                            .unwrap_or_else(|_| Err("Browser launcher stopped.".into()))
                    },
                    Message::HomestarOpened,
                );
            }
            Message::HomestarOpened(result) => match result {
                Ok(()) => {
                    self.notice = Some("Opened https://homestarrunner.com in your browser.".into());
                }
                Err(e) => {
                    self.error = Some(format!(
                        "Could not open browser ({e}). Use Copy to grab https://homestarrunner.com."
                    ));
                }
            },
            Message::RefreshResetTrackers => {
                return self.refresh_reset_trackers(true);
            }
            Message::ResetTrackersLoaded(fetched) => {
                self.reset_tracker_polling = false;
                if fetched.validate().is_ok() {
                    if !fetched.events.is_empty() || fetched.codex_live_forecast.is_some() {
                        self.reset_tracker_cache = fetched;
                    } else if !fetched.source_errors.is_empty() {
                        self.reset_tracker_cache.source_errors = fetched.source_errors;
                    }
                }
                return self.evaluate_auto_handoffs();
            }
            Message::ToggleResetPredictorHarvest(enabled) => {
                if self.busy || self.args.demo {
                    return Task::none();
                }
                let msg = if enabled {
                    "Reset Predictor auto-harvest enabled: Trogdor will prioritize low-usage accounts before imminent resets."
                } else {
                    "Reset Predictor auto-harvest disabled."
                };
                return self.spawn_policy_update(
                    move |p| {
                        p.reset_predictor_harvest = enabled;
                        Ok(())
                    },
                    msg.into(),
                );
            }
            Message::OpenResetTrackerUrl(url) => {
                if self.args.capture.is_some() {
                    return Task::none();
                }
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || open_allowlisted_https(&url))
                            .await
                            .unwrap_or_else(|_| Err("Browser launcher stopped.".into()))
                    },
                    Message::ResetTrackerUrlOpened,
                );
            }
            Message::ResetTrackerUrlOpened(result) => {
                if let Err(e) = result {
                    self.error = Some(format!("Could not open reset tracker link ({e})."));
                }
            }
            Message::CopyHomestarUrl => {
                self.notice = Some("Copied https://homestarrunner.com to clipboard.".into());
                return iced::clipboard::write(HOMESTAR_URL.to_string());
            }
            Message::CheckForUpdates => return self.start_update_check(),
            Message::AutoCheckUpdates(enabled) => {
                self.auto_check_updates = enabled;
                if self.args.demo || self.args.capture.is_some() {
                    return Task::none();
                }
                return self.persist_preferences();
            }
            Message::IncludeReleaseCandidates(enabled) => {
                // An installation already in progress must finish on its selected channel.
                if matches!(
                    self.update_state,
                    trogdor::updater::UpdateCheckState::Installing
                        | trogdor::updater::UpdateCheckState::ReadyToRelaunch
                ) {
                    return Task::none();
                }
                self.update_channel = if enabled {
                    trogdor::updater::UpdateChannel::Rc
                } else {
                    trogdor::updater::UpdateChannel::Stable
                };
                self.update_generation = self.update_generation.wrapping_add(1);
                self.update_state = trogdor::updater::UpdateCheckState::Idle;
                self.update_offer = None;
                self.update_verified_path = None;
                if self.args.demo || self.args.capture.is_some() {
                    return Task::none();
                }
                return Task::batch([self.persist_preferences(), self.start_update_check()]);
            }
            Message::InstallUpdate => return self.begin_install(),
            Message::RelaunchUpdate => {
                if self.args.capture.is_some()
                    || self.args.demo
                    || !matches!(
                        self.update_state,
                        trogdor::updater::UpdateCheckState::ReadyToRelaunch
                    )
                {
                    return Task::none();
                }
                return self.schedule_relaunch();
            }
            Message::OpenReleaseNotes => return self.open_release_notes(),
            Message::ReleaseNotesOpened(result) => match result {
                Ok(()) => {
                    self.notice = Some("Opened the release page in your browser.".into());
                }
                Err(e) => {
                    self.error = Some(format!(
                        "Could not open the release page ({e}). Use the button again when a browser is available."
                    ));
                }
            },
            Message::UpdateChecked(epoch, state) => self.apply_update_check(epoch, state),
            Message::UpdateInstalled(epoch, result) => return self.finish_install(epoch, result),
            Message::UpdateRelaunched(result) => match result {
                Ok(()) => return iced::exit(),
                Err(e) => {
                    self.error = Some(e);
                    self.notice =
                        Some("The update is installed. Relaunch Trogdor to finish.".into());
                }
            },
            Message::FirePreviewStage(stage) => {
                self.fire_preview_stage = stage.filter(|&i| i < 4);
            }
            Message::FlameFullscreen(enter) => {
                let changed = self.flame_fullscreen != enter;
                self.flame_fullscreen = enter;
                if enter {
                    self.page = Page::Usage;
                    self.inspected = None;
                    self.provider_selected = None;
                }
                if changed && self.args.capture.is_none() {
                    let mode = if enter {
                        iced::window::Mode::Fullscreen
                    } else {
                        iced::window::Mode::Windowed
                    };
                    return iced::window::set_mode(self.main_window, mode);
                }
            }
            Message::FlameWind(wind) => {
                self.flame_wind = wind.sanitized();
            }
            Message::UsageTimeframe(tf) => {
                self.usage_timeframe = tf;
            }
            Message::AccountTimeframe(tf) => {
                self.account_timeframe = tf;
                self.account_timeframe_manual = true;
            }
            Message::ViewProviderUsage(provider) => {
                self.usage_provider = provider;
                self.usage_account = "All accounts".into();
                self.inspected = None;
                self.account_timeframe_manual = false;
                self.page = Page::Usage;
            }
            Message::UsageBurnViz(v) => {
                self.charts.usage_burn = v;
                return self.persist_preferences();
            }
            Message::UsageSeriesMode(mode) => {
                self.charts.usage_series_mode = mode;
                return self.persist_preferences();
            }
            Message::UsageModelsViz(v) => {
                self.charts.usage_models = v;
                return self.persist_preferences();
            }
            Message::AccountUsageViz(v) => {
                self.charts.account_usage = v;
                return self.persist_preferences();
            }
            Message::AccountModelsViz(v) => {
                self.charts.account_models = v;
                return self.persist_preferences();
            }
            Message::AccountDetailsViz(v) => {
                self.charts.account_details = v;
                return self.persist_preferences();
            }
            Message::CloudUsageViz(v) => {
                self.charts.cloud_usage = v;
                return self.persist_preferences();
            }
            Message::MusicScrub(secs) => {
                if secs.is_finite() && secs >= 0.0 {
                    let dur_ms = u64::try_from(music::track_duration(self.music.track).as_millis())
                        .unwrap_or(u64::MAX);
                    let target_ms = ((secs as f64) * 1000.0).round() as u64;
                    self.music_scrub_ms = Some(target_ms.min(dur_ms));
                }
            }
            Message::MusicSeekCommit => {
                if let Some(target_ms) = self.music_scrub_ms.take() {
                    let dur_ms = u64::try_from(music::track_duration(self.music.track).as_millis())
                        .unwrap_or(u64::MAX);
                    let clamped = target_ms.min(dur_ms.saturating_sub(250));
                    self.music_seek_seq = self.music_seek_seq.saturating_add(1);
                    self.music_status.pos_ms = clamped;
                    if let Some(player) = &self.player {
                        player.seek(self.music_seek_seq, Duration::from_millis(clamped));
                    }
                }
            }
            Message::MusicResetPosition => {
                self.music_scrub_ms = None;
                self.music_seek_seq = self.music_seek_seq.saturating_add(1);
                self.music_status.pos_ms = 0;
                if let Some(player) = &self.player {
                    player.seek(self.music_seek_seq, Duration::ZERO);
                }
            }
            Message::MusicTick => {
                if let Some(player) = &self.player {
                    let st = player.status();
                    if self.music_scrub_ms.is_none()
                        && st.track == self.music.track
                        && st.applied_seek_seq >= self.music_seek_seq
                    {
                        self.music_status = st;
                    }
                }
            }
            Message::OllamaDiscovered(catalog) => {
                self.ollama_polling = false;
                let prev = self.handoff_ollama_model.clone();
                let mut merged = catalog;
                // Preserve previously fetched context_length values for matching model IDs.
                for m in &mut merged.models {
                    if let Some(old) = self.ollama.models.iter().find(|o| o.id == m.id) {
                        m.context_length = old.context_length;
                    }
                }
                self.ollama = merged;
                if prev
                    .as_deref()
                    .is_none_or(|p| !self.ollama.models.iter().any(|m| m.id == p))
                {
                    self.handoff_ollama_model = self.ollama.models.first().map(|m| m.id.clone());
                }
                self.refresh_handoff_compaction();
                if let Some(model_id) = self.handoff_ollama_model.clone()
                    && self
                        .ollama
                        .models
                        .iter()
                        .find(|m| m.id == model_id)
                        .is_some_and(|m| m.context_length.is_none())
                {
                    return self.fetch_ollama_context(model_id);
                }
            }
            Message::OllamaContextLoaded(model_id, ctx) => {
                if let Some(m) = self.ollama.models.iter_mut().find(|m| m.id == model_id) {
                    m.context_length = ctx;
                }
                self.refresh_handoff_compaction();
            }
            Message::SelectHandoffOpenRouterModel(choice) => {
                self.handoff_openrouter_model = Some(choice);
                self.handoff_status = None;
                self.refresh_handoff_compaction();
            }
            Message::SelectHandoffOllamaModel(model_id) => {
                if trogdor::ollama::validate_model_id(&model_id) {
                    self.handoff_ollama_model = Some(model_id.clone());
                    self.handoff_status = None;
                    self.refresh_handoff_compaction();
                    if self
                        .ollama
                        .models
                        .iter()
                        .find(|m| m.id == model_id)
                        .is_some_and(|m| m.context_length.is_none())
                    {
                        return self.fetch_ollama_context(model_id);
                    }
                }
            }
            Message::HandoffCompactMode(compact) => {
                self.handoff_compact_mode = compact;
            }
            Message::RefreshProvider(p) => self.edit_refresh_provider(p),
            Message::RefreshUsage(v) => self.refresh_usage = v,
            Message::RefreshQuota(v) => self.refresh_quota = v,
            Message::ResetRefresh => {
                let rate = refresh::Rate::defaults(&self.refresh_provider);
                self.refresh_usage = rate.usage_secs.to_string();
                self.refresh_quota = rate.quota_secs.to_string();
            }
            Message::SaveRefresh => match self.refresh_values() {
                Ok(rate) => {
                    self.refresh.0.insert(self.refresh_provider.clone(), rate);
                    self.notice = Some("Refresh rates applied. Checks already running will finish; the next checks use these intervals.".into());
                    return self.music_changed();
                }
                Err(e) => self.error = Some(e),
            },
            Message::FireThreshold(i, value) => {
                if i < 4 {
                    self.fire_draft[i] = value;
                }
            }
            Message::SaveFire => match self.fire_values() {
                Ok(fire) => {
                    self.fire = fire;
                    self.dock_heat = None;
                    return self.music_changed();
                }
                Err(e) => self.error = Some(e),
            },
            Message::MenuBar(v) => {
                self.menu_bar_enabled = v;
                let close = if v {
                    Task::none()
                } else {
                    self.close_tray_panel()
                };
                return Task::batch([close, self.music_changed()]);
            }
            Message::StatusBarDefault(v) => {
                self.status_bar_view = v;
                self.tray_view = v;
                self.tray_page = 0;
                return self.persist_preferences();
            }
            Message::BurninationSplash(v) => {
                self.burnination_splash = v;
                if !v {
                    self.burnination.dismiss(Instant::now());
                }
                return self.persist_preferences();
            }
            Message::PreviewBurnination => {
                let now = Instant::now();
                self.celebrations.dismiss(now);
                let cmd = self
                    .burnination
                    .trigger_preview(self.cached_live_burn, self.motion, now);
                return Self::burnination_deadline(cmd);
            }
            Message::DismissBurnination => {
                self.burnination.dismiss(Instant::now());
            }
            Message::DisableBurninationSplash => {
                self.burnination_splash = false;
                self.burnination.dismiss(Instant::now());
                return self.persist_preferences();
            }
            Message::BurninationExpired(generation) => {
                self.burnination.on_expired(generation, Instant::now());
            }
            Message::CelebrationLevelChanged(level) => {
                self.celebration_level = level;
                if level == trogdor::model::CelebrationLevel::Off {
                    self.celebrations.dismiss(Instant::now());
                    self.pending_celebration = None;
                    self.tray_pulse_until = None;
                    self.tray_pulse_step = None;
                    self.dock_heat = None;
                }
                return self.persist_preferences();
            }
            Message::DragonBreathHearth(enabled) => {
                self.milestone_records.dragon_breath_hearth = enabled;
                return self.persist_preferences();
            }
            Message::PreviewCelebration(kind) => {
                let now = Instant::now();
                self.burnination.dismiss(now);
                let deadline = self.celebrations.trigger_preview(
                    kind,
                    self.motion,
                    self.celebration_level,
                    now,
                );
                if matches!(
                    kind,
                    celebrations::CelebrationKind::CooldownSteam
                        | celebrations::CelebrationKind::IgnitionRelay
                        | celebrations::CelebrationKind::PhoenixRebirth
                ) {
                    self.trigger_tray_pulse(now);
                }
                return Self::celebration_deadline(deadline);
            }
            Message::DismissCelebration => {
                self.celebrations.dismiss(Instant::now());
            }
            Message::CelebrationExpired(generation) => {
                let now = Instant::now();
                if self.celebrations.expire(generation, now) {
                    return self.flush_pending_celebration(now);
                }
            }
            Message::StatsTab(tab) => {
                self.stats_tab = tab;
            }
            Message::MusicEnabled(enabled) => {
                self.music.enabled = enabled;
                self.music_scrub_ms = None;
                if !enabled {
                    self.music_status.playing = false;
                    self.music_status.pos_ms = 0;
                }
                return self.music_changed();
            }
            Message::MusicTrack(track) => {
                self.music.track = track;
                self.music_scrub_ms = None;
                self.music_status.track = track;
                self.music_status.pos_ms = 0;
                self.music_status.duration_ms = music::track_duration(track).as_millis() as u64;
                return self.music_changed();
            }
            Message::MusicVolume(volume) => {
                self.music.volume = volume.min(100);
                return self.music_changed();
            }

            Message::MonitorReady(result) => {
                self.monitor_starting = false;
                match result {
                    Ok(()) => {
                        if self.routing_mode() == RoutingMode::Standalone {
                            match service::Embedded::start(self.store.clone()) {
                                Ok(m) => self.embedded = Some(m),
                                Err(e) => self.error = Some(e.to_string()),
                            }
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
            }
            Message::ProviderInspect(id) => {
                self.provider_selected = id.filter(|id| self.provider_ids().contains(id));
            }
            Message::ProvidersPage(page) => self.provider_page = page,
            Message::ProviderAccounts(id) => {
                if self.setup.as_ref().is_some_and(setup::Setup::is_locked) {
                    return Task::none();
                }
                if self.provider_ids().contains(&id) {
                    let _ = self.update(Message::UsageProvider(id));
                    self.account_filter.clear();
                    self.page = Page::Accounts;
                    self.dismiss_setup();
                    return self.refresh_screen_quotas();
                }
            }
            Message::ProviderAccountLimits(key) => {
                if self.setup.as_ref().is_some_and(setup::Setup::is_locked) {
                    return Task::none();
                }
                if self.all_accounts().iter().any(|a| a.key() == key) {
                    self.usage_provider = "All providers".into();
                    self.account_filter.clear();
                    self.page = Page::Accounts;
                    self.dismiss_setup();
                    self.inspected = None;
                    let _ = self.update(Message::Inspect(key));
                    self.account_tab = accounts::Detail::Limits;
                    return self.refresh_screen_quotas();
                }
            }
            Message::UsageProvider(p) => {
                self.usage_provider = p;
                self.budget_edit = None;
                self.usage_account = "All accounts".into();
                self.account_page = 0;
                self.inspected = None;
            }
            Message::UsageAccount(a) => {
                self.usage_account = a;
                self.page = Page::Usage;
            }
            Message::UsageDetail(d) => self.usage_detail = d,
            Message::StandaloneUsage(epoch, result) => {
                if epoch != self.mode_epoch
                    || self.routing_mode() == RoutingMode::Crew
                    || self.routing_target.is_some()
                {
                    return Task::none();
                }
                self.usage_polling = false;
                let rerun = if self.usage_refresh_pending {
                    self.usage_refresh_pending = false;
                    self.initial_private_usage(true)
                } else {
                    Task::none()
                };
                match result {
                    Ok(mut s) => {
                        if let Some(quotas) = &self.private_quotas {
                            accounts::merge_quotas(&mut s, quotas);
                        }
                        self.private_inventory = Some(s.clone());
                        self.crew_snapshot = Some(s);
                        self.apply_capture_reset_credits_fixture();
                        self.sync_account_timeframe();
                        let burn_task = self.evaluate_burnination();
                        let celeb_task = self.evaluate_celebrations();
                        let drain_task = self.evaluate_pending_drains();
                        let quotas = self.load_quotas(false);
                        return Task::batch([burn_task, celeb_task, drain_task, quotas, rerun]);
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                        return rerun;
                    }
                }
            }
            Message::CrewLoaded(epoch, result) => {
                if epoch != self.mode_epoch
                    || self.routing_mode() == RoutingMode::Standalone
                    || self.routing_target.is_some()
                {
                    return Task::none();
                }
                self.polling = false;
                match result {
                    Ok(s) => {
                        let mut s = s;
                        if let Some(quotas) = &self.native_quotas {
                            accounts::merge_quotas(&mut s, quotas);
                        }
                        self.crew_inventory = Some(s.clone());
                        self.crew_snapshot = Some(s);
                        self.sync_account_timeframe();
                        if let Some(preview) = self.args.capture_view.take() {
                            self.page = match preview {
                                CaptureView::Providers => Page::Providers,
                                CaptureView::Stats => {
                                    self.stats_tab = stats::StatsTab::Overview;
                                    Page::Stats
                                }
                                CaptureView::StatsCelebrations => {
                                    self.stats_tab = stats::StatsTab::Celebrations;
                                    Page::Stats
                                }
                                CaptureView::StatsLog => {
                                    self.stats_tab = stats::StatsTab::History;
                                    Page::Stats
                                }
                                CaptureView::Resets => Page::Resets,
                                CaptureView::Policy | CaptureView::Routing => {
                                    self.policies_tab = routing::PoliciesTab::Rules;
                                    Page::Routing
                                }
                                CaptureView::PoliciesMaestro => {
                                    self.policies_tab = routing::PoliciesTab::Maestro;
                                    Page::Routing
                                }
                                CaptureView::Maestro => {
                                    if self.maestro_fleet.is_none() {
                                        let (fleet, history) =
                                            maestro_view::demo_maestro_fleet(now_ms());
                                        self.maestro_fleet = Some(fleet);
                                        self.maestro_switch_history = history;
                                    }
                                    Page::Maestro
                                }
                                CaptureView::HandoffDefaults => {
                                    self.policies_tab = routing::PoliciesTab::Defaults;
                                    Page::Routing
                                }
                                CaptureView::Settings => Page::Settings,
                                CaptureView::SettingsMusic => {
                                    self.settings_tab = settings::SettingsTab::Music;
                                    Page::Settings
                                }
                                CaptureView::SettingsShims => {
                                    self.settings_tab = settings::SettingsTab::Shims;
                                    Page::Settings
                                }
                                CaptureView::SettingsUninstall => {
                                    self.settings_tab = settings::SettingsTab::Shims;
                                    self.uninstall_plan =
                                        Some(Self::capture_uninstall_plan_fixture());
                                    Page::Settings
                                }
                                CaptureView::SettingsAbout => {
                                    self.settings_tab = settings::SettingsTab::About;
                                    Page::Settings
                                }
                                CaptureView::Activity => {
                                    self.policies_tab = routing::PoliciesTab::History;
                                    Page::Routing
                                }
                                CaptureView::Inspector
                                | CaptureView::BudgetEditor
                                | CaptureView::Accounts => Page::Accounts,
                                CaptureView::UsageModels => {
                                    self.usage_detail = monitoring::Detail::Routing;
                                    Page::Usage
                                }
                                CaptureView::Continue => {
                                    self.advanced_runner = false;
                                    self.populate_capture_sessions();
                                    Page::Conversation
                                }
                                CaptureView::Usage => {
                                    self.cli_installed = trogdor::handoff::probe_installed_clis();
                                    if self.active_limit_alert().is_some()
                                        && self.live_sessions.is_empty()
                                    {
                                        self.populate_capture_sessions();
                                    }
                                    Page::Usage
                                }
                                CaptureView::Burnination => {
                                    let t = self
                                        .args
                                        .capture_splash
                                        .unwrap_or(burnination::DEFAULT_CAPTURE_TIME_SECS);
                                    self.burnination.start_capture_frozen(
                                        t,
                                        self.live_burn(),
                                        Instant::now(),
                                    );
                                    Page::Usage
                                }
                                other if other.celebration_kind().is_some() => {
                                    if let Some(kind) = other.celebration_kind() {
                                        self.celebrations.freeze_for_capture(
                                            kind,
                                            self.args.capture_splash,
                                            Instant::now(),
                                        );
                                    }
                                    Page::Usage
                                }
                                _ => Page::Usage,
                            };
                            if matches!(preview, CaptureView::Inspector | CaptureView::BudgetEditor)
                            {
                                self.inspected = self
                                    .crew_snapshot
                                    .as_ref()
                                    .and_then(|s| s.accounts.first())
                                    .map(|a| format!("crew:{}", a.key));
                            }
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
                let burn_task = self.evaluate_burnination();
                let celeb_task = self.evaluate_celebrations();
                let drain_task = self.evaluate_pending_drains();
                let quotas = self.load_quotas(false);
                let sessions = if !self.sessions_scanned_once
                    && self.args.capture.is_none()
                    && !self.args.demo
                {
                    self.scan_live_sessions()
                } else {
                    Task::none()
                };
                return Task::batch([burn_task, celeb_task, drain_task, quotas, sessions]);
            }
            Message::Navigate(page) => {
                if page != Page::Accounts && !self.add_account_busy {
                    self.close_add_account();
                }
                if page != Page::Accounts && self.usage_provider == "openrouter" {
                    self.usage_provider = "All providers".into();
                }
                if page != Page::Settings {
                    self.fire_preview_stage = None;
                }
                if self.dismiss_setup() {
                    if page == Page::Accounts {
                        self.inspected = None;
                        self.budget_edit = None;
                        self.shim_confirm_account = None;
                        self.show_removed = false;
                        if !self.add_account_busy {
                            self.close_add_account();
                        }
                    } else if page == Page::Providers {
                        self.provider_selected = None;
                    }
                    self.page = page;
                    if page == Page::Conversation {
                        return Task::batch([
                            self.discover_ollama(),
                            self.load_selected_handoff_preview(),
                        ]);
                    }
                    if matches!(page, Page::Accounts | Page::Providers) {
                        return self.refresh_screen_quotas();
                    }
                    if page == Page::Resets {
                        return self.refresh_reset_trackers(false);
                    }
                    if page == Page::Maestro {
                        let status = self.load_maestro_status();
                        let fleet = self.load_maestro_fleet(true);
                        return Task::batch([status, fleet]);
                    }
                }
            }
            Message::Appearance(choice) => {
                self.theme = choice;
                self.dock_heat = None;
                let icon_task = self.update(Message::Icon);
                let save_task = self.persist_preferences();
                return Task::batch([icon_task, save_task]);
            }
            Message::AppearanceSaved(result) => {
                self.preferences_saving = false;
                if self.preferences_dirty {
                    self.preferences_dirty = false;
                    return self.save_appearance();
                }
                if let Err(e) = result {
                    self.error = Some(format!(
                        "Preferences applied for this window, but could not be saved: {e}"
                    ));
                }
            }
            Message::AccountsPage(page) => {
                self.account_page = page;
                self.inspected = None;
                self.budget_edit = None;
                self.shim_confirm_account = None;
            }
            Message::EventsPage(page) => self.event_page = page,
            Message::Filter(value) => {
                self.account_filter = value;
                self.inspected = None;
                self.budget_edit = None;
                self.shim_confirm_account = None;
                self.account_page = 0;
            }
            Message::CloseInspector => {
                self.inspected = None;
                self.budget_edit = None;
                self.shim_confirm_account = None;
            }
            Message::CancelBudget => self.budget_edit = None,
            Message::ResetRouting => {
                self.policy_edited = false;
                if let Some(s) = &self.snapshot {
                    self.threshold = format!(
                        "{:.0}",
                        if self.window == "All windows" {
                            s.policy.threshold_pct
                        } else {
                            s.policy.threshold(&self.window)
                        }
                    );
                    self.strategy = s.policy.strategy;
                }
                self.error = None;
            }
            Message::Inspect(id) => {
                if !self.add_account_busy {
                    self.close_add_account();
                }
                self.account_tab = if id == "openrouter" {
                    accounts::Detail::Models
                } else {
                    accounts::Detail::Limits
                };
                self.model_page = 0;
                self.model_filter.clear();
                self.account_timeframe_manual = false;
                self.account_timeframe = self.usage_timeframe;
                self.inspected = if self.inspected.as_deref() == Some(id.as_str()) {
                    None
                } else {
                    Some(id)
                };
                self.sync_account_timeframe();
                self.budget_edit = None;
                self.shim_confirm_account = None;
                if self.routing_mode() == RoutingMode::Crew
                    && self
                        .inspected
                        .as_deref()
                        .is_some_and(|k| k.starts_with("private:"))
                {
                    return self.load_private_accounts();
                }
            }
            Message::Dismiss => {
                self.error = None;
                self.notice = None;
            }
            Message::CopyNotice => {
                return iced::clipboard::write(
                    self.error
                        .as_ref()
                        .or(self.notice.as_ref())
                        .cloned()
                        .unwrap_or_default(),
                );
            }
            Message::ChatTurnPage(page) => self.chat_turn_page = page,
            Message::ChatInput(action) => {
                if !self.busy {
                    self.chat_request.perform(action);
                }
            }
            Message::EditBudget(id) => {
                if let Some(a) = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.accounts.iter().find(|a| a.account.id == id))
                {
                    self.budget_edit = Some((
                        id,
                        a.account
                            .daily_token_limit
                            .map(|n| n.to_string())
                            .unwrap_or_default(),
                    ));
                }
            }
            Message::BudgetValue(v) => {
                if let Some((_, value)) = &mut self.budget_edit {
                    *value = v;
                }
            }
            Message::SaveBudget => {
                if let Some((id, value)) = self.budget_edit.clone() {
                    return self.action(Some(Pending::Budget), move |s| {
                        s.set_budget(
                            &id,
                            value.trim().parse().map_err(|_| {
                                anyhow::anyhow!("Enter a whole-number daily token budget.")
                            })?,
                        )?;
                        Ok("Daily budget saved. Refresh before automatic routing.".into())
                    });
                }
            }
            Message::RoutingClients(v) => self.client_controls = v,
            Message::RuleClient(v) => self.rule_client = v,
            Message::RuleSource(v) => self.rule_source = v,
            Message::ProviderIncluded(provider, included) => {
                if self.routing_mode() != RoutingMode::Standalone {
                    return Task::none();
                }
                return self.action(None, move |s| {
                    s.update_policy(|p| {
                        p.excluded_providers.retain(|x| *x != provider);
                        if !included {
                            p.excluded_providers.push(provider);
                        } else if !p.provider_order.is_empty()
                            && !p.provider_order.contains(&provider)
                        {
                            p.provider_order.push(provider);
                        }
                        Ok(())
                    })?;
                    s.reconcile(now_ms())?;
                    Ok(
                        "Provider routing permission saved. Running processes keep their profiles."
                            .into(),
                    )
                });
            }
            Message::RuleTarget(target, enabled) => {
                let (client, source) = (self.rule_client, self.rule_source);
                if self.routing_mode() != RoutingMode::Standalone {
                    return Task::none();
                }
                return self.action(None, move |s| {
                    s.update_policy(|p| {
                        let mut rule = p.client_rule(client, source);
                        rule.targets.retain(|x| *x != target);
                        if enabled {
                            rule.targets.push(target);
                        }
                        p.clients.entry(client).or_default().insert(source, rule);
                        Ok(())
                    })?;
                    Ok(
                        "Client destinations saved. Cross-provider transfers require review."
                            .into(),
                    )
                });
            }
            Message::RuleConfirm(confirm) => {
                let (client, source) = (self.rule_client, self.rule_source);
                if self.routing_mode() != RoutingMode::Standalone {
                    return Task::none();
                }
                return self.action(None, move |s| {
                    s.update_policy(|p| {
                        let mut rule = p.client_rule(client, source);
                        rule.confirm = confirm;
                        p.clients.entry(client).or_default().insert(source, rule);
                        Ok(())
                    })?;
                    Ok("Account-change review preference saved.".into())
                });
            }
            Message::ChatClient(client) => {
                if !self.busy {
                    self.chat_client = client;
                    self.chat_plan = None;
                }
            }
            Message::CancelTransfer => self.chat_plan = None,
            Message::ChatPreview => {
                if self.busy || self.args.demo || self.routing_mode() != RoutingMode::Standalone {
                    return Task::none();
                }
                self.busy = true;
                self.chat_plan = None;
                let (store, id, client, provider) = (
                    self.store.clone(),
                    self.chat_id.clone(),
                    self.chat_client,
                    self.chat_provider,
                );
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let c = conversation::load(&store, &id)?;
                            if c.as_ref().is_some_and(|c| c.pending.is_some()) {
                                anyhow::bail!(
                                    "Review the interrupted turn before transferring context."
                                );
                            }
                            trogdor::routing::preview(&store, client, provider, c.as_ref(), &id)
                                .map(|(plan, _)| plan)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::ChatPlanned,
                );
            }
            Message::ChatPlanned(result) => {
                self.busy = false;
                match result {
                    Ok(plan) => {
                        self.chat_plan = Some(plan);
                        self.error = None;
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
            }
            Message::ConfigureProviders => {
                if !self.busy && !self.args.demo && !self.host_mutation_busy() {
                    if !self.add_account_busy {
                        self.close_add_account();
                    }
                    let mut setup = setup::Setup::new(self.snapshot.as_ref().map(|s| &s.policy));
                    setup.step = 3;
                    let task = setup
                        .update(setup::Message::Scan, &self.store)
                        .map(Message::Setup);
                    self.setup = Some(setup);
                    return task;
                }
            }
            Message::OpenSetup => {
                if self.setup.is_some() {
                    return Task::none();
                }
                if self.busy || self.args.demo || self.host_mutation_busy() {
                    return Task::none();
                }
                if !self.add_account_busy {
                    self.close_add_account();
                }
                let mut setup = setup::Setup::new(self.snapshot.as_ref().map(|s| &s.policy));
                let task = setup
                    .update(setup::Message::Scan, &self.store)
                    .map(Message::Setup);
                self.setup = Some(setup);
                return task;
            }
            Message::Setup(message) => {
                if matches!(message, setup::Message::Cancel) {
                    self.close_setup_skipped();
                    return Task::none();
                }
                if matches!(message, setup::Message::ApplyHarnesses) && self.host_mutation_busy() {
                    return Task::none();
                }
                if matches!(message, setup::Message::Closed) {
                    self.setup = None;
                    self.page = Page::Accounts;
                    self.notice = Some(
                        "Setup saved. Monitoring runs inside Trogdor while it is open.".into(),
                    );
                    if self.embedded.is_none() {
                        self.embedded = service::Embedded::start(self.store.clone()).ok();
                    }
                    return Task::batch([
                        self.refresh_private_accounts(),
                        self.load_shim_status(),
                        self.load_maestro_status(),
                    ]);
                }
                let harnesses_applied = matches!(message, setup::Message::HarnessesApplied(Ok(_)));
                let changed = matches!(
                    message,
                    setup::Message::Changed(_)
                        | setup::Message::Verified(_, _)
                        | setup::Message::AuthRefreshed(_)
                );
                let verified_auth_ids: Vec<String> = match &message {
                    setup::Message::Verified(Ok(results), _) => {
                        let mut ids = Vec::new();
                        for v in results {
                            self.private_auth_details
                                .insert(v.account_id.clone(), v.clone());
                            if v.authenticated {
                                ids.push(v.account_id.clone());
                            }
                        }
                        ids
                    }
                    _ => Vec::new(),
                };
                if let Some(setup) = &mut self.setup {
                    let task = setup.update(message, &self.store).map(Message::Setup);
                    let mut tasks = vec![task];
                    if changed {
                        tasks.push(self.refresh_private_accounts());
                    }
                    if !verified_auth_ids.is_empty() {
                        tasks.push(self.force_private_quota_refresh_batch(&verified_auth_ids));
                    }
                    if harnesses_applied {
                        tasks.push(self.load_shim_status());
                        tasks.push(self.load_maestro_status());
                    }
                    return Task::batch(tasks);
                }
            }
            Message::OpenChat => {
                if self.dismiss_setup() {
                    self.page = Page::Conversation;
                    let sessions = self.scan_live_sessions();
                    let ollama = self.discover_ollama();
                    return Task::batch([sessions, ollama]);
                }
            }
            Message::RescanSessions => {
                let sessions = self.scan_live_sessions();
                let ollama = self.discover_ollama();
                return Task::batch([sessions, ollama]);
            }
            Message::SessionsScanned(epoch, sessions) => {
                if epoch != self.mode_epoch {
                    return Task::none();
                }
                self.sessions_scanning = false;
                self.sessions_scanned_once = true;
                let prev_key = self
                    .selected_session()
                    .map(|s| (s.account_key.clone(), s.session_id.clone()));
                self.live_sessions = sessions;
                if let Some((prev_acct, prev_id)) = prev_key
                    && let Some(pos) = self
                        .live_sessions
                        .iter()
                        .position(|s| s.account_key == prev_acct && s.session_id == prev_id)
                {
                    self.selected_session_idx = pos;
                } else {
                    self.selected_session_idx = 0;
                    self.invalidate_handoff_caches();
                }
                return self.load_selected_handoff_preview();
            }
            Message::CliInstalledChecked(installed, ollama_ok) => {
                self.cli_installed = installed;
                self.ollama_cli_installed = ollama_ok;
            }
            Message::SelectSession(idx) => {
                if !self.handoff_busy && !self.handoff_summarizing && idx < self.live_sessions.len()
                {
                    self.selected_session_idx = idx;
                    self.selected_handoff_dest = None;
                    self.handoff_status = None;
                    self.invalidate_handoff_caches();
                    self.handoff_preview_expanded = self.policy.handoff.expand_preview;
                    return self.load_selected_handoff_preview();
                }
            }
            Message::SelectHandoffDest(choice) => {
                self.selected_handoff_dest = Some(choice.key.clone());
                self.handoff_status = None;
                self.refresh_handoff_compaction();
                if choice.key == handoff::DEST_OLLAMA {
                    if !self.ollama.running && !self.ollama_polling {
                        return self.discover_ollama();
                    }
                    if let Some(model_id) = self.handoff_ollama_model.clone()
                        && self
                            .ollama
                            .models
                            .iter()
                            .find(|m| m.id == model_id)
                            .is_some_and(|m| m.context_length.is_none())
                    {
                        return self.fetch_ollama_context(model_id);
                    }
                } else if choice.key == handoff::DEST_OPENROUTER
                    && self.openrouter.models.is_empty()
                {
                    return self.load_openrouter(true);
                }
            }
            Message::ToggleHandoffPreview => {
                self.handoff_preview_expanded = !self.handoff_preview_expanded;
            }
            Message::HandoffPreviewReady(epoch, hgen, acct_key, sid, result) => {
                if epoch != self.mode_epoch || hgen != self.handoff_gen {
                    return Task::none();
                }
                if self
                    .selected_session()
                    .is_some_and(|s| s.account_key == acct_key && s.session_id == sid)
                {
                    // Fresh preview supersedes any prior AI summary built against older turns.
                    self.handoff_ai_summary = None;
                    match result {
                        Ok(ctx) => {
                            self.handoff_preview = Some(ctx);
                            self.refresh_handoff_compaction();
                        }
                        Err(e) => {
                            self.handoff_preview = None;
                            self.handoff_compacted = None;
                            self.handoff_status = Some((false, e));
                        }
                    }
                }
            }
            Message::LaunchHandoff => {
                return self.launch_selected_handoff();
            }
            Message::HandoffLaunched(epoch, result, shim_result) => {
                self.handoff_busy = false;
                let mut tasks = Vec::new();
                let mut shim_note: Option<String> = None;
                if let Some((tool, sres)) = shim_result {
                    self.pending_drains.remove(&tool);
                    tasks.push(self.load_shim_status());
                    match sres {
                        Ok(()) => {
                            shim_note = Some(format!(
                                " System default for {} updated.",
                                tool.binary_name()
                            ));
                        }
                        Err(err) => {
                            shim_note = Some(format!(
                                " Could not update {} system default ({err}).",
                                tool.binary_name()
                            ));
                        }
                    }
                }
                if epoch != self.mode_epoch {
                    return Task::batch(tasks);
                }
                match result {
                    Ok(trogdor::handoff::LaunchOutcome::TerminalLaunched { terminal, handoff }) => {
                        let kb = handoff::format_kb(handoff.clipboard_text.len());
                        let dest_display = if handoff.destination_account_key.starts_with("ollama:")
                        {
                            appearance::compact(&handoff.destination_label, 28)
                        } else {
                            handoff::format_account_display(
                                handoff.destination_harness,
                                &handoff.destination_label,
                                24,
                            )
                        };
                        let msg = format!(
                            "Opened in {terminal} with {dest_display} · {kb} loaded & copied.{}",
                            shim_note.as_deref().unwrap_or("")
                        );
                        self.handoff_status = Some((true, msg.clone()));
                        self.notice = Some(msg);
                        let relay_detail =
                            format!("Context scrolls carried cleanly to {dest_display}.");
                        tasks.push(self.trigger_ignition_relay(&relay_detail));
                        tasks.push(iced::clipboard::write(handoff.clipboard_text));
                        return Task::batch(tasks);
                    }
                    Ok(trogdor::handoff::LaunchOutcome::ClipboardOnly { reason, handoff }) => {
                        self.handoff_status = Some((true, reason.clone()));
                        self.notice = Some(reason);
                        tasks.push(iced::clipboard::write(handoff.clipboard_text));
                        return Task::batch(tasks);
                    }
                    Err(e) => {
                        self.handoff_status = Some((
                            false,
                            format!("Launch failed ({e}) — context is still ready to copy."),
                        ));
                        return Task::batch(tasks);
                    }
                }
            }
            Message::CopyHandoff => {
                return self.copy_selected_handoff();
            }
            Message::CopyHandoffForMaestro => {
                return self.copy_selected_handoff_for_maestro();
            }
            Message::HandoffCopyReady(epoch, hgen, acct_key, sid, result) => {
                if epoch != self.mode_epoch || hgen != self.handoff_gen {
                    return Task::none();
                }
                self.handoff_summarizing = false;
                if !self
                    .selected_session()
                    .is_some_and(|s| s.account_key == acct_key && s.session_id == sid)
                {
                    return Task::none();
                }
                match result {
                    Ok(md) => {
                        let kb = handoff::format_kb(md.len());
                        self.handoff_status = Some((
                            true,
                            format!(
                                "Copied {kb} for Desktop app — paste into Claude Desktop, Codex, Antigravity, or Maestro."
                            ),
                        ));
                        self.notice = Some(format!("Handoff context copied ({kb})."));
                        return iced::clipboard::write(md);
                    }
                    Err(e) => {
                        self.handoff_status = Some((false, format!("Could not read chat: {e}")));
                    }
                }
            }
            Message::BuildSmartSummary => {
                return self.build_smart_summary();
            }
            Message::SmartSummaryReady(epoch, hgen, acct_key, sid, outcome) => {
                if epoch != self.mode_epoch || hgen != self.handoff_gen {
                    return Task::none();
                }
                self.handoff_summarizing = false;
                if self
                    .selected_session()
                    .is_some_and(|s| s.account_key == acct_key && s.session_id == sid)
                {
                    let summary_msg = if let Some(note) = &outcome.notice {
                        format!(
                            "Smart brief ready ({} → {} tok). {note}",
                            outcome.raw_tokens, outcome.final_tokens
                        )
                    } else {
                        format!(
                            "Smart brief ready via {} ({} → {} est. tok).",
                            outcome.engine_label, outcome.raw_tokens, outcome.final_tokens
                        )
                    };
                    self.handoff_ai_summary = Some((acct_key, sid, outcome));
                    self.handoff_status = Some((true, summary_msg));
                    self.handoff_preview_expanded = true;
                }
            }
            Message::OpenHandoffDefaults => {
                self.page = Page::Routing;
                self.policies_tab = routing::PoliciesTab::Defaults;
                if !self.handoff_draft_dirty {
                    self.handoff_draft = self.policy.handoff.clone();
                }
            }
            Message::HandoffPolicy(action) => {
                return self.handle_handoff_policy_action(action);
            }
            Message::ClearHandoffStatus => {
                self.handoff_status = None;
            }
            Message::BannerSwitch(source_key, source_harness, dest_key) => {
                if self.handoff_busy
                    || self.handoff_summarizing
                    || self.setup.as_ref().is_some_and(setup::Setup::is_locked)
                {
                    return Task::none();
                }
                let expand_for_review = self.policy.handoff.expand_preview
                    || self.active_limit_alert().is_some_and(|a| {
                        a.destination
                            .as_ref()
                            .is_some_and(|d| d.cross_harness && d.requires_confirmation)
                    });
                self.page = Page::Conversation;
                self.advanced_runner = false;
                self.dismiss_setup();
                self.selected_handoff_dest = Some(dest_key);
                self.handoff_status = None;
                self.invalidate_handoff_caches();
                self.handoff_preview_expanded = expand_for_review;
                if let Some(pos) = self
                    .live_sessions
                    .iter()
                    .position(|s| s.account_key == source_key || s.harness == source_harness)
                {
                    self.selected_session_idx = pos;
                    return self.load_selected_handoff_preview();
                }
                return self.scan_live_sessions();
            }
            Message::DismissLimitBanner(key) => {
                self.dismissed_limit_alerts.insert(key);
            }
            Message::DismissReauthBanner(key) => {
                self.dismissed_reauth_alerts.insert(key);
            }
            Message::ReauthAccount(full_key) => {
                let now = now_ms();
                let label = self
                    .all_accounts()
                    .into_iter()
                    .find(|a| a.key() == full_key)
                    .map(|a| a.label())
                    .unwrap_or_else(|| full_key.clone());
                self.reauth_watching = Some((full_key.clone(), label, now, now));
                return self.update(Message::AccountLaunch(
                    full_key,
                    trogdor::account_launch::LaunchKind::Cli,
                ));
            }
            Message::InspectReauthAccount(full_key) => {
                if self.dismiss_setup() {
                    self.page = Page::Accounts;
                    self.show_removed = false;
                    self.account_filter.clear();
                    self.usage_provider = "All providers".into();
                    self.account_tab = accounts::Detail::Limits;
                    self.inspected = Some(full_key);
                    self.sync_account_timeframe();
                    return self.refresh_screen_quotas();
                }
            }
            Message::ToggleAdvancedRunner(show) => {
                self.advanced_runner = show;
            }
            Message::RefreshShimStatus => {
                if !self.host_mutation_busy() && !self.shim_loading && !self.args.demo {
                    let shim = self.load_shim_status();
                    let maestro = self.load_maestro_status();
                    return Task::batch([shim, maestro]);
                }
            }
            Message::ShimStatusLoaded(epoch, payload) => {
                if epoch == self.shim_generation {
                    self.shim_loading = false;
                }
                if epoch != self.shim_generation || self.host_mutation_busy() {
                    return Task::none();
                }
                if let Some((status, probed_path)) = payload {
                    let had_defaults = self
                        .shim_status
                        .as_ref()
                        .is_some_and(|prev| prev.defaults.tools == status.defaults.tools);
                    let has_defaults = !status.defaults.tools.is_empty();
                    self.shim_status = Some(status);
                    if probed_path.is_some() {
                        self.shim_inherited_path = probed_path;
                    }
                    let uuid_task = self.refresh_cached_default_claude_uuid();
                    let auto_h = self.evaluate_auto_handoffs();
                    if has_defaults
                        && !had_defaults
                        && self.routing_target.is_none()
                        && !self.args.demo
                        && self.args.capture.is_none()
                    {
                        return Task::batch([uuid_task, self.load_quotas(false), auto_h]);
                    }
                    return Task::batch([uuid_task, auto_h]);
                }
            }
            Message::ShimInstall => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                let Some(home) = self.shim_home() else {
                    self.shim_error = Some("Could not locate your home directory.".into());
                    return Task::none();
                };
                self.shim_busy = true;
                self.shim_loading = false;
                self.shim_generation = self.shim_generation.wrapping_add(1);
                self.shim_error = None;
                let data_dir = self.store.root.clone();
                let custom_data_dir = profiles::default_data_dir()
                    .ok()
                    .is_none_or(|d| d != data_dir)
                    .then(|| data_dir.clone());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let Some(cli_bin) = Self::resolve_trogdor_cli_bin() else {
                                anyhow::bail!(
                                    "Could not locate the `trogdor` CLI binary. Install Trogdor.app or put `trogdor` on PATH."
                                );
                            };
                            let rc_targets = trogdor::shim::default_rc_targets(&home);
                            let report = trogdor::shim::install_shims(
                                &home,
                                &cli_bin,
                                custom_data_dir.as_deref(),
                                &rc_targets,
                            )?;
                            let (mut status, probed) =
                                trogdor::shim::inspect_status_live_with_path(&data_dir, &home);
                            precanonicalize_shim_status_blocking(&mut status);
                            let reload = status.reload_snippet.clone();
                            let msg = if !report.rc_skipped_symlinks.is_empty() {
                                "Shims installed in ~/.trogdor/shims. Skipped symlinked shell profile — copy the PATH snippet manually."
                                    .to_string()
                            } else if !report.rc_updated.is_empty() {
                                format!(
                                    "Shims installed and PATH added. Run '{reload}' in existing tabs or open a new tab."
                                )
                            } else {
                                format!(
                                    "Shims installed in ~/.trogdor/shims. Run '{reload}' in older tabs or open a new tab."
                                )
                            };
                            Ok::<_, anyhow::Error>((msg, status, probed))
                        })
                        .await
                        .map_err(|_| "Shim installer stopped.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::ShimActionDone,
                );
            }
            Message::ShimFixPath => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                let Some(home) = self.shim_home() else {
                    self.shim_error = Some("Could not locate your home directory.".into());
                    return Task::none();
                };
                self.shim_busy = true;
                self.shim_loading = false;
                self.shim_generation = self.shim_generation.wrapping_add(1);
                self.shim_error = None;
                let data_dir = self.store.root.clone();
                let custom_data_dir = profiles::default_data_dir()
                    .ok()
                    .is_none_or(|d| d != data_dir)
                    .then(|| data_dir.clone());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let Some(cli_bin) = Self::resolve_trogdor_cli_bin() else {
                                anyhow::bail!(
                                    "Could not locate the `trogdor` CLI binary. Install Trogdor.app or put `trogdor` on PATH."
                                );
                            };
                            let rc_targets = trogdor::shim::default_rc_targets(&home);
                            let report = trogdor::shim::repair_shim_path(
                                &home,
                                &cli_bin,
                                custom_data_dir.as_deref(),
                                &rc_targets,
                            )?;
                            let (mut status, probed) =
                                trogdor::shim::inspect_status_live_with_path(&data_dir, &home);
                            precanonicalize_shim_status_blocking(&mut status);
                            let reload = status.reload_snippet.clone();
                            let msg = if !report.rc_skipped_symlinks.is_empty()
                                && report.rc_updated.is_empty()
                            {
                                "Skipped symlinked shell profile — copy the PATH snippet into your dotfiles manually."
                                    .to_string()
                            } else if !report.rc_skipped_symlinks.is_empty() {
                                format!(
                                    "Updated shell profile; skipped symlinked profile. Run '{reload}', then 'trogdor shims status' in your terminal."
                                )
                            } else {
                                format!(
                                    "Updated shell profile. Open a new terminal or run '{reload}', then 'trogdor shims status' to verify."
                                )
                            };
                            Ok::<_, anyhow::Error>((msg, status, probed))
                        })
                        .await
                        .map_err(|_| "PATH repair stopped.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::ShimActionDone,
                );
            }
            Message::ShimUninstall => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                let Some(home) = self.shim_home() else {
                    self.shim_error = Some("Could not locate your home directory.".into());
                    return Task::none();
                };
                self.shim_busy = true;
                self.shim_loading = false;
                self.shim_generation = self.shim_generation.wrapping_add(1);
                self.shim_error = None;
                let data_dir = self.store.root.clone();
                let cached_path = self.shim_inherited_path.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let rc_targets = trogdor::shim::default_rc_targets(&home);
                            let _ = trogdor::shim::uninstall_shims(&home, &rc_targets)?;
                            let fallback = std::env::var_os("PATH");
                            let mut status = trogdor::shim::inspect_status(
                                &data_dir,
                                &home,
                                cached_path.as_deref().or(fallback.as_deref()),
                            );
                            precanonicalize_shim_status_blocking(&mut status);
                            Ok::<_, anyhow::Error>((
                                "Trogdor shims removed. Native CLIs now run directly.".to_string(),
                                status,
                                None,
                            ))
                        })
                        .await
                        .map_err(|_| "Shim uninstaller stopped.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::ShimActionDone,
                );
            }
            Message::ShimCopyPathSnippet => {
                let snippet = self
                    .shim_status
                    .as_ref()
                    .map(|s| s.path_snippet.clone())
                    .unwrap_or_else(trogdor::shim::path_export_snippet);
                self.shim_path_copied = true;
                self.notice = Some("Copied PATH export snippet to clipboard.".into());
                return iced::clipboard::write(snippet);
            }
            Message::ShimCopyReloadSnippet => {
                let reload = self
                    .shim_status
                    .as_ref()
                    .map(|s| s.reload_snippet.clone())
                    .unwrap_or_else(trogdor::shim::shell_reload_snippet);
                self.shim_reload_copied = true;
                self.notice = Some(format!(
                    "Copied '{reload}' — paste it into any already-open terminal tab."
                ));
                return iced::clipboard::write(reload);
            }
            Message::ShimCopyBypassSnippet => {
                self.shim_bypass_copied = true;
                self.notice = Some("Copied one-command shim bypass to clipboard.".into());
                return iced::clipboard::write("TROGDOR_BYPASS_SHIM=1 agy".to_string());
            }
            Message::ShimPromptSwitch(account_key) => {
                self.shim_confirm_account = account_key;
            }
            Message::ShimSetDefaultNow(tool, entry) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                self.shim_confirm_account = None;
                self.pending_drains.remove(&tool);
                return self.commit_shim_default(tool, entry, None);
            }
            Message::ShimQueueDrain(tool, entry) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                let Some(status) = &self.shim_status else {
                    self.notice = Some(
                        "Loading current system shim defaults — try again in a moment.".into(),
                    );
                    return self.load_shim_status();
                };
                self.shim_confirm_account = None;
                let baseline_tool_set_at = status.defaults.get(tool).map(|d| d.set_at_ms);
                let (active_sessions, burning) = self.provider_active_work(tool);
                let label = entry.label.clone();
                self.pending_drains.insert(
                    tool,
                    trogdor::shim::PendingDrain::new(
                        tool,
                        entry,
                        baseline_tool_set_at,
                        now_ms(),
                        active_sessions,
                        burning,
                    ),
                );
                self.notice = Some(format!(
                    "Queued {} system default → {}. Will flip automatically once active work settles.",
                    tool.binary_name(),
                    appearance::compact(&label, 32)
                ));
            }
            Message::ShimFlipNow(tool) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                if let Some(drain) = self.pending_drains.remove(&tool) {
                    return self.commit_shim_default(tool, drain.target, None);
                }
            }
            Message::ShimCancelDrain(tool) => {
                if let Some(drain) = self.pending_drains.remove(&tool) {
                    self.notice = Some(format!(
                        "Cancelled queued {} default switch to {}.",
                        tool.binary_name(),
                        appearance::compact(&drain.target.label, 32)
                    ));
                }
            }
            Message::ShimClearDefault(tool) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                let Some(home) = self.shim_home() else {
                    self.shim_error = Some("Could not locate your home directory.".into());
                    return Task::none();
                };
                self.pending_drains.remove(&tool);
                self.shim_confirm_account = None;
                self.shim_busy = true;
                self.shim_loading = false;
                self.shim_generation = self.shim_generation.wrapping_add(1);
                self.shim_error = None;
                let data_dir = self.store.root.clone();
                let cached_path = self.shim_inherited_path.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let now = now_ms();
                            let outcome = trogdor::shim::clear_default_reconciling_maestro_routes(
                                &data_dir,
                                Some(tool),
                                now,
                            )?;
                            let fallback = std::env::var_os("PATH");
                            let mut status = trogdor::shim::inspect_status(
                                &data_dir,
                                &home,
                                cached_path.as_deref().or(fallback.as_deref()),
                            );
                            precanonicalize_shim_status_blocking(&mut status);
                            let maestro_note = format_maestro_default_sync_note(
                                outcome.maestro_auto_routes_cleared,
                                outcome.maestro_pinned_routes_remaining,
                                0,
                            );
                            Ok::<_, anyhow::Error>((
                                format!(
                                    "Cleared {} system default. New launches use the native CLI profile.{maestro_note}",
                                    tool.binary_name()
                                ),
                                status,
                                None,
                            ))
                        })
                        .await
                        .map_err(|_| "Shim reset stopped.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::ShimActionDone,
                );
            }
            Message::MaestroStatusLoaded(epoch, result) => {
                if epoch == self.maestro_generation {
                    self.maestro_loading = false;
                }
                if epoch != self.maestro_generation || self.host_mutation_busy() {
                    return Task::none();
                }
                match result {
                    Ok(status) => {
                        self.maestro_status = Some(status);
                        if !self.maestro_switch_error_sticky {
                            self.maestro_error = None;
                        }
                    }
                    Err(error) => {
                        self.maestro_error = Some(error);
                    }
                }
            }
            Message::MaestroConnect => return self.start_maestro_op(true),
            Message::MaestroDisconnect => return self.start_maestro_op(false),
            Message::MaestroActionDone(epoch, result) => {
                if epoch != self.maestro_generation {
                    return Task::none();
                }
                self.maestro_busy = false;
                self.maestro_loading = false;
                match result {
                    Ok((msg, status)) => {
                        self.maestro_status = Some(status);
                        self.maestro_switch_error_sticky = false;
                        self.maestro_error = None;
                        self.notice = Some(msg);
                        return self.load_maestro_fleet(true);
                    }
                    Err(error) => {
                        self.maestro_error = Some(error.clone());
                        self.error = Some(error);
                    }
                }
            }
            Message::Maestro(action) => return self.handle_maestro_action(action),
            Message::UninstallPreview => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                return self.load_uninstall_preview();
            }
            Message::UninstallPreviewLoaded(plan) => {
                self.uninstall_busy = false;
                self.uninstall_plan = Some(plan);
                self.uninstall_error = None;
            }
            Message::UninstallTogglePurgeDefaults(enabled) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                self.uninstall_purge_defaults = enabled;
                if self.uninstall_plan.is_some() && self.args.capture.is_none() {
                    return self.load_uninstall_preview();
                }
            }
            Message::UninstallConfirm => {
                if self.host_mutation_busy() || self.args.demo || self.uninstall_plan.is_none() {
                    return Task::none();
                }
                self.uninstall_busy = true;
                self.uninstall_error = None;
                self.uninstall_reload_copied = false;
                // Stop the in-process embedded monitor on the blocking worker before reverting host integrations.
                let prior = self.embedded.take();
                let store = self.store.clone();
                let purge_defaults = self.uninstall_purge_defaults;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            drop(prior);
                            trogdor::setup_wizard::execute_uninstall(
                                &store,
                                trogdor::setup_wizard::UninstallOptions {
                                    dry_run: false,
                                    purge_defaults,
                                    purge_data: false,
                                    stop_monitor: true,
                                },
                            )
                        })
                        .await
                        .map_err(|_| "Clean uninstall stopped unexpectedly.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::UninstallDone,
                );
            }
            Message::UninstallDone(result) => {
                self.uninstall_busy = false;
                match result {
                    Ok(outcome) => {
                        self.uninstall_plan = None;
                        self.uninstall_outcome = Some(outcome);
                        self.uninstall_error = None;
                        self.pending_drains.clear();
                        self.notice = Some(
                            "Clean revert complete. Native provider accounts and credentials stay untouched."
                                .into(),
                        );
                        return Task::batch([
                            self.load_shim_status(),
                            self.load_maestro_status(),
                            self.load(false),
                        ]);
                    }
                    Err(err) => {
                        self.uninstall_error = Some(err.clone());
                        self.error = Some(err);
                    }
                }
            }
            Message::UninstallCancel => {
                if !self.host_mutation_busy() {
                    self.uninstall_plan = None;
                    self.uninstall_outcome = None;
                    self.uninstall_error = None;
                    self.uninstall_purge_defaults = false;
                    self.uninstall_reload_copied = false;
                }
            }
            Message::UninstallCopyReloadHint => {
                if let Some(snippet) = self
                    .uninstall_outcome
                    .as_ref()
                    .and_then(|o| o.shell_reload_hint.clone())
                {
                    self.uninstall_reload_copied = true;
                    self.notice = Some(format!(
                        "Copied '{snippet}' — run it in any already-open terminal tabs."
                    ));
                    return iced::clipboard::write(snippet);
                }
            }
            Message::ResetSystemPreview => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                return self.load_reset_system_preview();
            }
            Message::ResetSystemPreviewLoaded(plan) => {
                self.reset_busy = false;
                self.reset_plan = Some(plan);
                self.reset_error = None;
            }
            Message::ResetSystemToggleExtraProfiles(v) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                self.reset_remove_extra_profiles = v;
                if !v {
                    self.reset_remove_extra_keychain = false;
                }
                if self.reset_plan.is_some() && self.args.capture.is_none() {
                    return self.load_reset_system_preview();
                }
            }
            Message::ResetSystemToggleExtraKeychain(v) => {
                if self.host_mutation_busy() || self.args.demo {
                    return Task::none();
                }
                self.reset_remove_extra_keychain = v;
                if self.reset_plan.is_some() && self.args.capture.is_none() {
                    return self.load_reset_system_preview();
                }
            }
            Message::ResetSystemConfirm => {
                if self.host_mutation_busy() || self.args.demo || self.reset_plan.is_none() {
                    return Task::none();
                }
                self.reset_busy = true;
                self.reset_error = None;
                self.reset_reload_copied = false;
                // Stop the in-process embedded monitor on the blocking worker before resetting host integrations and store.
                let prior = self.embedded.take();
                let data_dir = self.store.root.clone();
                let remove_extra_profiles = self.reset_remove_extra_profiles;
                let remove_extra_keychain = self.reset_remove_extra_keychain;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            drop(prior);
                            trogdor::setup_wizard::execute_reset_system_at_data_dir(
                                &data_dir,
                                trogdor::setup_wizard::ResetSystemOptions {
                                    dry_run: false,
                                    remove_extra_profiles,
                                    remove_extra_keychain,
                                    stop_monitor: true,
                                    allow_active_desktop: true,
                                },
                            )
                        })
                        .await
                        .map_err(|_| "System reset stopped unexpectedly.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::ResetSystemDone,
                );
            }
            Message::ResetSystemDone(result) => {
                self.reset_busy = false;
                match result {
                    Ok(outcome) => {
                        self.reset_plan = None;
                        self.reset_outcome = Some(outcome);
                        self.reset_error = None;
                        self.uninstall_plan = None;
                        self.pending_drains.clear();
                        self.notice = Some(
                            "System reset complete. Native single-account logins stay intact — relaunch Trogdor to test fresh onboarding."
                                .into(),
                        );
                        return Task::batch([
                            self.load_shim_status(),
                            self.load_maestro_status(),
                            self.load(false),
                        ]);
                    }
                    Err(err) => {
                        self.reset_error = Some(err.clone());
                        self.error = Some(err);
                    }
                }
            }
            Message::ResetSystemCancel => {
                if !self.host_mutation_busy() {
                    self.reset_plan = None;
                    self.reset_outcome = None;
                    self.reset_error = None;
                    self.reset_remove_extra_profiles = true;
                    self.reset_remove_extra_keychain = true;
                    self.reset_reload_copied = false;
                }
            }
            Message::ResetSystemCopyReloadHint => {
                if let Some(snippet) = self
                    .reset_outcome
                    .as_ref()
                    .and_then(|o| o.shell_reload_hint.clone())
                {
                    self.reset_reload_copied = true;
                    self.notice = Some(format!(
                        "Copied '{snippet}' — run it in any already-open terminal tabs."
                    ));
                    return iced::clipboard::write(snippet);
                }
            }
            Message::ShimActionDone(result) => {
                self.shim_busy = false;
                match result {
                    Ok((msg, status, probed)) => {
                        let defaults_changed = self
                            .shim_status
                            .as_ref()
                            .is_none_or(|prev| prev.defaults.tools != status.defaults.tools);
                        let has_defaults = !status.defaults.tools.is_empty();
                        self.shim_status = Some(status);
                        if probed.is_some() {
                            self.shim_inherited_path = probed;
                        }
                        self.shim_error = None;
                        self.notice = Some(msg.clone());
                        let uuid_task = self.refresh_cached_default_claude_uuid();
                        if defaults_changed
                            && self.routing_target.is_none()
                            && !self.args.demo
                            && self.args.capture.is_none()
                        {
                            let fleet = self.load_maestro_fleet(true);
                            if has_defaults {
                                let relay = self.trigger_ignition_relay(&msg);
                                let quotas = self.load_quotas(false);
                                return Task::batch([uuid_task, relay, quotas, fleet]);
                            }
                            return Task::batch([uuid_task, fleet]);
                        }
                        return uuid_task;
                    }
                    Err(e) => {
                        self.shim_error = Some(e.clone());
                        self.error = Some(e);
                    }
                }
            }
            Message::ShimDrainCommitted(tool, result) => {
                self.shim_busy = false;
                self.pending_drains.remove(&tool);
                match result {
                    Ok((msg, status, probed)) => {
                        let has_defaults = !status.defaults.tools.is_empty();
                        self.shim_status = Some(status);
                        if probed.is_some() {
                            self.shim_inherited_path = probed;
                        }
                        self.shim_error = None;
                        self.notice = Some(msg.clone());
                        let uuid_task = self.refresh_cached_default_claude_uuid();
                        if has_defaults
                            && self.routing_target.is_none()
                            && !self.args.demo
                            && self.args.capture.is_none()
                        {
                            let relay = self.trigger_ignition_relay(&msg);
                            let quotas = self.load_quotas(false);
                            let fleet = self.load_maestro_fleet(true);
                            return Task::batch([uuid_task, relay, quotas, fleet]);
                        }
                        return uuid_task;
                    }
                    Err(e) => {
                        self.shim_error = Some(e.clone());
                        self.notice = Some(e);
                    }
                }
            }
            Message::OpenShimSettings => {
                if self.dismiss_setup() {
                    self.page = Page::Settings;
                    self.settings_tab = settings::SettingsTab::Shims;
                    if !self.host_mutation_busy() {
                        return self.load_shim_status();
                    }
                }
            }
            Message::ToggleHandoffSetDefault(v) => {
                self.handoff_set_system_default = v;
            }
            Message::RoutingDecisions(show) => {
                self.routing_decisions = show;
                self.event_page = 0;
            }
            Message::ReviewHandoff(id) => {
                if self.busy || self.routing_mode() == RoutingMode::Crew {
                    return Task::none();
                }
                if !self.chat_request.text().trim().is_empty() {
                    self.error = Some("Send or clear your conversation draft before opening another saved context.".into());
                    return Task::none();
                }
                self.chat_id = id;
                self.chat_saved = None;
                self.advanced_runner = true;
                self.page = Page::Conversation;
                return self.update(Message::ChatReview);
            }
            Message::ChatId(v) => {
                if !self.busy {
                    self.chat_plan = None;
                    self.chat_id = v;
                    self.chat_saved = None;
                }
            }
            Message::ChatWorkspace(v) => {
                if !self.busy {
                    self.chat_plan = None;
                    self.chat_workspace = v;
                }
            }
            Message::ChatProvider(v) => {
                if !self.busy {
                    self.chat_plan = None;
                    self.chat_provider = v;
                }
            }
            Message::ChatSend => {
                if self.busy || self.args.demo {
                    return Task::none();
                }
                let Some(plan) = self.chat_plan.take() else {
                    return self.update(Message::ChatPreview);
                };
                self.busy = true;
                self.error = None;
                let client = self.chat_client;
                let approval = plan.approval;
                let (s, id, workspace, request) = (
                    self.store.clone(),
                    self.chat_id.clone(),
                    PathBuf::from(&self.chat_workspace),
                    self.chat_request.text(),
                );
                let provider = self.chat_provider;
                return Task::perform(
                    async move {
                        conversation::turn_with_options(
                            &s,
                            &id,
                            &workspace,
                            provider,
                            &request,
                            client,
                            Some(&approval),
                        )
                        .await
                        .map_err(|e| e.to_string())
                    },
                    Message::ChatDone,
                );
            }
            Message::ChatDone(result) => {
                self.busy = false;
                match result {
                    Ok(turn) => {
                        self.notice = Some(if let Some(handoff) = &turn.handoff {
                            format!(
                                "Trogdor handed off {} · {} → {} · {}; {} prior turns carried forward.",
                                handoff.from_provider,
                                handoff.from_account,
                                handoff.to_provider,
                                handoff.to_account,
                                handoff.completed_turns
                            )
                        } else {
                            format!(
                                "{} · {} · context checkpoint saved",
                                turn.provider, turn.account
                            )
                        });
                        self.chat_request = text_editor::Content::new();
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
                return self.update(Message::ChatReview);
            }
            Message::ChatReview => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                self.chat_review = true;
                let (s, id) = (self.store.clone(), self.chat_id.clone());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || conversation::load(&s, &id))
                            .await
                            .map_err(|_| "Context could not be loaded.".to_string())?
                            .map_err(|e| e.to_string())
                    },
                    Message::ChatLoaded,
                );
            }
            Message::ChatLoaded(result) => {
                self.busy = false;
                match result {
                    Ok(saved) => {
                        if let Some(saved) = &saved {
                            self.chat_workspace = saved.workspace.to_string_lossy().into_owned();
                        }
                        self.chat_turn_page = saved.as_ref().map_or(0, |s| {
                            (s.turns.len() + usize::from(s.pending.is_some())).saturating_sub(1)
                        });
                        self.chat_saved = saved;
                        if self.args.capture_route_review {
                            return self.update(Message::ChatPreview);
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
            }
            Message::ChatRecover => {
                let (id, summary) = (self.chat_id.clone(), self.chat_request.text());
                return self.action(Some(Pending::Recovery), move |s| {
                    conversation::recover(&s, &id, &summary)?;
                    Ok("Recovery summary recorded. Review saved context before sending the next request.".into())
                });
            }
            Message::ChatApprove => {
                let (id, client, primary) =
                    (self.chat_id.clone(), self.chat_client, self.chat_provider);
                return self.action(Some(Pending::ChatUpdate), move |s| {
                    let p=s.policy()?;
                    let saved=conversation::load(&s,&id)?;
                    let source=saved.as_ref().and_then(|c|c.turns.last()).map_or(primary,|t|t.provider);
                    let allowed=p.client_rule(client,source).targets.into_iter().filter(|provider|p.permits(*provider)).collect();
                    conversation::approve_providers(&s,&id,allowed)?;
                    Ok("Conversation destinations approved for this client's policy. Review the exact route before transferring context.".into())
                });
            }
            Message::ChatCopy => {
                if let Some(saved) = &self.chat_saved {
                    return iced::clipboard::write(
                        serde_json::to_string_pretty(saved).unwrap_or_default(),
                    );
                }
            }
            Message::Poll => {
                self.cached_live_burn = self.fresh_burn_direct(now_ms());
                let availability = self.check_crew();
                if self.routing_target.is_some() {
                    return availability;
                }
                let load = self.load(false);
                let routes = self.load_routes();
                let inventory = self.load_inventory(false);
                let cloud = self.load_openrouter(false);
                let quotas = if let Some((full_key, _, started, last_probe)) =
                    self.reauth_watching.clone()
                {
                    let now = now_ms();
                    if now.saturating_sub(started) > 10 * 60 * 1_000 {
                        self.reauth_watching = None;
                        self.load_quotas(false)
                    } else if !self.quota_polling && now.saturating_sub(last_probe) >= 15_000 {
                        if let Some(w) = self.reauth_watching.as_mut() {
                            w.3 = now;
                        }
                        if let Some(rest) = full_key.strip_prefix("crew:") {
                            self.load_account_quota(true, rest.to_string())
                        } else if let Some(rest) = full_key.strip_prefix("private:") {
                            self.load_account_quota(false, rest.to_string())
                        } else {
                            self.load_quotas(false)
                        }
                    } else {
                        self.load_quotas(false)
                    }
                } else {
                    self.load_quotas(false)
                };
                let usage = if self.routing_mode() == RoutingMode::Standalone && !self.args.demo {
                    self.initial_private_usage(false)
                } else {
                    Task::none()
                };
                let setup_wait_auth = if !self.args.demo
                    && self.args.capture.is_none()
                    && let Some(setup) = &mut self.setup
                {
                    setup.poll_waiting(&self.store).map(Message::Setup)
                } else {
                    Task::none()
                };
                let app_wait_auth = self.poll_waiting_auth();
                let private_accounts = if !self.args.demo
                    && self.args.capture.is_none()
                    && !self.private_accounts_polling
                    && (self
                        .private_inventory
                        .as_ref()
                        .is_some_and(|s| !s.accounts.is_empty())
                        || !self.private_accounts.is_empty())
                {
                    self.load_private_accounts()
                } else {
                    Task::none()
                };
                let maestro_fleet = self.poll_maestro_fleet_if_needed();
                return Task::batch([
                    load,
                    routes,
                    inventory,
                    cloud,
                    quotas,
                    usage,
                    availability,
                    setup_wait_auth,
                    app_wait_auth,
                    private_accounts,
                    maestro_fleet,
                ]);
            }
            Message::NextRoutes(epoch, result) => {
                self.routes_polling = false;
                if epoch == self.mode_epoch && self.routing_mode() == RoutingMode::Standalone {
                    if let Ok(routes) = &result {
                        if let Some((_, message)) = routes
                            .warnings
                            .iter()
                            .find(|(key, _)| !self.route_warning_keys.contains(key))
                        {
                            // A hidden capture must not grow a footer while the
                            // screenshot is in flight. That race clips Settings
                            // at 980×640. Menu captures still record the warning.
                            if self.args.capture.is_none() || self.args.capture_menu {
                                self.notice = Some(message.clone());
                            }
                        }
                        self.route_warning_keys =
                            routes.warnings.iter().map(|(key, _)| key.clone()).collect();
                    }
                    self.next_routes = result.ok();
                }
            }
            Message::MenuTick => return self.menu_tick(),
            Message::TrayAction(action) => return self.handle_tray_action(action),
            Message::TrayView(view) => {
                self.tray_view = view;
                self.tray_page = 0;
            }
            Message::TrayPage(page) => self.tray_page = page,
            Message::CloseTrayPanel => return self.close_tray_panel(),
            Message::Frame => {
                let now = Instant::now();
                self.elapsed = self.started.elapsed().as_secs_f32();
                self.burnination.on_frame(now);
                self.celebrations.on_frame(now);
                return self.tick_tray_pulse(now);
            }
            Message::Icon => {
                if self.args.capture.is_none() {
                    if self.tray_pulse_until.is_some_and(|u| Instant::now() >= u) {
                        self.tray_pulse_until = None;
                        self.tray_pulse_step = None;
                        self.dock_heat = None;
                    }
                    if self.tray_pulse_until.is_none() {
                        let heat = (self.fire.intensity(self.live_burn()) * 4.) as u8;
                        if self.dock_heat == Some((heat, self.theme)) {
                            return Task::none();
                        }
                        self.dock_heat = Some((heat, self.theme));
                        let intensity = heat as f32 / 4.;
                        return self.apply_dock_icon(intensity, 0.0);
                    }
                }
            }
            Message::Loaded(epoch, result) => {
                if epoch != self.mode_epoch
                    || self.routing_mode() == RoutingMode::Crew
                    || self.routing_target.is_some()
                {
                    return Task::none();
                }
                self.polling = false;
                match result {
                    Ok(s) => {
                        if !self.policy_edited {
                            self.threshold = format!(
                                "{:.0}",
                                if self.window == "All windows" {
                                    s.policy.threshold_pct
                                } else {
                                    s.policy.threshold(&self.window)
                                }
                            );
                            self.strategy = s.policy.strategy;
                        }
                        if !self.setup_checked {
                            self.chat_provider = s
                                .policy
                                .provider_order
                                .first()
                                .copied()
                                .unwrap_or(Provider::Codex);
                        }
                        let first_empty =
                            !self.setup_checked && s.accounts.is_empty() && !self.args.demo;
                        let preview = self.args.capture_view.take();
                        self.setup_checked = true;
                        let loaded_policy = s.policy.clone();
                        self.private_accounts =
                            s.accounts.iter().map(|a| a.account.clone()).collect();
                        self.snapshot = Some(s);
                        let handoff_reharvest = self.apply_policy_update(loaded_policy, false);
                        if let Some(preview) = preview {
                            match preview {
                                CaptureView::Providers => self.page = Page::Providers,
                                CaptureView::Stats => {
                                    self.page = Page::Stats;
                                    self.stats_tab = stats::StatsTab::Overview;
                                }
                                CaptureView::StatsCelebrations => {
                                    self.page = Page::Stats;
                                    self.stats_tab = stats::StatsTab::Celebrations;
                                }
                                CaptureView::StatsLog => {
                                    self.page = Page::Stats;
                                    self.stats_tab = stats::StatsTab::History;
                                }
                                CaptureView::Resets => self.page = Page::Resets,
                                CaptureView::Dashboard | CaptureView::Accounts => {
                                    self.page = Page::Accounts
                                }
                                CaptureView::Usage => self.page = Page::Usage,
                                CaptureView::UsageModels => {
                                    self.page = Page::Usage;
                                    self.usage_detail = monitoring::Detail::Routing;
                                }
                                CaptureView::Settings => self.page = Page::Settings,
                                CaptureView::SettingsMusic => {
                                    self.page = Page::Settings;
                                    self.settings_tab = settings::SettingsTab::Music;
                                }
                                CaptureView::SettingsShims => {
                                    self.page = Page::Settings;
                                    self.settings_tab = settings::SettingsTab::Shims;
                                }
                                CaptureView::SettingsUninstall => {
                                    self.page = Page::Settings;
                                    self.settings_tab = settings::SettingsTab::Shims;
                                    self.uninstall_plan =
                                        Some(Self::capture_uninstall_plan_fixture());
                                }
                                CaptureView::SettingsAbout => {
                                    self.page = Page::Settings;
                                    self.settings_tab = settings::SettingsTab::About;
                                }
                                CaptureView::Inspector | CaptureView::BudgetEditor => {
                                    self.inspected = self
                                        .snapshot
                                        .as_ref()
                                        .and_then(|s| {
                                            s.accounts
                                                .iter()
                                                .find(|a| a.account.provider == Provider::Codex)
                                        })
                                        .map(|a| a.account.id.clone());
                                    if matches!(preview, CaptureView::BudgetEditor)
                                        && let Some(id) = self.inspected.clone()
                                    {
                                        return self.update(Message::EditBudget(id));
                                    }
                                }
                                CaptureView::Policy => {
                                    self.policies_tab = routing::PoliciesTab::Rules;
                                    self.page = Page::Routing;
                                }
                                CaptureView::PoliciesMaestro => {
                                    self.policies_tab = routing::PoliciesTab::Maestro;
                                    self.page = Page::Routing;
                                }
                                CaptureView::Maestro => {
                                    if self.maestro_fleet.is_none() {
                                        let (fleet, history) =
                                            maestro_view::demo_maestro_fleet(now_ms());
                                        self.maestro_fleet = Some(fleet);
                                        self.maestro_switch_history = history;
                                    }
                                    self.page = Page::Maestro;
                                }
                                CaptureView::HandoffDefaults => {
                                    self.policies_tab = routing::PoliciesTab::Defaults;
                                    self.page = Page::Routing;
                                }
                                CaptureView::Activity => {
                                    self.policies_tab = routing::PoliciesTab::History;
                                    self.page = Page::Routing;
                                }
                                CaptureView::SetupWizard => {
                                    let mut setup = setup::Setup::new(
                                        self.snapshot.as_ref().map(|s| &s.policy),
                                    );
                                    setup.auto_launched = true;
                                    setup.step = 0;
                                    setup.set_capture_env(Self::capture_setup_env_fixture());
                                    self.setup = Some(setup);
                                }
                                CaptureView::Discover => {
                                    let mut setup = setup::Setup::new(
                                        self.snapshot.as_ref().map(|s| &s.policy),
                                    );
                                    setup.step = 1;
                                    setup.set_capture_env(Self::capture_setup_env_fixture());
                                    self.setup = Some(setup);
                                }
                                CaptureView::SetupAccounts => {
                                    let mut setup = setup::Setup::new(
                                        self.snapshot.as_ref().map(|s| &s.policy),
                                    );
                                    setup.step = 2;
                                    self.setup = Some(setup);
                                }
                                CaptureView::Conversation => {
                                    self.page = Page::Conversation;
                                    self.advanced_runner = true;
                                    return self.update(Message::ChatReview);
                                }
                                CaptureView::Continue => {
                                    self.page = Page::Conversation;
                                    self.advanced_runner = false;
                                    self.populate_capture_sessions();
                                }
                                CaptureView::SetupRouting | CaptureView::Routing => {
                                    let mut setup = setup::Setup::new(
                                        self.snapshot.as_ref().map(|s| &s.policy),
                                    );
                                    setup.step = 3;
                                    setup.set_capture_env(Self::capture_setup_env_fixture());
                                    self.setup = Some(setup);
                                }
                                CaptureView::StatusPanel => {
                                    if let Some(v) = self
                                        .args
                                        .capture_status_view
                                        .as_deref()
                                        .and_then(trogdor::model::StatusBarView::parse)
                                    {
                                        self.tray_view = v;
                                    }
                                    if self.args.demo {
                                        if self.reset_tracker_cache.events.is_empty() {
                                            self.reset_tracker_cache =
                                                trogdor::resets::demo_cache(now_ms());
                                        }
                                        if self.maestro_fleet.is_none() {
                                            let (fleet, history) =
                                                maestro_view::demo_maestro_fleet(now_ms());
                                            self.maestro_fleet = Some(fleet);
                                            self.maestro_switch_history = history;
                                        }
                                        if self.maestro_status.is_none() {
                                            self.maestro_status =
                                                Some(Self::capture_maestro_fixture(Some(
                                                    CaptureMaestro::Connected,
                                                )));
                                        }
                                    }
                                }
                                CaptureView::Burnination => {
                                    self.page = Page::Usage;
                                    let t = self
                                        .args
                                        .capture_splash
                                        .unwrap_or(burnination::DEFAULT_CAPTURE_TIME_SECS);
                                    self.burnination.start_capture_frozen(
                                        t,
                                        self.live_burn(),
                                        Instant::now(),
                                    );
                                }
                                other if other.celebration_kind().is_some() => {
                                    self.page = Page::Usage;
                                    if let Some(kind) = other.celebration_kind() {
                                        self.celebrations.freeze_for_capture(
                                            kind,
                                            self.args.capture_splash,
                                            Instant::now(),
                                        );
                                    }
                                }
                                CaptureView::CelebrationCottages
                                | CaptureView::CelebrationPersonalBest
                                | CaptureView::CelebrationPlasma
                                | CaptureView::CelebrationPhoenix
                                | CaptureView::CelebrationRelay
                                | CaptureView::CelebrationRunway
                                | CaptureView::CelebrationForgeGlint
                                | CaptureView::CelebrationStreak
                                | CaptureView::CelebrationConvection
                                | CaptureView::CelebrationCooldownSteam => unreachable!(),
                            }
                        } else if first_empty && self.setup.is_none() {
                            self.page = Page::Accounts;
                        }
                        let burn_task = self.evaluate_burnination();
                        let celeb_task = self.evaluate_celebrations();
                        let drain_task = self.evaluate_pending_drains();
                        if handoff_reharvest && self.page == Page::Conversation {
                            let reharvest = self.load_selected_handoff_preview();
                            return Task::batch([burn_task, celeb_task, drain_task, reharvest]);
                        }
                        return Task::batch([burn_task, celeb_task, drain_task]);
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
            }
            Message::Finished(result) => {
                self.busy = false;
                match result {
                    Ok(n) => {
                        match self.pending.take() {
                            Some(Pending::Recovery) => {
                                self.chat_request = text_editor::Content::new();
                                self.notice = Some(n);
                                return self.update(Message::ChatReview);
                            }
                            Some(Pending::ChatUpdate) => {
                                self.notice = Some(n);
                                return self.update(Message::ChatReview);
                            }
                            Some(Pending::Budget) => self.budget_edit = None,
                            Some(Pending::Save) => self.policy_edited = false,
                            Some(Pending::RemoveAccount(key)) => {
                                self.removed_accounts.insert(key);
                            }
                            Some(Pending::RestoreAccount(key)) => {
                                self.removed_accounts.remove(&key);
                            }
                            None => {}
                        }
                        self.notice = Some(n);
                        self.error = None;
                    }
                    Err(e) => {
                        self.pending = None;
                        self.error = Some(e);
                    }
                }
                let removed = self.load_removed_accounts();
                let load = self.load(false);
                let inventory = self.load_inventory(false);
                let private = if self.routing_mode() == RoutingMode::Standalone {
                    self.initial_private_usage(false)
                } else {
                    Task::none()
                };
                let accounts = self.load_private_accounts();
                return Task::batch([removed, load, inventory, private, accounts]);
            }
            Message::Refresh => {
                let load = self.load(true);
                let inventory = self.load_inventory(true);
                let cloud = self.load_openrouter(true);
                let quotas = self.load_quotas(true);
                let accounts = if !self.args.demo && self.args.capture.is_none() {
                    self.load_private_accounts()
                } else {
                    Task::none()
                };
                let private = if self.routing_mode() == RoutingMode::Standalone {
                    self.initial_private_usage(true)
                } else {
                    Task::none()
                };
                if self.routing_mode() == RoutingMode::Crew
                    || self.args.demo
                    || self.busy
                    || self.args.capture.is_some()
                {
                    return Task::batch([load, inventory, cloud, private, quotas, accounts]);
                }
                // Preserve explicit private quota refresh; Crew mode never reaches this branch.
                self.busy = true;
                self.error = None;
                let s = self.store.clone();
                let refresh = Task::perform(
                    async move {
                        service::refresh(&s)
                            .await
                            .map(|_| "Observations refreshed.".into())
                            .map_err(|e| e.to_string())
                    },
                    Message::Finished,
                );
                return Task::batch([load, inventory, cloud, private, quotas, accounts, refresh]);
            }
            Message::Start => {
                if !self.args.demo && self.embedded.is_none() {
                    match service::Embedded::start(self.store.clone()) {
                        Ok(m) => {
                            self.embedded = Some(m);
                            self.notice = Some(
                                "Monitoring inside Trogdor. Closing the app stops monitoring."
                                    .into(),
                            );
                            return self.load(false);
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            Message::Stop => {
                let prior = self.embedded.take();
                self.notice = Some("Monitoring paused. Native CLI sessions continue.".into());
                let load = self.load(false);
                if let Some(prior) = prior {
                    let drop_task = Task::perform(
                        async move {
                            let _ = tokio::task::spawn_blocking(move || drop(prior)).await;
                        },
                        |_| Message::Poll,
                    );
                    return Task::batch([drop_task, load]);
                }
                return load;
            }
            Message::Threshold(v) => {
                self.threshold = v;
                self.policy_edited = true;
            }
            Message::Strategy(v) => {
                self.strategy = v;
                self.policy_edited = true;
            }
            Message::Window(v) => {
                if self.policy_edited {
                    self.error = Some(
                        "Save or reset your routing changes before selecting another allowance."
                            .into(),
                    );
                    return Task::none();
                }
                self.window = v;
                if let Some(s) = &self.snapshot {
                    self.threshold = format!(
                        "{:.0}",
                        if self.window == "All windows" {
                            s.policy.threshold_pct
                        } else {
                            s.policy.threshold(&self.window)
                        }
                    );
                }
            }
            Message::Save => {
                let (threshold, strategy, window) =
                    (self.threshold.clone(), self.strategy, self.window.clone());
                return self.action(Some(Pending::Save), move |s| {
                    let n = threshold.trim().parse::<f64>()?;
                    s.update_policy(|p| {
                        if window == "All windows" {
                            p.threshold_pct = n;
                        } else {
                            p.window_thresholds.insert(window, n);
                        }
                        p.strategy = strategy;
                        Ok(())
                    })?;
                    s.reconcile(now_ms())?;
                    Ok("Routing policy saved.".into())
                });
            }
            Message::Pause => {
                return self.action(None, |s| {
                    let p = s.update_policy(|p| {
                        p.paused = !p.paused;
                        Ok(())
                    })?;
                    s.reconcile(now_ms())?;
                    Ok(if p.paused {
                        "Automatic routing paused."
                    } else {
                        "Automatic routing resumed."
                    }
                    .into())
                });
            }
            Message::Select(id) => {
                return self.action(None, move |s| {
                    let a = s.account(&id)?;
                    s.select(a.provider, Some(&id), false, now_ms())?;
                    Ok(format!(
                        "Selected {id}. Running processes keep their current account."
                    ))
                });
            }
            Message::Toggle(id, enabled) => {
                return self.action(None, move |s| {
                    s.set_enabled(&id, enabled)?;
                    s.reconcile(now_ms())?;
                    Ok("Account availability updated.".into())
                });
            }
            Message::LaunchLogin(id) => {
                if let Some(blocker) = self.add_account_blocker() {
                    self.error = Some(blocker);
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                self.waiting_auth = Some((id.clone(), Instant::now()));
                let s = self.store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            trogdor::onboarding::launch_login_terminal(&s, &id)
                        })
                        .await
                        .map_err(|_| "Could not start sign-in terminal.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::LoginLaunched,
                );
            }
            Message::OpenNativeClaude(crew_owner, key) => {
                if self.busy || self.quota_polling || self.args.demo || self.args.capture.is_some()
                {
                    return Task::none();
                }
                let account = (if crew_owner {
                    self.crew_inventory.as_ref()
                } else {
                    self.private_inventory.as_ref()
                })
                .and_then(|s| {
                    s.accounts
                        .iter()
                        .find(|a| a.key == key && a.harness == "claude")
                })
                .filter(|a| trogdor::quota::needs_native_claude(&a.quota_status))
                .cloned();
                let Some(account) = account else {
                    return Task::none();
                };
                self.busy = true;
                let store = self.store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            trogdor::onboarding::open_native_claude(&store, &account, crew_owner)
                        })
                        .await
                        .map_err(|_| "Could not open Claude.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::LoginLaunched,
                );
            }
            Message::LoginLaunched(result) => {
                self.busy = false;
                match result {
                    Ok(trogdor::onboarding::LoginLaunchOutcome::TerminalLaunched {
                        terminal,
                        account_id,
                        env_preview,
                        ..
                    }) => {
                        let msg = if terminal == "Claude" {
                            format!(
                                "Opened Claude for {account_id}. Complete sign-in if prompted, then check quota again."
                            )
                        } else {
                            self.waiting_auth = Some((account_id.clone(), Instant::now()));
                            format!(
                                "Opened {terminal} for {account_id} ({env_preview}). Complete sign-in there — Trogdor checks automatically, or click Verify sign-in."
                            )
                        };
                        self.error = None;
                        self.notice = Some(msg.clone());
                        if self.add_account_open {
                            self.add_account_error = None;
                            self.add_account_status = Some(msg);
                        }
                    }
                    Ok(trogdor::onboarding::LoginLaunchOutcome::ClipboardOnly {
                        reason,
                        account_id,
                        fallback_command,
                        ..
                    }) => {
                        if self.private_accounts.iter().any(|a| a.id == account_id) {
                            self.waiting_auth = Some((account_id, Instant::now()));
                        }
                        self.error = None;
                        self.notice = Some(reason.clone());
                        if self.add_account_open {
                            self.add_account_error = None;
                            self.add_account_status = Some(reason);
                        }
                        return iced::clipboard::write(fallback_command);
                    }
                    Err(e) => {
                        self.waiting_auth = None;
                        self.error = Some(e.clone());
                        if self.add_account_open {
                            self.add_account_error = Some(e);
                            self.add_account_status = None;
                        }
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
            }
            Message::VerifyAuth(id) => {
                if let Some(blocker) = self.add_account_blocker() {
                    self.error = Some(blocker);
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                let s = self.store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            trogdor::onboarding::verify_account(&s, &id)
                        })
                        .await
                        .map_err(|_| "Credential verification could not finish.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::AuthVerified,
                );
            }
            Message::AuthVerified(result) => {
                self.busy = false;
                match result {
                    Ok(v) => return self.apply_auth_verification(v, false),
                    Err(e) => {
                        self.waiting_auth = None;
                        self.error = Some(e.clone());
                        if self.add_account_open {
                            self.add_account_error = Some(e);
                            self.add_account_status = None;
                        }
                        self.cached_live_burn = self.fresh_burn_direct(now_ms());
                    }
                }
            }
            Message::WaitingAuthChecked(checked_id, result) => {
                self.waiting_auth_polling = false;
                match result {
                    Ok(v) => return self.apply_auth_verification(v, true),
                    Err(_) => {
                        if self
                            .waiting_auth
                            .as_ref()
                            .is_some_and(|(id, _)| id == &checked_id)
                            && !self.private_accounts.iter().any(|a| a.id == checked_id)
                        {
                            self.waiting_auth = None;
                        }
                    }
                }
            }
            Message::Login(id) => match service::cli_binary() {
                Ok(binary) => {
                    let command = profiles::cli_command(&binary, &self.store.root, &["login", &id]);
                    self.waiting_auth = Some((id, Instant::now()));
                    self.notice = Some(
                        "Sign-in command copied. Run it in your terminal — Trogdor checks automatically, or click Verify sign-in."
                            .into(),
                    );
                    return iced::clipboard::write(command);
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Message::AccountLaunch(key, kind) => {
                if self.account_launching || self.args.demo || self.args.capture.is_some() {
                    return Task::none();
                }
                let target = self.all_accounts().into_iter().find_map(|account| {
                    if account.key() != key {
                        return None;
                    }
                    let accounts::Account::Local(_, acc) = account else {
                        return None;
                    };
                    let tool = trogdor::shim::ShimTool::parse(&acc.harness)?;
                    let should_watch = trogdor::quota::needs_reauth(&acc.quota_status);
                    Some((
                        tool,
                        trogdor::shim::ToolDefault {
                            account_key: key.clone(),
                            label: acc.label.clone(),
                            env_home: tool.env_home_from_config_root(&acc.root),
                            config_root: acc.root.clone(),
                            set_at_ms: now_ms(),
                        },
                        should_watch,
                    ))
                });
                let Some((tool, target, should_watch)) = target else {
                    self.error = Some(
                        "This account is unavailable for launch. Refresh Accounts and try again."
                            .into(),
                    );
                    return Task::none();
                };
                if should_watch && kind == trogdor::account_launch::LaunchKind::Cli {
                    let now = now_ms();
                    self.reauth_watching = Some((key.clone(), target.label.clone(), now, now));
                }
                self.account_launching = true;
                self.error = None;
                let store = self.store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            trogdor::account_launch::launch(&store, tool, &target, kind)
                        })
                        .await
                        .map_err(|_| "Account launcher stopped.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::AccountLaunched,
                );
            }
            Message::AccountLaunched(result) => {
                self.account_launching = false;
                match result {
                    Ok(trogdor::account_launch::LaunchOutcome::Opened { label, kind }) => {
                        self.notice = Some(match kind {
                            trogdor::account_launch::LaunchKind::Cli => format!(
                                "Opened CLI for {label}. System default unchanged; existing sessions stay on their accounts."
                            ),
                            trogdor::account_launch::LaunchKind::Desktop => format!(
                                "Opened a separate desktop profile for {label}. If prompted, sign in to this account. System default unchanged."
                            ),
                        });
                        return self.load(false);
                    }
                    Ok(trogdor::account_launch::LaunchOutcome::CopyCommand { command, reason }) => {
                        self.notice = Some(reason);
                        return iced::clipboard::write(command);
                    }
                    Err(error) => {
                        self.reauth_watching = None;
                        self.error = Some(error);
                    }
                }
            }
            Message::AddAccountToggle(open) => {
                if self.args.demo || self.add_account_busy {
                    return Task::none();
                }
                if open {
                    self.add_account_open = true;
                    self.add_account_error = None;
                    self.add_account_status = None;
                    self.inspected = None;
                    self.show_removed = false;
                    self.add_account_created = None;
                    if let Ok(p) = self.usage_provider.parse::<Provider>() {
                        self.add_account_provider = p;
                    }
                } else {
                    if let Some((_, created_id)) = &self.add_account_created
                        && self
                            .waiting_auth
                            .as_ref()
                            .is_some_and(|(w, _)| w == created_id)
                    {
                        self.waiting_auth = None;
                    }
                    self.close_add_account();
                }
            }
            Message::AddAccountProvider(provider) => {
                self.add_account_provider = provider;
                self.add_account_error = None;
                self.add_account_status = None;
            }
            Message::AddAccountName(value) => {
                self.add_account_name = value.chars().take(48).collect();
                self.add_account_error = None;
                self.add_account_status = None;
            }
            Message::AddAccountBudget(value) => {
                self.add_account_budget = value.chars().take(24).collect();
                self.add_account_error = None;
                self.add_account_status = None;
            }
            Message::AddAccountSubmit => {
                if self.add_account_busy {
                    return Task::none();
                }
                if let Some(blocker) = self.add_account_blocker() {
                    self.add_account_error = Some(blocker);
                    self.add_account_status = None;
                    return Task::none();
                }
                let name = match trogdor::model::normalize_account_id(&self.add_account_name) {
                    Ok(normalized) => normalized,
                    Err(err) => {
                        self.add_account_error = Some(err.to_string());
                        self.add_account_status = None;
                        return Task::none();
                    }
                };
                let budget = match parse_optional_daily_budget(&self.add_account_budget) {
                    Ok(v) => v,
                    Err(err) => {
                        self.add_account_error = Some(err);
                        self.add_account_status = None;
                        return Task::none();
                    }
                };
                let provider = self.add_account_provider;
                let store = self.store.clone();
                self.add_account_busy = true;
                self.add_account_error = None;
                self.add_account_status = None;
                self.add_account_created = None;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            profiles::executable(provider)?;
                            store.add(provider, &name, budget)?;
                            let launch = trogdor::onboarding::launch_login_terminal(&store, &name)
                                .map_err(|e| e.to_string());
                            Ok((provider, name, launch))
                        })
                        .await
                        .map_err(|_| "Account creation task stopped.".to_string())?
                        .map_err(|e: anyhow::Error| e.to_string())
                    },
                    Message::AddAccountFinished,
                );
            }
            Message::AddAccountFinished(result) => {
                self.add_account_busy = false;
                match result {
                    Ok((provider, id, launch)) => {
                        self.add_account_name.clear();
                        self.add_account_budget.clear();
                        self.add_account_error = None;
                        self.add_account_status = None;
                        self.add_account_created = Some((provider, id.clone()));
                        self.waiting_auth = Some((id.clone(), Instant::now()));
                        if !self.private_accounts.iter().any(|a| a.id == id) {
                            self.private_accounts.push(Account {
                                id: id.clone(),
                                provider,
                                enabled: true,
                                daily_token_limit: None,
                                authenticated: false,
                            });
                        }
                        if self.usage_provider != "All providers"
                            && self.usage_provider != provider.as_str()
                        {
                            self.usage_provider = "All providers".into();
                        }
                        let filter = self.account_filter.trim().to_ascii_lowercase();
                        if !filter.is_empty() && !id.to_ascii_lowercase().contains(&filter) {
                            self.account_filter.clear();
                        }
                        self.account_page = 0;
                        let refresh = self.refresh_private_accounts();
                        match launch {
                            Ok(trogdor::onboarding::LoginLaunchOutcome::TerminalLaunched {
                                terminal,
                                env_preview,
                                ..
                            }) => {
                                let status = format!(
                                    "Opened {terminal} ({env_preview}). Complete sign-in there — Trogdor checks automatically, or click Verify sign-in."
                                );
                                self.add_account_status = Some(status);
                                self.notice = Some(format!(
                                    "Created {provider} account '{id}' and opened {terminal} ({env_preview}). Complete sign-in — Trogdor checks automatically."
                                ));
                                return refresh;
                            }
                            Ok(trogdor::onboarding::LoginLaunchOutcome::ClipboardOnly {
                                reason,
                                fallback_command,
                                ..
                            }) => {
                                self.add_account_status = Some(reason.clone());
                                self.notice =
                                    Some(format!("Created {provider} account '{id}'. {reason}"));
                                return Task::batch([
                                    refresh,
                                    iced::clipboard::write(fallback_command),
                                ]);
                            }
                            Err(err) => {
                                self.add_account_error = Some(format!(
                                    "Account created, but sign-in terminal could not open ({err}). Click Copy cmd to sign in manually."
                                ));
                                self.notice = Some(format!(
                                    "Created {provider} account '{id}'. Sign-in terminal could not open ({err}); click Copy cmd to sign in manually."
                                ));
                                return refresh;
                            }
                        }
                    }
                    Err(err) => {
                        self.add_account_error = Some(err);
                        self.add_account_status = None;
                    }
                }
            }
            Message::AddAccountLaunchLogin(id) => {
                if let Some(blocker) = self.add_account_blocker() {
                    self.add_account_error = Some(blocker);
                    self.add_account_status = None;
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                self.add_account_error = None;
                self.add_account_status = None;
                self.waiting_auth = Some((id.clone(), Instant::now()));
                let s = self.store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            trogdor::onboarding::launch_login_terminal(&s, &id)
                        })
                        .await
                        .map_err(|_| "Could not start sign-in terminal.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::LoginLaunched,
                );
            }
            Message::AddAccountVerify(id) => {
                if let Some(blocker) = self.add_account_blocker() {
                    self.add_account_error = Some(blocker);
                    self.add_account_status = None;
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                self.add_account_error = None;
                self.add_account_status = None;
                let s = self.store.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            trogdor::onboarding::verify_account(&s, &id)
                        })
                        .await
                        .map_err(|_| "Credential verification could not finish.".to_string())?
                        .map_err(|e| e.to_string())
                    },
                    Message::AuthVerified,
                );
            }
            Message::AddAccountCopyLogin(id) => match service::cli_binary() {
                Ok(binary) => {
                    let command = profiles::cli_command(&binary, &self.store.root, &["login", &id]);
                    let msg = "Sign-in command copied. Run it in your terminal — Trogdor checks automatically, or click Verify sign-in.";
                    self.waiting_auth = Some((id, Instant::now()));
                    self.error = None;
                    self.notice = Some(msg.into());
                    if self.add_account_open {
                        self.add_account_error = None;
                        self.add_account_status = Some(msg.into());
                    }
                    return iced::clipboard::write(command);
                }
                Err(e) => {
                    let err = e.to_string();
                    self.error = Some(err.clone());
                    if self.add_account_open {
                        self.add_account_error = Some(err);
                        self.add_account_status = None;
                    }
                }
            },
            Message::PrivateAccountsLoaded(generation, result) => {
                if generation < self.private_accounts_gen {
                    return Task::none();
                }
                if generation == self.private_accounts_gen {
                    self.private_accounts_polling = false;
                }
                let Ok(accounts) = result else {
                    return Task::none();
                };
                let newly_authenticated: Vec<String> = accounts
                    .iter()
                    .filter(|next| {
                        next.authenticated
                            && self
                                .private_accounts
                                .iter()
                                .find(|prev| prev.id == next.id)
                                .is_some_and(|prev| !prev.authenticated)
                    })
                    .map(|a| a.id.clone())
                    .collect();
                if let Some(snap) = self.snapshot.as_mut() {
                    for acct in &accounts {
                        if let Some(view) =
                            snap.accounts.iter_mut().find(|v| v.account.id == acct.id)
                        {
                            view.account.authenticated = acct.authenticated;
                        }
                    }
                }
                self.private_auth_details
                    .retain(|id, _| accounts.iter().any(|a| a.id == *id));
                if let Some((waiting_id, _)) = &self.waiting_auth
                    && !accounts.iter().any(|a| a.id == *waiting_id)
                {
                    self.waiting_auth = None;
                }
                self.private_accounts = accounts;
                if !newly_authenticated.is_empty() {
                    return self.force_private_quota_refresh_batch(&newly_authenticated);
                }
            }
            Message::RemovedAccountsLoaded(result) => {
                if let Ok(removed) = result {
                    self.removed_accounts = removed;
                }
            }
            Message::DefaultClaudeUuidLoaded(root, uuid) => {
                if self
                    .shim_status
                    .as_ref()
                    .and_then(|s| s.defaults.get(trogdor::shim::ShimTool::Claude))
                    .is_some_and(|e| trogdor::handoff::paths_match_in_memory(&e.config_root, &root))
                {
                    self.cached_default_claude_uuid = uuid;
                }
            }
            Message::Launch(id) => {
                let in_mem_provider = self
                    .private_accounts
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.provider)
                    .or_else(|| {
                        self.snapshot.as_ref().and_then(|s| {
                            s.accounts
                                .iter()
                                .find(|v| v.account.id == id)
                                .map(|v| v.account.provider)
                        })
                    });
                match (service::cli_binary(), in_mem_provider) {
                    (Ok(binary), Some(provider)) => {
                        let command = profiles::cli_command(
                            &binary,
                            &self.store.root,
                            &["run", provider.as_str(), "--account", &id],
                        );
                        self.notice = Some("Explicit launch command copied. Quota is unverified; run it only when you intend to use this account.".into());
                        return iced::clipboard::write(command);
                    }
                    _ => self.error = Some("Build the CLI alongside the desktop first.".into()),
                }
            }
            Message::RoutingModal(action) => {
                return self.handle_routing_modal_action(action);
            }
            Message::RoutingPolicySaved(result) => {
                self.busy = false;
                match result {
                    Ok((saved, notice)) => {
                        if let Some(snap) = self.snapshot.as_mut() {
                            snap.policy = saved.clone();
                        }
                        self.routing_modal = None;
                        self.notice = Some(notice);
                        self.error = None;
                        let mut tasks = Vec::new();
                        if self.apply_policy_update(saved, true) && self.page == Page::Conversation
                        {
                            tasks.push(self.load_selected_handoff_preview());
                        }
                        if self.routing_mode() == RoutingMode::Standalone {
                            tasks.push(self.load(false));
                        }
                        if !tasks.is_empty() {
                            return Task::batch(tasks);
                        }
                    }
                    Err(err) => match &mut self.routing_modal {
                        Some(routing::RoutingModal::ProviderRotation(d)) => {
                            d.error = Some(err);
                        }
                        Some(routing::RoutingModal::MultiProviderHandoff(d)) => {
                            d.error = Some(err);
                        }
                        None => {
                            self.error = Some(err);
                        }
                    },
                }
            }
            Message::PolicyRefreshed(policy) => {
                if !self.args.demo
                    && self.args.capture_rotation_modal.is_none()
                    && !self.args.capture_handoff_modal
                    && self.apply_policy_update(policy, false)
                    && self.page == Page::Conversation
                {
                    return self.load_selected_handoff_preview();
                }
            }
            Message::Motion(v) => {
                self.motion = v;
                self.burnination.on_motion_changed(v);
                self.celebrations.on_motion_changed(v);
                if !v {
                    self.tray_pulse_until = None;
                    self.tray_pulse_step = None;
                    self.dock_heat = None;
                }
                return self.persist_preferences();
            }
            Message::Event(
                id,
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                }),
            ) => {
                if self.tray_window == Some(id) {
                    return self.close_tray_panel();
                }
                if id == self.main_window && self.burnination.is_active() {
                    self.burnination.dismiss(Instant::now());
                    return Task::none();
                }
                if id == self.main_window && self.celebrations.is_active() {
                    self.celebrations.dismiss(Instant::now());
                    return Task::none();
                }
                if id == self.main_window && self.flame_fullscreen {
                    self.flame_fullscreen = false;
                    if self.args.capture.is_none() {
                        return iced::window::set_mode(
                            self.main_window,
                            iced::window::Mode::Windowed,
                        );
                    }
                    return Task::none();
                }
                if id == self.main_window && self.routing_modal.is_some() {
                    self.routing_modal = None;
                    return Task::none();
                }
                if id == self.main_window
                    && self.setup.is_none()
                    && self.add_account_open
                    && !self.add_account_busy
                {
                    self.close_add_account();
                    return Task::none();
                }
                if !self.setup.as_ref().is_some_and(setup::Setup::is_locked) {
                    if self.setup.is_some() {
                        self.close_setup_skipped();
                    } else if self.budget_edit.is_some() {
                        self.budget_edit = None;
                    } else {
                        self.inspected = None;
                        self.provider_selected = None;
                    }
                }
            }
            Message::Event(id, iced::Event::Window(iced::window::Event::CloseRequested)) => {
                if self.tray_window == Some(id) {
                    return self.close_tray_panel();
                }
                menu::shutdown();
                let close = self.close_tray_panel();
                return Task::batch([close, iced::exit()]);
            }
            Message::Event(id, iced::Event::Window(iced::window::Event::Closed)) => {
                if self.tray_window == Some(id) {
                    self.tray_window = None;
                } else if id == self.main_window {
                    menu::shutdown();
                    return iced::exit();
                }
            }
            Message::Event(id, iced::Event::Window(iced::window::Event::Unfocused)) => {
                if id == self.main_window {
                    self.focused = false;
                }
            }
            Message::Event(id, iced::Event::Window(iced::window::Event::Focused)) => {
                if id == self.main_window {
                    let now = Instant::now();
                    self.focused = true;
                    self.burnination.on_focus_changed(true, now);
                    self.celebrations.on_focus_changed(true, now);
                    return self.flush_pending_celebration(now);
                }
            }
            Message::Event(_, _) => {}
            Message::Capture => {
                if self.polling
                    || (self.page == Page::Usage && (self.inventory_polling || self.usage_polling))
                    || (self.args.capture_live_openrouter && self.openrouter_polling)
                    || (self.args.capture_live_quotas
                        && (self.inventory_polling || self.quota_polling))
                    || (self.args.capture_menu && self.routes_polling)
                    || (self.args.capture_route_review && self.busy)
                {
                    if self.started.elapsed() > Duration::from_secs(65) {
                        eprintln!("Capture timed out waiting for observations.");
                        std::process::exit(2);
                    }
                    return Task::perform(
                        async {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        },
                        |_| Message::Capture,
                    );
                }
                #[cfg(target_os = "macos")]
                if self.args.capture_menu {
                    let entries = self.menu_dashboard();
                    menu::native::verify(&entries, self.args.capture.as_ref().unwrap());
                    println!(
                        "Menu projection: {}",
                        serde_json::to_string(&entries).unwrap()
                    );
                }
                if self.args.capture_live_quotas {
                    let accounts = self.crew_inventory.as_ref().map_or(0, |s| s.accounts.len());
                    let fresh = self.crew_inventory.as_ref().map_or(0, |s| {
                        s.accounts
                            .iter()
                            .filter(|a| {
                                trogdor::quota::is_trogdor_source(&a.vendor_source)
                                    && a.limits.iter().any(|l| l.fresh(now_ms()))
                            })
                            .count()
                    });
                    if let Some(s) = &self.crew_inventory {
                        for a in &s.accounts {
                            println!(
                                "Quota check: {} · {} · {} windows · {}",
                                a.harness,
                                a.quota_status,
                                a.limits.len(),
                                a.vendor_source
                            );
                        }
                    }
                    if let Some(s) = &self.native_quotas {
                        for note in s.notices.iter().filter(|n| n.contains("direct quota:")) {
                            println!("{note}");
                        }
                    }
                    println!("Trogdor live quota task: accounts={accounts} fresh={fresh}");
                    if fresh == 0 {
                        eprintln!("No direct quota observation arrived.");
                        std::process::exit(2);
                    }
                }
                if self.args.capture_live_openrouter {
                    println!(
                        "OpenRouter live task: key_observed={} balance_observed={} models={} scope={:?}",
                        self.openrouter.observed_at > 0,
                        self.openrouter.balance().is_some(),
                        self.openrouter.models.len(),
                        self.openrouter.catalog_scope
                    );
                    if self.openrouter.observed_at == 0 || self.openrouter.catalog_at == 0 {
                        eprintln!(
                            "OpenRouter live observation incomplete: {}",
                            self.openrouter.notices.join(" ")
                        );
                        std::process::exit(2);
                    }
                }
                if let Some(id) = &self.args.capture_openrouter_model
                    && !self.openrouter.models.iter().any(|m| &m.id == id)
                {
                    eprintln!("Capture model is absent from the observed catalog.");
                    std::process::exit(2);
                }
                return iced::advanced::widget::operate(layout::Audit::default())
                    .map(Message::LayoutChecked);
            }
            Message::LayoutChecked(result) => {
                if let Err(error) = result {
                    eprintln!("Layout failed: {error}");
                    std::process::exit(2);
                }
                return iced::window::screenshot(self.main_window).map(Message::Captured);
            }
            Message::Captured(shot) => {
                if let Some(path) = &self.args.capture {
                    let result = (|| -> anyhow::Result<()> {
                        let file = std::fs::File::create(path)?;
                        let mut encoder =
                            png::Encoder::new(file, shot.size.width, shot.size.height);
                        encoder.set_color(png::ColorType::Rgba);
                        encoder.set_depth(png::BitDepth::Eight);
                        encoder.write_header()?.write_image_data(&shot.rgba)?;
                        Ok(())
                    })();
                    match result {
                        Ok(()) => println!(
                            "Rendered {} × {} to {}",
                            shot.size.width,
                            shot.size.height,
                            path.display()
                        ),
                        Err(e) => eprintln!("Capture failed: {e}"),
                    }
                }
                return iced::exit();
            }
        }
        Task::none()
    }
    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            iced::time::every(Duration::from_secs(self.refresh.tick_secs())).map(|_| Message::Poll),
            iced::event::listen_with(|event, _, id| Some(Message::Event(id, event))),
        ];
        if self.args.capture.is_none() {
            subscriptions.push(iced::time::every(Duration::from_secs(5)).map(|_| Message::Icon));
            subscriptions
                .push(iced::time::every(Duration::from_millis(500)).map(|_| Message::MenuTick));
        }
        if let Some(interval) = self.frame_interval() {
            subscriptions.push(iced::time::every(interval).map(|_| Message::Frame));
        }
        if self.args.capture.is_none()
            && self.focused
            && self.page == Page::Settings
            && self.settings_tab == settings::SettingsTab::Music
            && self.music.enabled
            && self.setup.is_none()
        {
            subscriptions
                .push(iced::time::every(Duration::from_millis(250)).map(|_| Message::MusicTick));
        }
        Subscription::batch(subscriptions)
    }
    fn shim_home(&self) -> Option<PathBuf> {
        self.crew_candidate
            .as_ref()
            .map(|l| l.home.clone())
            .or_else(|| self.cached_os_home.clone())
    }

    fn store_cached_quotas_scoped(
        &mut self,
        crew_owner: bool,
        mut quotas: trogdor::crew::Snapshot,
        scope: &accounts::QuotaRefreshScope,
    ) {
        let slot = if crew_owner {
            &mut self.native_quotas
        } else {
            &mut self.private_quotas
        };
        if let Some(existing) = slot {
            accounts::merge_quotas_scoped(existing, &quotas, scope);
            if let accounts::QuotaRefreshScope::Keys(keys) = scope {
                for key in keys {
                    if !existing.accounts.iter().any(|a| &a.key == key)
                        && let Some(q) = quotas.accounts.iter().find(|a| &a.key == key)
                    {
                        existing.accounts.push(q.clone());
                    }
                }
            }
        } else {
            if let accounts::QuotaRefreshScope::Keys(keys) = scope {
                quotas.accounts.retain(|a| keys.contains(&a.key));
            }
            *slot = Some(quotas);
        }
    }

    fn resolve_trogdor_cli_bin() -> Option<PathBuf> {
        let is_exec = |p: &std::path::Path| -> bool {
            let Ok(meta) = std::fs::metadata(p) else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                meta.is_file() && meta.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            {
                meta.is_file()
            }
        };
        let exe_name = if cfg!(windows) {
            "trogdor.exe"
        } else {
            "trogdor"
        };
        if let Ok(curr) = std::env::current_exe()
            && let Some(parent) = curr.parent()
        {
            let sibling = parent.join(exe_name);
            if is_exec(&sibling) {
                return Some(sibling);
            }
        }
        if let Some(home) = trogdor::shim::os_home_dir() {
            let local_bin = home.join(".local/bin").join(exe_name);
            if is_exec(&local_bin) {
                return Some(local_bin);
            }
        }
        trogdor::profiles::executable_named("trogdor").ok()
    }

    fn apply_capture_reset_credits_fixture(&mut self) {
        if !self.args.capture_reset_credits || self.args.capture.is_none() {
            return;
        }
        let now = now_ms();
        let mut codex_default: Option<trogdor::shim::ToolDefault> = None;
        let mut claude_default: Option<trogdor::shim::ToolDefault> = None;
        if let Some(inv) = &mut self.private_inventory {
            for a in &mut inv.accounts {
                if a.harness == "codex" && a.id == "personal" {
                    a.quota_status = "fresh".into();
                    a.reset_credits = Some(trogdor::quota::ResetCredits {
                        available_count: 2,
                        items: vec![
                            trogdor::quota::ResetCreditItem {
                                title: "Full reset (Weekly + 5 hr)".into(),
                                status: "available".into(),
                                expires_at_ms: Some(now + 14 * 86_400_000),
                                remaining_count: None,
                            },
                            trogdor::quota::ResetCreditItem {
                                title: "Full reset (Weekly + 5 hr)".into(),
                                status: "available".into(),
                                expires_at_ms: Some(now + 28 * 86_400_000),
                                remaining_count: None,
                            },
                        ],
                    });
                    codex_default = Some(trogdor::shim::ToolDefault {
                        account_key: format!("private:{}", a.key),
                        label: a.label.clone(),
                        env_home: a.root.clone(),
                        config_root: a.root.clone(),
                        set_at_ms: now,
                    });
                } else if a.harness == "claude" && a.id == "research" {
                    a.quota_status = "fresh".into();
                    a.limits = vec![
                        trogdor::usage::Limit {
                            label: "5-hour · All models".into(),
                            used_pct: 28.0,
                            reset_at: Some(now + 3 * 3_600_000 + 20 * 60_000),
                            observed_at: now,
                            local_budget: false,
                            unconfirmed: false,
                        },
                        trogdor::usage::Limit {
                            label: "Weekly · All models".into(),
                            used_pct: 61.0,
                            reset_at: Some(now + 5 * 86_400_000),
                            observed_at: now,
                            local_budget: false,
                            unconfirmed: false,
                        },
                    ];
                    a.extra_usage = Some(trogdor::quota::ExtraUsage {
                        is_enabled: true,
                        used_credits: Some(36.0),
                        monthly_limit: Some(200.0),
                        utilization_pct: Some(18.0),
                    });
                    claude_default = Some(trogdor::shim::ToolDefault {
                        account_key: format!("private:{}", a.key),
                        label: a.label.clone(),
                        env_home: a.root.clone(),
                        config_root: a.root.clone(),
                        set_at_ms: now,
                    });
                }
            }
        }
        if let Some(status) = &mut self.shim_status {
            if let Some(d) = codex_default {
                status.defaults.tools.insert("codex".into(), d);
            }
            if let Some(d) = claude_default {
                status.defaults.tools.insert("claude".into(), d);
            }
        }
    }

    fn capture_shim_needs_path_fixture() -> trogdor::shim::ShimSystemStatus {
        use std::collections::BTreeMap;
        use trogdor::shim::{
            ActiveDefaults, MasterShimState, PathResolutionState, SCHEMA_VERSION, ShimSystemStatus,
            ShimTool, ToolDefault, ToolShimStatus,
        };
        let mut defaults_map = BTreeMap::new();
        let agy_def = ToolDefault {
            account_key: "crew:antigravity:work".into(),
            label: "Antigravity · work".into(),
            env_home: PathBuf::from("/Users/demo/.crew-homes/antigravity-work"),
            config_root: PathBuf::from(
                "/Users/demo/.crew-homes/antigravity-work/.gemini/antigravity-cli",
            ),
            set_at_ms: 1_760_000_000_000,
        };
        let codex_def = ToolDefault {
            account_key: "private:codex:personal".into(),
            label: "Codex · personal".into(),
            env_home: PathBuf::from("/Users/demo/.codex-personal"),
            config_root: PathBuf::from("/Users/demo/.codex-personal"),
            set_at_ms: 1_760_000_000_000,
        };
        defaults_map.insert("antigravity".into(), agy_def.clone());
        defaults_map.insert("codex".into(), codex_def.clone());
        let tools = vec![
            ToolShimStatus {
                tool: ShimTool::Antigravity,
                shim_installed: true,
                path_state: PathResolutionState::Shadowed(PathBuf::from("/opt/homebrew/bin/agy")),
                real_binary: Some(PathBuf::from("/opt/homebrew/bin/agy")),
                default: Some(agy_def),
            },
            ToolShimStatus {
                tool: ShimTool::Claude,
                shim_installed: true,
                path_state: PathResolutionState::Shadowed(PathBuf::from(
                    "/opt/homebrew/bin/claude",
                )),
                real_binary: Some(PathBuf::from("/opt/homebrew/bin/claude")),
                default: None,
            },
            ToolShimStatus {
                tool: ShimTool::Codex,
                shim_installed: true,
                path_state: PathResolutionState::Shadowed(PathBuf::from("/opt/homebrew/bin/codex")),
                real_binary: Some(PathBuf::from("/opt/homebrew/bin/codex")),
                default: Some(codex_def),
            },
            ToolShimStatus {
                tool: ShimTool::Grok,
                shim_installed: true,
                path_state: PathResolutionState::Shadowed(PathBuf::from(
                    "/Users/demo/.trogdor/shims",
                )),
                real_binary: None,
                default: None,
            },
            ToolShimStatus {
                tool: ShimTool::Gemini,
                shim_installed: true,
                path_state: PathResolutionState::Shadowed(PathBuf::from(
                    "/opt/homebrew/bin/gemini",
                )),
                real_binary: Some(PathBuf::from("/opt/homebrew/bin/gemini")),
                default: None,
            },
        ];
        ShimSystemStatus {
            master: MasterShimState::NeedsPath,
            shims_dir: PathBuf::from("/Users/demo/.trogdor/shims"),
            path_snippet: trogdor::shim::path_export_snippet(),
            reload_snippet: "source ~/.zshrc".into(),
            defaults: ActiveDefaults {
                version: SCHEMA_VERSION,
                updated_at_ms: 1_760_000_000_000,
                tools: defaults_map,
            },
            defaults_error: None,
            path_diagnostic: Some(
                "agy resolves to /opt/homebrew/bin/agy ahead of ~/.trogdor/shims. Use Fix PATH (or 'trogdor shims fix-path') to move shims to the end of your shell profile."
                    .into(),
            ),
            tools,
        }
    }

    /// In-memory Maestro card. Capture never calls `detect_maestro_shim_status`.
    fn capture_maestro_fixture(
        kind: Option<CaptureMaestro>,
    ) -> trogdor::maestro::MaestroShimStatus {
        use trogdor::maestro::{
            MaestroConnection, ToolMaestroStatus, ToolWireState, maestro_tool_type,
        };
        use trogdor::shim::ShimTool;
        let connection = match kind {
            Some(CaptureMaestro::Connected) => MaestroConnection::Connected,
            Some(CaptureMaestro::Partial) => MaestroConnection::Partial,
            Some(CaptureMaestro::Missing) => MaestroConnection::NotInstalled,
            Some(CaptureMaestro::Disconnected) | None => MaestroConnection::Disconnected,
        };
        let home = PathBuf::from("/Users/demo");
        let maestro_dir = trogdor::maestro::default_maestro_dir(&home);
        let tools = ShimTool::ALL
            .into_iter()
            .map(|tool| {
                let state = match connection {
                    MaestroConnection::NotInstalled => ToolWireState::Unavailable,
                    MaestroConnection::Connected => ToolWireState::Shimmed,
                    MaestroConnection::Partial
                        if matches!(tool, ShimTool::Antigravity | ShimTool::Claude) =>
                    {
                        ToolWireState::Shimmed
                    }
                    MaestroConnection::Partial | MaestroConnection::Disconnected => {
                        ToolWireState::Unset
                    }
                };
                ToolMaestroStatus {
                    tool,
                    tool_type: maestro_tool_type(tool),
                    state,
                    env_bypass_vars: Vec::new(),
                }
            })
            .collect();
        trogdor::maestro::MaestroShimStatus {
            connection,
            config_path: maestro_dir.join(trogdor::maestro::AGENT_CONFIGS_FILE),
            maestro_dir,
            shims_dir: trogdor::shim::shims_dir(&home),
            tools,
        }
    }

    pub(crate) fn host_mutation_busy(&self) -> bool {
        self.uninstall_busy
            || self.reset_busy
            || self.shim_busy
            || self.maestro_busy
            || self.setup.as_ref().is_some_and(setup::Setup::is_locked)
    }

    fn close_add_account(&mut self) {
        self.add_account_open = false;
        self.add_account_name.clear();
        self.add_account_budget.clear();
        self.add_account_error = None;
        self.add_account_status = None;
        self.add_account_created = None;
    }

    pub(crate) fn add_account_blocker(&self) -> Option<String> {
        if self.args.demo {
            return Some(
                "Demo mode cannot add or sign in to real accounts. Launch Trogdor without --demo."
                    .into(),
            );
        }
        if self.args.capture.is_some() {
            return Some("Account creation is disabled during headless capture.".into());
        }
        if self.add_account_busy {
            return Some("Creating account… wait for the current request to finish.".into());
        }
        if self.routing_target.is_some() {
            return Some("Switching routing engine… wait for the engine change to finish.".into());
        }
        if self.routing_modal.is_some() {
            return Some("Close the routing dialog before managing accounts.".into());
        }
        if self.uninstall_busy {
            return Some("Wait for uninstall to finish before managing accounts.".into());
        }
        if self.reset_busy {
            return Some("Wait for system reset to finish before managing accounts.".into());
        }
        if self.shim_busy {
            return Some("Wait for PATH shim update to finish before managing accounts.".into());
        }
        if self.maestro_busy {
            return Some(
                "Wait for Maestro configuration update to finish before managing accounts.".into(),
            );
        }
        if self.setup.as_ref().is_some_and(setup::Setup::is_locked) {
            return Some(
                "Wait for the setup wizard action to finish before managing accounts.".into(),
            );
        }
        if self.busy {
            return Some("Wait for the current account action to finish.".into());
        }
        None
    }

    fn load_private_accounts(&mut self) -> Task<Message> {
        self.private_accounts_gen = self.private_accounts_gen.wrapping_add(1);
        let generation = self.private_accounts_gen;
        self.private_accounts_polling = true;
        let store = self.store.clone();
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || store.accounts())
                    .await
                    .map_err(|_| "Private account load stopped.".to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                (generation, res)
            },
            |(generation, res)| Message::PrivateAccountsLoaded(generation, res),
        )
    }

    pub(crate) fn is_waiting_auth(&self, id: &str) -> bool {
        self.waiting_auth
            .as_ref()
            .is_some_and(|(waiting_id, started)| {
                waiting_id == id && started.elapsed() <= WAIT_AUTH_TIMEOUT
            })
    }

    pub(crate) fn private_auth_detail(
        &self,
        id: &str,
    ) -> Option<&trogdor::onboarding::AuthVerification> {
        self.private_auth_details.get(id)
    }

    fn poll_waiting_auth(&mut self) -> Task<Message> {
        if self.args.demo || self.args.capture.is_some() || self.waiting_auth_polling {
            return Task::none();
        }
        let Some((id, started)) = self.waiting_auth.clone() else {
            return Task::none();
        };
        if started.elapsed() > WAIT_AUTH_TIMEOUT {
            self.waiting_auth = None;
            return Task::none();
        }
        self.waiting_auth_polling = true;
        let s = self.store.clone();
        Task::perform(
            async move {
                let verify_id = id.clone();
                let res = tokio::task::spawn_blocking(move || {
                    trogdor::onboarding::verify_account(&s, &verify_id)
                })
                .await
                .map_err(|_| "Credential verification could not finish.".to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
                (id, res)
            },
            |(id, res)| Message::WaitingAuthChecked(id, res),
        )
    }

    fn force_private_quota_refresh_batch(&mut self, account_ids: &[String]) -> Task<Message> {
        if account_ids.is_empty() {
            return Task::none();
        }
        self.quota_refresh_pending[1] = true;
        let any_in_inventory = self.private_inventory.as_ref().is_some_and(|s| {
            account_ids
                .iter()
                .any(|id| s.accounts.iter().any(|a| a.id == *id))
        });
        if any_in_inventory {
            self.load_quotas(false)
        } else {
            Task::none()
        }
    }

    fn force_private_quota_refresh(&mut self, account_id: &str) -> Task<Message> {
        self.quota_refresh_pending[1] = true;
        let in_inventory = self
            .private_inventory
            .as_ref()
            .is_some_and(|s| s.accounts.iter().any(|a| a.id == account_id));
        if in_inventory {
            self.load_quotas(false)
        } else {
            Task::none()
        }
    }

    fn apply_auth_verification(
        &mut self,
        v: trogdor::onboarding::AuthVerification,
        background: bool,
    ) -> Task<Message> {
        self.private_auth_details
            .insert(v.account_id.clone(), v.clone());
        if v.authenticated {
            if self
                .waiting_auth
                .as_ref()
                .is_some_and(|(w, _)| w == &v.account_id)
            {
                self.waiting_auth = None;
            }
            if let Some(acct) = self
                .private_accounts
                .iter_mut()
                .find(|a| a.id == v.account_id)
            {
                acct.authenticated = true;
            }
            if let Some(view) = self
                .snapshot
                .as_mut()
                .and_then(|s| s.accounts.iter_mut().find(|a| a.account.id == v.account_id))
            {
                view.account.authenticated = true;
            }
            self.error = None;
            let notice = format!("{}: {}", v.account_id, v.detail);
            self.notice = Some(notice.clone());
            if self
                .add_account_created
                .as_ref()
                .is_some_and(|(_, id)| id == &v.account_id)
            {
                self.close_add_account();
            } else if self.add_account_open {
                self.add_account_error = None;
                self.add_account_status = Some(notice);
            }
            let refresh = self.refresh_private_accounts();
            let quotas = self.force_private_quota_refresh(&v.account_id);
            return Task::batch([refresh, quotas]);
        }
        if background {
            return Task::none();
        }
        self.error = None;
        let notice = format!("{}: {}", v.account_id, v.detail);
        self.notice = Some(notice);
        if self.add_account_open {
            self.add_account_error = None;
            self.add_account_status = Some(format!(
                "Sign-in not detected yet for {}: {}. Complete sign-in in your terminal, then click Verify sign-in again.",
                v.account_id, v.detail
            ));
        }
        self.refresh_private_accounts()
    }

    pub(crate) fn refresh_private_accounts(&mut self) -> Task<Message> {
        let inv_task = if self.routing_mode() == RoutingMode::Standalone {
            if self.usage_polling {
                self.usage_refresh_pending = true;
                Task::none()
            } else {
                self.initial_private_usage(true)
            }
        } else if self.inventory_polling {
            self.inventory_refresh_pending = true;
            Task::none()
        } else {
            self.load_inventory(true)
        };
        let load_task = self.load(false);
        let accounts_task = self.load_private_accounts();
        Task::batch([load_task, inv_task, accounts_task])
    }

    pub(crate) fn private_account_auth_ready(&self, id: &str) -> Option<&Account> {
        self.snapshot
            .as_ref()
            .and_then(|s| {
                s.accounts
                    .iter()
                    .find(|v| v.account.id == id)
                    .map(|v| &v.account)
            })
            .or_else(|| self.private_accounts.iter().find(|a| a.id == id))
    }

    fn dismiss_setup(&mut self) -> bool {
        if self.setup.as_ref().is_some_and(setup::Setup::is_locked) {
            return false;
        }
        if let Some(setup) = self.setup.take()
            && !self.args.demo
            && self.args.capture.is_none()
        {
            let already_completed = trogdor::setup_wizard::read_setup_state(&self.store)
                .ok()
                .flatten()
                .and_then(|s| s.completed_at_ms)
                .is_some();
            if setup.auto_launched || !already_completed {
                let _ = trogdor::setup_wizard::mark_skipped(&self.store, setup.step);
            }
        }
        true
    }

    fn close_setup_skipped(&mut self) {
        if self.setup.is_some() && self.dismiss_setup() {
            self.page = Page::Accounts;
        }
    }

    fn load_uninstall_preview(&mut self) -> Task<Message> {
        self.uninstall_busy = true;
        self.uninstall_error = None;
        self.uninstall_outcome = None;
        self.uninstall_reload_copied = false;
        let store = self.store.clone();
        let purge_defaults = self.uninstall_purge_defaults;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    trogdor::setup_wizard::plan_uninstall(
                        &store,
                        trogdor::setup_wizard::UninstallOptions {
                            dry_run: true,
                            purge_defaults,
                            purge_data: false,
                            stop_monitor: true,
                        },
                    )
                })
                .await
                .unwrap_or_else(|_| trogdor::setup_wizard::UninstallPlan {
                    steps: Vec::new(),
                    preserves_note:
                        "Native provider accounts and credentials are always preserved.".into(),
                    manual_app_removal_hint: trogdor::setup_wizard::manual_app_removal_hint(),
                })
            },
            Message::UninstallPreviewLoaded,
        )
    }

    fn load_reset_system_preview(&mut self) -> Task<Message> {
        self.reset_busy = true;
        self.reset_error = None;
        self.reset_outcome = None;
        self.reset_reload_copied = false;
        let data_dir = self.store.root.clone();
        let remove_extra_profiles = self.reset_remove_extra_profiles;
        let remove_extra_keychain = self.reset_remove_extra_keychain;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    trogdor::setup_wizard::plan_reset_system_at_data_dir(
                        &data_dir,
                        trogdor::setup_wizard::ResetSystemOptions {
                            dry_run: true,
                            remove_extra_profiles,
                            remove_extra_keychain,
                            stop_monitor: true,
                            allow_active_desktop: true,
                        },
                    )
                })
                .await
                .unwrap_or_else(|_| trogdor::setup_wizard::ResetSystemPlan {
                    steps: Vec::new(),
                    extra_profiles: Vec::new(),
                    keychain_services: Vec::new(),
                    preserves_note:
                        "Native single-account logins (~/.claude, ~/.codex, ~/.grok, ~/.gemini, default Keychain) are NEVER touched."
                            .into(),
                })
            },
            Message::ResetSystemPreviewLoaded,
        )
    }

    /// In-memory environment fixture for Setup Wizard GPU captures. Never probes host filesystem or Maestro.
    fn capture_setup_env_fixture() -> trogdor::setup_wizard::EnvironmentScan {
        use trogdor::setup_wizard::{EnvironmentScan, HarnessScanItem};
        use trogdor::shim::{PathResolutionState, ShimTool};
        let shim_status = Self::capture_shim_needs_path_fixture();
        let maestro_status = Self::capture_maestro_fixture(Some(CaptureMaestro::Disconnected));
        EnvironmentScan {
            posix_shims_supported: cfg!(unix),
            home_dir: Some(PathBuf::from("/Users/demo")),
            crew_detected: true,
            maestro_detected: true,
            maestro_shims_enabled: false,
            shim_status: Some(shim_status),
            maestro_status: Some(maestro_status),
            harnesses: vec![
                HarnessScanItem {
                    tool: ShimTool::Antigravity,
                    display_name: "Antigravity".into(),
                    binary_name: "agy".into(),
                    detected_path: Some(PathBuf::from("/opt/homebrew/bin/agy")),
                    state: PathResolutionState::Shimmed,
                    active_default: Some("Antigravity · work".into()),
                },
                HarnessScanItem {
                    tool: ShimTool::Claude,
                    display_name: "Claude".into(),
                    binary_name: "claude".into(),
                    detected_path: Some(PathBuf::from("/opt/homebrew/bin/claude")),
                    state: PathResolutionState::Shadowed(PathBuf::from("/opt/homebrew/bin/claude")),
                    active_default: None,
                },
                HarnessScanItem {
                    tool: ShimTool::Codex,
                    display_name: "Codex".into(),
                    binary_name: "codex".into(),
                    detected_path: Some(PathBuf::from("/opt/homebrew/bin/codex")),
                    state: PathResolutionState::NotInstalled,
                    active_default: None,
                },
                HarnessScanItem {
                    tool: ShimTool::Grok,
                    display_name: "Grok".into(),
                    binary_name: "grok".into(),
                    detected_path: None,
                    state: PathResolutionState::NotInstalled,
                    active_default: None,
                },
                HarnessScanItem {
                    tool: ShimTool::Gemini,
                    display_name: "Gemini".into(),
                    binary_name: "gemini".into(),
                    detected_path: Some(PathBuf::from("/opt/homebrew/bin/gemini")),
                    state: PathResolutionState::NotInstalled,
                    active_default: None,
                },
            ],
            shell_reload_hint: "source ~/.zshrc".into(),
            discovery: trogdor::discovery::Discovery::default(),
        }
    }

    /// In-memory clean uninstall preview fixture for GPU captures. Never inspects host files.
    fn capture_uninstall_plan_fixture() -> trogdor::setup_wizard::UninstallPlan {
        use trogdor::setup_wizard::{UninstallPlan, UninstallStep};
        UninstallPlan {
            steps: vec![
                UninstallStep {
                    id: "stop_monitor".into(),
                    label: "Stop background monitor".into(),
                    detail: "Stop the Trogdor background monitor. Running AI CLI processes continue untouched.".into(),
                    will_modify: true,
                },
                UninstallStep {
                    id: "revert_maestro".into(),
                    label: "Revert Maestro provider shims".into(),
                    detail: "Restore prior Maestro provider customPath settings in ~/Library/Application Support/maestro/agent-configs.json.".into(),
                    will_modify: true,
                },
                UninstallStep {
                    id: "uninstall_shims".into(),
                    label: "Remove PATH shims and shell profile block".into(),
                    detail: "Remove 5 Trogdor shim(s) from ~/.trogdor/shims and strip '# >>> trogdor shims >>>' blocks.".into(),
                    will_modify: true,
                },
                UninstallStep {
                    id: "purge_defaults".into(),
                    label: "Clear saved system defaults".into(),
                    detail: "Preserved unless 'Also clear saved default accounts' is checked.".into(),
                    will_modify: false,
                },
                UninstallStep {
                    id: "clear_setup_state".into(),
                    label: "Clear setup wizard state".into(),
                    detail: "Remove setup-state.json.".into(),
                    will_modify: true,
                },
            ],
            preserves_note: "Native provider profiles and credentials (~/.claude, ~/.codex, ~/.gemini, ~/.grok, ~/.antigravity) and running AI CLI processes are always preserved.".into(),
            manual_app_removal_hint: trogdor::setup_wizard::manual_app_removal_hint(),
        }
    }
}

fn precanonicalize_shim_status_blocking(status: &mut trogdor::shim::ShimSystemStatus) {
    for entry in status.defaults.tools.values_mut() {
        entry.config_root =
            trogdor::handoff::precanonicalize_safe_path_blocking(&entry.config_root);
        entry.env_home = trogdor::handoff::precanonicalize_safe_path_blocking(&entry.env_home);
    }
    for ts in &mut status.tools {
        if let Some(d) = &mut ts.default {
            d.config_root = trogdor::handoff::precanonicalize_safe_path_blocking(&d.config_root);
            d.env_home = trogdor::handoff::precanonicalize_safe_path_blocking(&d.env_home);
        }
    }
}

fn format_maestro_default_sync_note(
    cleared_auto: usize,
    remaining_pinned: usize,
    resumed_auto_runs: usize,
) -> String {
    let mut parts = Vec::new();
    if cleared_auto > 0 {
        let noun = if cleared_auto == 1 { "agent" } else { "agents" };
        parts.push(format!(
            "Updated {cleared_auto} Maestro {noun} to follow the new default."
        ));
    }
    if remaining_pinned > 0 {
        let noun = if remaining_pinned == 1 {
            "agent keeps its manual pin"
        } else {
            "agents keep their manual pins"
        };
        parts.push(format!("{remaining_pinned} Maestro {noun}."));
    }
    if resumed_auto_runs > 0 {
        let noun = if resumed_auto_runs == 1 {
            "Auto Run"
        } else {
            "Auto Runs"
        };
        parts.push(format!(
            "Resumed {resumed_auto_runs} limit-paused Maestro {noun}."
        ));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" {}", parts.join(" "))
    }
}

impl App {
    fn load_shim_status(&mut self) -> Task<Message> {
        if self.args.demo || self.host_mutation_busy() || self.shim_loading {
            return Task::none();
        }
        let Some(home) = self.shim_home() else {
            return Task::none();
        };
        self.shim_loading = true;
        self.shim_generation = self.shim_generation.wrapping_add(1);
        let epoch = self.shim_generation;
        let data_dir = self.store.root.clone();
        Task::perform(
            async move {
                let loaded = tokio::task::spawn_blocking(move || {
                    let (mut status, probed) =
                        trogdor::shim::inspect_status_live_with_path(&data_dir, &home);
                    precanonicalize_shim_status_blocking(&mut status);
                    (status, probed)
                })
                .await
                .ok();
                (epoch, loaded)
            },
            |(epoch, loaded)| Message::ShimStatusLoaded(epoch, loaded),
        )
    }

    /// Read Maestro provider paths off the UI thread. Demo and capture never probe.
    fn load_maestro_status(&mut self) -> Task<Message> {
        if self.args.demo
            || self.args.capture.is_some()
            || self.host_mutation_busy()
            || self.maestro_loading
        {
            return Task::none();
        }
        let Some(home) = self.shim_home() else {
            self.maestro_error = Some("Could not locate your home directory.".into());
            return Task::none();
        };
        let maestro_dir = trogdor::maestro::default_maestro_dir(&home);
        self.maestro_loading = true;
        self.maestro_generation = self.maestro_generation.wrapping_add(1);
        let epoch = self.maestro_generation;
        Task::perform(
            async move {
                let loaded = tokio::task::spawn_blocking(move || {
                    trogdor::maestro::detect_maestro_shim_status(&home, &maestro_dir)
                        .map_err(|err| err.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("Maestro status check stopped.".into()));
                (epoch, loaded)
            },
            |(epoch, loaded)| Message::MaestroStatusLoaded(epoch, loaded),
        )
    }

    fn start_maestro_op(&mut self, enable: bool) -> Task<Message> {
        if self.host_mutation_busy() || self.args.demo || self.args.capture.is_some() {
            return Task::none();
        }
        let Some(home) = self.shim_home() else {
            self.maestro_error = Some("Could not locate your home directory.".into());
            return Task::none();
        };
        let maestro_dir = trogdor::maestro::default_maestro_dir(&home);
        self.maestro_busy = true;
        self.maestro_connecting = enable;
        self.maestro_loading = false;
        self.maestro_generation = self.maestro_generation.wrapping_add(1);
        self.maestro_switch_error_sticky = false;
        self.maestro_error = None;
        let epoch = self.maestro_generation;
        Task::perform(
            async move {
                let result = tokio::task::spawn_blocking(move || {
                    let status = if enable {
                        trogdor::maestro::enable_maestro_shims(&home, &maestro_dir)?
                    } else {
                        trogdor::maestro::disable_maestro_shims(&home, &maestro_dir)?
                    };
                    let msg = if enable {
                        "Maestro is connected. New turns use Trogdor's system default. Already-running agents stay pinned."
                    } else {
                        "Disconnected Maestro. New turns use Maestro's own discovery. Already-running agents stay pinned."
                    };
                    Ok::<_, anyhow::Error>((msg.to_string(), status))
                })
                .await
                .map_err(|_| "Maestro update stopped.".to_string())
                .and_then(|inner| inner.map_err(|err| err.to_string()));
                (epoch, result)
            },
            |(epoch, result)| Message::MaestroActionDone(epoch, result),
        )
    }

    fn load_maestro_fleet(&mut self, force: bool) -> Task<Message> {
        if self.maestro_fleet_loading {
            return Task::none();
        }
        if self.args.demo || self.args.capture.is_some() {
            if self.maestro_fleet.is_none() || force {
                let (fleet, history) = maestro_view::demo_maestro_fleet(now_ms());
                self.maestro_fleet = Some(fleet);
                self.maestro_switch_history = history;
                self.maestro_fleet_polled = Some(Instant::now());
            }
            return Task::none();
        }
        if !force
            && self
                .maestro_fleet_polled
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
        {
            return Task::none();
        }
        let Some(home) = self.shim_home() else {
            return Task::none();
        };
        self.maestro_fleet_loading = true;
        let data_dir = self.store.root.clone();
        let maestro_dir = trogdor::maestro::default_maestro_dir(&home);
        let active_defaults = self
            .shim_status
            .as_ref()
            .map(|s| s.defaults.clone())
            .unwrap_or_else(|| trogdor::shim::ActiveDefaults::empty(now_ms()));
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let now = now_ms();
                    let mut fleet = trogdor::maestro::collect_maestro_fleet(
                        &home,
                        &data_dir,
                        &maestro_dir,
                        &active_defaults,
                        now,
                    );
                    for agent in &mut fleet.agents {
                        if let Some(root) = &agent.bound_config_root {
                            agent.bound_config_root =
                                Some(trogdor::handoff::precanonicalize_safe_path_blocking(root));
                        }
                    }
                    let history = trogdor::maestro::read_maestro_switch_history(&data_dir);
                    Ok::<_, anyhow::Error>((fleet, history))
                })
                .await
                .map_err(|_| "Maestro fleet scan stopped.".to_string())
                .and_then(|inner| inner.map_err(|e| e.to_string()))
            },
            |res| Message::Maestro(maestro_view::MaestroAction::FleetLoaded(res)),
        )
    }

    fn poll_maestro_fleet_if_needed(&mut self) -> Task<Message> {
        if self.args.demo || self.args.capture.is_some() || self.maestro_fleet_loading {
            return Task::none();
        }
        let connected = self
            .maestro_status
            .as_ref()
            .is_some_and(|s| s.connection == trogdor::maestro::MaestroConnection::Connected);
        let active_need = self.page == Page::Maestro
            || self.status_bar_view == trogdor::model::StatusBarView::Maestro
            || self.tray_view == trogdor::model::StatusBarView::Maestro
            || !self.maestro_pending_switches.is_empty()
            || (self.maestro_auto_switch_enabled && connected);
        if !active_need {
            return Task::none();
        }
        let min_gap = if self.page == Page::Maestro || !self.maestro_pending_switches.is_empty() {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(15)
        };
        if self
            .maestro_fleet_polled
            .is_some_and(|t| t.elapsed() < min_gap)
        {
            return Task::none();
        }
        self.load_maestro_fleet(true)
    }

    fn dispatch_maestro_switch(
        &mut self,
        pending: trogdor::maestro::PendingMaestroSwitch,
        agent_is_busy: bool,
    ) -> Task<Message> {
        let Some(home) = self.shim_home() else {
            self.maestro_error = Some("Could not locate your home directory.".into());
            return Task::none();
        };
        let agent_id = pending.agent_id.clone();
        if !self.maestro_switch_busy.insert(agent_id.clone()) {
            return Task::none();
        }
        let data_dir = self.store.root.clone();
        let maestro_dir = trogdor::maestro::default_maestro_dir(&home);
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || {
                    trogdor::maestro::execute_maestro_agent_switch(
                        &home,
                        &data_dir,
                        &maestro_dir,
                        &pending,
                        agent_is_busy,
                        now_ms(),
                    )
                    .map_err(|e| e.to_string())
                })
                .await
                .map_err(|_| "Maestro switch task stopped.".to_string())
                .and_then(|inner| inner);
                (agent_id, res)
            },
            |(id, res)| Message::Maestro(maestro_view::MaestroAction::SwitchDone(id, res)),
        )
    }

    fn is_maestro_tool_shimmed(&self, tool: trogdor::shim::ShimTool) -> bool {
        self.maestro_status.as_ref().is_some_and(|status| {
            status
                .tools
                .iter()
                .any(|t| t.tool == tool && t.state == trogdor::maestro::ToolWireState::Shimmed)
        })
    }

    fn maestro_agent_bound_key(&self, agent: &trogdor::maestro::MaestroAgentInfo) -> String {
        let local_accounts = self.collect_local_accounts_indexed();
        if let Some((full_key, _)) = maestro_view::resolve_bound_account(agent, &local_accounts) {
            return full_key.to_string();
        }
        agent.bound_account_key.clone().unwrap_or_default()
    }

    fn validate_pending_maestro_switch(
        &self,
        agent: &trogdor::maestro::MaestroAgentInfo,
        pending: &trogdor::maestro::PendingMaestroSwitch,
        local_accounts: &[(String, &trogdor::crew::Account)],
    ) -> Result<(), String> {
        let (target_tool, target_account, is_cross) = match &pending.kind {
            trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount { target } => {
                (pending.from_tool, target, false)
            }
            trogdor::maestro::PendingMaestroSwitchKind::CrossProvider {
                target_tool,
                target_account,
                ..
            } => (*target_tool, target_account, true),
        };
        if is_cross && !self.is_maestro_tool_shimmed(target_tool) {
            return Err(format!(
                "Cancelled queued switch for {}: {} is not shimmed in Maestro.",
                appearance::compact(&pending.agent_name, 32),
                target_tool.display_name()
            ));
        }
        let target_match = local_accounts.iter().find(|(full_key, acc)| {
            acc.harness == target_tool.provider_key()
                && (full_key == &target_account.account_key
                    || maestro_view::roots_match(&acc.root, &target_account.config_root))
        });
        let Some((target_full_key, target_acc)) = target_match else {
            return Err(format!(
                "Cancelled queued switch for {}: target account {} is no longer available.",
                appearance::compact(&pending.agent_name, 32),
                appearance::compact(&target_account.label, 32)
            ));
        };
        if !is_cross
            && target_tool == trogdor::shim::ShimTool::Claude
            && let Some((bound_key, bound_acc)) =
                maestro_view::resolve_bound_account(agent, local_accounts)
        {
            if target_full_key == bound_key
                || maestro_view::roots_match(&target_acc.root, &bound_acc.root)
            {
                return Err(format!(
                    "Cancelled queued switch for {}: agent is already bound to {}.",
                    appearance::compact(&pending.agent_name, 32),
                    appearance::compact(&target_acc.label, 32)
                ));
            }
            if trogdor::handoff::cached_claude_uuids_match(
                target_acc.account_uuid.as_deref(),
                bound_acc.account_uuid.as_deref(),
            ) {
                return Err(format!(
                    "Cancelled queued switch for {}: {} shares the same Anthropic login as {}.",
                    appearance::compact(&pending.agent_name, 32),
                    appearance::compact(&target_acc.label, 32),
                    appearance::compact(&bound_acc.label, 32)
                ));
            }
        }
        Ok(())
    }

    fn duplicate_claude_siblings(
        &self,
        full_key: &str,
        acc: &trogdor::crew::Account,
    ) -> Vec<String> {
        let mut siblings = std::collections::BTreeSet::new();
        for raw in &acc.duplicate_identity_of {
            let cleaned = appearance::compact(raw, 40);
            if !cleaned.is_empty() {
                siblings.insert(cleaned);
            }
        }
        if acc.harness == "claude"
            && let Some(uuid) = acc
                .account_uuid
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
        {
            for (prefix, snap) in [
                (
                    "crew",
                    self.crew_inventory.as_ref().or(self.crew_snapshot.as_ref()),
                ),
                ("private", self.private_inventory.as_ref()),
            ] {
                let Some(snap) = snap else { continue };
                for other in &snap.accounts {
                    let other_key = format!("{prefix}:{}", other.key);
                    if other_key == full_key
                        || self.removed_accounts.contains(&other_key)
                        || other.harness != "claude"
                    {
                        continue;
                    }
                    if other.account_uuid.as_deref().map(str::trim) == Some(uuid) {
                        let raw_name = if other.label.trim().is_empty() {
                            other.key.as_str()
                        } else {
                            other.label.as_str()
                        };
                        let cleaned = appearance::compact(raw_name, 40);
                        if !cleaned.is_empty() {
                            siblings.insert(cleaned);
                        }
                    }
                }
            }
        }
        siblings.into_iter().collect()
    }

    fn evaluate_maestro_switches(&mut self) -> Task<Message> {
        if self.args.demo
            || self.args.capture.is_some()
            || self.host_mutation_busy()
            || self.routing_mode() != RoutingMode::Standalone
            || self.routing_target.is_some()
        {
            return Task::none();
        }
        let Some(fleet) = self.maestro_fleet.clone() else {
            return Task::none();
        };

        let mut tasks = Vec::new();

        // 1. Drain any queued between-turns switches once the agent is idle, re-validating
        //    target existence, Claude UUID distinctness, and Maestro shim wiring first.
        let queued: Vec<(String, trogdor::maestro::PendingMaestroSwitch)> = self
            .maestro_pending_switches
            .iter()
            .filter(|(id, _)| !self.maestro_switch_busy.contains(*id))
            .map(|(id, sw)| (id.clone(), sw.clone()))
            .collect();
        let mut drain_ready: Vec<trogdor::maestro::PendingMaestroSwitch> = Vec::new();
        let mut drain_remove_remote: Vec<String> = Vec::new();
        let mut drain_invalid: Vec<(String, String)> = Vec::new();
        {
            let local_accounts = self.collect_local_accounts_indexed();
            for (agent_id, pending) in queued {
                let Some(agent) = fleet.agents.iter().find(|a| a.id == agent_id) else {
                    continue;
                };
                if agent.remote {
                    drain_remove_remote.push(agent_id);
                    continue;
                }
                if !agent.busy {
                    match self.validate_pending_maestro_switch(agent, &pending, &local_accounts) {
                        Ok(()) => drain_ready.push(pending),
                        Err(reason) => drain_invalid.push((agent_id, reason)),
                    }
                }
            }
        }
        for agent_id in drain_remove_remote {
            self.maestro_pending_switches.remove(&agent_id);
        }
        let mut drain_cancelled = std::collections::BTreeSet::new();
        for (agent_id, reason) in drain_invalid {
            self.maestro_pending_switches.remove(&agent_id);
            drain_cancelled.insert(agent_id);
            self.maestro_error = Some(reason);
            self.maestro_switch_error_sticky = true;
        }
        for pending in drain_ready {
            tasks.push(self.dispatch_maestro_switch(pending, false));
        }

        // 2. Automatic quota-exhaustion switching (fail-closed: fresh verified quota only).
        let connected = self
            .maestro_status
            .as_ref()
            .is_some_and(|s| s.connection == trogdor::maestro::MaestroConnection::Connected);
        if self.maestro_auto_switch_enabled && !self.policy.paused && connected {
            let now = now_ms();
            let candidates = self.handoff_candidates();
            let candidate_uuids = self.handoff_candidate_uuids(&candidates);
            let policy = self.effective_policy();
            let stale_after_ms = i64::try_from(policy.stale_after_secs)
                .unwrap_or(180)
                .saturating_mul(1_000);
            let mut to_enqueue: Vec<(trogdor::maestro::PendingMaestroSwitch, bool)> = Vec::new();
            let mut cleared_failed: Vec<String> = Vec::new();
            {
                let local_accounts = self.collect_local_accounts_indexed();

                for agent in &fleet.agents {
                    if agent.remote || !agent.auto_switch || drain_cancelled.contains(&agent.id) {
                        continue;
                    }
                    let Some(from_tool) = agent.shim_tool else {
                        continue;
                    };
                    if self.maestro_pending_switches.contains_key(&agent.id)
                        || self.maestro_switch_busy.contains(&agent.id)
                    {
                        continue;
                    }
                    let Some((bound_full_key, bound_acc)) =
                        maestro_view::resolve_bound_account(agent, &local_accounts)
                    else {
                        continue;
                    };
                    if let Some(failed_key) = self.maestro_failed_switches.get(&agent.id) {
                        if failed_key == bound_full_key {
                            // Never auto-replay a failed switch while the agent stays on the same bound account.
                            continue;
                        }
                        cleared_failed.push(agent.id.clone());
                    }
                    let accounts::QuotaDisplayState::Fresh(primary_used) =
                        accounts::classify_quota(bound_acc, now)
                    else {
                        continue;
                    };
                    // Enforce policy.stale_after_secs on primary limits (INV-STANDBY-01).
                    let primary = accounts::primary_quota_limits(bound_acc);
                    if primary.is_empty()
                        || !primary.iter().all(|l| {
                            l.observed_at > 0 && now.saturating_sub(l.observed_at) <= stale_after_ms
                        })
                    {
                        continue;
                    }
                    let Some(from_harness) =
                        trogdor::harvest::Harness::parse(from_tool.provider_key())
                    else {
                        continue;
                    };
                    let threshold = policy
                        .effective_provider_threshold(from_harness.into())
                        .min(trogdor::handoff::HARD_LIMIT_PCT);
                    if primary_used < threshold {
                        continue;
                    }
                    let Ok(rec) = trogdor::handoff::recommend_destination_with_cached_uuids(
                        bound_full_key,
                        Some(&bound_acc.root),
                        from_harness,
                        bound_acc.account_uuid.as_deref(),
                        &candidates,
                        &candidate_uuids,
                        &policy,
                        now,
                    ) else {
                        continue;
                    };
                    let Some(dest_cand) =
                        candidates.iter().find(|c| c.account_key == rec.account_key)
                    else {
                        continue;
                    };
                    let target_default = trogdor::shim::ToolDefault {
                        account_key: dest_cand.account_key.clone(),
                        label: dest_cand.label.clone(),
                        env_home: dest_cand.env_home.clone(),
                        config_root: dest_cand.config_root.clone(),
                        set_at_ms: now,
                    };
                    let kind = if !rec.cross_harness {
                        if from_tool == trogdor::shim::ShimTool::Claude
                            && let Some(bound_uuid) = bound_acc
                                .account_uuid
                                .as_deref()
                                .map(str::trim)
                                .filter(|u| !u.is_empty())
                            && local_accounts.iter().any(|(k, acc)| {
                                k == &dest_cand.account_key
                                    && acc.account_uuid.as_deref().map(str::trim)
                                        == Some(bound_uuid)
                            })
                        {
                            continue;
                        }
                        trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount {
                            target: target_default,
                        }
                    } else {
                        // Never auto-dispatch cross-provider `--convert` when confirmation is required
                        // or when the target tool is not shimmed in Maestro.
                        if rec.requires_confirmation {
                            continue;
                        }
                        let provider_pol = policy.provider_policy(from_harness.into());
                        if matches!(
                            provider_pol.handoff,
                            trogdor::model::HandoffScope::SingleProviderOnly
                        ) {
                            continue;
                        }
                        let Some(target_tool) =
                            trogdor::shim::ShimTool::parse(rec.harness.as_str())
                        else {
                            continue;
                        };
                        if !self.is_maestro_tool_shimmed(target_tool) {
                            continue;
                        }
                        trogdor::maestro::PendingMaestroSwitchKind::CrossProvider {
                            target_tool,
                            target_account: target_default,
                            convert_context: true,
                        }
                    };
                    let pending = trogdor::maestro::PendingMaestroSwitch {
                        agent_id: agent.id.clone(),
                        agent_name: agent.name.clone(),
                        from_tool,
                        from_account_label: bound_acc.label.clone(),
                        kind,
                        reason: format!(
                            "Auto-switch: {} reached {:.0}% used (threshold {:.0}%).",
                            bound_acc.label, primary_used, threshold
                        ),
                        queued_at_ms: now,
                        auto_triggered: true,
                    };
                    to_enqueue.push((pending, agent.busy));
                }
            }
            for id in cleared_failed {
                self.maestro_failed_switches.remove(&id);
            }
            for (pending, is_busy) in to_enqueue {
                let id = pending.agent_id.clone();
                self.maestro_pending_switches.insert(id, pending.clone());
                if !is_busy {
                    tasks.push(self.dispatch_maestro_switch(pending, false));
                }
            }
        }

        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    fn handle_maestro_action(&mut self, action: maestro_view::MaestroAction) -> Task<Message> {
        use maestro_view::MaestroAction;
        match action {
            MaestroAction::RefreshFleet => {
                self.maestro_switch_error_sticky = false;
                self.maestro_error = None;
                return self.load_maestro_fleet(true);
            }
            MaestroAction::FleetLoaded(result) => {
                self.maestro_fleet_loading = false;
                self.maestro_fleet_polled = Some(Instant::now());
                match result {
                    Ok((fleet, history)) => {
                        self.maestro_fleet = Some(fleet);
                        self.maestro_switch_history = history;
                        if !self.maestro_switch_error_sticky {
                            self.maestro_error = None;
                        }
                        return self.evaluate_maestro_switches();
                    }
                    Err(e) => {
                        self.maestro_error = Some(e);
                    }
                }
            }
            MaestroAction::SelectSubTab(tab) => {
                self.maestro_sub_tab = tab;
            }
            MaestroAction::SelectFilter(filter) => {
                self.maestro_filter = filter;
                self.maestro_page = 0;
            }
            MaestroAction::SelectProvider(provider) => {
                self.maestro_provider_filter = provider;
                self.maestro_page = 0;
            }
            MaestroAction::SearchChanged(search) => {
                self.maestro_search = search;
                self.maestro_page = 0;
            }
            MaestroAction::ClearFilters => {
                self.maestro_filter = maestro_view::MaestroFilter::All;
                self.maestro_provider_filter = "All providers".into();
                self.maestro_search.clear();
                self.maestro_page = 0;
            }
            MaestroAction::PageDelta(delta) => {
                if delta < 0 {
                    self.maestro_page = self.maestro_page.saturating_sub(delta.unsigned_abs());
                } else {
                    self.maestro_page = self.maestro_page.saturating_add(delta as usize);
                }
            }
            MaestroAction::ToggleGlobalAutoSwitch(enabled) => {
                if self.host_mutation_busy()
                    || self.args.demo
                    || self.routing_target.is_some()
                    || self.routing_mode() != RoutingMode::Standalone
                {
                    return Task::none();
                }
                self.maestro_auto_switch_enabled = enabled;
                if enabled {
                    return self.evaluate_maestro_switches();
                }
            }
            MaestroAction::ToggleAgentAutoSwitch(agent_id, enabled) => {
                if self.host_mutation_busy()
                    || self.args.demo
                    || self.routing_target.is_some()
                    || self.routing_mode() != RoutingMode::Standalone
                {
                    return Task::none();
                }
                if let Some(fleet) = &mut self.maestro_fleet
                    && let Some(agent) = fleet.agents.iter_mut().find(|a| a.id == agent_id)
                {
                    agent.auto_switch = enabled;
                }
                if self.args.capture.is_some() {
                    return Task::none();
                }
                let data_dir = self.store.root.clone();
                let id_for_task = agent_id.clone();
                return Task::perform(
                    async move {
                        let res = tokio::task::spawn_blocking(move || {
                            let now = now_ms();
                            trogdor::shim::set_maestro_agent_auto_switch(
                                &data_dir,
                                &id_for_task,
                                enabled,
                                now,
                            )?;
                            Ok::<_, anyhow::Error>(())
                        })
                        .await
                        .map_err(|_| "Maestro auto-switch update stopped.".to_string())
                        .and_then(|inner| inner.map_err(|e| e.to_string()));
                        (agent_id, res)
                    },
                    |(id, res)| Message::Maestro(MaestroAction::AgentAutoSwitchDone(id, res)),
                );
            }
            MaestroAction::AgentAutoSwitchDone(_agent_id, result) => match result {
                Ok(()) => {
                    return self.load_maestro_fleet(true);
                }
                Err(e) => {
                    self.maestro_error = Some(e.clone());
                    self.maestro_switch_error_sticky = true;
                    self.error = Some(e);
                    return self.load_maestro_fleet(true);
                }
            },
            MaestroAction::OpenSwitchPicker(agent_id) => {
                if agent_id.is_some()
                    && (self.host_mutation_busy()
                        || self.args.demo
                        || self.routing_target.is_some()
                        || self.routing_mode() != RoutingMode::Standalone)
                {
                    return Task::none();
                }
                self.maestro_switch_picker_agent = agent_id;
                self.maestro_confirm_cross_switch = None;
            }
            MaestroAction::PromptCrossSwitch(confirm) => {
                if confirm.is_some()
                    && (self.host_mutation_busy()
                        || self.args.demo
                        || self.routing_target.is_some()
                        || self.routing_mode() != RoutingMode::Standalone)
                {
                    return Task::none();
                }
                self.maestro_confirm_cross_switch = confirm;
            }
            MaestroAction::QueueOrApplySwitch(pending) => {
                if self.host_mutation_busy()
                    || self.args.demo
                    || self.routing_target.is_some()
                    || self.routing_mode() != RoutingMode::Standalone
                {
                    return Task::none();
                }
                self.maestro_switch_picker_agent = None;
                self.maestro_confirm_cross_switch = None;
                let id = pending.agent_id.clone();
                let name = pending.agent_name.clone();
                self.maestro_failed_switches.remove(&id);
                self.maestro_switch_error_sticky = false;
                self.maestro_error = None;
                if let trogdor::maestro::PendingMaestroSwitchKind::CrossProvider {
                    target_tool, ..
                } = &pending.kind
                    && !self.is_maestro_tool_shimmed(*target_tool)
                {
                    self.maestro_error = Some(format!(
                        "{} is not shimmed in Maestro yet. Connect Maestro or wire its shim in Provider Shims before converting.",
                        target_tool.display_name()
                    ));
                    self.maestro_switch_error_sticky = true;
                    return Task::none();
                }
                let Some(agent_snapshot) = self
                    .maestro_fleet
                    .as_ref()
                    .and_then(|f| f.agents.iter().find(|a| a.id == id))
                    .map(|a| (a.remote, a.busy))
                else {
                    // Fail closed when live fleet is unknown or does not contain this agent.
                    self.maestro_pending_switches.insert(id, pending);
                    self.notice = Some(format!(
                        "Queued switch for {name} — waiting for live Maestro fleet verification."
                    ));
                    return self.load_maestro_fleet(true);
                };
                let (is_remote, is_busy) = agent_snapshot;
                if is_remote {
                    self.maestro_error =
                        Some("Remote SSH Maestro agents cannot be switched locally.".into());
                    self.maestro_switch_error_sticky = true;
                    return Task::none();
                }
                self.maestro_pending_switches
                    .insert(id.clone(), pending.clone());
                if self.args.demo || self.args.capture.is_some() {
                    if !is_busy {
                        self.maestro_pending_switches.remove(&id);
                        if let Some(fleet) = &mut self.maestro_fleet
                            && let Some(agent) = fleet.agents.iter_mut().find(|a| a.id == id)
                        {
                            match &pending.kind {
                                trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount {
                                    target,
                                } => {
                                    agent.route_source =
                                        trogdor::maestro::MaestroRouteSource::PinnedAgent;
                                    agent.bound_account_key = Some(target.account_key.clone());
                                    agent.bound_account_label = Some(target.label.clone());
                                    agent.bound_config_root = Some(target.config_root.clone());
                                }
                                trogdor::maestro::PendingMaestroSwitchKind::CrossProvider {
                                    target_tool,
                                    target_account,
                                    ..
                                } => {
                                    agent.shim_tool = Some(*target_tool);
                                    agent.tool_type =
                                        trogdor::maestro::maestro_tool_type(*target_tool).into();
                                    agent.route_source =
                                        trogdor::maestro::MaestroRouteSource::PinnedAgent;
                                    agent.bound_account_key =
                                        Some(target_account.account_key.clone());
                                    agent.bound_account_label = Some(target_account.label.clone());
                                    agent.bound_config_root =
                                        Some(target_account.config_root.clone());
                                }
                            }
                        }
                        self.notice = Some(format!("Switched {name} for next turn."));
                    } else {
                        self.notice = Some(format!(
                            "Queued between-turns switch for {name} (waiting for active turn to finish)."
                        ));
                    }
                    return Task::none();
                }
                if !is_busy && !self.maestro_switch_busy.contains(&id) {
                    return self.dispatch_maestro_switch(pending, false);
                }
                self.notice = Some(format!(
                    "Queued between-turns switch for {name} — will apply automatically once the active turn finishes."
                ));
            }
            MaestroAction::CancelPendingSwitch(agent_id) => {
                if self.host_mutation_busy()
                    || self.args.demo
                    || self.routing_target.is_some()
                    || self.routing_mode() != RoutingMode::Standalone
                {
                    return Task::none();
                }
                if let Some(removed) = self.maestro_pending_switches.remove(&agent_id) {
                    self.notice = Some(format!(
                        "Cancelled queued Maestro switch for {}.",
                        removed.agent_name
                    ));
                }
            }
            MaestroAction::ClearAgentRoute(agent_id) => {
                if self.host_mutation_busy()
                    || self.args.demo
                    || self.routing_target.is_some()
                    || self.routing_mode() != RoutingMode::Standalone
                {
                    return Task::none();
                }
                self.maestro_switch_picker_agent = None;
                self.maestro_confirm_cross_switch = None;
                self.maestro_failed_switches.remove(&agent_id);
                if self.args.capture.is_some() {
                    if let Some(fleet) = &mut self.maestro_fleet
                        && let Some(agent) = fleet.agents.iter_mut().find(|a| a.id == agent_id)
                    {
                        agent.route_source = trogdor::maestro::MaestroRouteSource::ProviderDefault;
                    }
                    self.notice = Some("Agent now follows provider default.".into());
                    return Task::none();
                }
                let data_dir = self.store.root.clone();
                let id_for_task = agent_id.clone();
                return Task::perform(
                    async move {
                        let res = tokio::task::spawn_blocking(move || {
                            trogdor::shim::clear_maestro_agent_route(
                                &data_dir,
                                &id_for_task,
                                now_ms(),
                            )?;
                            Ok::<_, anyhow::Error>(())
                        })
                        .await
                        .map_err(|_| "Clear Maestro route stopped.".to_string())
                        .and_then(|inner| inner.map_err(|e| e.to_string()));
                        (agent_id, res)
                    },
                    |(id, res)| Message::Maestro(MaestroAction::RouteCleared(id, res)),
                );
            }
            MaestroAction::RouteCleared(_agent_id, result) => match result {
                Ok(()) => {
                    self.maestro_switch_error_sticky = false;
                    self.maestro_error = None;
                    self.notice = Some(
                        "Cleared pinned Maestro route. Next turn uses the provider default.".into(),
                    );
                    return self.load_maestro_fleet(true);
                }
                Err(e) => {
                    self.maestro_error = Some(e.clone());
                    self.maestro_switch_error_sticky = true;
                    self.error = Some(e);
                }
            },
            MaestroAction::SwitchDone(agent_id, result) => {
                self.maestro_switch_busy.remove(&agent_id);
                match result {
                    Ok(trogdor::maestro::MaestroSwitchOutcome::Applied { summary, .. }) => {
                        self.maestro_pending_switches.remove(&agent_id);
                        self.maestro_failed_switches.remove(&agent_id);
                        self.maestro_switch_error_sticky = false;
                        self.maestro_error = None;
                        let relay = self.trigger_ignition_relay(&summary);
                        self.notice = Some(summary);
                        return Task::batch([relay, self.load_maestro_fleet(true)]);
                    }
                    Ok(trogdor::maestro::MaestroSwitchOutcome::DeferredBusy { reason }) => {
                        self.notice = Some(reason);
                    }
                    Err(e) => {
                        // Never auto-replay failed mutations while the agent stays on the same bound account.
                        let current_bound_key = self
                            .maestro_fleet
                            .as_ref()
                            .and_then(|f| f.agents.iter().find(|a| a.id == agent_id))
                            .map(|a| self.maestro_agent_bound_key(a))
                            .unwrap_or_default();
                        self.maestro_failed_switches
                            .insert(agent_id.clone(), current_bound_key);
                        self.maestro_pending_switches.remove(&agent_id);
                        self.maestro_error = Some(e.clone());
                        self.maestro_switch_error_sticky = true;
                        self.error = Some(e);
                        return self.load_maestro_fleet(true);
                    }
                }
            }
        }
        Task::none()
    }

    fn is_account_system_default(
        &self,
        tool: trogdor::shim::ShimTool,
        full_key: &str,
        config_root: &std::path::Path,
    ) -> bool {
        let Some(default) = self.shim_status.as_ref().and_then(|s| s.defaults.get(tool)) else {
            return false;
        };
        if default.account_key == full_key {
            return true;
        }
        // Only fall back to `config_root` matching when NO visible account in the inventories
        // matches `default.account_key`. This guarantees Crew + Private rows sharing a canonical
        // `config_root` never both display `System default`.
        let has_exact_match = [
            ("crew", self.crew_inventory.as_ref()),
            ("private", self.private_inventory.as_ref()),
        ]
        .into_iter()
        .any(|(prefix, snap)| {
            snap.is_some_and(|s| {
                s.accounts.iter().any(|a| {
                    let key = format!("{prefix}:{}", a.key);
                    !self.removed_accounts.contains(&key) && key == default.account_key
                })
            })
        });
        if has_exact_match {
            return false;
        }
        if !trogdor::handoff::paths_match_in_memory(&default.config_root, config_root) {
            return false;
        }
        // If no exact key match exists and BOTH Crew and Private contain this root,
        // let the Crew row carry the single `System default` badge.
        if full_key.starts_with("private:")
            && self.crew_inventory.as_ref().is_some_and(|s| {
                s.accounts.iter().any(|a| {
                    let key = format!("crew:{}", a.key);
                    !self.removed_accounts.contains(&key)
                        && trogdor::handoff::paths_match_in_memory(&a.root, &default.config_root)
                })
            })
        {
            return false;
        }
        true
    }

    /// True when `full_key` is either the explicit system default in `active-defaults.json`
    /// OR the native local profile that `trogdor shim <tool>` passes through to when no override is set.
    fn is_account_effective_system_default(
        &self,
        tool: trogdor::shim::ShimTool,
        full_key: &str,
        config_root: &std::path::Path,
        is_private: bool,
    ) -> bool {
        if self.is_account_system_default(tool, full_key, config_root) {
            return true;
        }
        if is_private {
            return false;
        }
        let Some(status) = self.shim_status.as_ref() else {
            return false;
        };
        if status.defaults.get(tool).is_some() {
            return false;
        }
        let Some(home) = self.shim_home() else {
            return false;
        };
        let native = home.join(tool.native_rel());
        trogdor::handoff::paths_match_in_memory(config_root, &native)
    }

    fn any_account_marked_active(&self, harness: &str) -> bool {
        [
            (
                "crew",
                self.crew_inventory.as_ref().or(self.crew_snapshot.as_ref()),
            ),
            ("private", self.private_inventory.as_ref()),
        ]
        .into_iter()
        .any(|(prefix, snap)| {
            snap.is_some_and(|s| {
                s.accounts.iter().any(|a| {
                    let key = format!("{prefix}:{}", a.key);
                    !self.removed_accounts.contains(&key) && a.harness == harness && a.active
                })
            })
        })
    }

    /// Single source of truth for whether an account should display the `Active` role badge
    /// across account tiles, the account details overview, and the status menu dashboard.
    ///
    /// Live work always makes an account active. For idle accounts, default authority is
    /// strictly mutually exclusive per provider so stale Crew `active` flags never collide
    /// with an explicit `active-defaults.json` override or native profile fallback.
    fn is_account_active_role(
        &self,
        tool: Option<trogdor::shim::ShimTool>,
        full_key: &str,
        acc: &trogdor::crew::Account,
        is_private: bool,
        now: i64,
    ) -> bool {
        if acc.active_sessions > 0
            || (acc.metrics.fresh(now)
                && acc.metrics.velocity.is_finite()
                && acc.metrics.velocity > 0.0)
        {
            return true;
        }
        if let Some(t) = tool
            && self
                .shim_status
                .as_ref()
                .and_then(|s| s.defaults.get(t))
                .is_some()
        {
            return self.is_account_system_default(t, full_key, &acc.root);
        }
        if self.any_account_marked_active(&acc.harness) {
            return acc.active;
        }
        tool.is_some_and(|t| {
            self.is_account_effective_system_default(t, full_key, &acc.root, is_private)
        })
    }

    fn provider_active_work(&self, tool: trogdor::shim::ShimTool) -> (usize, bool) {
        let activity = self.provider_activity_for_drain(tool, "", now_ms());
        let burning = !activity.burn_velocity.is_finite() || activity.burn_velocity > 0.0;
        (activity.active_sessions, burning)
    }

    fn provider_activity_for_drain(
        &self,
        tool: trogdor::shim::ShimTool,
        target_account_key: &str,
        now: i64,
    ) -> trogdor::shim::ProviderActivity {
        let key = tool.provider_key();
        let is_fresh_ts = |ts: i64| -> bool {
            ts > 0 && ts <= now.saturating_add(5_000) && now.saturating_sub(ts) <= 120_000
        };
        let mut observed_at_ms = 0_i64;
        let mut saw_provider_account = false;
        let mut all_provider_accounts_fresh = true;
        let mut active_sessions = 0_usize;
        let mut burn_velocity = 0.0_f64;
        let mut target_present = target_account_key.is_empty();

        for (prefix, snap) in [
            ("crew", self.crew_inventory.as_ref()),
            ("private", self.private_inventory.as_ref()),
        ] {
            let Some(snap) = snap else { continue };
            let snap_fresh = is_fresh_ts(snap.observed_at);
            for a in &snap.accounts {
                let full_key = format!("{prefix}:{}", a.key);
                if self.removed_accounts.contains(&full_key) {
                    continue;
                }
                if full_key == target_account_key {
                    target_present = true;
                }
                if a.harness != key {
                    continue;
                }
                saw_provider_account = true;
                let acct_ts = a.metrics.observed_at.max(snap.observed_at);
                if acct_ts > observed_at_ms {
                    observed_at_ms = acct_ts;
                }
                if !snap_fresh || !is_fresh_ts(a.metrics.observed_at) {
                    all_provider_accounts_fresh = false;
                    continue;
                }
                if !a.metrics.velocity.is_finite() {
                    burn_velocity = f64::NAN;
                } else if burn_velocity.is_finite() && a.metrics.velocity > 0.0 {
                    burn_velocity += a.metrics.velocity;
                }
                if a.metrics.last_activity.is_some_and(|la| {
                    la <= now.saturating_add(5_000) && now.saturating_sub(la) <= 60_000
                }) {
                    active_sessions = active_sessions.saturating_add(1);
                }
            }
        }

        let mut standalone_fresh = false;
        if let Some(snap) = &self.snapshot {
            let snap_fresh = is_fresh_ts(snap.now_ms);
            for v in &snap.accounts {
                if v.account.provider.as_str() == key {
                    active_sessions = active_sessions.saturating_add(v.sessions);
                    if !saw_provider_account {
                        if snap.now_ms > observed_at_ms {
                            observed_at_ms = snap.now_ms;
                        }
                        if snap_fresh {
                            standalone_fresh = true;
                        }
                    }
                }
                let priv_key = format!("private:{}:{}", v.account.provider.as_str(), v.account.id);
                if priv_key == target_account_key && !v.account.enabled {
                    target_present = false;
                }
            }
        }

        if !target_account_key.is_empty() && self.removed_accounts.contains(target_account_key) {
            target_present = false;
        }

        let snapshot_fresh = if saw_provider_account {
            all_provider_accounts_fresh && is_fresh_ts(observed_at_ms)
        } else {
            standalone_fresh && is_fresh_ts(observed_at_ms)
        };

        trogdor::shim::ProviderActivity {
            observed_at_ms,
            snapshot_fresh,
            active_sessions,
            burn_velocity,
            target_still_present_and_enabled: target_present,
        }
    }

    fn commit_shim_default(
        &mut self,
        tool: trogdor::shim::ShimTool,
        entry: trogdor::shim::ToolDefault,
        expected_tool_set_at_ms: Option<Option<i64>>,
    ) -> Task<Message> {
        let Some(home) = self.shim_home() else {
            self.shim_error = Some("Could not locate your home directory.".into());
            return Task::none();
        };
        let is_drain = expected_tool_set_at_ms.is_some();
        let label = entry.label.clone();
        self.shim_busy = true;
        self.shim_loading = false;
        self.shim_generation = self.shim_generation.wrapping_add(1);
        self.shim_error = None;
        let data_dir = self.store.root.clone();
        let cached_path = self.shim_inherited_path.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let now = now_ms();
                    let outcome = trogdor::shim::set_default_reconciling_maestro_routes(
                        &data_dir,
                        &home,
                        tool,
                        entry,
                        expected_tool_set_at_ms,
                        now,
                    )?;
                    let resumed_auto_runs =
                        trogdor::maestro::resume_limit_paused_auto_runs_for_tool(
                            &data_dir, tool, now,
                        );
                    let (mut status, probed) = if let Some(cached) = cached_path {
                        (
                            trogdor::shim::inspect_status(
                                &data_dir,
                                &home,
                                Some(cached.as_os_str()),
                            ),
                            None,
                        )
                    } else {
                        trogdor::shim::inspect_status_live_with_path(&data_dir, &home)
                    };
                    precanonicalize_shim_status_blocking(&mut status);
                    let reload = status.reload_snippet.clone();
                    let maestro_note = format_maestro_default_sync_note(
                        outcome.maestro_auto_routes_cleared,
                        outcome.maestro_pinned_routes_remaining,
                        resumed_auto_runs,
                    );
                    let suffix = match status.master {
                        trogdor::shim::MasterShimState::Active => {
                            format!(" Older tabs opened before shim install need '{reload}' once.")
                        }
                        trogdor::shim::MasterShimState::ShellConfigured => {
                            " Shell PATH is configured. Reload older terminal tabs before using the new default.".to_string()
                        }
                        trogdor::shim::MasterShimState::NeedsPath => {
                            " Click Fix PATH in Settings → System shims so new terminals use it."
                                .to_string()
                        }
                        trogdor::shim::MasterShimState::NotInstalled => {
                            " Install shims in Settings → System shims to activate on PATH."
                                .to_string()
                        }
                    };
                    let msg = if is_drain {
                        format!(
                            "Flipped {} system default → {} after active work settled.{maestro_note}{suffix}",
                            tool.binary_name(),
                            appearance::compact(&label, 32)
                        )
                    } else {
                        format!(
                            "Set {} system default → {}. Running sessions stay pinned.{maestro_note}{suffix}",
                            tool.binary_name(),
                            appearance::compact(&label, 32)
                        )
                    };
                    Ok::<_, anyhow::Error>((msg, status, probed))
                })
                .await
                .map_err(|_| "System default update stopped.".to_string())?
                .map_err(|e| e.to_string())
            },
            move |res| {
                if is_drain {
                    Message::ShimDrainCommitted(tool, res)
                } else {
                    Message::ShimActionDone(res)
                }
            },
        )
    }

    fn evaluate_pending_drains(&mut self) -> Task<Message> {
        if self.host_mutation_busy() || self.args.demo {
            return Task::none();
        }
        if self.pending_drains.is_empty() {
            return self.evaluate_auto_handoffs();
        }
        let now = now_ms();
        let tools: Vec<trogdor::shim::ShimTool> = self.pending_drains.keys().copied().collect();
        let mut cancel_list = Vec::new();
        let mut ready: Option<(
            trogdor::shim::ShimTool,
            trogdor::shim::ToolDefault,
            Option<i64>,
        )> = None;

        for tool in tools {
            let target_key = self
                .pending_drains
                .get(&tool)
                .map(|d| d.target.account_key.clone())
                .unwrap_or_default();
            let activity = self.provider_activity_for_drain(tool, &target_key, now);
            if let Some(drain) = self.pending_drains.get_mut(&tool) {
                match drain.evaluate(activity, now) {
                    trogdor::shim::DrainStep::Pending => {}
                    trogdor::shim::DrainStep::Cancel { reason } => {
                        cancel_list.push((tool, reason));
                    }
                    trogdor::shim::DrainStep::ReadyToFlip => {
                        if ready.is_none() {
                            ready =
                                Some((tool, drain.target.clone(), drain.baseline_tool_set_at_ms));
                        }
                    }
                }
            }
        }

        for (tool, reason) in cancel_list {
            self.pending_drains.remove(&tool);
            self.notice = Some(reason);
        }

        if let Some((tool, target, baseline)) = ready {
            self.pending_drains.remove(&tool);
            return self.commit_shim_default(tool, target, Some(baseline));
        }

        self.evaluate_auto_handoffs()
    }

    /// Fail-closed automatic same-provider failover for Standalone mode:
    /// when an active account reaches its configured threshold on fresh, confirmed quota
    /// and a distinct same-provider destination has fresh, confirmed remaining capacity,
    /// either flips `active-defaults.json` immediately (when idle) or queues a drain-then-flip
    /// so running processes keep their concrete profile paths and future launches switch automatically.
    fn evaluate_auto_handoffs(&mut self) -> Task<Message> {
        if self.routing_mode() != RoutingMode::Standalone
            || self.policy.paused
            || self.host_mutation_busy()
            || self.args.demo
            || self.args.capture.is_some()
        {
            return Task::none();
        }
        let Some(shim_status) = self.shim_status.as_ref() else {
            return Task::none();
        };
        let now = now_ms();
        let candidates = self.handoff_candidates();
        let candidate_uuids = self.handoff_candidate_uuids(&candidates);
        let policy = self.effective_policy();
        let default_claude_uuid = shim_status
            .defaults
            .get(trogdor::shim::ShimTool::Claude)
            .and_then(|e| self.cached_claude_uuid_for(&e.account_key, Some(&e.config_root)));
        let alerts = trogdor::handoff::evaluate_alerts_with_cached_uuids(
            &candidates,
            &candidate_uuids,
            &policy,
            Some(&shim_status.defaults),
            default_claude_uuid.as_deref(),
            now,
        );
        let mut standby_refresh_harness: Option<trogdor::harvest::Harness> = None;
        for alert in alerts {
            let Some(dest) = alert.destination else {
                if alert.same_harness_needs_refresh
                    && standby_refresh_harness.is_none()
                    && !self.quota_polling
                {
                    let last = self
                        .auto_standby_refresh_at
                        .get(&alert.source_harness)
                        .copied()
                        .unwrap_or(0);
                    if now.saturating_sub(last) >= 60_000 {
                        standby_refresh_harness = Some(alert.source_harness);
                    }
                }
                continue;
            };
            // Cross-provider handoffs require explicit user confirmation + context transfer.
            if dest.cross_harness {
                continue;
            }
            let Some(tool) = trogdor::shim::ShimTool::parse(alert.source_harness.as_str()) else {
                continue;
            };
            if self.pending_drains.contains_key(&tool) {
                continue;
            }
            let Some(cand) = candidates
                .iter()
                .find(|c| c.account_key == dest.account_key)
            else {
                continue;
            };
            let entry = trogdor::shim::ToolDefault {
                account_key: cand.account_key.clone(),
                label: cand.label.clone(),
                env_home: cand.env_home.clone(),
                config_root: cand.config_root.clone(),
                set_at_ms: now,
            };
            let baseline = shim_status.defaults.get(tool).map(|d| d.set_at_ms);
            let activity = self.provider_activity_for_drain(tool, &entry.account_key, now);
            let burning = !activity.burn_velocity.is_finite() || activity.burn_velocity > 0.0;
            if activity.snapshot_fresh && activity.active_sessions == 0 && !burning {
                self.notice = Some(format!(
                    "Auto-handoff: {} hit {:.0}% ({}) — switching {} default → {} ({:.0}%). Running sessions stay pinned.",
                    appearance::compact(&alert.source_label, 28),
                    alert.max_used_pct,
                    alert.triggering_window,
                    tool.binary_name(),
                    appearance::compact(&entry.label, 28),
                    dest.max_used_pct,
                ));
                return self.commit_shim_default(tool, entry, Some(baseline));
            }
            self.pending_drains.insert(
                tool,
                trogdor::shim::PendingDrain::new(
                    tool,
                    entry.clone(),
                    baseline,
                    now,
                    activity.active_sessions,
                    burning || !activity.snapshot_fresh,
                ),
            );
            self.notice = Some(format!(
                "Auto-handoff queued: {} hit {:.0}% ({}) — will switch {} default → {} ({:.0}%) once active work settles.",
                appearance::compact(&alert.source_label, 28),
                alert.max_used_pct,
                alert.triggering_window,
                tool.binary_name(),
                appearance::compact(&entry.label, 28),
                dest.max_used_pct,
            ));
        }
        if let Some(harness) = standby_refresh_harness {
            self.auto_standby_refresh_at.insert(harness, now);
            return self.load_standby_quotas_for_harness(harness);
        }
        // Opt-in Reset Predictor harvest: when no account is exhausted yet, optionally prioritize
        // low-utilization accounts with fresh confirmed headroom before an imminent reset.
        if let Some((tool, entry, headline, unused_pct)) =
            self.pick_reset_harvest_switch(&candidates, &policy, &shim_status.defaults, now)
        {
            let baseline = shim_status.defaults.get(tool).map(|d| d.set_at_ms);
            let activity = self.provider_activity_for_drain(tool, &entry.account_key, now);
            let burning = !activity.burn_velocity.is_finite() || activity.burn_velocity > 0.0;
            if activity.snapshot_fresh && activity.active_sessions == 0 && !burning {
                self.notice = Some(format!(
                    "Reset Predictor: {} — switching {} default → {} ({:.0}% unused before reset).",
                    headline,
                    tool.binary_name(),
                    appearance::compact(&entry.label, 28),
                    unused_pct,
                ));
                return self.commit_shim_default(tool, entry, Some(baseline));
            }
            self.pending_drains.insert(
                tool,
                trogdor::shim::PendingDrain::new(
                    tool,
                    entry.clone(),
                    baseline,
                    now,
                    activity.active_sessions,
                    burning || !activity.snapshot_fresh,
                ),
            );
            self.notice = Some(format!(
                "Reset Predictor queued: {} — will switch {} default → {} once active work settles.",
                headline,
                tool.binary_name(),
                appearance::compact(&entry.label, 28),
            ));
        }
        Task::none()
    }

    fn discover_ollama(&mut self) -> Task<Message> {
        if self.args.capture.is_some() || self.args.demo || self.ollama_polling {
            return Task::none();
        }
        self.ollama_polling = true;
        Task::perform(trogdor::ollama::discover(), Message::OllamaDiscovered)
    }
    fn fetch_ollama_context(&self, model_id: String) -> Task<Message> {
        if self.args.capture.is_some() || self.args.demo {
            return Task::none();
        }
        Task::perform(
            async move {
                let ctx = trogdor::ollama::fetch_context_length(&model_id).await;
                (model_id, ctx)
            },
            |(id, ctx)| Message::OllamaContextLoaded(id, ctx),
        )
    }
    fn frame_interval(&self) -> Option<Duration> {
        if !self.motion || self.args.capture.is_some() {
            return None;
        }
        if self.tray_pulse_until.is_some() {
            return Some(Duration::from_millis(16));
        }
        if !self.focused {
            return None;
        }
        if self.burnination.is_animating()
            || self.celebrations.is_animating()
            || self.flame_fullscreen
        {
            return Some(Duration::from_millis(16));
        }
        if self.page == Page::Usage
            && self.usage_detail != monitoring::Detail::Routing
            && self.setup.is_none()
            && self.fire.intensity(self.cached_live_burn.unwrap_or(0.0)) > 0.001
        {
            return Some(Duration::from_millis(16));
        }
        if self.page == Page::Settings
            && self.settings_tab == settings::SettingsTab::Appearance
            && self.setup.is_none()
        {
            return Some(Duration::from_millis(16));
        }
        None
    }
    /// Zero-allocation fresh burn rate reader (returns `None` when no fresh finite telemetry exists).
    /// Evaluates per-provider freshness under mixed refresh cadences and validates `self.snapshot`
    /// against live `now` with saturating finite addition so overflow never collapses to `0.0`.
    fn fresh_burn_direct(&self, now: i64) -> Option<f64> {
        if self.args.demo {
            return self.snapshot.as_ref().and_then(|s| s.burn_at(s.now_ms));
        }
        let crew = self.crew_inventory.as_ref().or_else(|| {
            (self.routing_mode() == RoutingMode::Crew)
                .then_some(self.crew_snapshot.as_ref())
                .flatten()
        });
        let private = self.private_inventory.as_ref().or_else(|| {
            (self.routing_mode() == RoutingMode::Standalone)
                .then_some(self.crew_snapshot.as_ref())
                .flatten()
        });
        let sat_add = |acc: f64, v: f64| {
            let next = acc + v;
            if next.is_finite() { next } else { f64::MAX }
        };
        let mut any_fresh = false;
        let mut total = 0.0f64;
        for s in [crew, private].into_iter().flatten() {
            if !s.fresh(now) {
                continue;
            }
            if !s.providers.is_empty() {
                for p in s.providers.iter().filter(|p| p.metrics.fresh(now)) {
                    let v = p.metrics.velocity;
                    if v.is_finite() && v >= 0.0 {
                        total = sat_add(total, v);
                        any_fresh = true;
                    }
                }
            } else if s.metrics.fresh(now) {
                let v = s.metrics.velocity;
                if v.is_finite() && v >= 0.0 {
                    total = sat_add(total, v);
                    any_fresh = true;
                }
            }
        }
        if any_fresh {
            return Some(total);
        }
        self.snapshot.as_ref().and_then(|snap| snap.burn_at(now))
    }
    fn evaluate_burnination(&mut self) -> Task<Message> {
        self.cached_live_burn = self.fresh_burn_direct(now_ms());
        let ctx = burnination::TriggerCtx {
            enabled: self.burnination_splash,
            motion: self.motion,
            focused: self.focused,
            setup_open: self.setup.is_some() || self.routing_target.is_some(),
            demo: self.args.demo,
            capture: self.args.capture.is_some(),
            initial_polls_pending: self.polling || self.inventory_polling || self.usage_polling,
        };
        if let Some(cmd) =
            self.burnination
                .on_observation(self.cached_live_burn, ctx, Instant::now())
        {
            let burn_tpm = self.cached_live_burn.unwrap_or(0.0);
            let persist = self.record_live_celebration(
                stats::BURNINATION_SLUG,
                "1M+ BURNINATION",
                &format!("{} tok/min", monitoring::rate(burn_tpm)),
                "Live fleet burn surged past one million tokens a minute.",
            );
            return Task::batch([Self::burnination_deadline(cmd), persist]);
        }
        Task::none()
    }
    fn burnination_deadline(cmd: burnination::DeadlineCmd) -> Task<Message> {
        Task::perform(
            async move {
                tokio::time::sleep(cmd.duration).await;
                cmd.generation
            },
            Message::BurninationExpired,
        )
    }
    pub(crate) fn with_burnination_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        let base = self.with_routing_modal_overlay(base, c);
        if let Some(splash) = self.burnination.active() {
            let elapsed = self.burnination.elapsed_secs(Instant::now());
            let overlay =
                burnination::overlay_view(splash, elapsed, self.theme, c, self.args.capture_stick);
            iced::widget::stack![base, overlay]
                .width(iced::Fill)
                .height(iced::Fill)
                .into()
        } else {
            base
        }
    }
    pub(crate) fn with_celebration_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        if self.burnination.is_active() {
            return base;
        }
        if let Some(overlay) = celebrations::overlay(
            &self.celebrations,
            Instant::now(),
            self.theme,
            c,
            Message::DismissCelebration,
            Message::CelebrationLevelChanged(trogdor::model::CelebrationLevel::Off),
        ) {
            iced::widget::stack![base, overlay]
                .width(iced::Fill)
                .height(iced::Fill)
                .into()
        } else {
            base
        }
    }
    fn celebration_deadline(cmd: celebrations::CelebrationDeadline) -> Task<Message> {
        Task::perform(
            async move {
                tokio::time::sleep(cmd.duration).await;
                cmd.generation
            },
            Message::CelebrationExpired,
        )
    }
    fn celebration_ctx(&self) -> celebrations::CelebrationCtx {
        celebrations::CelebrationCtx {
            level: self.celebration_level,
            motion: self.motion,
            focused: self.focused,
            setup_open: self.setup.is_some() || self.routing_target.is_some(),
            demo: self.args.demo,
            capture: self.args.capture.is_some(),
            initial_polls_pending: self.polling
                || self.inventory_polling
                || self.usage_polling
                || self.quota_polling
                || (self.quota_refresh_pending[0] && self.crew_inventory.is_some())
                || (self.quota_refresh_pending[1] && self.private_inventory.is_some()),
        }
    }
    fn can_trigger_live_tray_pulse(&self, ctx: celebrations::CelebrationCtx) -> bool {
        ctx.level != trogdor::model::CelebrationLevel::Off
            && !ctx.setup_open
            && !ctx.demo
            && !ctx.capture
            && self.celebrations.is_settled()
            && self.milestones_seeded
    }
    fn trigger_tray_pulse(&mut self, now: Instant) {
        if !self.motion || self.args.capture.is_some() {
            return;
        }
        self.tray_pulse_until = Some(now + Duration::from_millis(1_500));
        self.tray_pulse_step = None;
        self.dock_heat = None;
    }
    fn tray_pulse_strength(&self, now: Instant) -> f32 {
        let Some(until) = self.tray_pulse_until else {
            return 0.0;
        };
        if now >= until {
            return 0.0;
        }
        let remaining = until.saturating_duration_since(now).as_secs_f32();
        let progress = (1.0 - (remaining / 1.5)).clamp(0.0, 1.0);
        (progress * std::f32::consts::PI).sin().clamp(0.0, 1.0)
    }
    fn tick_tray_pulse(&mut self, now: Instant) -> Task<Message> {
        let Some(until) = self.tray_pulse_until else {
            return Task::none();
        };
        if self.args.capture.is_some() {
            self.tray_pulse_until = None;
            self.tray_pulse_step = None;
            self.dock_heat = None;
            return Task::none();
        }
        let base_intensity = self.fire.intensity(self.live_burn());
        if now >= until {
            self.tray_pulse_until = None;
            self.tray_pulse_step = None;
            self.dock_heat = None;
            let heat = (base_intensity * 4.) as u8;
            return self.apply_dock_icon(heat as f32 / 4., 0.0);
        }
        let pulse = self.tray_pulse_strength(now);
        let step = (pulse * 12.0).round() as u8;
        if self.tray_pulse_step == Some(step) {
            return Task::none();
        }
        self.tray_pulse_step = Some(step);
        self.apply_dock_icon(base_intensity, pulse)
    }
    fn apply_dock_icon(&self, intensity: f32, pulse: f32) -> Task<Message> {
        let rgba = icon::pixels_with_pulse(0., intensity, pulse, self.theme);
        #[cfg(target_os = "macos")]
        {
            icon::dock(&rgba);
            Task::none()
        }
        #[cfg(target_os = "linux")]
        {
            menu::native::update_launcher_progress(icon::ember_pulse_intensity(intensity, pulse));
            if let Ok(icon) = iced::window::icon::from_rgba(rgba, icon::ICON_SIZE, icon::ICON_SIZE)
            {
                return iced::window::set_icon(self.main_window, icon);
            }
            Task::none()
        }
        #[cfg(target_os = "windows")]
        {
            use iced::window::raw_window_handle::RawWindowHandle;
            let mut tasks = vec![];
            let taskbar_rgba = rgba.clone();
            tasks.push(
                iced::window::run(self.main_window, move |window| {
                    if let Ok(handle) = window.window_handle()
                        && let RawWindowHandle::Win32(win32) = handle.as_raw()
                    {
                        // SAFETY: `win32.hwnd` comes directly from `window.window_handle()` on the
                        // active main window inside `iced::window::run`.
                        unsafe {
                            menu::native::set_taskbar_icon(
                                win32.hwnd.get() as *mut std::ffi::c_void,
                                &taskbar_rgba,
                            );
                        }
                    }
                })
                .discard(),
            );
            if let Ok(icon) = iced::window::icon::from_rgba(rgba, icon::ICON_SIZE, icon::ICON_SIZE)
            {
                tasks.push(iced::window::set_icon(self.main_window, icon));
            }
            Task::batch(tasks)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            if let Ok(icon) = iced::window::icon::from_rgba(rgba, icon::ICON_SIZE, icon::ICON_SIZE)
            {
                return iced::window::set_icon(self.main_window, icon);
            }
            Task::none()
        }
    }
    pub(crate) fn current_streak_days(&self) -> u32 {
        let Some(snap) = self.usage_snapshot_arc() else {
            return 0;
        };
        let series: &[u64] = if !snap.metrics.daily_burn_365d.is_empty() {
            &snap.metrics.daily_burn_365d
        } else {
            &snap.metrics.daily_burn
        };
        let Some(&last) = series.last() else {
            return 0;
        };
        let mut idx = series.len();
        if last == 0 {
            if idx < 2 || series[idx - 2] == 0 {
                return 0;
            }
            idx -= 1;
        }
        let mut streak = 0u32;
        while idx > 0 && series[idx - 1] > 0 {
            streak = streak.saturating_add(1);
            idx -= 1;
        }
        streak
    }
    pub(crate) fn active_streak_tier(&self) -> u8 {
        trogdor::model::MilestoneRecords::streak_hearth_tier(
            self.current_streak_days(),
            self.milestone_records.dragon_breath_hearth,
        )
    }
    fn cumulative_observed_tokens(&self) -> u64 {
        let Some(snap) = self.usage_snapshot_arc() else {
            return 0;
        };
        let daily_sum = if !snap.metrics.daily_burn_365d.is_empty() {
            snap.metrics
                .daily_burn_365d
                .iter()
                .copied()
                .fold(0u64, u64::saturating_add)
        } else {
            snap.metrics
                .daily_burn
                .iter()
                .copied()
                .fold(0u64, u64::saturating_add)
        };
        snap.metrics
            .windows
            .y1
            .tokens
            .max(daily_sum)
            .max(snap.metrics.tokens_7d)
    }
    pub(crate) fn fleet_stats_snapshot(&self) -> (u16, u16, u16, u16, u16) {
        let now = now_ms();
        let mut accounts_total = 0u16;
        let mut accounts_ready = 0u16;
        let mut providers = std::collections::BTreeSet::new();
        for account in self.all_accounts() {
            if let accounts::Account::Local(_, acc) = account {
                accounts_total = accounts_total.saturating_add(1);
                providers.insert(acc.harness.as_str());
                if matches!(
                    accounts::classify_quota(acc, now),
                    accounts::QuotaDisplayState::Fresh(p) | accounts::QuotaDisplayState::Standby(p)
                        if p < 95.0
                ) {
                    accounts_ready = accounts_ready.saturating_add(1);
                }
            }
        }
        if accounts_total == 0
            && let Some(snap) = &self.snapshot
        {
            for v in &snap.accounts {
                accounts_total = accounts_total.saturating_add(1);
                providers.insert(v.account.provider.as_str());
                if v.readiness == Readiness::Ready {
                    accounts_ready = accounts_ready.saturating_add(1);
                }
            }
        }
        let (maestro_total, maestro_running) = self.maestro_fleet.as_ref().map_or((0, 0), |f| {
            let total = f.agents.len().min(u16::MAX as usize) as u16;
            let running = f
                .agents
                .iter()
                .filter(|a| a.busy)
                .count()
                .min(u16::MAX as usize) as u16;
            (total, running)
        });
        (
            accounts_total,
            accounts_ready,
            providers.len().min(u16::MAX as usize) as u16,
            maestro_total,
            maestro_running,
        )
    }
    fn record_live_celebration(
        &mut self,
        slug: &str,
        headline: &str,
        badge: &str,
        detail: &str,
    ) -> Task<Message> {
        if self.args.demo || self.args.capture.is_some() {
            return Task::none();
        }
        let (accounts_monitored, accounts_ready, providers_active, maestro_total, maestro_running) =
            self.fleet_stats_snapshot();
        self.milestone_records
            .record_celebration_event(trogdor::model::CelebrationEventRecord {
                slug: slug.into(),
                headline: headline.into(),
                badge: badge.into(),
                detail: detail.into(),
                triggered_at_ms: now_ms(),
                live_burn_tpm: self.cached_live_burn.unwrap_or(0.0),
                cumulative_tokens: self.cumulative_observed_tokens(),
                accounts_monitored,
                accounts_ready,
                providers_active,
                maestro_agents_total: maestro_total,
                maestro_agents_running: maestro_running,
                streak_days: self.current_streak_days(),
            });
        self.persist_preferences()
    }
    fn sync_burn_peak_records(&mut self) -> bool {
        if self.args.demo || self.args.capture.is_some() {
            return false;
        }
        let Some(snap) = self.usage_snapshot_arc() else {
            return false;
        };
        let now = now_ms();
        let obs = snap.metrics.observed_burn_peaks(now);
        let (accts, _ready, provs, m_total, m_running) = self.fleet_stats_snapshot();
        let mut changed = false;
        let live_min = self
            .cached_live_burn
            .filter(|v| v.is_finite() && *v > 0.0)
            .map_or(0, |v| v.round() as u64)
            .max(obs.peak_minute.0);
        let min_ts = if live_min > obs.peak_minute.0 {
            now
        } else {
            obs.peak_minute.1
        };
        changed |= self
            .milestone_records
            .peak_minute
            .update_if_higher(live_min, min_ts, accts, provs, m_running, m_total);
        changed |= self.milestone_records.peak_hour.update_if_higher(
            obs.peak_hour.0,
            obs.peak_hour.1,
            accts,
            provs,
            m_running,
            m_total,
        );
        changed |= self.milestone_records.peak_day.update_if_higher(
            obs.peak_day.0,
            obs.peak_day.1,
            accts,
            provs,
            m_running,
            m_total,
        );
        changed |= self.milestone_records.peak_week.update_if_higher(
            obs.peak_week.0,
            obs.peak_week.1,
            accts,
            provs,
            m_running,
            m_total,
        );
        changed |= self.milestone_records.peak_month.update_if_higher(
            obs.peak_month.0,
            obs.peak_month.1,
            accts,
            provs,
            m_running,
            m_total,
        );
        let longest = obs.longest_streak_days.max(self.current_streak_days());
        if longest > self.milestone_records.best_streak_days {
            self.milestone_records.best_streak_days = longest;
            changed = true;
        }
        changed
    }
    fn queue_or_trigger_celebration(
        &mut self,
        kind: celebrations::CelebrationKind,
        payload: celebrations::CelebrationPayload,
        ctx: celebrations::CelebrationCtx,
        now: Instant,
    ) -> Option<Task<Message>> {
        if let Some(deadline) = self.celebrations.trigger(kind, payload.clone(), ctx, now) {
            let persist = self.record_live_celebration(
                kind.slug(),
                &payload.headline,
                &payload.badge,
                &payload.detail,
            );
            return Some(Task::batch([Self::celebration_deadline(deadline), persist]));
        }
        // When celebrations are enabled and settled, do not silently drop real milestones just
        // because the user was focused in Terminal/Maestro or another celebration is on screen.
        if ctx.level != trogdor::model::CelebrationLevel::Off
            && !ctx.demo
            && !ctx.capture
            && !ctx.setup_open
            && self.celebrations.is_settled()
            && !self.celebrations.is_on_cooldown(kind, now)
            && (!ctx.focused || self.celebrations.is_active())
        {
            let persist = self.record_live_celebration(
                kind.slug(),
                &payload.headline,
                &payload.badge,
                &payload.detail,
            );
            let replace = match &self.pending_celebration {
                None => true,
                Some((prev_kind, _, queued_at)) => {
                    now.saturating_duration_since(*queued_at)
                        > celebrations::PENDING_CELEBRATION_TTL
                        || kind.priority() >= prev_kind.priority()
                }
            };
            if replace {
                self.pending_celebration = Some((kind, payload, now));
            }
            return Some(persist);
        }
        None
    }
    fn flush_pending_celebration(&mut self, now: Instant) -> Task<Message> {
        let Some((kind, payload, queued_at)) = self.pending_celebration.take() else {
            return Task::none();
        };
        if now.saturating_duration_since(queued_at) > celebrations::PENDING_CELEBRATION_TTL {
            return Task::none();
        }
        let ctx = self.celebration_ctx();
        self.celebrations.settle(now, ctx.initial_polls_pending);
        if ctx.level == trogdor::model::CelebrationLevel::Off || ctx.demo || ctx.capture {
            return Task::none();
        }
        if let Some(deadline) = self.celebrations.trigger(kind, payload.clone(), ctx, now) {
            return Self::celebration_deadline(deadline);
        }
        if ctx.setup_open || !ctx.focused || self.celebrations.is_active() {
            self.pending_celebration = Some((kind, payload, queued_at));
        }
        Task::none()
    }
    fn trigger_ignition_relay(&mut self, detail: &str) -> Task<Message> {
        let now = Instant::now();
        let ctx = self.celebration_ctx();
        self.celebrations.settle(now, ctx.initial_polls_pending);
        if ctx.demo || ctx.capture || !self.celebrations.is_settled() {
            return Task::none();
        }
        if self.can_trigger_live_tray_pulse(ctx) {
            self.trigger_tray_pulse(now);
        }
        let payload =
            celebrations::CelebrationPayload::new("DRAGON TORCH RELAY", detail, "Rollover");
        self.queue_or_trigger_celebration(
            celebrations::CelebrationKind::IgnitionRelay,
            payload,
            ctx,
            now,
        )
        .unwrap_or_else(Task::none)
    }
    fn evaluate_celebrations(&mut self) -> Task<Message> {
        let now = Instant::now();
        let now_ms = now_ms();
        let ctx = self.celebration_ctx();
        self.celebrations.settle(now, ctx.initial_polls_pending);

        // Snapshot current per-account milestone indicators across all local accounts.
        let mut total_local = 0usize;
        let mut unhealthy_count = 0usize;
        let mut next_exhausted = std::collections::BTreeSet::new();
        let mut next_reset_credits = BTreeMap::new();
        let mut next_cooldowns = std::collections::BTreeSet::new();
        let mut phoenix_reborn: Option<String> = None;
        let mut forge_glint: Option<(String, u32)> = None;
        let mut cooldown_cleared: Option<String> = None;

        for account in self.all_accounts() {
            let accounts::Account::Local(_, acc) = account else {
                continue;
            };
            let key = account.key();
            total_local += 1;
            let qstate = accounts::classify_quota(acc, now_ms);
            let confirmed_pct = match qstate {
                accounts::QuotaDisplayState::Fresh(pct)
                | accounts::QuotaDisplayState::Standby(pct)
                    if pct.is_finite() =>
                {
                    Some(pct)
                }
                _ => None,
            };
            let is_reauth = trogdor::quota::needs_reauth(&acc.quota_status);
            if is_reauth || matches!(qstate, accounts::QuotaDisplayState::Unconfirmed) {
                unhealthy_count += 1;
            }
            if let Some(pct) = confirmed_pct {
                if pct >= 95.0 {
                    next_exhausted.insert(key.clone());
                } else if self.milestones_seeded
                    && pct < 15.0
                    && self.prior_exhausted_accounts.contains(&key)
                    && phoenix_reborn.is_none()
                {
                    phoenix_reborn = Some(acc.label.clone());
                }
            } else if self.prior_exhausted_accounts.contains(&key) {
                next_exhausted.insert(key.clone());
            }

            let eff_credits = acc
                .reset_credits
                .as_ref()
                .map_or(0, |rc| accounts::effective_reset_credits(rc, now_ms).0);
            if self.milestones_seeded
                && let Some(&prev_credits) = self.prior_reset_credit_counts.get(&key)
                && eff_credits > prev_credits
                && forge_glint.is_none()
            {
                forge_glint = Some((acc.label.clone(), eff_credits - prev_credits));
            }
            next_reset_credits.insert(key.clone(), eff_credits);

            let in_cooldown = trogdor::quota::is_rate_limited(&acc.quota_status);
            if in_cooldown {
                next_cooldowns.insert(key);
            } else if self.milestones_seeded
                && self.prior_cooldown_accounts.contains(&key)
                && !is_reauth
                && confirmed_pct.is_some()
                && cooldown_cleared.is_none()
            {
                cooldown_cleared = Some(acc.label.clone());
            }
        }

        let runway_recovered = self.milestones_seeded
            && total_local > 0
            && unhealthy_count == 0
            && self
                .prior_unhealthy_reauth_count
                .is_some_and(|prev| prev > 0);

        let initial_quotas_ready = (!self.quota_refresh_pending[0]
            || self.crew_inventory.is_none())
            && (!self.quota_refresh_pending[1] || self.private_inventory.is_none())
            && !self.quota_polling;

        let live_burn = self.cached_live_burn.unwrap_or(0.0);
        let was_seeded = self.milestones_seeded;

        if total_local > 0 && (self.milestones_seeded || initial_quotas_ready) {
            self.prior_exhausted_accounts = next_exhausted;
            self.prior_unhealthy_reauth_count = Some(unhealthy_count);
            self.prior_reset_credit_counts = next_reset_credits;
            self.prior_cooldown_accounts = next_cooldowns;
            if !was_seeded {
                self.convection_armed =
                    !live_burn.is_finite() || live_burn < celebrations::THERMAL_CONVECTION_TPM;
                self.plasma_armed =
                    !live_burn.is_finite() || live_burn < celebrations::PLASMA_OVERDRIVE_TPM;
            }
            self.milestones_seeded = true;
        }

        if ctx.demo
            || ctx.capture
            || !self.celebrations.is_settled()
            || (total_local > 0 && !self.milestones_seeded)
        {
            return Task::none();
        }

        // Re-arm rising-edge burn celebrations when burn drops below hysteresis floors.
        if live_burn.is_finite() {
            if live_burn < celebrations::THERMAL_CONVECTION_REARM_TPM {
                self.convection_armed = true;
            }
            if live_burn < celebrations::PLASMA_OVERDRIVE_REARM_TPM {
                self.plasma_armed = true;
            }
        }

        let mut tasks = Vec::new();
        let mut records_changed = self.sync_burn_peak_records();

        // 1. Thatched-Roof Cottages (cumulative tokens: 100M / 1B / 10B)
        let total_tokens = self.cumulative_observed_tokens();
        if let Some(tier) = celebrations::next_crossed_token_tier(
            total_tokens,
            self.milestone_records.highest_token_tier,
        ) {
            self.milestone_records.highest_token_tier = tier;
            records_changed = true;
            let label = celebrations::format_token_milestone(tier);
            let payload = celebrations::CelebrationPayload::new(
                format!("{label} TOKENS BURNINATED"),
                "Thatched-roof token cottages never stood a chance.",
                format!("{label} Milestone"),
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::ThatchedRoofCottages,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 2. Dragon Inferno (5M+ sustained tok/min volcanic dragon firestorm, rising-edge armed)
        if live_burn.is_finite()
            && live_burn >= celebrations::PLASMA_OVERDRIVE_TPM
            && (self.plasma_armed || !was_seeded && total_local == 0)
        {
            self.plasma_armed = false;
            let payload = celebrations::CelebrationPayload::new(
                "DRAGON INFERNO",
                "Five million tokens a minute — ancient dragon firestorm unleashed.",
                format!("{} tok/min", monitoring::rate(live_burn)),
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::PlasmaOverdrive,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 3. Personal Best (live tok/min beats saved best_tpm)
        if let Some(new_best) =
            celebrations::check_personal_best(live_burn, self.milestone_records.best_tpm)
            && new_best.is_finite()
            && new_best <= celebrations::MAX_PERSONAL_BEST_TPM
        {
            self.milestone_records.best_tpm = new_best;
            records_changed = true;
            let payload = celebrations::CelebrationPayload::new(
                "NEW PERSONAL BEST",
                "Overhead PR locked out — three white lights, good lift!",
                format!("{} tok/min", monitoring::rate(new_best)),
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::PersonalBest,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 4. Dragon Reborn (exhausted >= 95% resets to < 15% confirmed)
        if let Some(label) = phoenix_reborn {
            if self.can_trigger_live_tray_pulse(ctx) {
                self.trigger_tray_pulse(now);
            }
            let payload = celebrations::CelebrationPayload::new(
                "DRAGON REBORN",
                format!(
                    "{} quota cleared the ashes and snapped back to 100%.",
                    appearance::compact(&label, 36)
                ),
                "100% Ready",
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::PhoenixRebirth,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 5. Streak Hearth Upgrade (7d / 30d / 100d active coding days)
        let streak_days = self.current_streak_days();
        if let Some(tier) = celebrations::next_crossed_streak_tier(
            streak_days,
            self.milestone_records.highest_streak_tier,
        ) {
            self.milestone_records.highest_streak_tier = tier;
            if tier >= 100 {
                self.milestone_records.dragon_breath_hearth = true;
            }
            records_changed = true;
            let (headline, detail, badge) = if tier >= 100 {
                (
                    "100-DAY DRAGON BREATH",
                    "One hundred consecutive days — twin-plume Dragon Breath hearth unlocked.",
                    "100D Streak",
                )
            } else if tier >= 30 {
                (
                    "30-DAY GOLDEN HEARTH",
                    "Thirty consecutive days stoking the golden hearth core.",
                    "30D Streak",
                )
            } else {
                (
                    "7-DAY EMBER STREAK",
                    "Seven consecutive active coding days — hearth embers awakened.",
                    "7D Streak",
                )
            };
            let payload = celebrations::CelebrationPayload::new(headline, detail, badge);
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::StreakUpgrade,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 6. Castle Signal Braziers (all connected accounts online after >= 1 unhealthy/reauth)
        if runway_recovered {
            let payload = celebrations::CelebrationPayload::new(
                "CASTLE BRAZIERS LIT",
                "Every configured account verified online along the ramparts.",
                format!("{total_local} / {total_local} Lit"),
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::RunwayIgnition,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 7. Dragon's Token Hoard (banked reset credit count increased)
        if let Some((label, added)) = forge_glint {
            let payload = celebrations::CelebrationPayload::new(
                "DRAGON'S TOKEN HOARD",
                format!(
                    "{} banked fresh quota reset credits in the hoard.",
                    appearance::compact(&label, 36)
                ),
                format!("+{added} {}", if added == 1 { "Reset" } else { "Resets" }),
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::ForgeGlint,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 8. Forge Bellows Reignited (HTTP 429 cooldown cleared back to ready)
        if let Some(label) = cooldown_cleared {
            if self.can_trigger_live_tray_pulse(ctx) {
                self.trigger_tray_pulse(now);
            }
            let payload = celebrations::CelebrationPayload::new(
                "FORGE REIGNITED",
                format!(
                    "{} broke free of rate-limit cooldown and relit the forge.",
                    appearance::compact(&label, 36)
                ),
                "Ready",
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::CooldownSteam,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        // 9. Burninator's Hearth Draft (live burn surges above 100k tok/min, rising-edge armed)
        if self.convection_armed
            && live_burn.is_finite()
            && (celebrations::THERMAL_CONVECTION_TPM..celebrations::PLASMA_OVERDRIVE_TPM)
                .contains(&live_burn)
        {
            self.convection_armed = false;
            let payload = celebrations::CelebrationPayload::new(
                "HEARTH DRAFT STOKED",
                "Live token burn roaring above 100k tok/min on the grate.",
                format!("{} tok/min", monitoring::rate(live_burn)),
            );
            if let Some(t) = self.queue_or_trigger_celebration(
                celebrations::CelebrationKind::ThermalConvection,
                payload,
                ctx,
                now,
            ) {
                tasks.push(t);
            }
        }

        if records_changed {
            tasks.push(self.persist_preferences());
        }
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }
    fn live_burn(&self) -> f64 {
        if self.args.demo {
            return self.snapshot.as_ref().map_or(0., Snapshot::burn);
        }
        self.usage_snapshot_arc().map_or_else(
            || self.snapshot.as_ref().map_or(0., Snapshot::burn),
            |s| s.burn(now_ms()),
        )
    }
    pub(crate) fn update_badge_visible(&self) -> bool {
        self.update_state.update().is_some()
    }
    pub(crate) fn update_press(&self, message: Message) -> Option<Message> {
        let busy = matches!(
            self.update_state,
            trogdor::updater::UpdateCheckState::Checking
                | trogdor::updater::UpdateCheckState::Installing
        );
        if self.args.capture.is_some() {
            return Some(message);
        }
        if self.args.demo || busy {
            return None;
        }
        Some(message)
    }
    fn start_update_check(&mut self) -> Task<Message> {
        if self.args.demo || self.args.capture.is_some() {
            return Task::none();
        }
        if matches!(
            self.update_state,
            trogdor::updater::UpdateCheckState::Checking
                | trogdor::updater::UpdateCheckState::Installing
        ) {
            return Task::none();
        }
        self.update_generation = self.update_generation.wrapping_add(1);
        let epoch = self.update_generation;
        self.update_state = trogdor::updater::UpdateCheckState::Checking;
        let config = trogdor::updater::UpdateConfig::builtin().with_channel(self.update_channel);
        Task::perform(
            async move {
                match tokio::spawn(
                    async move { trogdor::updater::check_for_updates(&config).await },
                )
                .await
                {
                    Ok(state) => state,
                    Err(_) => {
                        trogdor::updater::UpdateCheckState::Error("Update check failed.".into())
                    }
                }
            },
            move |state| Message::UpdateChecked(epoch, state),
        )
    }
    fn apply_update_check(&mut self, epoch: u64, state: trogdor::updater::UpdateCheckState) {
        if epoch != self.update_generation || self.args.capture.is_some() || self.args.demo {
            return;
        }
        match state {
            trogdor::updater::UpdateCheckState::NoPublishedRelease => {
                self.update_offer = None;
                self.update_verified_path = None;
                self.update_state = trogdor::updater::UpdateCheckState::NoPublishedRelease;
            }
            trogdor::updater::UpdateCheckState::UpToDate => {
                self.update_offer = None;
                self.update_verified_path = None;
                self.update_state = trogdor::updater::UpdateCheckState::UpToDate;
            }
            trogdor::updater::UpdateCheckState::Available(info) => {
                let config =
                    trogdor::updater::UpdateConfig::builtin().with_channel(self.update_channel);
                if !config.channel().allows(&info.version)
                    || info.version <= *config.current()
                    || trogdor::updater::validate_release_page_url(&info.html_url, &config).is_err()
                {
                    self.update_offer = None;
                    self.update_state =
                        trogdor::updater::UpdateCheckState::Error("Update check failed.".into());
                    return;
                }
                self.update_offer = Some((*info).clone());
                self.update_state = trogdor::updater::UpdateCheckState::Available(info);
            }
            trogdor::updater::UpdateCheckState::Error(message) => {
                self.update_offer = None;
                self.update_state =
                    trogdor::updater::UpdateCheckState::Error(one_line_update(&message));
            }
            trogdor::updater::UpdateCheckState::Idle
            | trogdor::updater::UpdateCheckState::Checking
            | trogdor::updater::UpdateCheckState::Installing
            | trogdor::updater::UpdateCheckState::ReadyToRelaunch => {
                self.update_state =
                    trogdor::updater::UpdateCheckState::Error("Update check failed.".into());
            }
        }
    }
    fn begin_install(&mut self) -> Task<Message> {
        if self.args.capture.is_some() || self.args.demo {
            return Task::none();
        }
        if matches!(
            self.update_state,
            trogdor::updater::UpdateCheckState::Checking
                | trogdor::updater::UpdateCheckState::Installing
        ) {
            return Task::none();
        }
        let Some(info) = self.update_state.update().cloned() else {
            return Task::none();
        };
        let config = trogdor::updater::UpdateConfig::builtin().with_channel(self.update_channel);
        if !config.channel().allows(&info.version) || info.version <= *config.current() {
            self.update_offer = None;
            self.update_state = trogdor::updater::UpdateCheckState::UpToDate;
            return Task::none();
        }
        if trogdor::updater::validate_release_page_url(&info.html_url, &config).is_err() {
            self.update_offer = None;
            self.update_state = trogdor::updater::UpdateCheckState::Error(
                "Release page URL is not allowed.".into(),
            );
            return Task::none();
        }
        self.update_generation = self.update_generation.wrapping_add(1);
        let epoch = self.update_generation;
        self.update_offer = Some(info.clone());
        self.update_state = trogdor::updater::UpdateCheckState::Installing;
        let root = self.store.root.clone();
        Task::perform(
            async move {
                match tokio::spawn(async move {
                    trogdor::updater::download_and_stage_update(&config, &info, &root)
                        .await
                        .map_err(|err| trogdor::updater::public_error(&err))
                })
                .await
                {
                    Ok(result) => result,
                    Err(_) => Err("Update install failed.".into()),
                }
            },
            move |result| Message::UpdateInstalled(epoch, result),
        )
    }
    fn finish_install(
        &mut self,
        epoch: u64,
        result: Result<trogdor::updater::InstallOutcome, String>,
    ) -> Task<Message> {
        if epoch != self.update_generation || self.args.capture.is_some() || self.args.demo {
            return Task::none();
        }
        match result {
            Ok(trogdor::updater::InstallOutcome::ReadyToRelaunch) => {
                self.update_state = trogdor::updater::UpdateCheckState::ReadyToRelaunch;
                self.schedule_relaunch()
            }
            Ok(trogdor::updater::InstallOutcome::NeedsManualInstall {
                verified_archive,
                release_page,
            }) => {
                let config =
                    trogdor::updater::UpdateConfig::builtin().with_channel(self.update_channel);
                if trogdor::updater::validate_release_page_url(&release_page, &config).is_err() {
                    self.error = Some("Release page URL is not allowed.".into());
                }
                self.update_verified_path = Some(verified_archive.clone());
                self.notice = Some(verified_archive_notice(&verified_archive));
                if let Some(info) = self.update_offer.clone() {
                    self.update_state =
                        trogdor::updater::UpdateCheckState::Available(Box::new(info));
                }
                Task::none()
            }
            Err(message) => {
                let message = one_line_update(&message);
                self.error = Some(message.clone());
                if let Some(info) = self.update_offer.clone() {
                    self.update_state =
                        trogdor::updater::UpdateCheckState::Available(Box::new(info));
                } else {
                    self.update_state = trogdor::updater::UpdateCheckState::Error(message);
                }
                Task::none()
            }
        }
    }
    fn open_release_notes(&mut self) -> Task<Message> {
        if self.args.capture.is_some() || self.args.demo {
            return Task::none();
        }
        let Some(info) = self
            .update_state
            .update()
            .cloned()
            .or_else(|| self.update_offer.clone())
        else {
            return Task::none();
        };
        let config = trogdor::updater::UpdateConfig::builtin().with_channel(self.update_channel);
        let url = match trogdor::updater::validate_release_page_url(&info.html_url, &config) {
            Ok(url) => url,
            Err(err) => {
                self.error = Some(trogdor::updater::public_error(&err));
                return Task::none();
            }
        };
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || open_allowlisted_https(&url))
                    .await
                    .unwrap_or_else(|_| Err("Browser launcher stopped.".into()))
            },
            Message::ReleaseNotesOpened,
        )
    }
    fn schedule_relaunch(&self) -> Task<Message> {
        let args = relaunch_arg_list(&self.args);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    trogdor::updater::relaunch_current_app(&args)
                        .map_err(|err| trogdor::updater::public_error(&err))
                })
                .await
                .unwrap_or_else(|_| Err("Could not relaunch Trogdor.".into()))
            },
            Message::UpdateRelaunched,
        )
    }
    fn persist_preferences(&mut self) -> Task<Message> {
        if self.preferences_saving {
            self.preferences_dirty = true;
            return Task::none();
        }
        self.save_appearance()
    }
    fn music_changed(&mut self) -> Task<Message> {
        if let Some(player) = &self.player {
            player.update(self.music);
        }
        self.persist_preferences()
    }
    fn save_appearance(&mut self) -> Task<Message> {
        self.preferences_saving = true;
        let store = self.store.clone();
        let preferences = DesktopPreferences {
            theme: self.theme,
            motion: self.motion,
            music: self.music,
            fire: self.fire,
            menu_bar: self.menu_bar_enabled,
            status_bar_view: self.status_bar_view,
            burnination_splash: self.burnination_splash,
            auto_check_updates: self.auto_check_updates,
            update_channel: self.update_channel,
            refresh: self.refresh.clone(),
            standby_quota_secs: self.standby_quota_secs,
            auto_refresh_sessions: self.auto_refresh_sessions,
            charts: self.charts,
            celebration_level: self.celebration_level,
            milestone_records: self.milestone_records.clone(),
        };
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || store.save_desktop_preferences(&preferences))
                    .await
                    .map_err(|_| "Preference task could not finish.".to_string())?
                    .map_err(|e| e.to_string())
            },
            Message::AppearanceSaved,
        )
    }
}

#[cfg(test)]
mod ux_tests {
    use super::*;
    #[test]
    fn visual_menu_projects_every_provider_and_keeps_stale_unknown_and_budget_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let now = now_ms();
        let accounts = trogdor::refresh::PROVIDERS
            .iter()
            .filter(|p| **p != "openrouter")
            .enumerate()
            .map(|(i, p)| trogdor::crew::Account {
                key: format!("{p}:fixture"),
                harness: p.to_string(),
                label: format!("{p} account"),
                active: i == 0,
                metrics: trogdor::analytics::Metrics {
                    observed_at: now,
                    last_activity: Some(now),
                    minute_burn: vec![0, 40, 80],
                    velocity: 12.,
                    tokens_24h: 120,
                    ..Default::default()
                },
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 30.,
                    reset_at: None,
                    observed_at: now - 180_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            })
            .collect();
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts,
            ..Default::default()
        });
        app.openrouter.configured = true;
        app.openrouter.observed_at = now;
        app.openrouter.credits_at = now;
        app.openrouter.total_credits = Some(100.);
        app.openrouter.total_usage = Some(25.);
        app.openrouter.limit_known = true; // An uncapped key is not an empty/full numeric quota.
        let before = app.store.policy().unwrap();
        let model = app.menu_dashboard();
        assert_eq!(model.accounts.len(), 9);
        assert!(model.accounts[0].active);
        for p in trogdor::refresh::PROVIDERS {
            assert!(model.accounts.iter().any(|a| a.provider == p));
        }
        let claude = model
            .accounts
            .iter()
            .find(|a| a.provider == "claude")
            .unwrap();
        assert!(claude.history_known);
        assert!(
            claude
                .gauges
                .iter()
                .any(|g| g.label == "5-hour window" && g.percent.is_none())
        );
        assert!(
            claude
                .gauges
                .iter()
                .any(|g| g.label == "Weekly" && g.percent == Some(30.) && !g.fresh)
        );
        let cloud = model
            .accounts
            .iter()
            .find(|a| a.provider == "openrouter")
            .unwrap();
        assert_eq!(cloud.gauges[0].percent, Some(25.));
        assert_eq!(cloud.gauges[1].value, "No key cap");
        assert_eq!(cloud.gauges[1].percent, None);
        app.openrouter.observed_at = now + 60_000;
        let future = app.menu_dashboard();
        assert!(
            !future
                .accounts
                .iter()
                .find(|a| a.provider == "openrouter")
                .unwrap()
                .gauges[1]
                .fresh
        );
        app.crew_inventory.as_mut().unwrap().accounts[0].limits[0].used_pct = f64::NAN;
        let changed = app.menu_dashboard();
        let mutated_provider = &app.crew_inventory.as_ref().unwrap().accounts[0].harness;
        assert!(
            changed
                .accounts
                .iter()
                .find(|a| a.provider == *mutated_provider)
                .unwrap()
                .gauges
                .iter()
                .all(|g| g.percent.is_none())
        );
        app.next_routes = Some(menu::NextRoutes {
            at: now + 60_000,
            rows: vec![],
            warnings: vec![],
        });
        assert!(app.menu_dashboard().next.contains("expired"));
        assert_eq!(app.store.policy().unwrap(), before);
    }
    #[test]
    fn refresh_settings_apply_per_provider_and_cloud_jobs_do_not_overlap() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.args.capture = None;
        app.args.demo = false;
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            dir.path().into(),
            dir.path().join("crew"),
        ));
        app.edit_refresh_provider("openrouter".into());
        app.refresh_usage = "30".into();
        app.refresh_quota = "600".into();
        app.preferences_saving = true;
        let _ = app.update(Message::SaveRefresh);
        assert_eq!(app.refresh.get("openrouter").quota_secs, 600);
        assert_eq!(app.refresh.get("codex").usage_secs, 5);
        app.openrouter_polled = Some(Instant::now() - Duration::from_secs(65));
        let _ = app.load_openrouter(false);
        assert!(!app.openrouter_polling);
        app.refresh.0.get_mut("openrouter").unwrap().quota_secs = 60;
        let _ = app.load_openrouter(false); // Dropped tasks never execute network requests.
        assert!(app.openrouter_polling);
        let started = app.openrouter_polled;
        let _ = app.load_openrouter(true);
        assert_eq!(app.openrouter_polled, started);
        app.openrouter_polling = false;
        let _ = app.load_openrouter(true);
        assert!(app.openrouter_polling);
        app.refresh_quota = "0".into();
        let _ = app.update(Message::SaveRefresh);
        assert_eq!(app.refresh.get("openrouter").quota_secs, 60);
        assert!(app.error.as_ref().unwrap().contains("60"));
    }
    #[test]
    fn standalone_readiness_never_claims_an_empty_or_unready_pool_can_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = app(store.clone());
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        assert!(app.routing_header().contains("account setup needed"));
        store.add(Provider::Codex, "one", None).unwrap();
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        assert!(app.routing_header().contains("monitor stopped"));
        store.heartbeat(now_ms()).unwrap();
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        assert!(
            app.routing_header()
                .contains("waiting for eligible capacity")
        );
        store
            .observe(
                "one",
                &Observation {
                    observed_at_ms: now_ms(),
                    source: "fixture".into(),
                    windows: vec![QuotaWindow {
                        key: "weekly".into(),
                        label: "Weekly".into(),
                        used_pct: 10.,
                        resets_at_ms: None,
                    }],
                    usage_complete: true,
                    quota_complete: true,
                    tokens_24h: 0,
                    tokens_per_minute: 0.,
                    note: None,
                },
            )
            .unwrap();
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        assert!(app.routing_header().contains("owns account handoffs"));
        store
            .update_policy(|p| {
                p.paused = true;
                Ok(())
            })
            .unwrap();
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        assert!(app.routing_header().contains("routing paused"));
    }
    #[test]
    fn reviewing_handoff_context_preserves_drafts_and_restores_its_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.chat_request = text_editor::Content::with_text("Unsaved request");
        let _ = app.update(Message::ReviewHandoff("different".into()));
        assert_eq!(app.chat_id, "work");
        assert_eq!(app.chat_request.text(), "Unsaved request");
        assert!(app.error.as_ref().unwrap().contains("draft"));
        app.chat_request = text_editor::Content::new();
        let _ = app.update(Message::ReviewHandoff("different".into()));
        assert_eq!(app.chat_id, "different");
        assert_eq!(app.page, Page::Conversation);
        assert!(app.busy);
        let saved = conversation::Conversation {
            id: "different".into(),
            workspace: dir.path().join("project"),
            turns: vec![],
            pending: None,
            allowed_providers: vec![Provider::Codex],
        };
        let _ = app.update(Message::ChatLoaded(Ok(Some(saved.clone()))));
        assert_eq!(PathBuf::from(&app.chat_workspace), saved.workspace);
        assert!(!app.busy);
    }
    #[test]
    fn saved_mode_and_runtime_are_distinct_and_crew_exit_never_enables_private_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let config = dir.path().join(".config/crew");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("registry.json"), b"{}").unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop"]).unwrap();
        args.capture = Some(dir.path().join("test.png"));
        args.capture_home = Some(dir.path().into());
        store.save_routing_mode(RoutingMode::Standalone).unwrap();
        assert_eq!(
            App::new(store.clone(), args.clone()).0.routing_mode(),
            RoutingMode::Standalone
        );
        store.save_routing_mode(RoutingMode::Crew).unwrap();
        let mut app = App::new(store, args).0;
        assert_eq!(app.routing_mode(), RoutingMode::Crew);
        for availability in [
            trogdor::crew::Availability {
                detected: true,
                running: Some(true),
            },
            trogdor::crew::Availability {
                detected: true,
                running: Some(false),
            },
            trogdor::crew::Availability::default(),
        ] {
            let _ = app.update(Message::CrewAvailability(availability));
            assert_eq!(app.routing_mode(), RoutingMode::Crew);
            assert!(app.embedded.is_none());
            assert!(app.routing_header().starts_with("Crew mode"));
        }
        assert!(app.routing_header().contains("unavailable"));
        // A missing configuration path must not turn a selected Crew mode into standalone.
        app.crew_locations = None;
        let _ = app.update(Message::Start);
        assert_eq!(app.routing_mode(), RoutingMode::Crew);
        assert!(app.embedded.is_none());
    }
    #[test]
    fn routing_changes_reject_busy_edits_duplicate_clicks_and_old_observations() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            dir.path().into(),
            dir.path().into(),
        ));
        app.crew_availability = trogdor::crew::Availability {
            detected: true,
            running: Some(true),
        };
        app.policy_edited = true;
        let _ = app.update(Message::UseCrewRouting(true));
        assert!(app.routing_target.is_none());
        assert_eq!(app.mode_epoch, 0);
        app.policy_edited = false;
        app.busy = true;
        let _ = app.update(Message::UseCrewRouting(true));
        assert!(app.routing_target.is_none());
        app.busy = false;
        let _ = app.update(Message::UseCrewRouting(true));
        assert_eq!(app.routing_target, Some(RoutingMode::Crew));
        let epoch = app.mode_epoch;
        let _ = app.update(Message::UseCrewRouting(false));
        assert_eq!(app.mode_epoch, epoch);
        let _ = app.update(Message::Loaded(
            epoch - 1,
            Ok(app.store.snapshot(now_ms()).unwrap()),
        ));
        let _ = app.update(Message::StandaloneUsage(epoch - 1, Ok(Default::default())));
        let _ = app.update(Message::CrewLoaded(epoch - 1, Ok(Default::default())));
        assert!(app.snapshot.is_none());
        assert!(app.crew_snapshot.is_none());
        // Apply the same completion event used by the asynchronous switch worker.
        let _ = app.update(Message::RoutingChanged(Ok(std::sync::Arc::new(
            routing::Transition {
                epoch,
                mode: RoutingMode::Crew,
                error: None,
                monitor: Default::default(),
            },
        ))));
        assert_eq!(app.routing_mode(), RoutingMode::Crew);
        assert!(!app.busy);
        let _ = app.update(Message::Loaded(
            epoch - 1,
            Ok(app.store.snapshot(now_ms()).unwrap()),
        ));
        let _ = app.update(Message::StandaloneUsage(epoch - 1, Ok(Default::default())));
        assert!(app.snapshot.is_none());
        assert!(app.crew_snapshot.is_none());
        let _ = app.update(Message::Start);
        assert!(app.embedded.is_none());
    }
    #[test]
    fn crew_observer_blocks_routing_but_keeps_music_and_navigation_usable() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.mode = RoutingMode::Crew;
        app.crew_locations = Some(trogdor::crew::Locations::new(
            dir.path().into(),
            dir.path().join("crew"),
        ));
        for message in [
            Message::Start,
            Message::Stop,
            Message::OpenSetup,
            Message::Save,
            Message::Pause,
            Message::Select("one".into()),
            Message::Toggle("one".into(), false),
            Message::Launch("one".into()),
            Message::ChatSend,
            Message::SaveBudget,
        ] {
            let _ = app.update(message);
            assert!(
                app.error
                    .as_ref()
                    .unwrap()
                    .contains("Crew owns account routing")
            );
            assert!(app.embedded.is_none());
            assert!(app.store.accounts().unwrap().is_empty());
        }
        // Private Trogdor account auth controls are permitted in Crew mode (never touch Crew).
        app.args.capture = None;
        for message in [
            Message::LaunchLogin("one".into()),
            Message::VerifyAuth("one".into()),
            Message::Login("one".into()),
        ] {
            app.busy = false;
            app.error = None;
            let _ = app.update(message);
            assert!(
                !app.error
                    .as_deref()
                    .is_some_and(|e| e.contains("Crew owns account routing")),
                "private auth message should not be blocked by Crew guard"
            );
        }
        let _ = app.update(Message::Navigate(Page::Settings));
        assert_eq!(app.page, Page::Settings);
        let _ = app.update(Message::MusicEnabled(false));
        assert!(!app.music.enabled);
        let _ = app.update(Message::MusicTrack(MusicTrack::DragonOfTheBuildForge));
        assert!(app.preferences_dirty);
        let _ = app.update(Message::MusicVolume(37));
        let _ = app.update(Message::AppearanceSaved(Ok(())));
        assert!(!app.preferences_dirty);
        assert!(app.preferences_saving);
        assert_eq!(app.music.volume, 37);
    }
    fn app(store: Store) -> App {
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(store.root.join("test.png"));
        App::new(store, args).0
    }
    #[test]
    fn navigation_cannot_drop_a_running_setup_or_unsaved_routing_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let mut setup = setup::Setup::new(None);
        setup.busy = true;
        app.setup = Some(setup);
        let _ = app.update(Message::Navigate(Page::Routing));
        assert!(app.setup.is_some());
        assert_eq!(app.page, Page::Accounts);
        let _ = app.update(Message::Setup(setup::Message::Cancel));
        assert!(app.setup.is_some());
        let _ = app.update(Message::Threshold("83".into()));
        let _ = app.update(Message::Window("weekly".into()));
        assert_eq!(app.threshold, "83");
        assert_eq!(app.window, "All windows");
        assert!(app.error.is_some());
        app.setup.as_mut().unwrap().busy = false;
        let _ = app.update(Message::Setup(setup::Message::Cancel));
        assert!(app.setup.is_none());
    }
    #[test]
    fn a_saved_budget_closes_its_editor_and_conversation_navigation_keeps_the_draft() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.pending = Some(Pending::Budget);
        app.budget_edit = Some(("work".into(), "20000".into()));
        let _ = app.update(Message::Finished(Ok("Budget saved".into())));
        assert!(app.budget_edit.is_none());
        app.chat_request = text_editor::Content::with_text("Keep this request");
        app.chat_provider = Provider::Claude;
        let _ = app.update(Message::Navigate(Page::Routing));
        let _ = app.update(Message::OpenChat);
        assert_eq!(app.chat_request.text(), "Keep this request");
        assert_eq!(app.chat_provider, Provider::Claude);
        assert_eq!(app.page, Page::Conversation);
    }
    #[test]
    fn inspector_reset_and_recovery_have_safe_return_paths() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = app(store.clone());
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        let _ = app.update(Message::Inspect("work".into()));
        assert_eq!(app.inspected.as_deref(), Some("work"));
        let _ = app.update(Message::Inspect("work".into()));
        assert!(app.inspected.is_none());
        let _ = app.update(Message::Threshold("83".into()));
        let _ = app.update(Message::ResetRouting);
        assert!(!app.policy_edited);
        assert_eq!(app.threshold, "90");
        let _ = app.update(Message::Window("weekly".into()));
        assert_eq!(app.window, "weekly");
        app.chat_request = text_editor::Content::with_text("Reviewed the interrupted workspace");
        app.pending = Some(Pending::Recovery);
        let _ = app.update(Message::Finished(Ok("Recovery saved".into())));
        assert!(app.chat_request.text().is_empty());
    }

    #[test]
    fn tray_panel_toggle_navigation_escape_and_disable_state_transitions() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.inspected = Some("keep-me".into());
        assert!(app.tray_window.is_none());

        let _ = app.update(Message::TrayAction(menu::Action::TogglePanel));
        let tray_id = app.tray_window.expect("tray window opens on TogglePanel");
        assert_ne!(tray_id, app.main_window);
        assert_eq!(app.window_title(tray_id), "Trogdor · Status");
        assert_eq!(
            app.window_title(app.main_window),
            "Trogdor · Account control"
        );

        let _ = app.update(Message::TrayPage(2));
        assert_eq!(app.tray_page, 2);

        // Escape inside the tray panel closes only the tray panel, preserving main window state.
        let _ = app.update(Message::Event(
            tray_id,
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                physical_key: iced::keyboard::key::Physical::Code(
                    iced::keyboard::key::Code::Escape,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::default(),
                text: None,
                repeat: false,
            }),
        ));
        assert!(app.tray_window.is_none());
        assert_eq!(app.inspected.as_deref(), Some("keep-me"));

        // Navigating from the tray panel closes it and routes the main window.
        let _ = app.update(Message::TrayAction(menu::Action::TogglePanel));
        assert!(app.tray_window.is_some());
        let _ = app.update(Message::TrayAction(menu::Action::Settings));
        assert!(app.tray_window.is_none());
        assert_eq!(app.page, Page::Settings);

        // Disabling the status icon in Settings also closes any open tray panel.
        let _ = app.update(Message::TrayAction(menu::Action::TogglePanel));
        assert!(app.tray_window.is_some());
        app.preferences_saving = true;
        let _ = app.update(Message::MenuBar(false));
        assert!(!app.menu_bar_enabled);
        assert!(app.tray_window.is_none());

        // Second TogglePanel closes an open panel cleanly.
        let _ = app.update(Message::TrayAction(menu::Action::TogglePanel));
        assert!(app.tray_window.is_some());
        let _ = app.update(Message::TrayAction(menu::Action::TogglePanel));
        assert!(app.tray_window.is_none());
    }

    #[test]
    fn status_panel_view_builds_cleanly_for_hostile_strings_and_missing_quotas() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let now = now_ms();
        let accounts = (0..10)
            .map(|i| trogdor::crew::Account {
                key: format!("claude:acct-{i}"),
                harness: "claude".into(),
                label: format!("Hostile\x07\x1b[31m\rLabel {i}"),
                active: i == 0,
                metrics: trogdor::analytics::Metrics {
                    observed_at: now,
                    last_activity: if i == 0 { Some(now) } else { None },
                    minute_burn: if i == 0 { vec![0, 25, 100] } else { vec![] },
                    velocity: 42.,
                    tokens_24h: 1200,
                    ..Default::default()
                },
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly\x00".into(),
                    used_pct: if i % 2 == 0 { f64::NAN } else { 64.5 },
                    reset_at: None,
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            })
            .collect();
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts,
            ..Default::default()
        });
        app.tray_page = 99; // Clamped safely by page_range.
        let _ = app.status_panel_view();
    }

    #[test]
    fn rapid_appearance_and_motion_toggles_coalesce_and_invalidate_dock_icon() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.dock_heat = Some((3, DesktopTheme::Graphite));
        app.preferences_saving = true;
        app.preferences_dirty = false;

        let _ = app.update(Message::Appearance(DesktopTheme::Midnight));
        assert_eq!(app.theme, DesktopTheme::Midnight);
        assert!(app.preferences_dirty);
        assert_ne!(app.dock_heat, Some((3, DesktopTheme::Graphite)));

        let prev_motion = app.motion;
        let _ = app.update(Message::Motion(!prev_motion));
        assert_eq!(app.motion, !prev_motion);
        assert!(app.preferences_dirty);

        let _ = app.update(Message::AppearanceSaved(Ok(())));
        assert!(app.preferences_saving);
        assert!(!app.preferences_dirty);

        let _ = app.update(Message::AppearanceSaved(Ok(())));
        assert!(!app.preferences_saving);
    }

    #[test]
    fn background_session_discovery_does_not_prepare_git_handoffs_until_continue_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let session = trogdor::harvest::LiveSession {
            harness: trogdor::harvest::Harness::Codex,
            account_key: "codex:fixture".into(),
            account_label: "Fixture".into(),
            session_id: "session".into(),
            workspace: Some(dir.path().into()),
            project_name: "Fixture".into(),
            title: "Saved work".into(),
            last_active_ms: now_ms(),
            transcript_path: dir.path().join("session.jsonl"),
            source_config_root: dir.path().into(),
            file_bytes: 100,
        };
        for page in [Page::Accounts, Page::Providers, Page::Usage] {
            app.page = page;
            let task = app.update(Message::SessionsScanned(
                app.mode_epoch,
                vec![session.clone()],
            ));
            assert_eq!(
                task.units(),
                0,
                "Background scan scheduled workspace inspection"
            );
            assert!(app.handoff_preview.is_none());
            assert_eq!(app.live_sessions.len(), 1);
        }
        // The explicit Continue navigation still prepares the selected handoff.
        let task = app.update(Message::Navigate(Page::Conversation));
        assert!(task.units() > 0);
        app.advanced_runner = true;
        assert_eq!(app.load_selected_handoff_preview().units(), 0);
    }

    #[test]
    fn standalone_usage_retains_checked_private_quotas() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let now = now_ms();
        let root = dir.path().join("profiles/standby/.claude");
        let checked = trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "claude:standby".into(),
                id: "standby".into(),
                harness: "claude".into(),
                root: root.clone(),
                vendor_source: trogdor::quota::SOURCE_CLI.into(),
                quota_status: "fresh".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly · All models".into(),
                    used_pct: 42.0,
                    reset_at: Some(now + 86_400_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let _ = app.update(Message::QuotasLoaded(
            false,
            Ok(checked),
            None,
            accounts::QuotaRefreshScope::All,
        ));

        // Subsequent StandaloneUsage poll returns fresh usage without direct quota windows;
        // checked private quotas must be preserved on both private_inventory and crew_snapshot.
        let usage_poll = trogdor::crew::Snapshot {
            observed_at: now + 5_000,
            accounts: vec![trogdor::crew::Account {
                key: "claude:standby".into(),
                id: "standby".into(),
                harness: "claude".into(),
                root,
                ..Default::default()
            }],
            ..Default::default()
        };
        let epoch = app.mode_epoch;
        let _ = app.update(Message::StandaloneUsage(epoch, Ok(usage_poll)));
        let priv_acct = &app.private_inventory.as_ref().unwrap().accounts[0];
        let snap_acct = &app.crew_snapshot.as_ref().unwrap().accounts[0];
        assert_eq!(priv_acct.limits.len(), 1);
        assert_eq!(priv_acct.limits[0].used_pct, 42.0);
        assert_eq!(priv_acct.vendor_source, trogdor::quota::SOURCE_CLI);
        assert_eq!(snap_acct.limits.len(), 1);
        assert_eq!(snap_acct.limits[0].used_pct, 42.0);
    }

    #[test]
    fn burnination_escape_consumes_only_splash_and_disable_persists_quiescent() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.args.capture = None;
        app.focused = true;
        app.motion = true;
        app.inspected = Some("crew:claude:work".into());

        // Trigger preview -> active & animating at 16ms on any page.
        let _ = app.update(Message::PreviewBurnination);
        assert!(app.burnination.is_active());
        assert!(app.burnination.is_animating());
        assert_eq!(app.frame_interval(), Some(Duration::from_millis(16)));

        // Escape on main_window dismisses ONLY the splash, preserving inspected account!
        let _ = app.update(Message::Event(
            app.main_window,
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                physical_key: iced::keyboard::key::Physical::Unidentified(
                    iced::keyboard::key::NativeCode::Unidentified,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            }),
        ));
        assert!(!app.burnination.is_active());
        assert_eq!(app.frame_interval(), None);
        assert_eq!(app.inspected.as_deref(), Some("crew:claude:work"));

        // Disable splash dismisses active splash and sets preference to false even while routing_target is active.
        let _ = app.update(Message::PreviewBurnination);
        assert!(app.burnination.is_active());
        app.routing_target = Some(RoutingMode::Crew);
        app.preferences_saving = true;
        let _ = app.update(Message::DisableBurninationSplash);
        assert!(!app.burnination.is_active());
        assert!(!app.burnination_splash);
        assert!(app.preferences_dirty);
        app.routing_target = None;

        // Unfocused immediately drops 16ms frame subscription; DismissBurnination works while routing_target is Some.
        let _ = app.update(Message::PreviewBurnination);
        assert_eq!(app.frame_interval(), Some(Duration::from_millis(16)));
        let _ = app.update(Message::Event(
            app.main_window,
            iced::Event::Window(iced::window::Event::Unfocused),
        ));
        assert_eq!(app.frame_interval(), None);
        app.routing_target = Some(RoutingMode::Standalone);
        let _ = app.update(Message::DismissBurnination);
        assert!(!app.burnination.is_active());
    }

    #[test]
    fn fresh_burn_direct_handles_mixed_provider_cadences_and_rejects_stale_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let now = now_ms();

        // 1. Stale self.snapshot (snap.now_ms 1 hour old) must return None against live `now`.
        let old = now - 3_600_000;
        app.snapshot = Some(Snapshot {
            accounts: vec![AccountView {
                account: Account {
                    id: "old".into(),
                    provider: Provider::Claude,
                    enabled: true,
                    authenticated: true,
                    daily_token_limit: None,
                },
                readiness: Readiness::Ready,
                active: true,
                sessions: 0,
                observation: Some(Observation {
                    observed_at_ms: old,
                    source: "test".into(),
                    windows: vec![],
                    tokens_24h: 0,
                    tokens_per_minute: 1_500_000.0,
                    usage_complete: true,
                    quota_complete: true,
                    note: None,
                }),
            }],
            policy: Policy::default(),
            events: vec![],
            handoffs: vec![],
            service_seen_at_ms: Some(old),
            now_ms: old,
        });
        assert_eq!(app.fresh_burn_direct(now), None);

        // 2. Mixed-cadence providers: one idle provider stale (>120s) + one fresh provider at 1.2M -> Some(1_200_000.0).
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            metrics: trogdor::analytics::Metrics {
                observed_at: now - 300_000, // combined min timestamp is stale!
                velocity: 1_200_000.0,
                ..Default::default()
            },
            providers: vec![
                trogdor::crew::ProviderUsage {
                    harness: "gemini".into(),
                    accounts: 1,
                    metrics: trogdor::analytics::Metrics {
                        observed_at: now - 300_000,
                        velocity: 999_999.0, // stale -> excluded
                        ..Default::default()
                    },
                    ..Default::default()
                },
                trogdor::crew::ProviderUsage {
                    harness: "claude".into(),
                    accounts: 1,
                    metrics: trogdor::analytics::Metrics {
                        observed_at: now,
                        velocity: 1_200_000.0, // fresh -> included
                        ..Default::default()
                    },
                    ..Default::default()
                },
                trogdor::crew::ProviderUsage {
                    harness: "codex".into(),
                    accounts: 1,
                    metrics: trogdor::analytics::Metrics {
                        observed_at: now,
                        velocity: f64::NAN, // hostile -> ignored
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        assert_eq!(app.fresh_burn_direct(now), Some(1_200_000.0));
    }

    #[test]
    fn per_screen_chart_switchers_update_independently_and_trigger_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        assert_eq!(app.charts.usage_burn, trogdor::model::TimeSeriesViz::Bars);
        assert_eq!(app.charts.usage_models, trogdor::model::ModelMixViz::Donut);
        assert_eq!(app.charts.account_models, trogdor::model::ModelMixViz::Bars);
        assert_eq!(
            app.charts.account_details,
            trogdor::model::AccountDetailsViz::Bars
        );

        // Changing account_models must NOT mutate usage_models, and must schedule persistence.
        let _ = app.update(Message::AccountModelsViz(
            trogdor::model::ModelMixViz::Donut,
        ));
        assert_eq!(
            app.charts.account_models,
            trogdor::model::ModelMixViz::Donut
        );
        assert_eq!(app.charts.usage_models, trogdor::model::ModelMixViz::Donut);
        assert!(app.preferences_saving);

        // Coalesced dirty flag triggers when another chart screen changes mid-save.
        let _ = app.update(Message::AccountDetailsViz(
            trogdor::model::AccountDetailsViz::Gauges,
        ));
        let _ = app.update(Message::UsageBurnViz(
            trogdor::model::TimeSeriesViz::Lollipop,
        ));
        let _ = app.update(Message::AccountUsageViz(
            trogdor::model::TimeSeriesViz::Area,
        ));
        let _ = app.update(Message::UsageModelsViz(trogdor::model::ModelMixViz::Share));
        let _ = app.update(Message::CloudUsageViz(
            trogdor::model::TimeSeriesViz::Lollipop,
        ));
        assert!(app.preferences_dirty);
        assert_eq!(
            app.charts.account_details,
            trogdor::model::AccountDetailsViz::Gauges
        );
        assert_eq!(
            app.charts.usage_burn,
            trogdor::model::TimeSeriesViz::Lollipop
        );
        assert_eq!(
            app.charts.account_usage,
            trogdor::model::TimeSeriesViz::Area
        );
        assert_eq!(app.charts.usage_models, trogdor::model::ModelMixViz::Share);
        assert_eq!(
            app.charts.cloud_usage,
            trogdor::model::TimeSeriesViz::Lollipop
        );
        assert_eq!(
            app.charts.account_models,
            trogdor::model::ModelMixViz::Donut
        );
    }

    #[test]
    fn shim_async_completions_unwedge_during_routing_switch_and_drain_cancels_on_removal() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        let now = now_ms();
        let cfg = dir.path().join(".claude-work");
        std::fs::create_dir_all(&cfg).unwrap();

        // 1. ShimActionDone & ShimDrainCommitted must clear shim_busy even when routing_target is Some.
        app.routing_target = Some(RoutingMode::Crew);
        app.shim_busy = true;
        let _ = app.update(Message::ShimActionDone(Err("simulated error".into())));
        assert!(!app.shim_busy);

        app.shim_busy = true;
        app.pending_drains.insert(
            trogdor::shim::ShimTool::Claude,
            trogdor::shim::PendingDrain::new(
                trogdor::shim::ShimTool::Claude,
                trogdor::shim::ToolDefault {
                    account_key: "crew:claude:work".into(),
                    label: "Work".into(),
                    env_home: cfg.clone(),
                    config_root: cfg.clone(),
                    set_at_ms: now,
                },
                None,
                now,
                1,
                true,
            ),
        );
        let _ = app.update(Message::ShimDrainCommitted(
            trogdor::shim::ShimTool::Claude,
            Err("CAS mismatch".into()),
        ));
        assert!(!app.shim_busy);
        assert!(app.pending_drains.is_empty());
        app.routing_target = None;

        // 2. Stale provider metrics must NOT count as fresh idle even if another snapshot is fresh.
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "claude:work".into(),
                id: "work".into(),
                harness: "claude".into(),
                label: "Work".into(),
                root: cfg.clone(),
                metrics: trogdor::analytics::Metrics {
                    observed_at: now - 300_000, // stale!
                    velocity: 0.0,
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        });
        let stale_act = app.provider_activity_for_drain(
            trogdor::shim::ShimTool::Claude,
            "crew:claude:work",
            now,
        );
        assert!(!stale_act.snapshot_fresh);

        // 3. Removing the target account cancels a queued drain cleanly on next evaluation.
        app.pending_drains.insert(
            trogdor::shim::ShimTool::Claude,
            trogdor::shim::PendingDrain::new(
                trogdor::shim::ShimTool::Claude,
                trogdor::shim::ToolDefault {
                    account_key: "crew:claude:work".into(),
                    label: "Work".into(),
                    env_home: cfg.clone(),
                    config_root: cfg,
                    set_at_ms: now,
                },
                None,
                now,
                0,
                false,
            ),
        );
        app.removed_accounts.insert("crew:claude:work".into());
        let _ = app.evaluate_pending_drains();
        assert!(app.pending_drains.is_empty());
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|n| n.contains("cancelled"))
        );

        // 4. Stale ShimStatusLoaded from an older generation must NOT clobber newer ShimActionDone state.
        let mut active_status = App::capture_shim_needs_path_fixture();
        active_status.master = trogdor::shim::MasterShimState::Active;
        active_status.path_diagnostic = None;
        let stale_needs_path = App::capture_shim_needs_path_fixture();

        app.shim_generation = 5;
        app.shim_busy = true;
        let _ = app.update(Message::ShimActionDone(Ok((
            "Fixed shell PATH".into(),
            active_status,
            Some(std::ffi::OsString::from(
                "/Users/demo/.trogdor/shims:/usr/bin",
            )),
        ))));
        assert!(!app.shim_busy);
        assert_eq!(
            app.shim_status.as_ref().map(|s| s.master.clone()),
            Some(trogdor::shim::MasterShimState::Active)
        );
        // Earlier generation 4 reply arrives late — must be dropped!
        let _ = app.update(Message::ShimStatusLoaded(4, Some((stale_needs_path, None))));
        assert_eq!(
            app.shim_status.as_ref().map(|s| s.master.clone()),
            Some(trogdor::shim::MasterShimState::Active)
        );
    }

    #[test]
    fn maestro_capture_uses_a_fixture_and_stale_results_do_not_land() {
        use trogdor::maestro::{MaestroConnection, ToolWireState};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = app(store.clone());
        let status = app.maestro_status.as_ref().unwrap();
        assert_eq!(status.connection, MaestroConnection::Disconnected);
        assert!(status.maestro_dir.starts_with("/Users/demo"));
        assert!(!app.maestro_loading);
        assert!(!app.maestro_busy);
        let _ = app.update(Message::MaestroConnect);
        let _ = app.update(Message::MaestroDisconnect);
        assert!(!app.maestro_busy);
        assert_eq!(
            app.maestro_status.as_ref().unwrap().connection,
            MaestroConnection::Disconnected
        );

        app.args.demo = true;
        app.args.capture = None;
        let _ = app.load_maestro_status();
        assert!(!app.maestro_loading);
        let _ = app.update(Message::MaestroConnect);
        assert!(!app.maestro_busy);

        let capture = dir.path().join("proof.png");
        assert!(
            Args::try_parse_from(["trogdor-desktop", "--capture-maestro", "connected"]).is_err()
        );
        let connected = Args::try_parse_from([
            "trogdor-desktop",
            "--standalone",
            "--data-dir",
            dir.path().to_str().unwrap(),
            "--capture",
            capture.to_str().unwrap(),
            "--capture-maestro",
            "connected",
        ])
        .unwrap();
        let connected_app = App::new(store.clone(), connected).0;
        assert_eq!(
            connected_app.maestro_status.as_ref().unwrap().connection,
            MaestroConnection::Connected
        );
        assert!(
            connected_app
                .maestro_status
                .as_ref()
                .unwrap()
                .maestro_dir
                .starts_with("/Users/demo")
        );
        assert!(!connected_app.maestro_loading);

        let partial = App::capture_maestro_fixture(Some(CaptureMaestro::Partial));
        assert_eq!(partial.connection, MaestroConnection::Partial);
        assert_eq!(
            partial
                .tools
                .iter()
                .filter(|tool| tool.state == ToolWireState::Shimmed)
                .count(),
            2
        );
        let missing = App::capture_maestro_fixture(Some(CaptureMaestro::Missing));
        assert_eq!(missing.connection, MaestroConnection::NotInstalled);

        let connected = App::capture_maestro_fixture(Some(CaptureMaestro::Connected));
        let disconnected = App::capture_maestro_fixture(None);
        app.maestro_generation = 5;
        app.maestro_busy = true;
        app.maestro_status = Some(connected);
        let _ = app.update(Message::MaestroActionDone(
            4,
            Ok((
                "stale".into(),
                App::capture_maestro_fixture(Some(CaptureMaestro::Disconnected)),
            )),
        ));
        assert!(app.maestro_busy);
        assert_eq!(
            app.maestro_status.as_ref().unwrap().connection,
            MaestroConnection::Connected
        );
        let _ = app.update(Message::MaestroStatusLoaded(4, Ok(disconnected.clone())));
        assert_eq!(
            app.maestro_status.as_ref().unwrap().connection,
            MaestroConnection::Connected
        );
        let _ = app.update(Message::MaestroActionDone(
            5,
            Ok(("disconnected".into(), disconnected)),
        ));
        assert!(!app.maestro_busy);
        assert_eq!(
            app.maestro_status.as_ref().unwrap().connection,
            MaestroConnection::Disconnected
        );
    }

    #[test]
    fn hidden_capture_does_not_grow_a_route_warning_footer() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        assert!(app.args.capture.is_some());
        assert!(!app.args.capture_menu);
        let warning = (
            "claude:research:Needs refresh".to_string(),
            "claude · research needs attention (Needs refresh).".to_string(),
        );
        let routes = menu::NextRoutes {
            at: now_ms(),
            rows: vec![],
            warnings: vec![warning.clone()],
        };
        let _ = app.update(Message::NextRoutes(app.mode_epoch, Ok(routes)));
        assert!(app.notice.is_none());
        assert_eq!(
            app.next_routes.as_ref().map(|routes| routes.warnings.len()),
            Some(1)
        );

        app.args.capture = None;
        app.route_warning_keys.clear();
        let routes = menu::NextRoutes {
            at: now_ms(),
            rows: vec![],
            warnings: vec![warning],
        };
        let _ = app.update(Message::NextRoutes(app.mode_epoch, Ok(routes)));
        assert_eq!(
            app.notice.as_deref(),
            Some("claude · research needs attention (Needs refresh).")
        );
    }

    #[test]
    fn opener_rejects_urls_outside_the_allowlist() {
        assert!(super::validate_opener_url(HOMESTAR_URL).is_ok());
        assert!(
            super::validate_opener_url(
                "https://github.com/openasocket/Trogdor/releases/tag/v0.2.0"
            )
            .is_ok()
        );
        assert!(super::validate_opener_url("http://github.com/openasocket/Trogdor").is_err());
        assert!(super::validate_opener_url("https://evil.example/releases").is_err());
        assert!(super::validate_opener_url("https://github.com/a/b?x=1").is_err());
        assert!(super::validate_opener_url("https://github.com/a/b\n").is_err());
        assert!(super::validate_opener_url("https://user:pw@github.com/a/b").is_err());
    }

    #[test]
    fn channel_change_invalidates_old_offers_and_cannot_interrupt_install() {
        use trogdor::updater::{SemVer, UpdateChannel, UpdateCheckState};
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        // Capture mode exercises state transitions without starting network tasks.
        let _ = app.update(Message::IncludeReleaseCandidates(true));
        assert_eq!(app.update_channel, UpdateChannel::Rc);
        let mut offer = trogdor::updater::capture_available_fixture();
        offer.version = SemVer::parse("9.9.9-rc.1").unwrap();
        app.update_offer = Some(offer.clone());
        app.update_state = UpdateCheckState::Available(Box::new(offer.clone()));
        let previous = app.update_generation;
        let _ = app.update(Message::IncludeReleaseCandidates(false));
        assert_eq!(app.update_channel, UpdateChannel::Stable);
        assert!(app.update_offer.is_none());
        app.args.capture = None;
        app.args.demo = false;
        app.apply_update_check(
            previous,
            UpdateCheckState::Available(Box::new(offer.clone())),
        );
        assert_eq!(app.update_state, UpdateCheckState::Idle);
        app.apply_update_check(
            app.update_generation,
            UpdateCheckState::Available(Box::new(offer)),
        );
        assert!(matches!(app.update_state, UpdateCheckState::Error(_)));
        for state in [
            UpdateCheckState::Installing,
            UpdateCheckState::ReadyToRelaunch,
        ] {
            app.update_state = state.clone();
            let _ = app.update(Message::IncludeReleaseCandidates(true));
            assert_eq!(app.update_channel, UpdateChannel::Stable);
            assert_eq!(app.update_state, state);
        }
    }

    #[test]
    fn capture_update_available_is_offline_and_blocks_install() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let capture = dir.path().join("proof.png");
        assert!(Args::try_parse_from(["trogdor-desktop", "--capture-update-available"]).is_err());
        let args = Args::try_parse_from([
            "trogdor-desktop",
            "--standalone",
            "--data-dir",
            dir.path().to_str().unwrap(),
            "--capture",
            capture.to_str().unwrap(),
            "--capture-update-available",
        ])
        .unwrap();
        let mut app = App::new(store, args).0;
        assert!(matches!(
            app.args.capture_view,
            Some(CaptureView::SettingsAbout)
        ));
        assert_eq!(app.settings_tab, settings::SettingsTab::About);
        let info = app.update_state.update().expect("available fixture");
        let current = trogdor::updater::SemVer::parse(env!("CARGO_PKG_VERSION")).unwrap();
        assert!(info.version > current);
        assert!(info.html_url.starts_with("https://github.com/"));
        assert!(!info.html_url.chars().any(|c| c.is_control()));
        assert!(app.update_badge_visible());
        let _ = app.update(Message::InstallUpdate);
        let _ = app.update(Message::CheckForUpdates);
        let _ = app.update(Message::OpenReleaseNotes);
        assert!(app.update_state.update().is_some());
        assert!(app.error.is_none());
        let _ = app.update(Message::AutoCheckUpdates(false));
        assert!(!app.auto_check_updates);
        assert!(!app.preferences_saving);
    }

    #[test]
    fn unreadable_update_preference_does_not_check_on_launch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let store = Store::open(&root).unwrap();
        let db = rusqlite::Connection::open(root.join("state.sqlite3")).unwrap();
        db.execute(
            "INSERT OR REPLACE INTO metadata VALUES('desktop-preferences',?1)",
            [r#"{"theme":"graphite","motion":true,"auto_check_updates":"false"}"#],
        )
        .unwrap();
        let args = Args::try_parse_from([
            "trogdor-desktop",
            "--standalone",
            "--data-dir",
            root.to_str().unwrap(),
        ])
        .unwrap();
        let app = App::new(store, args).0;
        assert!(!app.auto_check_updates);
        assert!(app.error.is_some());
        assert!(matches!(
            app.update_state,
            trogdor::updater::UpdateCheckState::Idle
        ));
    }

    #[test]
    fn update_results_are_generation_guarded_and_hostile_pages_stay_closed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        assert!(matches!(
            app.update_state,
            trogdor::updater::UpdateCheckState::UpToDate
        ));
        assert!(!app.update_badge_visible());
        app.args.capture = None;
        app.args.demo = false;
        app.update_generation = 3;
        app.apply_update_check(3, trogdor::updater::UpdateCheckState::NoPublishedRelease);
        assert!(matches!(
            app.update_state,
            trogdor::updater::UpdateCheckState::NoPublishedRelease
        ));
        assert!(!app.update_badge_visible() && app.update_offer.is_none());
        assert!(
            relaunch_arg_list(&app.args)
                .contains(&std::ffi::OsString::from("--wait-for-desktop-lock"))
        );
        assert!(
            Args::try_parse_from(["app", "--wait-for-desktop-lock"])
                .unwrap()
                .wait_for_desktop_lock
        );
        app.update_state = trogdor::updater::UpdateCheckState::Checking;
        let _ = app.update(Message::UpdateChecked(
            2,
            trogdor::updater::UpdateCheckState::Error("stale\u{1b}[31m".into()),
        ));
        assert!(matches!(
            app.update_state,
            trogdor::updater::UpdateCheckState::Checking
        ));
        let _ = app.update(Message::UpdateChecked(
            3,
            trogdor::updater::UpdateCheckState::Error("nope\nline".into()),
        ));
        match &app.update_state {
            trogdor::updater::UpdateCheckState::Error(message) => {
                assert_eq!(message, "nope line");
            }
            other => panic!("unexpected {other:?}"),
        }
        let mut hostile = trogdor::updater::capture_available_fixture();
        hostile.html_url = "https://evil.example/pwn".into();
        app.update_generation = 4;
        let _ = app.update(Message::UpdateChecked(
            4,
            trogdor::updater::UpdateCheckState::Available(Box::new(hostile.clone())),
        ));
        assert!(matches!(
            app.update_state,
            trogdor::updater::UpdateCheckState::Error(_)
        ));
        app.update_offer = Some(hostile.clone());
        app.update_state = trogdor::updater::UpdateCheckState::Available(Box::new(hostile));
        let _ = app.update(Message::OpenReleaseNotes);
        assert!(
            app.error
                .as_ref()
                .is_some_and(|e| !e.contains("evil.example"))
        );
        let good = trogdor::updater::capture_available_fixture();
        app.update_generation = 5;
        app.error = None;
        let _ = app.update(Message::UpdateChecked(
            5,
            trogdor::updater::UpdateCheckState::Available(Box::new(good)),
        ));
        assert!(app.update_badge_visible());
        app.args.demo = true;
        let _ = app.update(Message::InstallUpdate);
        assert!(
            !matches!(
                app.update_state,
                trogdor::updater::UpdateCheckState::Installing
            ),
            "demo must not start an install"
        );
        let _ = app.update(Message::AutoCheckUpdates(true));
        assert!(app.auto_check_updates);
        assert!(!app.preferences_saving);
    }

    #[test]
    fn saving_handoff_policy_invalidates_stale_preview_and_syncs_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
        app.handoff_preview = Some(trogdor::harvest::HarvestedContext {
            source_harness: trogdor::harvest::Harness::Claude,
            source_account_key: "crew:claude:work".into(),
            session_id: "s1".into(),
            workspace: None,
            harvested_at_ms: 1_000,
            total_turns_seen: 1,
            included_turns: 1,
            truncated: false,
            redacted_secrets: 0,
            has_checkpoint: false,
            has_git_state: true,
            files_touched: vec![],
            tool_actions_count: 0,
            project_docs: vec!["AGENTS.md".into()],
            artifacts_included: vec![],
            sentinel_nonce: "0123456789abcdef".into(),
            markdown: "old preview with git state".into(),
            layers: None,
        });
        app.handoff_ai_summary = Some((
            "crew:claude:work".into(),
            "s1".into(),
            trogdor::handoff::SmartSummaryOutcome {
                markdown: "old ai brief".into(),
                engine_label: "test".into(),
                ai_used: true,
                raw_tokens: 100,
                final_tokens: 20,
                notice: None,
            },
        ));
        let mut updated = app.policy.clone();
        updated.handoff.include_git_state = false;
        updated.handoff.update_system_default = true;
        updated.handoff.expand_preview = true;
        updated.handoff.context_mode = HandoffContextMode::FullContext;
        let _ = app.update(Message::RoutingPolicySaved(Ok((
            updated,
            "Saved handoff defaults.".into(),
        ))));
        assert!(app.handoff_preview.is_none());
        assert!(app.handoff_compacted.is_none());
        assert!(app.handoff_ai_summary.is_none());
        assert!(app.handoff_set_system_default);
        assert!(app.handoff_preview_expanded);
        assert!(!app.handoff_compact_mode);
        assert!(!app.handoff_draft_dirty);

        // Out-of-order completions carrying a stale handoff_gen must be discarded so
        // pre-save harvests/summaries cannot leak restricted layers back into UI state.
        let stale_gen = app.handoff_gen.wrapping_sub(1);
        app.live_sessions.push(trogdor::harvest::LiveSession {
            harness: trogdor::harvest::Harness::Claude,
            account_key: "crew:claude:work".into(),
            account_label: "work".into(),
            session_id: "s1".into(),
            workspace: None,
            project_name: "repo".into(),
            title: "Task".into(),
            last_active_ms: 1_000,
            transcript_path: dir.path().join("t.jsonl"),
            source_config_root: dir.path().to_path_buf(),
            file_bytes: 128,
        });
        app.selected_session_idx = 0;
        let _ = app.update(Message::HandoffPreviewReady(
            app.mode_epoch,
            stale_gen,
            "crew:claude:work".into(),
            "s1".into(),
            Ok(trogdor::harvest::HarvestedContext {
                source_harness: trogdor::harvest::Harness::Claude,
                source_account_key: "crew:claude:work".into(),
                session_id: "s1".into(),
                workspace: None,
                harvested_at_ms: 1_000,
                total_turns_seen: 1,
                included_turns: 1,
                truncated: false,
                redacted_secrets: 0,
                has_checkpoint: false,
                has_git_state: true,
                files_touched: vec![],
                tool_actions_count: 0,
                project_docs: vec![],
                artifacts_included: vec![],
                sentinel_nonce: "0123456789abcdef".into(),
                markdown: "stale leaked git state".into(),
                layers: None,
            }),
        ));
        assert!(app.handoff_preview.is_none());

        app.handoff_summarizing = true;
        let _ = app.update(Message::SmartSummaryReady(
            app.mode_epoch,
            stale_gen,
            "crew:claude:work".into(),
            "s1".into(),
            trogdor::handoff::SmartSummaryOutcome {
                markdown: "stale brief".into(),
                engine_label: "test".into(),
                ai_used: true,
                raw_tokens: 100,
                final_tokens: 20,
                notice: None,
            },
        ));
        assert!(app.handoff_ai_summary.is_none());
        assert!(
            app.handoff_summarizing,
            "stale gen must not unlock newer in-flight summary"
        );

        // Standalone Message::Loaded carrying an externally modified handoff policy must also
        // invalidate cached previews and bump handoff_gen.
        app.handoff_summarizing = false;
        let mut snap = app.store.snapshot(1_000).unwrap();
        snap.policy.handoff.include_project_docs = false;
        let gen_before_load = app.handoff_gen;
        let _ = app.update(Message::Loaded(app.mode_epoch, Ok(snap)));
        assert_ne!(app.handoff_gen, gen_before_load);
        assert!(app.handoff_preview.is_none());
        assert!(!app.policy.handoff.include_project_docs);
    }

    #[test]
    fn first_run_auto_launches_setup_wizard_and_cancel_persists_skip_in_live_mode() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        // Capture mode never auto-launches the wizard.
        let capture_app = app(store.clone());
        assert!(capture_app.setup.is_none());

        // Live standalone launch on a fresh store auto-opens Setup on Step 0.
        let live_args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut live_app, _) = App::new(store.clone(), live_args.clone());
        let setup = live_app.setup.as_ref().expect("wizard should auto-launch");
        assert_eq!(setup.step, 0);
        assert!(setup.auto_launched);

        // Unlock scan busy flag (unit test does not drive async tasks) and cancel.
        live_app.setup.as_mut().unwrap().busy = false;
        let _ = live_app.update(Message::Setup(setup::Message::Cancel));
        assert!(live_app.setup.is_none());

        let persisted = trogdor::setup_wizard::read_setup_state(&store)
            .unwrap()
            .expect("cancel must persist skipped state");
        assert!(persisted.skipped_at_ms.is_some());
        assert!(persisted.completed_at_ms.is_none());
        assert!(!trogdor::setup_wizard::should_auto_launch_wizard(
            &store, false, false
        ));

        // Subsequent live launch does NOT auto-open the wizard again.
        let (reopened_app, _) = App::new(store.clone(), live_args);
        assert!(reopened_app.setup.is_none());
    }

    #[test]
    fn clean_uninstall_preview_toggle_and_cancel_preserve_safety_guards() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = app(store);

        assert!(app.uninstall_plan.is_none());
        let plan = App::capture_uninstall_plan_fixture();
        let _ = app.update(Message::UninstallPreviewLoaded(plan));
        assert!(app.uninstall_plan.is_some());
        assert!(!app.uninstall_purge_defaults);

        let _ = app.update(Message::UninstallTogglePurgeDefaults(true));
        assert!(app.uninstall_purge_defaults);

        let _ = app.update(Message::UninstallCancel);
        assert!(app.uninstall_plan.is_none());
        assert!(!app.uninstall_purge_defaults);
    }

    #[test]
    fn nav_dismissal_persists_skip_and_rerun_cancel_preserves_completed_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let live_args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();

        // (a) Dismissing an auto-launched first-run wizard via top nav persists skipped_at_ms.
        let (mut live_app, _) = App::new(store.clone(), live_args.clone());
        assert!(live_app.setup.as_ref().is_some_and(|s| s.auto_launched));
        live_app.setup.as_mut().unwrap().busy = false;
        let _ = live_app.update(Message::Navigate(Page::Settings));
        assert!(live_app.setup.is_none());
        assert_eq!(live_app.page, Page::Settings);
        let skipped = trogdor::setup_wizard::read_setup_state(&store)
            .unwrap()
            .expect("nav dismissal must persist skipped state");
        assert!(skipped.skipped_at_ms.is_some());
        assert!(skipped.completed_at_ms.is_none());

        // (b) Closing a manually re-opened wizard after mark_completed preserves completed_at_ms.
        let completed = trogdor::setup_wizard::mark_completed(&store, 3, true, false).unwrap();
        let completed_at = completed.completed_at_ms.expect("completed timestamp");
        let (mut rerun_app, _) = App::new(store.clone(), live_args);
        assert!(rerun_app.setup.is_none());
        let _ = rerun_app.update(Message::OpenSetup);
        assert!(rerun_app.setup.as_ref().is_some_and(|s| !s.auto_launched));
        rerun_app.setup.as_mut().unwrap().busy = false;
        let _ = rerun_app.update(Message::Setup(setup::Message::Cancel));
        assert!(rerun_app.setup.is_none());

        let after_cancel = trogdor::setup_wizard::read_setup_state(&store)
            .unwrap()
            .expect("completed state must remain");
        assert_eq!(after_cancel.completed_at_ms, Some(completed_at));
        assert!(after_cancel.skipped_at_ms.is_none());
    }

    #[test]
    fn host_mutation_busy_serializes_uninstall_shims_maestro_setup_and_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = app(store);

        app.uninstall_busy = true;
        assert!(app.host_mutation_busy());
        let _ = app.update(Message::OpenSetup);
        assert!(app.setup.is_none());
        let _ = app.update(Message::ConfigureProviders);
        assert!(app.setup.is_none());
        let _ = app.update(Message::ShimInstall);
        assert!(!app.shim_busy);
        let _ = app.update(Message::MaestroConnect);
        assert!(!app.maestro_busy);

        app.uninstall_busy = false;
        app.shim_busy = true;
        assert!(app.host_mutation_busy());
        let _ = app.update(Message::UninstallPreview);
        assert!(!app.uninstall_busy);
        let _ = app.update(Message::OpenSetup);
        assert!(app.setup.is_none());

        app.shim_busy = false;
        assert!(!app.host_mutation_busy());
    }

    #[test]
    fn e2e_all_four_providers_usage_accounts_charts_and_views_render_without_regression() {
        use trogdor::analytics::Timeframe;
        use trogdor::model::{ModelMixViz, TimeSeriesViz, UsageSeriesMode};

        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let home = base.join("home");
        let config = home.join(".config/crew");
        std::fs::create_dir_all(&config).unwrap();

        let now = now_ms();
        let iso = |ms: i64| {
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
                .unwrap()
                .to_rfc3339()
        };
        let recent = now - 5 * 60_000;
        let three_hours_ago = now - 3 * 3_600_000;
        let four_days_ago = now - 4 * 86_400_000;
        let fifteen_days_ago = now - 15 * 86_400_000;

        // 1. Antigravity: live 1h activity on native profile.
        let ag_dir = home.join(".gemini/antigravity-cli/brain/e2e-c1/.system_generated/logs");
        std::fs::create_dir_all(&ag_dir).unwrap();
        std::fs::write(
            ag_dir.join("transcript.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({
                    "type": "PLANNER_RESPONSE",
                    "created_at": iso(recent),
                    "model": "gemini-4-neon-high",
                    "input_tokens": 1000,
                    "output_tokens": 200,
                    "cache_read_tokens": 300
                })
            ),
        )
        .unwrap();

        // 2. Codex: live 1h activity on native profile.
        let cx_dir = home.join(".codex/sessions/2026/12/03");
        std::fs::create_dir_all(&cx_dir).unwrap();
        std::fs::write(
            cx_dir.join("rollout-e2e.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::json!({"timestamp": iso(recent - 10_000), "type": "turn_context", "payload": {"model": "gpt-6-astra"}}),
                serde_json::json!({"timestamp": iso(recent), "type": "event_msg", "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 2000, "output_tokens": 400, "cached_input_tokens": 500, "reasoning_output_tokens": 100}}}})
            ),
        )
        .unwrap();

        // 3. Claude: native $HOME/.claude.json accountUuid + hot & cold rollups (plus symlinked shared projects on Unix).
        let cl_root = home.join(".claude");
        let cl_projects = cl_root.join("projects/e2e-proj");
        std::fs::create_dir_all(&cl_projects).unwrap();
        std::fs::write(cl_root.join(".claude.json"), "{}").unwrap();
        std::fs::write(
            home.join(".claude.json"),
            serde_json::to_vec(&serde_json::json!({
                "oauthAccount": { "accountUuid": "uuid-e2e-local" }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            cl_projects.join("s-cl-local.jsonl"),
            format!(
                "{}\n{}\n{}\n",
                serde_json::json!({"type": "system", "sessionId": "s-cl-local", "accountUuid": "uuid-e2e-local"}),
                serde_json::json!({"timestamp": iso(recent), "sessionId": "s-cl-local", "message": {"id": "m-hot", "model": "claude-opus-5-5", "usage": {"input_tokens": 800, "output_tokens": 150, "cache_read_input_tokens": 500, "cache_creation_input_tokens": 50}}}),
                serde_json::json!({"timestamp": iso(fifteen_days_ago), "sessionId": "s-cl-local", "message": {"id": "m-cold", "model": "claude-opus-5-5", "usage": {"input_tokens": 2500, "output_tokens": 500, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}})
            ),
        )
        .unwrap();

        #[cfg(unix)]
        {
            let shared_a = home.join(".claude-shared-a");
            let shared_b = home.join(".claude-shared-b");
            for root in [&shared_a, &shared_b] {
                std::fs::create_dir_all(root).unwrap();
                std::os::unix::fs::symlink(cl_root.join("projects"), root.join("projects"))
                    .unwrap();
                std::fs::write(
                    root.join(".claude.json"),
                    serde_json::to_vec(&serde_json::json!({
                        "oauthAccount": { "accountUuid": "uuid-e2e-shared" }
                    }))
                    .unwrap(),
                )
                .unwrap();
            }
            std::fs::write(
                cl_projects.join("s-cl-shared.jsonl"),
                format!(
                    "{}\n",
                    serde_json::json!({"timestamp": iso(recent), "sessionId": "s-cl-shared", "accountUuid": "uuid-e2e-shared", "message": {"id": "m-sh", "model": "claude-sonnet-5-5", "usage": {"input_tokens": 1200, "output_tokens": 300, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}}})
                ),
            )
            .unwrap();
        }

        // 4. Grok: activity ONLY 3h ago (0 in 1h, 120,000 in 24h) with BOTH usage.json and updates.jsonl (must not 2x).
        let gk_dir = home.join(".grok/sessions/proj/s-grok-dual");
        std::fs::create_dir_all(&gk_dir).unwrap();
        std::fs::write(
            gk_dir.join("usage.json"),
            serde_json::to_vec(&serde_json::json!({
                "sessionId": "s-grok-dual",
                "updatedAt": iso(three_hours_ago),
                "turns": [{
                    "turnId": "t1",
                    "endedAt": iso(three_hours_ago),
                    "inputTokens": 100_000,
                    "outputTokens": 20_000,
                    "cachedReadTokens": 40_000,
                    "primaryModelId": "grok-4.7"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            gk_dir.join("updates.jsonl"),
            format!(
                "{}\n",
                serde_json::json!({
                    "timestamp": three_hours_ago / 1000,
                    "timestamp_us": three_hours_ago * 1000,
                    "method": "_x.ai/session/update",
                    "params": {
                        "sessionId": "s-grok-dual",
                        "update": {
                            "sessionUpdate": "turn_completed",
                            "model": "grok-4.7",
                            "usage": {
                                "inputTokens": 100_000,
                                "outputTokens": 20_000,
                                "cachedReadTokens": 40_000,
                                "cacheCreationTokens": 0,
                                "reasoningTokens": 0
                            }
                        }
                    }
                })
            ),
        )
        .unwrap();

        // Crew SQLite ledger with stale/zero telemetry cache (must NEVER zero out live local logs).
        let db = rusqlite::Connection::open(config.join("ledger.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE account_profiles(
                profile_id TEXT, harness_type TEXT, slot_label TEXT, health_status TEXT,
                routing_strategy TEXT, quota_used_pct REAL, reset_at_ms INTEGER,
                total_tokens_consumed INTEGER, consumption_velocity_per_min REAL,
                est_api_value_usd REAL, total_vv_produced REAL, updated_at_ms INTEGER
            );
            CREATE TABLE account_telemetry_cache(
                profile_id TEXT, harness_type TEXT, schema_version INTEGER,
                observed_at_ms INTEGER, body TEXT
            );",
        )
        .unwrap();
        let mut profiles = vec![
            ("antigravity-local", "antigravity", "Antigravity Local"),
            ("codex-local", "codex", "Codex Local"),
            ("claude-local", "claude", "Claude Local"),
            ("grok-local", "grok", "Grok Local"),
        ];
        #[cfg(unix)]
        {
            profiles.push(("shared-a", "claude", "Claude Shared A"));
            profiles.push(("shared-b", "claude", "Claude Shared B"));
        }
        for (id, harness, label) in profiles {
            db.execute(
                "INSERT INTO account_profiles VALUES (?1,?2,?3,'healthy','least_used',10.0,?4,0,0.0,0.0,0.0,?5)",
                rusqlite::params![id, harness, label, now + 5 * 3_600_000, now - 60_000],
            )
            .unwrap();
            let zero_cache = serde_json::json!({
                "harness": harness,
                "profileId": id,
                "dataSource": "local_session_logs",
                "quotaStatus": "fresh",
                "quotaObservedAtMs": now - 60_000,
                "tokens1m": 0,
                "tokensPrev1m": 0,
                "tokens1h": 0,
                "tokens24h": 0,
                "tokens7d": 0
            });
            db.execute(
                "INSERT INTO account_telemetry_cache VALUES (?1,?2,1,?3,?4)",
                rusqlite::params![id, harness, now - 60_000, zero_cache.to_string()],
            )
            .unwrap();
        }
        drop(db);

        let locs = trogdor::crew::Locations::new(home.clone(), config.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut observed = rt
            .block_on(accounts::read_observed(
                std::sync::Arc::new(std::sync::Mutex::new(trogdor::crew::Observer::default())),
                locs.clone(),
                trogdor::refresh::Settings::default(),
                true,
                true,
            ))
            .expect("read_observed across all 4 providers");

        // Add a 7d-only secondary Antigravity account to exercise 7d auto-timeframe fallback in UI.
        observed.accounts.push(trogdor::crew::Account {
            key: "antigravity:antigravity-tablet".into(),
            id: "antigravity-tablet".into(),
            label: "Antigravity Tablet".into(),
            harness: "antigravity".into(),
            metrics: trogdor::analytics::Metrics::from_samples(
                [trogdor::analytics::Sample {
                    at: four_days_ago,
                    model: "gemini-4-neon-high".into(),
                    session: "s-tablet".into(),
                    tokens: trogdor::analytics::Tokens {
                        input: 5_000,
                        ..Default::default()
                    },
                }]
                .iter(),
                now,
            ),
            ..Default::default()
        });

        let data_dir = base.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let store = Store::open(&data_dir).unwrap();
        let _ = trogdor::setup_wizard::mark_completed(&store, 4, false, false);
        let mut app = app(store);
        app.crew_locations = Some(locs);
        app.crew_availability.detected = true;
        app.mode = RoutingMode::Crew;
        let epoch = app.mode_epoch;
        let _ = app.update(Message::CrewLoaded(epoch, Ok(observed)));

        // Verify numeric accuracy for every provider and account before rendering UI.
        let snap = app.usage_snapshot().expect("usage snapshot loaded");
        let by_key = |k: &str| {
            snap.accounts
                .iter()
                .find(|a| a.key == k)
                .unwrap_or_else(|| panic!("missing account {k}"))
        };
        assert_eq!(
            by_key("antigravity:antigravity-local").metrics.tokens_1h,
            1_500
        );
        assert_eq!(by_key("codex:codex-local").metrics.tokens_1h, 2_400);
        assert_eq!(by_key("claude:claude-local").metrics.tokens_1h, 1_500);
        assert_eq!(
            by_key("claude:claude-local")
                .metrics
                .window(Timeframe::Days30)
                .tokens,
            4_500
        );
        assert_eq!(by_key("grok:grok-local").metrics.tokens_1h, 0);
        assert_eq!(
            by_key("grok:grok-local").metrics.tokens_24h,
            120_000,
            "Grok dual usage.json + updates.jsonl must never 2x double-count"
        );
        assert_eq!(
            by_key("grok:grok-local").metrics.minute_burn_24h.len(),
            1440
        );
        assert_eq!(
            by_key("grok:grok-local")
                .metrics
                .minute_burn_24h
                .iter()
                .copied()
                .max()
                .unwrap_or(0),
            120_000
        );
        #[cfg(unix)]
        {
            assert_eq!(by_key("claude:shared-a").metrics.tokens_24h, 0);
            assert_eq!(by_key("claude:shared-b").metrics.tokens_24h, 0);
            let claude_prov = snap
                .providers
                .iter()
                .find(|p| p.harness == "claude")
                .expect("claude provider summary");
            assert_eq!(claude_prov.unassigned_tokens_24h, 1_500);
        }

        // Exercise Usage page across every timeframe, series mode, chart style, detail tab, and provider filter.
        let _ = app.update(Message::Navigate(Page::Usage));
        for provider in ["All providers", "antigravity", "codex", "claude", "grok"] {
            let _ = app.update(Message::UsageProvider(provider.into()));
            for tf in Timeframe::ALL {
                let _ = app.update(Message::UsageTimeframe(tf));
                for mode in [UsageSeriesMode::Actual, UsageSeriesMode::RollingAvg] {
                    let _ = app.update(Message::UsageSeriesMode(mode));
                    let _ = app.window_view(app.main_window);
                }
            }
        }
        let _ = app.update(Message::UsageProvider("All providers".into()));
        let _ = app.update(Message::UsageTimeframe(Timeframe::Hours24));
        for viz in [
            TimeSeriesViz::Bars,
            TimeSeriesViz::Area,
            TimeSeriesViz::Lollipop,
        ] {
            let _ = app.update(Message::UsageBurnViz(viz));
            let _ = app.window_view(app.main_window);
        }
        for viz in [ModelMixViz::Bars, ModelMixViz::Donut, ModelMixViz::Share] {
            let _ = app.update(Message::UsageModelsViz(viz));
            let _ = app.window_view(app.main_window);
        }
        let _ = app.update(Message::UsageDetail(monitoring::Detail::Routing));
        let _ = app.window_view(app.main_window);
        let _ = app.update(Message::UsageDetail(monitoring::Detail::Usage));

        // Exercise Accounts grid + clicking EVERY provider's account card & all 4 detail tabs.
        let _ = app.update(Message::UsageTimeframe(Timeframe::Hour1));
        let _ = app.update(Message::Navigate(Page::Accounts));
        let _ = app.window_view(app.main_window);

        let mut card_expectations = vec![
            ("crew:antigravity:antigravity-local", Timeframe::Hour1),
            ("crew:antigravity:antigravity-tablet", Timeframe::Days7),
            ("crew:codex:codex-local", Timeframe::Hour1),
            ("crew:claude:claude-local", Timeframe::Hour1),
            ("crew:grok:grok-local", Timeframe::Hours24),
        ];
        #[cfg(unix)]
        card_expectations.push(("crew:claude:shared-a", Timeframe::Hour1));

        for (card_key, expected_tf) in card_expectations {
            let _ = app.update(Message::Inspect(card_key.into()));
            assert_eq!(
                app.account_timeframe, expected_tf,
                "auto-selected timeframe mismatch for {card_key}"
            );
            assert_eq!(
                app.usage_timeframe,
                Timeframe::Hour1,
                "inspecting {card_key} must never mutate main Usage tab timeframe"
            );
            for detail in [
                accounts::Detail::Limits,
                accounts::Detail::Usage,
                accounts::Detail::Models,
                accounts::Detail::Routing,
            ] {
                let _ = app.update(Message::AccountTab(detail));
                let _ = app.window_view(app.main_window);
            }
            let _ = app.update(Message::CloseInspector);
        }

        // Exercise OpenRouter card, Providers, Continue, Policies, Settings (all tabs), and Setup Wizard.
        let _ = app.update(Message::Inspect("openrouter".into()));
        let _ = app.window_view(app.main_window);
        let _ = app.update(Message::CloseInspector);

        for page in [
            Page::Providers,
            Page::Conversation,
            Page::Routing,
            Page::Settings,
        ] {
            let _ = app.update(Message::Navigate(page));
            let _ = app.window_view(app.main_window);
        }
        for tab in [
            settings::SettingsTab::Appearance,
            settings::SettingsTab::Music,
            settings::SettingsTab::Refresh,
            settings::SettingsTab::Shims,
            settings::SettingsTab::About,
        ] {
            let _ = app.update(Message::SettingsTab(tab));
            let _ = app.window_view(app.main_window);
        }
        // In Crew observer mode, OpenSetup is guarded; in Standalone mode, Setup Wizard opens and renders.
        app.mode = RoutingMode::Standalone;
        let _ = app.update(Message::OpenSetup);
        assert!(app.setup.is_some());
        let _ = app.window_view(app.main_window);
    }

    #[test]
    fn fullscreen_flame_toggle_escape_and_3d_wind_controls_render_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let _ = trogdor::setup_wizard::mark_completed(&store, 4, false, false);
        let mut app = app(store);
        app.args.capture = None;
        app.focused = true;
        app.motion = true;
        app.cached_live_burn = Some(42_000.0);

        assert!(!app.flame_fullscreen);
        assert!(!app.flame_wind.is_active());

        // Enter fullscreen flame mode from Usage page.
        let _ = app.update(Message::FlameFullscreen(true));
        assert!(app.flame_fullscreen);
        assert_eq!(app.page, Page::Usage);
        assert_eq!(app.frame_interval(), Some(Duration::from_millis(16)));
        let _ = app.window_view(app.main_window);

        // Exercise 3D wind orientations (Left, Right, Toward viewer +Z, Away -Z, Above/Below pitch, Calm).
        for wind in [
            fluid::Wind3D::from_direction(270.0, 0.0, 0.52),
            fluid::Wind3D::from_direction(90.0, 25.0, 0.52),
            fluid::Wind3D::from_direction(0.0, 0.0, 0.65),
            fluid::Wind3D::from_direction(180.0, -25.0, 0.65),
            fluid::Wind3D::CALM,
        ] {
            let _ = app.update(Message::FlameWind(wind));
            assert_eq!(app.flame_wind, wind.sanitized());
            let _ = app.window_view(app.main_window);
        }

        // Pressing Escape exits fullscreen cleanly without disrupting Usage state.
        let esc = iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
            key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            physical_key: iced::keyboard::key::Physical::Code(iced::keyboard::key::Code::Escape),
            location: iced::keyboard::Location::Standard,
            modifiers: iced::keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        let _ = app.update(Message::Event(app.main_window, esc));
        assert!(!app.flame_fullscreen);
        let _ = app.window_view(app.main_window);
    }

    #[test]
    fn auto_handoff_queues_drain_on_confirmed_claude_exhaustion_and_blocks_unconfirmed_or_excluded()
    {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let local_root = base.join(".claude");
        let fyc_root = base.join(".claude-fyc");
        std::fs::create_dir_all(&local_root).unwrap();
        std::fs::create_dir_all(&fyc_root).unwrap();

        let store = Store::open(base.join("data")).unwrap();
        let _ = trogdor::setup_wizard::mark_completed(&store, 4, false, false);
        let mut app = app(store);
        app.args.capture = None;
        app.mode = RoutingMode::Standalone;
        app.cli_installed = [true, true, true, true];
        app.shim_status = Some(trogdor::shim::inspect_status(
            &base.join("data"),
            &base,
            None,
        ));

        let now = now_ms();
        let make_claude = |id: &str, root: PathBuf, used_pct: f64, unconfirmed: bool, vel: f64| {
            let m = trogdor::analytics::Metrics {
                velocity: vel,
                observed_at: now,
                ..Default::default()
            };
            trogdor::crew::Account {
                key: format!("claude:{id}"),
                id: id.into(),
                label: format!("Claude {id}"),
                harness: "claude".into(),
                root,
                health: "healthy".into(),
                active: vel > 0.0,
                metrics: m,
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly · Fable".into(),
                    used_pct,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 500,
                    local_budget: false,
                    unconfirmed,
                }],
                ..Default::default()
            }
        };

        // Configure Claude rotation policy, initially with legacy excluded_providers containing Claude.
        app.policy.excluded_providers = vec![Provider::Claude];
        app.policy.provider_policies.insert(
            trogdor::model::RoutingProvider::Claude,
            trogdor::model::ProviderRotationPolicy {
                account_order: vec![
                    "crew:claude:claude-local".into(),
                    "crew:claude:claude-fyc".into(),
                ],
                strategy: Strategy::LeastUsed,
                threshold_pct: 95.0,
                handoff: trogdor::model::HandoffScope::SingleProviderOnly,
            },
        );

        // 1. Unconfirmed Claude quota must NEVER trigger auto-handoff (fail-closed).
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                make_claude("claude-local", local_root.clone(), 100.0, true, 1_200.0),
                make_claude("claude-fyc", fyc_root.clone(), 4.0, true, 0.0),
            ],
            ..Default::default()
        });
        let _ = app.evaluate_auto_handoffs();
        assert!(app.pending_drains.is_empty());

        // 2. Confirmed fresh quota, but Claude still in excluded_providers -> still blocked.
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                make_claude("claude-local", local_root.clone(), 100.0, false, 1_200.0),
                make_claude("claude-fyc", fyc_root.clone(), 4.0, false, 0.0),
            ],
            ..Default::default()
        });
        let _ = app.evaluate_auto_handoffs();
        assert!(app.pending_drains.is_empty());

        // 3. Confirmed fresh quota + Claude un-excluded + active burn -> queues drain-then-flip to claude-fyc!
        app.policy.excluded_providers.clear();
        let _ = app.evaluate_auto_handoffs();
        let drain = app
            .pending_drains
            .get(&trogdor::shim::ShimTool::Claude)
            .expect("auto-handoff must queue drain for exhausted active Claude account");
        assert_eq!(drain.target.account_key, "crew:claude:claude-fyc");

        // 4. Settings -> About renders cleanly and Test celebration triggers Burnination splash.
        app.page = Page::Settings;
        app.settings_tab = settings::SettingsTab::About;
        let _ = app.window_view(app.main_window);
        let _ = app.update(Message::PreviewBurnination);
        assert!(app.burnination.is_active());
    }

    #[test]
    fn all_provider_handoff_fixes_maestro_panel_and_reset_predictor_work_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let agy_local = home.join(".gemini/antigravity-cli");
        let agy_backup = home.join(".crew-homes/agy-backup/.gemini/antigravity-cli");
        let grok_local = home.join(".grok");
        let grok_backup = home.join(".crew-homes/grok-backup/.grok");
        for p in [&agy_local, &agy_backup, &grok_local, &grok_backup] {
            std::fs::create_dir_all(p).unwrap();
        }
        let store = Store::open(dir.path().join("store")).unwrap();
        let now = now_ms();

        // 1. Confirmed persisted native Claude quota survives SQLite reload (not discarded!).
        let mut persisted = std::collections::BTreeMap::new();
        persisted.insert(
            "claude:claude-local".to_string(),
            trogdor::quota::PersistedQuota {
                root: agy_local.clone(),
                checked_at_ms: now - 10_000,
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly · All models".into(),
                    used_pct: 42.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 10_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                plan: Some("max".into()),
                confirmed: true,
                error: None,
                source: Some(trogdor::quota::SOURCE_NATIVE_CLAUDE.into()),
                ..Default::default()
            },
        );
        let mut collector = trogdor::quota::Collector::default();
        collector.load_persisted(persisted);
        let exported = collector.export_persisted();
        assert!(
            exported
                .get("claude:claude-local")
                .is_some_and(|p| p.confirmed && p.limits.len() == 1),
            "confirmed SOURCE_NATIVE_CLAUDE entry must survive load_persisted"
        );

        // 2. Reset tracker cache round-trips cleanly through SQLite metadata.
        let demo_resets = trogdor::resets::demo_cache(now);
        store.save_reset_tracker_cache(&demo_resets).unwrap();
        let loaded_resets = store.load_reset_tracker_cache().unwrap();
        assert_eq!(loaded_resets.events.len(), 4);

        // 3. Allowlisted reset tracker URLs pass opener validation; untrusted hosts fail closed.
        for ok_url in [
            trogdor::resets::ANTIGRAVITY_RESET_URL,
            trogdor::resets::CODEX_RESET_URL,
            trogdor::resets::CLAUDE_RESETS_URL,
            trogdor::resets::COSTGOAT_RESETS_URL,
        ] {
            assert!(validate_opener_url(ok_url).is_ok(), "should allow {ok_url}");
        }
        assert!(validate_opener_url("https://evil.example/resets").is_err());
        assert!(validate_opener_url("http://antigravityreset.com/").is_err());

        // 4. Implicit native default (empty active-defaults.json for Antigravity) keeps idle
        //    antigravity-local active, and stale standby backup triggers targeted standby refresh!
        let mut app = app(store);
        app.args.capture = None;
        app.mode = RoutingMode::Standalone;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        app.shim_status = Some(trogdor::shim::ShimSystemStatus {
            master: trogdor::shim::MasterShimState::Active,
            shims_dir: home.join(".trogdor/shims"),
            path_snippet: String::new(),
            reload_snippet: String::new(),
            defaults: trogdor::shim::ActiveDefaults::empty(now),
            defaults_error: None,
            path_diagnostic: None,
            tools: Vec::new(),
        });
        app.maestro_status = Some(App::capture_maestro_fixture(Some(
            CaptureMaestro::Connected,
        )));
        app.reset_tracker_cache = loaded_resets;

        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "antigravity:antigravity-local".into(),
                    id: "antigravity-local".into(),
                    harness: "antigravity".into(),
                    label: "Antigravity · local".into(),
                    root: agy_local.clone(),
                    health: "healthy".into(),
                    active: false, // idle — no live velocity, no Crew state.json!
                    limits: vec![trogdor::usage::Limit {
                        label: "Gemini Models · Weekly Limit".into(),
                        used_pct: 99.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "antigravity:drestablet".into(),
                    id: "drestablet".into(),
                    harness: "antigravity".into(),
                    label: "Antigravity · drestablet".into(),
                    root: agy_backup.clone(),
                    health: "healthy".into(),
                    active: false,
                    limits: vec![trogdor::usage::Limit {
                        label: "Gemini Models · Weekly Limit".into(),
                        used_pct: 5.0,
                        reset_at: Some(now + 4 * 3_600_000),
                        observed_at: now - 600_000, // 10 min stale standby!
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let _ = app.evaluate_auto_handoffs();
        assert!(
            app.auto_standby_refresh_at
                .contains_key(&trogdor::harvest::Harness::Antigravity),
            "exhausted implicit native default with stale standby must trigger targeted standby verification"
        );
        assert!(
            app.pending_drains.is_empty(),
            "stale standby must NEVER be flipped before fresh verification"
        );

        // 5. Same-provider Grok -> Grok handoff works even when legacy provider_order excludes Grok.
        let grok_policy = Policy {
            provider_order: vec![Provider::Codex, Provider::Claude, Provider::Antigravity],
            ..Default::default()
        };
        let grok_cands = vec![
            trogdor::handoff::CandidateAccount {
                account_key: "crew:grok:grok-local".into(),
                account_id: "grok-local".into(),
                harness: trogdor::harvest::Harness::Grok,
                label: "Grok · local".into(),
                active: true,
                enabled: true,
                removed: false,
                cli_installed: true,
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Grok · Weekly allowance".into(),
                    used_pct: 98.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 1_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                standalone_readiness: None,
                env_home: home.clone(),
                config_root: grok_local,
            },
            trogdor::handoff::CandidateAccount {
                account_key: "crew:grok:grok-backup".into(),
                account_id: "grok-backup".into(),
                harness: trogdor::harvest::Harness::Grok,
                label: "Grok · backup".into(),
                active: false,
                enabled: true,
                removed: false,
                cli_installed: true,
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Grok · Weekly allowance".into(),
                    used_pct: 12.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 1_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                standalone_readiness: None,
                env_home: home.join(".crew-homes/grok-backup"),
                config_root: grok_backup,
            },
        ];
        let grok_alerts = trogdor::handoff::evaluate_alerts(&grok_cands, &grok_policy, now);
        assert_eq!(grok_alerts.len(), 1);
        assert_eq!(
            grok_alerts[0]
                .destination
                .as_ref()
                .map(|d| d.account_key.as_str()),
            Some("crew:grok:grok-backup"),
            "Grok -> Grok same-provider failover must work with default legacy provider_order"
        );

        // 6. Opt-in Reset Predictor harvest selects fresh low-usage account before imminent reset.
        app.policy.reset_predictor_harvest = true;
        if let Some(snap) = app.crew_inventory.as_mut() {
            snap.accounts[0].limits[0].used_pct = 55.0; // healthy active
            snap.accounts[1].limits[0].observed_at = now - 1_000; // fresh backup with 95% unused + reset in 4h!
        }
        let cands = app.handoff_candidates();
        let harvest = app.pick_reset_harvest_switch(
            &cands,
            &app.policy,
            &app.shim_status.as_ref().unwrap().defaults,
            now,
        );
        assert_eq!(
            harvest.as_ref().map(|(_, e, _, _)| e.account_key.as_str()),
            Some("crew:antigravity:drestablet")
        );

        // 7. Both new views (Resets page & Policies -> Maestro sub-tab) render cleanly.
        app.page = Page::Resets;
        let _ = app.window_view(app.main_window);
        app.page = Page::Routing;
        app.policies_tab = routing::PoliciesTab::Maestro;
        let _ = app.window_view(app.main_window);
    }

    #[test]
    fn maestro_failed_switch_suppresses_auto_replay_and_keeps_error_across_fleet_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let claude_a = home.join(".claude");
        let claude_b = home.join(".crew-homes/claude-backup/.claude");
        std::fs::create_dir_all(&claude_a).unwrap();
        std::fs::create_dir_all(&claude_b).unwrap();

        let store = Store::open(dir.path().join("data")).unwrap();
        let now = now_ms();
        let mut app = app(store);
        app.args.capture = None;
        app.args.demo = false;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        app.maestro_status = Some(App::capture_maestro_fixture(Some(
            CaptureMaestro::Connected,
        )));
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:claude-local".into(),
                    id: "claude-local".into(),
                    harness: "claude".into(),
                    label: "Claude Local".into(),
                    root: claude_a.clone(),
                    health: "healthy".into(),
                    account_uuid: Some("uuid-a".into()),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly · All models".into(),
                        used_pct: 96.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "claude:claude-backup".into(),
                    id: "claude-backup".into(),
                    harness: "claude".into(),
                    label: "Claude Backup".into(),
                    root: claude_b.clone(),
                    health: "healthy".into(),
                    account_uuid: Some("uuid-b".into()),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly · All models".into(),
                        used_pct: 12.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });

        let agent = trogdor::maestro::MaestroAgentInfo {
            id: "agent-claude-1".into(),
            name: "Claude Worker".into(),
            tool_type: "claude-code".into(),
            shim_tool: Some(trogdor::shim::ShimTool::Claude),
            cwd: home.display().to_string(),
            group_id: None,
            group_name: None,
            group_emoji: None,
            bookmarked: false,
            remote: false,
            busy: true, // keep queued so we can observe pending enqueue without spawning real I/O
            in_flight_pid: Some(99999),
            open_tabs: 1,
            active_tab_title: None,
            last_activity_at_ms: Some(now),
            route_source: trogdor::maestro::MaestroRouteSource::ProviderDefault,
            bound_account_key: Some("crew:claude:claude-local".into()),
            bound_account_label: Some("Claude Local".into()),
            bound_config_root: Some(claude_a.clone()),
            auto_switch: true,
            shim_turns: 4,
            stats: Default::default(),
        };
        let fleet = trogdor::maestro::MaestroFleetSnapshot {
            captured_at_ms: now,
            maestro_installed: true,
            maestro_running: true,
            total_configured: 1,
            running_count: 1,
            active_recent_count: 1,
            agents: vec![agent],
            warnings: Vec::new(),
        };
        app.maestro_fleet = Some(fleet.clone());

        // Simulate a failed switch mutation for agent-claude-1.
        let _ = app.handle_maestro_action(maestro_view::MaestroAction::SwitchDone(
            "agent-claude-1".into(),
            Err("simulated switch failure".into()),
        ));
        assert_eq!(
            app.maestro_failed_switches
                .get("agent-claude-1")
                .map(String::as_str),
            Some("crew:claude:claude-local")
        );
        assert_eq!(
            app.maestro_error.as_deref(),
            Some("simulated switch failure")
        );
        assert!(app.maestro_switch_error_sticky);

        // Next FleetLoaded(Ok) with the same bound account MUST NOT re-enqueue or wipe maestro_error.
        let _ = app.handle_maestro_action(maestro_view::MaestroAction::FleetLoaded(Ok((
            fleet.clone(),
            Vec::new(),
        ))));
        assert!(
            app.maestro_pending_switches.is_empty(),
            "failed auto-switch must suppress immediate re-enqueue while agent stays on same bound account"
        );
        assert_eq!(
            app.maestro_error.as_deref(),
            Some("simulated switch failure"),
            "FleetLoaded(Ok) must not wipe sticky switch error"
        );

        // Explicit RefreshFleet clears the sticky error.
        let _ = app.handle_maestro_action(maestro_view::MaestroAction::RefreshFleet);
        assert!(app.maestro_error.is_none());
        assert!(!app.maestro_switch_error_sticky);

        // ClearAgentRoute clears failure suppression for that agent.
        let _ = app.handle_maestro_action(maestro_view::MaestroAction::ClearAgentRoute(
            "agent-claude-1".into(),
        ));
        assert!(!app.maestro_failed_switches.contains_key("agent-claude-1"));
    }

    #[test]
    fn maestro_cross_provider_auto_switch_respects_confirmation_and_shim_wire_state() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let claude_a = home.join(".claude");
        let codex_b = home.join(".codex");
        std::fs::create_dir_all(&claude_a).unwrap();
        std::fs::create_dir_all(&codex_b).unwrap();

        let store = Store::open(dir.path().join("data")).unwrap();
        let now = now_ms();
        let mut app = app(store);
        app.args.capture = None;
        app.args.demo = false;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        app.policy.multi_provider_policies = vec![MultiProviderPolicy {
            id: "claude-to-codex".into(),
            name: "Claude to Codex".into(),
            stages: vec![
                ProviderStage {
                    provider: RoutingProvider::Claude,
                    exhaustion: ExhaustionRule::AllAccounts,
                },
                ProviderStage {
                    provider: RoutingProvider::Codex,
                    exhaustion: ExhaustionRule::AllAccounts,
                },
            ],
            require_confirmation: true,
            fallback: ExhaustionFallback::None,
        }];
        app.policy.provider_policies.insert(
            RoutingProvider::Claude,
            ProviderRotationPolicy {
                threshold_pct: 90.0,
                strategy: Strategy::FillThenSwitch,
                account_order: Vec::new(),
                handoff: HandoffScope::MultiProvider {
                    policy_id: "claude-to-codex".into(),
                },
            },
        );
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:claude-local".into(),
                    id: "claude-local".into(),
                    harness: "claude".into(),
                    label: "Claude Local".into(),
                    root: claude_a.clone(),
                    health: "healthy".into(),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly · All models".into(),
                        used_pct: 97.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "codex:codex-local".into(),
                    id: "codex-local".into(),
                    harness: "codex".into(),
                    label: "Codex Local".into(),
                    root: codex_b.clone(),
                    health: "healthy".into(),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly".into(),
                        used_pct: 10.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        app.maestro_status = Some(App::capture_maestro_fixture(Some(
            CaptureMaestro::Connected,
        )));
        app.maestro_fleet = Some(trogdor::maestro::MaestroFleetSnapshot {
            captured_at_ms: now,
            maestro_installed: true,
            maestro_running: true,
            total_configured: 1,
            running_count: 1,
            active_recent_count: 1,
            agents: vec![trogdor::maestro::MaestroAgentInfo {
                id: "agent-cross-1".into(),
                name: "Cross Agent".into(),
                tool_type: "claude-code".into(),
                shim_tool: Some(trogdor::shim::ShimTool::Claude),
                cwd: home.display().to_string(),
                group_id: None,
                group_name: None,
                group_emoji: None,
                bookmarked: false,
                remote: false,
                busy: true,
                in_flight_pid: Some(42424),
                open_tabs: 1,
                active_tab_title: None,
                last_activity_at_ms: Some(now),
                route_source: trogdor::maestro::MaestroRouteSource::ProviderDefault,
                bound_account_key: Some("crew:claude:claude-local".into()),
                bound_account_label: Some("Claude Local".into()),
                bound_config_root: Some(claude_a),
                auto_switch: true,
                shim_turns: 2,
                stats: Default::default(),
            }],
            warnings: Vec::new(),
        });

        // 1. require_confirmation = true => NEVER auto-dispatch cross-provider convert!
        let _ = app.evaluate_maestro_switches();
        assert!(
            app.maestro_pending_switches.is_empty(),
            "cross-provider auto-switch must be blocked when requires_confirmation is true"
        );

        // 2. Even with require_confirmation = false, unshimmed target tool MUST block auto-dispatch!
        app.policy.multi_provider_policies[0].require_confirmation = false;
        if let Some(status) = app.maestro_status.as_mut() {
            for t in &mut status.tools {
                if t.tool == trogdor::shim::ShimTool::Codex {
                    t.state = trogdor::maestro::ToolWireState::Unset;
                }
            }
        }
        let _ = app.evaluate_maestro_switches();
        assert!(
            app.maestro_pending_switches.is_empty(),
            "cross-provider auto-switch must be blocked when target tool is not ToolWireState::Shimmed"
        );

        // 3. With require_confirmation = false AND target tool Shimmed, auto-switch queues cleanly!
        if let Some(status) = app.maestro_status.as_mut() {
            for t in &mut status.tools {
                if t.tool == trogdor::shim::ShimTool::Codex {
                    t.state = trogdor::maestro::ToolWireState::Shimmed;
                }
            }
        }
        let _ = app.evaluate_maestro_switches();
        assert!(matches!(
            app.maestro_pending_switches
                .get("agent-cross-1")
                .map(|p| &p.kind),
            Some(trogdor::maestro::PendingMaestroSwitchKind::CrossProvider {
                target_tool: trogdor::shim::ShimTool::Codex,
                ..
            })
        ));
    }

    #[test]
    fn maestro_unknown_fleet_fails_closed_policy_staleness_and_drain_revalidation() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let claude_a = home.join(".claude");
        let claude_b = home.join(".crew-homes/claude-dup/.claude");
        std::fs::create_dir_all(&claude_a).unwrap();
        std::fs::create_dir_all(&claude_b).unwrap();

        let store = Store::open(dir.path().join("data")).unwrap();
        let now = now_ms();
        let mut app = app(store);
        app.args.capture = None;
        app.args.demo = false;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        app.maestro_status = Some(App::capture_maestro_fixture(Some(
            CaptureMaestro::Connected,
        )));

        // 1. QueueOrApplySwitch with unknown fleet (maestro_fleet == None) fails closed:
        //    queues the switch and triggers fleet load without dispatching immediately.
        let pending = trogdor::maestro::PendingMaestroSwitch {
            agent_id: "agent-unknown".into(),
            agent_name: "Unknown Agent".into(),
            from_tool: trogdor::shim::ShimTool::Claude,
            from_account_label: "Claude Local".into(),
            kind: trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount {
                target: trogdor::shim::ToolDefault {
                    account_key: "crew:claude:claude-dup".into(),
                    label: "Claude Dup".into(),
                    env_home: claude_b.clone(),
                    config_root: claude_b.clone(),
                    set_at_ms: now,
                },
            },
            reason: "Manual switch".into(),
            queued_at_ms: now,
            auto_triggered: false,
        };
        let _ = app.handle_maestro_action(maestro_view::MaestroAction::QueueOrApplySwitch(
            pending.clone(),
        ));
        assert!(app.maestro_pending_switches.contains_key("agent-unknown"));
        assert!(app.maestro_switch_busy.is_empty());
        assert!(app.maestro_fleet_loading);
        app.maestro_fleet_loading = false;

        // 2. Drain re-validation cancels queued same-provider Claude switch if target shares accountUuid.
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:claude-local".into(),
                    id: "claude-local".into(),
                    harness: "claude".into(),
                    label: "Claude Local".into(),
                    root: claude_a.clone(),
                    health: "healthy".into(),
                    account_uuid: Some("same-uuid".into()),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly · All models".into(),
                        used_pct: 95.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 45_000, // 45s old (fresh under 120s default, stale under 30s policy)
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "claude:claude-dup".into(),
                    id: "claude-dup".into(),
                    harness: "claude".into(),
                    label: "Claude Dup".into(),
                    root: claude_b.clone(),
                    health: "healthy".into(),
                    account_uuid: Some("same-uuid".into()),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly · All models".into(),
                        used_pct: 10.0,
                        reset_at: Some(now + 48 * 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        app.maestro_fleet = Some(trogdor::maestro::MaestroFleetSnapshot {
            captured_at_ms: now,
            maestro_installed: true,
            maestro_running: true,
            total_configured: 1,
            running_count: 0,
            active_recent_count: 1,
            agents: vec![trogdor::maestro::MaestroAgentInfo {
                id: "agent-unknown".into(),
                name: "Unknown Agent".into(),
                tool_type: "claude-code".into(),
                shim_tool: Some(trogdor::shim::ShimTool::Claude),
                cwd: home.display().to_string(),
                group_id: None,
                group_name: None,
                group_emoji: None,
                bookmarked: false,
                remote: false,
                busy: false,
                in_flight_pid: None,
                open_tabs: 0,
                active_tab_title: None,
                last_activity_at_ms: Some(now),
                route_source: trogdor::maestro::MaestroRouteSource::ProviderDefault,
                bound_account_key: Some("crew:claude:claude-local".into()),
                bound_account_label: Some("Claude Local".into()),
                bound_config_root: Some(claude_a),
                auto_switch: true,
                shim_turns: 1,
                stats: Default::default(),
            }],
            warnings: Vec::new(),
        });
        let _ = app.evaluate_maestro_switches();
        assert!(
            !app.maestro_pending_switches.contains_key("agent-unknown"),
            "drain re-validation must cancel queued switch to duplicate-UUID Claude target"
        );
        assert!(app.maestro_switch_busy.is_empty());
        assert!(
            app.maestro_error
                .as_deref()
                .is_some_and(|e| e.contains("same Anthropic login"))
        );

        // 3. policy.stale_after_secs blocks auto-switch even when Limit::fresh(now) is true.
        app.maestro_error = None;
        app.maestro_switch_error_sticky = false;
        app.policy.stale_after_secs = 30;
        if let Some(inv) = app.crew_inventory.as_mut() {
            inv.accounts[1].account_uuid = Some("distinct-uuid".into());
        }
        let _ = app.evaluate_maestro_switches();
        assert!(
            app.maestro_pending_switches.is_empty(),
            "45s-old quota must not trigger auto-switch when policy.stale_after_secs = 30"
        );

        // 4. ClearFilters resets all Maestro filter state.
        app.maestro_filter = maestro_view::MaestroFilter::NearLimit;
        app.maestro_provider_filter = "Claude".into();
        app.maestro_search = "worker".into();
        app.maestro_page = 3;
        let _ = app.handle_maestro_action(maestro_view::MaestroAction::ClearFilters);
        assert_eq!(app.maestro_filter, maestro_view::MaestroFilter::All);
        assert_eq!(app.maestro_provider_filter, "All providers");
        assert!(app.maestro_search.is_empty());
        assert_eq!(app.maestro_page, 0);
    }

    #[test]
    fn status_bar_dashboard_populates_resets_maestro_and_respects_default_view_selection() {
        use trogdor::model::StatusBarView;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut app = app(store);
        let now = now_ms();

        // Normal default is TokenBurn.
        assert_eq!(app.status_bar_view, StatusBarView::TokenBurn);
        assert_eq!(app.tray_view, StatusBarView::TokenBurn);

        // Populate Resets & Maestro demo state and verify menu_dashboard projection.
        app.reset_tracker_cache = trogdor::resets::demo_cache(now);
        let (fleet, history) = maestro_view::demo_maestro_fleet(now);
        app.maestro_fleet = Some(fleet);
        app.maestro_switch_history = history;

        let dash = app.menu_dashboard();
        assert_eq!(dash.default_view, StatusBarView::TokenBurn);
        assert!(!dash.resets.global_waves.is_empty());
        assert!(dash.maestro.total_configured > 0);
        assert!(!dash.maestro.agents.is_empty());

        // Transient view switch updates tray_view without changing default.
        let _ = app.update(Message::TrayView(StatusBarView::Maestro));
        assert_eq!(app.tray_view, StatusBarView::Maestro);
        assert_eq!(app.status_bar_view, StatusBarView::TokenBurn);

        // Setting default from the tray action updates both default and active view.
        let _ = app.handle_tray_action(menu::Action::SetStatusBarDefault(StatusBarView::Resets));
        assert_eq!(app.status_bar_view, StatusBarView::Resets);
        assert_eq!(app.tray_view, StatusBarView::Resets);
        assert_eq!(app.menu_dashboard().default_view, StatusBarView::Resets);

        // Switching via Settings message updates default cleanly back to Maestro.
        let _ = app.update(Message::StatusBarDefault(StatusBarView::Maestro));
        assert_eq!(app.status_bar_view, StatusBarView::Maestro);
        assert_eq!(app.tray_view, StatusBarView::Maestro);

        // Opening the tray panel resets transient view to the saved default display.
        let _ = app.update(Message::TrayView(StatusBarView::Accounts));
        assert_eq!(app.tray_view, StatusBarView::Accounts);
        let _ = app.handle_tray_action(menu::Action::TogglePanel);
        assert_eq!(app.tray_view, StatusBarView::Maestro);

        // Resets & Maestro tray navigation actions route to their dedicated main pages.
        let _ = app.handle_tray_action(menu::Action::Resets);
        assert_eq!(app.page, Page::Resets);
        let _ = app.handle_tray_action(menu::Action::Maestro);
        assert_eq!(app.page, Page::Maestro);
    }

    #[test]
    fn add_account_submit_normalizes_tokenburner000_and_reports_exact_blockers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;

        // Every blocker reason is reported explicitly and shared by Submit / LaunchLogin / Verify.
        assert!(app.add_account_blocker().is_none());

        app.args.demo = true;
        assert!(app.add_account_blocker().unwrap().contains("Demo mode"));
        let _ = app.update(Message::AddAccountSubmit);
        assert!(
            app.add_account_error
                .as_deref()
                .is_some_and(|e| e.contains("Demo mode"))
        );
        app.args.demo = false;

        app.args.capture = Some(dir.path().join("cap.png"));
        assert!(app.add_account_blocker().unwrap().contains("capture"));
        let _ = app.update(Message::AddAccountLaunchLogin("tokenburner000".into()));
        assert!(
            app.add_account_error
                .as_deref()
                .is_some_and(|e| e.contains("capture"))
        );
        app.args.capture = None;

        app.uninstall_busy = true;
        assert!(app.add_account_blocker().unwrap().contains("uninstall"));
        let _ = app.update(Message::AddAccountVerify("tokenburner000".into()));
        assert!(
            app.add_account_error
                .as_deref()
                .is_some_and(|e| e.contains("uninstall"))
        );
        app.uninstall_busy = false;

        app.reset_busy = true;
        assert!(app.add_account_blocker().unwrap().contains("reset"));
        app.reset_busy = false;

        app.shim_busy = true;
        assert!(app.add_account_blocker().unwrap().contains("PATH shim"));
        app.shim_busy = false;

        app.maestro_busy = true;
        assert!(app.add_account_blocker().unwrap().contains("Maestro"));
        app.maestro_busy = false;

        app.routing_modal = Some(routing::RoutingModal::ProviderRotation(
            routing::RotationDraft {
                provider: RoutingProvider::Claude,
                threshold_text: "90".into(),
                strategy: Strategy::LeastUsed,
                account_order: Vec::new(),
                handoff: HandoffScope::default(),
                error: None,
            },
        ));
        assert!(
            app.add_account_blocker()
                .unwrap()
                .contains("routing dialog")
        );
        app.routing_modal = None;

        app.routing_target = Some(RoutingMode::Crew);
        assert!(
            app.add_account_blocker()
                .unwrap()
                .contains("Switching routing")
        );
        app.routing_target = None;

        app.busy = true;
        assert!(
            app.add_account_blocker()
                .unwrap()
                .contains("current account action")
        );
        app.busy = false;

        // Open Add Account and verify mixed-case TokenBurner000 normalizes cleanly.
        let _ = app.update(Message::AddAccountToggle(true));
        let _ = app.update(Message::AddAccountProvider(Provider::Claude));
        let _ = app.update(Message::AddAccountName("TokenBurner000".into()));
        assert_eq!(
            trogdor::model::normalize_account_id(&app.add_account_name).unwrap(),
            "tokenburner000"
        );
        let _ = app.update(Message::AddAccountBudget("500_000".into()));
        let _ = app.update(Message::AddAccountSubmit);
        assert!(app.add_account_busy);
        assert!(app.add_account_error.is_none());

        // Hostile inputs fail closed with clear inline errors.
        app.add_account_busy = false;
        let _ = app.update(Message::AddAccountName("../escape".into()));
        let _ = app.update(Message::AddAccountSubmit);
        assert!(!app.add_account_busy);
        assert!(app.add_account_error.is_some());

        // Inline feedback on LoginLaunched and AuthVerified errors/unverified status.
        app.add_account_open = true;
        app.add_account_created = Some((Provider::Claude, "tokenburner000".into()));
        let _ = app.update(Message::LoginLaunched(Err("claude CLI not found".into())));
        assert_eq!(
            app.add_account_error.as_deref(),
            Some("claude CLI not found")
        );
        assert!(app.add_account_status.is_none());

        let _ = app.update(Message::AuthVerified(Ok(
            trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Claude,
                authenticated: false,
                expired: false,
                storage: "none".into(),
                expires_at_ms: None,
                detail: "No credentials found yet.".into(),
            },
        )));
        assert!(app.add_account_open);
        assert!(app.add_account_error.is_none());
        assert!(app.add_account_status.as_deref().is_some_and(|s| {
            s.contains("Sign-in not detected yet") && s.contains("tokenburner000")
        }));

        let _ = app.update(Message::AuthVerified(Err("store busy".into())));
        assert_eq!(app.add_account_error.as_deref(), Some("store busy"));
        assert!(app.add_account_status.is_none());
    }

    #[test]
    fn add_account_finished_refreshes_private_inventory_aligns_filters_and_drains_poll_races() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.mode = RoutingMode::Standalone;
        app.usage_provider = "codex".into();
        app.account_filter = "unrelated".into();
        app.usage_polling = true;
        app.usage_refresh_pending = false;

        let launch_ok = Ok(trogdor::onboarding::LoginLaunchOutcome::TerminalLaunched {
            terminal: "Terminal.app".into(),
            account_id: "tokenburner000".into(),
            fallback_command: "trogdor login tokenburner000".into(),
            env_preview: "CLAUDE_CONFIG_DIR=...".into(),
        });

        // Standalone in-flight poll race queues usage_refresh_pending and aligns filters.
        let _ = app.update(Message::AddAccountFinished(Ok((
            Provider::Claude,
            "tokenburner000".into(),
            launch_ok.clone(),
        ))));
        assert_eq!(app.usage_provider, "All providers");
        assert!(app.account_filter.is_empty());
        assert!(app.usage_refresh_pending);
        assert!(app.private_account_auth_ready("tokenburner000").is_some());

        // Completing the in-flight StandaloneUsage drains usage_refresh_pending and starts a fresh poll.
        let epoch = app.mode_epoch;
        let _ = app.update(Message::StandaloneUsage(epoch, Ok(Default::default())));
        assert!(!app.usage_refresh_pending);
        assert!(app.usage_polling);
        assert!(app.private_inventory.is_some());

        // When no usage poll is in flight, Standalone AddAccountFinished starts initial_private_usage immediately.
        app.usage_polling = false;
        let _ = app.update(Message::AddAccountFinished(Ok((
            Provider::Claude,
            "tokenburner000".into(),
            launch_ok.clone(),
        ))));
        assert!(app.usage_polling);
        assert!(!app.usage_refresh_pending);

        // Setup(Closed) in Standalone mode also refreshes private inventory (queuing if polling).
        assert!(app.usage_polling);
        let _ = app.update(Message::Setup(setup::Message::Closed));
        assert!(app.usage_refresh_pending);

        // Crew mode in-flight inventory_polling queues inventory_refresh_pending and drains on InventoryLoaded (Ok and Err).
        app.mode = RoutingMode::Crew;
        app.inventory_polling = true;
        app.inventory_refresh_pending = false;
        let _ = app.update(Message::AddAccountFinished(Ok((
            Provider::Claude,
            "tokenburner000".into(),
            launch_ok,
        ))));
        assert!(app.inventory_refresh_pending);

        let _ = app.update(Message::InventoryLoaded(
            false,
            Err("transient error".into()),
            None,
        ));
        assert!(!app.inventory_refresh_pending);
        assert!(app.inventory_polling);
    }

    #[test]
    fn crew_mode_permits_private_account_auth_controls_and_tracks_auth_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Claude, "tokenburner000", Some(500_000))
            .unwrap();
        let args = Args::try_parse_from(["trogdor-desktop"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.mode = RoutingMode::Crew;
        app.args.capture = None;
        app.setup = None;

        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| !a.authenticated)
        );

        let _ = app.update(Message::LaunchLogin("tokenburner000".into()));
        assert!(app.busy);
        assert!(app.error.is_none());

        app.busy = false;
        let _ = app.update(Message::VerifyAuth("tokenburner000".into()));
        assert!(app.busy);
        assert!(app.error.is_none());

        app.inventory_polling = false;
        let _ = app.update(Message::AuthVerified(Ok(
            trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Claude,
                authenticated: true,
                expired: false,
                storage: "oauth".into(),
                expires_at_ms: None,
                detail: "Authenticated.".into(),
            },
        )));
        assert!(!app.busy);
        assert!(app.inventory_polling);
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| a.authenticated)
        );
    }

    #[test]
    fn add_account_panel_resets_cleanly_on_inspect_open_setup_and_escape() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;

        let main_window = app.main_window;
        let escape_event = || {
            Message::Event(
                main_window,
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    physical_key: iced::keyboard::key::Physical::Code(
                        iced::keyboard::key::Code::Escape,
                    ),
                    location: iced::keyboard::Location::Standard,
                    modifiers: iced::keyboard::Modifiers::empty(),
                    text: None,
                    repeat: false,
                }),
            )
        };

        // Inspect clears Add Account panel state completely.
        let _ = app.update(Message::AddAccountToggle(true));
        let _ = app.update(Message::AddAccountName("TokenBurner000".into()));
        app.add_account_error = Some("err".into());
        app.add_account_status = Some("status".into());
        app.add_account_created = Some((Provider::Claude, "tokenburner000".into()));
        let _ = app.update(Message::Inspect("private:claude:work".into()));
        assert!(!app.add_account_open);
        assert!(app.add_account_name.is_empty());
        assert!(app.add_account_error.is_none());
        assert!(app.add_account_status.is_none());
        assert!(app.add_account_created.is_none());

        // OpenSetup clears Add Account first so Escape inside Setup closes Setup.
        let _ = app.update(Message::AddAccountToggle(true));
        let _ = app.update(Message::AddAccountName("TokenBurner000".into()));
        let _ = app.update(Message::OpenSetup);
        assert!(!app.add_account_open);
        assert!(app.add_account_name.is_empty());
        assert!(app.setup.is_some());

        app.setup.as_mut().unwrap().busy = false;
        let _ = app.update(escape_event());
        assert!(app.setup.is_none());

        // Escape dismisses Add Account and clears draft state.
        let _ = app.update(Message::AddAccountToggle(true));
        let _ = app.update(Message::AddAccountName("TokenBurner000".into()));
        let _ = app.update(escape_event());
        assert!(!app.add_account_open);
        assert!(app.add_account_name.is_empty());
    }

    #[test]
    fn add_account_copy_login_respects_open_state_and_launch_verify_respect_blockers_and_snapshot_sync()
     {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Claude, "tokenburner000", Some(500_000))
            .unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store.clone(), args);
        app.setup = None;
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());

        // AddAccountCopyLogin when add_account_open == false routes to global notice/error without polluting closed panel state.
        app.add_account_open = false;
        app.add_account_error = None;
        app.add_account_status = None;
        app.error = None;
        app.notice = None;
        let _ = app.update(Message::AddAccountCopyLogin("tokenburner000".into()));
        assert!(app.add_account_error.is_none());
        assert!(app.add_account_status.is_none());
        assert!(app.notice.is_some() || app.error.is_some());

        // LaunchLogin and VerifyAuth surface add_account_blocker() in self.error.
        app.shim_busy = true;
        app.error = None;
        let _ = app.update(Message::LaunchLogin("tokenburner000".into()));
        assert!(!app.busy);
        assert!(
            app.error
                .as_deref()
                .is_some_and(|e| e.contains("PATH shim"))
        );

        app.error = None;
        let _ = app.update(Message::VerifyAuth("tokenburner000".into()));
        assert!(!app.busy);
        assert!(
            app.error
                .as_deref()
                .is_some_and(|e| e.contains("PATH shim"))
        );
        app.shim_busy = false;

        // AuthVerified(Ok(authenticated = true)) updates self.snapshot immediately (as well as private_accounts).
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| !a.authenticated)
        );
        let _ = app.update(Message::AuthVerified(Ok(
            trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Claude,
                authenticated: true,
                expired: false,
                storage: "oauth".into(),
                expires_at_ms: None,
                detail: "Authenticated.".into(),
            },
        )));
        assert!(
            app.snapshot
                .as_ref()
                .and_then(|s| s.accounts.iter().find(|v| v.account.id == "tokenburner000"))
                .is_some_and(|v| v.account.authenticated)
        );
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| a.authenticated)
        );
    }

    #[test]
    fn waiting_auth_auto_polls_updates_auth_forces_private_quota_and_reloads_in_crew_mode() {
        let dir = tempfile::tempdir().unwrap();
        let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Antigravity, "tokenburner000", None)
            .unwrap();
        let args = Args::try_parse_from(["trogdor-desktop"]).unwrap();
        let (mut app, _) = App::new(store.clone(), args);
        app.mode = RoutingMode::Crew;
        app.args.capture = None;
        app.args.demo = false;
        app.setup = None;
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        app.quota_refresh_pending = [false, false];
        app.quota_polling = false;
        app.private_inventory = Some(trogdor::crew::Snapshot {
            accounts: vec![trogdor::crew::Account {
                key: "antigravity:tokenburner000".into(),
                id: "tokenburner000".into(),
                harness: "antigravity".into(),
                root: dir
                    .path()
                    .join("profiles/tokenburner000/.gemini/antigravity-cli"),
                ..Default::default()
            }],
            ..Default::default()
        });

        // 1. AddAccountFinished arms waiting_auth even on ClipboardOnly fallback.
        app.add_account_open = true;
        let _ = app.update(Message::AddAccountFinished(Ok((
            Provider::Antigravity,
            "tokenburner000".into(),
            Ok(trogdor::onboarding::LoginLaunchOutcome::ClipboardOnly {
                reason: "Copied login command.".into(),
                account_id: "tokenburner000".into(),
                fallback_command: "trogdor login tokenburner000".into(),
                env_preview: "HOME=...".into(),
            }),
        ))));
        assert!(app.is_waiting_auth("tokenburner000"));
        assert!(!app.busy);

        // 2. Message::Poll in Crew mode starts non-blocking waiting_auth_polling (never sets busy)
        //    AND reloads private_accounts!
        app.private_accounts_polling = false;
        app.waiting_auth_polling = false;
        let _ = app.update(Message::Poll);
        assert!(app.waiting_auth_polling);
        assert!(!app.busy);
        assert!(app.private_accounts_polling);

        // 3. Negative WaitingAuthChecked records private_auth_details, stays silent, keeps waiting_auth armed.
        app.notice = None;
        app.error = None;
        let _ = app.update(Message::WaitingAuthChecked(
            "tokenburner000".into(),
            Ok(trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Antigravity,
                authenticated: false,
                expired: false,
                storage: "None".into(),
                expires_at_ms: None,
                detail: "Sign-in needed — launch isolated terminal sign-in.".into(),
            }),
        ));
        assert!(!app.waiting_auth_polling);
        assert!(app.is_waiting_auth("tokenburner000"));
        assert!(app.notice.is_none());
        assert!(app.error.is_none());
        assert!(app.private_auth_detail("tokenburner000").is_some());

        // 4. Positive WaitingAuthChecked marks private_accounts + snapshot authenticated, closes add_account,
        //    clears waiting_auth, and triggers forced private quota re-probe (even if quota_polling is in flight!).
        app.quota_polling = true;
        app.quota_reload_pending = false;
        app.quota_refresh_pending = [false, false];
        let _ = app.update(Message::WaitingAuthChecked(
            "tokenburner000".into(),
            Ok(trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Antigravity,
                authenticated: true,
                expired: false,
                storage: "Profile file".into(),
                expires_at_ms: Some(now_ms() + 3_420_000),
                detail: "Signed in (Profile file) · expires in 57m".into(),
            }),
        ));
        assert!(!app.is_waiting_auth("tokenburner000"));
        assert!(!app.add_account_open);
        assert!(app.add_account_created.is_none());
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| a.authenticated)
        );
        assert!(
            app.snapshot
                .as_ref()
                .and_then(|s| s.accounts.iter().find(|v| v.account.id == "tokenburner000"))
                .is_some_and(|v| v.account.authenticated)
        );
        assert_eq!(
            app.private_auth_detail("tokenburner000")
                .map(|d| d.detail.as_str()),
            Some("Signed in (Profile file) · expires in 57m")
        );
        assert!(app.quota_refresh_pending[1]);
        assert!(app.quota_reload_pending);

        // 5. LaunchLogin arms waiting_auth and timeout (> 5 min) clears it cleanly on Poll.
        app.busy = false;
        let _ = app.update(Message::LaunchLogin("tokenburner000".into()));
        assert!(app.is_waiting_auth("tokenburner000"));
        app.busy = false;
        app.waiting_auth = Some((
            "tokenburner000".into(),
            Instant::now() - WAIT_AUTH_TIMEOUT - Duration::from_secs(1),
        ));
        assert!(!app.is_waiting_auth("tokenburner000"));
        let _ = app.update(Message::Poll);
        assert!(app.waiting_auth.is_none());
        assert!(!app.waiting_auth_polling);

        // 6. Message::Refresh reloads private_accounts in Crew mode too.
        app.private_accounts_polling = false;
        let _ = app.update(Message::Refresh);
        assert!(app.private_accounts_polling);

        // 7. ConfirmRemoval clears waiting_auth and private_auth_details for the removed account.
        app.waiting_auth = Some(("tokenburner000".into(), Instant::now()));
        app.removal = Some("private:antigravity:tokenburner000".into());
        let _ = app.update(Message::ConfirmRemoval);
        assert!(app.waiting_auth.is_none());
        assert!(app.private_auth_detail("tokenburner000").is_none());
    }

    #[test]
    fn private_accounts_loaded_syncs_external_auth_and_forces_private_quota_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Antigravity, "tokenburner000", None)
            .unwrap();
        let args = Args::try_parse_from(["trogdor-desktop"]).unwrap();
        let (mut app, _) = App::new(store.clone(), args);
        app.mode = RoutingMode::Crew;
        app.args.capture = None;
        app.args.demo = false;
        app.quota_refresh_pending = [false, false];
        app.quota_polling = true;
        app.private_inventory = Some(trogdor::crew::Snapshot {
            accounts: vec![trogdor::crew::Account {
                key: "antigravity:tokenburner000".into(),
                id: "tokenburner000".into(),
                harness: "antigravity".into(),
                root: dir
                    .path()
                    .join("profiles/tokenburner000/.gemini/antigravity-cli"),
                ..Default::default()
            }],
            ..Default::default()
        });

        let current_gen = app.private_accounts_gen;
        let _ = app.update(Message::PrivateAccountsLoaded(
            current_gen,
            Ok(vec![Account {
                id: "tokenburner000".into(),
                provider: Provider::Antigravity,
                enabled: true,
                daily_token_limit: None,
                authenticated: true,
            }]),
        ));
        assert!(!app.private_accounts_polling);
        assert!(app.quota_refresh_pending[1]);
        assert!(app.quota_reload_pending);
        assert!(
            app.private_account_auth_ready("tokenburner000")
                .is_some_and(|a| a.authenticated)
        );
    }

    #[test]
    fn private_accounts_loaded_ignores_stale_generation_and_preserves_state_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
        let store = Store::open(dir.path()).unwrap();
        store
            .add(Provider::Antigravity, "tokenburner000", None)
            .unwrap();
        let args = Args::try_parse_from(["trogdor-desktop"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.mode = RoutingMode::Crew;
        app.args.capture = None;
        app.args.demo = false;

        // Seed active waiting_auth and private_auth_details.
        app.waiting_auth = Some(("tokenburner000".into(), Instant::now()));
        app.private_auth_details.insert(
            "tokenburner000".into(),
            trogdor::onboarding::AuthVerification {
                account_id: "tokenburner000".into(),
                provider: Provider::Antigravity,
                authenticated: false,
                expired: false,
                storage: "None".into(),
                expires_at_ms: None,
                detail: "Waiting".into(),
            },
        );

        // Two overlapping loads advance private_accounts_gen to 2.
        let _ = app.load_private_accounts();
        let stale_gen = app.private_accounts_gen;
        let _ = app.load_private_accounts();
        let latest_gen = app.private_accounts_gen;
        assert!(stale_gen < latest_gen);
        assert!(app.private_accounts_polling);

        // 1. Out-of-order stale reply (gen < private_accounts_gen) is ignored completely.
        let _ = app.update(Message::PrivateAccountsLoaded(stale_gen, Ok(vec![])));
        assert!(app.private_accounts_polling);
        assert_eq!(app.private_accounts.len(), 1);
        assert!(app.is_waiting_auth("tokenburner000"));
        assert!(app.private_auth_detail("tokenburner000").is_some());

        // 2. Current-generation Err(_) clears polling but preserves private_accounts,
        //    private_auth_details, and waiting_auth untouched.
        let _ = app.update(Message::PrivateAccountsLoaded(
            latest_gen,
            Err("SQLite busy".into()),
        ));
        assert!(!app.private_accounts_polling);
        assert_eq!(app.private_accounts.len(), 1);
        assert!(app.is_waiting_auth("tokenburner000"));
        assert!(app.private_auth_detail("tokenburner000").is_some());

        // 3. LoginLaunched(Err(_)) clears waiting_auth so failed launches never leave a 5m spinner.
        app.busy = true;
        let _ = app.update(Message::LoginLaunched(Err("agy CLI not found".into())));
        assert!(!app.busy);
        assert!(app.waiting_auth.is_none());

        // 4. Message::Login(id) arms waiting_auth when CLI binary resolves.
        let _ = app.update(Message::Login("tokenburner000".into()));
        if service::cli_binary().is_ok() {
            assert!(app.is_waiting_auth("tokenburner000"));
        }
    }

    #[test]
    fn setup_verified_batch_triggers_single_private_quota_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let _kc_guard = trogdor::profiles::IsolatedKeychainGuard::new(dir.path());
        let store = Store::open(dir.path()).unwrap();
        store.add(Provider::Antigravity, "agy-a", None).unwrap();
        store.add(Provider::Antigravity, "agy-b", None).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.args.capture = None;
        app.args.demo = false;
        app.setup = Some(setup::Setup::new(None));
        app.quota_polling = false;
        app.quota_reload_pending = false;
        app.quota_refresh_pending = [false, false];
        app.private_inventory = Some(trogdor::crew::Snapshot {
            accounts: vec![
                trogdor::crew::Account {
                    key: "antigravity:agy-a".into(),
                    id: "agy-a".into(),
                    harness: "antigravity".into(),
                    root: dir.path().join("profiles/agy-a/.gemini/antigravity-cli"),
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "antigravity:agy-b".into(),
                    id: "agy-b".into(),
                    harness: "antigravity".into(),
                    root: dir.path().join("profiles/agy-b/.gemini/antigravity-cli"),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });

        let _ = app.update(Message::Setup(setup::Message::Verified(
            Ok(vec![
                trogdor::onboarding::AuthVerification {
                    account_id: "agy-a".into(),
                    provider: Provider::Antigravity,
                    authenticated: true,
                    expired: false,
                    storage: "Profile file".into(),
                    expires_at_ms: None,
                    detail: "Signed in (Profile file)".into(),
                },
                trogdor::onboarding::AuthVerification {
                    account_id: "agy-b".into(),
                    provider: Provider::Antigravity,
                    authenticated: true,
                    expired: false,
                    storage: "Profile file".into(),
                    expires_at_ms: None,
                    detail: "Signed in (Profile file)".into(),
                },
            ]),
            false,
        )));
        // Single batched load_quotas call starts quota_polling without falsely queuing a second reload.
        assert!(app.quota_polling);
        assert!(!app.quota_reload_pending);
        assert!(app.private_auth_detail("agy-a").is_some());
        assert!(app.private_auth_detail("agy-b").is_some());
    }

    #[test]
    fn clicking_accounts_or_providers_nav_returns_to_main_grid() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;

        // 1. From account detail view, clicking Accounts tab returns to main Accounts grid.
        app.inspected = Some("crew:claude:claude-local".into());
        app.budget_edit = Some(("crew:claude:claude-local".into(), "50000".into()));
        app.shim_confirm_account = Some("crew:claude:claude-local".into());
        let _ = app.update(Message::Navigate(Page::Accounts));
        assert_eq!(app.page, Page::Accounts);
        assert_eq!(app.inspected, None);
        assert_eq!(app.budget_edit, None);
        assert_eq!(app.shim_confirm_account, None);

        // 2. From Removed accounts or idle Add Account, clicking Accounts returns to main grid.
        app.show_removed = true;
        app.add_account_open = true;
        app.add_account_busy = false;
        let _ = app.update(Message::Navigate(Page::Accounts));
        assert!(!app.show_removed);
        assert!(!app.add_account_open);

        // 3. While Add Account is mid-operation (busy), clicking Accounts does not clobber it.
        app.add_account_open = true;
        app.add_account_busy = true;
        let _ = app.update(Message::Navigate(Page::Accounts));
        assert!(app.add_account_open);
        app.add_account_busy = false;

        // 4. Sibling Providers tab also returns from provider detail to main Providers grid.
        app.page = Page::Providers;
        app.provider_selected = Some("claude".into());
        let _ = app.update(Message::Navigate(Page::Providers));
        assert_eq!(app.page, Page::Providers);
        assert_eq!(app.provider_selected, None);
    }

    #[test]
    fn reauth_banner_prompts_for_expired_accounts_watches_cli_launch_and_clears_on_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;
        app.mode = RoutingMode::Crew;
        let now = now_ms();
        let c = appearance::colors(DesktopTheme::Graphite);

        app.crew_inventory = Some(trogdor::crew::Snapshot {
            accounts: vec![
                trogdor::crew::Account {
                    key: "codex:codex-alt".into(),
                    id: "codex-alt".into(),
                    label: "Codex Alt".into(),
                    harness: "codex".into(),
                    quota_status: "auth_required".into(),
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "claude:claude-fyc".into(),
                    id: "claude-fyc".into(),
                    label: "Claude FYC".into(),
                    harness: "claude".into(),
                    account_uuid: Some("uuid-fyc".into()),
                    quota_checked_at: now - 30_000,
                    quota_status: "stale · Provider sign-in expired or unauthorized (HTTP 401). Open the native provider to refresh sign-in.".into(),
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "claude:claude-rate-limited".into(),
                    id: "claude-rate-limited".into(),
                    label: "Claude 429".into(),
                    harness: "claude".into(),
                    quota_status: "unavailable · Provider temporarily limited quota checks (HTTP 429).".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        });

        // Previously monitored expired Claude account takes priority; HTTP 429 is never included.
        let alert = app.active_reauth_alert().expect("reauth alert expected");
        assert_eq!(alert.full_key, "crew:claude:claude-fyc");
        assert_eq!(alert.reason, "session expired or unauthorized");
        assert_eq!(alert.extra_count, 1);
        assert!(app.reauth_banner(c).is_some());

        // Suppressed on fixed-height Settings & Providers screens.
        app.page = Page::Settings;
        assert!(app.reauth_banner(c).is_none());
        app.page = Page::Providers;
        assert!(app.reauth_banner(c).is_none());
        app.page = Page::Accounts;

        // InspectReauthAccount jumps straight to Accounts -> Limits for that account.
        let _ = app.update(Message::InspectReauthAccount(alert.full_key.clone()));
        assert_eq!(app.page, Page::Accounts);
        assert_eq!(app.account_tab, accounts::Detail::Limits);
        assert_eq!(app.inspected.as_deref(), Some("crew:claude:claude-fyc"));

        // Dismiss hides the first account and surfaces the remaining account needing re-auth.
        let _ = app.update(Message::DismissReauthBanner(alert.dismiss_key.clone()));
        let next = app.active_reauth_alert().expect("second reauth alert");
        assert_eq!(next.full_key, "crew:codex:codex-alt");
        assert_eq!(next.extra_count, 0);

        // Watching a CLI re-auth does NOT clear on transient HTTP 429,
        // and clears automatically with a positive notice once confirmed/fresh.
        app.reauth_watching = Some((
            "crew:claude:claude-fyc".into(),
            "Claude FYC".into(),
            now - 5_000,
            now - 5_000,
        ));
        if let Some(inv) = &mut app.crew_inventory {
            inv.accounts[1].quota_status =
                "unavailable · Provider temporarily limited quota checks (HTTP 429).".into();
        }
        app.reconcile_reauth_state();
        assert!(app.reauth_watching.is_some());
        if let Some(inv) = &mut app.crew_inventory {
            inv.accounts[1].quota_status = "fresh".into();
        }
        app.reconcile_reauth_state();
        assert!(app.reauth_watching.is_none());
        assert!(!app.dismissed_reauth_alerts.contains(&alert.dismiss_key));
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|n| n.contains("re-authenticated"))
        );
    }

    #[test]
    fn celebration_settings_preview_escape_and_idle_tick_gating() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;
        app.focused = true;
        app.motion = true;

        // Idle with no active celebration and no tray pulse: 0% extra idle animation tick!
        assert!(app.frame_interval().is_none());

        // Switching to Off works cleanly; Preview still works on demand even when Off.
        let _ = app.update(Message::CelebrationLevelChanged(
            trogdor::model::CelebrationLevel::Off,
        ));
        assert_eq!(app.celebration_level, trogdor::model::CelebrationLevel::Off);

        // Previewing CooldownSteam activates celebration + 1.5s tray pulse + 60fps tick.
        let _ = app.update(Message::PreviewCelebration(
            celebrations::CelebrationKind::CooldownSteam,
        ));
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::CooldownSteam)
        );
        assert!(app.tray_pulse_until.is_some());
        assert_eq!(app.frame_interval(), Some(Duration::from_millis(16)));

        // Escape dismisses ONLY the active celebration, preserving inspected account.
        app.inspected = Some("crew:claude:main".into());
        let _ = app.update(Message::Event(
            app.main_window,
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                modified_key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                physical_key: iced::keyboard::key::Physical::Code(
                    iced::keyboard::key::Code::Escape,
                ),
                location: iced::keyboard::Location::Standard,
                modifiers: iced::keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            }),
        ));
        assert!(!app.celebrations.is_active());
        assert_eq!(app.inspected.as_deref(), Some("crew:claude:main"));

        // Turning off motion immediately stops tray pulse and 60fps ticks (reduced motion invariant).
        let _ = app.update(Message::Motion(false));
        assert!(app.tray_pulse_until.is_none());
        assert!(app.frame_interval().is_none());

        // Dragon Breath hearth toggle promotes hearth tier to 3 regardless of streak days.
        assert_eq!(app.active_streak_tier(), 0);
        let _ = app.update(Message::DragonBreathHearth(true));
        assert!(app.milestone_records.dragon_breath_hearth);
        assert_eq!(app.active_streak_tier(), 3);
    }

    #[test]
    fn milestone_triggers_seed_on_startup_and_fire_live_transitions() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;
        app.mode = RoutingMode::Crew;
        app.focused = true;
        app.polling = false;
        app.inventory_polling = false;
        app.usage_polling = false;
        app.quota_polling = false;
        app.quota_refresh_pending = [false; 2];
        // Settle the celebration state machine past STARTUP_SETTLE.
        let past = Instant::now() - Duration::from_secs(10);
        app.celebrations = celebrations::CelebrationState::new(past);
        let now = now_ms();

        // First observation seeds exhausted, cooldown, unhealthy, and reset credits WITHOUT firing!
        let make_limit = |used_pct: f64| trogdor::usage::Limit {
            label: "5h".into(),
            used_pct,
            reset_at: Some(now + 3_600_000),
            observed_at: now,
            local_budget: false,
            unconfirmed: false,
        };
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:alpha".into(),
                    id: "alpha".into(),
                    label: "Claude Alpha".into(),
                    harness: "claude".into(),
                    quota_status: "fresh".into(),
                    quota_checked_at: now,
                    limits: vec![make_limit(98.0)],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "codex:beta".into(),
                    id: "beta".into(),
                    label: "Codex Beta".into(),
                    harness: "codex".into(),
                    quota_status: "unavailable · HTTP 429 cooldown".into(),
                    quota_checked_at: now,
                    ..Default::default()
                },
            ],
            metrics: trogdor::analytics::Metrics {
                daily_burn_365d: vec![0, 0, 100, 200, 300, 400, 500, 600, 700],
                ..Default::default()
            },
            ..Default::default()
        });
        // Streak calculation counts 7 consecutive active days!
        assert_eq!(app.current_streak_days(), 7);
        assert_eq!(app.active_streak_tier(), 1);

        // Initial settled pass seeds prior_* (so account transitions don't false-fire),
        // while StreakUpgrade crosses 7d for the first time and persists highest_streak_tier.
        let _ = app.evaluate_celebrations();
        assert_eq!(app.milestone_records.highest_streak_tier, 7);
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::StreakUpgrade)
        );
        app.celebrations.dismiss(Instant::now());

        // Periodic background usage_polling after startup must NOT swallow live PhoenixRebirth!
        app.usage_polling = true;
        if let Some(inv) = &mut app.crew_inventory {
            inv.accounts[0].limits = vec![make_limit(5.0)];
            inv.accounts[1].quota_status = "fresh".into();
            inv.accounts[1].limits = vec![make_limit(10.0)];
        }
        let _ = app.evaluate_celebrations();
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::PhoenixRebirth)
        );
        assert!(app.tray_pulse_until.is_some());
    }

    #[test]
    fn tray_pulse_cleanup_restores_calm_dock_icon_and_off_or_no_motion_clears_dock_heat() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;
        app.focused = true;
        app.motion = true;
        app.dock_heat = Some((2, DesktopTheme::Graphite));

        // Simulate an already-expired tray_pulse_until: frame_interval MUST stay active
        // so one final Frame runs tick_tray_pulse cleanup!
        app.tray_pulse_until = Some(Instant::now() - Duration::from_millis(20));
        assert_eq!(app.frame_interval(), Some(Duration::from_millis(16)));

        let _ = app.tick_tray_pulse(Instant::now());
        assert!(app.tray_pulse_until.is_none());
        assert!(app.dock_heat.is_none());
        assert!(app.frame_interval().is_none());

        // CelebrationLevelChanged(Off) clears dock_heat and cancels any active pulse.
        app.dock_heat = Some((3, DesktopTheme::Graphite));
        app.tray_pulse_until = Some(Instant::now() + Duration::from_secs(1));
        let _ = app.update(Message::CelebrationLevelChanged(
            trogdor::model::CelebrationLevel::Off,
        ));
        assert!(app.tray_pulse_until.is_none());
        assert!(app.dock_heat.is_none());

        // Motion(false) also clears dock_heat and cancels any active pulse.
        app.dock_heat = Some((1, DesktopTheme::Graphite));
        app.tray_pulse_until = Some(Instant::now() + Duration::from_secs(1));
        let _ = app.update(Message::Motion(false));
        assert!(app.tray_pulse_until.is_none());
        assert!(app.dock_heat.is_none());
    }

    #[test]
    fn celebration_level_off_suppresses_live_tray_pulses_while_persisting_records() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;
        app.mode = RoutingMode::Crew;
        app.focused = true;
        app.motion = true;
        app.polling = false;
        app.inventory_polling = false;
        app.usage_polling = false;
        app.quota_polling = false;
        app.quota_refresh_pending = [false; 2];
        app.celebration_level = trogdor::model::CelebrationLevel::Off;
        app.celebrations =
            celebrations::CelebrationState::new(Instant::now() - Duration::from_secs(10));
        let now = now_ms();

        let make_limit = |used_pct: f64| trogdor::usage::Limit {
            label: "5h".into(),
            used_pct,
            reset_at: Some(now + 3_600_000),
            observed_at: now,
            local_budget: false,
            unconfirmed: false,
        };
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:alpha".into(),
                    id: "alpha".into(),
                    label: "Claude Alpha".into(),
                    harness: "claude".into(),
                    quota_status: "fresh".into(),
                    quota_checked_at: now,
                    limits: vec![make_limit(97.0)],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "codex:beta".into(),
                    id: "beta".into(),
                    label: "Codex Beta".into(),
                    harness: "codex".into(),
                    quota_status: "unavailable · HTTP 429 cooldown".into(),
                    quota_checked_at: now,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let _ = app.evaluate_celebrations();
        assert!(app.milestones_seeded);
        assert!(app.tray_pulse_until.is_none());

        // Trigger PhoenixRebirth + CooldownSteam + PersonalBest + IgnitionRelay while Level == Off.
        app.cached_live_burn = Some(600_000.0);
        if let Some(inv) = &mut app.crew_inventory {
            inv.accounts[0].limits = vec![make_limit(5.0)];
            inv.accounts[1].quota_status = "fresh".into();
            inv.accounts[1].limits = vec![make_limit(8.0)];
        }
        let _ = app.evaluate_celebrations();
        let _ = app.trigger_ignition_relay("Switched Claude Alpha -> Codex Beta");

        // Zero overlays AND zero tray pulses when Off, yet personal best record still persisted!
        assert!(!app.celebrations.is_active());
        assert!(app.tray_pulse_until.is_none());
        assert_eq!(app.milestone_records.best_tpm, 600_000.0);
    }

    #[test]
    fn pre_quota_inventory_loaded_does_not_seed_or_false_fire_on_initial_quotas() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Accounts;
        app.mode = RoutingMode::Crew;
        app.focused = true;
        app.motion = true;
        app.polling = false;
        app.inventory_polling = false;
        app.usage_polling = false;
        // Startup state: initial quotas have NOT arrived yet!
        app.quota_polling = false;
        app.quota_refresh_pending = [true, true];
        app.celebrations =
            celebrations::CelebrationState::new(Instant::now() - Duration::from_secs(10));
        let now = now_ms();

        // Step 1: Pre-quota InventoryLoaded arrives (unconfirmed limits, 0 reset credits).
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "claude:alpha".into(),
                id: "alpha".into(),
                label: "Claude Alpha".into(),
                harness: "claude".into(),
                quota_status: String::new(),
                ..Default::default()
            }],
            ..Default::default()
        });
        let _ = app.evaluate_celebrations();
        assert!(
            !app.milestones_seeded,
            "Pre-quota inventory must NOT set milestones_seeded"
        );
        assert!(
            !app.celebrations.is_settled(),
            "Pending initial quotas must keep celebration state unsettled"
        );
        assert!(!app.celebrations.is_active());

        // Step 2: Initial quotas arrive after >3s with healthy quota + 2 banked reset credits.
        app.quota_refresh_pending = [false, false];
        if let Some(inv) = &mut app.crew_inventory {
            inv.accounts[0].quota_status = "fresh".into();
            inv.accounts[0].quota_checked_at = now;
            inv.accounts[0].limits = vec![trogdor::usage::Limit {
                label: "5h".into(),
                used_pct: 12.0,
                reset_at: Some(now + 3_600_000),
                observed_at: now,
                local_budget: false,
                unconfirmed: false,
            }];
            inv.accounts[0].reset_credits = Some(trogdor::quota::ResetCredits {
                available_count: 2,
                items: vec![],
            });
        }
        let _ = app.evaluate_celebrations();
        assert!(app.milestones_seeded);
        assert!(app.celebrations.is_settled());
        assert!(
            !app.celebrations.is_active(),
            "Initial quota arrival must seed baseline without false-firing RunwayIgnition or ForgeGlint"
        );

        // Step 3: Subsequent real credit increase DOES fire ForgeGlint!
        if let Some(inv) = &mut app.crew_inventory {
            inv.accounts[0].reset_credits = Some(trogdor::quota::ResetCredits {
                available_count: 3,
                items: vec![],
            });
        }
        let _ = app.evaluate_celebrations();
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::ForgeGlint)
        );
    }

    #[test]
    fn thermal_convection_handoff_relay_and_unfocused_milestone_queue_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        let (mut app, _) = App::new(store, args);
        app.setup = None;
        app.page = Page::Usage;
        app.mode = RoutingMode::Crew;
        app.focused = true;
        app.motion = true;
        app.polling = false;
        app.inventory_polling = false;
        app.usage_polling = false;
        app.quota_polling = false;
        app.quota_refresh_pending = [false; 2];
        app.celebrations =
            celebrations::CelebrationState::new(Instant::now() - Duration::from_secs(10));
        let now = now_ms();
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "codex:alpha".into(),
                id: "alpha".into(),
                label: "Codex Alpha".into(),
                harness: "codex".into(),
                quota_status: "fresh".into(),
                quota_checked_at: now,
                limits: vec![trogdor::usage::Limit {
                    label: "5h".into(),
                    used_pct: 20.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            }],
            ..Default::default()
        });

        // 1. Seed at idle (0 tok/min) -> arms ThermalConvection & PlasmaOverdrive without firing.
        app.cached_live_burn = Some(0.0);
        let _ = app.evaluate_celebrations();
        assert!(app.milestones_seeded);
        assert!(app.convection_armed);
        assert!(app.plasma_armed);
        assert!(!app.celebrations.is_active());

        // 2. Burn surges to 140k tok/min -> fires ThermalConvection and disarms rising edge.
        app.cached_live_burn = Some(140_000.0);
        let _ = app.evaluate_celebrations();
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::ThermalConvection)
        );
        assert!(!app.convection_armed);
        app.celebrations.dismiss(Instant::now());

        // Sustained 150k does NOT re-arm; dropping to 50k re-arms ThermalConvection.
        app.cached_live_burn = Some(150_000.0);
        let _ = app.evaluate_celebrations();
        assert!(!app.convection_armed);
        assert!(!app.celebrations.is_active());
        app.cached_live_burn = Some(50_000.0);
        let _ = app.evaluate_celebrations();
        assert!(app.convection_armed);

        // 3. Unfocused milestone queues in pending_celebration (higher priority wins) and flushes on Focus!
        app.focused = false;
        let _ = app.trigger_ignition_relay("Switched Codex Alpha -> Codex Beta");
        assert!(!app.celebrations.is_active());
        assert_eq!(
            app.pending_celebration.as_ref().map(|(k, _, _)| *k),
            Some(celebrations::CelebrationKind::IgnitionRelay)
        );
        app.cached_live_burn = Some(300_000.0);
        let _ = app.evaluate_celebrations();
        // PersonalBest (priority 85) outranks IgnitionRelay (priority 60) and ThermalConvection (35).
        assert_eq!(app.milestone_records.best_tpm, 300_000.0);
        assert_eq!(
            app.pending_celebration.as_ref().map(|(k, _, _)| *k),
            Some(celebrations::CelebrationKind::PersonalBest)
        );
        let win_id = app.main_window;
        let _ = app.update(Message::Event(
            win_id,
            iced::Event::Window(iced::window::Event::Focused),
        ));
        assert!(app.pending_celebration.is_none());
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::PersonalBest)
        );
        app.celebrations.dismiss(Instant::now());

        // 4. One-Click Continue HandoffLaunched(TerminalLaunched) triggers IgnitionRelay!
        let handoff = trogdor::handoff::PreparedHandoff {
            token: "tok-test".into(),
            context_path: dir.path().join("context.md"),
            manifest_path: dir.path().join("manifest.json"),
            clipboard_text: "continue".into(),
            destination_harness: trogdor::harvest::Harness::Codex,
            destination_account_key: "codex:beta".into(),
            destination_label: "Codex Beta".into(),
            workspace: dir.path().to_path_buf(),
            created_at_ms: now,
        };
        let epoch = app.mode_epoch;
        let _ = app.update(Message::HandoffLaunched(
            epoch,
            Ok(trogdor::handoff::LaunchOutcome::TerminalLaunched {
                terminal: "Terminal".into(),
                handoff,
            }),
            None,
        ));
        assert_eq!(
            app.celebrations.active().map(|a| a.kind),
            Some(celebrations::CelebrationKind::IgnitionRelay)
        );
        // Live celebrations automatically log into milestone_records stats & history!
        assert!(app.milestone_records.total_celebrations_triggered >= 3);
        assert!(
            app.milestone_records
                .celebration_stats
                .get("convection")
                .is_some_and(|s| s.count == 1)
        );
        assert!(
            app.milestone_records
                .celebration_stats
                .get("personal-best")
                .is_some_and(|s| s.count == 1)
        );
        assert!(
            app.milestone_records
                .celebration_stats
                .get("relay")
                .is_some_and(|s| s.count >= 1)
        );
        assert!(
            app.milestone_records
                .celebration_history
                .iter()
                .any(|e| e.slug == "relay" && e.accounts_monitored == 1)
        );

        // Sync burn peaks from observed history & render all 3 Stats tabs without panic.
        if let Some(inv) = &mut app.crew_inventory {
            inv.metrics.tokens_1m = 410_000;
            inv.metrics.tokens_1h = 12_000_000;
            inv.metrics.daily_burn_365d = vec![50_000_000; 35];
        }
        assert!(app.sync_burn_peak_records());
        assert_eq!(app.milestone_records.peak_minute.tokens, 410_000);
        assert_eq!(app.milestone_records.peak_hour.tokens, 12_000_000);
        assert_eq!(app.milestone_records.peak_day.tokens, 50_000_000);
        assert_eq!(app.milestone_records.peak_week.tokens, 350_000_000);
        assert_eq!(app.milestone_records.peak_month.tokens, 1_500_000_000);
        assert_eq!(app.milestone_records.best_streak_days, 35);

        let c = appearance::colors(DesktopTheme::Graphite);
        for tab in [
            stats::StatsTab::Overview,
            stats::StatsTab::Celebrations,
            stats::StatsTab::History,
        ] {
            app.stats_tab = tab;
            let _ = app.stats_view(c);
        }
    }

    #[test]
    fn phase5_in_memory_paths_uuids_and_cached_os_home_avoid_render_syscalls() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let mut app = app(store);

        // F-52 desktop half: shim_home() uses cached_os_home / crew_candidate, never mutable BaseDirs/$HOME.
        let fake_os_home = dir.path().join("real-os-home");
        app.crew_candidate = None;
        app.cached_os_home = Some(fake_os_home.clone());
        assert_eq!(app.shim_home().as_deref(), Some(fake_os_home.as_path()));

        // F-37..F-40: pure in-memory path & Claude UUID matching works even on non-existent paths.
        assert!(trogdor::handoff::paths_match_in_memory(
            std::path::Path::new("/nonexistent/root/./alpha/../beta"),
            std::path::Path::new("/nonexistent/root/beta"),
        ));
        #[cfg(target_os = "macos")]
        assert!(trogdor::handoff::paths_match_in_memory(
            std::path::Path::new("/var/folders/ab/cd/T/.claude"),
            std::path::Path::new("/private/var/folders/ab/cd/T/.claude"),
        ));
        assert!(trogdor::handoff::cached_claude_uuids_match(
            Some("  uuid-shared "),
            Some("uuid-shared"),
        ));
        assert!(!trogdor::handoff::cached_claude_uuids_match(
            Some(""),
            Some("")
        ));
        assert!(!trogdor::handoff::cached_claude_uuids_match(None, None));

        // Untrusted user symlinks remain unresolved in precanonicalize_safe_path_blocking so
        // downstream mutation guards still detect and reject symlink escapes.
        #[cfg(unix)]
        {
            let target = dir.path().join("target-claude");
            std::fs::create_dir_all(&target).unwrap();
            let sym = dir.path().join("symlink-claude");
            std::os::unix::fs::symlink(&target, &sym).unwrap();
            let precanon = trogdor::handoff::precanonicalize_safe_path_blocking(&sym);
            assert!(
                std::fs::symlink_metadata(&precanon)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false),
                "precanonicalize_safe_path_blocking must preserve user symlink leaf for downstream rejection"
            );
        }

        // evaluate_alerts_with_cached_uuids suppresses duplicate-UUID Claude recommendations
        // purely from in-memory cached UUIDs without touching disk.
        let now = now_ms();
        let policy = Policy::default();
        let cands = vec![
            trogdor::handoff::CandidateAccount {
                account_key: "crew:claude:a".into(),
                account_id: "a".into(),
                harness: trogdor::harvest::Harness::Claude,
                label: "Claude A".into(),
                active: true,
                enabled: true,
                removed: false,
                cli_installed: true,
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 96.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 1_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                standalone_readiness: None,
                env_home: std::path::PathBuf::from("/nonexistent/claude-a"),
                config_root: std::path::PathBuf::from("/nonexistent/claude-a"),
            },
            trogdor::handoff::CandidateAccount {
                account_key: "crew:claude:b-same-uuid".into(),
                account_id: "b".into(),
                harness: trogdor::harvest::Harness::Claude,
                label: "Claude B (same login)".into(),
                active: false,
                enabled: true,
                removed: false,
                cli_installed: true,
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 10.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 1_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                standalone_readiness: None,
                env_home: std::path::PathBuf::from("/nonexistent/claude-b"),
                config_root: std::path::PathBuf::from("/nonexistent/claude-b"),
            },
            trogdor::handoff::CandidateAccount {
                account_key: "crew:claude:c-distinct".into(),
                account_id: "c".into(),
                harness: trogdor::harvest::Harness::Claude,
                label: "Claude C (distinct)".into(),
                active: false,
                enabled: true,
                removed: false,
                cli_installed: true,
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: 25.0,
                    reset_at: Some(now + 3_600_000),
                    observed_at: now - 1_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                standalone_readiness: None,
                env_home: std::path::PathBuf::from("/nonexistent/claude-c"),
                config_root: std::path::PathBuf::from("/nonexistent/claude-c"),
            },
        ];
        let uuids = vec![
            Some("uuid-1".to_string()),
            Some("uuid-1".to_string()),
            Some("uuid-2".to_string()),
        ];
        let alerts = trogdor::handoff::evaluate_alerts_with_cached_uuids(
            &cands, &uuids, &policy, None, None, now,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(
            alerts[0]
                .destination
                .as_ref()
                .map(|d| d.account_key.as_str()),
            Some("crew:claude:c-distinct"),
            "duplicate cached UUID must be excluded without reading .claude.json from disk"
        );
    }

    #[test]
    fn phase5_usage_snapshot_excludes_removed_dedupes_overlap_and_memoizes_arcs_and_chart_meta() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let mut app = app(store);
        let now = now_ms();

        let mk_metrics = |tok: u64, vel: f64| trogdor::analytics::Metrics {
            observed_at: now,
            tokens_1h: tok,
            tokens_24h: tok,
            tokens_7d: tok,
            velocity: vel,
            minute_burn: vec![tok / 60; 60],
            minute_burn_24h: vec![1; 1440],
            daily_burn: vec![tok / 7; 7],
            last_activity: Some(now - 500),
            ..Default::default()
        };

        let shared_claude_root = dir.path().join("shared-claude");
        let crew_codex_root = dir.path().join("crew-codex");
        let priv_codex_root = dir.path().join("priv-codex");

        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:main".into(),
                    id: "main".into(),
                    harness: "claude".into(),
                    label: "Claude Main".into(),
                    root: shared_claude_root.clone(),
                    account_uuid: Some("uuid-shared-1".into()),
                    metrics: mk_metrics(1_000, 100.0),
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "codex:crew-work".into(),
                    id: "crew-work".into(),
                    harness: "codex".into(),
                    label: "Codex Crew".into(),
                    root: crew_codex_root,
                    metrics: mk_metrics(600, 60.0),
                    ..Default::default()
                },
            ],
            providers: vec![
                trogdor::crew::ProviderUsage {
                    harness: "claude".into(),
                    accounts: 1,
                    metrics: mk_metrics(1_000, 100.0),
                    coverage: "Local session logs".into(),
                    ..Default::default()
                },
                trogdor::crew::ProviderUsage {
                    harness: "codex".into(),
                    accounts: 1,
                    metrics: mk_metrics(600, 60.0),
                    coverage: "Local session logs".into(),
                    ..Default::default()
                },
            ],
            metrics: mk_metrics(1_600, 160.0),
            ..Default::default()
        });

        // Private inventory contains:
        // (1) an overlapping Claude account (same UUID/root -> must NOT double-count 1_000 to 2_000), and
        // (2) a disjoint private Codex account (400 tokens).
        app.private_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:imported-alias".into(),
                    id: "imported-alias".into(),
                    harness: "claude".into(),
                    label: "Claude Alias".into(),
                    root: dir.path().join("other-claude-dir-same-uuid"),
                    account_uuid: Some("uuid-shared-1".into()),
                    metrics: mk_metrics(1_000, 100.0),
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "codex:priv-work".into(),
                    id: "priv-work".into(),
                    harness: "codex".into(),
                    label: "Codex Private".into(),
                    root: priv_codex_root,
                    metrics: mk_metrics(400, 40.0),
                    ..Default::default()
                },
            ],
            providers: vec![
                trogdor::crew::ProviderUsage {
                    harness: "claude".into(),
                    accounts: 1,
                    metrics: mk_metrics(1_000, 100.0),
                    coverage: "Private profile logs".into(),
                    ..Default::default()
                },
                trogdor::crew::ProviderUsage {
                    harness: "codex".into(),
                    accounts: 1,
                    metrics: mk_metrics(400, 40.0),
                    coverage: "Private profile logs".into(),
                    ..Default::default()
                },
            ],
            metrics: mk_metrics(1_400, 140.0),
            ..Default::default()
        });

        // 1. Overlapping Claude provenance is deduplicated (1_000, NOT 2_000); disjoint Codex sums (600 + 400 = 1_000).
        let arc1 = app.usage_snapshot_arc().expect("merged snapshot");
        let claude_p = arc1
            .providers
            .iter()
            .find(|p| p.harness == "claude")
            .unwrap();
        let codex_p = arc1
            .providers
            .iter()
            .find(|p| p.harness == "codex")
            .unwrap();
        assert_eq!(claude_p.accounts, 1);
        assert_eq!(claude_p.metrics.tokens_24h, 1_000);
        assert_eq!(codex_p.accounts, 2);
        assert_eq!(codex_p.metrics.tokens_24h, 1_000);
        assert_eq!(arc1.metrics.tokens_24h, 2_000);

        // 2. Memoization: repeated render-frame calls return the exact same Arc without rebuilding.
        let arc2 = app.usage_snapshot_arc().expect("cached snapshot");
        assert!(std::sync::Arc::ptr_eq(&arc1, &arc2));
        assert_eq!(app.usage_memo.lock().unwrap().snapshot_builds, 1);

        let meta_24h_a = app.cached_timeframe_chart_meta(
            trogdor::analytics::Timeframe::Hours24,
            &arc1.metrics,
            1440,
            now,
            trogdor::model::UsageSeriesMode::Actual,
        );
        let meta_24h_b = app.cached_timeframe_chart_meta(
            trogdor::analytics::Timeframe::Hours24,
            &arc1.metrics,
            1440,
            now,
            trogdor::model::UsageSeriesMode::Actual,
        );
        assert!(std::sync::Arc::ptr_eq(&meta_24h_a, &meta_24h_b));
        assert_eq!(meta_24h_a.labels.len(), 1440);
        assert_eq!(app.usage_memo.lock().unwrap().chart_meta_builds, 1);

        // 3. Removing `crew:codex:crew-work` immediately invalidates the cache and removes its 600 tokens
        //    and account count from BOTH `codex` ProviderUsage and fleet `metrics` (F-02)!
        app.removed_accounts.insert("crew:codex:crew-work".into());
        let arc3 = app.usage_snapshot_arc().expect("post-removal snapshot");
        assert!(!std::sync::Arc::ptr_eq(&arc1, &arc3));
        let codex_after = arc3
            .providers
            .iter()
            .find(|p| p.harness == "codex")
            .unwrap();
        assert_eq!(codex_after.accounts, 1);
        assert_eq!(codex_after.metrics.tokens_24h, 400);
        assert_eq!(arc3.metrics.tokens_24h, 1_400);

        // Removing all remaining accounts yields 0 providers and 0 fleet tokens (zero leakage!).
        app.removed_accounts.insert("crew:claude:main".into());
        app.removed_accounts
            .insert("private:claude:imported-alias".into());
        app.removed_accounts
            .insert("private:codex:priv-work".into());
        let arc4 = app.usage_snapshot_arc().expect("all-removed snapshot");
        assert!(arc4.accounts.is_empty());
        assert!(arc4.providers.is_empty());
        assert_eq!(arc4.metrics.tokens_24h, 0);
        assert_eq!(arc4.metrics.velocity, 0.0);
    }

    #[test]
    fn phase5_twenty_account_scale_maestro_switch_drawer_and_menu_resets_kpis() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let mut app = app(store);
        let now = now_ms();

        // Build 20 Claude accounts:
        // - Index 0: bound active exhausted account (99% used)
        // - Indices 1..=5: exhausted/unverified/stale accounts that previously clogged the unsorted 4-item cap
        // - Indices 6..=19: 14 healthy fresh standby accounts with varying used_pct (lowest at index 19: 3% used!)
        //   and accounts 13..=19 holding imminent resets (<= 12h) + banked reset credits!
        let mut accounts = Vec::with_capacity(20);
        for i in 0..20usize {
            let (used_pct, obs_at, unconfirmed, health, reset_offset_ms, credits) = if i == 0 {
                (
                    99.0,
                    now - 1_000,
                    false,
                    "quota_exhausted",
                    48 * 3_600_000,
                    0,
                )
            } else if i <= 3 {
                (97.0, now - 1_000, false, "healthy", 48 * 3_600_000, 0)
            } else if i == 4 {
                (50.0, 0, true, "healthy", 48 * 3_600_000, 0)
            } else if i == 5 {
                (40.0, now - 7_200_000, false, "healthy", 48 * 3_600_000, 0)
            } else {
                // Healthy fresh standby accounts: index 19 has 3% used, index 6 has 68% used.
                // Give indices 6..=12 distant resets (36h) and indices 13..=19 distant-sorted or late-ranked
                // banked credits / imminent resets to test full-fleet KPI aggregation!
                let pct = 3.0 + ((19 - i) as f64) * 5.0;
                let reset_off = if i >= 13 {
                    // Make all 20-account imminent/credit items extend past rank 12:
                    // give indices 1..=12 a 2h reset and indices 13..=19 a 6h reset (still <= 12h imminent!) + 2 credits each!
                    6 * 3_600_000
                } else {
                    36 * 3_600_000
                };
                let cred = if i >= 13 { 2 } else { 0 };
                (pct, now - 1_000, false, "healthy", reset_off, cred)
            };
            // Ensure indices 1..=12 sort BEFORE indices 13..=19 in menu_resets_summary (so 13..=19 sit at ranks 13..=19!)
            let effective_reset_off = if (1..=12).contains(&i) {
                2 * 3_600_000 + (i as i64) * 1_000
            } else {
                reset_offset_ms + (i as i64) * 1_000
            };
            accounts.push(trogdor::crew::Account {
                key: format!("claude:slot-{i:02}"),
                id: format!("slot-{i:02}"),
                harness: "claude".into(),
                label: format!("Claude Slot {i:02}"),
                root: dir.path().join(format!("claude-slot-{i:02}")),
                health: health.into(),
                quota_status: if unconfirmed { "unknown" } else { "fresh" }.into(),
                quota_checked_at: obs_at,
                account_uuid: Some(format!("uuid-slot-{i:02}")),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly · All models".into(),
                    used_pct,
                    reset_at: Some(now + effective_reset_off),
                    observed_at: obs_at,
                    local_budget: false,
                    unconfirmed,
                }],
                reset_credits: (credits > 0).then(|| trogdor::quota::ResetCredits {
                    available_count: credits,
                    items: vec![],
                }),
                ..Default::default()
            });
        }

        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts,
            ..Default::default()
        });

        // F-01: Verify rank_same_provider_switch_candidates sorts healthiest lowest-used_pct first
        // and keeps ALL 19 non-bound candidates reachable (no 4-account truncation!).
        let indexed = app.collect_local_accounts_indexed();
        let bound = Some((indexed[0].0.as_str(), indexed[0].1));
        let ranked = maestro_view::rank_same_provider_switch_candidates(
            trogdor::shim::ShimTool::Claude,
            bound,
            &indexed,
            90.0,
            now,
        );
        assert_eq!(
            ranked.len(),
            19,
            "all 19 non-bound candidates must remain reachable"
        );
        assert_eq!(
            ranked[0].0, "crew:claude:slot-19",
            "freshest lowest-used account at index 19 (3% used) must rank #1"
        );
        assert_eq!(ranked[1].0, "crew:claude:slot-18");
        // Exhausted 97%-used accounts (slots 01..=03) sort after all healthy standby/stale/unconfirmed candidates.
        assert!(ranked[16..].iter().all(|(k, _)| {
            *k == "crew:claude:slot-01"
                || *k == "crew:claude:slot-02"
                || *k == "crew:claude:slot-03"
        }));

        // Render Maestro view with the 20-account switch drawer open to prove clean widget tree building.
        let (mut fleet, history) = maestro_view::demo_maestro_fleet(now);
        fleet.agents[0].shim_tool = Some(trogdor::shim::ShimTool::Claude);
        fleet.agents[0].bound_account_key = Some("crew:claude:slot-00".into());
        let open_id = fleet.agents[0].id.clone();
        app.maestro_fleet = Some(fleet);
        app.maestro_switch_history = history;
        app.maestro_switch_picker_agent = Some(open_id);
        app.page = Page::Maestro;
        let _ = app.window_view(app.main_window);

        // F-19 & F-67: menu_dashboard() at 20-account scale counts imminent resets and banked credits
        // across ALL 20 accounts (slots 1..=12 + slots 13..=19 = 19 imminent; slots 13..=19 * 2 = 14 credits)
        // even though `personal` slices to 12 display cards, and `menu_tick_dirty_key` stays stable when unchanged.
        let dash = app.menu_dashboard();
        assert_eq!(dash.resets.total_accounts, 20);
        assert_eq!(dash.resets.personal.len(), 12);
        assert_eq!(
            dash.resets.imminent_count, 19,
            "imminent_count must include accounts ranked 13..=19"
        );
        assert_eq!(
            dash.resets.banked_credits, 14,
            "banked_credits must include credits on accounts ranked 13..=19"
        );

        let key_a = app.menu_tick_dirty_key(now);
        let key_b = app.menu_tick_dirty_key(now + 500);
        assert_eq!(
            key_a, key_b,
            "unchanged state within 30s bucket must skip menu rebuild"
        );
        app.status_bar_view = trogdor::model::StatusBarView::Resets;
        let key_c = app.menu_tick_dirty_key(now + 500);
        assert_ne!(
            key_a, key_c,
            "view change must invalidate menu_tick dirty key"
        );
    }

    #[test]
    fn phase5_stale_usage_telemetry_queues_pending_drain_instead_of_immediate_flip() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root_a = base.join(".claude");
        let root_b = base.join(".claude-standby");
        std::fs::create_dir_all(&root_a).unwrap();
        std::fs::create_dir_all(&root_b).unwrap();

        let store = Store::open(base.join("data")).unwrap();
        let _ = trogdor::setup_wizard::mark_completed(&store, 4, false, false);
        let mut app = app(store);
        app.args.capture = None;
        app.args.demo = false;
        app.mode = RoutingMode::Standalone;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            base.clone(),
            base.join(".config/crew"),
        ));
        app.shim_status = Some(trogdor::shim::inspect_status(
            &base.join("data"),
            &base,
            None,
        ));

        let now = now_ms();
        // Quota windows are fresh & confirmed (98% used -> 10% used),
        // BUT usage metrics (`metrics.observed_at = 0`, `velocity = 0.0`) are STALE!
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: 0,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:local".into(),
                    id: "local".into(),
                    label: "Claude Local".into(),
                    harness: "claude".into(),
                    root: root_a,
                    health: "healthy".into(),
                    active: true,
                    account_uuid: Some("uuid-local".into()),
                    metrics: trogdor::analytics::Metrics::default(), // observed_at == 0 (stale!)
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly".into(),
                        used_pct: 98.0,
                        reset_at: Some(now + 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "claude:standby".into(),
                    id: "standby".into(),
                    label: "Claude Standby".into(),
                    harness: "claude".into(),
                    root: root_b,
                    health: "healthy".into(),
                    active: false,
                    account_uuid: Some("uuid-standby".into()),
                    metrics: trogdor::analytics::Metrics::default(),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly".into(),
                        used_pct: 10.0,
                        reset_at: Some(now + 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });

        let task = app.evaluate_auto_handoffs();
        assert_eq!(
            task.units(),
            0,
            "stale usage telemetry (!snapshot_fresh) must NOT commit active-defaults.json immediately"
        );
        assert!(
            !app.shim_busy,
            "commit_shim_default must not run when usage telemetry is stale"
        );
        let drain = app
            .pending_drains
            .get(&trogdor::shim::ShimTool::Claude)
            .expect("stale usage telemetry must queue a fail-closed PendingDrain");
        assert_eq!(drain.target.account_key, "crew:claude:standby");
    }

    #[test]
    fn phase5_maestro_switches_respect_crew_mode_host_mutation_busy_routing_transition_and_demo() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let claude_a = home.join(".claude");
        let claude_b = home.join(".claude-b");
        std::fs::create_dir_all(&claude_a).unwrap();
        std::fs::create_dir_all(&claude_b).unwrap();

        let store = Store::open(dir.path().join("data")).unwrap();
        let now = now_ms();
        let mut app = app(store);
        app.args.capture = None;
        app.args.demo = false;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        app.maestro_status = Some(App::capture_maestro_fixture(Some(
            CaptureMaestro::Connected,
        )));
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                trogdor::crew::Account {
                    key: "claude:local".into(),
                    id: "local".into(),
                    harness: "claude".into(),
                    label: "Claude Local".into(),
                    root: claude_a.clone(),
                    health: "healthy".into(),
                    account_uuid: Some("uuid-a".into()),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly".into(),
                        used_pct: 97.0,
                        reset_at: Some(now + 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
                trogdor::crew::Account {
                    key: "claude:backup".into(),
                    id: "backup".into(),
                    harness: "claude".into(),
                    label: "Claude Backup".into(),
                    root: claude_b.clone(),
                    health: "healthy".into(),
                    account_uuid: Some("uuid-b".into()),
                    limits: vec![trogdor::usage::Limit {
                        label: "Weekly".into(),
                        used_pct: 8.0,
                        reset_at: Some(now + 3_600_000),
                        observed_at: now - 1_000,
                        local_budget: false,
                        unconfirmed: false,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let (mut fleet, _) = maestro_view::demo_maestro_fleet(now);
        fleet.agents.truncate(1);
        fleet.agents[0].id = "agent-1".into();
        fleet.agents[0].busy = false;
        fleet.agents[0].remote = false;
        fleet.agents[0].auto_switch = true;
        fleet.agents[0].shim_tool = Some(trogdor::shim::ShimTool::Claude);
        fleet.agents[0].bound_account_key = Some("crew:claude:local".into());
        app.maestro_fleet = Some(fleet);

        let manual_sw = trogdor::maestro::PendingMaestroSwitch {
            agent_id: "agent-1".into(),
            agent_name: "Agent 1".into(),
            from_tool: trogdor::shim::ShimTool::Claude,
            from_account_label: "Claude Local".into(),
            kind: trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount {
                target: trogdor::shim::ToolDefault {
                    account_key: "crew:claude:backup".into(),
                    label: "Claude Backup".into(),
                    env_home: claude_b.clone(),
                    config_root: claude_b,
                    set_at_ms: now,
                },
            },
            reason: "Manual switch".into(),
            queued_at_ms: now,
            auto_triggered: false,
        };

        // 1. Blocked in Crew mode
        app.mode = RoutingMode::Crew;
        app.crew_locations = app.crew_candidate.clone();
        assert_eq!(app.evaluate_maestro_switches().units(), 0);
        assert!(app.maestro_pending_switches.is_empty());
        assert_eq!(
            app.update(Message::Maestro(
                maestro_view::MaestroAction::QueueOrApplySwitch(manual_sw.clone())
            ))
            .units(),
            0
        );
        assert!(app.maestro_pending_switches.is_empty());

        // 2. Blocked when host_mutation_busy() is true (e.g. uninstall_busy)
        app.mode = RoutingMode::Standalone;
        app.crew_locations = None;
        app.uninstall_busy = true;
        assert_eq!(app.evaluate_maestro_switches().units(), 0);
        assert_eq!(
            app.update(Message::Maestro(
                maestro_view::MaestroAction::ToggleAgentAutoSwitch("agent-1".into(), false)
            ))
            .units(),
            0
        );
        assert!(app.maestro_fleet.as_ref().unwrap().agents[0].auto_switch);
        app.uninstall_busy = false;

        // 3. Blocked during routing_target transition
        app.routing_target = Some(RoutingMode::Crew);
        assert_eq!(app.evaluate_maestro_switches().units(), 0);
        assert_eq!(
            app.update(Message::Maestro(
                maestro_view::MaestroAction::QueueOrApplySwitch(manual_sw.clone())
            ))
            .units(),
            0
        );
        assert!(app.maestro_pending_switches.is_empty());
        app.routing_target = None;

        // 4. Blocked in demo mode
        app.args.demo = true;
        assert_eq!(
            app.update(Message::Maestro(
                maestro_view::MaestroAction::ClearAgentRoute("agent-1".into())
            ))
            .units(),
            0
        );
    }

    #[test]
    fn phase5_scoped_monotonic_merge_quotas_and_action_pending_demo_reset_tracker_guards() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("store")).unwrap();
        let mut app = app(store);
        let now = 1_800_000_000_000_i64;

        let root_a = dir.path().join("a");
        let root_b = dir.path().join("b");
        let mk_acc =
            |key: &str, root: &std::path::Path, pct: f64, checked_at: i64| trogdor::crew::Account {
                key: key.into(),
                id: key.into(),
                harness: "claude".into(),
                root: root.to_path_buf(),
                vendor_source: trogdor::quota::SOURCE.into(),
                quota_status: "fresh".into(),
                quota_checked_at: checked_at,
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly".into(),
                    used_pct: pct,
                    reset_at: Some(now + 3_600_000),
                    observed_at: checked_at,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            };

        // Current inventory has claude:a at t=100 (50%) and claude:b updated concurrently at t=200 (15%).
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                mk_acc("claude:a", &root_a, 50.0, 100),
                mk_acc("claude:b", &root_b, 15.0, 200),
            ],
            ..Default::default()
        });

        // Single-account refresh scoped ONLY to `claude:a` (t=250, 55%) carries a stale pre-flight clone of `claude:b` (t=90, 88%).
        let preflight_scoped_result = trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                mk_acc("claude:a", &root_a, 55.0, 250),
                mk_acc("claude:b", &root_b, 88.0, 90),
            ],
            ..Default::default()
        };
        let only_a_scope = accounts::QuotaRefreshScope::Keys(std::collections::BTreeSet::from([
            "claude:a".to_string(),
        ]));
        let _ = app.update(Message::QuotasLoaded(
            true,
            Ok(preflight_scoped_result),
            None,
            only_a_scope,
        ));
        let inv = app.crew_inventory.as_ref().unwrap();
        assert_eq!(inv.accounts[0].limits[0].used_pct, 55.0);
        assert_eq!(inv.accounts[0].quota_checked_at, 250);
        assert_eq!(
            inv.accounts[1].limits[0].used_pct, 15.0,
            "scoped refresh for claude:a must never clobber sibling claude:b"
        );
        assert_eq!(inv.accounts[1].quota_checked_at, 200);

        // Even under QuotaRefreshScope::All, an older quota_checked_at / observed_at must NOT regress newer data.
        let stale_all = trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![
                mk_acc("claude:a", &root_a, 12.0, 180), // 180 < 250 -> rejected!
                mk_acc("claude:b", &root_b, 22.0, 260), // 260 > 200 -> accepted!
            ],
            ..Default::default()
        };
        let _ = app.update(Message::QuotasLoaded(
            true,
            Ok(stale_all),
            None,
            accounts::QuotaRefreshScope::All,
        ));
        let inv2 = app.crew_inventory.as_ref().unwrap();
        assert_eq!(inv2.accounts[0].limits[0].used_pct, 55.0);
        assert_eq!(inv2.accounts[0].quota_checked_at, 250);
        assert_eq!(inv2.accounts[1].limits[0].used_pct, 22.0);
        assert_eq!(inv2.accounts[1].quota_checked_at, 260);

        // F-54: While an action is busy with Pending::Save, clicking SaveBudget / ChatRecover / ChatApprove
        // MUST NOT overwrite self.pending!
        app.busy = true;
        app.pending = Some(Pending::Save);
        app.budget_edit = Some(("acc-1".into(), "50000".into()));
        let _ = app.update(Message::SaveBudget);
        assert!(matches!(app.pending, Some(Pending::Save)));
        let _ = app.update(Message::ChatRecover);
        assert!(matches!(app.pending, Some(Pending::Save)));
        let _ = app.update(Message::ChatApprove);
        assert!(matches!(app.pending, Some(Pending::Save)));

        // F-85 desktop half: App::action rejects mutations in demo mode without setting busy or pending.
        app.busy = false;
        app.pending = None;
        app.args.demo = true;
        let policy_before = app.store.policy().unwrap();
        let demo_task = app.update(Message::Save);
        assert_eq!(demo_task.units(), 0);
        assert!(!app.busy);
        assert!(app.pending.is_none());
        assert!(
            app.error
                .as_deref()
                .is_some_and(|e| e.contains("Demo mode is read-only"))
        );
        assert_eq!(app.store.policy().unwrap(), policy_before);

        // F-54: ResetTrackersLoaded rejects invalid cache payloads (e.g. negative fetched_at_ms).
        app.args.demo = false;
        let valid_before = app.reset_tracker_cache.clone();
        let invalid_cache = trogdor::resets::ResetTrackerCache {
            fetched_at_ms: -1, // fails validate()!
            source_errors: vec!["corrupted payload".into()],
            ..Default::default()
        };
        let _ = app.update(Message::ResetTrackersLoaded(invalid_cache));
        assert_eq!(app.reset_tracker_cache, valid_before);
    }

    #[test]
    fn stale_sqlite_observation_does_not_block_auto_switch_when_private_direct_quota_is_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let codex_local_root = home.join(".codex");
        std::fs::create_dir_all(&codex_local_root).unwrap();

        let store = Store::open(dir.path().join("data")).unwrap();
        store.add(Provider::Codex, "codex-fyc-200", None).unwrap();
        let codex_fyc_root = store.root.join("profiles/codex-fyc-200");
        let now = now_ms();

        // Simulate a 3-day-old SQLite `observations` row at 100% (making standalone `readiness`
        // return `Readiness::Limited`), as happens if the embedded monitor stopped earlier.
        store
            .observe(
                "codex-fyc-200",
                &Observation {
                    observed_at_ms: now - 3 * 86_400_000,
                    source: "provider_rate_limits".into(),
                    windows: vec![QuotaWindow {
                        key: "weekly".into(),
                        label: "Weekly allowance".into(),
                        used_pct: 100.0,
                        resets_at_ms: Some(now - 3_600_000),
                    }],
                    usage_complete: false,
                    quota_complete: true,
                    tokens_24h: 0,
                    tokens_per_minute: 0.0,
                    note: None,
                },
            )
            .unwrap();

        let mut app = app(store.clone());
        app.args.capture = None;
        app.args.demo = false;
        app.cli_installed = [true; 4];
        app.crew_candidate = Some(trogdor::crew::Locations::new(
            home.clone(),
            home.join(".config/crew"),
        ));
        app.snapshot = Some(store.snapshot(now).unwrap());
        assert_eq!(
            app.snapshot.as_ref().unwrap().accounts[0].readiness,
            Readiness::Limited
        );

        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "codex:codex-local".into(),
                id: "codex-local".into(),
                harness: "codex".into(),
                label: "OpenAI Codex — Local CLI".into(),
                root: codex_local_root.clone(),
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly allowance".into(),
                    used_pct: 100.0,
                    reset_at: Some(now + 48 * 3_600_000),
                    observed_at: now - 5_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
        app.private_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "codex:codex-fyc-200".into(),
                id: "codex-fyc-200".into(),
                harness: "codex".into(),
                label: "codex-fyc-200".into(),
                root: codex_fyc_root.clone(),
                health: "healthy".into(),
                limits: vec![trogdor::usage::Limit {
                    label: "Weekly allowance".into(),
                    used_pct: 0.0,
                    reset_at: Some(now + 7 * 86_400_000),
                    observed_at: now - 5_000,
                    local_budget: false,
                    unconfirmed: false,
                }],
                ..Default::default()
            }],
            ..Default::default()
        });
        app.maestro_status = Some(App::capture_maestro_fixture(Some(
            CaptureMaestro::Connected,
        )));
        app.maestro_fleet = Some(trogdor::maestro::MaestroFleetSnapshot {
            captured_at_ms: now,
            maestro_installed: true,
            maestro_running: true,
            total_configured: 1,
            running_count: 1,
            active_recent_count: 1,
            agents: vec![trogdor::maestro::MaestroAgentInfo {
                id: "agent-codex-1".into(),
                name: "Codex Agent".into(),
                tool_type: "codex".into(),
                shim_tool: Some(trogdor::shim::ShimTool::Codex),
                cwd: home.display().to_string(),
                group_id: None,
                group_name: None,
                group_emoji: None,
                bookmarked: false,
                remote: false,
                busy: true,
                in_flight_pid: Some(42424),
                open_tabs: 1,
                active_tab_title: None,
                last_activity_at_ms: Some(now),
                route_source: trogdor::maestro::MaestroRouteSource::PinnedAgent,
                bound_account_key: Some("crew:codex:codex-local".into()),
                bound_account_label: Some("OpenAI Codex — Local CLI".into()),
                bound_config_root: Some(codex_local_root),
                auto_switch: true,
                shim_turns: 5,
                stats: Default::default(),
            }],
            warnings: Vec::new(),
        });

        // 1. Fresh confirmed direct quota overrides the 3-day-old SQLite `observations` row.
        let cands = app.handoff_candidates();
        let fyc = cands
            .iter()
            .find(|c| c.account_key == "private:codex:codex-fyc-200")
            .unwrap();
        assert!(fyc.is_verified_ready(&app.policy, now));
        let _ = app.evaluate_maestro_switches();
        assert!(matches!(
            app.maestro_pending_switches
                .get("agent-codex-1")
                .map(|p| &p.kind),
            Some(trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount { target })
                if target.account_key == "private:codex:codex-fyc-200"
        ));

        // 2. Fail-closed: unconfirmed direct quota must NOT override stale SQLite readiness.
        app.maestro_pending_switches.clear();
        app.private_inventory.as_mut().unwrap().accounts[0].limits[0].unconfirmed = true;
        assert!(
            !app.handoff_candidates()
                .iter()
                .find(|c| c.account_key == "private:codex:codex-fyc-200")
                .unwrap()
                .is_verified_ready(&app.policy, now)
        );
        let _ = app.evaluate_maestro_switches();
        assert!(app.maestro_pending_switches.is_empty());

        // 3. Fail-closed: stale direct quota (> stale_after_secs) must NEVER authorize routing.
        app.private_inventory.as_mut().unwrap().accounts[0].limits[0].unconfirmed = false;
        app.private_inventory.as_mut().unwrap().accounts[0].limits[0].observed_at = now - 3_600_000;
        assert!(
            !app.handoff_candidates()
                .iter()
                .find(|c| c.account_key == "private:codex:codex-fyc-200")
                .unwrap()
                .is_verified_ready(&app.policy, now)
        );

        // 4. Fail-closed: disabled account in SQLite stays blocked even with fresh 0% direct quota.
        app.private_inventory.as_mut().unwrap().accounts[0].limits[0].observed_at = now - 2_000;
        store.set_enabled("codex-fyc-200", false).unwrap();
        app.snapshot = Some(store.snapshot(now).unwrap());
        assert!(
            !app.handoff_candidates()
                .iter()
                .find(|c| c.account_key == "private:codex:codex-fyc-200")
                .unwrap()
                .is_verified_ready(&app.policy, now)
        );
    }
}
