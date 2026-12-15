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
        if self.routing_mode() == RoutingMode::Crew {
            return vec![];
        }
        let now = now_ms();
        let mut sections = Vec::new();
        if let Some(r) = &self.next_routes {
            if !r.fresh(now) {
                sections.push(Entry::group(
                    "Transfer alerts",
                    vec![Entry::text("Status expired · refresh required")],
                ));
            } else if !r.warnings.is_empty() {
                sections.push(Entry::group(
                    "Transfer alerts",
                    r.warnings
                        .iter()
                        .map(|(_, message)| Entry::text(message))
                        .collect(),
                ));
            }
        }
        let next = if self.routing_target.is_some() {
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
        sections.push(Entry::group("Next account · provisional by client", next));
        sections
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
                primary_used_pct: None,
                quota_fresh: false,
                quota_summary: String::new(),
                reset_summary: String::new(),
                shared_login: false,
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
                    let tool = trogdor::shim::ShimTool::parse(&a.harness);
                    card.active = self.is_account_active_role(tool, &card.key, a, !is_crew, now);
                    card.burning = burning;
                    if burning {
                        card.live_rate = format!("{}/m", rate(velocity));
                    }
                    let qstate = accounts::classify_quota(a, now);
                    card.primary_used_pct = match qstate {
                        accounts::QuotaDisplayState::Fresh(p)
                        | accounts::QuotaDisplayState::Standby(p)
                        | accounts::QuotaDisplayState::Stale(p) => valid_percent(p),
                        accounts::QuotaDisplayState::Unconfirmed => None,
                    };
                    card.quota_fresh = matches!(qstate, accounts::QuotaDisplayState::Fresh(_));
                    card.quota_summary = accounts::quota_summary(a, now);
                    card.reset_summary = accounts::quota_reset_summary(a, now);
                    card.shared_login = !self.duplicate_claude_siblings(&card.key, a).is_empty();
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
                    card.primary_used_pct =
                        accounts::capacity_percent(o.total_usage, o.total_credits)
                            .and_then(valid_percent);
                    card.quota_fresh = credit_fresh;
                    card.quota_summary = format!("{} credit", dollars(o.balance()));
                    card.reset_summary = if o.configured {
                        format!("{} spent today", dollars(o.daily))
                    } else {
                        "Not linked".into()
                    };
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
        let usage_snap = self.usage_snapshot_arc();
        let burn_breakdown =
            projections::burn_breakdown(&burn_inputs, usage_snap.as_deref(), cards.len(), now);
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
        let live_burn = burn_breakdown.total_live_velocity;
        let resets = self.menu_resets_summary(now);
        let maestro = self.menu_maestro_summary(now);
        Dashboard {
            theme: self.theme,
            default_view: self.status_bar_view,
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
            resets,
            maestro,
            sections: entries,
        }
    }
    fn menu_resets_summary(&self, now: i64) -> ResetsSummary {
        let forecasts = trogdor::resets::compute_forecasts(&self.reset_tracker_cache, now);
        let mut inputs = self.collect_account_reset_inputs(now);
        let signals = trogdor::resets::evaluate_reset_predictor(&inputs, &forecasts, now);

        let harvest_by_key: std::collections::BTreeMap<&str, String> = signals
            .iter()
            .filter(|s| s.kind == trogdor::resets::PredictorKind::HarvestBeforeReset)
            .map(|s| (s.account_key.as_str(), "Harvest".into()))
            .collect();

        inputs.sort_by_key(|a| {
            accounts::primary_quota_limits_from_slice(&a.limits)
                .into_iter()
                .filter_map(|l| l.reset_at.filter(|&r| r > 0 && r > now))
                .min()
                .unwrap_or(i64::MAX)
        });

        let imminent_cutoff = now.saturating_add(12 * 3_600 * 1_000);
        let mut imminent_count = 0usize;
        let mut banked_credits = 0u32;
        for acc in &inputs {
            let primary = accounts::primary_quota_limits_from_slice(&acc.limits);
            let soonest_reset = primary
                .iter()
                .filter_map(|l| l.reset_at.filter(|&r| r > 0 && r > now))
                .min();
            if soonest_reset.is_some_and(|r| r <= imminent_cutoff) {
                imminent_count += 1;
            }
            let acc_credits = acc
                .reset_credits
                .as_ref()
                .map_or(0, |rc| accounts::effective_reset_credits(rc, now).0);
            banked_credits = banked_credits.saturating_add(acc_credits);
        }

        let mut personal = Vec::new();
        for acc in inputs.iter().take(12) {
            let primary = accounts::primary_quota_limits_from_slice(&acc.limits);
            let peak = accounts::peak_used_pct(&primary).and_then(valid_percent);
            let soonest_reset = primary
                .iter()
                .filter_map(|l| l.reset_at.filter(|&r| r > 0 && r > now))
                .min();
            let acc_credits = acc
                .reset_credits
                .as_ref()
                .map_or(0, |rc| accounts::effective_reset_credits(rc, now).0);

            let countdown = soonest_reset
                .map(|r| resets::format_countdown(r - now))
                .unwrap_or_else(|| "No reset date".into());
            let mut detail_parts = Vec::new();
            for l in primary.iter().take(2) {
                if let Some(p) = valid_percent(l.used_pct) {
                    let cd = l
                        .reset_at
                        .filter(|&r| r > 0 && r > now)
                        .map(|r| resets::format_countdown(r - now))
                        .unwrap_or_else(|| "—".into());
                    detail_parts.push(format!(
                        "{}: {:.0}% left ({cd})",
                        appearance::compact(&l.label, 18),
                        (100.0 - p).clamp(0.0, 100.0)
                    ));
                }
            }
            let reset_detail = if detail_parts.is_empty() {
                "Quota not checked yet".into()
            } else {
                detail_parts.join(" · ")
            };
            personal.push(ResetCard {
                key: acc.account_key.clone(),
                provider: acc.provider.as_str().into(),
                label: acc.label.clone(),
                is_active_default: acc.is_active_default,
                primary_used_pct: peak,
                fresh: acc.has_fresh_quota,
                countdown,
                reset_detail,
                banked_credits: acc_credits,
                harvest_tag: harvest_by_key.get(acc.account_key.as_str()).cloned(),
            });
        }

        let global_waves: Vec<GlobalWaveCard> = forecasts
            .iter()
            .take(5)
            .map(|fc| {
                let next_window = fc
                    .predicted_next_at_ms
                    .map(|at| {
                        if at > now {
                            format!("Est. {}", resets::format_countdown(at - now))
                        } else {
                            "Window active".into()
                        }
                    })
                    .unwrap_or_else(|| "Insufficient history".into());
                GlobalWaveCard {
                    provider: fc.provider.as_str().into(),
                    name: fc.provider.display_name().into(),
                    prob_24h: f64::from(fc.prob_24h_pct).clamp(0.0, 100.0),
                    prob_48h: f64::from(fc.prob_48h_pct).clamp(0.0, 100.0),
                    trend: fc.trend.label().into(),
                    next_window,
                }
            })
            .collect();

        ResetsSummary {
            total_accounts: inputs.len(),
            imminent_count,
            banked_credits,
            harvest_candidates: harvest_by_key.len(),
            personal,
            global_waves,
        }
    }
    fn menu_maestro_summary(&self, now: i64) -> MaestroSummary {
        use trogdor::maestro::{MaestroConnection, connection_pill};

        let (connection_label, connected) = match self.maestro_status.as_ref().map(|s| s.connection)
        {
            Some(conn) => (
                connection_pill(conn).into(),
                conn == MaestroConnection::Connected,
            ),
            None if self.maestro_loading => ("Checking…".into(), false),
            None => ("Not connected".into(), false),
        };

        let local_accounts: Vec<(String, &trogdor::crew::Account)> = self
            .all_accounts()
            .into_iter()
            .filter_map(|a| match a {
                Account::Local(_, acc) => Some((a.key(), acc)),
                Account::Cloud => None,
            })
            .collect();
        let threshold_pct = self.effective_policy().threshold_pct;

        let Some(fleet) = self.maestro_fleet.as_ref() else {
            return MaestroSummary {
                connection_label,
                connected,
                total_configured: 0,
                running_count: 0,
                near_limit_count: 0,
                queued_switches: self.maestro_pending_switches.len(),
                completed_switches: self
                    .maestro_switch_history
                    .iter()
                    .filter(|h| h.success)
                    .count(),
                auto_switch: self.maestro_auto_switch_enabled,
                agents: vec![],
            };
        };

        // O(A) account indexes so per-agent bound-account resolution is O(1) with zero syscalls.
        let mut by_full_key: std::collections::HashMap<
            (&str, &str),
            (&str, &trogdor::crew::Account),
        > = std::collections::HashMap::with_capacity(local_accounts.len());
        let mut by_short_key: std::collections::HashMap<
            (&str, &str),
            (&str, &trogdor::crew::Account),
        > = std::collections::HashMap::with_capacity(local_accounts.len());
        let mut by_norm_root: std::collections::HashMap<
            (&str, std::path::PathBuf),
            (&str, &trogdor::crew::Account),
        > = std::collections::HashMap::with_capacity(local_accounts.len());
        for (full_key, acc) in &local_accounts {
            by_full_key
                .entry((acc.harness.as_str(), full_key.as_str()))
                .or_insert((full_key.as_str(), *acc));
            by_short_key
                .entry((acc.harness.as_str(), acc.key.as_str()))
                .or_insert((full_key.as_str(), *acc));
            if !acc.root.as_os_str().is_empty() {
                by_norm_root
                    .entry((
                        acc.harness.as_str(),
                        trogdor::handoff::normalize_path_in_memory(&acc.root),
                    ))
                    .or_insert((full_key.as_str(), *acc));
            }
        }
        let resolve_fast = |agent: &trogdor::maestro::MaestroAgentInfo| {
            let tool = agent.shim_tool?;
            let provider = tool.provider_key();
            if let Some(bound_key) = agent.bound_account_key.as_deref() {
                if let Some(&hit) = by_full_key.get(&(provider, bound_key)) {
                    return Some(hit);
                }
                if let Some(&hit) = by_short_key.get(&(provider, bound_key)) {
                    return Some(hit);
                }
            }
            if let Some(bound_root) = agent.bound_config_root.as_deref()
                && !bound_root.as_os_str().is_empty()
            {
                let norm = trogdor::handoff::normalize_path_in_memory(bound_root);
                if let Some(&hit) = by_norm_root.get(&(provider, norm)) {
                    return Some(hit);
                }
            }
            None
        };

        let recent_cutoff = now.saturating_sub(24 * 60 * 60 * 1_000);
        let mut near_limit_count = 0usize;
        let mut ranked = Vec::with_capacity(fleet.agents.len());
        for agent in &fleet.agents {
            let bound = resolve_fast(agent);
            let near = bound.is_some_and(|(_, acc)| {
                matches!(
                    accounts::classify_quota(acc, now),
                    accounts::QuotaDisplayState::Fresh(p) if p >= threshold_pct
                )
            });
            if near {
                near_limit_count += 1;
            }
            ranked.push((agent, bound, near));
        }
        ranked.sort_by_cached_key(|&(a, _, near)| {
            let queued = self.maestro_pending_switches.contains_key(&a.id);
            (
                std::cmp::Reverse(a.busy),
                std::cmp::Reverse(queued),
                std::cmp::Reverse(near),
                std::cmp::Reverse(a.last_activity_at_ms),
                a.name.to_lowercase(),
            )
        });

        let agents = ranked
            .into_iter()
            .take(12)
            .map(|(agent, bound, _)| {
                let provider = agent
                    .shim_tool
                    .map(|t| t.provider_key().to_string())
                    .unwrap_or_else(|| agent.tool_type.clone());
                let pending = self.maestro_pending_switches.get(&agent.id);
                let status_label = if agent.remote {
                    "REMOTE".into()
                } else if pending.is_some() {
                    "SWITCH QUEUED".into()
                } else if agent.busy {
                    "RUNNING".into()
                } else if agent.open_tabs > 0
                    || agent.stats.turns_24h > 0
                    || agent
                        .last_activity_at_ms
                        .is_some_and(|t| t >= recent_cutoff)
                {
                    "ACTIVE".into()
                } else {
                    "IDLE".into()
                };
                let queued_summary = pending.map(|p| match &p.kind {
                    trogdor::maestro::PendingMaestroSwitchKind::SameProviderAccount { target } => {
                        format!("Next turn → {}", appearance::compact(&target.label, 24))
                    }
                    trogdor::maestro::PendingMaestroSwitchKind::CrossProvider {
                        target_tool,
                        target_account,
                        ..
                    } => format!(
                        "Convert → {} ({})",
                        target_tool.display_name(),
                        appearance::compact(&target_account.label, 18)
                    ),
                });
                let bound_account = bound
                    .map(|(_, acc)| acc.label.clone())
                    .or_else(|| agent.bound_account_label.clone())
                    .unwrap_or_else(|| "Native profile".into());
                let (quota_pct, quota_fresh, quota_label, shared_login) = match bound {
                    Some((full_key, acc)) => {
                        let q = accounts::classify_quota(acc, now);
                        let pct = match q {
                            accounts::QuotaDisplayState::Fresh(p)
                            | accounts::QuotaDisplayState::Standby(p)
                            | accounts::QuotaDisplayState::Stale(p) => valid_percent(p),
                            accounts::QuotaDisplayState::Unconfirmed => None,
                        };
                        (
                            pct,
                            matches!(q, accounts::QuotaDisplayState::Fresh(_)),
                            accounts::quota_summary(acc, now),
                            !self.duplicate_claude_siblings(full_key, acc).is_empty(),
                        )
                    }
                    None => (None, false, "Quota unverified".into(), false),
                };
                let total_tokens = agent
                    .stats
                    .total_input_tokens
                    .saturating_add(agent.stats.total_output_tokens)
                    .saturating_add(agent.stats.total_cache_read_tokens);
                let turns_summary = format!(
                    "{} turns ({} / 24h) · {} tok · ${:.2}",
                    agent.stats.total_turns,
                    agent.stats.turns_24h,
                    amount(total_tokens),
                    if agent.stats.total_cost_usd.is_finite() && agent.stats.total_cost_usd >= 0.0 {
                        agent.stats.total_cost_usd
                    } else {
                        0.0
                    }
                );
                MaestroMenuCard {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    group: agent.group_name.clone(),
                    provider,
                    status_label,
                    running: agent.busy,
                    queued_summary,
                    bound_account,
                    quota_pct,
                    quota_fresh,
                    quota_label,
                    turns_summary,
                    shared_login,
                }
            })
            .collect();

        MaestroSummary {
            connection_label,
            connected,
            total_configured: fleet.total_configured,
            running_count: fleet.running_count,
            near_limit_count,
            queued_switches: self.maestro_pending_switches.len(),
            completed_switches: self
                .maestro_switch_history
                .iter()
                .filter(|h| h.success)
                .count(),
            auto_switch: self.maestro_auto_switch_enabled,
            agents,
        }
    }
    pub(super) fn handle_tray_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::TogglePanel => return self.toggle_tray_panel(),
            Action::Refresh => return self.update(Message::Refresh),
            Action::SetStatusBarDefault(view) => {
                self.status_bar_view = view;
                self.tray_view = view;
                self.tray_page = 0;
                return self.persist_preferences();
            }
            _ => {}
        }
        let close = self.close_tray_panel();
        if self.routing_target.is_some() || self.setup.as_ref().is_some_and(setup::Setup::is_locked)
        {
            #[cfg(target_os = "macos")]
            native::activate();
            return Task::batch([close, iced::window::gain_focus(self.main_window)]);
        }
        let nav = match action {
            Action::Accounts | Action::Account(_) => self.update(Message::Navigate(Page::Accounts)),
            Action::Resets => self.update(Message::Navigate(Page::Resets)),
            Action::Maestro => self.update(Message::Navigate(Page::Maestro)),
            Action::Routing => {
                self.policies_tab = routing::PoliciesTab::Rules;
                self.update(Message::Navigate(Page::Routing))
            }
            Action::Handoffs => self.update(Message::OpenChat),
            Action::Settings => self.update(Message::Navigate(Page::Settings)),
            Action::Refresh | Action::TogglePanel | Action::SetStatusBarDefault(_) => {
                unreachable!()
            }
        };
        if let Action::Account(key) = action {
            self.show_removed = false;
            self.account_filter.clear();
            let _ = self.update(Message::ProviderAccountLimits(key));
        }
        #[cfg(target_os = "macos")]
        native::activate();
        Task::batch([close, nav, iced::window::gain_focus(self.main_window)])
    }
    pub(super) fn menu_tick_dirty_key(&self, now: i64) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let mut h = DefaultHasher::new();
        self.menu_bar_enabled.hash(&mut h);
        std::mem::discriminant(&self.theme).hash(&mut h);
        std::mem::discriminant(&self.status_bar_view).hash(&mut h);
        std::mem::discriminant(&self.tray_view).hash(&mut h);
        self.tray_page.hash(&mut h);
        (self.page as u8).hash(&mut h);
        (self.routing_mode() == RoutingMode::Crew).hash(&mut h);
        self.routing_target.is_some().hash(&mut h);
        self.usage_snapshot_generation().hash(&mut h);
        if let Some(s) = &self.snapshot {
            1u8.hash(&mut h);
            s.now_ms.hash(&mut h);
            s.accounts.len().hash(&mut h);
            for v in &s.accounts {
                v.account.id.hash(&mut h);
                v.account.enabled.hash(&mut h);
                v.active.hash(&mut h);
                v.sessions.hash(&mut h);
                (std::mem::discriminant(&v.readiness)).hash(&mut h);
            }
        } else {
            0u8.hash(&mut h);
        }
        if let Some(r) = &self.next_routes {
            1u8.hash(&mut h);
            r.at.hash(&mut h);
            r.rows.len().hash(&mut h);
            r.warnings.len().hash(&mut h);
        } else {
            0u8.hash(&mut h);
        }
        self.shim_generation.hash(&mut h);
        self.pending_drains.len().hash(&mut h);
        for (tool, d) in &self.pending_drains {
            tool.provider_key().hash(&mut h);
            d.target.account_key.hash(&mut h);
            d.last_observed_at_ms.hash(&mut h);
        }
        self.maestro_generation.hash(&mut h);
        self.maestro_loading.hash(&mut h);
        self.maestro_auto_switch_enabled.hash(&mut h);
        self.maestro_pending_switches.len().hash(&mut h);
        for (id, sw) in &self.maestro_pending_switches {
            id.hash(&mut h);
            sw.queued_at_ms.hash(&mut h);
        }
        self.maestro_switch_history.len().hash(&mut h);
        if let Some(f) = &self.maestro_fleet {
            1u8.hash(&mut h);
            f.captured_at_ms.hash(&mut h);
            f.agents.len().hash(&mut h);
            f.running_count.hash(&mut h);
            for a in &f.agents {
                a.id.hash(&mut h);
                a.busy.hash(&mut h);
                a.auto_switch.hash(&mut h);
                a.bound_account_key.hash(&mut h);
            }
        } else {
            0u8.hash(&mut h);
        }
        self.reset_tracker_cache.fetched_at_ms.hash(&mut h);
        self.reset_tracker_cache.events.len().hash(&mut h);
        self.openrouter.observed_at.hash(&mut h);
        self.openrouter.credits_at.hash(&mut h);
        self.openrouter.models.len().hash(&mut h);
        ((self.live_burn() * 10.0).round() as i64).hash(&mut h);
        // Bucket wall-clock to 30s so relative countdowns refresh cleanly while skipping
        // 59/60 unchanged 500ms ticks.
        (now / 30_000).hash(&mut h);
        h.finish()
    }

    pub(super) fn menu_tick(&mut self) -> Task<Message> {
        if self.args.capture.is_some() {
            return Task::none();
        }
        #[cfg(target_os = "macos")]
        {
            if !self.menu_bar_enabled {
                self.last_menu_tick_key = None;
                native::disable();
                return Task::none();
            }
            let dirty_key = self.menu_tick_dirty_key(now_ms());
            if self.last_menu_tick_key != Some(dirty_key) {
                let dashboard = self.menu_dashboard();
                native::update(true, &dashboard, false);
                self.last_menu_tick_key = Some(dirty_key);
                self.menu_tick_rebuilds = self.menu_tick_rebuilds.wrapping_add(1);
            }
            let mut tasks = Vec::new();
            while let Some(action) = native::take_action() {
                tasks.push(self.handle_tray_action(action));
            }
            if !tasks.is_empty() {
                return Task::batch(tasks);
            }
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            if !self.menu_bar_enabled {
                self.last_menu_tick_key = None;
                native::shutdown();
                return Task::none();
            }
            let dirty_key = self.menu_tick_dirty_key(now_ms());
            if self.last_menu_tick_key != Some(dirty_key) {
                let dashboard = self.menu_dashboard();
                let heat = (self.fire.intensity(self.live_burn()) * 4.) as u8;
                native::update(true, &dashboard, heat);
                self.last_menu_tick_key = Some(dirty_key);
                self.menu_tick_rebuilds = self.menu_tick_rebuilds.wrapping_add(1);
            }
            let mut tasks = Vec::new();
            while let Some(action) = native::take_action() {
                tasks.push(self.handle_tray_action(action));
            }
            if !tasks.is_empty() {
                return Task::batch(tasks);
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
    pub(super) primary_used_pct: Option<f64>,
    pub(super) quota_fresh: bool,
    pub(super) quota_summary: String,
    pub(super) reset_summary: String,
    pub(super) shared_login: bool,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct ResetCard {
    pub(super) key: String,
    pub(super) provider: String,
    pub(super) label: String,
    pub(super) is_active_default: bool,
    pub(super) primary_used_pct: Option<f64>,
    pub(super) fresh: bool,
    pub(super) countdown: String,
    pub(super) reset_detail: String,
    pub(super) banked_credits: u32,
    pub(super) harvest_tag: Option<String>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct GlobalWaveCard {
    pub(super) provider: String,
    pub(super) name: String,
    pub(super) prob_24h: f64,
    pub(super) prob_48h: f64,
    pub(super) trend: String,
    pub(super) next_window: String,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub(super) struct ResetsSummary {
    pub(super) total_accounts: usize,
    pub(super) imminent_count: usize,
    pub(super) banked_credits: u32,
    pub(super) harvest_candidates: usize,
    pub(super) personal: Vec<ResetCard>,
    pub(super) global_waves: Vec<GlobalWaveCard>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct MaestroMenuCard {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) group: Option<String>,
    pub(super) provider: String,
    pub(super) status_label: String,
    pub(super) running: bool,
    pub(super) queued_summary: Option<String>,
    pub(super) bound_account: String,
    pub(super) quota_pct: Option<f64>,
    pub(super) quota_fresh: bool,
    pub(super) quota_label: String,
    pub(super) turns_summary: String,
    pub(super) shared_login: bool,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub(super) struct MaestroSummary {
    pub(super) connection_label: String,
    pub(super) connected: bool,
    pub(super) total_configured: usize,
    pub(super) running_count: usize,
    pub(super) near_limit_count: usize,
    pub(super) queued_switches: usize,
    pub(super) completed_switches: usize,
    pub(super) auto_switch: bool,
    pub(super) agents: Vec<MaestroMenuCard>,
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Dashboard {
    pub(super) theme: DesktopTheme,
    pub(super) default_view: trogdor::model::StatusBarView,
    pub(super) heading: String,
    pub(super) summary: String,
    pub(super) next: String,
    pub(super) next_label: String,
    pub(super) burn_breakdown: projections::BurnBreakdown,
    pub(super) accounts: Vec<AccountCard>,
    pub(super) resets: ResetsSummary,
    pub(super) maestro: MaestroSummary,
    pub(super) sections: Vec<Entry>,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    TogglePanel,
    Accounts,
    Resets,
    Maestro,
    Routing,
    Handoffs,
    Settings,
    Refresh,
    Account(String),
    SetStatusBarDefault(trogdor::model::StatusBarView),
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
