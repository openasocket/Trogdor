//! Native status menu. Callbacks queue navigation only; routing never runs inside AppKit.
use super::*;
use accounts::{Account, dollars, quota_summary};
use monitoring::{amount, rate};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Entry {
    title: String,
    action: usize,
    children: Vec<Entry>,
}
impl Entry {
    fn text(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            action: 0,
            children: vec![],
        }
    }
    fn action(title: &str, action: usize) -> Self {
        Self {
            title: title.into(),
            action,
            children: vec![],
        }
    }
    fn group(title: impl Into<String>, children: Vec<Self>) -> Self {
        Self {
            title: title.into(),
            action: 0,
            children,
        }
    }
}
#[derive(Debug, Clone)]
pub(super) struct NextRoutes {
    pub at: i64,
    pub rows: Vec<(ClientKind, Provider, String)>,
    pub warnings: Vec<(String, String)>,
}
pub(super) fn next_routes(store: &Store) -> NextRoutes {
    let mut rows = vec![];
    for client in ClientKind::ALL {
        for provider in Provider::ALL {
            let label = match trogdor::routing::preview_next(store, client, provider) {
                Ok((plan, _)) => format!(
                    "{} · {}{}",
                    plan.provider,
                    plan.account,
                    if plan.requires_approval {
                        " · review required"
                    } else {
                        ""
                    }
                ),
                Err(_) => "No eligible permitted account".into(),
            };
            rows.push((client, provider, label));
        }
    }
    let warnings = store.snapshot(now_ms()).map(|snapshot| snapshot.accounts.iter()
        .filter(|a| (a.active || a.sessions > 0) && (a.readiness != Readiness::Ready || !snapshot.policy.permits(a.account.provider)))
        .map(|a| {
            let reason = if snapshot.policy.permits(a.account.provider) {
                a.readiness.to_string()
            } else { "Provider excluded".into() };
            (format!("{}:{}:{reason}",a.account.provider,a.account.id),
            format!("{} · {} needs attention ({reason}). Review a transfer in Routing. Existing native sessions remain pinned; nothing was replayed.",a.account.provider,a.account.id))
        }).collect()).unwrap_or_default();
    NextRoutes {
        at: now_ms(),
        rows,
        warnings,
    }
}
impl App {
    pub(super) fn load_routes(&mut self) -> Task<Message> {
        if self.routing_mode() != RoutingMode::Standalone || self.routes_polling {
            return Task::none();
        }
        self.routes_polling = true;
        let store = self.store.clone();
        let epoch = self.mode_epoch;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || next_routes(&store))
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| Message::NextRoutes(epoch, result),
        )
    }
    pub(super) fn menu_entries(&self) -> Vec<Entry> {
        let now = now_ms();
        let mut groups: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
        let mut active = 0;
        for account in self.all_accounts() {
            let (title, children) = match account {
                Account::Local(_, a) => {
                    let running = a.active || a.active_sessions > 0;
                    active += usize::from(running);
                    let mut children = vec![
                        Entry::text(format!(
                            "{} · {} sessions",
                            account.owner(),
                            a.active_sessions
                        )),
                        Entry::text(if a.metrics.last_activity.is_none() {
                            "Usage not reported".into()
                        } else {
                            format!(
                                "{} tokens / 24h · {}",
                                amount(a.metrics.tokens_24h),
                                if a.metrics.fresh(now) {
                                    format!("{} /min", rate(a.metrics.velocity))
                                } else {
                                    "velocity unavailable".into()
                                }
                            )
                        }),
                        Entry::text(quota_summary(a, now)),
                    ];
                    for limit in &a.limits {
                        children.push(Entry::text(format!(
                            "{}: {:.1}% used · {}",
                            limit.label,
                            limit.used_pct,
                            if limit.fresh(now) {
                                "current"
                            } else {
                                "last known"
                            }
                        )));
                    }
                    (
                        format!("{}{}", if running { "● " } else { "" }, a.label),
                        children,
                    )
                }
                Account::Cloud => (
                    "OpenRouter".into(),
                    vec![
                        Entry::text(format!(
                            "Account credit: {}",
                            dollars(self.openrouter.balance())
                        )),
                        Entry::text(format!(
                            "Key spend today: {}",
                            dollars(self.openrouter.daily)
                        )),
                        Entry::text(accounts::model_count(&self.openrouter)),
                    ],
                ),
            };
            groups
                .entry(account.provider())
                .or_default()
                .push(Entry::group(title, children));
        }
        let accounts = groups
            .into_iter()
            .map(|(p, entries)| Entry::group(appearance::provider_name(&p), entries))
            .collect();
        let next = if self.routing_mode() == RoutingMode::Crew {
            vec![Entry::text("Crew decides next; Trogdor observes")]
        } else if self.routing_target.is_some() {
            vec![Entry::text("Routing mode changing; preview unavailable")]
        } else if let Some(routes) = &self.next_routes {
            if now.saturating_sub(routes.at) > 15_000 {
                vec![Entry::text("Preview expired · refresh required")]
            } else {
                ClientKind::ALL
                    .into_iter()
                    .map(|client| {
                        Entry::group(
                            client.to_string(),
                            routes
                                .rows
                                .iter()
                                .filter(|(c, _, _)| *c == client)
                                .map(|(_, p, label)| Entry::text(format!("From {p}: {label}")))
                                .collect(),
                        )
                    })
                    .collect()
            }
        } else {
            vec![Entry::text("Checking eligible accounts…")]
        };
        vec![
            Entry::text(self.routing_header()),
            Entry::text(format!(
                "{active} active accounts · {:.0} observed tokens/min",
                self.live_burn()
            )),
            Entry::group("All accounts · usage & limits", accounts),
            Entry::group(
                "Transfer alerts",
                if self.routing_mode() == RoutingMode::Standalone {
                    self.next_routes.as_ref().map_or_else(
                        || vec![Entry::text("Checking active accounts…")],
                        |r| {
                            if now.saturating_sub(r.at) > 15_000 {
                                return vec![Entry::text("Status expired · refresh required")];
                            }
                            if r.warnings.is_empty() {
                                return vec![Entry::text("No account needs a transfer review")];
                            }
                            r.warnings
                                .iter()
                                .map(|(_, message)| Entry::text(message))
                                .collect()
                        },
                    )
                } else {
                    vec![Entry::text("Crew owns transfer notifications")]
                },
            ),
            Entry::group("Next account · provisional by client", next),
            Entry::action("Open accounts", 1),
            Entry::action("Routing & review transfers", 2),
            Entry::action("Handoff activity", 3),
            Entry::action("Settings", 4),
        ]
    }
    pub(super) fn menu_tick(&mut self) -> Task<Message> {
        if self.args.capture.is_some() {
            return Task::none();
        }
        let entries = self.menu_entries();
        #[cfg(not(target_os = "macos"))]
        let _ = entries;
        #[cfg(target_os = "macos")]
        {
            native::update(self.menu_bar_enabled, &entries, false);
            if let Some(page) = native::take_action().and_then(|action| match action {
                1 => Some(Page::Accounts),
                2 => Some(Page::Routing),
                3 => Some(Page::Activity),
                4 => Some(Page::Settings),
                _ => None,
            }) {
                let nav = self.update(Message::Navigate(page));
                native::activate();
                return Task::batch([
                    nav,
                    iced::window::latest().and_then(iced::window::gain_focus),
                ]);
            }
        }
        Task::none()
    }
}

#[cfg(target_os = "macos")]
pub(super) mod native {
    use super::Entry;
    use objc2::{
        ClassType, msg_send, msg_send_id,
        rc::Retained,
        runtime::{AnyClass, AnyObject, ClassBuilder, Sel},
        sel,
    };
    use objc2_app_kit::{NSApplication, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem};
    use objc2_foundation::{MainThreadMarker, NSObject, NSSize, NSString};
    use std::{
        cell::RefCell,
        sync::{
            OnceLock,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };
    static ACTION: AtomicUsize = AtomicUsize::new(0);
    static OPEN: AtomicBool = AtomicBool::new(false);
    thread_local! {static MENU:RefCell<Option<NativeMenu>>=const{RefCell::new(None)};}
    struct NativeMenu {
        item: Retained<NSStatusItem>,
        target: Retained<AnyObject>,
        menu: Retained<NSMenu>,
        entries: Vec<Entry>,
    }
    impl Drop for NativeMenu {
        fn drop(&mut self) {
            if MainThreadMarker::new().is_some() {
                unsafe {
                    NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
                }
            }
        }
    }
    extern "C" fn clicked(_: *mut AnyObject, _: Sel, sender: *mut AnyObject) {
        let tag: isize = unsafe { msg_send![sender, tag] };
        if (1..=4).contains(&tag) {
            ACTION.store(tag as usize, Ordering::Relaxed);
        }
    }
    extern "C" fn opened(_: *mut AnyObject, _: Sel, _: *mut AnyObject) {
        OPEN.store(true, Ordering::Relaxed);
    }
    extern "C" fn closed(_: *mut AnyObject, _: Sel, _: *mut AnyObject) {
        OPEN.store(false, Ordering::Relaxed);
    }
    fn target() -> Retained<AnyObject> {
        static CLASS: OnceLock<&AnyClass> = OnceLock::new();
        let class = CLASS.get_or_init(|| {
            let mut b = ClassBuilder::new("TrogdorStatusActions", NSObject::class())
                .expect("unique status target");
            // Each callback exactly matches AppKit's void(id, SEL, id) action/delegate ABI.
            unsafe {
                b.add_method(
                    sel!(trogdorSelect:),
                    clicked as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
                );
                b.add_method(
                    sel!(menuWillOpen:),
                    opened as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
                );
                b.add_method(
                    sel!(menuDidClose:),
                    closed as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
                );
            }
            b.register()
        });
        unsafe { msg_send_id![*class, new] }
    }
    fn build(
        entries: &[Entry],
        target: &AnyObject,
        main: MainThreadMarker,
        root: bool,
    ) -> Retained<NSMenu> {
        // AppKit objects are created and mutated only with a current main-thread marker.
        unsafe {
            let menu =
                NSMenu::initWithTitle(main.alloc::<NSMenu>(), &NSString::from_str("Trogdor"));
            menu.setAutoenablesItems(false);
            // Only the root controls tracking. Closing a submenu must not unlock a
            // rebuild while its parent is still open.
            if root {
                let _: () = msg_send![&*menu,setDelegate:target];
            }
            for entry in entries {
                let title: String = entry
                    .title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(220)
                    .collect();
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                    main.alloc::<NSMenuItem>(),
                    &NSString::from_str(&title),
                    (entry.action > 0).then_some(sel!(trogdorSelect:)),
                    &NSString::from_str(""),
                );
                item.setEnabled(entry.action > 0 || !entry.children.is_empty());
                item.setTag(entry.action as isize);
                if entry.action > 0 {
                    item.setTarget(Some(target));
                }
                if !entry.children.is_empty() {
                    item.setSubmenu(Some(&build(&entry.children, target, main, false)));
                }
                menu.addItem(&item);
            }
            menu
        }
    }
    pub fn update(enabled: bool, entries: &[Entry], hidden: bool) {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        if OPEN.load(Ordering::Relaxed) {
            return;
        }
        MENU.with(|state| {
            let mut state=state.borrow_mut();
            if !enabled {state.take();return;}
            if state.as_ref().is_some_and(|m|m.entries==entries){return;}
            if let Some(m)=state.as_mut(){m.menu=build(entries,&m.target,main,true);unsafe{m.item.setMenu(Some(&m.menu));}m.entries=entries.to_vec();return;}
            let target=target();let menu=build(entries,&target,main,true);
            unsafe {
                let item=NSStatusBar::systemStatusBar().statusItemWithLength(-2.);
                item.setVisible(!hidden);
                if let Some(button)=item.button(main) {
                    if let Some(image)=NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("flame.fill"),Some(&NSString::from_str("Trogdor account and routing status"))) {
                        image.setSize(NSSize::new(18.,18.));image.setTemplate(true);button.setImage(Some(&image));
                    } else {button.setTitle(&NSString::from_str("T"));}
                    button.setToolTip(Some(&NSString::from_str("Trogdor · accounts, usage and next routes")));
                }
                item.setMenu(Some(&menu));
                *state=Some(NativeMenu{item,target,menu,entries:entries.to_vec()});
            }
        });
    }
    pub fn take_action() -> Option<usize> {
        let n = ACTION.swap(0, Ordering::Relaxed);
        (n > 0).then_some(n)
    }
    pub fn activate() {
        if let Some(main) = MainThreadMarker::new() {
            unsafe {
                NSApplication::sharedApplication(main).activate();
            }
        }
    }
    pub fn verify(entries: &[Entry]) {
        update(true, entries, true);
        MENU.with(|state| {
            let state = state.borrow();
            let m = state.as_ref().expect("native menu on main thread");
            unsafe {
                assert_eq!(m.menu.numberOfItems(), entries.len() as isize);
                m.menu
                    .performActionForItemAtIndex((entries.len() - 1) as isize);
                let _: () = msg_send![&*m.target, menuWillOpen: &*m.menu];
            }
        });
        assert_eq!(take_action(), Some(4));
        update(false, entries, true);
        MENU.with(|state| {
            let state = state.borrow();
            let m = state.as_ref().expect("menu retained while tracking");
            unsafe {
                let _: () = msg_send![&*m.target, menuDidClose: &*m.menu];
            }
        });
        update(false, entries, true);
        MENU.with(|state| assert!(state.borrow().is_none()));
        println!(
            "Native menu: {} top-level entries; Settings action delivered; tracking defers removal; status item removed",
            entries.len()
        );
    }
}
