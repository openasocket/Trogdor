//! Reset Tracker & Reset Predictor page: live personal reset countdowns, provider-wide global
//! reset feeds (`antigravityreset.com`, `codex-reset.com`, `claude-resets.com`,
//! `costgoat.com/resets`), banked reset credits, and opt-in expiring-quota harvest controls.

use super::*;
use appearance::{
    Colors, compact, panel, primary, provider_colors, secondary, status_pill, sub_card,
};
use iced::{
    Alignment, Border, Fill, Length,
    widget::{Space, button, checkbox, column, container, row, scrollable, text},
};
use trogdor::resets::{
    ANTIGRAVITY_RESET_URL, AccountResetInput, CLAUDE_RESETS_URL, CODEX_RESET_URL,
    COSTGOAT_RESETS_URL, PredictorKind, ProviderResetForecast, ResetKind, ResetProvider,
    ResetTrend, compute_forecasts, evaluate_reset_predictor,
};

pub(super) fn format_countdown(ms_until: i64) -> String {
    if ms_until <= 0 {
        return "due now".into();
    }
    let total_mins = ms_until / 60_000;
    let days = total_mins / (60 * 24);
    let hours = (total_mins % (60 * 24)) / 60;
    let mins = total_mins % 60;
    if days > 0 {
        format!("in {days}d {hours}h")
    } else if hours > 0 {
        format!("in {hours}h {mins:02}m")
    } else {
        format!("in {}m", mins.max(1))
    }
}

fn format_date_short(ts_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %-d, %-I:%M %p")
                .to_string()
        })
        .unwrap_or_else(|| "Unknown".into())
}

fn format_day_only(ts_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%b %-d")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}

fn short_window_label(label: &str) -> String {
    let lower = label.to_ascii_lowercase();
    if lower.contains("5-hour") || lower.contains("5h") || lower.contains("session") {
        "5h window".into()
    } else if lower.contains("weekly") || lower.contains("7-day") || lower.contains("7d") {
        "Weekly".into()
    } else if lower.contains("daily") || lower.contains("24h") {
        "Daily".into()
    } else if lower.contains("monthly") || lower.contains("30d") {
        "Monthly".into()
    } else {
        compact(label, 24)
    }
}

fn accent_card<'a>(
    content: impl Into<Element<'a, Message>>,
    accent_color: iced::Color,
    c: Colors,
) -> Element<'a, Message> {
    container(content)
        .padding([10, 12])
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(appearance::mix(c.surface, accent_color, 0.045).into()),
            text_color: Some(c.ink),
            border: Border {
                width: 1.0,
                color: appearance::mix(c.border_subtle, accent_color, 0.42),
                radius: 10.into(),
            },
            ..Default::default()
        })
        .into()
}

pub(super) fn prob_bar_portions(pct: u8) -> (u16, u16) {
    let filled = u16::from(pct.min(100));
    (filled, 100 - filled)
}

fn prob_bar<'a>(
    label: &'a str,
    pct: u8,
    fill_color: iced::Color,
    c: Colors,
) -> Element<'a, Message> {
    let (filled, empty) = prob_bar_portions(pct);
    let mut bar = row![].width(Fill).height(6);
    if filled > 0 {
        bar = bar.push(
            container(Space::new().width(Fill).height(6))
                .width(Length::FillPortion(filled))
                .style(move |_| container::Style {
                    background: Some(fill_color.into()),
                    border: Border {
                        radius: 3.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );
    }
    if empty > 0 {
        bar = bar.push(Space::new().width(Length::FillPortion(empty)));
    }
    let track = container(bar)
        .width(Fill)
        .height(6)
        .style(move |_| container::Style {
            background: Some(c.surface.into()),
            border: Border {
                width: 1.0,
                color: c.border_subtle,
                radius: 3.into(),
            },
            ..Default::default()
        });
    column![
        row![
            text(label).size(10).color(c.muted).width(Fill),
            text(format!("{pct}%"))
                .size(11)
                .font(appearance::font_semibold())
                .color(fill_color),
        ]
        .align_y(Alignment::Center),
        track,
    ]
    .spacing(3)
    .width(Fill)
    .into()
}

impl App {
    pub(super) fn collect_account_reset_inputs(&self, now: i64) -> Vec<AccountResetInput> {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let policy = self.effective_policy();
        let max_age_ms = i64::try_from(policy.stale_after_secs)
            .unwrap_or(180)
            .saturating_mul(1_000);
        for (prefix, snap) in [
            ("private", self.private_inventory.as_ref()),
            ("crew", self.crew_inventory.as_ref()),
        ] {
            let Some(snap) = snap else { continue };
            for a in &snap.accounts {
                let full_key = format!("{prefix}:{}", a.key);
                if self.removed_accounts.contains(&full_key) || !seen.insert(full_key.clone()) {
                    continue;
                }
                let Some(provider) = ResetProvider::parse(&a.harness) else {
                    continue;
                };
                let is_active_default =
                    trogdor::shim::ShimTool::parse(&a.harness).is_some_and(|tool| {
                        self.is_account_effective_system_default(
                            tool,
                            &full_key,
                            &a.root,
                            prefix == "private",
                        )
                    });
                let non_local: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
                let has_fresh_quota = !non_local.is_empty()
                    && non_local.iter().all(|l| {
                        l.used_pct.is_finite()
                            && (0.0..=100.0).contains(&l.used_pct)
                            && l.fresh(now)
                            && now.saturating_sub(l.observed_at) <= max_age_ms
                    });
                out.push(AccountResetInput {
                    account_key: full_key,
                    label: a.label.clone(),
                    provider,
                    is_active_default,
                    has_fresh_quota,
                    limits: a.limits.clone(),
                    reset_credits: a.reset_credits.clone(),
                });
            }
        }
        // Fallback for standalone-only / demo snapshots when Crew/private inventories are empty.
        if out.is_empty()
            && let Some(snap) = self.snapshot.as_ref()
        {
            for v in &snap.accounts {
                let Some(provider) = ResetProvider::parse(v.account.provider.as_str()) else {
                    continue;
                };
                let full_key = format!(
                    "standalone:{}:{}",
                    v.account.provider.as_str(),
                    v.account.id
                );
                if !seen.insert(full_key.clone()) {
                    continue;
                }
                let limits: Vec<trogdor::usage::Limit> = v
                    .observation
                    .as_ref()
                    .map(|o| {
                        o.windows
                            .iter()
                            .map(|w| trogdor::usage::Limit {
                                label: w.label.clone(),
                                used_pct: w.used_pct,
                                reset_at: w.resets_at_ms,
                                observed_at: o.observed_at_ms,
                                local_budget: false,
                                unconfirmed: !o.quota_complete,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let has_fresh_quota = !limits.is_empty()
                    && limits
                        .iter()
                        .all(|l| l.fresh(now) && now.saturating_sub(l.observed_at) <= max_age_ms);
                out.push(AccountResetInput {
                    account_key: full_key,
                    label: format!("{} · {}", provider.display_name(), v.account.id),
                    provider,
                    is_active_default: v.active,
                    has_fresh_quota,
                    limits,
                    reset_credits: None,
                });
            }
        }
        out
    }

    pub(super) fn refresh_reset_trackers(&mut self, force: bool) -> Task<Message> {
        if self.reset_tracker_polling || self.args.capture.is_some() {
            return Task::none();
        }
        if self.args.demo {
            self.reset_tracker_cache = trogdor::resets::demo_cache(now_ms());
            return Task::none();
        }
        let now = now_ms();
        // Throttle automatic background fetches to once per 30 minutes unless manually requested.
        if !force
            && self.reset_tracker_cache.fetched_at_ms > 0
            && now.saturating_sub(self.reset_tracker_cache.fetched_at_ms) < 30 * 60 * 1_000
        {
            return Task::none();
        }
        self.reset_tracker_polling = true;
        let store = self.store.clone();
        Task::perform(
            async move {
                let fetched = trogdor::resets::fetch_all_trackers(now_ms()).await;
                if fetched.validate().is_ok() && !fetched.events.is_empty() {
                    let save_copy = fetched.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        store.save_reset_tracker_cache(&save_copy)
                    })
                    .await;
                }
                fetched
            },
            Message::ResetTrackersLoaded,
        )
    }

    /// Opt-in Reset Predictor harvest check: when enabled by the user, if a provider has a
    /// verified-ready low-utilization account flagged for `HarvestBeforeReset` (imminent personal
    /// reset <= 12h or global 48h probability >= 45%, unused >= 55%) and the current default is NOT
    /// already a harvest candidate, returns a `(ShimTool, ToolDefault, label, unused_pct)` switch.
    pub(super) fn pick_reset_harvest_switch(
        &self,
        candidates: &[trogdor::handoff::CandidateAccount],
        policy: &trogdor::model::Policy,
        defaults: &trogdor::shim::ActiveDefaults,
        now: i64,
    ) -> Option<(
        trogdor::shim::ShimTool,
        trogdor::shim::ToolDefault,
        String,
        f64,
    )> {
        if !policy.reset_predictor_harvest {
            return None;
        }
        let forecasts = compute_forecasts(&self.reset_tracker_cache, now);
        let inputs = self.collect_account_reset_inputs(now);
        let signals = evaluate_reset_predictor(&inputs, &forecasts, now);
        for sig in signals
            .iter()
            .filter(|s| s.kind == PredictorKind::HarvestBeforeReset)
        {
            if sig.is_active_default || !sig.has_fresh_quota || sig.unused_headroom_pct < 55.0 {
                continue;
            }
            let urgent_personal = sig
                .next_personal_reset_ms
                .is_some_and(|r| r > now && r.saturating_sub(now) <= 12 * 3_600_000);
            let urgent_global = sig.provider_prob_48h_pct >= 45;
            if !urgent_personal && !urgent_global {
                continue;
            }
            let Some(tool) = trogdor::shim::ShimTool::parse(sig.provider.as_str()) else {
                continue;
            };
            if self.pending_drains.contains_key(&tool) {
                continue;
            }
            // Do not oscillate if the current default for this provider is ALREADY harvesting.
            let current_already_harvesting = signals.iter().any(|other| {
                other.provider == sig.provider
                    && other.is_active_default
                    && other.kind == PredictorKind::HarvestBeforeReset
            });
            if current_already_harvesting {
                continue;
            }
            let Some(cand) = candidates.iter().find(|c| c.account_key == sig.account_key) else {
                continue;
            };
            if !cand.is_verified_ready_for_source(Some(cand.harness), policy, now) {
                continue;
            }
            if defaults
                .get(tool)
                .is_some_and(|cur| cur.account_key == cand.account_key)
            {
                continue;
            }
            let entry = trogdor::shim::ToolDefault {
                account_key: cand.account_key.clone(),
                label: cand.label.clone(),
                env_home: cand.env_home.clone(),
                config_root: cand.config_root.clone(),
                set_at_ms: now,
            };
            return Some((tool, entry, sig.headline.clone(), sig.unused_headroom_pct));
        }
        None
    }

    pub(super) fn resets_view(&self, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let forecasts = compute_forecasts(&self.reset_tracker_cache, now);
        let inputs = self.collect_account_reset_inputs(now);
        let signals = evaluate_reset_predictor(&inputs, &forecasts, now);
        let candidates = self.handoff_candidates();
        let locked = self.host_mutation_busy() || self.args.demo;

        let sync_label = if self.reset_tracker_polling {
            "Syncing feeds…".to_string()
        } else if self.reset_tracker_cache.fetched_at_ms > 0 {
            format!(
                "Synced {}",
                monitoring::age(self.reset_tracker_cache.fetched_at_ms, now)
            )
        } else {
            "Not synced yet".to_string()
        };
        let sync_color = if self.reset_tracker_polling {
            c.accent
        } else if self.reset_tracker_cache.fetched_at_ms > 0 {
            c.positive
        } else {
            c.muted
        };

        let header = row![
            column![
                text("Reset Tracker & Predictor")
                    .size(19)
                    .font(appearance::font_semibold()),
                text(
                    "Track personal rolling quota resets, global provider reset waves, banked credits, and expiring-quota harvest."
                )
                .size(11)
                .color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            status_pill(&sync_label, sync_color, c),
            button(
                text(if self.reset_tracker_polling {
                    "Refreshing…"
                } else {
                    "Refresh feeds"
                })
                .size(12)
                .font(appearance::font_semibold())
            )
            .padding([6, 12])
            .style(secondary)
            .on_press_maybe(
                (!self.reset_tracker_polling).then_some(Message::RefreshResetTrackers)
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        // 1. Reset Predictor card + opt-in Auto-Harvest toggle
        let mut predictor_body = column![
            row![
                column![
                    text("Reset Predictor")
                        .size(14)
                        .font(appearance::font_semibold()),
                    text(
                        "Combines historical provider reset trends with your accounts' personal reset countdowns and banked reset credits."
                    )
                    .size(11)
                    .color(c.muted),
                ]
                .spacing(2)
                .width(Fill),
                checkbox(self.policy.reset_predictor_harvest)
                    .label("Auto-harvest expiring quota")
                    .text_size(12)
                    .style(appearance::checkbox_style)
                    .on_toggle_maybe(
                        (!self.busy && !self.args.demo)
                            .then_some(Message::ToggleResetPredictorHarvest)
                    ),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(8);

        if signals.is_empty() {
            predictor_body = predictor_body.push(
                text(
                    "No urgent reset actions right now — recommendations appear automatically when an account has high unused headroom before a reset or low headroom with banked/imminent relief."
                )
                .size(11)
                .color(c.muted),
            );
        } else {
            let mut sig_col = column![].spacing(6);
            for sig in signals.iter().take(6) {
                let pcol = provider_colors(sig.provider.as_str(), c).accent;
                let (badge_txt, badge_col) = match sig.kind {
                    PredictorKind::HarvestBeforeReset => ("Use before reset", c.warning),
                    PredictorKind::RedeemBankedReset => ("Banked reset", c.positive),
                    PredictorKind::ResetReliefSoon => ("Relief soon", c.accent),
                };
                let mut right_actions = row![status_pill(badge_txt, badge_col, c)]
                    .spacing(6)
                    .align_y(Alignment::Center);

                if sig.kind == PredictorKind::HarvestBeforeReset
                    && !sig.is_active_default
                    && let Some(tool) = trogdor::shim::ShimTool::parse(sig.provider.as_str())
                    && let Some(cand) = candidates
                        .iter()
                        .find(|cand| cand.account_key == sig.account_key)
                {
                    let entry = trogdor::shim::ToolDefault {
                        account_key: cand.account_key.clone(),
                        label: cand.label.clone(),
                        env_home: cand.env_home.clone(),
                        config_root: cand.config_root.clone(),
                        set_at_ms: now,
                    };
                    let (active_sessions, burning) = self.provider_active_work(tool);
                    let msg = if active_sessions > 0 || burning {
                        Message::ShimQueueDrain(tool, entry)
                    } else {
                        Message::ShimSetDefaultNow(tool, entry)
                    };
                    right_actions = right_actions.push(
                        button(text("Use now").size(11).font(appearance::font_semibold()))
                            .padding([5, 10])
                            .style(primary)
                            .on_press_maybe((!locked).then_some(msg)),
                    );
                } else if sig.kind == PredictorKind::RedeemBankedReset {
                    right_actions = right_actions.push(
                        button(text("Tracker ↗").size(11))
                            .padding([5, 9])
                            .style(secondary)
                            .on_press(Message::OpenResetTrackerUrl(
                                sig.provider.tracker_url().into(),
                            )),
                    );
                }

                sig_col = sig_col.push(accent_card(
                    row![
                        column![
                            row![
                                text(compact(&sig.label, 34))
                                    .size(12)
                                    .font(appearance::font_semibold()),
                                text(sig.headline.clone()).size(11).color(badge_col),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            text(sig.detail.clone()).size(11).color(c.muted),
                        ]
                        .spacing(2)
                        .width(Fill),
                        right_actions,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    pcol,
                    c,
                ));
            }
            predictor_body = predictor_body.push(sig_col);
        }
        let predictor_card = sub_card(predictor_body, c);

        // 2. Your Accounts — Personal Reset Schedule
        let mut account_rows = column![].spacing(6);
        let mut sorted_inputs = inputs;
        sorted_inputs.sort_by_key(|a| {
            a.limits
                .iter()
                .filter(|l| !l.local_budget)
                .filter_map(|l| l.reset_at.filter(|&r| r > 0 && r > now))
                .min()
                .unwrap_or(i64::MAX)
        });
        if sorted_inputs.is_empty() {
            account_rows = account_rows.push(
                text("No connected accounts with quota windows found yet.")
                    .size(12)
                    .color(c.muted),
            );
        } else {
            for acc in &sorted_inputs {
                let pcol = provider_colors(acc.provider.as_str(), c).accent;
                let windows: Vec<&trogdor::usage::Limit> = acc
                    .limits
                    .iter()
                    .filter(|l| !l.local_budget && l.used_pct.is_finite())
                    .collect();
                let primary_windows = accounts::primary_quota_limits_from_slice(&acc.limits);
                let peak = primary_windows
                    .iter()
                    .filter(|l| l.used_pct.is_finite())
                    .map(|l| l.used_pct)
                    .reduce(f64::max)
                    .unwrap_or(0.0);
                let mut reset_parts = Vec::new();
                let mut reset_parts_full = Vec::new();
                for w in windows.iter().take(3) {
                    let cd = w
                        .reset_at
                        .filter(|&r| r > 0)
                        .map(|r| {
                            format!("{} ({})", format_countdown(r - now), format_date_short(r))
                        })
                        .unwrap_or_else(|| "reset date not reported".into());
                    let short_lbl = short_window_label(&w.label);
                    reset_parts.push(format!("{short_lbl}: {:.0}% · {cd}", w.used_pct));
                    reset_parts_full.push(format!("{}: {:.0}% · {cd}", w.label, w.used_pct));
                }
                let reset_summary = if reset_parts.is_empty() {
                    "Quota not checked yet — refresh on Accounts to read reset windows.".into()
                } else {
                    reset_parts.join("   ·   ")
                };
                let reset_summary_full = if reset_parts_full.is_empty() {
                    reset_summary.clone()
                } else {
                    reset_parts_full.join("  |  ")
                };

                let mut badges = row![].spacing(6).align_y(Alignment::Center);
                if acc.is_active_default {
                    badges = badges.push(status_pill("Active default", c.positive, c));
                }
                if let Some(rc) = &acc.reset_credits {
                    let (eff_count, _) = accounts::effective_reset_credits(rc, now);
                    if eff_count > 0 {
                        badges = badges.push(status_pill(
                            format!(
                                "{eff_count} banked {}",
                                if eff_count == 1 { "reset" } else { "resets" }
                            ),
                            c.accent,
                            c,
                        ));
                    }
                }
                if windows.is_empty() {
                    badges = badges.push(status_pill("Unchecked", c.muted, c));
                } else {
                    let pct_col = if peak >= 90.0 {
                        c.negative
                    } else if peak >= 70.0 {
                        c.warning
                    } else {
                        c.positive
                    };
                    badges = badges.push(status_pill(format!("{peak:.0}% used"), pct_col, c));
                }

                let mut card_col = column![
                    row![
                        appearance::status_dot(pcol, 7.0),
                        text(compact(&acc.label, 38))
                            .size(13)
                            .font(appearance::font_semibold())
                            .width(Fill),
                        badges,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    appearance::hint_colored(reset_summary, c.muted, reset_summary_full, c),
                ]
                .spacing(5);
                if !windows.is_empty() {
                    let bar_col = appearance::semantic_quota_color(peak as f32, pcol, c);
                    let remaining_frac = ((100.0 - peak) / 100.0).clamp(0.0, 1.0) as f32;
                    let filled = ((remaining_frac * 1000.0).round() as u16).clamp(0, 1000);
                    let empty = 1000u16.saturating_sub(filled);
                    let mut bar = row![].width(Fill).height(4);
                    if filled > 0 {
                        bar = bar.push(
                            container(Space::new().width(Fill).height(4))
                                .width(Length::FillPortion(filled))
                                .style(move |_| container::Style {
                                    background: Some(bar_col.into()),
                                    border: Border {
                                        radius: 2.into(),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }),
                        );
                    }
                    if empty > 0 {
                        bar = bar.push(Space::new().width(Length::FillPortion(empty)));
                    }
                    card_col =
                        card_col.push(container(bar).width(Fill).height(4).clip(true).style(
                            move |_| container::Style {
                                background: Some(c.well.into()),
                                border: Border {
                                    radius: 2.into(),
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                        ));
                }
                account_rows = account_rows.push(accent_card(card_col, pcol, c));
            }
        }
        let personal_section = sub_card(
            column![
                row![
                    text("Your Accounts — Upcoming Personal Resets")
                        .size(14)
                        .font(appearance::font_semibold())
                        .width(Fill),
                    button(text("Refresh quotas").size(11))
                        .padding([4, 9])
                        .style(secondary)
                        .on_press_maybe((!self.quota_polling).then_some(Message::RefreshQuotas)),
                ]
                .align_y(Alignment::Center),
                account_rows,
            ]
            .spacing(8),
            c,
        );

        // 3. Provider Global Reset Trackers & Forecasts (2x2 grid)
        let card_for = |fc: &ProviderResetForecast| -> Element<'_, Message> {
            let pcol = provider_colors(fc.provider.as_str(), c).accent;
            let trend_col = match fc.trend {
                ResetTrend::Overdue => c.warning,
                ResetTrend::Accelerating => c.accent,
                ResetTrend::Steady => c.positive,
                ResetTrend::Sparse => c.muted,
            };
            let since_txt = fc
                .days_since_last
                .map(|d| format!("{d:.1}d ago"))
                .unwrap_or_else(|| "No data".into());
            let cadence_txt = fc
                .recent_median_days
                .map(|d| format!("~{d:.1}d median"))
                .unwrap_or_else(|| "cadence unknown".into());

            let mut card_col = column![
                row![
                    text(fc.provider.display_name())
                        .size(14)
                        .font(appearance::font_semibold())
                        .color(pcol)
                        .width(Fill),
                    status_pill(fc.trend.label(), trend_col, c),
                    button(text(format!("{} ↗", fc.provider.tracker_label())).size(10))
                        .padding([3, 7])
                        .style(secondary)
                        .on_press(Message::OpenResetTrackerUrl(
                            fc.provider.tracker_url().into()
                        )),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                row![
                    text(format!("Last reset: {since_txt}"))
                        .size(11)
                        .font(appearance::font_semibold()),
                    text(format!("·  {cadence_txt}  ·  {} logged", fc.total_events))
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(4),
                row![
                    prob_bar("Next 24h", fc.prob_24h_pct, pcol, c),
                    prob_bar("Next 48h", fc.prob_48h_pct, trend_col, c),
                ]
                .spacing(10),
            ]
            .spacing(6);

            let mut meta_bits = Vec::new();
            meta_bits.push(format!("Model: {} ({})", fc.model_source, fc.confidence));
            if let Some(win) = &fc.typical_window_utc {
                meta_bits.push(format!("Typical window: {win}"));
            }
            if let Some(until) = fc.active_banked_until_ms {
                meta_bits.push(format!(
                    "Banked reset valid until {}",
                    format_day_only(until)
                ));
            }
            card_col = card_col.push(text(meta_bits.join("  ·  ")).size(10).color(c.muted));

            if !fc.recent_events.is_empty() {
                let mut ev_col = column![].spacing(3);
                for ev in fc.recent_events.iter().take(4) {
                    let kind_tag = match ev.kind {
                        ResetKind::Banked => "Banked",
                        ResetKind::Global => "Global",
                    };
                    let note = if ev.note.is_empty() {
                        ev.scope.clone()
                    } else {
                        compact(&ev.note, 56)
                    };
                    ev_col = ev_col.push(
                        row![
                            text(format_day_only(ev.occurred_at_ms))
                                .size(10)
                                .font(appearance::font_semibold())
                                .width(46),
                            text(kind_tag).size(10).color(pcol).width(42),
                            text(note).size(10).color(c.muted).width(Fill),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    );
                }
                card_col = card_col.push(appearance::divider(c)).push(ev_col);
            }

            accent_card(card_col, pcol, c)
        };

        let mut grid = column![].spacing(10);
        if forecasts.len() >= 4 {
            grid = grid
                .push(
                    row![
                        container(card_for(&forecasts[0])).width(Fill),
                        container(card_for(&forecasts[1])).width(Fill),
                    ]
                    .spacing(10),
                )
                .push(
                    row![
                        container(card_for(&forecasts[2])).width(Fill),
                        container(card_for(&forecasts[3])).width(Fill),
                    ]
                    .spacing(10),
                );
        }

        let refs_bar = sub_card(
            row![
                text("Reference trackers:")
                    .size(11)
                    .font(appearance::font_semibold())
                    .color(c.muted),
                button(text("antigravityreset.com ↗").size(11))
                    .padding([4, 8])
                    .style(secondary)
                    .on_press(Message::OpenResetTrackerUrl(ANTIGRAVITY_RESET_URL.into())),
                button(text("codex-reset.com ↗").size(11))
                    .padding([4, 8])
                    .style(secondary)
                    .on_press(Message::OpenResetTrackerUrl(CODEX_RESET_URL.into())),
                button(text("claude-resets.com ↗").size(11))
                    .padding([4, 8])
                    .style(secondary)
                    .on_press(Message::OpenResetTrackerUrl(CLAUDE_RESETS_URL.into())),
                button(text("costgoat.com/resets ↗").size(11))
                    .padding([4, 8])
                    .style(secondary)
                    .on_press(Message::OpenResetTrackerUrl(COSTGOAT_RESETS_URL.into())),
                Space::new().width(Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            c,
        );

        let mut body = column![predictor_card, personal_section, grid, refs_bar].spacing(10);
        if !self.reset_tracker_cache.source_errors.is_empty() {
            body = body.push(
                text(format!(
                    "Feed notice: {}",
                    self.reset_tracker_cache.source_errors.join(" ")
                ))
                .size(11)
                .color(c.warning),
            );
        }

        panel(
            column![
                header,
                scrollable(
                    container(body)
                        .padding(iced::Padding {
                            top: 0.0,
                            right: 4.0,
                            bottom: 8.0,
                            left: 0.0,
                        })
                        .width(Fill)
                )
                .height(Fill),
            ]
            .spacing(10)
            .height(Fill),
            c,
        )
        .height(Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prob_bar_portions_split_filled_and_empty_proportionally_across_full_range() {
        assert_eq!(prob_bar_portions(0), (0, 100));
        assert_eq!(prob_bar_portions(5), (5, 95));
        assert_eq!(prob_bar_portions(42), (42, 58));
        assert_eq!(prob_bar_portions(99), (99, 1));
        assert_eq!(prob_bar_portions(100), (100, 0));
        assert_eq!(prob_bar_portions(255), (100, 0));
        let c = appearance::colors(trogdor::model::DesktopTheme::Graphite);
        for pct in [0u8, 5, 50, 100, 250] {
            let _ = prob_bar("24h reset probability", pct, c.accent, c);
        }
    }
}
