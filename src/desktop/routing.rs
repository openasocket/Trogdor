use super::*;
use iced::{
    Fill,
    widget::{button, column, text, toggler},
};
use std::sync::{Arc, Mutex};
use trogdor::crew::{Availability, Locations};

#[derive(Debug)]
pub(super) struct Transition {
    pub epoch: u64,
    pub mode: RoutingMode,
    pub error: Option<String>,
    pub monitor: Mutex<Option<service::Embedded>>,
}

pub(super) fn initial_mode(
    standalone: bool,
    explicit_crew: bool,
    saved: Option<RoutingMode>,
    detected: bool,
) -> RoutingMode {
    if standalone {
        RoutingMode::Standalone
    } else if explicit_crew {
        RoutingMode::Crew
    } else {
        saved.unwrap_or(if detected {
            RoutingMode::Crew
        } else {
            RoutingMode::Standalone
        })
    }
}

impl Transition {
    // Runs on a blocking worker: joins the former monitor before starting another.
    pub fn run(
        store: &Store,
        from: RoutingMode,
        to: RoutingMode,
        locations: Option<&Locations>,
        prior: Option<service::Embedded>,
        live: bool,
        epoch: u64,
    ) -> Self {
        let had_monitor = prior.is_some();
        let mut monitor = prior;
        if to == RoutingMode::Crew && !locations.is_some_and(|l| Availability::inspect(l).detected)
        {
            return Self {
                epoch,
                mode: from,
                error: Some(
                    "Crew is no longer available. The current routing mode was kept.".into(),
                ),
                monitor: Mutex::new(monitor),
            };
        }
        let result = (|| -> anyhow::Result<()> {
            monitor.take(); // Drop joins; no probes remain when Crew mode is committed.
            if to == RoutingMode::Standalone && live {
                monitor = Some(service::Embedded::start(store.clone())?);
            }
            // Hold the exclusive lock through the Crew commit; a separately started
            // Trogdor monitor must not be mistaken for an inactive routing engine.
            let _ownership = if to == RoutingMode::Crew && live {
                Some(service::lock(store)?)
            } else {
                None
            };
            store.save_routing_mode(to)?;
            Ok(())
        })();
        let (mode, error) = match result {
            Ok(()) => (to, None),
            Err(_) => {
                monitor.take();
                let restored = !had_monitor
                    || !live
                    || match service::Embedded::start(store.clone()) {
                        Ok(m) => {
                            monitor = Some(m);
                            true
                        }
                        Err(_) => false,
                    };
                (from, Some(if restored {
                    "Routing mode could not be changed. The previous mode was kept. Check Crew availability, folder permissions and other Trogdor monitors, then retry."
                } else {
                    "Routing mode could not be changed. The previous mode was kept, but its monitor could not restart. Use Start monitor to retry."
                }.into()))
            }
        };
        Self {
            epoch,
            mode,
            error,
            monitor: Mutex::new(monitor),
        }
    }
}

impl App {
    pub(super) fn routing_mode(&self) -> RoutingMode {
        self.mode
    }
    pub(super) fn routing_header(&self) -> String {
        if let Some(target) = self.routing_target {
            return format!("Switching to {target}…");
        }
        match self.routing_mode() {
            RoutingMode::Crew => format!(
                "Crew mode · {}",
                match self.crew_availability.running {
                    _ if !self.crew_availability.detected => "unavailable",
                    Some(true) => "process running",
                    Some(false) => "not running",
                    None => "runtime unconfirmed",
                }
            ),
            RoutingMode::Standalone => {
                let status = match &self.snapshot {
                    None => "checking accounts",
                    Some(s) if s.accounts.is_empty() => "account setup needed",
                    Some(s) if s.policy.paused => "routing paused",
                    Some(s) if !s.service_running() => "monitor stopped",
                    Some(s)
                        if !s.accounts.iter().any(|a| {
                            a.readiness == Readiness::Ready && s.policy.permits(a.account.provider)
                        }) =>
                    {
                        "waiting for eligible capacity"
                    }
                    Some(_) => "owns account handoffs",
                };
                format!("Trogdor mode · {status}")
            }
        }
    }
    fn routing_locked(&self) -> bool {
        self.routing_target.is_some()
            || self.monitor_starting
            || self.busy
            || self.handoff_busy
            || self.setup.is_some()
            || self.policy_edited
            || self.budget_edit.is_some()
            || self.args.demo
    }
    pub(super) fn crew_mode_toggle(&self) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);
        let crew = self.routing_mode() == RoutingMode::Crew;
        let mut toggle = toggler(crew)
            .label(if self.routing_target.is_some() {
                "Changing mode…"
            } else if crew {
                "Crew mode ON"
            } else {
                "Crew mode OFF"
            })
            .size(22)
            .text_size(12)
            .spacing(8)
            .style(move |_, status| {
                let is_toggled = matches!(
                    status,
                    toggler::Status::Active { is_toggled: true }
                        | toggler::Status::Hovered { is_toggled: true }
                        | toggler::Status::Disabled { is_toggled: true }
                );
                let disabled = matches!(status, toggler::Status::Disabled { .. });
                toggler::Style {
                    background: if is_toggled { c.accent } else { c.well }.into(),
                    background_border_width: 1.0,
                    background_border_color: if is_toggled { c.accent } else { c.line },
                    foreground: if is_toggled {
                        iced::Color::WHITE
                    } else if disabled {
                        c.muted
                    } else {
                        c.ink
                    }
                    .into(),
                    foreground_border_width: 0.0,
                    foreground_border_color: iced::Color::TRANSPARENT,
                    text_color: Some(if disabled { c.muted } else { c.ink }),
                    border_radius: Some(11.0.into()),
                    padding_ratio: 0.14,
                }
            });
        if !self.routing_locked() && (crew || self.crew_availability.detected) {
            toggle = toggle.on_toggle(Message::UseCrewRouting);
        }
        toggle.into()
    }
    pub(super) fn routing_controls(&self, compact: bool) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);
        let crew = self.routing_mode() == RoutingMode::Crew;
        let toggle = self.crew_mode_toggle();
        let needs_accounts = !crew
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.accounts.is_empty());
        if compact {
            let mut controls = column![
                text("Routing engine").size(18),
                text(self.routing_header()).size(12).color(c.accent),
                toggle,
                text(if crew {
                    "Crew owns account and context handoffs."
                } else {
                    "Trogdor owns account selection and context transfer for managed turns."
                })
                .size(12)
                .color(c.muted),
            ]
            .spacing(8);
            if needs_accounts {
                controls = controls.push(
                    button("Connect accounts")
                        .padding(10)
                        .style(appearance::secondary)
                        .on_press_maybe((!self.routing_locked()).then_some(Message::OpenSetup)),
                );
            }
            return controls.into();
        }
        let guidance = if self.routing_target.is_some() {
            Some("Changing mode…")
        } else if self.monitor_starting {
            Some("Preparing the monitor…")
        } else if self.busy || self.setup.is_some() {
            Some("Finish the current action before changing engines.")
        } else if self.policy_edited || self.budget_edit.is_some() {
            Some("Save or cancel your edits before changing engines.")
        } else if self.args.demo {
            Some("Routing changes are disabled for sample accounts.")
        } else if crew && self.crew_availability.running != Some(true) {
            Some("Waiting for Crew. Trogdor will not take over automatically.")
        } else {
            None
        };
        let mut controls = column![
            text("Routing engine").size(20),
            text(self.routing_header()).size(15).color(c.accent),
            toggle,
            text(self.crew_availability.label()).size(12).color(c.muted),
            text(if crew {
                "Crew owns routing and context handoffs. Trogdor monitors."
            } else {
                "Trogdor chooses accounts and carries saved context between managed turns."
            })
            .size(12)
            .color(c.muted),
        ]
        .spacing(10)
        .width(Fill);
        if let Some(guidance) = guidance {
            controls = controls.push(text(guidance).size(12).color(c.muted));
        }
        if needs_accounts {
            controls = controls
                .push(text("Connect accounts to route work. Monitored Crew accounts stay with Crew until imported.").size(12).color(c.accent))
                .push(button("Connect accounts").padding(10).style(appearance::secondary)
                    .on_press_maybe((!self.routing_locked()).then_some(Message::OpenSetup)));
        }
        controls.into()
    }
    pub(super) fn change_routing(&mut self, use_crew: bool) -> Task<Message> {
        let to = if use_crew {
            RoutingMode::Crew
        } else {
            RoutingMode::Standalone
        };
        let from = self.routing_mode();
        if self.routing_locked() {
            self.error = Some("Finish the current action and save or cancel edits before changing routing engines.".into());
            return Task::none();
        }
        if to == RoutingMode::Crew
            && (!self.crew_availability.detected || self.crew_candidate.is_none())
        {
            self.error = Some(
                "Crew is not detected. Install Crew, then refresh to enable its integration."
                    .into(),
            );
            return Task::none();
        }
        if to == from {
            return Task::none();
        }
        self.routing_target = Some(to);
        self.busy = true;
        self.mode_epoch += 1;
        self.polling = false;
        self.usage_polling = false;
        self.error = None;
        let (store, prior, locations, epoch, live) = (
            self.store.clone(),
            self.embedded.take(),
            self.crew_candidate.clone(),
            self.mode_epoch,
            self.args.capture.is_none(),
        );
        Task::perform(
            async move {
                // A single outcome owns the monitor, even if the window closes during a switch.
                tokio::task::spawn_blocking(move || {
                    Transition::run(&store, from, to, locations.as_ref(), prior, live, epoch)
                })
                .await
                .map(Arc::new)
                .map_err(|_| {
                    "Routing change stopped unexpectedly. Reopen Trogdor before routing new work."
                        .to_string()
                })
            },
            Message::RoutingChanged,
        )
    }
    pub(super) fn check_crew(&mut self) -> Task<Message> {
        if self.availability_polling {
            return Task::none();
        }
        if let Some(status) = self.args.capture_crew_status {
            return Task::done(Message::CrewAvailability(Availability {
                detected: !matches!(status, CaptureCrewStatus::Missing),
                running: match status {
                    CaptureCrewStatus::Running => Some(true),
                    CaptureCrewStatus::Stopped | CaptureCrewStatus::Missing => Some(false),
                    CaptureCrewStatus::Unknown => None,
                },
            }));
        }
        let Some(locations) = self.crew_candidate.clone() else {
            return Task::none();
        };
        self.availability_polling = true;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || Availability::inspect(&locations))
                    .await
                    .unwrap_or_default()
            },
            Message::CrewAvailability,
        )
    }
}

impl App {
    pub(super) fn client_policy_view(
        &self,
        s: &Snapshot,
        c: appearance::Colors,
    ) -> Element<'_, Message> {
        use appearance::{panel, primary, secondary};
        use iced::widget::{checkbox, pick_list, row};
        let mut providers = column![
            text("Allowed providers").size(22),
            text("Applies to all Trogdor-managed launches and turns.")
                .size(12)
                .color(c.muted)
        ]
        .spacing(14);
        for provider in Provider::ALL {
            providers = providers.push(
                checkbox(s.policy.permits(provider))
                    .label(appearance::provider_name(provider.as_str()))
                    .on_toggle_maybe(
                        (!self.busy).then_some(move |v| Message::ProviderIncluded(provider, v)),
                    ),
            );
        }
        let rule = s.policy.client_rule(self.rule_client, self.rule_source);
        let mut rules = column![
            text("Routing by client").size(22),
            row![
                pick_list(ClientKind::ALL, Some(self.rule_client), Message::RuleClient)
                    .padding(10)
                    .width(Fill),
                pick_list(Provider::ALL, Some(self.rule_source), Message::RuleSource)
                    .padding(10)
                    .width(Fill)
            ]
            .spacing(10),
            text("This source provider may send the next managed turn to:").size(12),
        ]
        .spacing(12);
        for provider in Provider::ALL {
            rules = rules.push(
                checkbox(rule.targets.contains(&provider))
                    .label(format!(
                        "{}{}",
                        appearance::provider_name(provider.as_str()),
                        if s.policy.permits(provider) {
                            ""
                        } else {
                            " · globally excluded"
                        }
                    ))
                    .on_toggle_maybe(
                        (!self.busy).then_some(move |v| Message::RuleTarget(provider, v)),
                    ),
            );
        }
        rules = rules.push(
            checkbox(rule.confirm)
                .label("Review same-provider account changes")
                .on_toggle_maybe((!self.busy).then_some(Message::RuleConfirm)),
        );
        if rule.targets.is_empty() {
            rules = rules.push(
                text("No destinations selected — routing is blocked for this source/client.")
                    .size(12)
                    .color(c.negative),
            );
        }
        rules = rules.push(
            button("Review transfer in Trogdor")
                .padding(10)
                .style(primary)
                .on_press_maybe((!self.busy).then_some(Message::OpenChat)),
        );
        column![
            button("← Limits & strategy")
                .padding(10)
                .style(secondary)
                .on_press(Message::RoutingClients(false)),
            row![
                panel(providers, c).width(280).height(Fill),
                panel(rules, c).width(Fill).height(Fill)
            ]
            .spacing(14)
            .height(Fill)
        ]
        .spacing(10)
        .height(Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn another_monitor_owner_blocks_switching_in_either_direction() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let config = dir.path().join("crew");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("registry.json"), b"{}").unwrap();
        let locations = Locations::new(dir.path().into(), config);
        let _other_owner = service::lock(&store).unwrap();
        for (from, to) in [
            (RoutingMode::Crew, RoutingMode::Standalone),
            (RoutingMode::Standalone, RoutingMode::Crew),
        ] {
            store.save_routing_mode(from).unwrap();
            let result = Transition::run(&store, from, to, Some(&locations), None, true, 1);
            assert!(result.error.is_some());
            assert_eq!(result.mode, from);
            assert_eq!(store.routing_mode().unwrap(), Some(from));
            assert!(result.monitor.lock().unwrap().is_none());
        }
    }
    #[test]
    fn startup_respects_saved_choice_and_never_falls_back_when_crew_disappears() {
        assert_eq!(initial_mode(false, false, None, true), RoutingMode::Crew);
        assert_eq!(
            initial_mode(false, false, None, false),
            RoutingMode::Standalone
        );
        assert_eq!(
            initial_mode(false, false, Some(RoutingMode::Standalone), true),
            RoutingMode::Standalone
        );
        assert_eq!(
            initial_mode(false, false, Some(RoutingMode::Crew), false),
            RoutingMode::Crew
        );
        assert_eq!(
            initial_mode(true, false, Some(RoutingMode::Crew), true),
            RoutingMode::Standalone
        );
        assert_eq!(
            initial_mode(false, true, Some(RoutingMode::Standalone), true),
            RoutingMode::Crew
        );
    }
    #[test]
    fn engine_change_relinquishes_monitor_and_preserves_crew_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let config = dir.path().join("crew");
        std::fs::create_dir_all(&config).unwrap();
        let registry = config.join("registry.json");
        std::fs::write(&registry, b"{}").unwrap();
        let locations = Locations::new(dir.path().into(), config.clone());
        let monitor = service::Embedded::start(store.clone()).unwrap();
        assert!(service::lock(&store).is_err());
        let switched = Transition::run(
            &store,
            RoutingMode::Standalone,
            RoutingMode::Crew,
            Some(&locations),
            Some(monitor),
            true,
            1,
        );
        assert!(switched.error.is_none());
        assert_eq!(store.routing_mode().unwrap(), Some(RoutingMode::Crew));
        assert!(switched.monitor.lock().unwrap().is_none());
        assert!(service::lock(&store).is_ok());
        assert_eq!(std::fs::read(&registry).unwrap(), b"{}");
        assert_eq!(std::fs::read_dir(config).unwrap().count(), 1);
        let switched = Transition::run(
            &store,
            RoutingMode::Crew,
            RoutingMode::Standalone,
            None,
            None,
            true,
            2,
        );
        assert!(switched.error.is_none());
        assert_eq!(store.routing_mode().unwrap(), Some(RoutingMode::Standalone));
        assert!(service::lock(&store).is_err());
        drop(switched);
        assert!(service::lock(&store).is_ok());
    }
    #[test]
    fn failed_save_rolls_back_mode_and_restores_the_previous_monitor() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        store.save_routing_mode(RoutingMode::Standalone).unwrap();
        let config = dir.path().join("crew");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("registry.json"), b"{}").unwrap();
        let locations = Locations::new(dir.path().into(), config);
        let db = rusqlite::Connection::open(store.root.join("state.sqlite3")).unwrap();
        db.execute_batch("CREATE TRIGGER reject_mode BEFORE INSERT ON metadata WHEN NEW.name='routing-mode' BEGIN SELECT RAISE(ABORT,'fixture write failure'); END;").unwrap();
        let monitor = service::Embedded::start(store.clone()).unwrap();
        let result = Transition::run(
            &store,
            RoutingMode::Standalone,
            RoutingMode::Crew,
            Some(&locations),
            Some(monitor),
            true,
            1,
        );
        assert!(result.error.is_some());
        assert_eq!(result.mode, RoutingMode::Standalone);
        assert_eq!(store.routing_mode().unwrap(), Some(RoutingMode::Standalone));
        assert!(result.monitor.lock().unwrap().is_some());
        assert!(service::lock(&store).is_err());
        drop(result);
        assert!(service::lock(&store).is_ok());
    }
    #[test]
    fn unavailable_crew_keeps_the_existing_monitor_and_selection() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.save_routing_mode(RoutingMode::Standalone).unwrap();
        let monitor = service::Embedded::start(store.clone()).unwrap();
        let result = Transition::run(
            &store,
            RoutingMode::Standalone,
            RoutingMode::Crew,
            None,
            Some(monitor),
            true,
            1,
        );
        assert!(
            result
                .error
                .as_ref()
                .unwrap()
                .contains("no longer available")
        );
        assert!(result.monitor.lock().unwrap().is_some());
        assert!(service::lock(&store).is_err());
        assert_eq!(store.routing_mode().unwrap(), Some(RoutingMode::Standalone));
    }
}
