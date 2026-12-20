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
            || self.handoff_summarizing
            || self.host_mutation_busy()
            || self.setup.is_some()
            || self.routing_modal.is_some()
            || self.policy_edited
            || self.handoff_draft_dirty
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
        } else if self.busy || self.handoff_busy || self.handoff_summarizing || self.setup.is_some()
        {
            Some("Finish the current action before changing engines.")
        } else if self.policy_edited || self.handoff_draft_dirty || self.budget_edit.is_some() {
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

fn wrap_lock_tip<'a>(
    el: impl Into<Element<'a, Message>>,
    lock_reason: Option<&str>,
    c: appearance::Colors,
) -> Element<'a, Message> {
    let el = el.into();
    match lock_reason {
        Some(reason) => appearance::tip(el, reason, iced::widget::tooltip::Position::Top, c),
        None => el,
    }
}

impl App {
    pub(super) fn policy_mutation_lock_reason(&self) -> Option<&'static str> {
        if self.args.demo {
            Some("Demo mode is read-only — launch Trogdor without --demo to save policy changes.")
        } else if self.busy || self.host_mutation_busy() {
            Some("Wait for the active host or policy update to finish.")
        } else {
            None
        }
    }

    pub(super) fn client_policy_view<'a>(
        &'a self,
        s: &'a Snapshot,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        use appearance::{panel, primary, secondary};
        use iced::widget::{checkbox, pick_list, row};
        let lock_reason = self.policy_mutation_lock_reason();
        let can_mutate = lock_reason.is_none();
        let wrap_lock = |el: Element<'a, Message>| -> Element<'a, Message> {
            wrap_lock_tip(el, lock_reason, c)
        };
        let mut providers = column![
            text("Allowed providers").size(22),
            text("Applies to all Trogdor-managed launches and turns.")
                .size(12)
                .color(c.muted)
        ]
        .spacing(14);
        for provider in Provider::ALL {
            providers = providers.push(wrap_lock(
                checkbox(s.policy.permits(provider))
                    .label(appearance::provider_name(provider.as_str()))
                    .style(appearance::checkbox_style)
                    .on_toggle_maybe(
                        can_mutate.then_some(move |v| Message::ProviderIncluded(provider, v)),
                    )
                    .into(),
            ));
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
            rules = rules.push(wrap_lock(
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
                    .style(appearance::checkbox_style)
                    .on_toggle_maybe(
                        can_mutate.then_some(move |v| Message::RuleTarget(provider, v)),
                    )
                    .into(),
            ));
        }
        rules = rules.push(wrap_lock(
            checkbox(rule.confirm)
                .label("Review same-provider account changes")
                .style(appearance::checkbox_style)
                .on_toggle_maybe(can_mutate.then_some(Message::RuleConfirm))
                .into(),
        ));
        if rule.targets.is_empty() {
            rules = rules.push(
                text("No destinations selected — routing is blocked for this source/client.")
                    .size(12)
                    .color(c.negative),
            );
        }
        rules = rules.push(wrap_lock(
            button("Review transfer in Trogdor")
                .padding(10)
                .style(primary)
                .on_press_maybe(can_mutate.then_some(Message::OpenChat))
                .into(),
        ));
        column![
            button("← Routing & handoff")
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

/// Action messages for the unified Routing screen's two distinct configuration sub-modals.
#[derive(Debug, Clone)]
pub(super) enum RoutingModalAction {
    OpenRotation(RoutingProvider),
    OpenHandoffChains(Option<RoutingProvider>),
    Close,
    RotationThreshold(String),
    RotationStrategy(Strategy),
    RotationPin(String),
    RotationUnpin(String),
    RotationMove(usize, i8),
    RotationResetOrder,
    RotationScope(HandoffScopeChoice),
    RotationEditChains,
    SaveRotation,
    ChainSelect(String),
    ChainNew,
    ChainName(String),
    ChainConfirm(bool),
    ChainAddStage(RoutingProvider),
    ChainRemoveStage(usize),
    ChainMoveStage(usize, i8),
    ChainStageAll(usize),
    ChainStageMaxToggle(usize),
    ChainStageCountDelta(usize, i8),
    ChainToggleApply(RoutingProvider),
    ChainFallback(FallbackChoice),
    SaveChain,
    DeleteChain,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum PoliciesTab {
    #[default]
    Rules,
    Maestro,
    Defaults,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FallbackChoice {
    None,
    Ollama,
    OpenRouter,
}

impl FallbackChoice {
    pub const ALL: [Self; 3] = [Self::None, Self::Ollama, Self::OpenRouter];

    pub fn from_fallback(f: &ExhaustionFallback) -> Self {
        match f {
            ExhaustionFallback::None => Self::None,
            ExhaustionFallback::Ollama { .. } => Self::Ollama,
            ExhaustionFallback::OpenRouter { .. } => Self::OpenRouter,
        }
    }

    pub fn into_fallback(self) -> ExhaustionFallback {
        match self {
            Self::None => ExhaustionFallback::None,
            Self::Ollama => ExhaustionFallback::Ollama { model: None },
            Self::OpenRouter => ExhaustionFallback::OpenRouter { model: None },
        }
    }
}

impl std::fmt::Display for FallbackChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "Stop & alert",
            Self::Ollama => "Local Ollama ($0)",
            Self::OpenRouter => "OpenRouter (Cloud API)",
        })
    }
}

#[derive(Debug, Clone)]
pub(super) enum HandoffPolicyAction {
    SelectTab(PoliciesTab),
    ContextMode(HandoffContextMode),
    Summarizer(HandoffSummarizer),
    IncludeGit(bool),
    IncludeDocs(bool),
    IncludeArtifacts(bool),
    IncludeTrail(bool),
    MaxTurns(u16),
    Delivery(HandoffDeliveryMode),
    UpdateSystemDefault(bool),
    ExpandPreview(bool),
    ShowLimitBanner(bool),
    Fallback(FallbackChoice),
    Reset,
    Save,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HandoffScopeChoice {
    pub policy_id: Option<String>,
    pub label: String,
}

impl std::fmt::Display for HandoffScopeChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone)]
pub(super) struct RotationDraft {
    pub provider: RoutingProvider,
    pub threshold_text: String,
    pub strategy: Strategy,
    pub account_order: Vec<String>,
    pub handoff: HandoffScope,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct HandoffChainDraft {
    pub editing_id: Option<String>,
    pub for_provider: Option<RoutingProvider>,
    pub name: String,
    pub stages: Vec<ProviderStage>,
    pub require_confirmation: bool,
    pub fallback: ExhaustionFallback,
    pub apply_to: std::collections::BTreeSet<RoutingProvider>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) enum RoutingModal {
    ProviderRotation(RotationDraft),
    MultiProviderHandoff(HandoffChainDraft),
}

struct ProviderAccountItem {
    full_key: String,
    label: String,
    owner: &'static str,
    status_label: String,
    ready: bool,
    exhausted: bool,
}

fn slugify_chain_id(name: &str, existing: &[MultiProviderPolicy]) -> String {
    let mut base: String = name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while base.contains("--") {
        base = base.replace("--", "-");
    }
    let trimmed = base.trim_matches('-');
    let seed = if trimmed.is_empty() || !trimmed.as_bytes()[0].is_ascii_alphanumeric() {
        "handoff-chain".to_string()
    } else {
        trimmed.chars().take(40).collect()
    };
    if !existing.iter().any(|p| p.id == seed) && trogdor::model::validate_id(&seed).is_ok() {
        return seed;
    }
    for n in 2..=99 {
        let candidate = format!("{}-{n}", seed.chars().take(42).collect::<String>());
        if !existing.iter().any(|p| p.id == candidate)
            && trogdor::model::validate_id(&candidate).is_ok()
        {
            return candidate;
        }
    }
    format!("chain-{}", (crate::now_ms().unsigned_abs() % 100_000) + 1)
}

fn default_stages_starting_with(first: RoutingProvider) -> Vec<ProviderStage> {
    let mut stages = vec![ProviderStage {
        provider: first,
        exhaustion: ExhaustionRule::AllAccounts,
    }];
    for p in RoutingProvider::ALL {
        if p != first {
            stages.push(ProviderStage {
                provider: p,
                exhaustion: ExhaustionRule::AllAccounts,
            });
        }
    }
    stages
}

impl App {
    fn provider_accounts_for_routing(&self, provider: RoutingProvider) -> Vec<ProviderAccountItem> {
        let now = now_ms();
        let threshold = self
            .policy
            .effective_provider_threshold(provider)
            .min(trogdor::handoff::HARD_LIMIT_PCT);
        let standalone_views = self.snapshot.as_ref().map(|s| s.accounts.as_slice());
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (prefix, owner, snap) in [
            ("private", "Trogdor", self.private_inventory.as_ref()),
            ("crew", "Crew", self.crew_inventory.as_ref()),
        ] {
            let Some(snap) = snap else { continue };
            for a in &snap.accounts {
                if RoutingProvider::parse(&a.harness) != Some(provider) {
                    continue;
                }
                let full_key = format!("{prefix}:{}", a.key);
                if self.removed_accounts.contains(&full_key) || !seen.insert(full_key.clone()) {
                    continue;
                }
                let standalone_view = if prefix == "private" {
                    standalone_views.and_then(|vs| vs.iter().find(|v| v.account.id == a.id))
                } else {
                    None
                };
                let max_age_ms = i64::try_from(self.policy.stale_after_secs)
                    .unwrap_or(120)
                    .saturating_mul(1_000);
                let primary = accounts::primary_quota_limits(a);
                let fresh = !primary.is_empty()
                    && primary.iter().all(|l| {
                        l.used_pct.is_finite()
                            && (0.0..=100.0).contains(&l.used_pct)
                            && l.fresh(now)
                            && now.saturating_sub(l.observed_at) <= max_age_ms
                    });
                let peak = accounts::peak_used_pct(&primary);
                let unhealthy = matches!(
                    a.health.to_ascii_lowercase().as_str(),
                    "quota_exhausted" | "auth_required" | "unhealthy" | "error"
                );
                let enabled = standalone_view.is_none_or(|v| v.account.enabled);
                let exhausted = standalone_view.is_some_and(|v| v.readiness == Readiness::Limited)
                    || a.health.eq_ignore_ascii_case("quota_exhausted")
                    || (fresh && peak.is_some_and(|p| p >= threshold));
                let ready = !exhausted
                    && !unhealthy
                    && enabled
                    && fresh
                    && peak.is_some()
                    && standalone_view.is_none_or(|v| v.readiness == Readiness::Ready);
                let status_label = if exhausted {
                    match peak {
                        Some(p) => format!("{p:.0}% limit"),
                        None => "At limit".into(),
                    }
                } else if !enabled {
                    "Disabled".into()
                } else if unhealthy {
                    "Unhealthy".into()
                } else if ready {
                    match peak {
                        Some(p) => format!("{p:.0}% used"),
                        None => "Ready".into(),
                    }
                } else if peak.is_some() {
                    "Stale".into()
                } else {
                    "Unconfirmed".into()
                };
                out.push(ProviderAccountItem {
                    full_key,
                    label: a.label.clone(),
                    owner,
                    status_label,
                    ready,
                    exhausted,
                });
            }
        }
        out
    }

    pub(super) fn open_rotation_modal(&mut self, provider: RoutingProvider) {
        let cfg = self.policy.provider_policy(provider);
        self.routing_modal = Some(RoutingModal::ProviderRotation(RotationDraft {
            provider,
            threshold_text: format!("{:.0}", cfg.threshold_pct),
            strategy: cfg.strategy,
            account_order: cfg.account_order,
            handoff: cfg.handoff,
            error: None,
        }));
    }

    pub(super) fn open_handoff_chain_modal(&mut self, for_provider: Option<RoutingProvider>) {
        let selected_id =
            for_provider.and_then(|p| match &self.policy.provider_policy(p).handoff {
                HandoffScope::MultiProvider { policy_id } => Some(policy_id.clone()),
                HandoffScope::SingleProviderOnly => None,
            });
        let existing = selected_id
            .as_deref()
            .and_then(|id| self.policy.multi_provider_policy(id))
            .or_else(|| self.policy.multi_provider_policies.first());
        let draft = if let Some(chain) = existing {
            let mut apply_to: std::collections::BTreeSet<RoutingProvider> = self
                .policy
                .provider_policies
                .iter()
                .filter_map(|(&p, cfg)| {
                    matches!(&cfg.handoff, HandoffScope::MultiProvider { policy_id } if policy_id == &chain.id)
                        .then_some(p)
                })
                .collect();
            if let Some(p) = for_provider {
                apply_to.insert(p);
            }
            HandoffChainDraft {
                editing_id: Some(chain.id.clone()),
                for_provider,
                name: chain.name.clone(),
                stages: chain.stages.clone(),
                require_confirmation: chain.require_confirmation,
                fallback: chain.fallback.clone(),
                apply_to,
                error: None,
            }
        } else {
            let start = for_provider.unwrap_or(RoutingProvider::Antigravity);
            let mut apply_to = std::collections::BTreeSet::new();
            if let Some(p) = for_provider {
                apply_to.insert(p);
            } else {
                apply_to.insert(start);
            }
            HandoffChainDraft {
                editing_id: None,
                for_provider,
                name: "Full provider cascade".into(),
                stages: default_stages_starting_with(start),
                require_confirmation: true,
                fallback: ExhaustionFallback::None,
                apply_to,
                error: None,
            }
        };
        self.routing_modal = Some(RoutingModal::MultiProviderHandoff(draft));
    }

    /// Spawn an async, field-scoped SQLite policy transaction off the UI thread so concurrent
    /// CLI/external edits to unrelated fields are never clobbered and UI frames never block.
    pub(super) fn spawn_policy_update<F>(
        &mut self,
        edit: F,
        success_notice: String,
    ) -> Task<Message>
    where
        F: FnOnce(&mut Policy) -> anyhow::Result<()> + Send + 'static,
    {
        if self.args.demo {
            self.error = Some("Policy changes are disabled for sample accounts.".into());
            return Task::none();
        }
        self.busy = true;
        self.error = None;
        let store = self.store.clone();
        let standalone = self.routing_mode() == RoutingMode::Standalone;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || -> Result<(Policy, String), String> {
                    let saved = store.update_policy(edit).map_err(|e| e.to_string())?;
                    if standalone {
                        store.reconcile(now_ms()).map_err(|e| e.to_string())?;
                    }
                    Ok((saved, success_notice))
                })
                .await
                .map_err(|_| "Policy save worker stopped unexpectedly.".to_string())?
            },
            Message::RoutingPolicySaved,
        )
    }

    pub(super) fn handle_routing_modal_action(
        &mut self,
        action: RoutingModalAction,
    ) -> Task<Message> {
        match action {
            RoutingModalAction::OpenRotation(provider) => {
                self.open_rotation_modal(provider);
            }
            RoutingModalAction::OpenHandoffChains(for_provider) => {
                self.open_handoff_chain_modal(for_provider);
            }
            RoutingModalAction::Close => {
                self.routing_modal = None;
            }
            RoutingModalAction::RotationThreshold(v) => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                    d.threshold_text = v;
                    d.error = None;
                }
            }
            RoutingModalAction::RotationStrategy(s) => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                    d.strategy = s;
                    d.error = None;
                }
            }
            RoutingModalAction::RotationPin(key) => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal
                    && !d.account_order.contains(&key)
                    && d.account_order.len() < 20
                {
                    d.account_order.push(key);
                    d.error = None;
                }
            }
            RoutingModalAction::RotationUnpin(key) => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                    d.account_order.retain(|k| k != &key);
                    d.error = None;
                }
            }
            RoutingModalAction::RotationMove(idx, delta) => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                    let target = idx as isize + delta as isize;
                    if target >= 0 && (target as usize) < d.account_order.len() {
                        d.account_order.swap(idx, target as usize);
                        d.error = None;
                    }
                }
            }
            RoutingModalAction::RotationResetOrder => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                    d.account_order.clear();
                    d.error = None;
                }
            }
            RoutingModalAction::RotationScope(choice) => {
                if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                    d.handoff = match choice.policy_id {
                        Some(policy_id) => HandoffScope::MultiProvider { policy_id },
                        None => HandoffScope::SingleProviderOnly,
                    };
                    d.error = None;
                }
            }
            RoutingModalAction::RotationEditChains => {
                let provider = match &self.routing_modal {
                    Some(RoutingModal::ProviderRotation(d)) => Some(d.provider),
                    _ => None,
                };
                self.open_handoff_chain_modal(provider);
            }
            RoutingModalAction::SaveRotation => {
                let Some(RoutingModal::ProviderRotation(draft)) = self.routing_modal.clone() else {
                    return Task::none();
                };
                let parsed = draft
                    .threshold_text
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && (1.0..=100.0).contains(n));
                let Some(threshold_pct) = parsed else {
                    if let Some(RoutingModal::ProviderRotation(d)) = &mut self.routing_modal {
                        d.error = Some("Switch threshold must be between 1 and 100%.".into());
                    }
                    return Task::none();
                };
                let provider = draft.provider;
                let new_cfg = ProviderRotationPolicy {
                    account_order: draft.account_order,
                    strategy: draft.strategy,
                    threshold_pct,
                    handoff: draft.handoff,
                };
                let msg = format!("Saved {} rotation policy.", provider.display_name());
                return self.spawn_policy_update(
                    move |p| {
                        if let Ok(mp) = provider.as_str().parse::<Provider>() {
                            p.excluded_providers.retain(|x| *x != mp);
                        }
                        p.provider_policies.insert(provider, new_cfg);
                        Ok(())
                    },
                    msg,
                );
            }
            RoutingModalAction::ChainSelect(id) => {
                let for_provider = match &self.routing_modal {
                    Some(RoutingModal::MultiProviderHandoff(d)) => d.for_provider,
                    _ => None,
                };
                if let Some(chain) = self.policy.multi_provider_policy(&id).cloned() {
                    let apply_to = self
                        .policy
                        .provider_policies
                        .iter()
                        .filter_map(|(&p, cfg)| {
                            matches!(&cfg.handoff, HandoffScope::MultiProvider { policy_id } if policy_id == &chain.id)
                                .then_some(p)
                        })
                        .collect();
                    self.routing_modal =
                        Some(RoutingModal::MultiProviderHandoff(HandoffChainDraft {
                            editing_id: Some(chain.id),
                            for_provider,
                            name: chain.name,
                            stages: chain.stages,
                            require_confirmation: chain.require_confirmation,
                            fallback: chain.fallback,
                            apply_to,
                            error: None,
                        }));
                }
            }
            RoutingModalAction::ChainNew => {
                let for_provider = match &self.routing_modal {
                    Some(RoutingModal::MultiProviderHandoff(d)) => d.for_provider,
                    _ => None,
                };
                let start = for_provider.unwrap_or(RoutingProvider::Antigravity);
                let mut apply_to = std::collections::BTreeSet::new();
                apply_to.insert(start);
                self.routing_modal = Some(RoutingModal::MultiProviderHandoff(HandoffChainDraft {
                    editing_id: None,
                    for_provider,
                    name: format!("{} cascade", start.short_name()),
                    stages: default_stages_starting_with(start),
                    require_confirmation: true,
                    fallback: ExhaustionFallback::None,
                    apply_to,
                    error: None,
                }));
            }
            RoutingModalAction::ChainName(name) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                    d.name = name;
                    d.error = None;
                }
            }
            RoutingModalAction::ChainConfirm(v) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                    d.require_confirmation = v;
                    d.error = None;
                }
            }
            RoutingModalAction::ChainAddStage(p) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal
                    && !d.stages.iter().any(|s| s.provider == p)
                    && d.stages.len() < RoutingProvider::ALL.len()
                {
                    d.stages.push(ProviderStage {
                        provider: p,
                        exhaustion: ExhaustionRule::AllAccounts,
                    });
                    d.error = None;
                }
            }
            RoutingModalAction::ChainRemoveStage(idx) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal
                    && d.stages.len() > 2
                    && idx < d.stages.len()
                {
                    d.stages.remove(idx);
                    d.error = None;
                }
            }
            RoutingModalAction::ChainMoveStage(idx, delta) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                    let target = idx as isize + delta as isize;
                    if target >= 0 && (target as usize) < d.stages.len() {
                        d.stages.swap(idx, target as usize);
                        d.error = None;
                    }
                }
            }
            RoutingModalAction::ChainStageAll(idx) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal
                    && let Some(stage) = d.stages.get_mut(idx)
                {
                    stage.exhaustion = ExhaustionRule::AllAccounts;
                    d.error = None;
                }
            }
            RoutingModalAction::ChainStageMaxToggle(idx) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal
                    && let Some(stage) = d.stages.get_mut(idx)
                {
                    stage.exhaustion = match stage.exhaustion {
                        ExhaustionRule::AllAccounts => ExhaustionRule::MaxAccounts(1),
                        ExhaustionRule::MaxAccounts(_) => ExhaustionRule::AllAccounts,
                    };
                    d.error = None;
                }
            }
            RoutingModalAction::ChainStageCountDelta(idx, delta) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal
                    && let Some(stage) = d.stages.get_mut(idx)
                {
                    let cur = match stage.exhaustion {
                        ExhaustionRule::AllAccounts => 1i16,
                        ExhaustionRule::MaxAccounts(n) => i16::from(n),
                    };
                    let next = (cur + i16::from(delta)).clamp(1, 20) as u8;
                    stage.exhaustion = ExhaustionRule::MaxAccounts(next);
                    d.error = None;
                }
            }
            RoutingModalAction::ChainToggleApply(p) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                    if !d.apply_to.remove(&p) {
                        d.apply_to.insert(p);
                    }
                    d.error = None;
                }
            }
            RoutingModalAction::ChainFallback(choice) => {
                if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                    d.fallback = choice.into_fallback();
                    d.error = None;
                }
            }
            RoutingModalAction::SaveChain => {
                let Some(RoutingModal::MultiProviderHandoff(draft)) = self.routing_modal.clone()
                else {
                    return Task::none();
                };
                let trimmed = draft.name.trim().to_string();
                if trimmed.is_empty()
                    || trimmed.chars().count() > 48
                    || trimmed.chars().any(char::is_control)
                {
                    if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                        d.error = Some("Chain name must be 1–48 printable characters.".into());
                    }
                    return Task::none();
                }
                if draft.stages.len() < 2 {
                    if let Some(RoutingModal::MultiProviderHandoff(d)) = &mut self.routing_modal {
                        d.error = Some("Add at least 2 providers to form a handoff chain.".into());
                    }
                    return Task::none();
                }
                let applied_count = draft.apply_to.len();
                let msg = if applied_count > 0 {
                    format!(
                        "Saved failover chain \"{trimmed}\" and applied it to {applied_count} {}.",
                        if applied_count == 1 {
                            "provider"
                        } else {
                            "providers"
                        }
                    )
                } else {
                    format!("Saved failover chain \"{trimmed}\".")
                };
                let editing_id = draft.editing_id;
                let stages = draft.stages;
                let require_confirmation = draft.require_confirmation;
                let fallback = draft.fallback;
                let apply_to = draft.apply_to;
                return self.spawn_policy_update(
                    move |policy| {
                        let id = editing_id.unwrap_or_else(|| {
                            slugify_chain_id(&trimmed, &policy.multi_provider_policies)
                        });
                        let chain = MultiProviderPolicy {
                            id: id.clone(),
                            name: trimmed,
                            stages,
                            require_confirmation,
                            fallback,
                        };
                        let stage_providers: Vec<RoutingProvider> =
                            chain.stages.iter().map(|s| s.provider).collect();
                        if let Some(slot) = policy
                            .multi_provider_policies
                            .iter_mut()
                            .find(|p| p.id == id)
                        {
                            *slot = chain;
                        } else {
                            policy.multi_provider_policies.push(chain);
                        }
                        for sp in stage_providers.into_iter().chain(apply_to.iter().copied()) {
                            if let Ok(mp) = sp.as_str().parse::<Provider>() {
                                policy.excluded_providers.retain(|x| *x != mp);
                            }
                        }
                        for p in RoutingProvider::ALL {
                            if apply_to.contains(&p) {
                                let mut cfg = policy.provider_policy(p);
                                cfg.handoff = HandoffScope::MultiProvider {
                                    policy_id: id.clone(),
                                };
                                policy.provider_policies.insert(p, cfg);
                            } else if let Some(cfg) = policy.provider_policies.get_mut(&p)
                                && matches!(&cfg.handoff, HandoffScope::MultiProvider { policy_id } if policy_id == &id)
                            {
                                cfg.handoff = HandoffScope::SingleProviderOnly;
                            }
                        }
                        Ok(())
                    },
                    msg,
                );
            }
            RoutingModalAction::DeleteChain => {
                let Some(RoutingModal::MultiProviderHandoff(draft)) = self.routing_modal.clone()
                else {
                    return Task::none();
                };
                let Some(id) = draft.editing_id else {
                    return Task::none();
                };
                let msg = format!(
                    "Deleted handoff chain \"{}\". Bound providers reverted to single-provider.",
                    draft.name.trim()
                );
                return self.spawn_policy_update(
                    move |policy| {
                        policy.delete_multi_provider_policy(&id);
                        Ok(())
                    },
                    msg,
                );
            }
        }
        Task::none()
    }

    pub(super) fn handle_handoff_policy_action(
        &mut self,
        action: HandoffPolicyAction,
    ) -> Task<Message> {
        if !matches!(action, HandoffPolicyAction::SelectTab(_))
            && self.policy_mutation_lock_reason().is_some()
        {
            return Task::none();
        }
        match action {
            HandoffPolicyAction::SelectTab(tab) => {
                self.policies_tab = tab;
                if tab == PoliciesTab::Defaults && !self.handoff_draft_dirty {
                    self.handoff_draft = self.policy.handoff.clone();
                }
            }
            HandoffPolicyAction::ContextMode(mode) => {
                self.handoff_draft.context_mode = mode;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::Summarizer(s) => {
                self.handoff_draft.summarizer = s;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::IncludeGit(v) => {
                self.handoff_draft.include_git_state = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::IncludeDocs(v) => {
                self.handoff_draft.include_project_docs = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::IncludeArtifacts(v) => {
                self.handoff_draft.include_artifacts = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::IncludeTrail(v) => {
                self.handoff_draft.include_tool_trail = v;
                self.handoff_draft.include_checkpoint = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::MaxTurns(turns) => {
                self.handoff_draft.max_turns = turns.clamp(1, 64);
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::Delivery(mode) => {
                self.handoff_draft.delivery = mode;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::UpdateSystemDefault(v) => {
                self.handoff_draft.update_system_default = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::ExpandPreview(v) => {
                self.handoff_draft.expand_preview = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::ShowLimitBanner(v) => {
                self.handoff_draft.show_limit_banner = v;
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::Fallback(choice) => {
                self.handoff_draft.fallback = choice.into_fallback();
                self.handoff_draft_dirty = self.handoff_draft != self.policy.handoff;
            }
            HandoffPolicyAction::Reset => {
                self.handoff_draft = self.policy.handoff.clone();
                self.handoff_draft_dirty = false;
            }
            HandoffPolicyAction::Save => {
                let draft = self.handoff_draft.clone();
                return self.spawn_policy_update(
                    move |policy| {
                        policy.handoff = draft;
                        Ok(())
                    },
                    "Saved handoff defaults.".into(),
                );
            }
        }
        Task::none()
    }

    /// Unified Policies screen shared across Crew mode and Trogdor mode.
    /// Consolidates account rotation, multi-provider failover chains, handoff defaults, and history.
    pub(super) fn unified_routing_view<'a>(
        &'a self,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        use appearance::{
            compact, panel, primary, provider_colors, rail_card, secondary, status_pill,
        };
        use iced::{
            Alignment, Font, Length,
            widget::{Space, checkbox, container, pick_list, row, tooltip},
        };

        let crew_mode = self.routing_mode() == RoutingMode::Crew;
        let chain_count = self.policy.multi_provider_policies.len();
        let subtitle = match self.policies_tab {
            PoliciesTab::Rules => {
                if crew_mode {
                    "Crew owns live switching · configure Trogdor rotation, failover chains, and handoff rules."
                } else {
                    "Control when accounts rotate within a provider or fail over to another provider."
                }
            }
            PoliciesTab::Maestro => {
                "Live Maestro provider shim wiring, next-turn account targets, bypass checks, and drain-then-flip handoffs."
            }
            PoliciesTab::Defaults => {
                "A handoff packs your chat memory, git state & project rules so another account or tool can pick up where you left off."
            }
            PoliciesTab::History => {
                if crew_mode {
                    "Recorded Crew session transitions and resume outcomes — observed without replaying work."
                } else {
                    "Past context handoffs and account routing decisions."
                }
            }
        };
        let (badge_label, badge_color) = if crew_mode {
            if self.crew_availability.running == Some(true) {
                ("Crew active", c.positive)
            } else {
                ("Crew standby", c.warning)
            }
        } else if self.policy.paused {
            ("Paused", c.warning)
        } else {
            ("Active", c.positive)
        };

        let sub_tabs = appearance::segmented_track(
            row![
                button(text("Rotation & chains").size(12).font(
                    if self.policies_tab == PoliciesTab::Rules {
                        appearance::font_semibold()
                    } else {
                        Font::DEFAULT
                    }
                ))
                .padding([5, 10])
                .style(appearance::segment_button(
                    self.policies_tab == PoliciesTab::Rules
                ))
                .on_press(Message::HandoffPolicy(HandoffPolicyAction::SelectTab(
                    PoliciesTab::Rules
                ))),
                button(text("Maestro").size(12).font(
                    if self.policies_tab == PoliciesTab::Maestro {
                        appearance::font_semibold()
                    } else {
                        Font::DEFAULT
                    }
                ))
                .padding([5, 10])
                .style(appearance::segment_button(
                    self.policies_tab == PoliciesTab::Maestro
                ))
                .on_press(Message::HandoffPolicy(HandoffPolicyAction::SelectTab(
                    PoliciesTab::Maestro
                ))),
                button(text("Handoff defaults").size(12).font(
                    if self.policies_tab == PoliciesTab::Defaults {
                        appearance::font_semibold()
                    } else {
                        Font::DEFAULT
                    }
                ))
                .padding([5, 10])
                .style(appearance::segment_button(
                    self.policies_tab == PoliciesTab::Defaults
                ))
                .on_press(Message::HandoffPolicy(HandoffPolicyAction::SelectTab(
                    PoliciesTab::Defaults
                ))),
                button(text("History").size(12).font(
                    if self.policies_tab == PoliciesTab::History {
                        appearance::font_semibold()
                    } else {
                        Font::DEFAULT
                    }
                ))
                .padding([5, 10])
                .style(appearance::segment_button(
                    self.policies_tab == PoliciesTab::History
                ))
                .on_press(Message::HandoffPolicy(HandoffPolicyAction::SelectTab(
                    PoliciesTab::History
                ))),
            ]
            .spacing(2),
            c,
        );

        let header = row![
            column![
                text("Policies").size(19).font(appearance::font_semibold()),
                text(subtitle).size(11).color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            sub_tabs,
            status_pill(badge_label, badge_color, c),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        if self.policies_tab == PoliciesTab::Maestro {
            return panel(
                column![header, self.maestro_policies_body(c)]
                    .spacing(10)
                    .height(Fill),
                c,
            )
            .height(Fill)
            .into();
        }

        if self.policies_tab == PoliciesTab::Defaults {
            let d = &self.handoff_draft;
            let smart = d.context_mode == HandoffContextMode::SmartSummary;
            let lock_reason = self.policy_mutation_lock_reason();
            let can_mutate = lock_reason.is_none();
            let wrap_lock = |el: Element<'a, Message>| -> Element<'a, Message> {
                wrap_lock_tip(el, lock_reason, c)
            };

            let mode_seg = wrap_lock(
                appearance::segmented_track(
                    row![
                        button(text("Smart summary").size(12).font(if smart {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }))
                        .padding([5, 12])
                        .style(appearance::segment_button(smart))
                        .on_press_maybe(can_mutate.then_some(Message::HandoffPolicy(
                            HandoffPolicyAction::ContextMode(HandoffContextMode::SmartSummary)
                        ))),
                        button(text("Full context").size(12).font(if !smart {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }))
                        .padding([5, 12])
                        .style(appearance::segment_button(!smart))
                        .on_press_maybe(can_mutate.then_some(Message::HandoffPolicy(
                            HandoffPolicyAction::ContextMode(HandoffContextMode::FullContext)
                        ))),
                    ]
                    .spacing(2),
                    c,
                )
                .into(),
            );

            let mut turns_seg_row = row![].spacing(2);
            for preset in [12u16, 24, 48, 64] {
                let active = d.max_turns == preset;
                turns_seg_row = turns_seg_row.push(
                    button(text(format!("{preset}")).size(11).font(if active {
                        appearance::font_semibold()
                    } else {
                        Font::DEFAULT
                    }))
                    .padding([4, 9])
                    .style(appearance::segment_button(active))
                    .on_press_maybe(can_mutate.then_some(
                        Message::HandoffPolicy(HandoffPolicyAction::MaxTurns(preset)),
                    )),
                );
            }

            let mut left_col = column![
                row![
                    appearance::kicker("What gets carried over", c),
                    Space::new().width(Fill),
                    mode_seg,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(d.context_mode.description()).size(11).color(c.muted),
            ]
            .spacing(7);

            if smart {
                left_col = left_col
                    .push(
                        row![
                            text("Summarizer").size(11).color(c.muted).width(78),
                            container(wrap_lock(
                                pick_list(HandoffSummarizer::ALL, Some(d.summarizer), |s| {
                                    Message::HandoffPolicy(HandoffPolicyAction::Summarizer(s))
                                },)
                                .padding([5, 8])
                                .text_size(11)
                                .width(Fill)
                                .into()
                            ))
                            .width(Fill),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .push(text(d.summarizer.description()).size(10).color(c.muted));
            }

            left_col = left_col
                .push(appearance::kicker("Workspace memory layers", c))
                .push(
                    row![
                        container(wrap_lock(
                            checkbox(d.include_git_state)
                                .label("Git branch & diff")
                                .size(14)
                                .text_size(11)
                                .style(appearance::checkbox_style)
                                .on_toggle_maybe(can_mutate.then_some(|v| {
                                    Message::HandoffPolicy(HandoffPolicyAction::IncludeGit(v))
                                }))
                                .into()
                        ))
                        .width(Length::FillPortion(1)),
                        container(wrap_lock(
                            checkbox(d.include_project_docs)
                                .label("Project rules (AGENTS/CLAUDE)")
                                .size(14)
                                .text_size(11)
                                .style(appearance::checkbox_style)
                                .on_toggle_maybe(can_mutate.then_some(|v| {
                                    Message::HandoffPolicy(HandoffPolicyAction::IncludeDocs(v))
                                }))
                                .into()
                        ))
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(8),
                )
                .push(
                    row![
                        container(wrap_lock(
                            checkbox(d.include_artifacts)
                                .label("Saved plans & artifacts")
                                .size(14)
                                .text_size(11)
                                .style(appearance::checkbox_style)
                                .on_toggle_maybe(can_mutate.then_some(|v| {
                                    Message::HandoffPolicy(HandoffPolicyAction::IncludeArtifacts(v))
                                }))
                                .into()
                        ))
                        .width(Length::FillPortion(1)),
                        container(wrap_lock(
                            checkbox(d.include_tool_trail && d.include_checkpoint)
                                .label("Checkpoints & touched files")
                                .size(14)
                                .text_size(11)
                                .style(appearance::checkbox_style)
                                .on_toggle_maybe(can_mutate.then_some(|v| {
                                    Message::HandoffPolicy(HandoffPolicyAction::IncludeTrail(v))
                                }))
                                .into()
                        ))
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(8),
                )
                .push(Space::new().height(Fill))
                .push(
                    row![
                        text("Recent messages to carry").size(11).color(c.muted),
                        Space::new().width(Fill),
                        wrap_lock(appearance::segmented_track(turns_seg_row, c).into()),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );

            let terminal_primary = d.delivery == HandoffDeliveryMode::Terminal;
            let delivery_seg = wrap_lock(
                appearance::segmented_track(
                    row![
                        button(text("Open in Terminal").size(11).font(if terminal_primary {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }))
                        .padding([5, 10])
                        .style(appearance::segment_button(terminal_primary))
                        .on_press_maybe(can_mutate.then_some(Message::HandoffPolicy(
                            HandoffPolicyAction::Delivery(HandoffDeliveryMode::Terminal)
                        ))),
                        button(
                            text("Copy for Desktop")
                                .size(11)
                                .font(if !terminal_primary {
                                    appearance::font_semibold()
                                } else {
                                    Font::DEFAULT
                                })
                        )
                        .padding([5, 10])
                        .style(appearance::segment_button(!terminal_primary))
                        .on_press_maybe(can_mutate.then_some(Message::HandoffPolicy(
                            HandoffPolicyAction::Delivery(HandoffDeliveryMode::ClipboardOnly)
                        ))),
                    ]
                    .spacing(2),
                    c,
                )
                .into(),
            );

            let fb_choice = FallbackChoice::from_fallback(&d.fallback);
            let fb_hint = match fb_choice {
                FallbackChoice::None => {
                    if crew_mode {
                        (
                            "Applies to Trogdor Continue handoffs (Crew keeps live routing).",
                            c.muted,
                        )
                    } else {
                        (
                            "Stops and alerts when every CLI account is exhausted.",
                            c.muted,
                        )
                    }
                }
                FallbackChoice::Ollama => {
                    if self.ollama.running && !self.ollama.models.is_empty() {
                        (
                            "Local Ollama detected — ready as $0 terminal fallback.",
                            c.positive,
                        )
                    } else {
                        (
                            "Ollama is currently offline — will recommend once running.",
                            c.warning,
                        )
                    }
                }
                FallbackChoice::OpenRouter => {
                    if !self.openrouter.models.is_empty() {
                        (
                            "OpenRouter catalog ready — copies smart-compacted context.",
                            c.positive,
                        )
                    } else {
                        (
                            "Link OpenRouter in Accounts to pre-load your credit & catalog.",
                            c.warning,
                        )
                    }
                }
            };

            let right_col = column![
                row![
                    appearance::kicker("How handoffs run", c),
                    Space::new().width(Fill),
                    delivery_seg,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                wrap_lock(
                    checkbox(d.update_system_default)
                        .label("Also switch system default CLI account on launch")
                        .size(14)
                        .text_size(11)
                        .style(appearance::checkbox_style)
                        .on_toggle_maybe(can_mutate.then_some(|v| {
                            Message::HandoffPolicy(HandoffPolicyAction::UpdateSystemDefault(v))
                        }))
                        .into(),
                ),
                text("New terminal sessions use the new account; running sessions stay untouched.")
                    .size(10)
                    .color(c.muted),
                wrap_lock(
                    checkbox(d.expand_preview)
                        .label("Always open context preview before switching")
                        .size(14)
                        .text_size(11)
                        .style(appearance::checkbox_style)
                        .on_toggle_maybe(can_mutate.then_some(|v| {
                            Message::HandoffPolicy(HandoffPolicyAction::ExpandPreview(v))
                        }))
                        .into(),
                ),
                wrap_lock(
                    checkbox(d.show_limit_banner)
                        .label("Show limit-reached alert banner")
                        .size(14)
                        .text_size(11)
                        .style(appearance::checkbox_style)
                        .on_toggle_maybe(can_mutate.then_some(|v| {
                            Message::HandoffPolicy(HandoffPolicyAction::ShowLimitBanner(v))
                        }))
                        .into(),
                ),
                Space::new().height(Fill),
                row![
                    text("If all CLI accounts are full").size(11).color(c.muted),
                    Space::new().width(Fill),
                    wrap_lock(
                        pick_list(FallbackChoice::ALL, Some(fb_choice), |ch| {
                            Message::HandoffPolicy(HandoffPolicyAction::Fallback(ch))
                        },)
                        .padding([5, 8])
                        .text_size(11)
                        .width(188)
                        .into()
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text(fb_hint.0).size(10).color(fb_hint.1),
            ]
            .spacing(6);

            let columns = row![
                appearance::sub_card(left_col, c)
                    .padding([10, 12])
                    .width(Length::FillPortion(1))
                    .height(Fill),
                appearance::sub_card(right_col, c)
                    .padding([10, 12])
                    .width(Length::FillPortion(1))
                    .height(Fill),
            ]
            .spacing(10)
            .height(Fill);

            let can_save = can_mutate && self.handoff_draft_dirty;
            let action_bar = row![
                appearance::status_pill("Secrets redacted", c.positive, c),
                appearance::status_pill("Nonce-fenced", c.positive, c),
                appearance::status_pill("No auto-replay", c.accent, c),
                Space::new().width(Fill),
                text(if self.args.demo {
                    "Demo mode (read-only)"
                } else if self.handoff_draft_dirty {
                    "Unsaved changes"
                } else {
                    "Saved"
                })
                .size(11)
                .color(if self.handoff_draft_dirty {
                    c.warning
                } else {
                    c.muted
                }),
                wrap_lock(
                    button(text("Reset").size(12))
                        .padding([6, 11])
                        .style(secondary)
                        .on_press_maybe(
                            (can_mutate && self.handoff_draft_dirty)
                                .then_some(Message::HandoffPolicy(HandoffPolicyAction::Reset))
                        )
                        .into()
                ),
                wrap_lock(
                    button(
                        text("Save defaults")
                            .size(12)
                            .font(appearance::font_semibold())
                    )
                    .padding([6, 13])
                    .style(primary)
                    .on_press_maybe(
                        can_save.then_some(Message::HandoffPolicy(HandoffPolicyAction::Save))
                    )
                    .into()
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            return panel(
                column![header, columns, action_bar]
                    .spacing(10)
                    .height(Fill),
                c,
            )
            .height(Fill)
            .into();
        }

        if self.policies_tab == PoliciesTab::History {
            let history_body: Element<'_, Message> = if crew_mode {
                match self.crew_snapshot.as_ref() {
                    Some(s) => self.crew_history_body(s, c),
                    None => container(
                        text("Crew handoff history is loading…")
                            .size(13)
                            .color(c.muted),
                    )
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill)
                    .into(),
                }
            } else {
                match self.snapshot.as_ref() {
                    Some(s) => self.standalone_history_body(s, c),
                    None => container(text("Handoff history is loading…").size(13).color(c.muted))
                        .width(Fill)
                        .height(Fill)
                        .center_x(Fill)
                        .center_y(Fill)
                        .into(),
                }
            };
            return panel(column![header, history_body].spacing(10).height(Fill), c)
                .height(Fill)
                .into();
        }

        let mut rules_bar = row![
            text("Choose a provider to set account order, switch threshold, or failover chain.")
                .size(11)
                .color(c.muted)
                .width(Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let rules_lock = self.policy_mutation_lock_reason();
        let wrap_rules_lock =
            |el: Element<'a, Message>| -> Element<'a, Message> { wrap_lock_tip(el, rules_lock, c) };
        if !crew_mode {
            rules_bar = rules_bar
                .push(wrap_rules_lock(
                    button(
                        text(if self.policy.paused {
                            "Resume"
                        } else {
                            "Pause"
                        })
                        .size(11),
                    )
                    .padding([5, 10])
                    .style(secondary)
                    .on_press_maybe(rules_lock.is_none().then_some(Message::Pause))
                    .into(),
                ))
                .push(
                    button(text("Client rules").size(11))
                        .padding([5, 10])
                        .style(secondary)
                        .on_press(Message::RoutingClients(true)),
                );
        }
        rules_bar = rules_bar.push(
            button(
                text(if chain_count > 0 {
                    format!("Failover chains ({chain_count})")
                } else {
                    "Failover chains".into()
                })
                .size(11)
                .font(appearance::font_semibold()),
            )
            .padding([5, 11])
            .style(secondary)
            .on_press(Message::RoutingModal(
                RoutingModalAction::OpenHandoffChains(None),
            )),
        );

        let mut grid = column![].spacing(10).height(Fill);
        for pair in RoutingProvider::ALL.chunks(2) {
            let mut r = row![].spacing(10).height(Length::FillPortion(1));
            for &provider in pair {
                let pc = provider_colors(provider.as_str(), c);
                let summary = trogdor::routing::provider_policy_summary(&self.policy, provider);
                let items = self.provider_accounts_for_routing(provider);
                let total = items.len();
                let ready = items.iter().filter(|a| a.ready).count();
                let (readiness_label, readiness_col) = if total == 0 {
                    ("0 accounts".into(), c.muted)
                } else if ready > 0 {
                    (format!("{ready} / {total} ready"), c.positive)
                } else {
                    (format!("0 / {total} ready"), c.warning)
                };

                let order_full = if summary.account_order.is_empty() {
                    format!("Auto order · {}", summary.strategy)
                } else {
                    let labels: Vec<String> = summary
                        .account_order
                        .iter()
                        .enumerate()
                        .map(|(i, key)| {
                            let lbl = items
                                .iter()
                                .find(|a| a.full_key == *key)
                                .map(|a| a.label.as_str())
                                .unwrap_or_else(|| key.rsplit(':').next().unwrap_or(key));
                            format!("#{} {}", i + 1, compact(lbl, 16))
                        })
                        .collect();
                    format!("{} · fallback: {}", labels.join(" → "), summary.strategy)
                };

                let handoff_badge: Element<'_, Message> = if summary.is_multi_provider {
                    let name = summary.applied_chain_name.as_deref().unwrap_or("Chain");
                    let full_flow = format!("{name}: {}", summary.handoff_flow);
                    appearance::tip(
                        appearance::pill(
                            compact(&full_flow, 50),
                            pc.accent,
                            appearance::mix(c.surface, pc.accent, 0.14),
                            pc.accent,
                        ),
                        full_flow,
                        tooltip::Position::Top,
                        c,
                    )
                } else {
                    appearance::pill("Single provider only", c.muted, c.surface, c.border_subtle)
                };

                let is_excluded = self.policy.is_globally_excluded(provider);
                let excluded_banner: Option<Element<'_, Message>> = is_excluded.then(|| {
                    let reenable_btn: Element<'_, Message> = if let Ok(mp) =
                        provider.as_str().parse::<Provider>()
                        && self.routing_mode() == RoutingMode::Standalone
                    {
                        wrap_rules_lock(
                            button(text("Re-enable").size(11).font(appearance::font_semibold()))
                                .padding([3, 9])
                                .style(secondary)
                                .on_press_maybe(
                                    rules_lock
                                        .is_none()
                                        .then_some(Message::ProviderIncluded(mp, true)),
                                )
                                .into(),
                        )
                    } else {
                        Space::new().width(0).into()
                    };
                    row![
                        appearance::pill(
                            "Excluded · handoffs blocked",
                            c.warning,
                            appearance::mix(c.surface, c.warning, 0.14),
                            c.warning,
                        ),
                        Space::new().width(Fill),
                        reenable_btn,
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .into()
                });

                let threshold_ratio = (summary.threshold_pct / 100.0).clamp(0.0, 1.0) as f32;
                let threshold_gauge = appearance::quota_gauge(
                    "Switch trigger",
                    format!("≥ {:.0}% used", summary.threshold_pct),
                    Some(threshold_ratio),
                    pc.accent,
                    pc.accent,
                    c,
                );
                let mut pool_row = row![].spacing(6).align_y(Alignment::Center);
                if items.is_empty() {
                    pool_row = pool_row.push(
                        text("No accounts connected yet · add on Accounts")
                            .size(11)
                            .color(c.muted),
                    );
                } else {
                    for acct in items.iter().take(3) {
                        let dot_col = if acct.exhausted {
                            c.negative
                        } else if acct.ready {
                            c.positive
                        } else {
                            c.warning
                        };
                        pool_row = pool_row.push(status_pill(compact(&acct.label, 16), dot_col, c));
                    }
                    if items.len() > 3 {
                        pool_row = pool_row.push(appearance::pill(
                            format!("+{}", items.len() - 3),
                            c.muted,
                            c.well,
                            c.border_subtle,
                        ));
                    }
                }

                let mut card_body = column![
                    row![
                        text(provider.display_name())
                            .size(16)
                            .font(appearance::font_semibold())
                            .color(pc.accent)
                            .width(Fill),
                        status_pill(readiness_label, readiness_col, c),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    threshold_gauge,
                    appearance::well_box(
                        column![
                            appearance::tip_styled(
                                text(compact(&order_full, 58))
                                    .size(12)
                                    .font(appearance::font_semibold())
                                    .color(c.ink),
                                order_full,
                                tooltip::Position::Top,
                                c.line,
                                380.0,
                                c,
                            ),
                            pool_row,
                        ]
                        .spacing(6),
                        c,
                    ),
                    handoff_badge,
                ]
                .spacing(9);
                if let Some(banner) = excluded_banner {
                    card_body = card_body.push(banner);
                }
                let card_body = card_body
                    .push(Space::new().height(Fill))
                    .push(
                        row![
                            button(
                                text("Account rotation")
                                    .size(11)
                                    .font(appearance::font_semibold())
                            )
                            .padding([6, 11])
                            .style(secondary)
                            .on_press(Message::RoutingModal(RoutingModalAction::OpenRotation(
                                provider
                            ))),
                            button(text("Failover chain").size(11))
                                .padding([6, 11])
                                .style(secondary)
                                .on_press(Message::RoutingModal(
                                    RoutingModalAction::OpenHandoffChains(Some(provider))
                                )),
                            Space::new().width(Fill),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .spacing(6)
                    .height(Fill);

                let card = rail_card(card_body, pc.accent, pc)
                    .padding([10, 12])
                    .width(Length::FillPortion(1))
                    .height(Fill);
                r = r.push(card);
            }
            grid = grid.push(r);
        }

        panel(column![header, rules_bar, grid].spacing(8).height(Fill), c)
            .height(Fill)
            .into()
    }

    /// Overlay shell rendering either sub-modal on top of the active workspace with click-outside
    /// dismissal and pinned header/footer bounds so controls never clip at 980×640.
    pub(super) fn with_routing_modal_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        let Some(modal) = &self.routing_modal else {
            return base;
        };
        let card: Element<'a, Message> = match modal {
            RoutingModal::ProviderRotation(draft) => self.rotation_modal_card(draft, c),
            RoutingModal::MultiProviderHandoff(draft) => self.handoff_chain_modal_card(draft, c),
        };
        let scrim = iced::widget::opaque(
            iced::widget::mouse_area(
                iced::widget::container(iced::widget::opaque(card))
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill)
                    .padding(16)
                    .style(move |_| iced::widget::container::Style {
                        background: Some(iced::Color::from_rgba(0.0, 0.0, 0.0, 0.62).into()),
                        ..Default::default()
                    }),
            )
            .on_press(Message::RoutingModal(RoutingModalAction::Close)),
        );
        iced::widget::stack![base, scrim]
            .width(Fill)
            .height(Fill)
            .into()
    }

    fn rotation_modal_card<'a>(
        &'a self,
        draft: &'a RotationDraft,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        use appearance::{compact, primary, provider_colors, secondary, status_pill};
        use iced::{
            Alignment,
            widget::{Space, container, pick_list, row, scrollable, text_input},
        };

        let pc = provider_colors(draft.provider.as_str(), c);
        let items = self.provider_accounts_for_routing(draft.provider);
        let parsed_threshold = draft
            .threshold_text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && (1.0..=100.0).contains(n));

        let header = row![
            container(Space::new().width(4).height(26)).style(move |_| container::Style {
                background: Some(pc.accent.into()),
                border: iced::Border {
                    radius: 2.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            column![
                text(format!(
                    "{} — Rotation policy",
                    draft.provider.display_name()
                ))
                .size(16)
                .font(appearance::font_semibold()),
                text("Declare the exact account transition order when quota hits your threshold.")
                    .size(11)
                    .color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            button(text("Close").size(12))
                .padding([5, 10])
                .style(secondary)
                .on_press(Message::RoutingModal(RoutingModalAction::Close)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let top_controls = row![
            column![
                appearance::kicker("Switch threshold (%)", c),
                text_input("1–100", &draft.threshold_text)
                    .on_input(|v| Message::RoutingModal(RoutingModalAction::RotationThreshold(v)))
                    .padding(8),
                text("Hard limit alerts trigger ≤ 95%")
                    .size(10)
                    .color(c.muted),
            ]
            .spacing(4)
            .width(176),
            column![
                appearance::kicker("Fallback for unpinned accounts", c),
                pick_list(
                    [
                        Strategy::FillThenSwitch,
                        Strategy::LeastUsed,
                        Strategy::RoundRobin,
                    ],
                    Some(draft.strategy),
                    |s| Message::RoutingModal(RoutingModalAction::RotationStrategy(s)),
                )
                .padding(8)
                .width(Fill),
                text(match draft.strategy {
                    Strategy::FillThenSwitch => "Use #1 until its limit, then move to #2.",
                    Strategy::LeastUsed => "Always pick the account with the most quota left.",
                    Strategy::RoundRobin => "Spread sessions evenly across eligible accounts.",
                })
                .size(10)
                .color(c.muted),
            ]
            .spacing(4)
            .width(Fill),
        ]
        .spacing(12);

        let mut acct_rows = column![].spacing(6);
        let pinned_len = draft.account_order.len();
        for (idx, pinned_key) in draft.account_order.iter().enumerate() {
            let found = items.iter().find(|a| a.full_key == *pinned_key);
            let label = found
                .map(|a| a.label.as_str())
                .unwrap_or_else(|| pinned_key.rsplit(':').next().unwrap_or(pinned_key));
            let owner = found.map_or("Missing", |a| a.owner);
            let status_lbl = found
                .map(|a| a.status_label.clone())
                .unwrap_or_else(|| "Not present".into());
            let status_col = found.map_or(c.muted, |a| {
                if a.exhausted {
                    c.negative
                } else if a.ready {
                    c.positive
                } else {
                    c.warning
                }
            });
            acct_rows = acct_rows.push(
                container(
                    row![
                        appearance::pill(format!("#{}", idx + 1), pc.accent, c.surface, pc.accent),
                        text(compact(label, 24))
                            .size(12)
                            .font(appearance::font_semibold())
                            .width(Fill),
                        appearance::pill(owner, c.muted, c.surface, c.border_subtle),
                        status_pill(status_lbl, status_col, c),
                        button(text("↑").size(11))
                            .padding([4, 7])
                            .style(secondary)
                            .on_press_maybe((idx > 0).then_some(Message::RoutingModal(
                                RoutingModalAction::RotationMove(idx, -1)
                            ))),
                        button(text("↓").size(11))
                            .padding([4, 7])
                            .style(secondary)
                            .on_press_maybe((idx + 1 < pinned_len).then_some(
                                Message::RoutingModal(RoutingModalAction::RotationMove(idx, 1))
                            )),
                        button(text("Unpin").size(11))
                            .padding([4, 8])
                            .style(secondary)
                            .on_press(Message::RoutingModal(RoutingModalAction::RotationUnpin(
                                pinned_key.clone(),
                            ))),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .style(move |_| container::Style {
                    background: Some(c.well.into()),
                    border: iced::Border {
                        width: 1.0,
                        color: c.border_subtle,
                        radius: 8.into(),
                    },
                    ..Default::default()
                }),
            );
        }
        for item in &items {
            if draft.account_order.contains(&item.full_key) {
                continue;
            }
            let status_col = if item.exhausted {
                c.negative
            } else if item.ready {
                c.positive
            } else {
                c.warning
            };
            acct_rows = acct_rows.push(
                container(
                    row![
                        appearance::pill("Auto", c.muted, c.surface, c.border_subtle),
                        text(compact(&item.label, 24)).size(12).width(Fill),
                        appearance::pill(item.owner, c.muted, c.surface, c.border_subtle),
                        status_pill(item.status_label.clone(), status_col, c),
                        button(text("Pin").size(11))
                            .padding([4, 9])
                            .style(secondary)
                            .on_press_maybe((draft.account_order.len() < 20).then(|| {
                                Message::RoutingModal(RoutingModalAction::RotationPin(
                                    item.full_key.clone(),
                                ))
                            })),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .style(move |_| container::Style {
                    background: Some(c.surface.into()),
                    border: iced::Border {
                        width: 1.0,
                        color: c.border_subtle,
                        radius: 8.into(),
                    },
                    ..Default::default()
                }),
            );
        }
        if items.is_empty() && draft.account_order.is_empty() {
            acct_rows = acct_rows.push(appearance::well_box(
                text(format!(
                    "No {} accounts detected yet. Threshold and handoff scope will apply automatically once accounts are added.",
                    draft.provider.display_name()
                ))
                .size(11)
                .color(c.muted),
                c,
            ));
        }

        let mut scope_choices = vec![HandoffScopeChoice {
            policy_id: None,
            label: "Single provider only (stay in this provider)".into(),
        }];
        for chain in &self.policy.multi_provider_policies {
            scope_choices.push(HandoffScopeChoice {
                policy_id: Some(chain.id.clone()),
                label: compact(&chain.name, 40),
            });
        }
        let selected_scope = match &draft.handoff {
            HandoffScope::SingleProviderOnly => scope_choices[0].clone(),
            HandoffScope::MultiProvider { policy_id } => scope_choices
                .iter()
                .find(|ch| ch.policy_id.as_deref() == Some(policy_id.as_str()))
                .cloned()
                .unwrap_or_else(|| scope_choices[0].clone()),
        };
        let selected_chain_flow = match &draft.handoff {
            HandoffScope::MultiProvider { policy_id } => self
                .policy
                .multi_provider_policy(policy_id)
                .map(|ch| format!("Flow: {}", ch.flow_summary())),
            HandoffScope::SingleProviderOnly => None,
        };

        let mut handoff_col = column![
            appearance::kicker("When this provider is exhausted", c),
            row![
                pick_list(scope_choices, Some(selected_scope), |ch| {
                    Message::RoutingModal(RoutingModalAction::RotationScope(ch))
                })
                .padding(8)
                .width(Fill),
                button(text("Manage chains →").size(11))
                    .padding([8, 11])
                    .style(secondary)
                    .on_press(Message::RoutingModal(
                        RoutingModalAction::RotationEditChains
                    )),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(4);
        if let Some(flow) = selected_chain_flow {
            handoff_col = handoff_col.push(
                text(flow)
                    .size(10)
                    .font(iced::Font::MONOSPACE)
                    .color(pc.accent),
            );
        }
        let handoff_row = handoff_col;

        let mut card_col = column![
            header,
            appearance::divider(c),
            top_controls,
            row![
                appearance::kicker("Account transition order", c),
                Space::new().width(Fill),
                button(text("Reset order").size(11))
                    .padding([2, 6])
                    .style(button::text)
                    .on_press_maybe((!draft.account_order.is_empty()).then_some(
                        Message::RoutingModal(RoutingModalAction::RotationResetOrder)
                    )),
            ]
            .align_y(Alignment::Center),
            scrollable(acct_rows).height(190),
            handoff_row,
        ]
        .spacing(10);

        if let Some(err) = &draft.error {
            card_col = card_col.push(text(err.clone()).size(11).color(c.negative));
        }

        let footer = row![
            text(if self.args.demo {
                "Policy changes are disabled in demo mode."
            } else if parsed_threshold.is_some() {
                "Unknown or stale quota never authorizes automatic switching."
            } else {
                "Enter a threshold between 1 and 100."
            })
            .size(11)
            .color(if self.args.demo || parsed_threshold.is_some() {
                c.muted
            } else {
                c.negative
            })
            .width(Fill),
            button(text("Cancel").size(12))
                .padding([7, 12])
                .style(secondary)
                .on_press(Message::RoutingModal(RoutingModalAction::Close)),
            {
                let save_btn = button(
                    text("Save rotation")
                        .size(12)
                        .font(appearance::font_semibold()),
                )
                .padding([7, 14])
                .style(primary)
                .on_press_maybe(
                    (self.policy_mutation_lock_reason().is_none() && parsed_threshold.is_some())
                        .then_some(Message::RoutingModal(RoutingModalAction::SaveRotation)),
                );
                match self.policy_mutation_lock_reason() {
                    Some(reason) => {
                        appearance::tip(save_btn, reason, iced::widget::tooltip::Position::Top, c)
                    }
                    None => save_btn.into(),
                }
            },
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        card_col = card_col.push(appearance::divider(c)).push(footer);

        container(card_col)
            .width(620)
            .padding(16)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: iced::Border {
                    width: 1.0,
                    color: c.line,
                    radius: 14.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn handoff_chain_modal_card<'a>(
        &'a self,
        draft: &'a HandoffChainDraft,
        c: appearance::Colors,
    ) -> Element<'a, Message> {
        use appearance::{compact, primary, provider_colors, secondary};
        use iced::{
            Alignment, Font,
            widget::{Space, checkbox, container, row, scrollable, text_input},
        };

        let mut header_row = row![
            column![
                text("Multi-provider handoff policies")
                    .size(16)
                    .font(appearance::font_semibold()),
                text("Exhaust one, several, or all accounts of a provider, then hand off to the next provider.")
                    .size(11)
                    .color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(p) = draft.for_provider {
            let pc = provider_colors(p.as_str(), c);
            header_row = header_row.push(appearance::pill(
                format!("For {}", p.display_name()),
                pc.accent,
                c.surface,
                pc.accent,
            ));
        }
        header_row = header_row.push(
            button(text("Close").size(12))
                .padding([5, 10])
                .style(secondary)
                .on_press(Message::RoutingModal(RoutingModalAction::Close)),
        );

        let mut left_list = column![
            button(
                text("+ New chain")
                    .size(12)
                    .font(appearance::font_semibold())
            )
            .padding([7, 10])
            .width(Fill)
            .style(secondary)
            .on_press(Message::RoutingModal(RoutingModalAction::ChainNew)),
        ]
        .spacing(6);

        if self.policy.multi_provider_policies.is_empty() {
            left_list = left_list.push(appearance::well_box(
                text("No saved chains yet. Configure one on the right and click Save & apply.")
                    .size(11)
                    .color(c.muted),
                c,
            ));
        } else {
            let mut items_col = column![].spacing(5);
            for chain in &self.policy.multi_provider_policies {
                let selected = draft.editing_id.as_deref() == Some(chain.id.as_str());
                let applied_count = self
                    .policy
                    .provider_policies
                    .values()
                    .filter(|cfg| {
                        matches!(&cfg.handoff, HandoffScope::MultiProvider { policy_id } if policy_id == &chain.id)
                    })
                    .count();
                items_col = items_col.push(
                    button(
                        column![
                            text(compact(&chain.name, 22))
                                .size(12)
                                .font(appearance::font_semibold()),
                            text(format!(
                                "{} stages · {} bound",
                                chain.stages.len(),
                                applied_count
                            ))
                            .size(10)
                            .color(c.muted),
                        ]
                        .spacing(2),
                    )
                    .padding([7, 9])
                    .width(Fill)
                    .style(move |_, status| {
                        let bg = if selected {
                            appearance::mix(c.surface, c.accent, 0.16)
                        } else if matches!(status, button::Status::Hovered) {
                            c.well
                        } else {
                            c.surface
                        };
                        button::Style {
                            background: Some(bg.into()),
                            text_color: c.ink,
                            border: iced::Border {
                                width: 1.0,
                                color: if selected { c.accent } else { c.border_subtle },
                                radius: 8.into(),
                            },
                            ..Default::default()
                        }
                    })
                    .on_press(Message::RoutingModal(
                        RoutingModalAction::ChainSelect(chain.id.clone()),
                    )),
                );
            }
            left_list = left_list.push(scrollable(items_col).height(290));
        }

        let mut stage_rows = column![].spacing(6);
        let stage_len = draft.stages.len();
        for (idx, stage) in draft.stages.iter().enumerate() {
            let pc = provider_colors(stage.provider.as_str(), c);
            let exhaustion_ctrl: Element<'a, Message> = match stage.exhaustion {
                ExhaustionRule::AllAccounts => row![
                    button(text("After all").size(11).font(appearance::font_semibold()))
                        .padding([4, 8])
                        .style(appearance::segment_button(true))
                        .on_press(Message::RoutingModal(RoutingModalAction::ChainStageAll(
                            idx
                        ))),
                    button(text("After N").size(11))
                        .padding([4, 8])
                        .style(secondary)
                        .on_press(Message::RoutingModal(
                            RoutingModalAction::ChainStageMaxToggle(idx)
                        )),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into(),
                ExhaustionRule::MaxAccounts(n) => row![
                    button(text("All").size(11))
                        .padding([4, 7])
                        .style(secondary)
                        .on_press(Message::RoutingModal(RoutingModalAction::ChainStageAll(
                            idx
                        ))),
                    button(text("−").size(11))
                        .padding([4, 7])
                        .style(secondary)
                        .on_press_maybe((n > 1).then_some(Message::RoutingModal(
                            RoutingModalAction::ChainStageCountDelta(idx, -1)
                        ))),
                    text(format!("{n} {}", if n == 1 { "acct" } else { "accts" }))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                    button(text("+").size(11))
                        .padding([4, 7])
                        .style(secondary)
                        .on_press_maybe((n < 20).then_some(Message::RoutingModal(
                            RoutingModalAction::ChainStageCountDelta(idx, 1)
                        ))),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into(),
            };
            stage_rows = stage_rows.push(
                container(
                    row![
                        appearance::pill(format!("#{}", idx + 1), pc.accent, c.surface, pc.accent),
                        text(stage.provider.display_name())
                            .size(12)
                            .font(appearance::font_semibold())
                            .color(pc.accent)
                            .width(86),
                        exhaustion_ctrl,
                        Space::new().width(Fill),
                        button(text("↑").size(11))
                            .padding([4, 6])
                            .style(secondary)
                            .on_press_maybe((idx > 0).then_some(Message::RoutingModal(
                                RoutingModalAction::ChainMoveStage(idx, -1)
                            ))),
                        button(text("↓").size(11))
                            .padding([4, 6])
                            .style(secondary)
                            .on_press_maybe((idx + 1 < stage_len).then_some(
                                Message::RoutingModal(RoutingModalAction::ChainMoveStage(idx, 1))
                            )),
                        button(text("×").size(11))
                            .padding([4, 7])
                            .style(secondary)
                            .on_press_maybe((stage_len > 2).then_some(Message::RoutingModal(
                                RoutingModalAction::ChainRemoveStage(idx)
                            ))),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 8])
                .style(move |_| container::Style {
                    background: Some(c.well.into()),
                    border: iced::Border {
                        width: 1.0,
                        color: c.border_subtle,
                        radius: 8.into(),
                    },
                    ..Default::default()
                }),
            );
        }

        let unused: Vec<RoutingProvider> = RoutingProvider::ALL
            .into_iter()
            .filter(|p| !draft.stages.iter().any(|s| s.provider == *p))
            .collect();

        let flow_preview = {
            let base = draft
                .stages
                .iter()
                .map(|s| {
                    format!(
                        "{} ({})",
                        s.provider.short_name(),
                        s.exhaustion.short_label()
                    )
                })
                .collect::<Vec<_>>()
                .join(" → ");
            if draft.fallback.is_none() {
                base
            } else {
                format!("{base} → {}", draft.fallback.short_label())
            }
        };

        let mut apply_row = row![text("Apply to:").size(11).color(c.muted)]
            .spacing(6)
            .align_y(Alignment::Center);
        for p in RoutingProvider::ALL {
            let active = draft.apply_to.contains(&p);
            let pc = provider_colors(p.as_str(), c);
            apply_row = apply_row.push(
                button(
                    text(p.short_name())
                        .size(11)
                        .font(appearance::font_semibold()),
                )
                .padding([5, 10])
                .style(move |_, _| button::Style {
                    background: Some(
                        if active {
                            appearance::mix(c.surface, pc.accent, 0.22)
                        } else {
                            c.surface
                        }
                        .into(),
                    ),
                    text_color: if active { pc.accent } else { c.muted },
                    border: iced::Border {
                        width: 1.0,
                        color: if active { pc.accent } else { c.border_subtle },
                        radius: 8.into(),
                    },
                    ..Default::default()
                })
                .on_press(Message::RoutingModal(
                    RoutingModalAction::ChainToggleApply(p),
                )),
            );
        }

        let mut right_col = column![
            row![
                column![
                    appearance::kicker("Chain name", c),
                    text_input("e.g. AGY → Claude → Codex → Grok", &draft.name)
                        .on_input(|v| Message::RoutingModal(RoutingModalAction::ChainName(v)))
                        .padding(7),
                ]
                .spacing(4)
                .width(Fill),
            ],
            checkbox(draft.require_confirmation)
                .label("Expand context preview before cross-provider handoff")
                .size(15)
                .text_size(11)
                .style(appearance::checkbox_style)
                .on_toggle(|v| Message::RoutingModal(RoutingModalAction::ChainConfirm(v))),
            appearance::kicker("Provider failover order & exhaustion limit", c),
            stage_rows,
        ]
        .spacing(7);

        if !unused.is_empty() {
            let mut add_row = row![text("Add provider:").size(11).color(c.muted)]
                .spacing(6)
                .align_y(Alignment::Center);
            for p in unused {
                add_row = add_row.push(
                    button(text(format!("+ {}", p.display_name())).size(11))
                        .padding([4, 8])
                        .style(secondary)
                        .on_press(Message::RoutingModal(RoutingModalAction::ChainAddStage(p))),
                );
            }
            right_col = right_col.push(add_row);
        }

        let fb_row = row![
            text("When all stages are full:").size(11).color(c.muted),
            iced::widget::pick_list(
                FallbackChoice::ALL,
                Some(FallbackChoice::from_fallback(&draft.fallback)),
                |ch| Message::RoutingModal(RoutingModalAction::ChainFallback(ch)),
            )
            .padding([4, 8])
            .text_size(11)
            .width(188),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        right_col = right_col
            .push(fb_row)
            .push(appearance::well_box(
                text(format!("Flow: {flow_preview}"))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(c.accent),
                c,
            ))
            .push(apply_row);

        let body = row![
            container(left_list).width(204),
            container(right_col).width(Fill),
        ]
        .spacing(12);

        let mut card_col = column![header_row, appearance::divider(c), body].spacing(10);
        if let Some(err) = &draft.error {
            card_col = card_col.push(text(err.clone()).size(11).color(c.negative));
        }

        let modal_lock = self.policy_mutation_lock_reason();
        let can_save =
            modal_lock.is_none() && !draft.name.trim().is_empty() && draft.stages.len() >= 2;
        let mut footer = row![].spacing(8).align_y(Alignment::Center);
        if draft.editing_id.is_some() {
            let del_btn = button(text("Delete chain").size(12).color(c.negative))
                .padding([7, 11])
                .style(secondary)
                .on_press_maybe(
                    modal_lock
                        .is_none()
                        .then_some(Message::RoutingModal(RoutingModalAction::DeleteChain)),
                );
            let del_el: Element<'a, Message> = match modal_lock {
                Some(reason) => {
                    appearance::tip(del_btn, reason, iced::widget::tooltip::Position::Top, c)
                }
                None => del_btn.into(),
            };
            footer = footer.push(del_el);
        }
        if self.args.demo {
            footer = footer.push(
                text("Policy changes are disabled in demo mode.")
                    .size(11)
                    .color(c.muted),
            );
        }
        let save_chain_btn = button(
            text("Save & apply")
                .size(12)
                .font(appearance::font_semibold()),
        )
        .padding([7, 14])
        .style(primary)
        .on_press_maybe(can_save.then_some(Message::RoutingModal(RoutingModalAction::SaveChain)));
        let save_chain_el: Element<'a, Message> = match modal_lock {
            Some(reason) => appearance::tip(
                save_chain_btn,
                reason,
                iced::widget::tooltip::Position::Top,
                c,
            ),
            None => save_chain_btn.into(),
        };
        footer = footer
            .push(Space::new().width(Fill))
            .push(
                button(text("Cancel").size(12))
                    .padding([7, 12])
                    .style(secondary)
                    .on_press(Message::RoutingModal(RoutingModalAction::Close)),
            )
            .push(save_chain_el);

        card_col = card_col.push(appearance::divider(c)).push(footer);

        container(card_col)
            .width(720)
            .padding(16)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: iced::Border {
                    width: 1.0,
                    color: c.line,
                    radius: 14.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn maestro_policies_body<'a>(&'a self, c: appearance::Colors) -> Element<'a, Message> {
        use appearance::{compact, primary, provider_colors, secondary, status_pill, sub_card};
        use iced::{
            Alignment, Length,
            widget::{container, row, scrollable},
        };
        use trogdor::maestro::{MaestroConnection, ToolWireState, connection_pill};

        let locked = self.host_mutation_busy() || self.args.demo;
        let lock_reason = if self.args.demo {
            Some("Demo mode is read-only — launch Trogdor without --demo to modify Maestro shims.")
        } else if self.host_mutation_busy() {
            Some("Wait for the active host or shim update to finish.")
        } else {
            None
        };
        let wrap_host_lock = |el: Element<'a, Message>, missing: bool| -> Element<'a, Message> {
            let reason = if missing {
                Some("Maestro was not detected on this system.")
            } else {
                lock_reason
            };
            wrap_lock_tip(el, reason, c)
        };
        let connection = self.maestro_status.as_ref().map(|s| s.connection);
        let (pill, pill_color) = match connection {
            Some(conn) => (
                connection_pill(conn),
                match conn {
                    MaestroConnection::Connected => c.positive,
                    MaestroConnection::NotInstalled => c.muted,
                    MaestroConnection::Disconnected | MaestroConnection::Partial => c.warning,
                },
            ),
            None if self.maestro_loading => ("Checking…", c.accent),
            None => ("Not connected", c.muted),
        };

        let maestro_missing = connection == Some(MaestroConnection::NotInstalled);
        let show_connect = !matches!(connection, Some(MaestroConnection::Connected));
        let show_disconnect = matches!(
            connection,
            Some(MaestroConnection::Connected | MaestroConnection::Partial)
        );
        let mut header_actions = row![status_pill(pill, pill_color, c)]
            .spacing(8)
            .align_y(Alignment::Center);
        if show_connect {
            let lbl = if self.maestro_busy && self.maestro_connecting {
                "Connecting…"
            } else {
                "Connect Maestro"
            };
            header_actions = header_actions.push(wrap_host_lock(
                button(text(lbl).size(12).font(appearance::font_semibold()))
                    .padding([6, 12])
                    .style(primary)
                    .on_press_maybe(
                        (!locked && !maestro_missing).then_some(Message::MaestroConnect),
                    )
                    .into(),
                maestro_missing,
            ));
        }
        if show_disconnect {
            let lbl = if self.maestro_busy && !self.maestro_connecting {
                "Disconnecting…"
            } else {
                "Disconnect"
            };
            header_actions = header_actions.push(wrap_host_lock(
                button(text(lbl).size(12).font(appearance::font_semibold()))
                    .padding([6, 12])
                    .style(secondary)
                    .on_press_maybe((!locked).then_some(Message::MaestroDisconnect))
                    .into(),
                false,
            ));
        }
        header_actions = header_actions
            .push(
                button(
                    text("Open Maestro Screen →")
                        .size(12)
                        .font(appearance::font_semibold()),
                )
                .padding([6, 11])
                .style(
                    if matches!(connection, Some(MaestroConnection::Connected)) {
                        primary
                    } else {
                        secondary
                    },
                )
                .on_press(Message::Navigate(Page::Maestro)),
            )
            .push(
                button(text("Open Continue →").size(12))
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::Navigate(Page::Conversation)),
            );

        let top_banner = sub_card(
            column![
                row![
                    column![
                        text("Maestro Seamless Handoff Bridge")
                            .size(14)
                            .font(appearance::font_semibold()),
                        text(
                            "New Maestro turns spawn Trogdor shims and automatically pick up account failovers. Already-running Maestro PIDs stay pinned to their concrete profile paths."
                        )
                        .size(11)
                        .color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    header_actions,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(6),
            c,
        );

        let now = now_ms();
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let defaults = self.shim_status.as_ref().map(|s| &s.defaults);

        let mut rows = column![].spacing(8);
        if let Some(status) = self.maestro_status.as_ref() {
            for tool_status in &status.tools {
                let tool = tool_status.tool;
                let pcol = provider_colors(tool.provider_key(), c).accent;
                let (wire_label, wire_col) = match &tool_status.state {
                    ToolWireState::Shimmed => ("Shimmed", c.positive),
                    ToolWireState::Unset => ("Not pinned", c.warning),
                    ToolWireState::Other(_) => ("Custom path", c.warning),
                    ToolWireState::Invalid => ("Invalid config", c.negative),
                    ToolWireState::Unavailable => ("Maestro not found", c.muted),
                };

                let explicit_default = defaults.and_then(|d| d.get(tool));
                let target_cand = explicit_default
                    .and_then(|d| {
                        candidates.iter().find(|cand| {
                            cand.account_key == d.account_key || cand.config_root == d.config_root
                        })
                    })
                    .or_else(|| {
                        candidates.iter().find(|cand| {
                            cand.harness.as_str() == tool.provider_key()
                                && self.is_account_effective_system_default(
                                    tool,
                                    &cand.account_key,
                                    &cand.config_root,
                                    cand.account_key.starts_with("private:"),
                                )
                        })
                    });

                let next_turn_desc = if let Some(d) = explicit_default {
                    let pct_str = target_cand
                        .and_then(|cand| cand.peak_used_pct())
                        .map(|p| format!(" · {:.0}% used", p))
                        .unwrap_or_default();
                    format!(
                        "Next turn → {} (pinned default{pct_str})",
                        compact(&d.label, 34)
                    )
                } else if let Some(cand) = target_cand {
                    let pct_str = cand
                        .peak_used_pct()
                        .map(|p| format!(" · {:.0}% used", p))
                        .unwrap_or_default();
                    format!(
                        "Next turn → {} (native profile{pct_str})",
                        compact(&cand.label, 34)
                    )
                } else {
                    "Next turn → native CLI profile (no Trogdor account tracked)".to_string()
                };

                let mut meta_col = column![
                    row![
                        text(tool.display_name())
                            .size(13)
                            .font(appearance::font_semibold())
                            .color(pcol),
                        text(format!("maestro: {}", tool_status.tool_type))
                            .size(11)
                            .color(c.muted),
                        status_pill(wire_label, wire_col, c),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(next_turn_desc).size(11).color(c.muted),
                ]
                .spacing(3)
                .width(Fill);

                if !tool_status.env_bypass_vars.is_empty() {
                    meta_col = meta_col.push(
                        text(format!(
                            "Warning: customEnvVars sets {} — this bypasses Trogdor shim switching for Maestro turns. Clear it in Maestro agent settings.",
                            tool_status.env_bypass_vars.join(", ")
                        ))
                        .size(11)
                        .color(c.warning),
                    );
                }

                let mut action_row = row![].spacing(6).align_y(Alignment::Center);
                if let Some(drain) = self.pending_drains.get(&tool) {
                    action_row = action_row
                        .push(status_pill(
                            format!("Draining → {}", compact(&drain.target.label, 18)),
                            c.accent,
                            c,
                        ))
                        .push(wrap_host_lock(
                            button(text("Flip now").size(11))
                                .padding([5, 9])
                                .style(primary)
                                .on_press_maybe((!locked).then_some(Message::ShimFlipNow(tool)))
                                .into(),
                            false,
                        ))
                        .push(wrap_host_lock(
                            button(text("Cancel").size(11))
                                .padding([5, 8])
                                .style(secondary)
                                .on_press_maybe((!locked).then_some(Message::ShimCancelDrain(tool)))
                                .into(),
                            false,
                        ));
                } else if let Some(harness) = trogdor::harvest::Harness::parse(tool.provider_key())
                {
                    let current_key = explicit_default
                        .map(|d| d.account_key.as_str())
                        .or_else(|| target_cand.map(|cand| cand.account_key.as_str()))
                        .unwrap_or("");
                    let current_root = explicit_default
                        .map(|d| d.config_root.as_path())
                        .or_else(|| target_cand.map(|cand| cand.config_root.as_path()));
                    let candidate_uuids = self.handoff_candidate_uuids(&candidates);
                    let current_uuid = if harness == trogdor::harvest::Harness::Claude {
                        self.cached_claude_uuid_for(current_key, current_root)
                    } else {
                        None
                    };
                    if let Ok(rec) = trogdor::handoff::recommend_destination_with_cached_uuids(
                        current_key,
                        current_root,
                        harness,
                        current_uuid.as_deref(),
                        &candidates,
                        &candidate_uuids,
                        &policy,
                        now,
                    ) && !rec.cross_harness
                        && let Some(backup) = candidates
                            .iter()
                            .find(|cand| cand.account_key == rec.account_key)
                    {
                        let entry = trogdor::shim::ToolDefault {
                            account_key: backup.account_key.clone(),
                            label: backup.label.clone(),
                            env_home: backup.env_home.clone(),
                            config_root: backup.config_root.clone(),
                            set_at_ms: now,
                        };
                        let (active_sessions, burning) = self.provider_active_work(tool);
                        let msg = if active_sessions > 0 || burning {
                            Message::ShimQueueDrain(tool, entry)
                        } else {
                            Message::ShimSetDefaultNow(tool, entry)
                        };
                        let btn_text = format!(
                            "Switch → {} ({:.0}%)",
                            compact(&backup.label, 18),
                            rec.max_used_pct
                        );
                        action_row = action_row.push(wrap_host_lock(
                            button(text(btn_text).size(11).font(appearance::font_semibold()))
                                .padding([5, 10])
                                .style(secondary)
                                .on_press_maybe((!locked).then_some(msg))
                                .into(),
                            false,
                        ));
                    }
                }

                rows = rows.push(
                    container(
                        row![meta_col, action_row]
                            .spacing(10)
                            .align_y(Alignment::Center),
                    )
                    .padding([10, 12])
                    .width(Fill)
                    .style(move |_| container::Style {
                        background: Some(appearance::mix(c.surface, pcol, 0.045).into()),
                        text_color: Some(c.ink),
                        border: iced::Border {
                            width: 1.0,
                            color: appearance::mix(c.border_subtle, pcol, 0.42),
                            radius: 10.into(),
                        },
                        ..Default::default()
                    }),
                );
            }
        } else {
            rows = rows.push(sub_card(
                text("Checking Maestro agent configuration…")
                    .size(12)
                    .color(c.muted),
                c,
            ));
        }

        let tip_card = sub_card(
            column![
                text("How Maestro handoffs work")
                    .size(12)
                    .font(appearance::font_semibold()),
                text("• Same-provider failover: when an account hits your threshold, Trogdor flips active-defaults.json automatically (or drains first if a turn is active). New Maestro turns use the backup account immediately.")
                    .size(11)
                    .color(c.muted),
                text("• Cross-provider or exhausted chat tab: Maestro pins each tab to one provider and session ID. Open Continue → Copy for Maestro tab to paste a compact context brief into a fresh Maestro tab.")
                    .size(11)
                    .color(c.muted),
                text("• Trogdor never modifies maestro-sessions.json, never kills running Maestro PIDs, and keeps a mode-0600 backup before touching maestro-agent-configs.json.")
                    .size(11)
                    .color(c.muted),
            ]
            .spacing(4),
            c,
        );

        let mut content = column![top_banner, rows, tip_card].spacing(10);
        if let Some(err) = &self.maestro_error {
            content = content.push(text(compact(err, 160)).size(11).color(c.negative));
        }

        scrollable(
            container(content)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 4.0,
                    bottom: 8.0,
                    left: 0.0,
                })
                .width(Fill),
        )
        .height(Length::Fill)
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

    #[test]
    fn provider_accounts_for_routing_ignores_saturated_model_scoped_fable_window() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        let now = now_ms();
        let (mut app, _) = App::new(store, Args::parse_from(["trogdor-desktop", "--standalone"]));
        app.crew_inventory = Some(trogdor::crew::Snapshot {
            observed_at: now,
            accounts: vec![trogdor::crew::Account {
                key: "claude:claude-main".into(),
                id: "claude-main".into(),
                harness: "claude".into(),
                label: "Claude Main".into(),
                health: "healthy".into(),
                limits: vec![
                    trogdor::usage::Limit {
                        label: "Weekly · All models".into(),
                        used_pct: 71.0,
                        reset_at: Some(now + 3 * 86_400_000),
                        observed_at: now - 5_000,
                        local_budget: false,
                        unconfirmed: false,
                    },
                    trogdor::usage::Limit {
                        label: "Weekly · Fable".into(),
                        used_pct: 100.0,
                        reset_at: Some(now + 6 * 86_400_000),
                        observed_at: now - 5_000,
                        local_budget: false,
                        unconfirmed: false,
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        });

        let items = app.provider_accounts_for_routing(RoutingProvider::Claude);
        assert_eq!(items.len(), 1);
        assert!(
            !items[0].exhausted,
            "Weekly · Fable = 100% must not mark account exhausted when Weekly · All models = 71%"
        );
        assert!(items[0].ready);
        assert_eq!(items[0].status_label, "71% used");
    }
}
