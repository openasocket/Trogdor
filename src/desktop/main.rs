#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod appearance;
mod flame;
mod icon;
mod layout;
mod monitoring;
mod music;
mod settings;
mod setup;
mod views;
use clap::Parser;
use iced::{Element, Subscription, Task, widget::text_editor};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use trogdor::{conversation, model::*, now_ms, profiles, service, store::Store};

#[derive(Parser, Clone)]
#[command(version, about = "Trogdor account control")]
struct Args {
    #[command(subcommand)]
    command: Option<trogdor::cli::Commands>,
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Explicitly manage private Trogdor accounts even if Crew is installed.
    #[arg(long, conflicts_with = "crew_dir")]
    standalone: bool,
    /// Observe this Crew configuration directory (without importing credentials).
    #[arg(long)]
    crew_dir: Option<PathBuf>,
    #[arg(long, hide = true, requires = "capture")]
    capture_home: Option<PathBuf>,
    /// Show sample accounts in a separate, empty data directory.
    #[arg(long, requires = "data_dir")]
    demo: bool,
    /// Render a hidden window to PNG, then exit (no provider calls).
    #[arg(long, requires = "data_dir")]
    capture: Option<PathBuf>,
    #[arg(long, requires = "capture", hide = true)]
    capture_view: Option<CaptureView>,
    #[arg(long, value_enum)]
    theme: Option<DesktopTheme>,
    #[arg(long, requires = "capture", default_value_t = 1100, value_parser = clap::value_parser!(u16).range(980..=3840))]
    capture_width: u16,
    #[arg(long, requires = "capture", default_value_t = 720, value_parser = clap::value_parser!(u16).range(640..=2160))]
    capture_height: u16,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CaptureView {
    Settings,
    Usage,
    Dashboard,
    Inspector,
    BudgetEditor,
    Discover,
    Policy,
    Activity,
    Accounts,
    Routing,
    Conversation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Settings,
    Usage,
    Accounts,
    Conversation,
    Routing,
    Activity,
}
#[derive(Debug, Clone)]
enum Message {
    MusicEnabled(bool),
    MusicTrack(MusicTrack),
    MusicVolume(u8),
    CrewLoaded(Result<trogdor::crew::Snapshot, String>),
    StandaloneUsage(Result<trogdor::crew::Snapshot, String>),
    MonitorReady(Result<(), String>),
    UsageProvider(String),
    UsageAccount(String),
    UsageDetail(monitoring::Detail),
    LimitsPage(usize),
    Navigate(Page),
    Appearance(DesktopTheme),
    AppearanceSaved(Result<(), String>),
    AccountsPage(usize),
    EventsPage(usize),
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
    Poll,
    Frame,
    Icon,
    Loaded(Result<Snapshot, String>),
    Finished(Result<String, String>),
    AddForm,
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
    Login(String),
    Launch(String),
    Motion(bool),
    Event(iced::Event),
    Capture,
    LayoutChecked(Result<(), String>),
    Captured(iced::window::Screenshot),
}
struct App {
    music: MusicPreferences,
    player: Option<music::Player>,
    crew_locations: Option<trogdor::crew::Locations>,
    crew_observer: std::sync::Arc<std::sync::Mutex<trogdor::crew::Observer>>,
    crew_snapshot: Option<trogdor::crew::Snapshot>,
    usage_polling: bool,
    embedded: Option<service::Embedded>,
    usage_provider: String,
    usage_account: String,
    usage_detail: monitoring::Detail,
    dock_heat: Option<u8>,
    limits_page: usize,
    page: Page,
    theme: DesktopTheme,
    preferences_saving: bool,
    preferences_dirty: bool,
    account_page: usize,
    event_page: usize,
    account_filter: String,
    inspected: Option<String>,
    budget_edit: Option<(String, String)>,
    setup: Option<setup::Setup>,
    setup_checked: bool,
    wordmark: iced::widget::image::Handle,
    chat_id: String,
    chat_workspace: String,
    chat_provider: Provider,
    chat_request: text_editor::Content,
    chat_saved: Option<conversation::Conversation>,
    chat_review: bool,
    chat_turn_page: usize,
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
}
fn main() -> anyhow::Result<()> {
    let mut args = Args::parse();
    if let Some(command) = args.command.take() {
        let rt = tokio::runtime::Runtime::new()?;
        let code = rt.block_on(trogdor::cli::run(trogdor::cli::Cli {
            data_dir: args.data_dir,
            standalone: args.standalone,
            command,
        }));
        std::process::exit(if code == std::process::ExitCode::SUCCESS {
            0
        } else {
            1
        });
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
        Some(service::desktop_lock(&store)?)
    };
    #[cfg(target_os = "macos")]
    if hidden {
        icon::prepare_capture();
    }
    let size = if hidden {
        iced::Size::new(args.capture_width as f32, args.capture_height as f32)
    } else {
        iced::Size::new(1100., 720.)
    };
    iced::application(
        move || App::new(store.clone(), args.clone()),
        App::update,
        App::view,
    )
    .title("Trogdor · Account control")
    .settings(iced::Settings {
        default_text_size: 14.into(),
        ..Default::default()
    })
    .theme(|app: &App| appearance::theme(app.theme))
    .subscription(App::subscription)
    .window(iced::window::Settings {
        size,
        min_size: Some(iced::Size::new(980., 640.)),
        visible: !hidden,
        icon: iced::window::icon::from_rgba(icon::pixels(0., 0.), 128, 128).ok(),
        ..Default::default()
    })
    .run()?;
    Ok(())
}
impl App {
    fn new(store: Store, args: Args) -> (Self, Task<Message>) {
        let capture = args.capture.is_some();
        let (preferences, preference_error) = match store.desktop_preferences() {
            Ok(p) => (p, None),
            Err(_) => (
                DesktopPreferences::default(),
                Some(
                    "Appearance could not be loaded. Choose a theme to save fresh preferences."
                        .into(),
                ),
            ),
        };
        let crew_locations = if !args.demo && !args.standalone {
            trogdor::crew::Locations::system().ok().and_then(|mut l| {
                if let Some(config) = &args.crew_dir {
                    l = trogdor::crew::Locations::new(l.home, config.clone());
                }
                (args.crew_dir.is_some() || l.detected()).then_some(l)
            })
        } else {
            None
        };
        let crew_locations = if let Some(home) = &args.capture_home {
            Some(trogdor::crew::Locations::new(
                home.clone(),
                args.crew_dir
                    .clone()
                    .unwrap_or_else(|| home.join(".config/crew")),
            ))
        } else {
            crew_locations
        };
        let embedded = None;
        let mut app = Self {
            music: preferences.music,
            player: if capture {
                None
            } else {
                music::Player::new().ok()
            },
            crew_locations,
            crew_observer: Default::default(),
            crew_snapshot: None,
            usage_polling: false,
            embedded,
            usage_provider: "All providers".into(),
            usage_account: "All accounts".into(),
            usage_detail: monitoring::Detail::Usage,
            dock_heat: None,
            limits_page: 0,
            page: Page::Accounts,
            theme: args.theme.unwrap_or(preferences.theme),
            preferences_saving: false,
            preferences_dirty: false,
            account_page: 0,
            event_page: 0,
            account_filter: String::new(),
            inspected: None,
            budget_edit: None,
            setup: None,
            setup_checked: false,
            wordmark: icon::mark(),
            chat_provider: Provider::Codex,
            chat_id: "work".into(),
            chat_workspace: std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            chat_request: text_editor::Content::new(),
            chat_saved: None,
            chat_review: false,
            chat_turn_page: 0,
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
        if app.crew_locations.is_some() {
            app.page = Page::Usage;
        }
        if let Some(player) = &app.player {
            player.update(app.music);
        }
        let load = app.load();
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
        (app, Task::batch([load, capture, monitor]))
    }
    fn load(&mut self) -> Task<Message> {
        if self.polling {
            return Task::none();
        }
        self.polling = true;
        if let Some(locations) = self.crew_locations.clone() {
            let observer = self.crew_observer.clone();
            return Task::perform(
                async move {
                    tokio::task::spawn_blocking(move||observer.lock().map_err(|_|anyhow::anyhow!("Usage reader stopped.")).and_then(|mut o|o.read(&locations,now_ms()))).await.map_err(|_|"Usage reader could not finish.".to_string())?.map_err(|_|"Crew data could not be refreshed. Last observations are retained; retry shortly.".to_string())
                },
                Message::CrewLoaded,
            );
        }
        let store = self.store.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || store.snapshot(now_ms()))
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            },
            Message::Loaded,
        )
    }
    fn action(
        &mut self,
        f: impl FnOnce(Store) -> anyhow::Result<String> + Send + 'static,
    ) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        self.busy = true;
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
    fn update(&mut self, message: Message) -> Task<Message> {
        if self.crew_locations.is_some()
            && matches!(
                &message,
                Message::Start
                    | Message::Stop
                    | Message::AddForm
                    | Message::OpenSetup
                    | Message::ConfigureProviders
                    | Message::Setup(_)
                    | Message::OpenChat
                    | Message::ChatSend
                    | Message::ChatRecover
                    | Message::ChatApprove
                    | Message::SaveBudget
                    | Message::Save
                    | Message::Pause
                    | Message::Select(_)
                    | Message::Toggle(_, _)
                    | Message::Login(_)
                    | Message::Launch(_)
            )
        {
            self.error=Some("Crew owns account routing. Manage accounts in Crew; Trogdor observes this setup without changing it.".into());
            return Task::none();
        }
        match message {
            Message::MusicEnabled(enabled) => {
                self.music.enabled = enabled;
                return self.music_changed();
            }
            Message::MusicTrack(track) => {
                self.music.track = track;
                return self.music_changed();
            }
            Message::MusicVolume(volume) => {
                self.music.volume = volume.min(100);
                return self.music_changed();
            }

            Message::MonitorReady(result) => match result {
                Ok(()) => {
                    if self.crew_locations.is_none() {
                        match service::Embedded::start(self.store.clone()) {
                            Ok(m) => self.embedded = Some(m),
                            Err(e) => self.error = Some(e.to_string()),
                        }
                    }
                }
                Err(e) => self.error = Some(e),
            },
            Message::UsageProvider(p) => {
                self.usage_provider = p;
                self.usage_account = "All accounts".into();
                self.account_page = 0;
                self.inspected = None;
            }
            Message::UsageAccount(a) => {
                self.usage_account = a;
                self.page = Page::Usage;
            }
            Message::UsageDetail(d) => self.usage_detail = d,
            Message::LimitsPage(p) => self.limits_page = p,
            Message::StandaloneUsage(result) => {
                self.usage_polling = false;
                match result {
                    Ok(s) => self.crew_snapshot = Some(s),
                    Err(e) => self.error = Some(e),
                }
            }
            Message::CrewLoaded(result) => {
                self.polling = false;
                match result {
                    Ok(s) => {
                        self.crew_snapshot = Some(s);
                        if let Some(preview) = self.args.capture_view.take() {
                            self.page = match preview {
                                CaptureView::Policy | CaptureView::Routing => Page::Routing,
                                CaptureView::Settings => Page::Settings,
                                CaptureView::Activity => Page::Activity,
                                CaptureView::Inspector
                                | CaptureView::BudgetEditor
                                | CaptureView::Accounts => Page::Accounts,
                                _ => Page::Usage,
                            };
                            if matches!(preview, CaptureView::Inspector | CaptureView::BudgetEditor)
                            {
                                self.inspected = self
                                    .crew_snapshot
                                    .as_ref()
                                    .and_then(|s| s.accounts.first())
                                    .map(|a| a.key.clone());
                            }
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Message::Navigate(page) => {
                if !self.setup.as_ref().is_some_and(|s| s.busy) {
                    self.page = page;
                    self.setup = None;
                }
            }
            Message::Appearance(choice) => {
                if !self.preferences_saving {
                    self.theme = choice;
                    return self.save_appearance();
                }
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
            Message::AccountsPage(page) => self.account_page = page,
            Message::EventsPage(page) => self.event_page = page,
            Message::Filter(value) => {
                self.account_filter = value;
                self.account_page = 0;
            }
            Message::CloseInspector => {
                self.inspected = None;
                self.budget_edit = None;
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
                self.inspected = if self.inspected.as_deref() == Some(id.as_str()) {
                    None
                } else {
                    Some(id)
                };
                self.budget_edit = None;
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
                self.pending = Some(Pending::Budget);
                if let Some((id, value)) = self.budget_edit.clone() {
                    return self.action(move |s| {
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
            Message::ConfigureProviders => {
                if !self.busy && !self.args.demo && !self.setup.as_ref().is_some_and(|s| s.busy) {
                    let mut setup = setup::Setup::new(self.snapshot.as_ref().map(|s| &s.policy));
                    setup.step = 2;
                    self.setup = Some(setup);
                }
            }
            Message::OpenSetup => {
                if self.setup.is_some() {
                    return Task::none();
                }
                if self.busy || self.args.demo || self.setup.as_ref().is_some_and(|s| s.busy) {
                    return Task::none();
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
                    if !self.setup.as_ref().is_some_and(|s| s.busy) {
                        self.setup = None;
                        self.page = Page::Accounts;
                    }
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
                    return self.load();
                }
                let changed = matches!(message, setup::Message::Changed(_));
                if let Some(setup) = &mut self.setup {
                    let task = setup.update(message, &self.store).map(Message::Setup);
                    return if changed {
                        Task::batch([task, self.load()])
                    } else {
                        task
                    };
                }
            }
            Message::OpenChat => {
                if !self.setup.as_ref().is_some_and(|s| s.busy) {
                    self.page = Page::Conversation;
                    self.setup = None;
                }
            }
            Message::ChatId(v) => {
                if !self.busy {
                    self.chat_id = v;
                    self.chat_saved = None;
                }
            }
            Message::ChatWorkspace(v) => {
                if !self.busy {
                    self.chat_workspace = v;
                }
            }
            Message::ChatProvider(v) => {
                if !self.busy {
                    self.chat_provider = v;
                }
            }
            Message::ChatSend => {
                if self.busy || self.args.demo {
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                let (s, id, workspace, request) = (
                    self.store.clone(),
                    self.chat_id.clone(),
                    PathBuf::from(&self.chat_workspace),
                    self.chat_request.text(),
                );
                let provider = self.chat_provider;
                return Task::perform(
                    async move {
                        conversation::turn(&s, &id, &workspace, provider, &request)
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
                        self.notice = Some(format!(
                            "{} · {} · context checkpoint saved",
                            turn.provider, turn.account
                        ));
                        self.chat_request = text_editor::Content::new();
                    }
                    Err(e) => self.error = Some(e),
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
                        self.chat_turn_page = saved.as_ref().map_or(0, |s| {
                            (s.turns.len() + usize::from(s.pending.is_some())).saturating_sub(1)
                        });
                        self.chat_saved = saved;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Message::ChatRecover => {
                self.pending = Some(Pending::Recovery);
                let (id, summary) = (self.chat_id.clone(), self.chat_request.text());
                return self.action(move|s|{conversation::recover(&s,&id,&summary)?;Ok("Recovery summary recorded. Review saved context before sending the next request.".into())});
            }
            Message::ChatApprove => {
                self.pending = Some(Pending::ChatUpdate);
                let id = self.chat_id.clone();
                return self.action(move|s|{let p=s.policy()?;let allowed=if p.provider_order.is_empty(){vec![Provider::Codex]}else{p.provider_order};conversation::approve_providers(&s,&id,allowed)?;Ok("Conversation approved for the providers shown in routing policy. Review saved context to refresh this view.".into())});
            }
            Message::ChatCopy => {
                if let Some(saved) = &self.chat_saved {
                    return iced::clipboard::write(
                        serde_json::to_string_pretty(saved).unwrap_or_default(),
                    );
                }
            }
            Message::Poll => {
                let load = self.load();
                if self.crew_locations.is_none() && !self.args.demo && !self.usage_polling {
                    self.usage_polling = true;
                    let observer = self.crew_observer.clone();
                    let store = self.store.clone();
                    let task = Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                observer
                                    .lock()
                                    .map_err(|_| anyhow::anyhow!("Usage reader stopped."))
                                    .and_then(|mut o| o.standalone(&store, now_ms()))
                            })
                            .await
                            .map_err(|_| "Usage reader could not finish.".to_string())?
                            .map_err(|e| e.to_string())
                        },
                        Message::StandaloneUsage,
                    );
                    return Task::batch([load, task]);
                }
                return load;
            }
            Message::Frame => self.elapsed = self.started.elapsed().as_secs_f32(),
            Message::Icon => {
                if self.args.capture.is_none() {
                    let heat = (self.live_burn() / 6250.).clamp(0., 4.) as u8;
                    if self.dock_heat == Some(heat) {
                        return Task::none();
                    }
                    self.dock_heat = Some(heat);
                    let intensity = heat as f32 / 4.;
                    let rgba = icon::pixels(0., intensity);
                    #[cfg(target_os = "macos")]
                    icon::dock(&rgba);
                    #[cfg(not(target_os = "macos"))]
                    if let Ok(icon) = iced::window::icon::from_rgba(rgba, 128, 128) {
                        return iced::window::latest()
                            .and_then(move |id| iced::window::set_icon(id, icon.clone()));
                    }
                }
            }
            Message::Loaded(result) => {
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
                        self.snapshot = Some(s);
                        if let Some(preview) = preview {
                            match preview {
                                CaptureView::Dashboard => self.page = Page::Accounts,
                                CaptureView::Usage => self.page = Page::Usage,
                                CaptureView::Settings => self.page = Page::Settings,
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
                                CaptureView::Policy => self.page = Page::Routing,
                                CaptureView::Activity => self.page = Page::Activity,
                                CaptureView::Discover => return self.update(Message::OpenSetup),
                                CaptureView::Conversation => {
                                    self.page = Page::Conversation;
                                    return self.update(Message::ChatReview);
                                }
                                CaptureView::Accounts | CaptureView::Routing => {
                                    let mut setup = setup::Setup::new(
                                        self.snapshot.as_ref().map(|s| &s.policy),
                                    );
                                    setup.step = if matches!(preview, CaptureView::Accounts) {
                                        1
                                    } else {
                                        2
                                    };
                                    self.setup = Some(setup);
                                }
                            }
                        } else if first_empty {
                            return self.update(Message::OpenSetup);
                        }
                    }
                    Err(e) => self.error = Some(e),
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
                return self.load();
            }
            Message::AddForm => {
                if !self.busy && !self.setup.as_ref().is_some_and(|s| s.busy) && !self.args.demo {
                    let mut setup = setup::Setup::new(self.snapshot.as_ref().map(|s| &s.policy));
                    setup.step = 1;
                    self.setup = Some(setup);
                }
            }
            Message::Refresh => {
                if self.crew_locations.is_some() {
                    return self.load();
                }
                if self.args.demo || self.busy {
                    return Task::none();
                }
                self.busy = true;
                self.error = None;
                let s = self.store.clone();
                return Task::perform(
                    async move {
                        service::refresh(&s)
                            .await
                            .map(|_| "Observations refreshed.".into())
                            .map_err(|e| e.to_string())
                    },
                    Message::Finished,
                );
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
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            }
            Message::Stop => {
                self.embedded = None;
                self.notice = Some("Monitoring paused. Native CLI sessions continue.".into());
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
                self.pending = Some(Pending::Save);
                return self.action(move |s| {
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
                return self.action(|s| {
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
                return self.action(move |s| {
                    let a = s.account(&id)?;
                    s.select(a.provider, Some(&id), false, now_ms())?;
                    Ok(format!(
                        "Selected {id}. Running processes keep their current account."
                    ))
                });
            }
            Message::Toggle(id, enabled) => {
                return self.action(move |s| {
                    s.set_enabled(&id, enabled)?;
                    s.reconcile(now_ms())?;
                    Ok("Account availability updated.".into())
                });
            }
            Message::Login(id) => match service::cli_binary() {
                Ok(binary) => {
                    let command = profiles::cli_command(&binary, &self.store.root, &["login", &id]);
                    self.notice = Some(
                        "Sign-in command copied. Run it in your terminal; then refresh here."
                            .into(),
                    );
                    return iced::clipboard::write(command);
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Message::Launch(id) => match (service::cli_binary(), self.store.account(&id)) {
                (Ok(binary), Ok(a)) => {
                    let command = profiles::cli_command(
                        &binary,
                        &self.store.root,
                        &["run", a.provider.as_str(), "--account", &id],
                    );
                    self.notice=Some("Explicit launch command copied. Quota is unverified; run it only when you intend to use this account.".into());
                    return iced::clipboard::write(command);
                }
                _ => self.error = Some("Build the CLI alongside the desktop first.".into()),
            },
            Message::Motion(v) => {
                if !self.preferences_saving {
                    self.motion = v;
                    return self.save_appearance();
                }
            }
            Message::Event(iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            })) => {
                if !self.setup.as_ref().is_some_and(|s| s.busy) {
                    self.setup = None;
                    if self.budget_edit.is_some() {
                        self.budget_edit = None;
                    } else {
                        self.inspected = None;
                    }
                }
            }
            Message::Event(iced::Event::Window(iced::window::Event::Unfocused)) => {
                self.focused = false
            }
            Message::Event(iced::Event::Window(iced::window::Event::Focused)) => {
                self.focused = true
            }
            Message::Event(_) => {}
            Message::Capture => {
                if self.polling {
                    return Task::perform(
                        async {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        },
                        |_| Message::Capture,
                    );
                }
                return iced::advanced::widget::operate(layout::Audit::default())
                    .map(Message::LayoutChecked);
            }
            Message::LayoutChecked(result) => {
                if let Err(error) = result {
                    eprintln!("Layout failed: {error}");
                    std::process::exit(2);
                }
                return iced::window::latest()
                    .and_then(iced::window::screenshot)
                    .map(Message::Captured);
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
            iced::time::every(Duration::from_secs(5)).map(|_| Message::Poll),
            iced::event::listen().map(Message::Event),
        ];
        if self.args.capture.is_none() {
            subscriptions.push(iced::time::every(Duration::from_secs(5)).map(|_| Message::Icon));
        }
        if self.motion
            && self.focused
            && ((self.page == Page::Usage && self.usage_detail != monitoring::Detail::Routing)
                || (self.page == Page::Accounts && self.crew_locations.is_none()))
            && self.setup.is_none()
            && self.inspected.is_none()
            && self.args.capture.is_none()
            && self.live_burn() > 0.
        {
            subscriptions
                .push(iced::time::every(Duration::from_millis(33)).map(|_| Message::Frame));
        }
        Subscription::batch(subscriptions)
    }
    fn live_burn(&self) -> f64 {
        self.crew_snapshot.as_ref().map_or_else(
            || self.snapshot.as_ref().map_or(0., Snapshot::burn),
            |s| s.burn(now_ms()),
        )
    }
    fn music_changed(&mut self) -> Task<Message> {
        if let Some(player) = &self.player {
            player.update(self.music);
        }
        if self.preferences_saving {
            self.preferences_dirty = true;
            return Task::none();
        }
        self.save_appearance()
    }
    fn save_appearance(&mut self) -> Task<Message> {
        self.preferences_saving = true;
        let store = self.store.clone();
        let preferences = DesktopPreferences {
            theme: self.theme,
            motion: self.motion,
            music: self.music,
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
    fn crew_observer_blocks_routing_but_keeps_music_and_navigation_usable() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(Store::open(dir.path()).unwrap());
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
            Message::Login("one".into()),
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
        let _ = app.update(Message::Navigate(Page::Activity));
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
}
