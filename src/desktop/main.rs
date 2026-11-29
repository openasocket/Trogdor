mod flame;
mod icon;
mod setup;
use clap::Parser;
use iced::{
    Alignment, Color, Element, Fill, Subscription, Task, Theme,
    widget::{
        button, checkbox, column, container, pick_list, progress_bar, row, scrollable, shader,
        text, text_input,
    },
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use trogdor::{conversation, model::*, now_ms, profiles, service, store::Store};

const INK: Color = Color::from_rgb8(242, 236, 228);
const MUTED: Color = Color::from_rgb8(166, 155, 144);
const COPPER: Color = Color::from_rgb8(200, 118, 67);
const GREEN: Color = Color::from_rgb8(139, 191, 157);
const RED: Color = Color::from_rgb8(236, 135, 112);

#[derive(Parser, Clone)]
#[command(version, about = "Trogdor account control")]
struct Args {
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Show sample accounts in a separate, empty data directory.
    #[arg(long, requires = "data_dir")]
    demo: bool,
    /// Render a hidden window to PNG, then exit (no provider calls).
    #[arg(long, requires = "data_dir")]
    capture: Option<PathBuf>,
    #[arg(long, requires = "capture", hide = true)]
    capture_view: Option<CaptureView>,
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum CaptureView {
    Accounts,
    Routing,
    Conversation,
}
#[derive(Debug, Clone)]
enum Message {
    EditBudget(String),
    BudgetValue(String),
    SaveBudget,
    OpenSetup,
    Setup(setup::Message),
    OpenChat,
    ChatId(String),
    ChatWorkspace(String),
    ChatProvider(Provider),
    ChatRequest(String),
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
    Name(String),
    Budget(String),
    Provider(Provider),
    Add,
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
    Captured(iced::window::Screenshot),
}
struct App {
    budget_edit: Option<(String, String)>,
    setup: Option<setup::Setup>,
    setup_checked: bool,
    wordmark: iced::widget::image::Handle,
    chat_open: bool,
    chat_id: String,
    chat_workspace: String,
    chat_provider: Provider,
    chat_request: String,
    chat_saved: Option<conversation::Conversation>,
    chat_review: bool,
    store: Store,
    snapshot: Option<Snapshot>,
    error: Option<String>,
    notice: Option<String>,
    busy: bool,
    pending: Option<Pending>,
    polling: bool,
    add_form: bool,
    name: String,
    budget: String,
    provider: Provider,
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
    Add,
    Save,
}
fn main() -> anyhow::Result<()> {
    let mut args = Args::parse();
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
    .theme(|_: &App| {
        Theme::custom(
            "Ember",
            iced::theme::Palette {
                background: Color::from_rgb8(20, 18, 16),
                text: INK,
                primary: COPPER,
                success: GREEN,
                danger: RED,
                warning: COPPER,
            },
        )
    })
    .subscription(App::subscription)
    .window(iced::window::Settings {
        size: iced::Size::new(1280., 850.),
        min_size: Some(iced::Size::new(980., 720.)),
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
        let mut app = Self {
            budget_edit: None,
            setup: None,
            setup_checked: false,
            wordmark: icon::wordmark(),
            chat_open: false,
            chat_provider: Provider::Codex,
            chat_id: "work".into(),
            chat_workspace: std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            chat_request: String::new(),
            chat_saved: None,
            chat_review: false,
            store,
            snapshot: None,
            error: None,
            notice: None,
            busy: false,
            pending: None,
            polling: false,
            add_form: false,
            name: String::new(),
            budget: String::new(),
            provider: Provider::Codex,
            threshold: "90".into(),
            strategy: Strategy::FillThenSwitch,
            window: "All windows".into(),
            policy_edited: false,
            motion: true,
            focused: true,
            started: Instant::now(),
            elapsed: 2.5,
            args,
        };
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
        (app, Task::batch([load, capture]))
    }
    fn load(&mut self) -> Task<Message> {
        if self.polling {
            return Task::none();
        }
        self.polling = true;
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
        match message {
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
                    return self.action(move |s| {
                        s.set_budget(
                            &id,
                            value.parse().map_err(|_| {
                                anyhow::anyhow!("Enter a whole-number daily token budget.")
                            })?,
                        )?;
                        Ok("Daily budget saved. Refresh before automatic routing.".into())
                    });
                }
            }
            Message::OpenSetup => {
                if self.busy || self.args.demo {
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
                if matches!(message, setup::Message::Closed) {
                    self.setup = None;
                    self.notice =
                        Some("Setup saved. Monitoring runs independently of this window.".into());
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
                if !self.busy && !self.setup.as_ref().is_some_and(|s| s.busy) {
                    self.chat_open = !self.chat_open;
                    self.chat_provider = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.policy.provider_order.first().copied())
                        .unwrap_or(Provider::Codex);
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
            Message::ChatRequest(v) => {
                if !self.busy {
                    self.chat_request = v;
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
                    self.chat_request.clone(),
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
                        self.chat_request.clear();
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
                    Ok(saved) => self.chat_saved = saved,
                    Err(e) => self.error = Some(e),
                }
            }
            Message::ChatRecover => {
                let (id, summary) = (self.chat_id.clone(), self.chat_request.clone());
                return self.action(move|s|{conversation::recover(&s,&id,&summary)?;Ok("Recovery summary recorded. Review saved context before sending the next request.".into())});
            }
            Message::ChatApprove => {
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
            Message::Poll => return self.load(),
            Message::Frame => self.elapsed = self.started.elapsed().as_secs_f32(),
            Message::Icon => {
                if self.args.capture.is_none() {
                    let intensity = self
                        .snapshot
                        .as_ref()
                        .map_or(0., |s| (s.burn() / 25000.).min(1.) as f32);
                    let rgba = icon::pixels(if self.motion { self.elapsed } else { 0. }, intensity);
                    #[cfg(target_os = "macos")]
                    icon::dock(&rgba);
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
                        let first_empty =
                            !self.setup_checked && s.accounts.is_empty() && !self.args.demo;
                        let preview = self.args.capture_view.take();
                        self.setup_checked = true;
                        self.snapshot = Some(s);
                        if let Some(preview) = preview {
                            match preview {
                                CaptureView::Conversation => self.chat_open = true,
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
                            Some(Pending::Add) => {
                                self.add_form = false;
                                self.name.clear();
                                self.budget.clear();
                            }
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
            Message::AddForm => self.add_form = !self.add_form,
            Message::Name(v) => self.name = v,
            Message::Budget(v) => self.budget = v,
            Message::Provider(v) => self.provider = v,
            Message::Add => {
                self.pending = Some(Pending::Add);
                let (id, provider, budget) =
                    (self.name.clone(), self.provider, self.budget.clone());
                return self.action(move |s| {
                    let limit = if budget.trim().is_empty() {
                        None
                    } else {
                        Some(budget.parse::<u64>()?)
                    };
                    s.add(provider, &id, limit)?;
                    Ok(format!(
                        "Created {id}. Use ‘Copy sign-in’ and run the command in your terminal."
                    ))
                });
            }
            Message::Refresh => {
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
                if !self.args.demo {
                    return self.action(|s| {
                        service::start(&s)?;
                        Ok("Monitor started. It keeps running when this window closes.".into())
                    });
                }
            }
            Message::Stop => {
                return self.action(|s| {
                    service::stop(&s)?;
                    Ok("Monitor stopped. Running CLI processes continue.".into())
                });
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
                    let n = threshold.parse::<f64>()?;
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
            Message::Motion(v) => self.motion = v,
            Message::Event(iced::Event::Window(iced::window::Event::Unfocused)) => {
                self.focused = false
            }
            Message::Event(iced::Event::Window(iced::window::Event::Focused)) => {
                self.focused = true
            }
            Message::Event(_) => {}
            Message::Capture => {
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
            iced::time::every(Duration::from_secs(2)).map(|_| Message::Poll),
            iced::event::listen().map(Message::Event),
        ];
        if self.args.capture.is_none() {
            let interval = if self.motion
                && self.focused
                && self.snapshot.as_ref().is_some_and(|s| s.burn() > 0.)
            {
                250
            } else {
                2000
            };
            subscriptions
                .push(iced::time::every(Duration::from_millis(interval)).map(|_| Message::Icon));
        }
        if self.motion
            && self.focused
            && self.args.capture.is_none()
            && self.snapshot.as_ref().is_some_and(|s| s.burn() > 0.)
        {
            subscriptions
                .push(iced::time::every(Duration::from_millis(33)).map(|_| Message::Frame));
        }
        Subscription::batch(subscriptions)
    }
    fn view(&self) -> Element<'_, Message> {
        let status = if self.args.demo {
            "DEMO · SAMPLE ACCOUNTS"
        } else if self
            .snapshot
            .as_ref()
            .is_some_and(Snapshot::service_running)
        {
            "MONITOR RUNNING"
        } else {
            "MONITOR STOPPED"
        };
        let mut header = row![
            column![
                iced::widget::image(self.wordmark.clone())
                    .width(190)
                    .height(55),
                text("ACCOUNT CONTROL").size(10).color(MUTED)
            ]
            .spacing(3),
            iced::widget::Space::new().width(Fill),
            text(status)
                .size(11)
                .color(if self.args.demo { COPPER } else { MUTED }),
            button("Add account")
                .on_press(Message::AddForm)
                .padding([10, 18])
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        if !self.args.demo {
            header = header
                .push(
                    button("Setup / import")
                        .on_press_maybe(
                            (!self.busy && !self.setup.as_ref().is_some_and(|s| s.busy))
                                .then_some(Message::OpenSetup),
                        )
                        .style(button::secondary),
                )
                .push(
                    button("Conversation")
                        .on_press_maybe(
                            (!self.busy && !self.setup.as_ref().is_some_and(|s| s.busy))
                                .then_some(Message::OpenChat),
                        )
                        .style(button::secondary),
                );
            let running = self
                .snapshot
                .as_ref()
                .is_some_and(Snapshot::service_running);
            header = header.push(
                button(if running {
                    "Stop monitor"
                } else {
                    "Start monitor"
                })
                .style(button::secondary)
                .padding([10, 14])
                .on_press_maybe((!self.busy).then_some(if running {
                    Message::Stop
                } else {
                    Message::Start
                })),
            );
        }
        let mut body = column![header]
            .spacing(20)
            .width(Fill)
            .padding(iced::padding::right(14));
        if let Some(e) = &self.error {
            body = body.push(panel(
                text(format!("Something needs attention: {e}"))
                    .color(RED)
                    .size(13),
            ));
        } else if let Some(n) = &self.notice {
            body = body.push(text(n).size(13).color(GREEN));
        }
        if let Some(setup) = &self.setup {
            body = body.push(panel(
                setup.view(self.snapshot.as_ref()).map(Message::Setup),
            ));
            return container(scrollable(body).width(Fill))
                .padding(28)
                .height(Fill)
                .into();
        }
        if self.chat_open {
            let mut chat=column![text("Keep context across accounts").size(24),text("Each turn uses an available account in your approved provider order. Saved history travels with the next turn; failed work is never replayed automatically.").color(MUTED),
                row![pick_list(Provider::ALL,Some(self.chat_provider),Message::ChatProvider),text_input("Conversation name",&self.chat_id).on_input(Message::ChatId).width(200),text_input("Workspace directory",&self.chat_workspace).on_input(Message::ChatWorkspace)].spacing(12),
                text_input("Next request, or a reviewed recovery summary",&self.chat_request).on_input(Message::ChatRequest),
                row![button(if self.busy {"Working…"}else{"Send next turn"}).on_press_maybe((!self.busy).then_some(Message::ChatSend)),button("Review saved context").on_press_maybe((!self.busy).then_some(Message::ChatReview)).style(button::secondary)].spacing(12)].spacing(12);
            if let Some(saved) = &self.chat_saved {
                let approved = saved
                    .allowed_providers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let requested = self
                    .snapshot
                    .as_ref()
                    .map(|s| {
                        s.policy
                            .provider_order
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "codex".into());
                chat = chat
                    .push(text(format!("This conversation may use: {approved}")))
                    .push(
                        row![
                            button(text(format!("Approve context sharing with: {requested}")))
                                .on_press_maybe(
                                    (!self.busy && saved.pending.is_none())
                                        .then_some(Message::ChatApprove)
                                ),
                            button("Copy saved context")
                                .on_press(Message::ChatCopy)
                                .style(button::secondary)
                        ]
                        .spacing(12),
                    );
                if saved.pending.is_some() {
                    chat=chat.push(text("Interrupted turn: review the activity and workspace. Enter a summary of what actually happened before continuing.").color(RED)).push(button("Record reviewed recovery").on_press_maybe((!self.busy).then_some(Message::ChatRecover)));
                }
                if let Some(last) = saved.turns.last() {
                    chat = chat.push(text(&last.response));
                }
                if self.chat_review {
                    chat = chat.push(
                        scrollable(
                            text(serde_json::to_string_pretty(saved).unwrap_or_default()).size(12),
                        )
                        .height(240),
                    );
                }
            }
            body = body.push(panel(chat));
        }
        if self.add_form {
            body=body.push(panel(column![text("Add an isolated account").size(20),row![pick_list(Provider::ALL,Some(self.provider),Message::Provider),text_input("Account name, e.g. personal",&self.name).on_input(Message::Name),text_input(if self.provider==Provider::Claude{"Budget for auto-routing (24h tokens)"}else{"Extra token budget (optional)"},&self.budget).on_input(Message::Budget),button("Create profile").on_press_maybe((!self.busy).then_some(Message::Add))].spacing(12),text("Sign in separately for each profile. Claude auto-routing requires a local token budget.").size(12).color(MUTED)].spacing(12)));
        }
        let Some(s) = &self.snapshot else {
            return container(body.push(text("Loading your account store…").size(28)))
                .padding(32)
                .into();
        };
        let ready = s
            .accounts
            .iter()
            .filter(|a| a.readiness == Readiness::Ready)
            .count();
        let sessions: usize = s.accounts.iter().map(|a| a.sessions).sum();
        body = body.push(
            row![
                column![
                    text(if s.accounts.is_empty() {
                        "Add your first account."
                    } else if s.policy.paused {
                        "Routing paused."
                    } else if ready == 0 {
                        "Waiting for capacity."
                    } else {
                        "Keep working."
                    })
                    .size(34),
                    text(if s.policy.paused {
                        "Resume routing to choose accounts automatically."
                    } else if ready == 0 && !s.accounts.is_empty() {
                        "Refresh readings or wait for an allowance to reset."
                    } else {
                        "Route each new session to an account with room to spare."
                    })
                    .size(15)
                    .color(MUTED)
                ]
                .spacing(8),
                iced::widget::Space::new().width(Fill),
                column![
                    text(format!("{ready} / {}", s.accounts.len())).size(32),
                    text("ACCOUNTS READY").size(10).color(MUTED)
                ]
                .spacing(6),
                column![
                    text(sessions.to_string()).size(32),
                    text("PINNED SESSIONS").size(10).color(MUTED)
                ]
                .spacing(6)
            ]
            .spacing(30)
            .align_y(Alignment::Center),
        );
        let mut accounts = column![
            row![
                text("Accounts").size(22),
                iced::widget::Space::new().width(Fill),
                button(if self.busy { "Working…" } else { "Refresh" })
                    .on_press_maybe((!self.busy && !self.args.demo).then_some(Message::Refresh))
                    .style(button::secondary)
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(12);
        if s.accounts.is_empty() {
            accounts=accounts.push(panel(column![text("Start with one account.").size(24),text("Trogdor creates a private profile and uses the provider’s own sign-in. Add another account when you’re ready to rotate.").color(MUTED).width(Fill),button("Add your first account").on_press(Message::AddForm)].spacing(16)));
        }
        for a in &s.accounts {
            accounts = accounts.push(self.account_view(a));
        }
        let fire: Element<'_, Message> = if s.burn() > 0.0 {
            shader(flame::Flame {
                time: self.elapsed,
                intensity: (s.burn() / 25000.).min(1.) as f32,
            })
            .width(Fill)
            .height(120)
            .into()
        } else {
            container(text("No recent token activity").size(13).color(MUTED))
                .width(Fill)
                .height(120)
                .center_x(Fill)
                .center_y(120)
                .into()
        };
        let burn = panel(
            column![
                text("TOKEN BURN").size(10).color(MUTED),
                row![
                    text(format!("{:.1}k", s.burn() / 1000.)).size(40),
                    text("tokens / min").color(MUTED).size(12)
                ]
                .align_y(Alignment::End)
                .spacing(10),
                fire,
                text("5-minute average · observed local usage")
                    .size(11)
                    .color(MUTED),
                checkbox(self.motion)
                    .label("Animate fire")
                    .on_toggle(Message::Motion)
                    .size(14)
            ]
            .spacing(8),
        );
        let paused = s.policy.paused;
        let policy=panel(column![text("Automatic routing").size(20),text("Switch when any allowance reaches").size(12).color(MUTED),row![text_input("90",&self.threshold).on_input(Message::Threshold).width(70),text("% used").size(13)].spacing(8).align_y(Alignment::Center),pick_list(vec!["All windows".to_string(),"five-hour".into(),"weekly".into(),"local-daily".into()],Some(self.window.clone()),Message::Window).width(Fill),pick_list([Strategy::FillThenSwitch,Strategy::LeastUsed,Strategy::RoundRobin],Some(self.strategy),Message::Strategy).width(Fill),row![button("Save policy").on_press_maybe((!self.busy).then_some(Message::Save)),button(if paused{"Resume routing"}else{"Pause routing"}).on_press_maybe((!self.busy).then_some(Message::Pause)).style(button::secondary)].spacing(8),text(if paused{"Routing is paused. Explicit launches remain available."}else{"Unknown or stale allowance waits for a fresh reading. Running sessions stay pinned."}).size(12).color(MUTED)].spacing(12));
        let sidebar = column![burn, policy].spacing(16);
        body = body.push(
            row![accounts.width(Fill), sidebar.width(320)]
                .spacing(24)
                .width(Fill),
        );
        let mut events = column![text("Recent routing").size(16)].spacing(8);
        for e in s.events.iter().take(3) {
            events = events.push(
                row![
                    text(
                        chrono::DateTime::from_timestamp_millis(e.at_ms)
                            .map(|d| d.format("%H:%M UTC").to_string())
                            .unwrap_or_default()
                    )
                    .size(11)
                    .color(MUTED)
                    .width(95),
                    text(format!(
                        "{} → {}",
                        e.provider,
                        e.to.as_deref().unwrap_or("waiting")
                    ))
                    .size(13),
                    iced::widget::Space::new().width(Fill),
                    text(&e.reason).size(11).color(MUTED)
                ]
                .spacing(12),
            );
        }
        if s.events.is_empty() {
            events = events.push(
                text("New routing decisions will appear here.")
                    .color(MUTED)
                    .size(12),
            );
        }
        body=body.push(panel(events)).push(text("Launch through trogdor run · Closing this window leaves the background monitor running").size(11).color(MUTED));
        container(scrollable(body).width(Fill))
            .padding(28)
            .height(Fill)
            .into()
    }
    fn account_view<'a>(&'a self, a: &'a AccountView) -> Element<'a, Message> {
        let color = match a.readiness {
            Readiness::Ready => GREEN,
            Readiness::Limited => RED,
            _ => MUTED,
        };
        let mut content = column![
            row![
                text(&a.account.id).size(20),
                text(a.account.provider.to_string().to_uppercase())
                    .size(10)
                    .color(MUTED),
                iced::widget::Space::new().width(Fill),
                text(a.readiness.to_string()).color(color).size(12)
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        ]
        .spacing(10);
        if let Some(o) = &a.observation {
            for w in &o.windows {
                content = content.push(
                    column![
                        row![
                            text(&w.label).size(11).color(MUTED),
                            iced::widget::Space::new().width(Fill),
                            text(format!("{:.0}%", w.used_pct)).size(11).color(color)
                        ],
                        progress_bar(0.0..=100.0, w.used_pct as f32).girth(4)
                    ]
                    .spacing(5),
                );
            }
        }
        if !self.args.demo
            && let Some(note) = a.observation.as_ref().and_then(|o| o.note.as_ref())
        {
            content = content.push(text(note).size(11).color(MUTED));
        }
        if a.observation.as_ref().is_none_or(|o| o.windows.is_empty()) {
            content = content.push(
                text("No allowance reading yet. Sign in, then refresh.")
                    .size(12)
                    .color(MUTED),
            );
        }
        let can_select = a.readiness == Readiness::Ready && !self.busy && !a.active;
        let select_label = if a.active {
            "Selected"
        } else if a.readiness == Readiness::Ready {
            "Use next"
        } else if a.readiness == Readiness::Limited {
            "At limit"
        } else if a.readiness == Readiness::Disabled {
            "Paused"
        } else {
            "Copy explicit launch"
        };
        content = content.push(
            row![
                button(select_label)
                    .on_press_maybe(if can_select {
                        Some(Message::Select(a.account.id.clone()))
                    } else if !self.args.demo
                        && matches!(a.readiness, Readiness::Unknown | Readiness::Stale)
                    {
                        Some(Message::Launch(a.account.id.clone()))
                    } else {
                        None
                    })
                    .style(button::secondary),
                button("Copy sign-in")
                    .on_press_maybe((!self.args.demo).then(|| Message::Login(a.account.id.clone())))
                    .style(button::text),
                button("Daily budget")
                    .on_press_maybe((!self.busy).then(|| Message::EditBudget(a.account.id.clone())))
                    .style(button::text),
                iced::widget::Space::new().width(Fill),
                text(format!("{} sessions", a.sessions))
                    .size(11)
                    .color(MUTED),
                button(if a.account.enabled { "Pause" } else { "Enable" })
                    .on_press_maybe(
                        (!self.busy)
                            .then(|| Message::Toggle(a.account.id.clone(), !a.account.enabled))
                    )
                    .style(button::text)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        if let Some((id, value)) = &self.budget_edit
            && *id == a.account.id
        {
            content = content.push(
                row![
                    text_input("Rolling 24-hour tokens", value).on_input(Message::BudgetValue),
                    button("Save budget")
                        .on_press_maybe((!self.busy).then_some(Message::SaveBudget))
                ]
                .spacing(12),
            );
        }
        panel(content)
    }
}
fn panel<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(18)
        .width(Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(29, 26, 23).into()),
            border: iced::Border {
                radius: 10.into(),
                width: 1.,
                color: Color::from_rgb8(54, 48, 43),
            },
            ..Default::default()
        })
        .into()
}
