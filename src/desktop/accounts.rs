use super::*;
use appearance::{
    Colors, compact, hint, page_range, panel, primary, provider_button, provider_colors,
    provider_name, secondary,
};
use iced::{
    Alignment, Fill, Length,
    widget::{
        Space, button, column, combo_box, container, pick_list, progress_bar, responsive, row,
        scrollable, text, text_input, tooltip,
    },
};
use monitoring::{age, amount, bars, rate, reset};
use trogdor::{crew, openrouter};
const TILE_HEIGHT: f32 = 158.;
const TILE_MIN_WIDTH: f32 = 300.;
const TILE_GAP: f32 = 12.;
/// Use the actual content bounds (logical pixels), including space saved by hiding the pager.
fn grid_capacity(size: iced::Size, count: usize) -> (usize, usize, bool) {
    let columns =
        (((size.width + TILE_GAP) / (TILE_MIN_WIDTH + TILE_GAP)).floor() as usize).clamp(1, 64);
    let rows = |height: f32| {
        (((height + TILE_GAP) / (TILE_HEIGHT + TILE_GAP)).floor() as usize).clamp(1, 64)
    };
    let all_fit = count <= columns * rows(size.height);
    let capacity = columns * rows(size.height - if all_fit { 0. } else { 44. + TILE_GAP });
    (columns, capacity, !all_fit)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(super) enum Detail {
    Usage,
    Limits,
    Models,
    Routing,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ModelChoice {
    pub(super) id: String,
    name: String,
}
impl std::fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.name.is_empty() || self.name == self.id {
            f.write_str(&self.id)
        } else {
            write!(f, "{} · {}", self.name, self.id)
        }
    }
}
#[derive(Default)]
pub(super) struct ModelPicker {
    pub(super) options: combo_box::State<ModelChoice>,
    selected: Option<ModelChoice>,
}
impl ModelPicker {
    pub(super) fn refresh(&mut self, models: &[openrouter::Model]) {
        let mut choices: Vec<_> = models
            .iter()
            .map(|m| ModelChoice {
                id: m.id.clone(),
                name: m.name.clone(),
            })
            .collect();
        choices.sort_by(|a, b| a.id.cmp(&b.id));
        if choices == self.options.options() {
            // Price/credit refreshes must not reset an in-progress dropdown search.
            return;
        }
        self.selected = self
            .selected
            .as_ref()
            .and_then(|s| choices.iter().find(|m| m.id == s.id))
            .cloned();
        // Open the complete catalog, even when a model was previously selected.
        self.options = combo_box::State::new(choices);
    }
    pub(super) fn select(&mut self, choice: ModelChoice) {
        if let Some(model) = self.options.options().iter().find(|m| m.id == choice.id) {
            self.selected = Some(model.clone());
        }
    }
    fn model<'a>(&self, overview: &'a openrouter::Overview) -> Option<&'a openrouter::Model> {
        let selected = self.selected.as_ref()?;
        overview.models.iter().find(|m| m.id == selected.id)
    }
}
#[derive(Clone, Copy)]
pub(super) enum Account<'a> {
    Local(bool, &'a crew::Account),
    Cloud,
}
impl Account<'_> {
    pub(super) fn key(self) -> String {
        match self {
            Self::Local(crew, a) => format!("{}:{}", if crew { "crew" } else { "private" }, a.key),
            Self::Cloud => "openrouter".into(),
        }
    }
    pub(super) fn provider(self) -> String {
        match self {
            Self::Local(_, a) => a.harness.clone(),
            Self::Cloud => "openrouter".into(),
        }
    }
    pub(super) fn label(self) -> String {
        match self {
            Self::Local(_, a) => a.label.clone(),
            Self::Cloud => "OpenRouter".into(),
        }
    }
    pub(super) fn owner(self) -> &'static str {
        match self {
            Self::Local(true, _) => "Crew",
            Self::Local(false, _) => "Trogdor",
            Self::Cloud => "Shared API credential",
        }
    }
}
pub(super) fn dollars(n: Option<f64>) -> String {
    n.map_or("Not reported".into(), |n| format!("${n:.4}"))
}
fn key_budget(o: &openrouter::Overview) -> String {
    if o.remaining.is_some() {
        dollars(o.remaining)
    } else if o.key_has_no_cap() {
        "No key cap".into()
    } else {
        "Not reported".into()
    }
}
pub(super) fn model_count(o: &openrouter::Overview) -> String {
    if o.catalog_at == 0 {
        "Models unavailable".into()
    } else {
        format!(
            "{} {}",
            o.models.len(),
            match o.catalog_scope {
                openrouter::CatalogScope::Key => "available models",
                openrouter::CatalogScope::Public => "public models",
                openrouter::CatalogScope::Unknown => "unconfirmed models",
            }
        )
    }
}
pub(super) fn stat<'a>(label: &str, value: String, c: Colors) -> Element<'a, Message> {
    appearance::sub_card(
        column![
            appearance::kicker(label, c),
            text(value).size(20).font(appearance::font_mono_bold()),
        ]
        .spacing(3)
        .width(Fill),
        c,
    )
    .width(Length::FillPortion(1))
    .into()
}
pub(super) fn usd_bars<'a>(values: &[f64], height: f32, c: Colors) -> Element<'a, Message> {
    let peak = values
        .iter()
        .copied()
        .map(trogdor::analytics::finite_non_neg)
        .fold(0.001_f64, f64::max);
    let mut chart = row![].spacing(8).height(height);
    for (i, raw) in values.iter().copied().enumerate() {
        let value = trogdor::analytics::finite_non_neg(raw);
        let h = ((value / peak).clamp(0.0, 1.0) * f64::from(height)).max(1.0) as f32;
        let bar = container(Space::new().height(h))
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(if value > 0. { c.accent } else { c.line }.into()),
                ..Default::default()
            });
        chart = chart.push(tooltip(
            column![Space::new().height(Fill), bar]
                .height(height)
                .width(Length::FillPortion(1)),
            text(format!("Interval {} · ${value:.4} recorded", i + 1)).size(12),
            tooltip::Position::Top,
        ));
    }
    chart.into()
}
/// Peak valid utilization percentage across quota windows.
/// Returns `None` if no limits exist or if any window reports a non-finite or out-of-range value
/// so corrupted telemetry can never masquerade as safe capacity.
pub(super) fn peak_used_pct(limits: &[&trogdor::usage::Limit]) -> Option<f64> {
    if limits.is_empty() {
        return None;
    }
    let mut peak = 0.0_f64;
    for limit in limits {
        if !limit.used_pct.is_finite() || !(0.0..=100.0).contains(&limit.used_pct) {
            return None;
        }
        if limit.used_pct > peak {
            peak = limit.used_pct;
        }
    }
    Some(peak)
}
/// A capacity share is not a time series. Missing values never become a zero-use graph.
pub(super) fn capacity_percent(used: Option<f64>, total: Option<f64>) -> Option<f64> {
    let (used, total) = (used?, total?);
    (used.is_finite() && total.is_finite() && used >= 0. && total > 0.)
        .then(|| (used / total * 100.).clamp(0., 100.))
}
pub(super) fn capacity_bar<'a>(
    used: Option<f64>,
    fresh: bool,
    height: f32,
    c: Colors,
) -> Element<'a, Message> {
    let h = height.clamp(5.0, 10.0);
    let r = (h * 0.5).min(4.0);
    match used.filter(|n| n.is_finite() && (0.0..=100.).contains(n)) {
        Some(value) => {
            let fill = if fresh {
                appearance::semantic_quota_color(value as f32, c.accent, c)
            } else {
                c.muted
            };
            progress_bar(0.0..=100., value as f32)
                .girth(h)
                .style(move |_| progress_bar::Style {
                    background: c.well.into(),
                    bar: fill.into(),
                    border: iced::Border {
                        radius: r.into(),
                        ..Default::default()
                    },
                })
                .into()
        }
        None => {
            // Dashed neutral track when quota is unavailable/uncapped — zero text clipping!
            let mut dashes = row![].spacing(4).width(Fill).height(h);
            for _ in 0..8 {
                dashes = dashes.push(
                    container(Space::new().width(Fill).height(2))
                        .width(Fill)
                        .style(move |_| container::Style {
                            background: Some(c.border_subtle.into()),
                            border: iced::Border {
                                radius: 1.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                );
            }
            container(dashes)
                .width(Fill)
                .height(h)
                .align_y(Alignment::Center)
                .into()
        }
    }
}
fn capacity_card<'a>(
    title: &str,
    used: Option<f64>,
    value: String,
    legend: String,
    footer: String,
    fresh: bool,
    c: Colors,
) -> Element<'a, Message> {
    capacity_card_with_badge(title, used, value, None, legend, footer, fresh, c)
}

#[allow(clippy::too_many_arguments)]
fn capacity_card_with_badge<'a>(
    title: &str,
    used: Option<f64>,
    value: String,
    badge: Option<&'static str>,
    legend: String,
    footer: String,
    fresh: bool,
    c: Colors,
) -> Element<'a, Message> {
    let used = used.filter(|v| v.is_finite() && (0.0..=100.0).contains(v));
    let badge_text = badge.unwrap_or(if used.is_none() && fresh {
        "No percentage"
    } else if used.is_none() {
        "Unavailable"
    } else if fresh {
        "Current"
    } else {
        "Last known"
    });
    container(
        column![
            text(compact(title, 44)).size(14),
            row![
                text(value).size(24).width(Fill),
                text(badge_text).size(11).color(c.muted)
            ]
            .align_y(Alignment::Center)
            .spacing(8),
            capacity_bar(used, fresh, 22., c),
            text(legend).size(12).color(c.muted),
            text(footer).size(11).color(c.muted)
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Fill)
    .style(move |_| container::Style {
        background: Some(c.raised.into()),
        border: iced::Border {
            color: c.line,
            width: 1.,
            radius: 8.into(),
        },
        ..Default::default()
    })
    .into()
}
fn hourly(label: &str) -> bool {
    let label = label.to_lowercase();
    ["5-hour", "5 hour", "five hour", "5h"]
        .iter()
        .any(|s| label.contains(s))
}
pub(super) fn quota_windows(a: &crew::Account) -> Vec<(&str, Option<&trogdor::usage::Limit>)> {
    let mut windows: Vec<(&str, Option<&trogdor::usage::Limit>)> = vec![];
    if matches!(a.harness.as_str(), "claude" | "codex") {
        if !a.limits.iter().any(|l| !l.local_budget && hourly(&l.label)) {
            windows.push(("5-hour window", None));
        }
        if !a
            .limits
            .iter()
            .any(|l| !l.local_budget && l.label.to_lowercase().contains("weekly"))
        {
            windows.push(("Weekly window", None));
        }
    }
    windows.extend(a.limits.iter().map(|l| (l.label.as_str(), Some(l))));
    if windows.is_empty() {
        windows.push(("Provider allowance", None));
    }
    windows
}
fn quota_cards<'a>(a: &crew::Account, c: Colors) -> Element<'a, Message> {
    let now = now_ms();
    let windows = quota_windows(a);
    let mut cards = column![].spacing(12);
    for chunk in windows.chunks(2) {
        let mut line = row![].spacing(12);
        for (label, limit) in chunk {
            let (used, value, badge, legend, footer, fresh) = match limit {
                Some(l) => {
                    let fresh = l.fresh(now);
                    let valid_pct = l
                        .used_pct
                        .is_finite()
                        .then_some(l.used_pct)
                        .filter(|v| (0.0..=100.0).contains(v));
                    let standby = !fresh && !l.unconfirmed && a.quota_status == "standby_daily";
                    (
                        valid_pct,
                        match valid_pct {
                            Some(v) if fresh || standby => format!("{:.1}% remaining", 100. - v),
                            Some(_) => "Refresh needed".into(),
                            None => "Not available".into(),
                        },
                        standby.then_some("Standby · daily"),
                        match valid_pct {
                            Some(v) => format!(
                                "{v:.1}% used{}",
                                if l.local_budget {
                                    " · your local budget"
                                } else if fresh {
                                    " · filled portion"
                                } else if standby {
                                    " · daily standby check (refresh before routing)"
                                } else {
                                    " · last report, not verified capacity"
                                }
                            ),
                            None => "No valid percentage reported".into(),
                        },
                        format!(
                            "{} · observed {}",
                            reset(l.reset_at, now),
                            age(l.observed_at, now)
                        ),
                        fresh,
                    )
                }
                None => (
                    None,
                    "Not available".into(),
                    None,
                    "No reported allowance to plot".into(),
                    if a.quota_status == "fresh" {
                        format!("{} did not return this window", provider_name(&a.harness))
                    } else {
                        "Check profile sign-in, then Refresh".into()
                    },
                    false,
                ),
            };
            line = line.push(capacity_card_with_badge(
                label, used, value, badge, legend, footer, fresh, c,
            ));
        }
        if chunk.len() == 1 {
            line = line.push(Space::new().width(Fill));
        }
        cards = cards.push(line);
    }
    cards.into()
}
impl App {
    pub(super) fn load_quotas(&mut self, force: bool) -> Task<Message> {
        // Periodic polls and global Refresh stay strictly in-process HTTPS (no CLI subprocesses).
        self.load_quotas_for(true, force, false, None)
    }
    pub(super) fn load_account_quota(&mut self, crew_owner: bool, key: String) -> Task<Message> {
        // Explicit single-account "Check quota now" allows ephemeral isolated CLI fallback.
        self.load_quotas_for(crew_owner, true, true, Some(key))
    }
    fn load_quotas_for(
        &mut self,
        crew_owner: bool,
        force: bool,
        allow_cli_fallback: bool,
        only_key: Option<String>,
    ) -> Task<Message> {
        if self.quota_polling
            || self.args.demo
            || (self.args.capture.is_some() && !self.args.capture_live_quotas)
        {
            return Task::none();
        }
        let Some(mut snapshot) = (if crew_owner {
            self.crew_inventory.clone()
        } else {
            self.private_inventory.clone()
        }) else {
            return Task::none();
        };
        let home = if let Some(locations) = &self.crew_candidate {
            locations.home.clone()
        } else if let Some(dirs) = directories_next::BaseDirs::new() {
            dirs.home_dir().to_path_buf()
        } else {
            return Task::none();
        };
        let store_root = (!crew_owner).then(|| self.store.root.clone());
        self.quota_polling = true;
        let settings = self.refresh.clone();
        let collector = self.quota_collector.clone();
        let persist_store =
            (!self.args.demo && self.args.capture.is_none()).then(|| self.store.clone());
        Task::perform(
            async move {
                let persisted = {
                    let mut guard = collector.lock().await;
                    let dirty = guard
                        .refresh_with_options(
                            &mut snapshot,
                            &home,
                            &settings,
                            trogdor::quota::RefreshOptions {
                                store_root: store_root.as_deref(),
                                force,
                                allow_cli_fallback,
                                only_key: only_key.as_deref(),
                            },
                        )
                        .await;
                    (dirty && persist_store.is_some()).then(|| guard.export_persisted())
                };
                if let (Some(store), Some(cache)) = (persist_store, persisted) {
                    let _ =
                        tokio::task::spawn_blocking(move || store.save_quota_cache(&cache)).await;
                }
                (crew_owner, Ok(snapshot))
            },
            |(owner, res)| Message::QuotasLoaded(owner, res),
        )
    }
    pub(super) fn apply_quotas(&mut self, crew_owner: bool, quotas: &crew::Snapshot) {
        if crew_owner {
            if let Some(current) = &mut self.crew_inventory {
                merge_quotas(current, quotas);
            }
            if self.routing_mode() == RoutingMode::Crew
                && let Some(current) = &mut self.crew_snapshot
            {
                merge_quotas(current, quotas);
            }
        } else {
            if let Some(current) = &mut self.private_inventory {
                merge_quotas(current, quotas);
            }
            if self.routing_mode() == RoutingMode::Standalone
                && let Some(current) = &mut self.crew_snapshot
            {
                merge_quotas(current, quotas);
            }
        }
    }
    pub(super) fn cloud_burn(&self) -> Option<(&'static str, Vec<f64>)> {
        let deltas = self.openrouter.spend_deltas();
        if !deltas.is_empty() {
            return Some(("Key spend · recent intervals (USD)", deltas));
        }
        let activity = self
            .openrouter
            .api_activity
            .as_ref()
            .unwrap_or(&self.openrouter_activity);
        activity.last_activity.map(|_| {
            (
                "Recorded spend · seven days (USD)",
                activity.daily_usd.clone(),
            )
        })
    }
    pub(super) fn select_capture_model(&mut self) {
        if self.args.capture.is_some()
            && let Some(id) = &self.args.capture_openrouter_model
            && let Some(choice) = self
                .openrouter_models
                .options
                .options()
                .iter()
                .find(|m| &m.id == id)
                .cloned()
        {
            let _ = self.update(Message::OpenRouterModelSelected(choice));
        }
    }
    pub(super) fn initial_private_usage(&mut self, force: bool) -> Task<Message> {
        if self.usage_polling {
            return Task::none();
        }
        self.usage_polling = true;
        let observer = self.private_observer.clone();
        let store = self.store.clone();
        let epoch = self.mode_epoch;
        let settings = self.refresh.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    observer
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Account reader stopped."))
                        .and_then(|mut o| {
                            o.standalone_scheduled(&store, now_ms(), &settings, force)
                        })
                })
                .await
                .map_err(|_| "Account reader could not finish.".to_string())?
                .map_err(|_| "Private usage could not be read.".to_string())
            },
            move |s| Message::StandaloneUsage(epoch, s),
        )
    }

    pub(super) fn load_openrouter(&mut self, force: bool) -> Task<Message> {
        if (self.args.capture.is_some() && !self.args.capture_live_openrouter)
            || self.args.demo
            || self.openrouter_polling
            || self.openrouter_polled.is_some_and(|t| {
                !force
                    && t.elapsed() < Duration::from_secs(self.refresh.get("openrouter").quota_secs)
            })
        {
            return Task::none();
        }
        let Some(l) = self.crew_candidate.as_ref() else {
            return Task::none();
        };
        self.openrouter_polling = true;
        self.openrouter_polled = Some(Instant::now());
        Task::perform(
            openrouter::refresh_scheduled(
                l.home.clone(),
                self.openrouter.clone(),
                self.refresh.get("openrouter").quota_secs,
            ),
            Message::OpenRouterLoaded,
        )
    }
    pub(super) fn load_inventory(&mut self, force: bool) -> Task<Message> {
        if self.inventory_polling {
            return Task::none();
        }
        self.inventory_polling = true;
        let read_crew = self.routing_mode() == RoutingMode::Standalone;
        let observer = if read_crew {
            self.crew_observer.clone()
        } else {
            self.private_observer.clone()
        };
        let locations = self.crew_candidate.clone();
        let store = self.store.clone();
        let settings = self.refresh.clone();
        let read_activity = force
            || self.activity_polled.is_none_or(|t| {
                t.elapsed() >= Duration::from_secs(settings.get("openrouter").usage_secs)
            });
        if read_activity {
            self.activity_polled = Some(Instant::now());
        }
        Task::perform(
            async move {
                let activity = if let Some(l) = locations.clone().filter(|_| read_activity) {
                    Some(
                        tokio::task::spawn_blocking(move || openrouter::activity(&l, now_ms()))
                            .await
                            .unwrap_or_default(),
                    )
                } else {
                    Default::default()
                };
                let result = if read_crew {
                    if let Some(l) = locations {
                        read_observed(observer, l, settings, force).await
                    } else {
                        Ok(Default::default())
                    }
                } else {
                    tokio::task::spawn_blocking(move || {
                        observer
                            .lock()
                            .map_err(|_| "Account reader stopped.".into())
                            .and_then(|mut o| {
                                o.standalone_scheduled(&store, now_ms(), &settings, force)
                                    .map_err(|_| "Private usage could not be read.".into())
                            })
                    })
                    .await
                    .unwrap_or_else(|_| Err("Account reader stopped.".into()))
                };
                (read_crew, result, activity)
            },
            |(crew, s, a)| Message::InventoryLoaded(crew, s, a),
        )
    }

    pub(super) fn all_accounts(&self) -> Vec<Account<'_>> {
        let mut rows = Vec::new();
        for (owner, snapshot) in [
            (true, &self.crew_inventory),
            (false, &self.private_inventory),
        ] {
            if let Some(s) = snapshot {
                rows.extend(s.accounts.iter().map(|a| Account::Local(owner, a)));
            }
        }
        // Keep the cloud account visible through loading, missing-access and partial-data states.
        rows.push(Account::Cloud);
        rows.sort_by_key(|a| {
            (
                if matches!(a, Account::Cloud) { 0 } else { 1 },
                a.provider(),
                a.label().to_lowercase(),
                a.key(),
            )
        });
        rows.retain(|a| !self.removed_accounts.contains(&a.key()));
        rows
    }
    pub(super) fn account_gauge(&self, account: Account<'_>, c: Colors) -> Element<'_, Message> {
        let (percent, fresh) = match account {
            Account::Local(_, a) => {
                let limits: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
                (
                    peak_used_pct(&limits),
                    !limits.is_empty() && limits.iter().all(|l| l.fresh(now_ms())),
                )
            }
            Account::Cloud => (
                capacity_percent(self.openrouter.total_usage, self.openrouter.total_credits),
                self.openrouter.credits_at > 0
                    && now_ms().saturating_sub(self.openrouter.credits_at) < 120_000,
            ),
        };
        capacity_bar(percent, fresh, 12., c)
    }
    pub(super) fn account_tiles(&self, c: Colors) -> Element<'_, Message> {
        if self.show_removed {
            let mut list=column![row![text("Removed accounts").size(22), Space::new().width(Fill),button("Back to accounts").on_press(Message::ShowRemoved(false))].spacing(12),text("Restoring a managed account keeps it disabled. Credentials and conversation history are preserved.").size(13)].spacing(16);
            for key in &self.removed_accounts {
                list = list.push(
                    row![
                        text(key).width(Fill),
                        button("Restore").on_press_maybe(
                            (!self.busy).then(|| Message::RestoreAccount(key.clone()))
                        )
                    ]
                    .spacing(12),
                );
            }
            if self.removed_accounts.is_empty() {
                list = list.push(text("No removed accounts."));
            }
            return scrollable(list).into();
        }
        let all = self.all_accounts();
        let mut providers = vec!["All providers".to_string()];
        providers.extend(
            all.iter()
                .map(|a| a.provider())
                .collect::<std::collections::BTreeSet<_>>(),
        );
        let filter = self.account_filter.to_lowercase();
        let rows: Vec<_> = all
            .iter()
            .copied()
            .filter(|a| {
                (self.usage_provider == "All providers" || a.provider() == self.usage_provider)
                    && format!("{} {} {} {}", a.key(), a.label(), a.provider(), a.owner())
                        .to_lowercase()
                        .contains(&filter)
            })
            .collect();
        let header = row![
            column![
                text("All accounts").size(22),
                text(
                    if self.routing_mode() == RoutingMode::Standalone
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.accounts.is_empty())
                    {
                        format!("{} monitored · routing setup needed", all.len())
                    } else {
                        format!("{} accounts · Crew + Trogdor", all.len())
                    }
                )
                .size(11)
                .color(c.muted)
            ]
            .spacing(3)
            .width(230),
            button("Removed")
                .padding(10)
                .style(secondary)
                .on_press(Message::ShowRemoved(true)),
            text_input("Find any account…", &self.account_filter)
                .on_input(Message::Filter)
                .padding(10),
            pick_list(
                providers,
                Some(self.usage_provider.clone()),
                Message::UsageProvider
            )
            .width(155)
            .padding(10),
            button(if self.openrouter_polling || self.inventory_polling {
                "Reading…"
            } else {
                "Refresh"
            })
            .padding(10)
            .style(secondary)
            .on_press_maybe(
                (!self.inventory_polling && !self.openrouter_polling).then_some(Message::Refresh)
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let mut body = column![header].spacing(12).height(Fill);
        let selected = rows.iter().copied().find(|a| {
            self.inspected.as_deref() == Some(&a.key())
                || matches!(a,Account::Local(false,v) if self.inspected.as_deref()==Some(&v.id))
        });
        if let Some(a) = selected {
            let c = provider_colors(&a.provider(), c);
            let title = row![
                container(Space::new().width(3).height(34)).style(move |_| container::Style {
                    background: Some(c.accent.into()),
                    border: iced::Border {
                        radius: 2.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
                column![
                    text(compact(&a.label(), 64))
                        .size(18)
                        .font(appearance::font_semibold()),
                    text(format!("{} · {}", provider_name(&a.provider()), a.owner()))
                        .size(11)
                        .font(appearance::font_semibold())
                        .color(c.accent)
                ]
                .spacing(2)
                .width(Fill),
                button(text("Remove").size(12))
                    .padding([8, 12])
                    .style(secondary)
                    .on_press_maybe((!self.busy).then(|| Message::RemoveAccount(a.key()))),
                button(
                    text("← All accounts")
                        .size(12)
                        .font(appearance::font_semibold())
                )
                .padding([8, 12])
                .style(secondary)
                .on_press(Message::CloseInspector)
            ]
            .align_y(Alignment::Center)
            .spacing(10);
            let mut tab_items = row![].spacing(3);
            let choices = if matches!(a, Account::Cloud) {
                [
                    (Detail::Models, "Balance & models"),
                    (Detail::Usage, "Usage & burn"),
                    (Detail::Limits, "Limits"),
                    (Detail::Routing, "Connection"),
                ]
            } else {
                [
                    (Detail::Limits, "Limits & balance"),
                    (Detail::Usage, "Usage & burn"),
                    (Detail::Models, "Models"),
                    (Detail::Routing, "Details & controls"),
                ]
            };
            for (detail, label) in choices {
                let active = detail == self.account_tab;
                tab_items = tab_items.push(
                    button(text(label).size(12).font(if active {
                        appearance::font_semibold()
                    } else {
                        iced::Font::DEFAULT
                    }))
                    .padding([7, 12])
                    .style(appearance::segment_button(active))
                    .on_press(Message::AccountTab(detail)),
                );
            }
            let tabs = appearance::segmented_track(tab_items, c);
            if self.removal.as_deref() == Some(&a.key()) {
                let effect = if matches!(a, Account::Local(false, _)) {
                    "Remove this account from Trogdor routing? Running sessions keep their profile. Credentials and history are kept for restoration."
                } else {
                    "Remove this account from Trogdor's view? Its provider credentials and Crew configuration will stay intact."
                };
                return column![panel(
                    column![
                        title,
                        text(effect).size(16),
                        row![
                            button("Remove from Trogdor")
                                .on_press_maybe((!self.busy).then_some(Message::ConfirmRemoval)),
                            button("Cancel")
                                .style(secondary)
                                .on_press(Message::CancelRemoval)
                        ]
                        .spacing(12)
                    ]
                    .spacing(20),
                    c
                )]
                .spacing(12)
                .into();
            }
            let detail = match a {
                Account::Cloud => self.cloud_detail(c),
                Account::Local(owner, a) => self.local_detail(owner, a, c),
            };
            body = body
                .push(panel(column![title, tabs, detail].spacing(12).height(Fill), c).height(Fill));
        } else {
            if rows.is_empty() {
                body = body.push(
                    panel(
                        column![
                            text("No matching accounts").size(22),
                            text("Clear the search or select All providers.").size(14)
                        ]
                        .spacing(12),
                        c,
                    )
                    .height(Fill),
                );
            }
            if !rows.is_empty() {
                body = body.push(responsive(move |size| self.account_grid(&rows, size, c)));
            }
        }
        body.into()
    }
    fn account_grid<'a>(
        &'a self,
        rows: &[Account<'a>],
        size: iced::Size,
        c: Colors,
    ) -> Element<'a, Message> {
        let (columns, capacity, paged) = grid_capacity(size, rows.len());
        let range = page_range(self.account_page, rows.len(), capacity);
        let mut grid = column![].spacing(TILE_GAP).height(Fill);
        for chunk in rows[range.clone()].chunks(columns) {
            let mut line = row![].spacing(TILE_GAP).height(TILE_HEIGHT);
            for &a in chunk {
                line = line.push(
                    container(self.account_tile(a, c))
                        .id("account-tile")
                        .width(Length::FillPortion(1))
                        .height(TILE_HEIGHT),
                );
            }
            for _ in chunk.len()..columns {
                line = line.push(Space::new().width(Length::FillPortion(1)));
            }
            grid = grid.push(line);
        }
        if !paged
            && rows.len() <= 2
            && self.account_filter.trim().is_empty()
            && !self.args.demo
            && self.routing_mode() == RoutingMode::Standalone
        {
            let connect_strip = appearance::sub_card(
                row![
                    column![
                        text("Connect more accounts for automatic failover")
                            .size(13)
                            .font(appearance::font_semibold()),
                        text("Add isolated Claude, Codex, Antigravity, or Grok profiles — or import discovered Crew metadata.")
                            .size(11)
                            .color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    button(
                        text("Setup / import")
                            .size(12)
                            .font(appearance::font_semibold())
                    )
                    .padding([8, 14])
                    .style(primary)
                    .on_press_maybe((!self.busy).then_some(Message::OpenSetup)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                c,
            );
            grid = grid.push(connect_strip);
        }
        grid = grid.push(Space::new().height(Fill));
        if paged {
            grid = grid.push(super::views::pager_for_monitor(
                range.start / capacity,
                rows.len(),
                capacity,
                Message::AccountsPage,
                c,
            ));
        }
        grid.into()
    }
    fn account_tile<'a>(&'a self, a: Account<'a>, c: Colors) -> Element<'a, Message> {
        let pc = provider_colors(&a.provider(), c);
        let (badge_label, badge_color) = match a {
            Account::Local(_, acc) => {
                let limits: Vec<_> = acc.limits.iter().filter(|l| !l.local_budget).collect();
                let peak = peak_used_pct(&limits);
                let current = !limits.is_empty() && limits.iter().all(|l| l.fresh(now_ms()));
                match (peak, current) {
                    (Some(p), true) if p >= 90.0 => (format!("{p:.0}% limit"), c.negative),
                    (Some(p), true) if p >= 70.0 => (format!("{p:.0}% used"), c.warning),
                    (Some(p), true) => (format!("{p:.0}%"), c.positive),
                    (Some(_), false) => ("Stale".into(), c.warning),
                    (None, _) => ("Unconfirmed".into(), c.muted),
                }
            }
            Account::Cloud => {
                if self.openrouter.fresh(now_ms()) {
                    ("Connected".into(), c.positive)
                } else if self.openrouter.configured {
                    ("Refresh".into(), c.warning)
                } else {
                    ("Not linked".into(), c.muted)
                }
            }
        };
        let mut content = column![
            row![
                text(compact(&a.label(), 26))
                    .size(15)
                    .font(appearance::font_semibold())
                    .width(Fill),
                appearance::status_pill(badge_label, badge_color, pc),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(format!("{} · {}", provider_name(&a.provider()), a.owner()))
                .size(11)
                .font(appearance::font_semibold())
                .color(pc.accent)
        ]
        .spacing(4);
        match a {
            Account::Local(owner, a) => {
                let fresh = if owner {
                    &self.crew_inventory
                } else {
                    &self.private_inventory
                }
                .as_ref()
                .is_some_and(|s| s.fresh(now_ms()))
                    && a.metrics.fresh(now_ms());
                let observed = a.metrics.last_activity.is_some();
                content = content
                    .push(row![
                        text(if observed {
                            format!("{} / 24h", amount(a.metrics.tokens_24h))
                        } else {
                            "No 24h usage".into()
                        })
                        .size(13)
                        .font(iced::Font::MONOSPACE)
                        .width(Fill),
                        text(if observed && fresh {
                            format!("{} /min", rate(a.metrics.velocity))
                        } else {
                            "—".into()
                        })
                        .size(12)
                        .font(appearance::font_mono_bold())
                        .color(pc.accent)
                    ])
                    .push(bars(&a.metrics.daily_burn, 16., pc, "days"));
                let limits: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
                let peak = peak_used_pct(&limits);
                let current = !limits.is_empty() && limits.iter().all(|l| l.fresh(now_ms()));
                let val_text = peak.map_or("Not reported".into(), |p| format!("{p:.0}% peak"));
                let fill_col = peak.map_or(pc.muted, |p| {
                    if current {
                        appearance::semantic_quota_color(p as f32, pc.accent, pc)
                    } else {
                        pc.muted
                    }
                });
                content = content.push(appearance::quota_gauge(
                    if current {
                        "Quota · current"
                    } else if peak.is_some() {
                        "Quota · last known"
                    } else {
                        "Provider quota"
                    },
                    val_text,
                    peak.map(|p| (p / 100.0) as f32),
                    if current { fill_col } else { pc.muted },
                    fill_col,
                    pc,
                ));
            }
            Account::Cloud => {
                content = content.push(row![
                    text(format!("{} credit", dollars(self.openrouter.balance())))
                        .size(13)
                        .font(iced::Font::MONOSPACE)
                        .width(Fill),
                    text(model_count(&self.openrouter))
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(pc.accent)
                ]);
                if let Some((_, values)) = self.cloud_burn() {
                    content = content.push(usd_bars(&values, 16., pc));
                } else {
                    content = content.push(
                        container(
                            text("Recorded model burn not yet available")
                                .size(10)
                                .color(pc.muted),
                        )
                        .height(16)
                        .center_y(16),
                    );
                }
                let pct =
                    capacity_percent(self.openrouter.total_usage, self.openrouter.total_credits);
                let fresh = self.openrouter.credits_at > 0
                    && now_ms().saturating_sub(self.openrouter.credits_at) < 120_000;
                let fill_col = pct.map_or(pc.muted, |p| {
                    if fresh {
                        appearance::semantic_quota_color(p as f32, pc.accent, pc)
                    } else {
                        pc.muted
                    }
                });
                let sub = if self.openrouter_polling {
                    "Reading OpenRouter…"
                } else if self.openrouter.fresh(now_ms()) {
                    "Key spend · current"
                } else if self.openrouter.configured {
                    "Configured · needs refresh"
                } else {
                    "Link via Crew or API key"
                };
                content = content.push(appearance::quota_gauge(
                    sub,
                    pct.map_or("Not reported".into(), |p| format!("{p:.0}% spent")),
                    pct.map(|p| (p / 100.0) as f32),
                    if fresh { fill_col } else { pc.muted },
                    fill_col,
                    pc,
                ));
            }
        }
        let inner = row![
            container(Space::new().width(3).height(Fill)).style(move |_| container::Style {
                background: Some(pc.accent.into()),
                ..Default::default()
            }),
            container(content)
                .padding([12, 13])
                .width(Fill)
                .height(Fill),
        ]
        .width(Fill)
        .height(Fill);
        button(inner)
            .padding(0)
            .clip(true)
            .width(Length::FillPortion(1))
            .height(Fill)
            .style(move |_, status| provider_button(pc, status))
            .on_press(Message::Inspect(a.key()))
            .into()
    }
    pub(super) fn cloud_detail(&self, c: Colors) -> Element<'_, Message> {
        let o = &self.openrouter;
        let activity = o.api_activity.as_ref().unwrap_or(&self.openrouter_activity);
        let mut body = column![].spacing(12);
        match self.account_tab {
            Detail::Usage => {
                body = body.push(
                    row![
                        stat("Key spend today", dollars(o.daily), c),
                        stat("This week", dollars(o.weekly), c),
                        stat("This month", dollars(o.monthly), c),
                        stat("Key lifetime", dollars(o.usage), c)
                    ]
                    .spacing(12),
                );
                let deltas = o.spend_deltas();
                body =
                    body.push(text("Live key burn · USD between one-minute observations").size(14));
                if deltas.is_empty() {
                    body = body.push(text("Collecting observations. The first live burn interval appears after the next successful refresh.").size(12).color(c.muted));
                } else {
                    body = body.push(usd_bars(&deltas, 36., c));
                }
                body = body
                    .push(
                        text(if o.api_activity.is_some() {
                            "OpenRouter model burn · last 7 completed UTC days"
                        } else {
                            "Crew-recorded model burn · last seven UTC days"
                        })
                        .size(14),
                    )
                    .push(usd_bars(
                        &self
                            .openrouter
                            .api_activity
                            .as_ref()
                            .unwrap_or(&self.openrouter_activity)
                            .daily_usd,
                        48.,
                        c,
                    ));
                if activity.models.is_empty() {
                    body = body.push(
                        text(if o.api_activity.is_some() {
                            "No model activity reported for the last seven completed days."
                        } else {
                            "No OpenRouter model attempts recorded yet."
                        })
                        .size(13),
                    );
                }
                body = body.push(
                    text(format!(
                        "{} · observed {}",
                        if o.api_activity.is_some() {
                            "Account-wide across keys (excludes today)"
                        } else {
                            "Crew-recorded requests only"
                        },
                        age(activity.observed_at, now_ms())
                    ))
                    .size(11)
                    .color(c.muted),
                );
                let activity_range = page_range(self.model_page, activity.models.len(), 4);
                for m in activity
                    .models
                    .iter()
                    .skip(activity_range.start)
                    .take(activity_range.len())
                {
                    body = body.push(
                        row![
                            hint(compact(&m.model, 50), &m.model, c),
                            Space::new().width(Fill),
                            text(format!(
                                "{} requests · {} · {}",
                                m.requests,
                                if m.token_requests > 0 {
                                    format!(
                                        "{} in / {} out ({}/{} measured)",
                                        amount(m.input),
                                        amount(m.output),
                                        m.token_requests,
                                        m.requests
                                    )
                                } else {
                                    "tokens unreported".into()
                                },
                                if m.priced_requests > 0 {
                                    format!(
                                        "${:.4} ({}/{} priced)",
                                        m.usd, m.priced_requests, m.requests
                                    )
                                } else {
                                    "cost unreported".into()
                                }
                            ))
                            .size(12)
                        ]
                        .spacing(10),
                    );
                }
                if activity.models.len() > 4 {
                    body = body.push(super::views::pager_for_monitor(
                        activity_range.start / 4,
                        activity.models.len(),
                        4,
                        Message::ModelPage,
                        c,
                    ));
                }
                if activity.models.iter().any(|m| m.estimated_requests > 0) {
                    body = body.push(
                        text(
                            "Estimated attempts are excluded from provider-reported charge totals.",
                        )
                        .size(12)
                        .color(c.muted),
                    );
                }
            }
            Detail::Limits => {
                let credit_pct = capacity_percent(o.total_usage, o.total_credits);
                let key_pct = capacity_percent(
                    o.limit
                        .zip(o.remaining)
                        .map(|(limit, remaining)| (limit - remaining).max(0.)),
                    o.limit,
                );
                body = body.push(
                    row![
                        capacity_card(
                            "Account credits",
                            credit_pct,
                            format!("{} remaining", dollars(o.balance())),
                            format!(
                                "{} spent / {} total credits",
                                dollars(o.total_usage),
                                dollars(o.total_credits)
                            ),
                            format!("Observed {}", age(o.credits_at, now_ms())),
                            o.credits_at > 0 && now_ms() - o.credits_at < 120_000,
                            c
                        ),
                        capacity_card(
                            "API key budget",
                            key_pct,
                            key_budget(o),
                            if o.key_has_no_cap() {
                                "No key cap · no finite percentage to plot".into()
                            } else {
                                format!(
                                    "{} key limit · separate from account credits",
                                    dollars(o.limit)
                                )
                            },
                            format!("Observed {}", age(o.observed_at, now_ms())),
                            o.fresh(now_ms()),
                            c
                        )
                    ]
                    .spacing(12),
                );

                body = body.push(
                    row![
                        stat("Account balance", dollars(o.balance()), c),
                        stat("Key budget left", key_budget(o), c),
                        stat(
                            "Key limit",
                            if o.key_has_no_cap() {
                                "No key cap".into()
                            } else {
                                dollars(o.limit)
                            },
                            c
                        )
                    ]
                    .spacing(12),
                );
                body = body
                    .push(
                        row![
                            stat("Total credits", dollars(o.total_credits), c),
                            stat("Account total spend", dollars(o.total_usage), c),
                            stat("BYOK lifetime usage", dollars(o.byok), c)
                        ]
                        .spacing(12),
                    )
                    .push(
                        text(format!(
                            "Tier: {} · expires: {}",
                            o.free_tier.map_or("Not reported", |free| if free {
                                "Free tier"
                            } else {
                                "Paid tier"
                            }),
                            o.expires.as_deref().unwrap_or("Not reported / no expiry")
                        ))
                        .size(13),
                    );
            }
            Detail::Models => {
                let summary = row![
                    stat(
                        "Account credit balance",
                        o.balance()
                            .map_or("Unavailable".into(), |n| format!("${n:.2}")),
                        c
                    ),
                    stat("API key budget left", key_budget(o), c),
                    stat("Key spend today", dollars(o.daily), c)
                ]
                .spacing(12);
                let status = format!(
                    "Shared account credits · observed {} · key {}{}",
                    age(o.credits_at, now_ms()),
                    age(o.observed_at, now_ms()),
                    if o.credits_at > 0 && now_ms() - o.credits_at >= 120_000 {
                        " · balance is stale"
                    } else {
                        ""
                    }
                );
                let scope = match o.catalog_scope {
                    openrouter::CatalogScope::Key => "Available to this API key",
                    openrouter::CatalogScope::Public => {
                        "Public catalog · access for this key is unconfirmed"
                    }
                    openrouter::CatalogScope::Unknown => {
                        "Model availability has not been confirmed"
                    }
                };
                let caption = format!(
                    "{scope} · USD / million tokens{}",
                    if o.catalog_at == 0 || now_ms() - o.catalog_at >= 120_000 {
                        " · stale / unavailable"
                    } else {
                        ""
                    }
                );
                let mut content = column![
                    summary,
                    text(status).size(11).color(c.muted),
                    row![
                        text("Available models").size(13),
                        Space::new().width(Fill),
                        text(model_count(o)).size(12).color(c.muted)
                    ],
                    text(caption).size(11).color(c.muted),
                ]
                .spacing(6)
                .height(Fill);
                if o.models.is_empty() {
                    content = content.push(text(if self.openrouter_polling {"Loading models for the configured API key…"}
                        else if o.catalog_at == 0 {"Model lookup failed. Open Connection for the reason and refresh to retry."}
                        else {"OpenRouter reports no available models for this API key."}).size(13));
                } else {
                    content = content.push(
                        container(
                            combo_box(
                                &self.openrouter_models.options,
                                "Search or choose a model…",
                                self.openrouter_models.selected.as_ref(),
                                Message::OpenRouterModelSelected,
                            )
                            .icon(text_input::Icon {
                                font: iced::Font::DEFAULT,
                                code_point: '▾',
                                size: Some(16.into()),
                                spacing: 10.,
                                side: text_input::Side::Right,
                            })
                            .size(13)
                            .padding(10)
                            .width(Fill)
                            .menu_height(180),
                        )
                        .id("openrouter-model-picker")
                        .width(Fill),
                    );
                    if let Some(model) = self.openrouter_models.model(o) {
                        content = content.push(
                            scrollable(
                                column![
                                    text(&model.name).size(17),
                                    text(&model.id).size(12).color(c.muted),
                                    row![
                                        stat(
                                            "Context · tokens",
                                            model
                                                .context
                                                .map_or("Not reported".into(), |n| n.to_string()),
                                            c
                                        ),
                                        stat(
                                            "Input · USD / million tokens",
                                            dollars(model.input_usd_per_million),
                                            c
                                        ),
                                        stat(
                                            "Output · USD / million tokens",
                                            dollars(model.output_usd_per_million),
                                            c
                                        )
                                    ]
                                    .spacing(12),
                                ]
                                .spacing(6),
                            )
                            .height(Fill)
                            .width(Fill),
                        );
                    } else {
                        content = content.push(
                            text("Choose a model to see its context size and pricing.")
                                .size(13)
                                .color(c.muted),
                        );
                    }
                }
                if o.balance().is_none() && !self.openrouter_polling {
                    content = content.push(
                        button("Balance unavailable · view connection details")
                            .style(button::text)
                            .on_press(Message::AccountTab(Detail::Routing)),
                    );
                }
                return content.into();
            }
            Detail::Routing => {
                body = body
                    .push(text("OpenRouter · shared cloud API account").size(20))
                    .push(
                        text(format!(
                            "Credential source: {}",
                            if o.source.is_empty() {
                                "Not resolved"
                            } else {
                                &o.source
                            }
                        ))
                        .size(14),
                    )
                    .push(
                        text(
                            "Read-only key metadata from Crew · no inference requests are issued.",
                        )
                        .size(13)
                        .color(c.muted),
                    )
                    .push(
                        text(format!(
                            "Key observed {} · catalog {} · recorded usage {}",
                            age(o.observed_at, now_ms()),
                            age(o.catalog_at, now_ms()),
                            age(self.openrouter_activity.observed_at, now_ms())
                        ))
                        .size(12)
                        .color(c.muted),
                    );
            }
        }
        for notice in o
            .notices
            .iter()
            .chain(self.openrouter_activity.notices.iter())
        {
            body = body.push(text(notice).size(12).color(c.muted));
        }
        if !o.fresh(now_ms()) {
            body=body.push(text(if self.openrouter_polling {"Refreshing OpenRouter metadata…"}else{"OpenRouter key information is missing or stale. Refresh retries after the one-minute cooldown."}).size(12).color(c.accent));
        }
        scrollable(body.padding(iced::Padding {
            top: 0.,
            right: 24.,
            bottom: 0.,
            left: 8.,
        }))
        .width(Fill)
        .height(Fill)
        .into()
    }
    fn local_detail<'a>(
        &'a self,
        owner: bool,
        a: &'a crew::Account,
        c: Colors,
    ) -> Element<'a, Message> {
        let m = &a.metrics;
        let mut body = column![
            text(format!(
                "{} · Usage observed {}{}",
                a.coverage,
                age(m.observed_at, now_ms()),
                if m.fresh(now_ms()) { "" } else { " · stale" }
            ))
            .size(11)
            .color(c.muted)
        ]
        .spacing(12);
        match self.account_tab {
            Detail::Usage => {
                body = body.push(
                    button(text(format!("{} · View limits", quota_summary(a, now_ms()))).size(12))
                        .on_press(Message::AccountTab(Detail::Limits))
                        .style(secondary)
                        .padding(8),
                );
                let known = m.last_activity.is_some();
                let tf = self.usage_timeframe;
                let now = now_ms();
                let win = m.window(tf);
                let series = m.series(tf);
                let (labels, raw_unobs, x_l, x_m, x_r, unit_short) =
                    monitoring::timeframe_chart_meta(tf, m, now);
                let first_data = series.iter().position(|&v| v > 0).unwrap_or(series.len());
                let unobs = raw_unobs.min(first_data);
                let peak = series.iter().copied().max().unwrap_or(0);
                let obs_buckets = series.len().saturating_sub(unobs).max(1) as u64;
                let avg = series.iter().copied().fold(0u64, u64::saturating_add) / obs_buckets;
                let value = |n| {
                    if known {
                        amount(n)
                    } else {
                        "Not reported".into()
                    }
                };
                let mut tf_bar = row![
                    text(format!("{} token burn", tf.title()))
                        .size(14)
                        .font(appearance::font_semibold()),
                    Space::new().width(Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if let Some(badge) = monitoring::coverage_badge(tf, m, now, c) {
                    tf_bar = tf_bar.push(badge);
                }
                tf_bar = tf_bar.push(monitoring::timeframe_selector(tf, c));

                let chart_widget: Element<'_, Message> = if tf.is_realtime() {
                    iced::widget::shader(charts::AreaChart {
                        values: series,
                        theme: self.theme,
                        colors: c,
                    })
                    .width(Fill)
                    .height(104)
                    .into()
                } else {
                    charts::bucket_columns(&series, &labels, unobs, Length::Fixed(104.0), c)
                };
                let chart_well =
                    container(chart_widget)
                        .padding([8, 10])
                        .width(Fill)
                        .style(move |_| container::Style {
                            background: Some(c.background.into()),
                            border: iced::Border {
                                width: 1.,
                                color: c.line,
                                radius: 8.into(),
                            },
                            ..Default::default()
                        });
                let comp = &win.composition;
                let out_col = charts::model_slot_color(2, c);
                body = body
                    .push(tf_bar)
                    .push(
                        row![
                            stat(tf.title(), value(win.tokens), c),
                            stat(
                                &format!("Avg / {unit_short}"),
                                if known {
                                    format!("{}/{unit_short}", amount(avg))
                                } else {
                                    "—".into()
                                },
                                c
                            ),
                            stat(
                                &format!("Peak / {unit_short}"),
                                if known { amount(peak) } else { "—".into() },
                                c
                            ),
                            stat(
                                "Live tok/min",
                                if known && m.fresh(now) {
                                    rate(m.velocity)
                                } else {
                                    "—".into()
                                },
                                c
                            )
                        ]
                        .spacing(10),
                    )
                    .push(chart_well)
                    .push(row![
                        text(x_l).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(x_m).size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(x_r).size(10).color(c.muted),
                    ])
                    .push(charts::stacked_bar(
                        &[
                            (c.positive, comp.cache_read as f32),
                            (c.accent, comp.input as f32),
                            (out_col, comp.output as f32),
                            (c.muted, comp.cache_write as f32),
                        ],
                        8.,
                        c,
                    ))
                    .push(
                        text(format!(
                            "{} mix: input {} · output {} · cached {} · reasoning {} · {} turns · {} sessions",
                            tf.short_label(),
                            amount(comp.input),
                            amount(comp.output),
                            amount(comp.cache_read),
                            amount(comp.reasoning),
                            win.turns,
                            win.sessions
                        ))
                        .size(11)
                        .color(c.muted),
                    );
                let api_usd = if win.estimated_api_usd.is_finite() && win.estimated_api_usd > 0.0 {
                    win.estimated_api_usd
                } else {
                    0.0
                };
                let saved_usd = if win.cache_savings_usd.is_finite() && win.cache_savings_usd > 0.0
                {
                    win.cache_savings_usd
                } else {
                    0.0
                };
                if api_usd > 0.0 || saved_usd > 0.0 {
                    body = body.push(
                        text(format!(
                            "{} API-value estimate ${:.4} · cache savings ${:.4}",
                            tf.short_label(),
                            api_usd,
                            saved_usd
                        ))
                        .size(11)
                        .color(c.positive),
                    );
                }
            }
            Detail::Limits => {
                body = column![quota_cards(a, c)].spacing(12);
                let mut plan_row = row![
                    text(format!(
                        "Plan: {} · {}",
                        a.plan_type.as_deref().unwrap_or("Not reported"),
                        if a.vendor_source.is_empty() {
                            "Quota source unavailable"
                        } else {
                            &a.vendor_source
                        }
                    ))
                    .size(12)
                    .color(c.muted)
                    .width(Fill)
                ]
                .spacing(10)
                .align_y(Alignment::Center);
                if matches!(
                    a.harness.as_str(),
                    "claude" | "codex" | "antigravity" | "gemini" | "copilot" | "grok"
                ) {
                    plan_row = plan_row.push(
                        button(if self.quota_polling {
                            "Checking…"
                        } else {
                            "Check quota now"
                        })
                        .style(secondary)
                        .padding([6, 12])
                        .on_press_maybe(
                            (!self.quota_polling)
                                .then(|| Message::CheckAccountQuota(owner, a.key.clone())),
                        ),
                    );
                }
                body = body.push(plan_row);
                let state_note = quota_state(a);
                if let Some(note) = &state_note {
                    body = body.push(text(note.clone()).size(12).color(c.muted));
                }
                if let Some(summary) = &a.quota_summary {
                    body = body.push(text(summary).size(12));
                }
                if !a.limits.iter().any(|l| !l.local_budget)
                    && let Some(used) = a.cached_quota
                {
                    body = body.push(capacity_card(
                        "Cached account aggregate",
                        Some(used),
                        "Unverified".into(),
                        format!("{used:.1}% last reported · not a subscription window"),
                        "Original observation time unavailable; refresh required".into(),
                        false,
                        c,
                    ));
                }
                let healthy_standby = a.quota_status == "standby_daily"
                    && a.limits.iter().any(|l| !l.local_budget && !l.unconfirmed);
                if !healthy_standby
                    && !a
                        .limits
                        .iter()
                        .any(|l| !l.local_budget && l.fresh(now_ms()))
                {
                    if !owner {
                        body = body
                            .push(
                                text("Private profile has no verified provider quota — sign in before routing.")
                                    .size(13)
                                    .color(c.muted),
                            )
                            .push(
                                button("Profile sign-in & controls")
                                    .style(secondary)
                                    .padding(10)
                                    .on_press(Message::AccountTab(Detail::Routing)),
                            );
                    } else if state_note.is_none() && a.quota_summary.is_none() {
                        body = body.push(
                            text(
                                "Check this account's native sign-in, then click Check quota now.",
                            )
                            .size(13)
                            .color(c.muted),
                        );
                    }
                }
            }
            Detail::Models => {
                let tf = self.usage_timeframe;
                let source_models = {
                    let wm = &m.window(tf).top_models;
                    if wm.is_empty() && tf == trogdor::analytics::Timeframe::Hour1 {
                        &m.top_models
                    } else {
                        wm
                    }
                };
                let filter = self.model_filter.to_lowercase();
                let models: Vec<_> = source_models
                    .iter()
                    .filter(|m| m.model.to_lowercase().contains(&filter))
                    .collect();
                let max_tok = models.iter().map(|x| x.tokens).max().unwrap_or(1).max(1);
                let total_tok: u64 = models
                    .iter()
                    .map(|x| x.tokens)
                    .fold(0u64, u64::saturating_add);
                let range = page_range(self.model_page, models.len(), 5);
                body = body
                    .push(
                        row![
                            text(format!("Models in {} usage", tf.title().to_lowercase()))
                                .size(17)
                                .font(appearance::font_semibold())
                                .width(Fill),
                            monitoring::timeframe_selector(tf, c),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .push(
                        text_input("Find a model…", &self.model_filter)
                            .on_input(Message::ModelFilter)
                            .padding(9),
                    );
                for (idx, model) in models
                    .iter()
                    .skip(range.start)
                    .take(range.len())
                    .enumerate()
                {
                    let slot_col = charts::model_slot_color((range.start + idx) % 6, c);
                    let share = if total_tok > 0 {
                        model.tokens as f64 / total_tok as f64 * 100.0
                    } else {
                        0.0
                    };
                    let ratio = (model.tokens as f64 / max_tok as f64).clamp(0.0, 1.0) as f32;
                    body = body.push(
                        column![
                            row![
                                appearance::status_dot(slot_col, 7.0),
                                container(hint(compact(&model.model, 52), &model.model, c))
                                    .width(Fill),
                                text(format!(
                                    "{} · {:.0}% · {} turns",
                                    amount(model.tokens),
                                    share,
                                    model.turns
                                ))
                                .size(12)
                                .font(iced::Font::MONOSPACE)
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            charts::rank_bar(ratio, slot_col, true, 5.0, c),
                        ]
                        .spacing(4),
                    );
                }
                if models.is_empty() {
                    body = body.push(
                        text("No attributed model usage matches this view.")
                            .size(13)
                            .color(c.muted),
                    );
                }
                if models.len() > 5 {
                    body = body.push(super::views::pager_for_monitor(
                        range.start / 5,
                        models.len(),
                        5,
                        Message::ModelPage,
                        c,
                    ));
                }
            }
            Detail::Routing => {
                if !owner
                    && self.routing_mode() == RoutingMode::Standalone
                    && let Some(view) = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.accounts.iter().find(|v| v.account.id == a.id))
                {
                    return row![
                        panel(
                            column![
                                text("Trogdor-managed account").size(20),
                                text(format!("{} · {}", a.id, a.harness)).size(14),
                                text(format!(
                                    "Strategy: {} · {} live sessions",
                                    a.strategy, a.active_sessions
                                ))
                                .size(13),
                                text(&a.coverage).size(12).color(c.muted)
                            ]
                            .spacing(12),
                            c
                        )
                        .height(Fill),
                        self.account_detail(view, c)
                    ]
                    .spacing(12)
                    .height(Fill)
                    .into();
                }
                body=body.push(text(format!("{} owns this account",if owner{"Crew"}else{"Trogdor"})).size(20))
                    .push(text(format!("ID: {} · provider: {} · status: {}",a.id,a.harness,a.health)).size(14))
                    .push(text(format!("Strategy: {} · {} live sessions · {}",a.strategy,a.active_sessions,if a.active{"Active account"}else{"Inactive account"})).size(13))
                    .push(text(format!("Crew recorded tokens: {} · API-value estimate: {} · verified value: {:.2}",amount(a.crew_tokens),dollars(a.estimated_api_usd),a.verified_value)).size(12))
                    .push(text(if owner{"Manage this account in Crew. Trogdor observes without changing its credentials, routing or sessions."}else{"Switch Crew mode off to manage this private Trogdor account."}).size(13));
            }
        }
        scrollable(body.padding(iced::Padding {
            top: 0.,
            right: 24.,
            bottom: 0.,
            left: 8.,
        }))
        .width(Fill)
        .height(Fill)
        .into()
    }
}
fn quota_state(a: &crew::Account) -> Option<String> {
    match a.quota_status.as_str() {
        "" | "fresh" => None,
        "standby_daily" => Some(
            "Inactive standby account (checked daily). Run Check quota now for live routing capacity."
                .into(),
        ),
        state if state.starts_with("stale · ") => {
            let reason = state.trim_start_matches("stale · ");
            Some(format!(
                "Latest quota refresh failed ({}). Previous windows are retained as stale.",
                compact(reason, 180)
            ))
        }
        state if state.starts_with("stale") => {
            Some("Latest quota refresh failed. Previous windows are retained as stale.".into())
        }
        state if state.starts_with("unavailable · ") => {
            let reason = state.trim_start_matches("unavailable · ");
            Some(format!("Quota unavailable: {}.", compact(reason, 180)))
        }
        "auth_required" => Some("Sign in to this account using its native CLI.".into()),
        "cli_missing" => Some("Provider CLI is not installed or could not be found.".into()),
        "pending" => Some("Native quota refresh is queued.".into()),
        "unsupported" => {
            Some("This provider does not expose a supported subscription quota protocol.".into())
        }
        "not_applicable" => Some("No subscription quota applies to this account.".into()),
        _ => Some("Provider did not return quota. Check native sign-in and retry.".into()),
    }
}

pub(super) fn quota_summary(a: &crew::Account, now: i64) -> String {
    let limits: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
    let Some(peak) = peak_used_pct(&limits) else {
        return "Provider quota unavailable".into();
    };
    let stale = limits.iter().any(|l| !l.fresh(now));
    if stale && a.quota_status == "standby_daily" {
        let newest = limits.iter().map(|l| l.observed_at).max().unwrap_or(0);
        return format!("Standby {:.0}% used · {}", peak, age(newest, now));
    }
    format!(
        "Quota {:.0}% peak · {}",
        peak,
        if stale { "last known" } else { "current" }
    )
}
/// A slow quota job may update allowances, never replace newer usage or inventory.
pub(super) fn merge_quotas(current: &mut crew::Snapshot, quotas: &crew::Snapshot) {
    for note in quotas
        .notices
        .iter()
        .filter(|n| n.contains(" direct quota: "))
    {
        if current.notices.len() < 32 && !current.notices.contains(note) {
            current.notices.push(note.clone());
        }
    }
    for account in &mut current.accounts {
        if let Some(q) = quotas.accounts.iter().find(|q| {
            q.key == account.key
                && q.root == account.root
                && trogdor::quota::is_trogdor_source(&q.vendor_source)
        }) {
            account.limits = q.limits.clone();
            account.plan_type = q.plan_type.clone();
            account.vendor_source = q.vendor_source.clone();
            account.quota_status = q.quota_status.clone();
        }
    }
}

pub(super) async fn read_observed(
    observer: std::sync::Arc<std::sync::Mutex<crew::Observer>>,
    locations: crew::Locations,
    settings: refresh::Settings,
    force: bool,
) -> Result<crew::Snapshot, String> {
    let snapshot = tokio::task::spawn_blocking(move || {
        observer
            .lock()
            .map_err(|_| anyhow::anyhow!("Account reader stopped."))
            .and_then(|mut o| o.read_scheduled(&locations, now_ms(), true, &settings, force))
    })
    .await
    .map_err(|_| "Account reader stopped.".to_string())?
    .map_err(|_| {
        "Account data could not be read; previous observations are retained.".to_string()
    })?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_grid_uses_available_space_before_reserving_pagination() {
        let (cols, capacity, paged) = grid_capacity(iced::Size::new(948., 500.), 9);
        assert_eq!((cols, capacity, paged), (3, 9, false));
        assert_eq!(page_range(99, 9, capacity), 0..9);
        assert_eq!(
            grid_capacity(iced::Size::new(1888., 800.), 24),
            (6, 24, false)
        );
        let (cols, capacity, paged) = grid_capacity(iced::Size::new(948., 400.), 24);
        assert_eq!((cols, capacity, paged), (3, 6, true));
        let shown: Vec<_> = (0..24usize.div_ceil(capacity))
            .flat_map(|page| page_range(page, 24, capacity))
            .collect();
        assert_eq!(shown, (0..24).collect::<Vec<_>>());
        assert!(!grid_capacity(iced::Size::new(948., 400.), 0).2);
        assert!(grid_capacity(iced::Size::ZERO, usize::MAX).1 > 0);
    }

    #[test]
    fn delayed_quotas_preserve_newer_usage_and_cannot_populate_a_replaced_profile() {
        let a = crew::Account {
            key: "codex:one".into(),
            root: "one".into(),
            metrics: trogdor::analytics::Metrics {
                observed_at: 500,
                tokens_24h: 123,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut current = crew::Snapshot {
            accounts: vec![a.clone()],
            observed_at: 500,
            ..Default::default()
        };
        let mut old = a;
        old.metrics.tokens_24h = 1;
        old.vendor_source = trogdor::quota::SOURCE.into();
        old.limits = vec![trogdor::usage::Limit {
            label: "Weekly".into(),
            used_pct: 20.,
            observed_at: 100,
            reset_at: None,
            local_budget: false,
            unconfirmed: false,
        }];
        let mut quotas = crew::Snapshot {
            accounts: vec![old],
            observed_at: 100,
            ..Default::default()
        };
        merge_quotas(&mut current, &quotas);
        assert_eq!(current.accounts[0].metrics.tokens_24h, 123);
        assert_eq!(current.observed_at, 500);
        assert_eq!(current.accounts[0].limits[0].observed_at, 100);
        current.accounts[0].root = "replacement".into();
        quotas.accounts[0].limits[0].used_pct = 99.;
        merge_quotas(&mut current, &quotas);
        assert_eq!(current.accounts[0].limits[0].used_pct, 20.);
    }
    #[test]
    fn capacity_charts_keep_unknown_and_uncapped_distinct_from_zero_spend() {
        for (used, total) in [
            (None, Some(100.)),
            (Some(0.), None),
            (Some(0.), Some(0.)),
            (Some(f64::NAN), Some(100.)),
            (Some(1.), Some(f64::INFINITY)),
            (Some(-1.), Some(100.)),
        ] {
            assert_eq!(capacity_percent(used, total), None);
        }
        assert_eq!(capacity_percent(Some(0.), Some(100.)), Some(0.));
        assert_eq!(capacity_percent(Some(38.), Some(100.)), Some(38.));
        assert_eq!(capacity_percent(Some(150.), Some(100.)), Some(100.));
    }
    #[test]
    fn complete_catalog_selection_tracks_ids_and_fresh_details_without_changing_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["app", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let mut overview = openrouter::Overview::default();
        overview.catalog_at = now_ms();
        overview.catalog_scope = openrouter::CatalogScope::Key;
        overview.models = (0..4096)
            .rev()
            .map(|i| openrouter::Model {
                id: format!("vendor/model-{i:04}"),
                name: format!("Model {i}"),
                context: Some(128_000),
                input_usd_per_million: Some(1.),
                ..Default::default()
            })
            .collect();
        let before = std::fs::read(app.store.root.join("state.sqlite3")).unwrap();
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        let choices = app.openrouter_models.options.options();
        assert_eq!(choices.len(), 4096);
        assert_eq!(choices.first().unwrap().id, "vendor/model-0000");
        let chosen = choices.last().unwrap().clone();
        let _ = app.update(Message::OpenRouterModelSelected(chosen.clone()));
        assert_eq!(
            app.openrouter_models.model(&app.openrouter).unwrap().id,
            "vendor/model-4095"
        );
        // Reordered responses and price-only updates keep the same picker options allocation.
        let options = app.openrouter_models.options.options().as_ptr();
        overview.models.reverse();
        overview.models.last_mut().unwrap().input_usd_per_million = Some(2.5);
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        assert_eq!(options, app.openrouter_models.options.options().as_ptr());
        assert_eq!(
            app.openrouter_models
                .model(&app.openrouter)
                .unwrap()
                .input_usd_per_million,
            Some(2.5)
        );
        overview.models.last_mut().unwrap().name = "Renamed model".into();
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        assert_eq!(
            app.openrouter_models.selected.as_ref().unwrap().name,
            "Renamed model"
        );
        let _ = app.update(Message::OpenRouterModelSelected(ModelChoice {
            id: "missing/model".into(),
            name: "Bogus".into(),
        }));
        assert_eq!(
            app.openrouter_models.selected.as_ref().unwrap().id,
            chosen.id
        );
        overview.models.pop();
        let _ = app.update(Message::OpenRouterLoaded(overview.clone()));
        assert!(app.openrouter_models.selected.is_none());
        let _ = app.update(Message::OpenRouterModelSelected(chosen));
        assert!(app.openrouter_models.selected.is_none());
        overview.models.clear();
        let _ = app.update(Message::OpenRouterLoaded(overview));
        assert!(app.openrouter_models.options.options().is_empty());
        assert_eq!(app.mode, RoutingMode::Standalone);
        assert!(app.routing_target.is_none());
        assert_eq!(
            before,
            std::fs::read(app.store.root.join("state.sqlite3")).unwrap()
        );
    }

    #[test]
    fn capture_fixture_populates_the_same_picker_and_selects_by_id() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = dir.path().join("openrouter.json");
        std::fs::write(
            &fixture,
            r#"{"models":[{"id":"vendor/example","name":"Example","context":200000}]}"#,
        )
        .unwrap();
        let mut args = Args::try_parse_from(["app", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        args.capture_openrouter = Some(fixture);
        args.capture_openrouter_model = Some("vendor/example".into());
        let app = App::new(Store::open(dir.path().join("private")).unwrap(), args).0;
        assert_eq!(app.openrouter_models.options.options().len(), 1);
        assert_eq!(
            app.openrouter_models
                .model(&app.openrouter)
                .unwrap()
                .context,
            Some(200_000)
        );
    }
    #[test]
    fn capture_cloud_access_requires_explicit_opt_in_and_cannot_mix_fixtures() {
        let base = ["app", "--capture", "test.png", "--data-dir", "private"];
        assert!(!Args::try_parse_from(base).unwrap().capture_live_openrouter);
        assert!(Args::try_parse_from(["app", "--capture-live-openrouter"]).is_err());
        assert!(
            Args::try_parse_from(base.into_iter().chain(["--capture-live-openrouter"]))
                .unwrap()
                .capture_live_openrouter
        );
        for extra in [
            ["--capture-home", "fixture"],
            ["--capture-openrouter", "fixture.json"],
        ] {
            assert!(
                Args::try_parse_from(
                    base.into_iter()
                        .chain(["--capture-live-openrouter"])
                        .chain(extra)
                )
                .is_err()
            );
        }
    }
    #[test]
    fn inventory_keeps_both_owners_and_selection_survives_background_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let account = crew::Account {
            key: "codex:work".into(),
            id: "work".into(),
            label: "Work".into(),
            harness: "codex".into(),
            ..Default::default()
        };
        let snapshot = crew::Snapshot {
            accounts: vec![account],
            ..Default::default()
        };
        let _ = app.update(Message::InventoryLoaded(
            true,
            Ok(snapshot.clone()),
            Default::default(),
        ));
        let _ = app.update(Message::StandaloneUsage(
            app.mode_epoch,
            Ok(snapshot.clone()),
        ));
        let keys = app
            .all_accounts()
            .iter()
            .map(|a| a.key())
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec!["openrouter", "crew:codex:work", "private:codex:work"]
        );
        let _ = app.update(Message::Inspect("openrouter".into()));
        assert_eq!(app.account_tab, Detail::Models);
        assert_eq!(app.inspected.as_deref(), Some("openrouter"));
        let _ = app.update(Message::ModelFilter("vendor/model".into()));
        let _ = app.update(Message::Inspect("crew:codex:work".into()));
        assert_eq!(app.inspected.as_deref(), Some("crew:codex:work"));
        assert_eq!(app.account_tab, Detail::Limits);
        assert!(app.model_filter.is_empty());
        let _ = app.update(Message::InventoryLoaded(
            true,
            Ok(snapshot.clone()),
            Default::default(),
        ));
        assert_eq!(app.inspected.as_deref(), Some("crew:codex:work"));
        let _ = app.update(Message::Inspect("crew:codex:work".into()));
        assert!(app.inspected.is_none());
        app.account_page = 2;
        let _ = app.update(Message::Filter("openrouter".into()));
        assert_eq!(app.account_page, 0);
        // Routing ownership is independent of observed account inventory.
        app.mode = RoutingMode::Crew;
        assert_eq!(
            app.all_accounts()
                .iter()
                .map(|a| a.key())
                .collect::<Vec<_>>(),
            keys
        );
        let _ = app.update(Message::InventoryLoaded(
            false,
            Err("temporarily unreadable".into()),
            Default::default(),
        ));
        assert_eq!(app.private_inventory.as_ref().unwrap().accounts.len(), 1);
    }

    #[test]
    fn peak_used_pct_rejects_non_finite_and_out_of_range_values() {
        let make = |pct: f64| trogdor::usage::Limit {
            label: "5h".into(),
            used_pct: pct,
            reset_at: None,
            observed_at: 1,
            local_budget: false,
            unconfirmed: false,
        };
        assert_eq!(peak_used_pct(&[]), None);
        let a = make(42.0);
        let b = make(88.5);
        assert_eq!(peak_used_pct(&[&a, &b]), Some(88.5));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1, 100.1] {
            let corrupt = make(bad);
            assert_eq!(peak_used_pct(&[&a, &corrupt]), None);
        }
    }
}
