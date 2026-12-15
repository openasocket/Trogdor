//! Native Linux (Ubuntu GNOME Wayland & X11) top-bar StatusNotifierItem, D-Bus menu,
//! and Ubuntu Dash-to-Dock live burn progress via `com.canonical.Unity.LauncherEntry`.
//!
//! Pure Rust over session D-Bus (`zbus`); never requires GTK3 or libappindicator.
use super::{Action, Dashboard};
use crate::icon;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use zbus::{
    Connection, interface,
    object_server::SignalEmitter,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const SNI_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const LAUNCHER_PATH: &str = "/dev/trogdor/Trogdor";
const DESKTOP_URI: &str = "application://dev.trogdor.Trogdor.desktop";

const ID_TOGGLE: i32 = 1;
const ID_SUMMARY: i32 = 2;
const ID_SEP_1: i32 = 3;
const ID_ACCOUNTS: i32 = 4;
const ID_RESETS: i32 = 10;
const ID_MAESTRO: i32 = 11;
const ID_ROUTING: i32 = 5;
const ID_HANDOFFS: i32 = 6;
const ID_SETTINGS: i32 = 7;
const ID_SEP_2: i32 = 8;
const ID_REFRESH: i32 = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayState {
    summary: String,
    heat: u8,
    theme: trogdor::model::DesktopTheme,
    revision: u32,
}

enum Command {
    Update(TrayState),
    LauncherProgress(f64),
    Stop,
}

struct Shared {
    state: Mutex<TrayState>,
    actions: Mutex<VecDeque<Action>>,
}

fn shared() -> &'static Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| {
        Arc::new(Shared {
            state: Mutex::new(TrayState {
                summary: "Trogdor · account graphs and routing status".into(),
                heat: 0,
                theme: trogdor::model::DesktopTheme::Graphite,
                revision: 1,
            }),
            actions: Mutex::new(VecDeque::new()),
        })
    })
}

type Pixmap = (i32, i32, Vec<u8>);
type ToolTip = (String, Vec<Pixmap>, String, String);
type MenuNode = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

fn push_action(action: Action) {
    if let Ok(mut queue) = shared().actions.lock()
        && queue.len() < 16
    {
        queue.push_back(action);
    }
}

struct StatusItem {
    shared: Arc<Shared>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusItem {
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &'static str {
        "dev.trogdor.Trogdor"
    }

    #[zbus(property)]
    fn title(&self) -> &'static str {
        "Trogdor"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let (heat, theme) = self
            .shared
            .state
            .lock()
            .map(|s| (s.heat, s.theme))
            .unwrap_or((0, trogdor::model::DesktopTheme::Graphite));
        let intensity = heat.min(4) as f32 / 4.0;
        vec![
            (32, 32, icon::tray_argb32(32, intensity, theme)),
            (64, 64, icon::tray_argb32(64, intensity, theme)),
        ]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        vec![]
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        vec![]
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        let summary = self
            .shared
            .state
            .lock()
            .map(|s| s.summary.clone())
            .unwrap_or_else(|_| "Trogdor".into());
        (String::new(), vec![], "Trogdor".into(), summary)
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("valid D-Bus menu path")
    }

    fn activate(&self, _x: i32, _y: i32) {
        push_action(Action::TogglePanel);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        push_action(Action::Refresh);
    }

    fn context_menu(&self, _x: i32, _y: i32) {
        push_action(Action::TogglePanel);
    }

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

struct DbusMenu {
    shared: Arc<Shared>,
}

fn owned_str(s: &str) -> OwnedValue {
    Value::from(s).try_into().expect("string OwnedValue")
}

fn owned_bool(b: bool) -> OwnedValue {
    Value::from(b).try_into().expect("bool OwnedValue")
}

fn menu_item(id: i32, props: HashMap<String, OwnedValue>) -> OwnedValue {
    let empty: Vec<OwnedValue> = vec![];
    Value::from((id, props, empty))
        .try_into()
        .expect("dbusmenu item tuple")
}

fn item_props(id: i32, summary: &str) -> HashMap<String, OwnedValue> {
    let mut m = HashMap::new();
    match id {
        ID_TOGGLE => {
            m.insert("label".into(), owned_str("Show / Hide Status Panel"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_SUMMARY => {
            m.insert("label".into(), owned_str(summary));
            m.insert("enabled".into(), owned_bool(false));
        }
        ID_SEP_1 | ID_SEP_2 => {
            m.insert("type".into(), owned_str("separator"));
        }
        ID_ACCOUNTS => {
            m.insert("label".into(), owned_str("Open Accounts"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_RESETS => {
            m.insert("label".into(), owned_str("Resets"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_MAESTRO => {
            m.insert("label".into(), owned_str("Maestro"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_ROUTING => {
            m.insert("label".into(), owned_str("Policies"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_HANDOFFS => {
            m.insert("label".into(), owned_str("Continue handoff"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_SETTINGS => {
            m.insert("label".into(), owned_str("Settings"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_REFRESH => {
            m.insert("label".into(), owned_str("Refresh now"));
            m.insert("enabled".into(), owned_bool(true));
        }
        _ => {}
    }
    m
}

#[interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &'static str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        vec![]
    }

    fn get_layout(
        &self,
        parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, MenuNode) {
        let (revision, summary) = self
            .shared
            .state
            .lock()
            .map(|s| (s.revision, s.summary.clone()))
            .unwrap_or_else(|_| (1, "Trogdor".into()));
        if parent_id != 0 {
            return (
                revision,
                (parent_id, item_props(parent_id, &summary), vec![]),
            );
        }
        let mut root_props = HashMap::new();
        root_props.insert("children-display".into(), owned_str("submenu"));
        let children = [
            ID_TOGGLE,
            ID_SUMMARY,
            ID_SEP_1,
            ID_ACCOUNTS,
            ID_RESETS,
            ID_MAESTRO,
            ID_ROUTING,
            ID_HANDOFFS,
            ID_SETTINGS,
            ID_SEP_2,
            ID_REFRESH,
        ]
        .into_iter()
        .map(|id| menu_item(id, item_props(id, &summary)))
        .collect();
        (revision, (0, root_props, children))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let summary = self
            .shared
            .state
            .lock()
            .map(|s| s.summary.clone())
            .unwrap_or_else(|_| "Trogdor".into());
        ids.into_iter()
            .map(|id| (id, item_props(id, &summary)))
            .collect()
    }

    fn get_property(&self, id: i32, name: &str) -> OwnedValue {
        let summary = self
            .shared
            .state
            .lock()
            .map(|s| s.summary.clone())
            .unwrap_or_else(|_| "Trogdor".into());
        item_props(id, &summary)
            .remove(name)
            .unwrap_or_else(|| owned_str(""))
    }

    fn event(&self, id: i32, event_id: &str, _data: OwnedValue, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let action = match id {
            ID_TOGGLE => Some(Action::TogglePanel),
            ID_ACCOUNTS => Some(Action::Accounts),
            ID_RESETS => Some(Action::Resets),
            ID_MAESTRO => Some(Action::Maestro),
            ID_ROUTING => Some(Action::Routing),
            ID_HANDOFFS => Some(Action::Handoffs),
            ID_SETTINGS => Some(Action::Settings),
            ID_REFRESH => Some(Action::Refresh),
            _ => None,
        };
        if let Some(action) = action {
            push_action(action);
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event_id, data, ts) in events {
            self.event(id, &event_id, data, ts);
        }
        vec![]
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (vec![], vec![])
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

struct Handle {
    tx: tokio::sync::mpsc::UnboundedSender<Command>,
    alive: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    last: TrayState,
    last_progress: i32,
}

impl Handle {
    fn is_dead(&self) -> bool {
        !self.alive.load(Ordering::Acquire)
            || self.tx.is_closed()
            || self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

struct ExitGuard(Arc<AtomicBool>);

impl Drop for ExitGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

static TRAY: Mutex<Option<Handle>> = Mutex::new(None);

async fn register_watcher(conn: &Connection) {
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        conn.call_method(
            Some("org.kde.StatusNotifierWatcher"),
            "/StatusNotifierWatcher",
            Some("org.kde.StatusNotifierWatcher"),
            "RegisterStatusNotifierItem",
            &(SNI_PATH,),
        ),
    )
    .await;
}

async fn emit_launcher_progress(conn: &Connection, progress: f64) {
    let clamped = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut props: HashMap<&str, Value<'_>> = HashMap::new();
    props.insert("progress", Value::from(clamped));
    props.insert("progress-visible", Value::from(clamped > 0.0));
    let _ = conn
        .emit_signal(
            Option::<&str>::None,
            LAUNCHER_PATH,
            "com.canonical.Unity.LauncherEntry",
            "Update",
            &(DESKTOP_URI, props),
        )
        .await;
}

async fn run_dbus_tray(shared: Arc<Shared>, mut rx: tokio::sync::mpsc::UnboundedReceiver<Command>) {
    let pid = std::process::id();
    let bus_name = format!("org.kde.StatusNotifierItem-{pid}-1");
    let Ok(builder) = zbus::connection::Builder::session() else {
        return;
    };
    let Ok(builder) = builder.name(bus_name.as_str()) else {
        return;
    };
    let Ok(builder) = builder.serve_at(
        SNI_PATH,
        StatusItem {
            shared: shared.clone(),
        },
    ) else {
        return;
    };
    let Ok(builder) = builder.serve_at(
        MENU_PATH,
        DbusMenu {
            shared: shared.clone(),
        },
    ) else {
        return;
    };
    let Ok(conn) = builder.build().await else {
        return;
    };
    register_watcher(&conn).await;
    let mut recheck = tokio::time::interval(std::time::Duration::from_secs(30));
    recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    recheck.tick().await;
    let (mut last_heat, mut last_theme) = shared
        .state
        .lock()
        .map(|s| (s.heat, s.theme))
        .unwrap_or((0, trogdor::model::DesktopTheme::Graphite));
    loop {
        tokio::select! {
            _ = recheck.tick() => {
                // Re-register quietly in case GNOME Shell / AppIndicator restarted.
                register_watcher(&conn).await;
            }
            cmd = rx.recv() => {
                match cmd {
                    None | Some(Command::Stop) => {
                        emit_launcher_progress(&conn, 0.0).await;
                        break;
                    }
                    Some(Command::LauncherProgress(progress)) => {
                        emit_launcher_progress(&conn, progress).await;
                    }
                    Some(Command::Update(next)) => {
                        let icon_changed = next.heat != last_heat || next.theme != last_theme;
                        last_heat = next.heat;
                        last_theme = next.theme;
                        let rev = next.revision;
                        if let Ok(mut s) = shared.state.lock() {
                            *s = next;
                        }
                        if let Ok(iface) = conn.object_server().interface::<_, StatusItem>(SNI_PATH).await {
                            let emitter = iface.signal_emitter();
                            if icon_changed {
                                let _ = StatusItem::new_icon(emitter).await;
                            }
                            let _ = StatusItem::new_tool_tip(emitter).await;
                        }
                        if let Ok(iface) = conn.object_server().interface::<_, DbusMenu>(MENU_PATH).await {
                            let _ = DbusMenu::layout_updated(iface.signal_emitter(), rev, 0).await;
                        }
                    }
                }
            }
        }
    }
}

fn spawn_tray() -> Option<(
    tokio::sync::mpsc::UnboundedSender<Command>,
    Arc<AtomicBool>,
    JoinHandle<()>,
)> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let shared = shared().clone();
    let alive = Arc::new(AtomicBool::new(true));
    let worker_alive = Arc::clone(&alive);
    let thread = thread::Builder::new()
        .name("trogdor-linux-tray".into())
        .spawn(move || {
            let _exit = ExitGuard(worker_alive);
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(run_dbus_tray(shared, rx));
        })
        .ok()?;
    Some((tx, alive, thread))
}

pub(super) fn update(enabled: bool, model: &Dashboard, heat: u8) {
    let Ok(mut guard) = TRAY.lock() else {
        return;
    };
    if !enabled {
        guard.take();
        return;
    }
    if guard.as_ref().is_some_and(Handle::is_dead) {
        guard.take();
    }
    let summary = model.summary.clone();
    let heat = heat.min(4);
    let theme = model.theme;
    if let Some(handle) = guard.as_mut() {
        let mut send_failed = false;
        if handle.last.summary != summary || handle.last.heat != heat || handle.last.theme != theme
        {
            let revision = handle.last.revision.wrapping_add(1).max(1);
            let next = TrayState {
                summary: summary.clone(),
                heat,
                theme,
                revision,
            };
            if handle.tx.send(Command::Update(next.clone())).is_ok() {
                handle.last = next;
            } else {
                send_failed = true;
            }
        }
        if !send_failed {
            return;
        }
        guard.take();
    }
    let initial = TrayState {
        summary,
        heat,
        theme,
        revision: 1,
    };
    if let Ok(mut s) = shared().state.lock() {
        *s = initial.clone();
    }
    if let Some((tx, alive, thread)) = spawn_tray() {
        *guard = Some(Handle {
            tx,
            alive,
            thread: Some(thread),
            last: initial,
            last_progress: -1,
        });
    }
}

pub(crate) fn update_launcher_progress(intensity: f32) {
    let pct = (intensity.clamp(0.0, 1.0) * 100.0).round() as i32;
    if let Ok(mut guard) = TRAY.lock() {
        if guard.as_ref().is_some_and(Handle::is_dead) {
            guard.take();
            return;
        }
        let send_failed = if let Some(handle) = guard.as_mut()
            && handle.last_progress != pct
        {
            handle.last_progress = pct;
            handle
                .tx
                .send(Command::LauncherProgress(f64::from(pct) / 100.0))
                .is_err()
        } else {
            false
        };
        if send_failed {
            guard.take();
        }
    }
}

pub(super) fn take_action() -> Option<Action> {
    shared().actions.lock().ok()?.pop_front()
}

pub(super) fn shutdown() {
    if let Ok(mut guard) = TRAY.lock() {
        guard.take();
    }
}
