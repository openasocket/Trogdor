//! Dedicated top-level Maestro Fleet & Seamless Between-Turns Switching screen (`Page::Maestro`).
//!
//! Displays every configured and running Maestro agent with its live stats, provider,
//! bound Trogdor account, live verified quota, and one-click manual or automatic
//! between-turns account & cross-provider (`--convert`) switching.

use super::*;
use appearance::{
    Colors, compact, panel, pill, primary, provider_colors, provider_name, secondary,
    segment_button, segmented_track, status_dot, status_pill, sub_card, well_box,
};
use iced::{
    Alignment, Border, Element, Fill, Font, Length,
    widget::{
        Space, button, checkbox, column, container, pick_list, row, scrollable, text, text_input,
        tooltip,
    },
};
use std::collections::{BTreeMap, BTreeSet};
use trogdor::{
    maestro::{
        MaestroAgentInfo, MaestroAgentStats, MaestroConnection, MaestroFleetSnapshot,
        MaestroRouteSource, MaestroSwitchHistoryEntry, MaestroSwitchOutcome, PendingMaestroSwitch,
        PendingMaestroSwitchKind, ToolWireState, connection_pill,
    },
    shim::{ShimTool, ToolDefault},
};

pub(super) const AGENTS_PER_PAGE: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MaestroSubTab {
    #[default]
    Agents,
    Shims,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MaestroFilter {
    #[default]
    All,
    Running,
    NearLimit,
    Queued,
}

#[derive(Debug, Clone)]
pub(super) enum MaestroAction {
    RefreshFleet,
    FleetLoaded(Result<(MaestroFleetSnapshot, Vec<MaestroSwitchHistoryEntry>), String>),
    SelectSubTab(MaestroSubTab),
    SelectFilter(MaestroFilter),
    SelectProvider(String),
    SearchChanged(String),
    ClearFilters,
    PageDelta(isize),
    ToggleGlobalAutoSwitch(bool),
    ToggleAgentAutoSwitch(String, bool),
    AgentAutoSwitchDone(String, Result<(), String>),
    OpenSwitchPicker(Option<String>),
    PromptCrossSwitch(Option<(String, PendingMaestroSwitch)>),
    QueueOrApplySwitch(PendingMaestroSwitch),
    CancelPendingSwitch(String),
    ClearAgentRoute(String),
    RouteCleared(String, Result<(), String>),
    SwitchDone(String, Result<MaestroSwitchOutcome, String>),
}

/// Pure in-memory canonical path equality helper — zero filesystem syscalls on UI render/tick paths.
pub(super) fn roots_match(a: &std::path::Path, b: &std::path::Path) -> bool {
    trogdor::handoff::paths_match_in_memory(a, b)
}

fn candidate_switch_rank(acc: &trogdor::crew::Account, threshold_pct: f64, now: i64) -> (u8, f64) {
    let unhealthy = matches!(
        acc.health.to_ascii_lowercase().as_str(),
        "quota_exhausted" | "auth_required" | "unhealthy" | "error"
    );
    match accounts::classify_quota(acc, now) {
        accounts::QuotaDisplayState::Fresh(p) if !unhealthy && p < threshold_pct => (0, p),
        accounts::QuotaDisplayState::Standby(p) if !unhealthy && p < threshold_pct => (1, p),
        accounts::QuotaDisplayState::Stale(p) if !unhealthy && p < threshold_pct => (2, p),
        accounts::QuotaDisplayState::Unconfirmed if !unhealthy => (3, 100.0),
        accounts::QuotaDisplayState::Fresh(p)
        | accounts::QuotaDisplayState::Standby(p)
        | accounts::QuotaDisplayState::Stale(p) => (4, p),
        accounts::QuotaDisplayState::Unconfirmed => (5, 100.0),
    }
}

/// Filter and deterministically rank all same-provider distinct-login candidate accounts
/// by readiness and remaining headroom (fresh lowest `used_pct` first, stale/exhausted last).
pub(super) fn rank_same_provider_switch_candidates<'a, 'b>(
    from_tool: ShimTool,
    bound_acc: Option<(&str, &'a trogdor::crew::Account)>,
    local_accounts: &'b [(String, &'a trogdor::crew::Account)],
    threshold_pct: f64,
    now: i64,
) -> Vec<(&'b str, &'a trogdor::crew::Account)> {
    let mut candidates: Vec<(&'b str, &'a trogdor::crew::Account)> = Vec::new();
    let mut seen_roots: Vec<std::path::PathBuf> = Vec::new();
    for (full_key, acc) in local_accounts {
        if acc.harness != from_tool.provider_key() {
            continue;
        }
        if let Some((bound_key, bound)) = bound_acc {
            if full_key == bound_key || roots_match(&acc.root, &bound.root) {
                continue;
            }
            if from_tool == ShimTool::Claude
                && trogdor::handoff::cached_claude_uuids_match(
                    acc.account_uuid.as_deref(),
                    bound.account_uuid.as_deref(),
                )
            {
                continue;
            }
        }
        if !acc.root.as_os_str().is_empty() {
            let norm = trogdor::handoff::normalize_path_in_memory(&acc.root);
            if seen_roots.iter().any(|r| r == &norm) {
                continue;
            }
            seen_roots.push(norm);
        }
        candidates.push((full_key.as_str(), *acc));
    }
    candidates.sort_by(|(ka, a), (kb, b)| {
        let (tier_a, pct_a) = candidate_switch_rank(a, threshold_pct, now);
        let (tier_b, pct_b) = candidate_switch_rank(b, threshold_pct, now);
        tier_a
            .cmp(&tier_b)
            .then_with(|| pct_a.total_cmp(&pct_b))
            .then_with(|| a.label.cmp(&b.label))
            .then_with(|| ka.cmp(kb))
    });
    candidates
}

/// Resolve the local Trogdor account currently bound to a Maestro agent.
pub(super) fn resolve_bound_account<'a, 'b>(
    agent: &MaestroAgentInfo,
    local_accounts: &'b [(String, &'a trogdor::crew::Account)],
) -> Option<(&'b str, &'a trogdor::crew::Account)> {
    let tool = agent.shim_tool?;
    let provider = tool.provider_key();

    if let Some(bound_key) = agent.bound_account_key.as_deref() {
        // 1. Exact full key match (`crew:claude:foo` or `private:claude:foo`)
        if let Some((k, acc)) = local_accounts
            .iter()
            .find(|(k, acc)| acc.harness == provider && k == bound_key)
        {
            return Some((k.as_str(), *acc));
        }
        // 2. Unprefixed account key match (`claude:foo`)
        if let Some((k, acc)) = local_accounts
            .iter()
            .find(|(_, acc)| acc.harness == provider && acc.key == bound_key)
        {
            return Some((k.as_str(), *acc));
        }
    }

    // 3. Match by concrete config_root
    if let Some(bound_root) = agent.bound_config_root.as_deref()
        && let Some((k, acc)) = local_accounts
            .iter()
            .find(|(_, acc)| acc.harness == provider && roots_match(&acc.root, bound_root))
    {
        return Some((k.as_str(), *acc));
    }

    None
}

/// True when an agent's bound account has fresh quota at or above `threshold_pct`.
pub(super) fn agent_is_near_limit(
    agent: &MaestroAgentInfo,
    local_accounts: &[(String, &trogdor::crew::Account)],
    threshold_pct: f64,
    now: i64,
) -> bool {
    let Some((_, acc)) = resolve_bound_account(agent, local_accounts) else {
        return false;
    };
    matches!(
        accounts::classify_quota(acc, now),
        accounts::QuotaDisplayState::Fresh(p) if p >= threshold_pct
    )
}

pub(super) struct MaestroFilterQuery<'a> {
    pub filter: MaestroFilter,
    pub provider_filter: &'a str,
    pub search: &'a str,
    pub threshold_pct: f64,
    pub now: i64,
}

/// Filter a fleet's agents by status chip, provider dropdown, and search string.
pub(super) fn filter_agents<'a>(
    agents: &'a [MaestroAgentInfo],
    q: &MaestroFilterQuery<'_>,
    pending_switches: &BTreeMap<String, PendingMaestroSwitch>,
    local_accounts: &[(String, &trogdor::crew::Account)],
) -> Vec<&'a MaestroAgentInfo> {
    let query = q.search.trim().to_ascii_lowercase();
    let recent_cutoff = q.now.saturating_sub(24 * 60 * 60 * 1000);
    agents
        .iter()
        .filter(|a| {
            let status_ok = match q.filter {
                MaestroFilter::All => true,
                MaestroFilter::Running => {
                    a.busy
                        || a.open_tabs > 0
                        || a.stats.turns_24h > 0
                        || a.last_activity_at_ms.is_some_and(|t| t >= recent_cutoff)
                }
                MaestroFilter::NearLimit => {
                    agent_is_near_limit(a, local_accounts, q.threshold_pct, q.now)
                }
                MaestroFilter::Queued => pending_switches.contains_key(&a.id),
            };
            if !status_ok {
                return false;
            }
            if q.provider_filter != "All providers" {
                let matches_provider = a.shim_tool.is_some_and(|t| {
                    t.display_name().eq_ignore_ascii_case(q.provider_filter)
                        || t.provider_key().eq_ignore_ascii_case(q.provider_filter)
                }) || a.tool_type.eq_ignore_ascii_case(q.provider_filter);
                if !matches_provider {
                    return false;
                }
            }
            if !query.is_empty() {
                let hay = format!(
                    "{} {} {} {} {}",
                    a.name,
                    a.cwd,
                    a.tool_type,
                    a.group_name.as_deref().unwrap_or(""),
                    a.bound_account_label.as_deref().unwrap_or("")
                )
                .to_ascii_lowercase();
                if !hay.contains(&query) {
                    return false;
                }
            }
            true
        })
        .collect()
}

/// Deterministic in-memory demo/capture fleet fixture (never touches host Maestro files).
pub(super) fn demo_maestro_fleet(
    now: i64,
) -> (MaestroFleetSnapshot, Vec<MaestroSwitchHistoryEntry>) {
    let agents = vec![
        MaestroAgentInfo {
            id: "agent-trogdor-core".into(),
            name: "Trogdor Core".into(),
            tool_type: "claude-code".into(),
            shim_tool: Some(ShimTool::Claude),
            cwd: "~/dev/Trogdor".into(),
            group_id: Some("grp-ship".into()),
            group_name: Some("Shipping".into()),
            group_emoji: Some("🔥".into()),
            bookmarked: true,
            remote: false,
            busy: true,
            in_flight_pid: Some(48210),
            open_tabs: 2,
            active_tab_title: Some("Claude quota & Maestro fleet".into()),
            last_activity_at_ms: Some(now - 12_000),
            route_source: MaestroRouteSource::PinnedAgent,
            bound_account_key: Some("crew:claude:claude-local".into()),
            bound_account_label: Some("Claude Local".into()),
            bound_config_root: None,
            auto_switch: true,
            shim_turns: 42,
            stats: MaestroAgentStats {
                total_turns: 184,
                turns_24h: 29,
                user_turns: 112,
                auto_turns: 72,
                total_input_tokens: 4_820_000,
                total_output_tokens: 615_000,
                total_cache_read_tokens: 18_400_000,
                total_cost_usd: 14.82,
                avg_duration_ms: 19_400,
                last_turn_at_ms: Some(now - 12_000),
            },
        },
        MaestroAgentInfo {
            id: "agent-codex-reviewer".into(),
            name: "Codex Reviewer".into(),
            tool_type: "codex".into(),
            shim_tool: Some(ShimTool::Codex),
            cwd: "~/dev/Trogdor".into(),
            group_id: Some("grp-ship".into()),
            group_name: Some("Shipping".into()),
            group_emoji: Some("🔥".into()),
            bookmarked: true,
            remote: false,
            busy: true,
            in_flight_pid: Some(48905),
            open_tabs: 1,
            active_tab_title: Some("Clippy & edge tests".into()),
            last_activity_at_ms: Some(now - 45_000),
            route_source: MaestroRouteSource::ProviderDefault,
            bound_account_key: Some("crew:codex:codex-local".into()),
            bound_account_label: Some("Codex Local".into()),
            bound_config_root: None,
            auto_switch: true,
            shim_turns: 19,
            stats: MaestroAgentStats {
                total_turns: 96,
                turns_24h: 18,
                user_turns: 64,
                auto_turns: 32,
                total_input_tokens: 2_310_000,
                total_output_tokens: 405_000,
                total_cache_read_tokens: 9_120_000,
                total_cost_usd: 8.40,
                avg_duration_ms: 14_200,
                last_turn_at_ms: Some(now - 45_000),
            },
        },
        MaestroAgentInfo {
            id: "agent-agy-planner".into(),
            name: "Antigravity Architect".into(),
            tool_type: "antigravity".into(),
            shim_tool: Some(ShimTool::Antigravity),
            cwd: "~/dev/Crew".into(),
            group_id: Some("grp-arch".into()),
            group_name: Some("Architecture".into()),
            group_emoji: Some("🧭".into()),
            bookmarked: false,
            remote: false,
            busy: false,
            in_flight_pid: None,
            open_tabs: 1,
            active_tab_title: Some("Quota telemetry design".into()),
            last_activity_at_ms: Some(now - 24 * 60_000),
            route_source: MaestroRouteSource::ProviderDefault,
            bound_account_key: Some("crew:antigravity:antigravity-local".into()),
            bound_account_label: Some("Antigravity Local".into()),
            bound_config_root: None,
            auto_switch: true,
            shim_turns: 11,
            stats: MaestroAgentStats {
                total_turns: 53,
                turns_24h: 7,
                user_turns: 41,
                auto_turns: 12,
                total_input_tokens: 1_190_000,
                total_output_tokens: 240_000,
                total_cache_read_tokens: 4_550_000,
                total_cost_usd: 4.15,
                avg_duration_ms: 11_800,
                last_turn_at_ms: Some(now - 24 * 60_000),
            },
        },
        MaestroAgentInfo {
            id: "agent-grok-research".into(),
            name: "Grok Deep Research".into(),
            tool_type: "grok".into(),
            shim_tool: Some(ShimTool::Grok),
            cwd: "~/notes/research".into(),
            group_id: None,
            group_name: None,
            group_emoji: None,
            bookmarked: false,
            remote: false,
            busy: false,
            in_flight_pid: None,
            open_tabs: 0,
            active_tab_title: None,
            last_activity_at_ms: Some(now - 3 * 3_600_000),
            route_source: MaestroRouteSource::NativeProfile,
            bound_account_key: Some("crew:grok:grok-local".into()),
            bound_account_label: Some("Grok Local".into()),
            bound_config_root: None,
            auto_switch: false,
            shim_turns: 5,
            stats: MaestroAgentStats {
                total_turns: 27,
                turns_24h: 4,
                user_turns: 27,
                auto_turns: 0,
                total_input_tokens: 890_000,
                total_output_tokens: 185_000,
                total_cache_read_tokens: 2_100_000,
                total_cost_usd: 2.95,
                avg_duration_ms: 9_600,
                last_turn_at_ms: Some(now - 3 * 3_600_000),
            },
        },
    ];
    let snapshot = MaestroFleetSnapshot {
        captured_at_ms: now,
        maestro_installed: true,
        maestro_running: true,
        total_configured: agents.len(),
        running_count: agents.iter().filter(|a| a.busy).count(),
        active_recent_count: agents.len(),
        agents,
        warnings: Vec::new(),
    };
    let history = vec![
        MaestroSwitchHistoryEntry {
            at_ms: now - 18 * 60_000,
            agent_id: "agent-trogdor-core".into(),
            agent_name: "Trogdor Core".into(),
            from_tool: "claude".into(),
            from_account: "Claude Backup".into(),
            to_tool: "claude".into(),
            to_account: "Claude Local".into(),
            cross_provider: false,
            mode: "auto".into(),
            reason: "Claude Backup hit 92% weekly usage; switched between turns.".into(),
            success: true,
            detail: "Switched Trogdor Core (Claude) from Claude Backup to Claude Local for next turn.".into(),
        },
        MaestroSwitchHistoryEntry {
            at_ms: now - 95 * 60_000,
            agent_id: "agent-agy-planner".into(),
            agent_name: "Antigravity Architect".into(),
            from_tool: "codex".into(),
            from_account: "Codex Local".into(),
            to_tool: "antigravity".into(),
            to_account: "Antigravity Local".into(),
            cross_provider: true,
            mode: "manual".into(),
            reason: "Cross-provider conversion via Maestro --convert.".into(),
            success: true,
            detail: "Converted Antigravity Architect from Codex (Codex Local) to Antigravity (Antigravity Local) for next turn.".into(),
        },
    ];
    (snapshot, history)
}

fn format_short_timestamp(ts_ms: i64, now: i64) -> String {
    let rel = monitoring::age(ts_ms, now);
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .map(|dt| {
            format!(
                "{} ({rel})",
                dt.with_timezone(&chrono::Local).format("%b %-d %-I:%M %p")
            )
        })
        .unwrap_or(rel)
}

fn route_source_label(src: MaestroRouteSource) -> &'static str {
    match src {
        MaestroRouteSource::PinnedAgent => "Pinned route",
        MaestroRouteSource::ProviderDefault => "Provider default",
        MaestroRouteSource::NativeProfile => "Native profile",
        MaestroRouteSource::Unsupported => "External provider",
    }
}

impl App {
    pub(super) fn collect_local_accounts_indexed(&self) -> Vec<(String, &trogdor::crew::Account)> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for (prefix, snap) in [
            (
                "crew",
                self.crew_inventory.as_ref().or(self.crew_snapshot.as_ref()),
            ),
            ("private", self.private_inventory.as_ref()),
        ] {
            let Some(snap) = snap else { continue };
            for acc in &snap.accounts {
                let full_key = format!("{prefix}:{}", acc.key);
                if self.removed_accounts.contains(&full_key) || !seen.insert(full_key.clone()) {
                    continue;
                }
                out.push((full_key, acc));
            }
        }
        out
    }

    pub(super) fn maestro_connect_lock_reason(
        &self,
        maestro_missing: bool,
    ) -> Option<&'static str> {
        if maestro_missing {
            Some("Maestro was not detected on this system.")
        } else if self.args.demo {
            Some("Demo mode is read-only — launch Trogdor without --demo to modify Maestro shims.")
        } else if self.host_mutation_busy() || self.routing_target.is_some() {
            Some("Wait for the active host or routing update to finish.")
        } else {
            None
        }
    }

    pub(super) fn maestro_switch_lock_reason(&self) -> Option<&'static str> {
        if self.args.demo {
            Some("Demo mode is read-only — launch Trogdor without --demo to switch Maestro agents.")
        } else if self.routing_mode() != RoutingMode::Standalone {
            Some(
                "Crew mode owns live routing — switch to Trogdor mode in Settings to manage Maestro switches here.",
            )
        } else if self.host_mutation_busy() || self.routing_target.is_some() {
            Some("Wait for the active host or routing update to finish.")
        } else {
            None
        }
    }

    pub(super) fn maestro_view(&self, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let locked = self.host_mutation_busy() || self.args.demo || self.routing_target.is_some();
        let switch_lock_reason = self.maestro_switch_lock_reason();
        let connection = self.maestro_status.as_ref().map(|s| s.connection);
        let (conn_label, conn_col) = match connection {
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

        let mut header_actions = row![status_pill(conn_label, conn_col, c)]
            .spacing(8)
            .align_y(Alignment::Center);

        if show_connect {
            let lbl = if self.maestro_busy && self.maestro_connecting {
                "Connecting…"
            } else {
                "Connect Maestro"
            };
            let btn = button(text(lbl).size(12).font(appearance::font_semibold()))
                .padding([6, 12])
                .style(primary)
                .on_press_maybe((!locked && !maestro_missing).then_some(Message::MaestroConnect));
            let el: Element<'_, Message> = match self.maestro_connect_lock_reason(maestro_missing) {
                Some(reason) => appearance::tip(btn, reason, tooltip::Position::Top, c),
                None => btn.into(),
            };
            header_actions = header_actions.push(el);
        }
        if show_disconnect {
            let lbl = if self.maestro_busy && !self.maestro_connecting {
                "Disconnecting…"
            } else {
                "Disconnect"
            };
            let btn = button(text(lbl).size(12).font(appearance::font_semibold()))
                .padding([6, 12])
                .style(secondary)
                .on_press_maybe((!locked).then_some(Message::MaestroDisconnect));
            let el: Element<'_, Message> = match self.maestro_connect_lock_reason(false) {
                Some(reason) => appearance::tip(btn, reason, tooltip::Position::Top, c),
                None => btn.into(),
            };
            header_actions = header_actions.push(el);
        }

        let auto_cb = checkbox(self.maestro_auto_switch_enabled)
            .label("Auto-switch")
            .text_size(12)
            .style(appearance::checkbox_style)
            .on_toggle_maybe(
                switch_lock_reason
                    .is_none()
                    .then_some(|v| Message::Maestro(MaestroAction::ToggleGlobalAutoSwitch(v))),
            );
        let auto_cb_el: Element<'_, Message> = match switch_lock_reason {
            Some(reason) => appearance::tip(auto_cb, reason, tooltip::Position::Top, c),
            None => auto_cb.into(),
        };
        header_actions = header_actions.push(auto_cb_el).push(
            button(
                text(if self.maestro_fleet_loading {
                    "Refreshing…"
                } else {
                    "Refresh"
                })
                .size(12)
                .font(appearance::font_semibold()),
            )
            .padding([6, 12])
            .style(secondary)
            .on_press_maybe(
                (!self.maestro_fleet_loading)
                    .then_some(Message::Maestro(MaestroAction::RefreshFleet)),
            ),
        );

        let header = row![
            column![
                text("Maestro")
                    .size(19)
                    .font(appearance::font_semibold()),
                text("Live Maestro agent fleet, bound account quotas, and seamless between-turns switching.")
                    .size(11)
                    .color(c.muted),
            ]
            .spacing(2)
            .width(Fill),
            header_actions,
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let local_accounts = self.collect_local_accounts_indexed();
        let threshold_pct = self.effective_policy().threshold_pct;

        // KPI Strip (4-up row)
        let (configured_val, running_val, near_limit_val, switches_val) =
            if let Some(fleet) = &self.maestro_fleet {
                let near_limit = fleet
                    .agents
                    .iter()
                    .filter(|a| agent_is_near_limit(a, &local_accounts, threshold_pct, now))
                    .count();
                let completed = self
                    .maestro_switch_history
                    .iter()
                    .filter(|h| h.success)
                    .count();
                (
                    fleet.total_configured.to_string(),
                    format!(
                        "{} / {} 24h",
                        fleet.running_count, fleet.active_recent_count
                    ),
                    near_limit.to_string(),
                    format!(
                        "{} / {} done",
                        self.maestro_pending_switches.len(),
                        completed
                    ),
                )
            } else if self.maestro_fleet_loading {
                ("…".into(), "Scanning…".into(), "—".into(), "—".into())
            } else {
                (
                    "0".into(),
                    "0 / 0 24h".into(),
                    "0".into(),
                    "0 / 0 done".into(),
                )
            };

        let kpi_strip = row![
            accounts::stat("Configured", configured_val, c),
            accounts::stat("Running / 24h", running_val, c),
            accounts::stat("Near quota limit", near_limit_val, c),
            accounts::stat("Queued / Applied", switches_val, c),
        ]
        .spacing(10);

        // Sub-tabs track
        let tab_btn = |tab: MaestroSubTab, label: &str| {
            let active = self.maestro_sub_tab == tab;
            button(text(label.to_string()).size(12).font(if active {
                appearance::font_semibold()
            } else {
                Font::DEFAULT
            }))
            .padding([5, 11])
            .style(segment_button(active))
            .on_press(Message::Maestro(MaestroAction::SelectSubTab(tab)))
        };
        let agents_count = self
            .maestro_fleet
            .as_ref()
            .map_or(0, |f| f.total_configured);
        let history_count = self.maestro_switch_history.len();
        let sub_tabs = segmented_track(
            row![
                tab_btn(MaestroSubTab::Agents, &format!("Agents ({agents_count})")),
                tab_btn(MaestroSubTab::Shims, "Provider Shims"),
                tab_btn(
                    MaestroSubTab::History,
                    &format!("Switch History ({history_count})")
                ),
            ]
            .spacing(3),
            c,
        );

        let mut top_col = column![header, kpi_strip].spacing(10);

        if let Some(err) = &self.maestro_error {
            top_col = top_col.push(
                container(
                    row![
                        status_dot(c.negative, 7.0),
                        text(compact(err, 140))
                            .size(11)
                            .color(c.negative)
                            .width(Fill),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(appearance::mix(c.surface, c.negative, 0.08).into()),
                    border: Border {
                        width: 1.0,
                        color: appearance::mix(c.border_subtle, c.negative, 0.45),
                        radius: 8.into(),
                    },
                    ..Default::default()
                }),
            );
        }

        let body: Element<'_, Message> = match self.maestro_sub_tab {
            MaestroSubTab::Agents => {
                self.maestro_agents_tab(&local_accounts, threshold_pct, now, c)
            }
            MaestroSubTab::Shims => self.maestro_shims_tab(c),
            MaestroSubTab::History => self.maestro_history_tab(now, c),
        };

        let mut tab_bar_row = row![sub_tabs].spacing(10).align_y(Alignment::Center);
        if self.maestro_sub_tab == MaestroSubTab::Agents {
            let filter_btn = |f: MaestroFilter, lbl: &'static str| {
                let active = self.maestro_filter == f;
                button(text(lbl).size(11).font(if active {
                    appearance::font_semibold()
                } else {
                    Font::DEFAULT
                }))
                .padding([4, 9])
                .style(segment_button(active))
                .on_press(Message::Maestro(MaestroAction::SelectFilter(f)))
            };
            let filter_track = segmented_track(
                row![
                    filter_btn(MaestroFilter::All, "All"),
                    filter_btn(MaestroFilter::Running, "Running"),
                    filter_btn(MaestroFilter::NearLimit, "Near Limit"),
                    filter_btn(MaestroFilter::Queued, "Queued"),
                ]
                .spacing(2),
                c,
            );
            let providers = vec![
                "All providers".to_string(),
                "Claude".to_string(),
                "Codex".to_string(),
                "Antigravity".to_string(),
                "Grok".to_string(),
                "Gemini".to_string(),
            ];
            tab_bar_row = tab_bar_row
                .push(filter_track)
                .push(
                    pick_list(providers, Some(self.maestro_provider_filter.clone()), |p| {
                        Message::Maestro(MaestroAction::SelectProvider(p))
                    })
                    .padding([5, 8])
                    .text_size(11)
                    .width(122),
                )
                .push(
                    text_input("Search agents…", &self.maestro_search)
                        .on_input(|s| Message::Maestro(MaestroAction::SearchChanged(s)))
                        .padding([5, 9])
                        .size(11)
                        .width(Fill),
                );
        } else {
            tab_bar_row = tab_bar_row.push(Space::new().width(Fill));
        }

        top_col = top_col.push(tab_bar_row);

        panel(column![top_col, body].spacing(10).height(Fill), c)
            .height(Fill)
            .into()
    }

    fn maestro_agents_tab<'a>(
        &'a self,
        local_accounts: &[(String, &'a trogdor::crew::Account)],
        threshold_pct: f64,
        now: i64,
        c: Colors,
    ) -> Element<'a, Message> {
        let Some(fleet) = &self.maestro_fleet else {
            return well_box(
                column![
                    text(if self.maestro_fleet_loading {
                        "Scanning Maestro agents…"
                    } else {
                        "Maestro fleet not loaded yet"
                    })
                    .size(15)
                    .font(appearance::font_semibold()),
                    text("Reading Maestro agents, live session activity, turn stats, and Trogdor route bindings.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(6),
                c,
            )
            .padding(16)
            .into();
        };

        if !fleet.maestro_installed {
            return well_box(
                column![
                    text("Maestro not found on this machine")
                        .size(15)
                        .font(appearance::font_semibold()),
                    text("Install Maestro to discover configured agents, monitor live per-agent quota, and enable seamless between-turns account & provider switching.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(6),
                c,
            )
            .padding(16)
            .into();
        }

        let filtered = filter_agents(
            &fleet.agents,
            &MaestroFilterQuery {
                filter: self.maestro_filter,
                provider_filter: &self.maestro_provider_filter,
                search: &self.maestro_search,
                threshold_pct,
                now,
            },
            &self.maestro_pending_switches,
            local_accounts,
        );

        let total = filtered.len();
        if total == 0 {
            let empty_msg = if fleet.agents.is_empty() {
                "No Maestro agents are configured yet."
            } else {
                "No Maestro agents match the current filter."
            };
            let mut empty_col = column![
                text(empty_msg).size(14).font(appearance::font_semibold()),
                text("Adjust your filter or click Refresh to rescan Maestro.")
                    .size(12)
                    .color(c.muted),
            ]
            .spacing(6);
            if !fleet.agents.is_empty() {
                empty_col = empty_col.push(
                    button(text("Clear filters").size(12))
                        .padding([6, 12])
                        .style(secondary)
                        .on_press(Message::Maestro(MaestroAction::ClearFilters)),
                );
            }
            return well_box(empty_col, c).padding(16).into();
        }

        let total_pages = total.div_ceil(AGENTS_PER_PAGE).max(1);
        let page = self.maestro_page.min(total_pages.saturating_sub(1));
        let start = page * AGENTS_PER_PAGE;
        let end = (start + AGENTS_PER_PAGE).min(total);

        let mut list = column![].spacing(8);
        if !fleet.warnings.is_empty() {
            let safe_warnings: Vec<String> = fleet
                .warnings
                .iter()
                .map(|w| compact(w, 96))
                .filter(|w| !w.is_empty())
                .collect();
            if !safe_warnings.is_empty() {
                list = list.push(
                    well_box(
                        text(format!("Fleet notes: {}", safe_warnings.join(" · ")))
                            .size(11)
                            .color(c.warning),
                        c,
                    )
                    .padding([6, 10]),
                );
            }
        }

        for agent in &filtered[start..end] {
            list = list.push(self.maestro_agent_card(agent, local_accounts, now, c));
        }

        let mut content = column![
            scrollable(
                container(list)
                    .padding(iced::Padding {
                        top: 0.0,
                        right: 6.0,
                        bottom: 4.0,
                        left: 0.0,
                    })
                    .width(Fill),
            )
            .height(Fill),
        ]
        .spacing(8)
        .height(Fill);

        if total_pages > 1 {
            let pager = row![
                text(format!("Showing {}–{} of {} agents", start + 1, end, total))
                    .size(11)
                    .color(c.muted),
                Space::new().width(Fill),
                button(text("← Prev").size(11))
                    .padding([4, 10])
                    .style(secondary)
                    .on_press_maybe(
                        (page > 0).then_some(Message::Maestro(MaestroAction::PageDelta(-1)))
                    ),
                text(format!("Page {} / {}", page + 1, total_pages))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
                button(text("Next →").size(11))
                    .padding([4, 10])
                    .style(secondary)
                    .on_press_maybe(
                        (page + 1 < total_pages)
                            .then_some(Message::Maestro(MaestroAction::PageDelta(1)))
                    ),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            content = content.push(pager);
        }

        content.into()
    }

    fn maestro_agent_card<'a>(
        &'a self,
        agent: &'a MaestroAgentInfo,
        local_accounts: &[(String, &'a trogdor::crew::Account)],
        now: i64,
        c: Colors,
    ) -> Element<'a, Message> {
        let provider_key = agent
            .shim_tool
            .map(ShimTool::provider_key)
            .unwrap_or(agent.tool_type.as_str());
        let pc = provider_colors(provider_key, c);
        let pending = self.maestro_pending_switches.get(&agent.id);
        let switch_in_flight = self.maestro_switch_busy.contains(&agent.id);
        let picker_open = self.maestro_switch_picker_agent.as_deref() == Some(agent.id.as_str());
        let recent_cutoff = now.saturating_sub(24 * 60 * 60 * 1000);

        let (live_label, live_col) = if agent.remote {
            ("REMOTE SSH", c.muted)
        } else if switch_in_flight {
            ("SWITCHING…", c.accent)
        } else if pending.is_some() {
            ("SWITCH QUEUED", c.warning)
        } else if agent.busy {
            ("RUNNING", c.positive)
        } else if agent.open_tabs > 0
            || agent.stats.turns_24h > 0
            || agent
                .last_activity_at_ms
                .is_some_and(|t| t >= recent_cutoff)
        {
            ("ACTIVE", c.accent)
        } else {
            ("IDLE", c.muted)
        };

        // Top row: agent name + group badge + live status pill + provider pill + actions
        let mut title_row = row![
            text(compact(&agent.name, 34))
                .size(14)
                .font(appearance::font_semibold()),
        ]
        .spacing(7)
        .align_y(Alignment::Center);

        if let Some(group) = agent.group_name.as_deref().filter(|g| !g.is_empty()) {
            let safe_group = compact(group, 18);
            let group_txt = match agent
                .group_emoji
                .as_deref()
                .map(|e| compact(e, 4))
                .filter(|e| !e.is_empty())
            {
                Some(em) => format!("{em} {safe_group}"),
                None => safe_group,
            };
            title_row = title_row.push(pill(group_txt, c.muted, c.surface, c.border_subtle));
        }

        let tool_pill_label = agent
            .shim_tool
            .map(|t| t.display_name().to_string())
            .unwrap_or_else(|| compact(&agent.tool_type, 24));
        title_row = title_row
            .push(status_pill(live_label, live_col, c))
            .push(pill(
                tool_pill_label,
                pc.accent,
                appearance::mix(c.surface, pc.accent, 0.12),
                appearance::mix(c.border_subtle, pc.accent, 0.42),
            ))
            .push(Space::new().width(Fill));

        if !agent.remote && agent.shim_tool.is_some() {
            let agent_id_auto = agent.id.clone();
            let agent_id_pick = agent.id.clone();
            let switch_lock_reason = self.maestro_switch_lock_reason();
            let item_reason = if switch_in_flight {
                Some("Maestro switch already in progress for this agent.")
            } else {
                switch_lock_reason
            };
            let auto_cb = checkbox(agent.auto_switch)
                .label("Auto")
                .text_size(11)
                .style(appearance::checkbox_style)
                .on_toggle_maybe(item_reason.is_none().then_some(move |v| {
                    Message::Maestro(MaestroAction::ToggleAgentAutoSwitch(
                        agent_id_auto.clone(),
                        v,
                    ))
                }));
            let auto_el: Element<'a, Message> = match item_reason {
                Some(reason) => appearance::tip(auto_cb, reason, tooltip::Position::Top, c),
                None => auto_cb.into(),
            };
            let can_pick = picker_open || item_reason.is_none();
            let pick_btn =
                button(
                    text(if picker_open { "Close" } else { "Switch…" })
                        .size(11)
                        .font(appearance::font_semibold()),
                )
                .padding([4, 10])
                .style(if picker_open { primary } else { secondary })
                .on_press_maybe(can_pick.then_some(Message::Maestro(
                    MaestroAction::OpenSwitchPicker(if picker_open {
                        None
                    } else {
                        Some(agent_id_pick)
                    }),
                )));
            let pick_el: Element<'a, Message> = if !can_pick {
                appearance::tip(
                    pick_btn,
                    item_reason.unwrap_or("Maestro switch unavailable."),
                    tooltip::Position::Top,
                    c,
                )
            } else {
                pick_btn.into()
            };
            title_row = title_row.push(auto_el).push(pick_el);
        }

        // Row 2: bound account + route source + Shared login warning + live quota gauge
        let bound_acc = resolve_bound_account(agent, local_accounts);
        let bound_label = agent
            .bound_account_label
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| bound_acc.map(|(_, a)| a.label.as_str()))
            .unwrap_or("Unbound");

        let mut account_row = row![
            text(format!("Account: {}", compact(bound_label, 28)))
                .size(12)
                .font(appearance::font_semibold()),
            pill(
                route_source_label(agent.route_source),
                c.muted,
                c.well,
                c.border_subtle,
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        if let Some((bound_key, acc)) = bound_acc {
            let dup_siblings = self.duplicate_claude_siblings(bound_key, acc);
            if !dup_siblings.is_empty() {
                let siblings = compact(&dup_siblings.join(", "), 96);
                account_row = account_row.push(appearance::tip_styled(
                    status_pill("Shared login", c.warning, c),
                    format!(
                        "Shares Anthropic login with {siblings}. Trogdor will skip duplicate-UUID siblings during failover."
                    ),
                    tooltip::Position::Top,
                    c.warning,
                    320.0,
                    c,
                ));
            }
        }

        let quota_element: Element<'a, Message> = if let Some((_, acc)) = bound_acc {
            let state = accounts::classify_quota(acc, now);
            let summary = accounts::quota_summary(acc, now);
            let reset_str = accounts::quota_reset_summary(acc, now);
            let (frac, bar_col, val_txt) = match state {
                accounts::QuotaDisplayState::Fresh(p) => {
                    let col = appearance::semantic_quota_color(p as f32, pc.accent, pc);
                    (
                        Some(((100.0 - p) / 100.0).clamp(0.0, 1.0) as f32),
                        col,
                        summary,
                    )
                }
                accounts::QuotaDisplayState::Standby(p) | accounts::QuotaDisplayState::Stale(p) => {
                    (
                        Some(((100.0 - p) / 100.0).clamp(0.0, 1.0) as f32),
                        c.muted,
                        format!("{summary} · Unverified"),
                    )
                }
                accounts::QuotaDisplayState::Unconfirmed => (None, c.muted, "Unverified".into()),
            };
            container(appearance::quota_gauge(
                reset_str, val_txt, frac, bar_col, bar_col, pc,
            ))
            .width(Length::FillPortion(2))
            .into()
        } else {
            container(
                row![
                    Space::new().width(Fill),
                    appearance::tip(
                        status_pill("Unlinked account", c.muted, c),
                        "No matching Trogdor account is linked to this Maestro agent yet. Click Switch… or connect it on Accounts.",
                        tooltip::Position::Top,
                        c,
                    ),
                ]
                .align_y(Alignment::Center),
            )
            .width(Length::FillPortion(2))
            .into()
        };

        let binding_and_quota = row![
            container(account_row).width(Length::FillPortion(3)),
            quota_element,
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        // Row 3: telemetry stats + compact cwd
        let total_tokens = agent
            .stats
            .total_input_tokens
            .saturating_add(agent.stats.total_output_tokens)
            .saturating_add(agent.stats.total_cache_read_tokens);
        let last_seen = agent
            .last_activity_at_ms
            .map(|t| monitoring::age(t, now))
            .unwrap_or_else(|| "never".into());
        let stats_line = format!(
            "Turns: {} ({} / 24h) · Tokens: {} · Cost: ${:.2} · Tabs: {} · Shim turns: {} · Active: {}",
            agent.stats.total_turns,
            agent.stats.turns_24h,
            monitoring::amount(total_tokens),
            agent.stats.total_cost_usd,
            agent.open_tabs,
            agent.shim_turns,
            last_seen,
        );
        let mut meta_row = row![
            text(stats_line)
                .size(10)
                .font(Font::MONOSPACE)
                .color(c.muted)
                .width(Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if !agent.cwd.is_empty() {
            meta_row = meta_row.push(
                text(compact(&agent.cwd, 32))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
            );
        }

        let mut card_col = column![title_row, binding_and_quota, meta_row].spacing(6);

        // Queued between-turns banner
        if let Some(sw) = pending {
            let (dest_tool, dest_lbl) = match &sw.kind {
                PendingMaestroSwitchKind::SameProviderAccount { target } => {
                    (sw.from_tool.display_name(), target.label.as_str())
                }
                PendingMaestroSwitchKind::CrossProvider {
                    target_tool,
                    target_account,
                    ..
                } => (target_tool.display_name(), target_account.label.as_str()),
            };
            let wait_note = if agent.busy {
                "waiting for in-flight turn to finish"
            } else {
                "applying on next idle tick"
            };
            let cancel_id = agent.id.clone();
            let queued_strip = container(
                row![
                    status_dot(c.warning, 7.0),
                    text(format!(
                        "Queued between turns → {} · {} ({wait_note})",
                        dest_tool,
                        compact(dest_lbl, 28)
                    ))
                    .size(11)
                    .font(appearance::font_semibold())
                    .color(c.ink)
                    .width(Fill),
                    {
                        let cancel_reason = if switch_in_flight {
                            Some("Maestro switch already in progress for this agent.")
                        } else {
                            self.maestro_switch_lock_reason()
                        };
                        let cancel_btn = button(text("Cancel").size(11))
                            .padding([3, 9])
                            .style(secondary)
                            .on_press_maybe(cancel_reason.is_none().then_some(Message::Maestro(
                                MaestroAction::CancelPendingSwitch(cancel_id),
                            )));
                        match cancel_reason {
                            Some(reason) => {
                                appearance::tip(cancel_btn, reason, tooltip::Position::Top, c)
                            }
                            None => cancel_btn.into(),
                        }
                    },
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(appearance::drain_strip_bg(c).into()),
                border: Border {
                    width: 1.0,
                    color: appearance::mix(c.border_subtle, c.warning, 0.55),
                    radius: 7.into(),
                },
                ..Default::default()
            });
            card_col = card_col.push(queued_strip);
        }

        // Inline Switch… picker drawer
        if picker_open && let Some(from_tool) = agent.shim_tool {
            card_col = card_col.push(self.maestro_switch_drawer(
                agent,
                from_tool,
                bound_acc,
                local_accounts,
                now,
                c,
            ));
        }

        sub_card(card_col, c).padding([10, 12]).into()
    }

    fn maestro_switch_drawer<'a>(
        &'a self,
        agent: &'a MaestroAgentInfo,
        from_tool: ShimTool,
        bound_acc: Option<(&str, &'a trogdor::crew::Account)>,
        local_accounts: &[(String, &'a trogdor::crew::Account)],
        now: i64,
        c: Colors,
    ) -> Element<'a, Message> {
        let from_label = agent
            .bound_account_label
            .clone()
            .or_else(|| bound_acc.map(|(_, a)| a.label.clone()))
            .unwrap_or_else(|| "Native profile".into());
        let action_verb = if agent.busy {
            "Queue next turn"
        } else {
            "Switch now"
        };

        // 1. Same-provider distinct-UUID accounts, deterministically ranked by readiness & headroom
        //    and rendered without a 4-account cap so all 20 accounts stay reachable.
        let threshold_pct = trogdor::harvest::Harness::parse(from_tool.provider_key())
            .map(|h| {
                self.effective_policy()
                    .effective_provider_threshold(h.into())
                    .min(trogdor::handoff::HARD_LIMIT_PCT)
            })
            .unwrap_or(self.effective_policy().threshold_pct);
        let ranked_same = rank_same_provider_switch_candidates(
            from_tool,
            bound_acc,
            local_accounts,
            threshold_pct,
            now,
        );
        let switch_in_flight = self.maestro_switch_busy.contains(&agent.id);
        let drawer_lock_reason = if switch_in_flight {
            Some("Maestro switch already in progress for this agent.")
        } else {
            self.maestro_switch_lock_reason()
        };
        let mut same_items: Vec<Element<'a, Message>> = Vec::with_capacity(ranked_same.len());
        for (full_key, acc) in ranked_same {
            let rem_txt = match accounts::classify_quota(acc, now) {
                accounts::QuotaDisplayState::Fresh(p) => {
                    format!("{:.0}% left", (100.0 - p).clamp(0.0, 100.0))
                }
                accounts::QuotaDisplayState::Standby(p) | accounts::QuotaDisplayState::Stale(p) => {
                    format!("{:.0}% stale", (100.0 - p).clamp(0.0, 100.0))
                }
                accounts::QuotaDisplayState::Unconfirmed => "unverified".into(),
            };
            let pending = PendingMaestroSwitch {
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                from_tool,
                from_account_label: from_label.clone(),
                kind: PendingMaestroSwitchKind::SameProviderAccount {
                    target: ToolDefault {
                        account_key: full_key.to_string(),
                        label: acc.label.clone(),
                        env_home: from_tool.env_home_from_config_root(&acc.root),
                        config_root: acc.root.clone(),
                        set_at_ms: now,
                    },
                },
                reason: format!("Manual switch to {} ({rem_txt}).", acc.label),
                queued_at_ms: now,
                auto_triggered: false,
            };
            let btn = button(
                text(format!(
                    "{} ({rem_txt}) · {action_verb}",
                    compact(&acc.label, 22)
                ))
                .size(11),
            )
            .padding([5, 9])
            .width(Fill)
            .style(secondary)
            .on_press_maybe(
                drawer_lock_reason
                    .is_none()
                    .then_some(Message::Maestro(MaestroAction::QueueOrApplySwitch(pending))),
            );
            let btn_el: Element<'a, Message> = match drawer_lock_reason {
                Some(reason) => appearance::tip(btn, reason, tooltip::Position::Top, c),
                None => btn.into(),
            };
            same_items.push(btn_el);
        }

        // 2. Cross-provider options via Maestro `--convert` (2-up grid + 2-step confirmation)
        let mut cross_items: Vec<Element<'a, Message>> = Vec::new();
        for target_tool in ShimTool::ALL {
            if target_tool == from_tool {
                continue;
            }
            // Pick best verified-fresh account (lowest used_pct) for this provider, else first available.
            let best = local_accounts
                .iter()
                .filter(|(_, acc)| acc.harness == target_tool.provider_key())
                .min_by(|(_, a), (_, b)| {
                    let score =
                        |acc: &trogdor::crew::Account| match accounts::classify_quota(acc, now) {
                            accounts::QuotaDisplayState::Fresh(p) => (0u8, p.round() as u32),
                            accounts::QuotaDisplayState::Standby(p) => (1u8, p.round() as u32),
                            accounts::QuotaDisplayState::Stale(p) => (2u8, p.round() as u32),
                            accounts::QuotaDisplayState::Unconfirmed => (3u8, 100),
                        };
                    score(a).cmp(&score(b))
                });
            let Some((full_key, acc)) = best else {
                continue;
            };
            let target_shimmed = self.is_maestro_tool_shimmed(target_tool);
            let rem_txt = match accounts::classify_quota(acc, now) {
                accounts::QuotaDisplayState::Fresh(p) => {
                    format!("{:.0}%", (100.0 - p).clamp(0.0, 100.0))
                }
                _ => "unverified".into(),
            };
            let pending = PendingMaestroSwitch {
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                from_tool,
                from_account_label: from_label.clone(),
                kind: PendingMaestroSwitchKind::CrossProvider {
                    target_tool,
                    target_account: ToolDefault {
                        account_key: full_key.clone(),
                        label: acc.label.clone(),
                        env_home: target_tool.env_home_from_config_root(&acc.root),
                        config_root: acc.root.clone(),
                        set_at_ms: now,
                    },
                    convert_context: true,
                },
                reason: format!(
                    "Manual cross-provider conversion to {} ({}).",
                    target_tool.display_name(),
                    acc.label
                ),
                queued_at_ms: now,
                auto_triggered: false,
            };
            let label_txt = if target_shimmed {
                format!(
                    "{} · {} ({rem_txt})",
                    target_tool.display_name(),
                    compact(&acc.label, 18)
                )
            } else {
                format!(
                    "{} · {} (shim not wired)",
                    target_tool.display_name(),
                    compact(&acc.label, 14)
                )
            };
            let btn = button(text(label_txt).size(11))
                .padding([5, 9])
                .width(Fill)
                .style(secondary)
                .on_press_maybe((target_shimmed && drawer_lock_reason.is_none()).then(|| {
                    Message::Maestro(MaestroAction::PromptCrossSwitch(Some((
                        agent.id.clone(),
                        pending,
                    ))))
                }));
            let btn_el: Element<'a, Message> = if !target_shimmed {
                appearance::tip_styled(
                    btn,
                    format!(
                        "{} is not shimmed in Maestro yet. Connect Maestro or wire its shim in Provider Shims before converting.",
                        target_tool.display_name()
                    ),
                    tooltip::Position::Top,
                    c.warning,
                    320.0,
                    c,
                )
            } else if let Some(reason) = drawer_lock_reason {
                appearance::tip(btn, reason, tooltip::Position::Top, c)
            } else {
                btn.into()
            };
            cross_items.push(btn_el);
        }

        let two_up_grid = |items: Vec<Element<'a, Message>>| -> Element<'a, Message> {
            let mut grid = column![].spacing(6).width(Fill);
            let mut iter = items.into_iter();
            while let Some(first) = iter.next() {
                let mut r = row![container(first).width(Length::FillPortion(1))]
                    .spacing(6)
                    .width(Fill)
                    .align_y(Alignment::Center);
                if let Some(second) = iter.next() {
                    r = r.push(container(second).width(Length::FillPortion(1)));
                } else {
                    r = r.push(Space::new().width(Length::FillPortion(1)));
                }
                grid = grid.push(r);
            }
            grid.into()
        };

        let mut drawer = column![
            row![
                appearance::kicker(
                    if agent.busy {
                        "Queue between-turns switch (active turn stays untouched)"
                    } else {
                        "Switch account or provider for next turn"
                    },
                    c
                ),
                Space::new().width(Fill),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(7);

        if !same_items.is_empty() {
            let same_count = same_items.len();
            let same_header = if same_count > 4 {
                format!(
                    "Same provider ({} · {same_count} accounts):",
                    from_tool.display_name()
                )
            } else {
                format!("Same provider ({}):", from_tool.display_name())
            };
            let same_grid_el: Element<'a, Message> = if same_count > 4 {
                scrollable(container(two_up_grid(same_items)).padding(iced::padding::right(8)))
                    .height(Length::Fixed(132.0))
                    .into()
            } else {
                two_up_grid(same_items)
            };
            drawer = drawer
                .push(column![text(same_header).size(11).color(c.muted), same_grid_el,].spacing(4));
        } else {
            drawer = drawer.push(
                text(format!(
                    "No other distinct-login {} accounts available.",
                    from_tool.display_name()
                ))
                .size(11)
                .color(c.muted),
            );
        }

        if !cross_items.is_empty() {
            drawer = drawer.push(
                column![
                    text("Other providers (Maestro --convert context migration):")
                        .size(11)
                        .color(c.muted),
                    two_up_grid(cross_items),
                ]
                .spacing(4),
            );
        }

        if let Some((confirm_agent_id, confirm_pending)) = &self.maestro_confirm_cross_switch
            && confirm_agent_id == &agent.id
            && let PendingMaestroSwitchKind::CrossProvider {
                target_tool,
                target_account,
                ..
            } = &confirm_pending.kind
        {
            let confirm_bar = container(
                row![
                    status_dot(c.warning, 7.0),
                    text(format!(
                        "Confirm cross-provider convert to {} ({})?",
                        target_tool.display_name(),
                        compact(&target_account.label, 24)
                    ))
                    .size(11)
                    .font(appearance::font_semibold())
                    .color(c.ink)
                    .width(Fill),
                    {
                        let confirm_btn = button(
                            text("Confirm convert")
                                .size(11)
                                .font(appearance::font_semibold()),
                        )
                        .padding([4, 10])
                        .style(primary)
                        .on_press_maybe(drawer_lock_reason.is_none().then(|| {
                            Message::Maestro(MaestroAction::QueueOrApplySwitch(
                                confirm_pending.clone(),
                            ))
                        }));
                        match drawer_lock_reason {
                            Some(reason) => {
                                appearance::tip(confirm_btn, reason, tooltip::Position::Top, c)
                            }
                            None => confirm_btn.into(),
                        }
                    },
                    button(text("Cancel").size(11))
                        .padding([4, 9])
                        .style(secondary)
                        .on_press(Message::Maestro(MaestroAction::PromptCrossSwitch(None))),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(appearance::drain_strip_bg(c).into()),
                border: Border {
                    width: 1.0,
                    color: appearance::mix(c.border_subtle, c.warning, 0.6),
                    radius: 7.into(),
                },
                ..Default::default()
            });
            drawer = drawer.push(confirm_bar);
        }

        if agent.route_source == MaestroRouteSource::PinnedAgent {
            let clear_btn =
                button(text("Use provider default").size(11))
                    .padding([4, 9])
                    .style(secondary)
                    .on_press_maybe(drawer_lock_reason.is_none().then(|| {
                        Message::Maestro(MaestroAction::ClearAgentRoute(agent.id.clone()))
                    }));
            let clear_el: Element<'a, Message> = match drawer_lock_reason {
                Some(reason) => appearance::tip(clear_btn, reason, tooltip::Position::Top, c),
                None => clear_btn.into(),
            };
            drawer = drawer.push(row![clear_el, Space::new().width(Fill)]);
        }

        well_box(drawer, c).padding([8, 10]).into()
    }

    fn maestro_shims_tab(&self, c: Colors) -> Element<'_, Message> {
        let mut rows = column![].spacing(8);
        if let Some(status) = self.maestro_status.as_ref() {
            for tool_status in &status.tools {
                let tool = tool_status.tool;
                let pc = provider_colors(tool.provider_key(), c);
                let (wire_label, wire_col) = match &tool_status.state {
                    ToolWireState::Shimmed => ("Shimmed", c.positive),
                    ToolWireState::Unset => ("Not pinned", c.warning),
                    ToolWireState::Other(_) => ("Custom path", c.warning),
                    ToolWireState::Invalid => ("Invalid config", c.negative),
                    ToolWireState::Unavailable => ("Maestro not found", c.muted),
                };
                let mut col = column![
                    row![
                        text(tool.display_name())
                            .size(13)
                            .font(appearance::font_semibold())
                            .color(pc.accent),
                        text(format!("maestro: {}", tool_status.tool_type))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                        Space::new().width(Fill),
                        status_pill(wire_label, wire_col, c),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(4);

                if let ToolWireState::Other(path) = &tool_status.state {
                    col = col.push(
                        text(format!("Current customPath: {}", compact(path, 72)))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                    );
                }

                if !tool_status.env_bypass_vars.is_empty() {
                    let safe_vars = tool_status
                        .env_bypass_vars
                        .iter()
                        .map(|v| compact(v, 40))
                        .collect::<Vec<_>>()
                        .join(", ");
                    col = col.push(
                        text(format!(
                            "Warning: customEnvVars sets {safe_vars} — this bypasses Trogdor shim switching for Maestro turns. Clear it in Maestro agent settings."
                        ))
                        .size(11)
                        .color(c.warning),
                    );
                }

                rows = rows.push(sub_card(col, c).padding([9, 12]));
            }
        } else {
            rows = rows.push(
                well_box(
                    text("Checking Maestro provider shim wiring…")
                        .size(12)
                        .color(c.muted),
                    c,
                )
                .padding(14),
            );
        }

        scrollable(
            container(rows)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 6.0,
                    bottom: 4.0,
                    left: 0.0,
                })
                .width(Fill),
        )
        .height(Fill)
        .into()
    }

    fn maestro_history_tab(&self, now: i64, c: Colors) -> Element<'_, Message> {
        if self.maestro_switch_history.is_empty() {
            return well_box(
                column![
                    text("No Maestro switches recorded yet")
                        .size(14)
                        .font(appearance::font_semibold()),
                    text("Manual and automatic between-turns account switches and cross-provider conversions will appear here.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(5),
                c,
            )
            .padding(16)
            .into();
        }

        let mut list = column![].spacing(8);
        for entry in self.maestro_switch_history.iter().rev().take(60) {
            let kind_lbl = if entry.cross_provider {
                "Cross-provider"
            } else {
                "Same-provider"
            };
            let mode_lbl = if entry.mode == "auto" {
                "Auto"
            } else {
                "Manual"
            };
            let outcome_col = if entry.success {
                c.positive
            } else {
                c.negative
            };
            let outcome_lbl = if entry.success { "Applied" } else { "Failed" };

            let card = sub_card(
                column![
                    row![
                        text(compact(&entry.agent_name, 30))
                            .size(13)
                            .font(appearance::font_semibold()),
                        pill(kind_lbl, c.accent, c.surface, c.border_subtle),
                        pill(mode_lbl, c.muted, c.surface, c.border_subtle),
                        status_pill(outcome_lbl, outcome_col, c),
                        Space::new().width(Fill),
                        text(format_short_timestamp(entry.at_ms, now))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    text(format!(
                        "{} ({})  →  {} ({})",
                        provider_name(&entry.from_tool),
                        compact(&entry.from_account, 26),
                        provider_name(&entry.to_tool),
                        compact(&entry.to_account, 26),
                    ))
                    .size(12)
                    .font(Font::MONOSPACE),
                    text(compact(&entry.detail, 140))
                        .size(11)
                        .color(if entry.success { c.muted } else { c.negative }),
                ]
                .spacing(4),
                c,
            )
            .padding([9, 12]);
            list = list.push(card);
        }

        scrollable(
            container(list)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 6.0,
                    bottom: 4.0,
                    left: 0.0,
                })
                .width(Fill),
        )
        .height(Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_limit(label: &str, used_pct: f64, now: i64) -> trogdor::usage::Limit {
        trogdor::usage::Limit {
            label: label.into(),
            used_pct,
            reset_at: Some(now + 3_600_000),
            observed_at: now - 5_000,
            local_budget: false,
            unconfirmed: false,
        }
    }

    #[test]
    fn filter_agents_and_bound_quota_joining_work_across_filters() {
        let now = 1_800_000_000_000_i64;
        let (fleet, _) = demo_maestro_fleet(now);

        let claude_near = trogdor::crew::Account {
            key: "claude:claude-local".into(),
            id: "claude-local".into(),
            label: "Claude Local".into(),
            harness: "claude".into(),
            limits: vec![sample_limit("Weekly · All models", 92.0, now)],
            ..Default::default()
        };
        let codex_healthy = trogdor::crew::Account {
            key: "codex:codex-local".into(),
            id: "codex-local".into(),
            label: "Codex Local".into(),
            harness: "codex".into(),
            limits: vec![sample_limit("Weekly", 22.0, now)],
            ..Default::default()
        };
        let indexed = vec![
            ("crew:claude:claude-local".to_string(), &claude_near),
            ("crew:codex:codex-local".to_string(), &codex_healthy),
        ];

        // Bound account resolves cleanly by full key.
        let resolved = resolve_bound_account(&fleet.agents[0], &indexed).expect("bound claude");
        assert_eq!(resolved.0, "crew:claude:claude-local");

        let mut pending = BTreeMap::new();
        pending.insert(
            "agent-trogdor-core".to_string(),
            PendingMaestroSwitch {
                agent_id: "agent-trogdor-core".into(),
                agent_name: "Trogdor Core".into(),
                from_tool: ShimTool::Claude,
                from_account_label: "Claude Local".into(),
                kind: PendingMaestroSwitchKind::SameProviderAccount {
                    target: ToolDefault {
                        account_key: "crew:claude:claude-backup".into(),
                        label: "Claude Backup".into(),
                        env_home: PathBuf::from("/tmp/claude-backup"),
                        config_root: PathBuf::from("/tmp/claude-backup"),
                        set_at_ms: now,
                    },
                },
                reason: "Test".into(),
                queued_at_ms: now,
                auto_triggered: false,
            },
        );

        let near = filter_agents(
            &fleet.agents,
            &MaestroFilterQuery {
                filter: MaestroFilter::NearLimit,
                provider_filter: "All providers",
                search: "",
                threshold_pct: 90.0,
                now,
            },
            &pending,
            &indexed,
        );
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].id, "agent-trogdor-core");

        let queued = filter_agents(
            &fleet.agents,
            &MaestroFilterQuery {
                filter: MaestroFilter::Queued,
                provider_filter: "All providers",
                search: "",
                threshold_pct: 90.0,
                now,
            },
            &pending,
            &indexed,
        );
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].id, "agent-trogdor-core");

        let codex_only = filter_agents(
            &fleet.agents,
            &MaestroFilterQuery {
                filter: MaestroFilter::All,
                provider_filter: "Codex",
                search: "review",
                threshold_pct: 90.0,
                now,
            },
            &pending,
            &indexed,
        );
        assert_eq!(codex_only.len(), 1);
        assert_eq!(codex_only[0].id, "agent-codex-reviewer");
    }

    #[test]
    fn queued_between_turns_switch_lifecycle_clears_on_apply_and_keeps_on_busy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("capture.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;

        let now = now_ms();
        let sw = PendingMaestroSwitch {
            agent_id: "agent-trogdor-core".into(),
            agent_name: "Trogdor Core".into(),
            from_tool: ShimTool::Claude,
            from_account_label: "Claude Local".into(),
            kind: PendingMaestroSwitchKind::SameProviderAccount {
                target: ToolDefault {
                    account_key: "crew:claude:claude-b".into(),
                    label: "Claude B".into(),
                    env_home: dir.path().join(".claude-b"),
                    config_root: dir.path().join(".claude-b"),
                    set_at_ms: now,
                },
            },
            reason: "Manual switch".into(),
            queued_at_ms: now,
            auto_triggered: false,
        };

        // Queue while busy -> stays queued on DeferredBusy
        let (fleet, history) = demo_maestro_fleet(now);
        let _ = app.update(Message::Maestro(MaestroAction::FleetLoaded(Ok((
            fleet, history,
        )))));
        let _ = app.update(Message::Maestro(MaestroAction::QueueOrApplySwitch(sw)));
        assert!(
            app.maestro_pending_switches
                .contains_key("agent-trogdor-core")
        );

        app.maestro_switch_busy.insert("agent-trogdor-core".into());
        let _ = app.update(Message::Maestro(MaestroAction::SwitchDone(
            "agent-trogdor-core".into(),
            Ok(MaestroSwitchOutcome::DeferredBusy {
                reason: "Turn still in flight".into(),
            }),
        )));
        assert!(
            app.maestro_pending_switches
                .contains_key("agent-trogdor-core")
        );
        assert!(!app.maestro_switch_busy.contains("agent-trogdor-core"));

        // Applied -> removed from pending queue and sets notice
        app.maestro_switch_busy.insert("agent-trogdor-core".into());
        let _ = app.update(Message::Maestro(MaestroAction::SwitchDone(
            "agent-trogdor-core".into(),
            Ok(MaestroSwitchOutcome::Applied {
                summary: "Switched Trogdor Core to Claude B".into(),
                cross_provider: false,
            }),
        )));
        assert!(
            !app.maestro_pending_switches
                .contains_key("agent-trogdor-core")
        );
        assert_eq!(
            app.notice.as_deref(),
            Some("Switched Trogdor Core to Claude B")
        );
    }
}
