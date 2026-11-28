mod flame;
mod icon;
use clap::Parser;
use iced::{
    Alignment, Color, Element, Fill, Font, Subscription, Task, Theme,
    widget::{
        button, checkbox, column, container, pick_list, progress_bar, row, scrollable, shader,
        text, text_input,
    },
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use trogdor::{model::*, now_ms, profiles, service, store::Store};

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
}
#[derive(Debug, Clone)]
enum Message {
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
                        self.snapshot = Some(s);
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
                text("TROGDOR").size(22).font(Font::MONOSPACE),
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
        .spacing(24)
        .align_y(Alignment::Center);
        if !self.args.demo {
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
