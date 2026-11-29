//! Native status menu. Callbacks queue navigation only; routing never runs inside AppKit.
use super::*;
use accounts::{Account, dollars};
use monitoring::{amount, rate};

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Entry {
    pub(super) title: String,
    pub(super) children: Vec<Entry>,
}
impl Entry {
    fn text(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            children: vec![],
        }
    }
    fn group(title: impl Into<String>, children: Vec<Self>) -> Self {
        Self {
            title: title.into(),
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
impl NextRoutes {
    fn fresh(&self, now: i64) -> bool {
        now >= self.at && now - self.at <= 15_000
    }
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
    fn menu_sections(&self) -> Vec<Entry> {
        let now = now_ms();
        let next = if self.routing_mode() == RoutingMode::Crew {
            vec![Entry::text("Crew decides next; Trogdor observes")]
        } else if self.routing_target.is_some() {
            vec![Entry::text("Routing mode changing; preview unavailable")]
        } else if let Some(routes) = &self.next_routes {
            if !routes.fresh(now) {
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
            Entry::group(
                "Transfer alerts",
                if self.routing_mode() == RoutingMode::Standalone {
                    self.next_routes.as_ref().map_or_else(
                        || vec![Entry::text("Checking active accounts…")],
                        |r| {
                            if !r.fresh(now) {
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
        ]
    }
    pub(super) fn menu_dashboard(&self) -> Dashboard {
        let now = now_ms();
        let mut items: Vec<(AccountCard, projections::SortInput)> = Vec::new();
        let mut burn_inputs: Vec<projections::AccountBurnInput> = Vec::new();
        let crew_snap_fresh = self
            .crew_inventory
            .as_ref()
            .or(self.crew_snapshot.as_ref())
            .is_some_and(|s| s.fresh(now));
        let private_snap_fresh = self
            .private_inventory
            .as_ref()
            .or(self.crew_snapshot.as_ref())
            .is_some_and(|s| s.fresh(now));
        for account in self.all_accounts() {
            let mut card = AccountCard {
                key: account.key(),
                provider: account.provider(),
                name: account.label(),
                owner: account.owner().into(),
                active: false,
                burning: false,
                live_rate: String::new(),
                headline: String::new(),
                detail: String::new(),
                history_label: String::new(),
                history: vec![],
                history_known: false,
                gauges: vec![],
            };
            let sort_input = match account {
                Account::Local(is_crew, a) => {
                    let snap_fresh = if is_crew {
                        crew_snap_fresh
                    } else {
                        private_snap_fresh
                    };
                    let fresh = snap_fresh && a.metrics.fresh(now);
                    let velocity = trogdor::analytics::finite_non_neg(a.metrics.velocity);
                    let burning = fresh && velocity > 0.0;
                    card.active = a.active || a.active_sessions > 0;
                    card.burning = burning;
                    if burning {
                        card.live_rate = format!("{}/m", rate(velocity));
                    }
                    card.headline = if burning {
                        format!(
                            "{} tok/min · {} / 24h",
                            rate(velocity),
                            amount(a.metrics.tokens_24h)
                        )
                    } else if a.metrics.last_activity.is_none() {
                        "Usage not reported".into()
                    } else {
                        format!("{} tokens / 24h", amount(a.metrics.tokens_24h))
                    };
                    card.detail = if fresh {
                        format!(
                            "{} tokens/min · {} sessions",
                            rate(velocity),
                            a.active_sessions
                        )
                    } else {
                        "Velocity unavailable · refresh needed".into()
                    };
                    if a.coverage.to_lowercase().contains("partial") {
                        card.detail.push_str(" · partial history");
                    }
                    card.history = a
                        .metrics
                        .minute_burn
                        .iter()
                        .take(60)
                        .map(|n| *n as f64)
                        .collect();
                    card.history_known =
                        a.metrics.last_activity.is_some() && !card.history.is_empty();
                    card.history_label = format!(
                        "Tokens / minute · last hour{}",
                        if fresh { "" } else { " · last known" }
                    );
                    card.gauges = accounts::quota_windows(a)
                        .into_iter()
                        .map(|(label, limit)| {
                            let percent = limit.and_then(|l| valid_percent(l.used_pct));
                            Gauge {
                                label: label.into(),
                                percent,
                                value: percent.map_or_else(
                                    || "Not reported".into(),
                                    |p| format!("{p:.1}% used"),
                                ),
                                note: limit.map_or_else(
                                    || "No allowance reported".into(),
                                    |l| {
                                        format!(
                                            "{} · {}{}",
                                            if l.fresh(now) {
                                                "Current"
                                            } else {
                                                "Last known"
                                            },
                                            monitoring::reset(l.reset_at, now),
                                            if l.local_budget {
                                                " · local budget"
                                            } else {
                                                ""
                                            }
                                        )
                                    },
                                ),
                                fresh: percent.is_some() && limit.is_some_and(|l| l.fresh(now)),
                            }
                        })
                        .collect();
                    burn_inputs.push(projections::AccountBurnInput {
                        key: card.key.clone(),
                        provider: card.provider.clone(),
                        label: card.name.clone(),
                        fresh,
                        velocity,
                        tokens_24h: a.metrics.tokens_24h,
                    });
                    projections::SortInput {
                        key: card.key.clone(),
                        provider: card.provider.clone(),
                        name: card.name.clone(),
                        is_cloud: false,
                        active: card.active,
                        active_sessions: a.active_sessions,
                        fresh,
                        live_velocity: velocity,
                        tokens_24h: a.metrics.tokens_24h,
                        last_activity: a.metrics.last_activity,
                    }
                }
                Account::Cloud => {
                    let o = &self.openrouter;
                    let key_fresh = now >= o.observed_at && o.fresh(now);
                    let credit_fresh =
                        o.credits_at > 0 && now >= o.credits_at && now - o.credits_at < 120_000;
                    card.headline = format!("{} credit remaining", dollars(o.balance()));
                    card.detail = format!(
                        "{} spent today · {}",
                        dollars(o.daily),
                        if key_fresh { "current" } else { "not current" }
                    );
                    if let Some((label, values)) = self.cloud_burn() {
                        card.history_label = label.into();
                        card.history = values.into_iter().rev().take(60).collect::<Vec<_>>();
                        card.history.reverse();
                        card.history_known = !card.history.is_empty();
                    } else {
                        card.history_label = "Spend history · waiting for observations".into();
                    }
                    card.gauges = vec![
                        Gauge {
                            label: "Account credit".into(),
                            value: dollars(o.balance()),
                            percent: accounts::capacity_percent(o.total_usage, o.total_credits),
                            fresh: credit_fresh,
                            note: format!(
                                "{} · gauge shows spent share",
                                if credit_fresh {
                                    "Current"
                                } else {
                                    "Last known / unavailable"
                                }
                            ),
                        },
                        Gauge {
                            label: "API-key budget".into(),
                            value: if o.key_has_no_cap() {
                                "No key cap".into()
                            } else {
                                dollars(o.remaining)
                            },
                            percent: accounts::capacity_percent(
                                o.limit.zip(o.remaining).map(|(l, r)| (l - r).max(0.)),
                                o.limit,
                            ),
                            fresh: key_fresh,
                            note: if o.key_has_no_cap() {
                                "Account credit still applies".into()
                            } else {
                                "Remaining · gauge shows used share".into()
                            },
                        },
                    ];
                    if !o.configured {
                        card.detail = "No accessible OpenRouter key · open account".into();
                    }
                    projections::SortInput {
                        key: card.key.clone(),
                        provider: card.provider.clone(),
                        name: card.name.clone(),
                        is_cloud: true,
                        active: false,
                        active_sessions: 0,
                        fresh: key_fresh,
                        live_velocity: 0.0,
                        tokens_24h: 0,
                        last_activity: None,
                    }
                }
            };
            items.push((card, sort_input));
        }
        items.sort_by(|(_, a), (_, b)| projections::compare_accounts(a, b));
        let cards: Vec<AccountCard> = items.into_iter().map(|(c, _)| c).collect();
        let usage_snap = self.usage_snapshot();
        let burn_breakdown =
            projections::burn_breakdown(&burn_inputs, usage_snap.as_ref(), cards.len(), now);
        let entries = self.menu_sections();
        let next = if self.routing_mode() == RoutingMode::Crew {
            "Crew selects the next account".into()
        } else if self.routing_target.is_some() {
            "Changing routing mode…".into()
        } else if let Some(r) = &self.next_routes {
            if r.fresh(now) {
                r.rows
                    .iter()
                    .filter(|(c, _, _)| *c == ClientKind::Trogdor)
                    .map(|(_, p, label)| format!("From {p}: {label}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                "Route preview expired · refresh required".into()
            }
        } else {
            "Checking the next eligible accounts…".into()
        };
        let live_burn = if self.args.demo {
            trogdor::analytics::finite_non_neg(self.live_burn())
        } else {
            burn_breakdown.total_live_velocity
        };
        Dashboard {
            theme: self.theme,
            heading: self.routing_header(),
            summary: format!(
                "{} active · {} account{} · {} tok/min",
                cards.iter().filter(|a| a.active).count(),
                cards.len(),
                if cards.len() == 1 { "" } else { "s" },
                rate(live_burn)
            ),
            next,
            next_label: if self.routing_mode() == RoutingMode::Crew {
                "NEXT ACCOUNT · CREW ROUTING"
            } else {
                "NEXT ACCOUNT · TROGDOR CONVERSATIONS"
            }
            .into(),
            burn_breakdown,
            accounts: cards,
            sections: entries,
        }
    }
    pub(super) fn handle_tray_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::TogglePanel => return self.toggle_tray_panel(),
            Action::Refresh => return self.update(Message::Refresh),
            _ => {}
        }
        let close = self.close_tray_panel();
        let page = match action {
            Action::Accounts | Action::Account(_) => Page::Accounts,
            Action::Routing => Page::Routing,
            Action::Handoffs => Page::Activity,
            Action::Settings => Page::Settings,
            Action::Refresh | Action::TogglePanel => unreachable!(),
        };
        let nav = self.update(Message::Navigate(page));
        if let Action::Account(key) = action {
            self.show_removed = false;
            self.account_filter.clear();
            let _ = self.update(Message::ProviderAccountLimits(key));
        }
        #[cfg(target_os = "macos")]
        native::activate();
        Task::batch([close, nav, iced::window::gain_focus(self.main_window)])
    }
    pub(super) fn menu_tick(&mut self) -> Task<Message> {
        if self.args.capture.is_some() {
            return Task::none();
        }
        #[cfg(target_os = "macos")]
        {
            if !self.menu_bar_enabled {
                native::disable();
                return Task::none();
            }
            let dashboard = self.menu_dashboard();
            native::update(true, &dashboard, false);
            if let Some(action) = native::take_action() {
                return self.handle_tray_action(action);
            }
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            if !self.menu_bar_enabled {
                native::shutdown();
                return Task::none();
            }
            let dashboard = self.menu_dashboard();
            let heat = (self
                .fire
                .intensity(dashboard.burn_breakdown.total_live_velocity)
                * 4.) as u8;
            native::update(true, &dashboard, heat);
            if let Some(action) = native::take_action() {
                return self.handle_tray_action(action);
            }
        }
        Task::none()
    }
}

pub(super) fn shutdown() {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    native::shutdown();
}

fn valid_percent(value: f64) -> Option<f64> {
    (value.is_finite() && (0.0..=100.0).contains(&value)).then_some(value)
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Gauge {
    pub(super) label: String,
    pub(super) value: String,
    pub(super) note: String,
    pub(super) percent: Option<f64>,
    pub(super) fresh: bool,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct AccountCard {
    pub(super) key: String,
    pub(super) provider: String,
    pub(super) name: String,
    pub(super) owner: String,
    pub(super) active: bool,
    pub(super) burning: bool,
    pub(super) live_rate: String,
    pub(super) headline: String,
    pub(super) detail: String,
    pub(super) history_label: String,
    pub(super) history: Vec<f64>,
    pub(super) history_known: bool,
    pub(super) gauges: Vec<Gauge>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Dashboard {
    pub(super) theme: DesktopTheme,
    pub(super) heading: String,
    pub(super) summary: String,
    pub(super) next: String,
    pub(super) next_label: String,
    pub(super) burn_breakdown: projections::BurnBreakdown,
    pub(super) accounts: Vec<AccountCard>,
    pub(super) sections: Vec<Entry>,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    TogglePanel,
    Accounts,
    Routing,
    Handoffs,
    Settings,
    Refresh,
    Account(String),
}

#[cfg(target_os = "macos")]
#[path = "status_panel.rs"]
pub(super) mod native;

#[cfg(target_os = "windows")]
#[path = "tray_windows.rs"]
pub(super) mod native;

#[cfg(target_os = "linux")]
#[path = "tray_linux.rs"]
pub(super) mod native;
