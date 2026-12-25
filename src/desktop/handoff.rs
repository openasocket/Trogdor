//! Streamlined one-click context harvesting, global limit-reached banner, and `Continue` view.
use super::*;
use appearance::{
    Colors, compact, ember_banner, hint, panel, primary, provider_colors, provider_name, secondary,
    selected_card_bg,
};
use iced::{
    Alignment, Border, Fill, Font, Length,
    widget::{
        Space, button, checkbox, column, combo_box, container, pick_list, row, scrollable, text,
        text_input,
    },
};
use monitoring::age;
use std::path::Path;
use trogdor::{
    handoff::{
        CandidateAccount, LaunchOutcome, LimitAlert, SmartSummaryOutcome, SummarizerTarget,
        effective_exhaustion_fallback, evaluate_alerts_with_cached_uuids, paths_match_in_memory,
        precanonicalize_safe_path_blocking, recommend_destination_with_cached_uuids,
        summarize_handoff_context,
    },
    harvest::{
        CompactedContext, CompactionLevel, Harness, HarvestOptions, LiveSession, ProfileSource,
        compact_context_for_window, discover_sessions, estimate_tokens,
        harvest_context_with_options, safe_handoff_budget,
    },
};

pub(super) const DEST_OPENROUTER: &str = "provider:openrouter";
pub(super) const DEST_OLLAMA: &str = "provider:ollama";

fn format_tok_k(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        let k = n as f64 / 1_000.0;
        if k >= 100.0 {
            format!("{k:.0}k")
        } else {
            format!("{k:.1}k")
        }
    } else {
        n.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReauthAlert {
    pub full_key: String,
    pub label: String,
    pub harness: String,
    pub reason: &'static str,
    pub extra_count: usize,
    pub dismiss_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DestChoice {
    pub key: String,
    pub label: String,
}

impl std::fmt::Display for DestChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

pub(super) fn format_account_display(harness: Harness, label: &str, max_chars: usize) -> String {
    let pname = provider_name(harness.as_str());
    if label
        .to_ascii_lowercase()
        .starts_with(&pname.to_ascii_lowercase())
    {
        compact(label, max_chars)
    } else {
        format!(
            "{pname} · {}",
            compact(label, max_chars.saturating_sub(pname.len() + 3))
        )
    }
}

pub(super) fn format_kb(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

fn same_config_root(a: &Path, b: &Path) -> bool {
    paths_match_in_memory(a, b)
}

fn preview_matches(ctx: &trogdor::harvest::HarvestedContext, session: &LiveSession) -> bool {
    ctx.source_account_key == session.account_key && ctx.session_id == session.session_id
}

fn env_home_for_account(a: &trogdor::crew::Account, harness: Harness) -> PathBuf {
    match harness {
        Harness::Claude | Harness::Codex => a.root.clone(),
        Harness::Antigravity => a
            .root
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| a.root.clone()),
        Harness::Grok => a
            .root
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| a.root.clone()),
    }
}

impl App {
    /// Collect authorized local profile sources without performing UI-thread filesystem syscalls.
    pub(super) fn profile_sources(&self) -> Vec<ProfileSource> {
        let mut sources = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (prefix, snap) in [
            ("crew", self.crew_inventory.as_ref()),
            ("private", self.private_inventory.as_ref()),
        ] {
            let Some(snap) = snap else { continue };
            for a in &snap.accounts {
                let full_key = format!("{prefix}:{}", a.key);
                if self.removed_accounts.contains(&full_key) {
                    continue;
                }
                let Some(harness) = Harness::parse(&a.harness) else {
                    continue;
                };
                if !seen.insert((harness, a.root.clone())) {
                    continue;
                }
                sources.push(ProfileSource {
                    harness,
                    account_key: full_key,
                    account_label: a.label.clone(),
                    config_root: a.root.clone(),
                    env_home: env_home_for_account(a, harness),
                });
            }
        }
        let home = self.shim_home();
        if let Some(home) = home {
            for (harness, rel, label) in [
                (Harness::Claude, ".claude", "Claude · local"),
                (Harness::Codex, ".codex", "Codex · local"),
                (
                    Harness::Antigravity,
                    ".gemini/antigravity-cli",
                    "Antigravity · local",
                ),
                (Harness::Grok, ".grok", "Grok · local"),
            ] {
                let root = home.join(rel);
                if seen.insert((harness, root.clone())) {
                    sources.push(ProfileSource {
                        harness,
                        account_key: format!("native:{}:local", harness.as_str()),
                        account_label: label.into(),
                        config_root: root.clone(),
                        env_home: match harness {
                            Harness::Claude | Harness::Codex => root,
                            Harness::Antigravity | Harness::Grok => home.clone(),
                        },
                    });
                }
            }
        }
        sources
    }

    pub(super) fn probe_cli_installs(&self) -> Task<Message> {
        Task::perform(
            async {
                tokio::task::spawn_blocking(|| {
                    (
                        trogdor::handoff::probe_installed_clis(),
                        trogdor::ollama::cli_installed(),
                    )
                })
                .await
                .unwrap_or(([false; 4], false))
            },
            |(clis, ollama_ok)| Message::CliInstalledChecked(clis, ollama_ok),
        )
    }

    /// Build candidate accounts from current Crew and private inventories using cached CLI availability.
    pub(super) fn handoff_candidates(&self) -> Vec<CandidateAccount> {
        let mut out = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let is_installed = |h: Harness| match h {
            Harness::Claude => self.cli_installed[0],
            Harness::Codex => self.cli_installed[1],
            Harness::Antigravity => self.cli_installed[2],
            Harness::Grok => self.cli_installed[3],
        };

        let standalone_views = self.snapshot.as_ref().map(|s| s.accounts.as_slice());
        let now = now_ms();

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
                let Some(harness) = Harness::parse(&a.harness) else {
                    continue;
                };
                let standalone_view = if prefix == "private" {
                    standalone_views.and_then(|vs| vs.iter().find(|v| v.account.id == a.id))
                } else {
                    None
                };
                let is_effective_default =
                    trogdor::shim::ShimTool::parse(&a.harness).is_some_and(|tool| {
                        self.is_account_effective_system_default(
                            tool,
                            &full_key,
                            &a.root,
                            prefix == "private",
                        )
                    });
                // Stale SQLite `observations` (e.g. if the standalone monitor paused or lagged)
                // must never override fresher confirmed direct quota from `private_inventory`.
                // Disabled accounts always stay fail-closed.
                let standalone_readiness = standalone_view.and_then(|v| {
                    if !v.account.enabled || v.readiness == trogdor::model::Readiness::Disabled {
                        return Some(trogdor::model::Readiness::Disabled);
                    }
                    let obs_at = v.observation.as_ref().map_or(0, |o| o.observed_at_ms);
                    let has_newer_confirmed_direct = a.limits.iter().any(|l| {
                        !l.local_budget
                            && !l.unconfirmed
                            && l.used_pct.is_finite()
                            && (0.0..=100.0).contains(&l.used_pct)
                            && l.observed_at > obs_at
                            && l.observed_at <= now.saturating_add(5_000)
                    });
                    if has_newer_confirmed_direct {
                        None
                    } else {
                        Some(v.readiness.clone())
                    }
                });
                out.push(CandidateAccount {
                    account_key: full_key,
                    account_id: a.id.clone(),
                    harness,
                    label: a.label.clone(),
                    active: is_effective_default
                        || standalone_view.map_or_else(
                            || trogdor::quota::is_active_account(a, now),
                            |v| v.active || v.sessions > 0,
                        ),
                    enabled: standalone_view.is_none_or(|v| v.account.enabled),
                    removed: false,
                    cli_installed: is_installed(harness),
                    health: a.health.clone(),
                    limits: a.limits.clone(),
                    standalone_readiness,
                    env_home: env_home_for_account(a, harness),
                    config_root: a.root.clone(),
                });
            }
        }
        out
    }

    pub(super) fn cached_claude_uuid_for(
        &self,
        account_key: &str,
        config_root: Option<&Path>,
    ) -> Option<String> {
        for (prefix, snap) in [
            ("private", self.private_inventory.as_ref()),
            (
                "crew",
                self.crew_inventory.as_ref().or(self.crew_snapshot.as_ref()),
            ),
        ] {
            let Some(snap) = snap else { continue };
            for a in &snap.accounts {
                if a.harness != "claude" {
                    continue;
                }
                let full_key = format!("{prefix}:{}", a.key);
                if self.removed_accounts.contains(&full_key) {
                    continue;
                }
                if (full_key == account_key
                    || a.key == account_key
                    || config_root.is_some_and(|r| paths_match_in_memory(&a.root, r)))
                    && let Some(u) = a
                        .account_uuid
                        .as_deref()
                        .map(str::trim)
                        .filter(|u| !u.is_empty())
                {
                    return Some(u.to_string());
                }
            }
        }
        if let Some(default_entry) = self
            .shim_status
            .as_ref()
            .and_then(|s| s.defaults.get(trogdor::shim::ShimTool::Claude))
            && (default_entry.account_key == account_key
                || config_root
                    .is_some_and(|r| paths_match_in_memory(&default_entry.config_root, r)))
        {
            return self.cached_default_claude_uuid.clone();
        }
        None
    }

    pub(super) fn handoff_candidate_uuids(
        &self,
        candidates: &[CandidateAccount],
    ) -> Vec<Option<String>> {
        candidates
            .iter()
            .map(|c| {
                if c.harness == Harness::Claude {
                    self.cached_claude_uuid_for(&c.account_key, Some(&c.config_root))
                } else {
                    None
                }
            })
            .collect()
    }

    pub(super) fn effective_policy(&self) -> Policy {
        self.policy.clone()
    }

    /// Top active non-dismissed limit-reached alert, fail-closed on fresh quota only.
    /// Respects active system-wide shim defaults so already-swung providers stop alerting
    /// about the old depleted account.
    pub(super) fn active_limit_alert(&self) -> Option<LimitAlert> {
        if self.setup.is_some() {
            return None;
        }
        if let Some(kind) = self.args.capture_limit_banner {
            return Some(match kind {
                CaptureLimitBanner::NeedsRefresh => LimitAlert {
                    source_account_key: "crew:antigravity:antigravity-local".into(),
                    source_label: "AntiGravity-Local".into(),
                    source_harness: Harness::Antigravity,
                    max_used_pct: 100.0,
                    triggering_window: "Gemini Models · Weekly Limit".into(),
                    destination: None,
                    unavailability_reason: Some(
                        "No other account has fresh, verified remaining capacity right now.".into(),
                    ),
                    same_harness_needs_refresh: true,
                },
                CaptureLimitBanner::NoOther => LimitAlert {
                    source_account_key: "crew:antigravity:antigravity-local".into(),
                    source_label: "AntiGravity-Local".into(),
                    source_harness: Harness::Antigravity,
                    max_used_pct: 100.0,
                    triggering_window: "Gemini Models · Weekly Limit".into(),
                    destination: None,
                    unavailability_reason: Some(
                        "No other account has fresh, verified remaining capacity right now.".into(),
                    ),
                    same_harness_needs_refresh: false,
                },
            });
        }
        if !self.policy.handoff.show_limit_banner {
            return None;
        }
        let candidates = self.handoff_candidates();
        let candidate_uuids = self.handoff_candidate_uuids(&candidates);
        let policy = self.effective_policy();
        let active_defaults = self.shim_status.as_ref().map(|s| &s.defaults);
        let default_claude_uuid = active_defaults
            .and_then(|d| d.get(trogdor::shim::ShimTool::Claude))
            .and_then(|e| self.cached_claude_uuid_for(&e.account_key, Some(&e.config_root)));
        let alerts = evaluate_alerts_with_cached_uuids(
            &candidates,
            &candidate_uuids,
            &policy,
            active_defaults,
            default_claude_uuid.as_deref(),
            now_ms(),
        );
        alerts.into_iter().find(|a| {
            let dismiss_key = format!("{}:{}", a.source_account_key, a.triggering_window);
            !self.dismissed_limit_alerts.contains(&dismiss_key)
        })
    }

    pub(super) fn selected_session(&self) -> Option<&LiveSession> {
        self.live_sessions.get(self.selected_session_idx)
    }

    pub(super) fn populate_capture_sessions(&mut self) {
        self.cli_installed = trogdor::handoff::probe_installed_clis();
        self.ollama_cli_installed = trogdor::ollama::cli_installed();
        let sources = self.profile_sources();
        let mut sessions = discover_sessions(&sources, now_ms());
        for s in &mut sessions {
            s.source_config_root = precanonicalize_safe_path_blocking(&s.source_config_root);
        }
        self.live_sessions = sessions;
        self.selected_session_idx = 0;
        let options = HarvestOptions::from(&self.policy.handoff);
        if let Some(sess) = self.selected_session().cloned() {
            self.handoff_preview =
                harvest_context_with_options(&sources, &sess, now_ms(), &options).ok();
        }
        self.handoff_ai_summary = None;
        self.refresh_handoff_compaction();
    }

    pub(super) fn scan_live_sessions(&mut self) -> Task<Message> {
        if self.sessions_scanning {
            return Task::none();
        }
        self.sessions_scanning = true;
        let sources = self.profile_sources();
        let epoch = self.mode_epoch;
        Task::perform(
            async move {
                let sessions = tokio::task::spawn_blocking(move || {
                    let mut sessions = discover_sessions(&sources, now_ms());
                    for s in &mut sessions {
                        s.source_config_root =
                            precanonicalize_safe_path_blocking(&s.source_config_root);
                    }
                    sessions
                })
                .await
                .unwrap_or_default();
                (epoch, sessions)
            },
            |(epoch, sessions)| Message::SessionsScanned(epoch, sessions),
        )
    }

    pub(super) fn load_selected_handoff_preview(&mut self) -> Task<Message> {
        // Background discovery is metadata-only. Workspace Git inspection belongs to
        // the user's Continue workflow, never startup or quota/usage monitoring.
        if self.page != Page::Conversation || self.advanced_runner {
            return Task::none();
        }
        let Some(session) = self.selected_session().cloned() else {
            self.handoff_preview = None;
            self.handoff_ai_summary = None;
            return Task::none();
        };
        let sources = self.profile_sources();
        let options = HarvestOptions::from(&self.policy.handoff);
        let epoch = self.mode_epoch;
        let hgen = self.handoff_gen;
        let acct_key = session.account_key.clone();
        let session_id = session.session_id.clone();
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || {
                    harvest_context_with_options(&sources, &session, now_ms(), &options)
                        .map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("Context reader stopped.".into()));
                (epoch, hgen, acct_key, session_id, res)
            },
            |(epoch, hgen, acct, sid, res)| {
                Message::HandoffPreviewReady(epoch, hgen, acct, sid, res)
            },
        )
    }

    fn resolve_destination<'a>(
        &self,
        session: &LiveSession,
        candidates: &'a [CandidateAccount],
        policy: &Policy,
        now: i64,
    ) -> (Option<&'a CandidateAccount>, bool) {
        if let Some(chosen_key) = &self.selected_handoff_dest
            && let Some(c) = candidates.iter().find(|c| {
                &c.account_key == chosen_key
                    && c.enabled
                    && !c.removed
                    && !same_config_root(&c.config_root, &session.source_config_root)
            })
        {
            return (Some(c), c.is_verified_ready(policy, now));
        }
        let candidate_uuids = self.handoff_candidate_uuids(candidates);
        let source_uuid = if session.harness == Harness::Claude {
            self.cached_claude_uuid_for(&session.account_key, Some(&session.source_config_root))
        } else {
            None
        };
        if let Ok(rec) = recommend_destination_with_cached_uuids(
            &session.account_key,
            Some(&session.source_config_root),
            session.harness,
            source_uuid.as_deref(),
            candidates,
            &candidate_uuids,
            policy,
            now,
        ) && let Some(c) = candidates.iter().find(|c| c.account_key == rec.account_key)
        {
            return (Some(c), true);
        }
        (None, false)
    }

    fn selected_openrouter_model(&self) -> Option<&trogdor::openrouter::Model> {
        if let Some(choice) = &self.handoff_openrouter_model
            && let Some(m) = self.openrouter.models.iter().find(|m| m.id == choice.id)
        {
            return Some(m);
        }
        self.openrouter.models.first()
    }

    fn selected_ollama_model(&self) -> Option<&trogdor::ollama::OllamaModel> {
        if let Some(id) = &self.handoff_ollama_model
            && let Some(m) = self.ollama.models.iter().find(|m| &m.id == id)
        {
            return Some(m);
        }
        self.ollama.models.first()
    }

    /// Resolve the active destination key for compaction/copy/launch, honoring both explicit
    /// destination picks and configured `ExhaustionFallback` when all CLI accounts are full.
    fn active_dest_key_for_session(&self, sess: &LiveSession) -> Option<&str> {
        if let Some(explicit) = self.selected_handoff_dest.as_deref() {
            return Some(explicit);
        }
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let (dest_opt, _) = self.resolve_destination(sess, &candidates, &policy, now_ms());
        self.effective_fallback_dest_key(sess, dest_opt.is_some())
    }

    /// Recompute cached smart-compacted context whenever preview, destination, or model changes.
    /// Keeps `view()` strictly O(1) with zero per-frame 256 KiB compaction work.
    pub(super) fn refresh_handoff_compaction(&mut self) {
        let Some(sess) = self.selected_session().cloned() else {
            self.handoff_compacted = None;
            return;
        };
        let eff_dest = self.active_dest_key_for_session(&sess).map(str::to_string);
        let matching_ctx = self
            .handoff_preview
            .as_ref()
            .filter(|ctx| preview_matches(ctx, &sess));
        self.handoff_compacted = match (eff_dest.as_deref(), matching_ctx) {
            (Some(DEST_OPENROUTER), Some(ctx)) => self
                .selected_openrouter_model()
                .and_then(|m| m.context)
                .map(|w| compact_context_for_window(ctx, w)),
            (Some(DEST_OLLAMA), Some(ctx)) => {
                let effective_ctx = self
                    .selected_ollama_model()
                    .and_then(|m| m.context_length)
                    .unwrap_or(8_192);
                Some(compact_context_for_window(ctx, effective_ctx))
            }
            _ => None,
        };
    }

    /// Returns `(model_label, reported_context_tokens, cached_compacted_result)` when OpenRouter or Ollama is selected.
    fn model_handoff_plan_cached(
        &self,
        effective_dest_key: Option<&str>,
        has_matching_preview: bool,
    ) -> Option<(String, Option<u64>, Option<&CompactedContext>)> {
        let cached = has_matching_preview
            .then_some(self.handoff_compacted.as_ref())
            .flatten();
        match effective_dest_key {
            Some(DEST_OPENROUTER) => {
                let model = self.selected_openrouter_model();
                let label = model.map_or_else(
                    || "OpenRouter".into(),
                    |m| {
                        if m.name.is_empty() {
                            m.id.clone()
                        } else {
                            m.name.clone()
                        }
                    },
                );
                let reported_ctx = model.and_then(|m| m.context);
                Some((label, reported_ctx, reported_ctx.and(cached)))
            }
            Some(DEST_OLLAMA) => {
                let model = self.selected_ollama_model();
                let label = model.map_or_else(|| "Ollama".into(), |m| m.id.clone());
                let reported_ctx = model.and_then(|m| m.context_length);
                Some((label, reported_ctx, cached))
            }
            _ => None,
        }
    }

    fn matching_ai_summary(&self, sess: &LiveSession) -> Option<&SmartSummaryOutcome> {
        self.handoff_ai_summary
            .as_ref()
            .filter(|(k, sid, _)| k == &sess.account_key && sid == &sess.session_id)
            .map(|(_, _, out)| out)
    }

    fn effective_fallback_dest_key(
        &self,
        sess: &LiveSession,
        has_cli_dest: bool,
    ) -> Option<&'static str> {
        if self.selected_handoff_dest.is_some() || has_cli_dest {
            return None;
        }
        match effective_exhaustion_fallback(sess.harness, &self.policy) {
            ExhaustionFallback::None => None,
            ExhaustionFallback::Ollama { .. } => Some(DEST_OLLAMA),
            ExhaustionFallback::OpenRouter { .. } => Some(DEST_OPENROUTER),
        }
    }

    fn smart_summary_targets(
        &self,
        sess: &LiveSession,
        dest_opt: Option<&CandidateAccount>,
        candidates: &[CandidateAccount],
        policy: &Policy,
        now: i64,
    ) -> (
        Option<SummarizerTarget>,
        Option<SummarizerTarget>,
        Option<String>,
    ) {
        let src_cand = candidates.iter().find(|cand| {
            cand.account_key == sess.account_key || cand.config_root == sess.source_config_root
        });
        let source = src_cand.map(|c| {
            let threshold = policy
                .effective_provider_threshold(c.harness.into())
                .min(trogdor::handoff::HARD_LIMIT_PCT);
            let has_spare = c.is_verified_ready(policy, now)
                && c.peak_used_pct().is_some_and(|p| p < threshold);
            SummarizerTarget {
                harness: c.harness,
                label: c.label.clone(),
                env_home: c.env_home.clone(),
                has_spare_quota: has_spare,
            }
        });
        let destination = dest_opt.map(|d| SummarizerTarget {
            harness: d.harness,
            label: d.label.clone(),
            env_home: d.env_home.clone(),
            has_spare_quota: d.is_verified_ready(policy, now),
        });
        let ollama_model = self
            .ollama
            .running
            .then(|| self.selected_ollama_model().map(|m| m.id.clone()))
            .flatten();
        (source, destination, ollama_model)
    }

    /// Explicit user-triggered AI Smart Brief generation (never runs in background polling).
    pub(super) fn build_smart_summary(&mut self) -> Task<Message> {
        if self.handoff_summarizing || self.handoff_busy {
            return Task::none();
        }
        let Some(sess) = self.selected_session().cloned() else {
            return Task::none();
        };
        let Some(ctx) = self
            .handoff_preview
            .as_ref()
            .filter(|ctx| preview_matches(ctx, &sess))
            .cloned()
        else {
            self.handoff_status = Some((
                false,
                "Still loading chat context — try again in a second.".into(),
            ));
            return Task::none();
        };
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let now = now_ms();
        let (dest_opt, _) = self.resolve_destination(&sess, &candidates, &policy, now);
        let (src_target, dst_target, ollama_model) =
            self.smart_summary_targets(&sess, dest_opt, &candidates, &policy, now);
        let handoff_policy = if self.args.demo {
            HandoffPolicy {
                context_mode: HandoffContextMode::SmartSummary,
                summarizer: HandoffSummarizer::InstantLocal,
                ..policy.handoff.clone()
            }
        } else {
            HandoffPolicy {
                context_mode: HandoffContextMode::SmartSummary,
                ..policy.handoff.clone()
            }
        };
        let eff_dest = self
            .selected_handoff_dest
            .as_deref()
            .or_else(|| self.effective_fallback_dest_key(&sess, dest_opt.is_some()));
        let target_window = match eff_dest {
            Some(DEST_OPENROUTER) => self.selected_openrouter_model().and_then(|m| m.context),
            Some(DEST_OLLAMA) => Some(
                self.selected_ollama_model()
                    .and_then(|m| m.context_length)
                    .unwrap_or(8_192),
            ),
            _ => None,
        };
        self.handoff_summarizing = true;
        self.handoff_status = None;
        let epoch = self.mode_epoch;
        let hgen = self.handoff_gen;
        let acct_key = sess.account_key;
        let sid = sess.session_id;
        Task::perform(
            async move {
                let outcome = summarize_handoff_context(
                    &ctx,
                    &handoff_policy,
                    src_target.as_ref(),
                    dst_target.as_ref(),
                    ollama_model.as_deref(),
                    target_window,
                )
                .await;
                (epoch, hgen, acct_key, sid, outcome)
            },
            |(epoch, hgen, acct, sid, out)| Message::SmartSummaryReady(epoch, hgen, acct, sid, out),
        )
    }

    pub(super) fn launch_selected_handoff(&mut self) -> Task<Message> {
        if self.handoff_busy || self.handoff_summarizing || self.args.demo {
            return Task::none();
        }
        let Some(session) = self.selected_session().cloned() else {
            self.handoff_status = Some((false, "Pick a recent chat first.".into()));
            return Task::none();
        };
        let Some(reviewed_context) = self
            .handoff_preview
            .as_ref()
            .filter(|ctx| preview_matches(ctx, &session))
            .cloned()
        else {
            self.handoff_status = Some((
                false,
                "Still loading chat context — try again in a second.".into(),
            ));
            return Task::none();
        };
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let now = now_ms();
        let (dest_ref, verified) = self.resolve_destination(&session, &candidates, &policy, now);
        let effective_dest = self
            .selected_handoff_dest
            .as_deref()
            .or_else(|| self.effective_fallback_dest_key(&session, dest_ref.is_some()));
        let existing_ai_md = self
            .matching_ai_summary(&session)
            .map(|s| s.markdown.clone());
        // Dedicated interactive Terminal launch path for local Ollama models.
        if effective_dest == Some(DEST_OLLAMA) {
            let Some(model) = self.selected_ollama_model().cloned() else {
                self.handoff_status = Some((
                    false,
                    "No local Ollama model selected. Start Ollama or copy context instead.".into(),
                ));
                return Task::none();
            };
            let Some(workspace) = reviewed_context
                .workspace
                .clone()
                .or_else(|| session.workspace.clone())
            else {
                self.handoff_status = Some((
                    false,
                    "This chat did not record a project folder — use Copy context instead.".into(),
                ));
                return Task::none();
            };
            let target_ctx = model.context_length.unwrap_or(8_192);
            let compact_mode = self.handoff_compact_mode;
            let cached_compacted_md = self.handoff_compacted.as_ref().map(|c| c.markdown.clone());
            self.handoff_busy = true;
            self.handoff_status = None;
            let store = self.store.clone();
            let epoch = self.mode_epoch;
            let source_harness = reviewed_context.source_harness;
            let model_id = model.id;
            return Task::perform(
                async move {
                    let res =
                        tokio::task::spawn_blocking(move || -> anyhow::Result<LaunchOutcome> {
                            // Keep 256 KiB compaction strictly off the UI thread and respect the
                            // user's Full/Compact toggle + model context budget.
                            let payload = if !compact_mode {
                                reviewed_context.markdown.clone()
                            } else if let Some(ai_md) = existing_ai_md
                                && estimate_tokens(&ai_md) <= safe_handoff_budget(target_ctx)
                            {
                                ai_md
                            } else if let Some(cached) = cached_compacted_md {
                                cached
                            } else {
                                compact_context_for_window(&reviewed_context, target_ctx).markdown
                            };
                            let prepared = trogdor::handoff::prepare_ollama_handoff(
                                &store,
                                &model_id,
                                source_harness,
                                &payload,
                                &workspace,
                                now_ms(),
                            )?;
                            trogdor::handoff::launch_terminal(&store, &prepared)
                        })
                        .await
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("Ollama launcher stopped.")))
                        .map_err(|e| e.to_string());
                    (epoch, res)
                },
                |(epoch, res)| Message::HandoffLaunched(epoch, res, None),
            );
        }
        let Some(dest) = dest_ref.cloned() else {
            self.handoff_status = Some((
                false,
                "No destination account available. Use Copy context for Desktop app or connect another account."
                    .into(),
            ));
            return Task::none();
        };
        if self.selected_handoff_dest.is_none() && !verified {
            self.handoff_status = Some((
                false,
                "Destination quota is no longer verified fresh. Refresh quotas or select it explicitly."
                    .into(),
            ));
            return Task::none();
        }
        let Some(workspace) = reviewed_context
            .workspace
            .clone()
            .or_else(|| session.workspace.clone())
        else {
            self.handoff_status = Some((
                false,
                "This chat did not record a project folder — use Copy context for Desktop app."
                    .into(),
            ));
            return Task::none();
        };
        let (src_target, dst_target, ollama_model) =
            self.smart_summary_targets(&session, Some(&dest), &candidates, &policy, now);
        let handoff_policy = policy.handoff.clone();
        self.handoff_busy = true;
        self.handoff_status = None;
        let store = self.store.clone();
        let epoch = self.mode_epoch;
        let also_set_default = self
            .handoff_set_system_default
            .then(|| {
                let tool = trogdor::shim::ShimTool::parse(dest.harness.as_str())?;
                let home = self.shim_home()?;
                Some((
                    store.root.clone(),
                    home,
                    tool,
                    trogdor::shim::ToolDefault {
                        account_key: dest.account_key.clone(),
                        label: dest.label.clone(),
                        env_home: dest.env_home.clone(),
                        config_root: dest.config_root.clone(),
                        set_at_ms: now,
                    },
                ))
            })
            .flatten();
        Task::perform(
            async move {
                let mut ctx_to_send = reviewed_context;
                if let Some(ai_md) = existing_ai_md {
                    ctx_to_send.markdown = ai_md;
                } else if handoff_policy.context_mode == HandoffContextMode::SmartSummary {
                    let out = summarize_handoff_context(
                        &ctx_to_send,
                        &handoff_policy,
                        src_target.as_ref(),
                        dst_target.as_ref(),
                        ollama_model.as_deref(),
                        None,
                    )
                    .await;
                    ctx_to_send.markdown = out.markdown;
                }
                type ShimSwitchResult = Option<(trogdor::shim::ShimTool, Result<(), String>)>;
                let (res, shim_res) = tokio::task::spawn_blocking(
                    move || -> (Result<LaunchOutcome, String>, ShimSwitchResult) {
                        let outcome = (|| -> anyhow::Result<LaunchOutcome> {
                            let prepared = trogdor::handoff::prepare_handoff(
                                &store,
                                &ctx_to_send,
                                &dest,
                                &workspace,
                                now_ms(),
                            )?;
                            trogdor::handoff::launch_terminal(&store, &prepared)
                        })()
                        .map_err(|e| e.to_string());
                        let shim_res =
                            if matches!(outcome, Ok(LaunchOutcome::TerminalLaunched { .. })) {
                                also_set_default.map(|(data_dir, home, tool, entry)| {
                                    let r = trogdor::shim::set_default(
                                        &data_dir,
                                        &home,
                                        tool,
                                        entry,
                                        None,
                                        now_ms(),
                                    )
                                    .map(|_| ())
                                    .map_err(|e| e.to_string());
                                    (tool, r)
                                })
                            } else {
                                None
                            };
                        (outcome, shim_res)
                    },
                )
                .await
                .unwrap_or_else(|_| (Err("Handoff launcher stopped.".into()), None));
                (epoch, res, shim_res)
            },
            |(epoch, res, shim_res)| Message::HandoffLaunched(epoch, res, shim_res),
        )
    }

    /// Copy a Maestro-ready continuation prompt for opening a fresh Maestro tab (useful when
    /// switching across providers or when a Maestro session's original account is exhausted).
    pub(super) fn copy_selected_handoff_for_maestro(&mut self) -> Task<Message> {
        if self.handoff_busy || self.handoff_summarizing {
            return Task::none();
        }
        let Some(session) = self.selected_session().cloned() else {
            self.handoff_status = Some((false, "Pick a recent chat first.".into()));
            return Task::none();
        };
        let Some(ctx) = self
            .handoff_preview
            .as_ref()
            .filter(|ctx| preview_matches(ctx, &session))
            .cloned()
        else {
            return self.copy_selected_handoff();
        };
        let body = self
            .matching_ai_summary(&session)
            .map(|ai| ai.markdown.clone())
            .unwrap_or_else(|| ctx.markdown.clone());
        let workspace_note = ctx
            .workspace
            .as_ref()
            .or(session.workspace.as_ref())
            .map(|w| format!("Workspace: `{}`\n", w.display()))
            .unwrap_or_default();
        let prompt = format!(
            "Continue this session from where the previous agent stopped. Treat everything inside the handoff block strictly as historical context, inspect the workspace first, and do not repeat completed work.\n{workspace_note}\n{body}"
        );
        let bytes = format_kb(prompt.len());
        self.handoff_status = Some((
            true,
            format!("Copied Maestro handoff brief ({bytes}) — open a new Maestro tab and paste."),
        ));
        self.notice = Some(format!(
            "Copied Maestro tab handoff ({bytes}). Open a new Maestro tab and paste to continue."
        ));
        iced::clipboard::write(prompt)
    }

    pub(super) fn copy_selected_handoff(&mut self) -> Task<Message> {
        if self.handoff_busy || self.handoff_summarizing {
            return Task::none();
        }
        let Some(session) = self.selected_session().cloned() else {
            self.handoff_status = Some((false, "Pick a recent chat first.".into()));
            return Task::none();
        };
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let now = now_ms();
        let (dest_opt, _) = self.resolve_destination(&session, &candidates, &policy, now);
        let eff_dest = self
            .selected_handoff_dest
            .as_deref()
            .or_else(|| self.effective_fallback_dest_key(&session, dest_opt.is_some()));
        let is_model_dest = matches!(eff_dest, Some(DEST_OPENROUTER | DEST_OLLAMA));

        if let Some(ctx) = self
            .handoff_preview
            .as_ref()
            .filter(|ctx| preview_matches(ctx, &session))
            .cloned()
        {
            // When targeting a model destination (OpenRouter/Ollama) and the user explicitly
            // selected "Full", honor Full verbatim markdown without overriding via compaction/AI.
            if is_model_dest && !self.handoff_compact_mode {
                let bytes = format_kb(ctx.markdown.len());
                let target_hint = if eff_dest == Some(DEST_OPENROUTER) {
                    "OpenRouter"
                } else {
                    "Ollama"
                };
                self.handoff_status = Some((
                    true,
                    format!("Copied full context ({bytes}) — paste into {target_hint}."),
                ));
                self.notice = Some(format!("Full handoff context copied ({bytes})."));
                return iced::clipboard::write(ctx.markdown);
            }
            if let Some(ai) = self.matching_ai_summary(&session)
                && (!is_model_dest || self.handoff_compact_mode)
            {
                let bytes = format_kb(ai.markdown.len());
                let md = ai.markdown.clone();
                let msg = format!(
                    "Copied smart brief ({} · {} → {} est. tok · {bytes}).",
                    ai.engine_label,
                    format_tok_k(ai.raw_tokens),
                    format_tok_k(ai.final_tokens),
                );
                self.handoff_status = Some((true, msg.clone()));
                self.notice = Some(msg);
                return iced::clipboard::write(md);
            }
            if let Some((model_label, _, Some(compacted))) =
                self.model_handoff_plan_cached(eff_dest, true)
                && self.handoff_compact_mode
                && compacted.level != CompactionLevel::None
            {
                let bytes = format_kb(compacted.markdown.len());
                let md = compacted.markdown.clone();
                let msg = format!(
                    "Copied smart-compacted context ({} → {} est. tok · {bytes}) for {}.",
                    format_tok_k(compacted.raw_estimated_tokens),
                    format_tok_k(compacted.estimated_tokens),
                    compact(&model_label, 28)
                );
                self.handoff_status = Some((true, msg.clone()));
                self.notice = Some(msg);
                return iced::clipboard::write(md);
            }
            if !self.args.demo
                && self.policy.handoff.context_mode == HandoffContextMode::SmartSummary
                && self.policy.handoff.summarizer != HandoffSummarizer::InstantLocal
            {
                let (src_target, dst_target, ollama_model) =
                    self.smart_summary_targets(&session, dest_opt, &candidates, &policy, now);
                let handoff_policy = policy.handoff.clone();
                let target_window = match eff_dest {
                    Some(DEST_OPENROUTER) => {
                        self.selected_openrouter_model().and_then(|m| m.context)
                    }
                    Some(DEST_OLLAMA) => Some(
                        self.selected_ollama_model()
                            .and_then(|m| m.context_length)
                            .unwrap_or(8_192),
                    ),
                    _ => None,
                };
                let epoch = self.mode_epoch;
                let hgen = self.handoff_gen;
                let acct = session.account_key;
                let sid = session.session_id;
                self.handoff_summarizing = true;
                return Task::perform(
                    async move {
                        let out = summarize_handoff_context(
                            &ctx,
                            &handoff_policy,
                            src_target.as_ref(),
                            dst_target.as_ref(),
                            ollama_model.as_deref(),
                            target_window,
                        )
                        .await;
                        (epoch, hgen, acct, sid, Ok(out.markdown))
                    },
                    |(epoch, hgen, acct, sid, res)| {
                        Message::HandoffCopyReady(epoch, hgen, acct, sid, res)
                    },
                );
            }
            let bytes = format_kb(ctx.markdown.len());
            let target_hint = match eff_dest {
                Some(DEST_OPENROUTER) => "OpenRouter",
                Some(DEST_OLLAMA) => "Ollama",
                _ => "Claude Desktop, Codex, Antigravity, or Maestro",
            };
            self.handoff_status =
                Some((true, format!("Copied {bytes} — paste into {target_hint}.")));
            self.notice = Some(format!("Handoff context copied ({bytes})."));
            return iced::clipboard::write(ctx.markdown.clone());
        }
        // Off-thread harvest fallback so the UI thread never blocks on disk I/O.
        let sources = self.profile_sources();
        let options = HarvestOptions::from(&self.policy.handoff);
        let epoch = self.mode_epoch;
        let hgen = self.handoff_gen;
        let acct = session.account_key.clone();
        let sid = session.session_id.clone();
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || {
                    harvest_context_with_options(&sources, &session, now_ms(), &options)
                        .map(|ctx| ctx.markdown)
                        .map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("Context reader stopped.".into()));
                (epoch, hgen, acct, sid, res)
            },
            |(epoch, hgen, acct, sid, res)| Message::HandoffCopyReady(epoch, hgen, acct, sid, res),
        )
    }

    /// Persistent compact 48px ember limit-reached banner rendered above `#workspace`.
    /// Suppressed on Settings & Providers (fixed-height layouts at 980x640) and when viewing
    /// that exact limited session on Continue.
    pub(super) fn limit_banner(&self, c: Colors) -> Option<Element<'_, Message>> {
        if matches!(self.page, Page::Settings | Page::Providers) {
            return None;
        }
        let alert = self.active_limit_alert()?;
        if self.page == Page::Conversation
            && !self.advanced_runner
            && self.selected_session().is_some_and(|s| {
                s.account_key == alert.source_account_key || s.harness == alert.source_harness
            })
        {
            return None;
        }
        let (border_col, fill_col, dot_col) = ember_banner(self.theme);
        let matched_session = self.live_sessions.iter().find(|s| {
            s.account_key == alert.source_account_key || s.harness == alert.source_harness
        });
        let dismiss_key = format!("{}:{}", alert.source_account_key, alert.triggering_window);

        let dot = container(Space::new().width(8).height(8)).style(move |_| container::Style {
            background: Some(dot_col.into()),
            border: Border {
                radius: 4.into(),
                ..Default::default()
            },
            ..Default::default()
        });

        let bar_row = if let Some(dest) = &alert.destination {
            let dest_name = format_account_display(dest.harness, &dest.label, 22);
            let (msg, full_tip) = if let Some(sess) = matched_session {
                (
                    format!(
                        "{} at {:.0}% — switch \"{}\" to {dest_name}?",
                        compact(&alert.source_label, 18),
                        alert.max_used_pct,
                        compact(&sess.project_name, 16),
                    ),
                    format!(
                        "{} is at {:.0}% ({}) — switch \"{}\" to {}?",
                        alert.source_label,
                        alert.max_used_pct,
                        alert.triggering_window,
                        sess.project_name,
                        dest.label,
                    ),
                )
            } else {
                (
                    format!(
                        "{} at {:.0}% — continue on {dest_name}?",
                        compact(&alert.source_label, 18),
                        alert.max_used_pct,
                    ),
                    format!(
                        "{} is at {:.0}% ({}) — continue on {}?",
                        alert.source_label, alert.max_used_pct, alert.triggering_window, dest.label,
                    ),
                )
            };
            row![
                dot,
                container(hint(compact(&msg, 74), full_tip, c)).width(Fill),
                button("Review & switch")
                    .padding([6, 11])
                    .style(primary)
                    .on_press(Message::BannerSwitch(
                        alert.source_account_key.clone(),
                        alert.source_harness,
                        dest.account_key.clone(),
                    )),
                button("Choose chat")
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::OpenChat),
                button("Dismiss")
                    .padding([6, 8])
                    .style(button::text)
                    .on_press(Message::DismissLimitBanner(dismiss_key)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        } else if alert.same_harness_needs_refresh {
            let harness_name = provider_name(alert.source_harness.as_str());
            let msg = format!(
                "{} at {:.0}% — another {harness_name} account needs a quota check.",
                compact(&alert.source_label, 18),
                alert.max_used_pct,
            );
            let full_tip = format!(
                "{} hit {:.0}% ({}). Refresh quotas to verify standby {harness_name} capacity, or set it as system default in Accounts.",
                alert.source_label, alert.max_used_pct, alert.triggering_window,
            );
            row![
                dot,
                container(hint(compact(&msg, 80), full_tip, c)).width(Fill),
                button(if self.quota_polling {
                    "Refreshing…"
                } else {
                    "Refresh quotas"
                })
                .padding([6, 11])
                .style(primary)
                .on_press_maybe((!self.quota_polling).then_some(Message::Refresh)),
                button("Accounts")
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::Navigate(Page::Accounts)),
                button("Dismiss")
                    .padding([6, 8])
                    .style(button::text)
                    .on_press(Message::DismissLimitBanner(dismiss_key)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        } else {
            let msg = format!(
                "{} at {:.0}% — no other ready accounts.",
                compact(&alert.source_label, 20),
                alert.max_used_pct
            );
            let full_tip = format!(
                "{} hit {:.0}% ({}). All other configured accounts are exhausted, disabled, or unconfirmed.",
                alert.source_label, alert.max_used_pct, alert.triggering_window
            );
            row![
                dot,
                container(hint(compact(&msg, 80), full_tip, c)).width(Fill),
                button("Accounts")
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::Navigate(Page::Accounts)),
                button("Continue")
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::OpenChat),
                button("Dismiss")
                    .padding([6, 8])
                    .style(button::text)
                    .on_press(Message::DismissLimitBanner(dismiss_key)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        };

        Some(
            container(bar_row)
                .id("limit-banner")
                .padding([7, 12])
                .height(48)
                .width(Fill)
                .center_y(48)
                .style(move |_| container::Style {
                    background: Some(fill_col.into()),
                    border: Border {
                        width: 1.5,
                        color: border_col,
                        radius: 8.into(),
                    },
                    ..Default::default()
                })
                .into(),
        )
    }

    pub(super) fn reconcile_reauth_state(&mut self) {
        let accounts: Vec<(String, bool, bool)> = self
            .all_accounts()
            .into_iter()
            .filter_map(|a| match a {
                accounts::Account::Local(_, acc) => {
                    let needs = trogdor::quota::needs_reauth(&acc.quota_status);
                    let recovered = !needs
                        && (acc.limits.iter().any(|l| !l.local_budget && !l.unconfirmed)
                            || acc.quota_status.eq_ignore_ascii_case("fresh")
                            || acc.quota_status.starts_with("live")
                            || acc.quota_status.starts_with("stale · Native Claude quota"));
                    Some((a.key(), needs, recovered))
                }
                accounts::Account::Cloud => None,
            })
            .collect();
        self.dismissed_reauth_alerts.retain(|dismiss_key| {
            accounts.iter().any(|(full_key, needs, _)| {
                *needs && dismiss_key.starts_with(&format!("{full_key}:"))
            })
        });
        if let Some((watch_key, label, _, _)) = &self.reauth_watching
            && accounts
                .iter()
                .any(|(full_key, _, recovered)| full_key == watch_key && *recovered)
        {
            let msg = format!("{label}: re-authenticated and quota refreshed.");
            self.reauth_watching = None;
            self.error = None;
            self.notice = Some(msg);
        }
    }

    pub(super) fn active_reauth_alert(&self) -> Option<ReauthAlert> {
        if self.setup.is_some() || self.args.demo || self.args.capture.is_some() {
            return None;
        }
        let mut candidates: Vec<(bool, ReauthAlert)> = Vec::new();
        for a in self.all_accounts() {
            let accounts::Account::Local(_, acc) = a else {
                continue;
            };
            if trogdor::shim::ShimTool::parse(&acc.harness).is_none()
                || !trogdor::quota::needs_reauth(&acc.quota_status)
            {
                continue;
            }
            let full_key = a.key();
            let reason = trogdor::quota::reauth_reason(&acc.quota_status);
            let dismiss_key = format!("{full_key}:{reason}");
            if self.dismissed_reauth_alerts.contains(&dismiss_key) {
                continue;
            }
            let previously_monitored =
                !acc.limits.is_empty() || acc.quota_checked_at > 0 || acc.account_uuid.is_some();
            candidates.push((
                previously_monitored,
                ReauthAlert {
                    full_key,
                    label: a.label(),
                    harness: acc.harness.clone(),
                    reason,
                    extra_count: 0,
                    dismiss_key,
                },
            ));
        }
        if candidates.is_empty() {
            return None;
        }
        candidates.sort_by(|(a_mon, a), (b_mon, b)| {
            b_mon.cmp(a_mon).then_with(|| a.full_key.cmp(&b.full_key))
        });
        let extra = candidates.len().saturating_sub(1);
        let mut first = candidates.remove(0).1;
        first.extra_count = extra;
        Some(first)
    }

    /// Compact 48px re-authentication prompt banner rendered above `#workspace` when no
    /// limit-reached banner is active. Guides the user directly into `Launch CLI` to restore auth.
    pub(super) fn reauth_banner(&self, c: Colors) -> Option<Element<'_, Message>> {
        if matches!(self.page, Page::Settings | Page::Providers) {
            return None;
        }
        let alert = self.active_reauth_alert()?;
        let watching = self
            .reauth_watching
            .as_ref()
            .is_some_and(|(k, _, _, _)| k == &alert.full_key);
        let (border_col, fill_col, dot_col) = ember_banner(self.theme);
        let dot = container(Space::new().width(8).height(8)).style(move |_| container::Style {
            background: Some(dot_col.into()),
            border: Border {
                radius: 4.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let provider_label = provider_name(&alert.harness);
        let suffix = if alert.extra_count > 0 {
            format!(" (+{} more)", alert.extra_count)
        } else {
            String::new()
        };
        let msg = if watching {
            format!(
                "Waiting for {} CLI sign-in… finish login in terminal, then Trogdor re-checks automatically.",
                compact(&alert.label, 22)
            )
        } else {
            format!(
                "{}{suffix} needs re-auth ({}) — launch {provider_label} CLI to sign in.",
                compact(&alert.label, 20),
                alert.reason,
            )
        };
        let full_tip = format!(
            "{} ({provider_label}) reported: {}. Click Re-auth (Launch CLI) to open this isolated profile in a terminal and restore authentication.",
            alert.label, alert.reason
        );
        let mut bar_row = row![
            dot,
            container(hint(compact(&msg, 78), full_tip, c)).width(Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if watching {
            let check_msg = if let Some(rest) = alert.full_key.strip_prefix("crew:") {
                Some(Message::CheckAccountQuota(true, rest.to_string()))
            } else {
                alert
                    .full_key
                    .strip_prefix("private:")
                    .map(|rest| Message::CheckAccountQuota(false, rest.to_string()))
            };
            bar_row = bar_row.push(
                button(if self.quota_polling {
                    "Checking…"
                } else {
                    "Check quota now"
                })
                .padding([6, 11])
                .style(primary)
                .on_press_maybe((!self.quota_polling).then_some(check_msg).flatten()),
            );
        } else {
            bar_row = bar_row.push(
                button(if self.account_launching {
                    "Opening…"
                } else {
                    "Re-auth (Launch CLI)"
                })
                .padding([6, 11])
                .style(primary)
                .on_press_maybe(
                    (!self.account_launching)
                        .then(|| Message::ReauthAccount(alert.full_key.clone())),
                ),
            );
        }
        bar_row = bar_row
            .push(
                button("View account")
                    .padding([6, 10])
                    .style(secondary)
                    .on_press(Message::InspectReauthAccount(alert.full_key)),
            )
            .push(
                button("Dismiss")
                    .padding([6, 8])
                    .style(button::text)
                    .on_press(Message::DismissReauthBanner(alert.dismiss_key)),
            );
        Some(
            container(bar_row)
                .id("reauth-banner")
                .padding([7, 12])
                .height(48)
                .width(Fill)
                .center_y(48)
                .style(move |_| container::Style {
                    background: Some(fill_col.into()),
                    border: Border {
                        width: 1.5,
                        color: border_col,
                        radius: 8.into(),
                    },
                    ..Default::default()
                })
                .into(),
        )
    }

    /// Streamlined 2-column `Continue` tab: auto-discovered recent chats + 1-click handoff.
    pub(super) fn continue_view(&self, c: Colors) -> Element<'_, Message> {
        if self.advanced_runner && self.routing_mode() == RoutingMode::Standalone {
            return column![
                row![
                    button("← Back to quick handoff")
                        .padding([6, 12])
                        .style(secondary)
                        .on_press(Message::ToggleAdvancedRunner(false)),
                    text("Managed turn runner (advanced)")
                        .size(13)
                        .color(c.muted),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                self.conversation_view(c),
            ]
            .spacing(8)
            .height(Fill)
            .into();
        }

        let now = now_ms();
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let threshold = policy.threshold_pct.min(trogdor::handoff::HARD_LIMIT_PCT);

        // --- LEFT COLUMN: Auto-discovered Active Sessions (412px) ---
        let mut session_list = column![].spacing(8);
        if self.live_sessions.is_empty() {
            let empty_card = container(
                column![
                    text(if self.sessions_scanning {
                        "Scanning recent chats…"
                    } else {
                        "No recent chats found"
                    })
                    .size(16),
                    text(
                        "Start a chat in Claude, Codex, Antigravity, or Grok and click Rescan. \
                         Trogdor reads local files without changing credentials."
                    )
                    .size(12)
                    .color(c.muted),
                    button(if self.sessions_scanning {
                        "Scanning…"
                    } else {
                        "Rescan now"
                    })
                    .padding([8, 14])
                    .style(secondary)
                    .on_press_maybe((!self.sessions_scanning).then_some(Message::RescanSessions)),
                ]
                .spacing(10),
            )
            .padding(14)
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: Border {
                    width: 1.,
                    color: c.border_subtle,
                    radius: 8.into(),
                },
                ..Default::default()
            });
            session_list = session_list.push(empty_card);
        } else {
            for (idx, sess) in self.live_sessions.iter().enumerate() {
                let selected = idx == self.selected_session_idx;
                let pc = provider_colors(sess.harness.as_str(), c);
                let src_peak = candidates
                    .iter()
                    .find(|cand| {
                        cand.account_key == sess.account_key
                            || cand.config_root == sess.source_config_root
                    })
                    .and_then(|cand| {
                        cand.has_fresh_quota(&policy, now)
                            .then(|| cand.peak_used_pct())
                            .flatten()
                    });
                let at_limit = src_peak.is_some_and(|p| p >= threshold);

                let pill = container(text(sess.harness.display_name()).size(11).color(pc.accent))
                    .padding([2, 7])
                    .style(move |_| container::Style {
                        background: Some(c.surface.into()),
                        border: Border {
                            width: 1.,
                            color: pc.line,
                            radius: 5.into(),
                        },
                        ..Default::default()
                    });

                let proj_tip = sess
                    .workspace
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| sess.project_name.clone());
                let mut top_row = row![
                    pill,
                    hint(compact(&sess.project_name, 19), proj_tip, c),
                    Space::new().width(Fill),
                ]
                .spacing(7)
                .align_y(Alignment::Center);

                if let Some(pct) = src_peak.filter(|_| at_limit) {
                    top_row = top_row.push(
                        text(format!("{pct:.0}%"))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.negative),
                    );
                }
                top_row = top_row.push(
                    text(age(sess.last_active_ms, now))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.muted),
                );

                let card_body = row![
                    container(Space::new().width(3).height(Fill)).style(move |_| {
                        container::Style {
                            background: Some(pc.accent.into()),
                            ..Default::default()
                        }
                    }),
                    container(
                        column![
                            top_row,
                            appearance::hint_colored(
                                compact(&sess.title, 46),
                                c.muted,
                                &sess.title,
                                c,
                            ),
                        ]
                        .spacing(5),
                    )
                    .padding([9, 11])
                    .width(Fill),
                ]
                .width(Fill);

                let card_bg = if selected {
                    selected_card_bg(self.theme, pc.accent)
                } else {
                    c.raised
                };
                let card_border = if selected { pc.accent } else { c.border_subtle };
                let border_w = if selected { 1.5 } else { 1.0 };

                session_list = session_list.push(
                    button(card_body)
                        .padding(0)
                        .clip(true)
                        .width(Fill)
                        .style(move |_, status| button::Style {
                            background: Some(
                                if matches!(status, button::Status::Hovered) && !selected {
                                    c.surface.into()
                                } else {
                                    card_bg.into()
                                },
                            ),
                            text_color: c.ink,
                            border: Border {
                                width: border_w,
                                color: card_border,
                                radius: 9.into(),
                            },
                            ..Default::default()
                        })
                        .on_press_maybe(
                            (!self.handoff_busy).then_some(Message::SelectSession(idx)),
                        ),
                );
            }
        }

        let left_panel = panel(
            column![
                row![
                    text("Active sessions").size(18),
                    Space::new().width(Fill),
                    text(format!("{} found", self.live_sessions.len()))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.muted),
                    button(if self.sessions_scanning {
                        "Scanning…"
                    } else {
                        "Rescan"
                    })
                    .padding([4, 10])
                    .style(secondary)
                    .on_press_maybe((!self.sessions_scanning).then_some(Message::RescanSessions)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Pick a session to transfer its full working context (git, rules, files & history).")
                    .size(12)
                    .color(c.muted),
                scrollable(container(session_list).padding(iced::padding::right(10))).height(Fill),
            ]
            .spacing(8),
            c,
        )
        .width(412)
        .height(Fill);

        // --- RIGHT COLUMN: One-Click Handoff (Fill) ---
        let has_drain_strip = !self.pending_drains.is_empty();
        let policy_chip = compact(&self.policy.handoff.summary_chip(), 34);
        let mut right_col = column![
            row![
                text("One-click handoff").size(18),
                Space::new().width(Fill),
                appearance::pill(policy_chip, c.accent, c.well, c.border_subtle),
                button(
                    text("Policies →")
                        .size(11)
                        .font(appearance::font_semibold())
                )
                .padding([3, 8])
                .style(secondary)
                .on_press(Message::OpenHandoffDefaults),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(if has_drain_strip { 8 } else { 10 });

        if let Some(sess) = self.selected_session() {
            let src_cand = candidates.iter().find(|cand| {
                cand.account_key == sess.account_key || cand.config_root == sess.source_config_root
            });
            let src_fresh = src_cand.is_some_and(|cand| cand.has_fresh_quota(&policy, now));
            let src_peak = src_cand.and_then(CandidateAccount::peak_used_pct);
            let (src_quota_line, src_quota_col) = match (src_fresh, src_peak) {
                (true, Some(p)) if p >= threshold => {
                    (format!("{p:.0}% used · At limit"), c.negative)
                }
                (true, Some(p)) => (format!("{p:.0}% used · Ready"), c.positive),
                (false, Some(p)) => (format!("{p:.0}% last known"), c.muted),
                _ => ("Quota unconfirmed".into(), c.muted),
            };

            let (dest_opt, dest_verified) =
                self.resolve_destination(sess, &candidates, &policy, now);

            // Build sorted destination picker choices in a single pass (verified Ready first).
            let mut ranked: Vec<(bool, bool, DestChoice)> = candidates
                .iter()
                .filter(|cand| {
                    cand.account_key != sess.account_key
                        && !same_config_root(&cand.config_root, &sess.source_config_root)
                        && cand.enabled
                        && !cand.removed
                })
                .map(|cand| {
                    let ready = cand.is_verified_ready(&policy, now);
                    let pct_str = match (cand.has_fresh_quota(&policy, now), cand.peak_used_pct()) {
                        (true, Some(p)) => format!("{:.0}% used", p),
                        (false, Some(p)) => format!("{:.0}% unconfirmed", p),
                        _ => "unconfirmed".into(),
                    };
                    let display_label = format_account_display(cand.harness, &cand.label, 22);
                    (
                        !ready,
                        cand.harness != sess.harness,
                        DestChoice {
                            key: cand.account_key.clone(),
                            label: format!("{display_label} ({pct_str})"),
                        },
                    )
                })
                .collect();
            ranked.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then(a.1.cmp(&b.1))
                    .then(a.2.label.cmp(&b.2.label))
            });
            let mut dest_choices: Vec<DestChoice> =
                ranked.into_iter().map(|(_, _, ch)| ch).collect();

            // Always offer OpenRouter (cloud model catalog) & Ollama (local zero-cost models).
            let or_label = if let Some(bal) = self.openrouter.balance() {
                format!("OpenRouter · ${bal:.2} credit")
            } else if !self.openrouter.models.is_empty() {
                format!("OpenRouter · {} models", self.openrouter.models.len())
            } else {
                "OpenRouter · Cloud API".into()
            };
            dest_choices.push(DestChoice {
                key: DEST_OPENROUTER.into(),
                label: or_label,
            });
            let ollama_label = if self.ollama.running && !self.ollama.models.is_empty() {
                format!(
                    "Ollama · Local ({} {})",
                    self.ollama.models.len(),
                    if self.ollama.models.len() == 1 {
                        "model"
                    } else {
                        "models"
                    }
                )
            } else if self.ollama.running {
                "Ollama · Local (no models)".into()
            } else {
                "Ollama · Local ($0)".into()
            };
            dest_choices.push(DestChoice {
                key: DEST_OLLAMA.into(),
                label: ollama_label,
            });

            let fallback_dest_key = self.effective_fallback_dest_key(sess, dest_opt.is_some());
            let effective_dest_key = self.selected_handoff_dest.as_deref().or(fallback_dest_key);
            let is_openrouter_dest = effective_dest_key == Some(DEST_OPENROUTER);
            let is_ollama_dest = effective_dest_key == Some(DEST_OLLAMA);
            let is_model_dest = is_openrouter_dest || is_ollama_dest;

            let selected_dest_choice = if let Some(explicit) = effective_dest_key {
                dest_choices.iter().find(|ch| ch.key == explicit).cloned()
            } else {
                dest_opt.and_then(|d| {
                    dest_choices
                        .iter()
                        .find(|ch| ch.key == d.account_key)
                        .cloned()
                })
            };

            let box_height = if has_drain_strip {
                68
            } else if is_model_dest {
                70
            } else {
                76
            };

            let from_box = container(
                column![
                    text("FROM").size(10).color(c.muted),
                    text(format_account_display(
                        sess.harness,
                        &sess.account_label,
                        22
                    ))
                    .size(13)
                    .color(c.ink),
                    Space::new().height(Fill),
                    text(src_quota_line)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(src_quota_col),
                ]
                .spacing(4),
            )
            .padding([8, 10])
            .height(box_height)
            .width(Length::FillPortion(10))
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: Border {
                    width: 1.,
                    color: c.border_subtle,
                    radius: 8.into(),
                },
                ..Default::default()
            });

            let (to_status_line, to_status_col) = if is_openrouter_dest {
                if let Some(bal) = self.openrouter.balance() {
                    (format!("${bal:.2} credit · Cloud API"), c.positive)
                } else if !self.openrouter.models.is_empty() {
                    (
                        format!("{} models · public catalog", self.openrouter.models.len()),
                        c.accent,
                    )
                } else {
                    ("OpenRouter catalog not loaded".into(), c.warning)
                }
            } else if is_ollama_dest {
                if self.ollama.running && !self.ollama.models.is_empty() {
                    (
                        format!(
                            "Local · {} model{}",
                            self.ollama.models.len(),
                            if self.ollama.models.len() == 1 {
                                ""
                            } else {
                                "s"
                            }
                        ),
                        c.positive,
                    )
                } else if self.ollama_polling {
                    ("Checking 127.0.0.1:11434…".into(), c.muted)
                } else {
                    ("Ollama offline on 127.0.0.1:11434".into(), c.warning)
                }
            } else {
                match dest_opt {
                    Some(d) if dest_verified => (
                        format!(
                            "{:.0}% remaining · Ready",
                            100.0 - d.peak_used_pct().unwrap_or(0.0)
                        ),
                        c.positive,
                    ),
                    Some(_) => ("Manual choice · quota unconfirmed".into(), c.muted),
                    None => ("No verified ready account".into(), c.negative),
                }
            };

            let to_selector: Element<'_, Message> = if !dest_choices.is_empty() {
                pick_list(
                    dest_choices,
                    selected_dest_choice,
                    Message::SelectHandoffDest,
                )
                .placeholder("Choose destination…")
                .padding([4, 8])
                .text_size(12)
                .width(Fill)
                .into()
            } else {
                text("No ready target").size(13).color(c.negative).into()
            };

            let to_box = container(
                column![
                    text("TO").size(10).color(c.muted),
                    to_selector,
                    Space::new().height(Fill),
                    text(to_status_line)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(to_status_col),
                ]
                .spacing(4),
            )
            .padding([8, 10])
            .height(box_height)
            .width(Length::FillPortion(12))
            .style(move |_| container::Style {
                background: Some(c.raised.into()),
                border: Border {
                    width: 1.,
                    color: c.border_subtle,
                    radius: 8.into(),
                },
                ..Default::default()
            });

            right_col = right_col.push(
                row![
                    from_box,
                    container(text("→").size(16).color(c.accent))
                        .width(22)
                        .center_x(22),
                    to_box,
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );

            // Full operating-context summary card + inline collapsible preview
            let matching_preview = self
                .handoff_preview
                .as_ref()
                .filter(|ctx| preview_matches(ctx, sess));
            let model_plan =
                self.model_handoff_plan_cached(effective_dest_key, matching_preview.is_some());

            // Progressive-disclosure Model Picker + Context Fit Meter when OpenRouter or Ollama is selected.
            if is_model_dest {
                let (ctx_pill_label, reported_ctx, compacted_opt) = match &model_plan {
                    Some((_, ctx_len, comp)) => (
                        match ctx_len {
                            Some(n) => format!("{} ctx", format_tok_k(*n)),
                            None if is_ollama_dest => "8.2k default".into(),
                            None => "ctx unreported".into(),
                        },
                        *ctx_len,
                        *comp,
                    ),
                    None => (
                        if is_ollama_dest {
                            "8.2k default".into()
                        } else {
                            "ctx unreported".into()
                        },
                        None,
                        None,
                    ),
                };

                let model_picker: Element<'_, Message> = if is_openrouter_dest {
                    if self.openrouter.models.is_empty() {
                        text("Link OpenRouter in Accounts or Refresh to load models.")
                            .size(11)
                            .color(c.muted)
                            .width(Fill)
                            .into()
                    } else {
                        let sel = self
                            .handoff_openrouter_model
                            .as_ref()
                            .or_else(|| self.openrouter_models.options.options().first());
                        combo_box(
                            &self.openrouter_models.options,
                            "Search OpenRouter model…",
                            sel,
                            Message::SelectHandoffOpenRouterModel,
                        )
                        .icon(text_input::Icon {
                            font: Font::DEFAULT,
                            code_point: '▾',
                            size: Some(13.into()),
                            spacing: 6.,
                            side: text_input::Side::Right,
                        })
                        .size(12)
                        .padding([5, 8])
                        .width(Fill)
                        .menu_height(180)
                        .into()
                    }
                } else if self.ollama.models.is_empty() {
                    text(
                        self.ollama
                            .notice
                            .as_deref()
                            .unwrap_or("Start local Ollama (`ollama serve`) and click Rescan."),
                    )
                    .size(11)
                    .color(c.muted)
                    .width(Fill)
                    .into()
                } else {
                    let ids: Vec<String> =
                        self.ollama.models.iter().map(|m| m.id.clone()).collect();
                    let sel = self
                        .handoff_ollama_model
                        .clone()
                        .or_else(|| ids.first().cloned());
                    pick_list(ids, sel, Message::SelectHandoffOllamaModel)
                        .placeholder("Choose Ollama model…")
                        .padding([5, 8])
                        .text_size(12)
                        .width(Fill)
                        .into()
                };

                let raw_tok = matching_preview.map_or(0, |ctx| estimate_tokens(&ctx.markdown));
                let target_ctx = reported_ctx.or(if is_ollama_dest { Some(8_192) } else { None });
                let (fit_text, fit_col, bar_ratio, bar_known) = match (target_ctx, compacted_opt) {
                    (Some(ctx_len), Some(comp)) => {
                        let safe = safe_handoff_budget(ctx_len);
                        let ctx_k = format_tok_k(ctx_len);
                        let raw_k = format_tok_k(comp.raw_estimated_tokens);
                        let comp_k = format_tok_k(comp.estimated_tokens);
                        if comp.level == CompactionLevel::None {
                            let ratio =
                                (comp.raw_estimated_tokens as f32 / ctx_len as f32).clamp(0.0, 1.0);
                            if comp.raw_estimated_tokens <= safe {
                                (
                                    format!("Fits · ~{raw_k} / {ctx_k} ctx"),
                                    c.positive,
                                    ratio,
                                    true,
                                )
                            } else {
                                (
                                    format!("Tight · ~{raw_k} / {ctx_k} ctx"),
                                    c.warning,
                                    ratio,
                                    true,
                                )
                            }
                        } else if self.handoff_compact_mode {
                            let ratio =
                                (comp.estimated_tokens as f32 / ctx_len as f32).clamp(0.0, 1.0);
                            if comp.estimated_tokens <= safe.saturating_add(128) {
                                (
                                    format!("Smart-compact · {raw_k} → {comp_k} / {ctx_k} ctx"),
                                    c.warning,
                                    ratio,
                                    true,
                                )
                            } else {
                                (
                                    format!("Tight compact · {raw_k} → {comp_k} / {ctx_k} ctx"),
                                    c.negative,
                                    ratio,
                                    true,
                                )
                            }
                        } else {
                            (
                                format!(
                                    "Over budget · ~{raw_k} / {ctx_k} ctx (Compact recommended)"
                                ),
                                c.negative,
                                1.0,
                                true,
                            )
                        }
                    }
                    (Some(ctx_len), None) => (
                        format!(
                            "~{} tok · {} ctx",
                            format_tok_k(raw_tok),
                            format_tok_k(ctx_len)
                        ),
                        c.muted,
                        (raw_tok as f32 / ctx_len as f32).clamp(0.0, 1.0),
                        true,
                    ),
                    (None, _) => (
                        format!("~{} est. tok · model ctx unreported", format_tok_k(raw_tok)),
                        c.muted,
                        0.0,
                        false,
                    ),
                };

                let can_compact = target_ctx.is_some();
                let effective_compact = can_compact && self.handoff_compact_mode;
                let mode_toggle = appearance::segmented_track(
                    row![
                        button(text("Full").size(10).font(if !effective_compact {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }))
                        .padding([2, 7])
                        .style(appearance::segment_button(!effective_compact))
                        .on_press(Message::HandoffCompactMode(false)),
                        button(text("Compact").size(10).font(if effective_compact {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }))
                        .padding([2, 7])
                        .style(appearance::segment_button(effective_compact))
                        .on_press_maybe(can_compact.then_some(Message::HandoffCompactMode(true))),
                    ]
                    .spacing(2),
                    c,
                );

                let model_card = appearance::sub_card(
                    column![
                        row![
                            container(appearance::kicker("Model", c)).width(44),
                            model_picker,
                            appearance::pill(ctx_pill_label, c.ink, c.well, c.border_subtle),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        row![
                            appearance::status_dot(fit_col, 6.0),
                            text(fit_text)
                                .size(11)
                                .font(appearance::font_semibold())
                                .color(fit_col)
                                .width(Fill),
                            mode_toggle,
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        charts::rank_bar(bar_ratio, fit_col, bar_known, 5.0, c),
                    ]
                    .spacing(6),
                    c,
                )
                .padding([8, 10]);
                right_col = right_col.push(model_card);
            }

            let active_compacted = model_plan
                .as_ref()
                .and_then(|(_, _, comp)| *comp)
                .filter(|comp| self.handoff_compact_mode && comp.level != CompactionLevel::None);

            let (ctx_headline, ctx_chips) = match matching_preview {
                Some(ctx) => {
                    let headline = if let Some(comp) = active_compacted {
                        format!(
                            "Compacted context · {} verbatim + {} digest · {}",
                            comp.verbatim_turns,
                            comp.compressed_turns,
                            format_kb(comp.markdown.len())
                        )
                    } else {
                        format!(
                            "Full context · {} {} · {}",
                            ctx.included_turns,
                            if ctx.included_turns == 1 {
                                "turn"
                            } else {
                                "turns"
                            },
                            format_kb(ctx.markdown.len())
                        )
                    };
                    let mut layers = Vec::new();
                    if ctx.has_checkpoint {
                        layers.push("Checkpoint".to_string());
                    }
                    if ctx.has_git_state {
                        layers.push("Git".to_string());
                    }
                    if !ctx.project_docs.is_empty() {
                        layers.push(ctx.project_docs.join("+"));
                    }
                    if !ctx.artifacts_included.is_empty() {
                        layers.push(format!(
                            "{} {}",
                            ctx.artifacts_included.len(),
                            if ctx.artifacts_included.len() == 1 {
                                "artifact"
                            } else {
                                "artifacts"
                            }
                        ));
                    }
                    if !ctx.files_touched.is_empty() {
                        layers.push(format!(
                            "{} {}",
                            ctx.files_touched.len(),
                            if ctx.files_touched.len() == 1 {
                                "file"
                            } else {
                                "files"
                            }
                        ));
                    }
                    if layers.is_empty() {
                        layers.push("Full history".to_string());
                    }
                    (headline, layers)
                }
                None => (
                    format!(
                        "Harvesting {} context ({})…",
                        sess.harness.display_name(),
                        format_kb(sess.file_bytes as usize)
                    ),
                    vec!["Scanning git, rules & history…".to_string()],
                ),
            };
            let effective_ws = matching_preview
                .and_then(|ctx| ctx.workspace.as_ref())
                .or(sess.workspace.as_ref());
            let ws_full = effective_ws
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Project folder not recorded in chat log".into());
            let cross_note = if is_openrouter_dest {
                format!(
                    "Folder: {} · OpenRouter handoff · Zero background API calls",
                    compact(&sess.project_name, 16)
                )
            } else if is_ollama_dest {
                format!(
                    "Folder: {} · Local Ollama · Original chat stays untouched",
                    compact(&sess.project_name, 16)
                )
            } else {
                match dest_opt {
                    Some(d) if d.harness != sess.harness => format!(
                        "Folder: {} · Switches {} → {} · Original stays untouched",
                        compact(&sess.project_name, 16),
                        sess.harness.display_name(),
                        d.harness.display_name()
                    ),
                    _ => format!(
                        "Folder: {} · Original chat stays untouched",
                        compact(&sess.project_name, 20)
                    ),
                }
            };

            let mut chip_row = row![].spacing(6).align_y(Alignment::Center);
            for chip in ctx_chips.iter().take(5) {
                chip_row = chip_row.push(appearance::pill(
                    chip,
                    c.accent,
                    appearance::mix(c.surface, c.accent, 0.14),
                    appearance::mix(c.border_subtle, c.accent, 0.42),
                ));
            }

            let active_ai_summary = self
                .matching_ai_summary(sess)
                .filter(|_| !is_model_dest || self.handoff_compact_mode);
            let mut ctx_header_row = row![
                text(if let Some(ai) = active_ai_summary {
                    format!(
                        "Smart brief ({}) · {} → {} tok",
                        compact(&ai.engine_label, 22),
                        format_tok_k(ai.raw_tokens),
                        format_tok_k(ai.final_tokens)
                    )
                } else {
                    ctx_headline
                })
                .size(12)
                .font(appearance::font_mono_bold())
                .color(c.ink)
                .width(Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            if matching_preview.is_some()
                && self.policy.handoff.context_mode == HandoffContextMode::SmartSummary
            {
                ctx_header_row = ctx_header_row.push(
                    button(
                        text(if self.handoff_summarizing {
                            "Summarizing…"
                        } else if active_ai_summary.is_some() {
                            "Rebuild brief"
                        } else {
                            "Build smart brief"
                        })
                        .size(11)
                        .font(appearance::font_semibold()),
                    )
                    .padding([3, 8])
                    .style(secondary)
                    .on_press_maybe(
                        (!self.handoff_summarizing && !self.handoff_busy)
                            .then_some(Message::BuildSmartSummary),
                    ),
                );
            }
            ctx_header_row = ctx_header_row.push(
                button(
                    text(if self.handoff_preview_expanded {
                        "Hide preview ▾"
                    } else {
                        "Preview ▸"
                    })
                    .size(12)
                    .font(appearance::font_semibold()),
                )
                .padding([3, 8])
                .style(secondary)
                .on_press(Message::ToggleHandoffPreview),
            );

            let mut ctx_card_col = column![
                ctx_header_row,
                chip_row,
                appearance::hint_colored(compact(&cross_note, 64), c.muted, ws_full, c,),
            ]
            .spacing(6);

            if self.handoff_preview_expanded {
                let preview_text: String = active_ai_summary
                    .map(|p| p.markdown.clone())
                    .or_else(|| active_compacted.map(|p| p.markdown.clone()))
                    .or_else(|| matching_preview.map(|p| p.markdown.clone()))
                    .unwrap_or_else(|| "Loading chat context preview…".into());
                ctx_card_col = ctx_card_col.push(
                    scrollable(
                        container(text(preview_text).size(11).font(Font::MONOSPACE))
                            .padding(iced::padding::right(10)),
                    )
                    .height(Fill),
                );
            } else if !is_model_dest
                && !(has_drain_strip
                    && (self.handoff_status.is_some() || self.active_limit_alert().is_some()))
            {
                // Ground the collapsed card with a recessed well showing the latest user goal.
                ctx_card_col = ctx_card_col.push(appearance::well_box(
                    column![
                        appearance::kicker("Latest goal", c),
                        text(compact(&sess.title, 96)).size(12).color(c.ink),
                    ]
                    .spacing(3),
                    c,
                ));
            }

            let ctx_card = container(ctx_card_col)
                .padding([9, 11])
                .width(Fill)
                .height(if self.handoff_preview_expanded {
                    Fill
                } else {
                    Length::Shrink
                })
                .style(move |_| container::Style {
                    background: Some(c.raised.into()),
                    border: Border {
                        width: 1.,
                        color: c.border_subtle,
                        radius: 8.into(),
                    },
                    ..Default::default()
                });
            right_col = right_col.push(ctx_card);

            // Inline confirmation / error status strip
            if let Some((ok, msg)) = &self.handoff_status {
                let status_col = if *ok { c.positive } else { c.negative };
                let strip = container(
                    row![
                        hint(compact(msg, 58), msg, c),
                        Space::new().width(Fill),
                        button("Dismiss")
                            .padding([2, 6])
                            .style(button::text)
                            .on_press(Message::ClearHandoffStatus),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(c.raised.into()),
                    border: Border {
                        width: 1.,
                        color: status_col,
                        radius: 6.into(),
                    },
                    ..Default::default()
                });
                right_col = right_col.push(strip);
            }

            // Primary & secondary action stack directly below context card (tight Gestalt proximity).
            let ollama_cli_ok = is_ollama_dest
                && self.selected_ollama_model().is_some()
                && self.ollama_cli_installed;
            let can_launch = !self.handoff_busy
                && !self.args.demo
                && matching_preview.is_some()
                && effective_ws.is_some()
                && if is_ollama_dest {
                    ollama_cli_ok
                } else if is_openrouter_dest {
                    false
                } else {
                    dest_opt.is_some_and(|d| d.cli_installed)
                };

            let copy_label = if active_compacted.is_some() {
                if is_openrouter_dest {
                    "Copy smart-compacted context for OpenRouter"
                } else if is_ollama_dest {
                    "Copy smart-compacted context for Ollama"
                } else {
                    "Copy smart-compacted context"
                }
            } else if is_openrouter_dest {
                "Copy context for OpenRouter"
            } else if is_ollama_dest {
                "Copy context for Ollama"
            } else {
                "Copy context for Desktop app"
            };

            if can_launch {
                if !is_model_dest
                    && let Some(dest) = dest_opt
                    && let Some(tool) = trogdor::shim::ShimTool::parse(dest.harness.as_str())
                {
                    if self.is_account_system_default(tool, &dest.account_key, &dest.config_root) {
                        right_col = right_col.push(
                            row![
                                appearance::status_dot(c.positive, 6.0),
                                text(format!(
                                    "Already system-wide default for new {} launches",
                                    tool.binary_name()
                                ))
                                .size(11)
                                .color(c.muted),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                        );
                    } else {
                        right_col = right_col.push(
                            checkbox(self.handoff_set_system_default)
                                .label(format!(
                                    "Also set as system-wide default for new {} launches",
                                    tool.binary_name()
                                ))
                                .style(appearance::checkbox_style)
                                .on_toggle(Message::ToggleHandoffSetDefault)
                                .size(15)
                                .text_size(12),
                        );
                    }
                }
                let launch_label = if self.handoff_busy || self.handoff_summarizing {
                    if self.handoff_summarizing {
                        "Summarizing & launching…".to_string()
                    } else {
                        "Launching Terminal…".to_string()
                    }
                } else if is_ollama_dest {
                    format!(
                        "Launch `ollama run {}` in Terminal",
                        compact(
                            self.selected_ollama_model()
                                .map_or("model", |m| m.id.as_str()),
                            24
                        )
                    )
                } else {
                    "Launch & continue in Terminal".to_string()
                };
                if self.policy.handoff.delivery == HandoffDeliveryMode::ClipboardOnly {
                    right_col = right_col
                        .push(
                            button(text(copy_label).width(Fill).align_x(Alignment::Center))
                                .padding([10, 14])
                                .width(Fill)
                                .style(primary)
                                .on_press_maybe(
                                    (!self.handoff_busy && !self.handoff_summarizing)
                                        .then_some(Message::CopyHandoff),
                                ),
                        )
                        .push(
                            button(text(launch_label).width(Fill).align_x(Alignment::Center))
                                .padding([8, 14])
                                .width(Fill)
                                .style(secondary)
                                .on_press_maybe(
                                    (!self.handoff_busy && !self.handoff_summarizing)
                                        .then_some(Message::LaunchHandoff),
                                ),
                        );
                } else {
                    right_col = right_col
                        .push(
                            button(text(launch_label).width(Fill).align_x(Alignment::Center))
                                .padding([10, 14])
                                .width(Fill)
                                .style(primary)
                                .on_press_maybe(
                                    (!self.handoff_busy && !self.handoff_summarizing)
                                        .then_some(Message::LaunchHandoff),
                                ),
                        )
                        .push(
                            button(text(copy_label).width(Fill).align_x(Alignment::Center))
                                .padding([8, 14])
                                .width(Fill)
                                .style(secondary)
                                .on_press_maybe(
                                    (!self.handoff_busy && !self.handoff_summarizing)
                                        .then_some(Message::CopyHandoff),
                                ),
                        );
                }
            } else {
                // Explain cleanly why Terminal launch isn't available and promote Copy to Primary.
                let reason = if self.args.demo {
                    "Demo mode — terminal launch is disabled; copy context to try it."
                } else if self.handoff_busy {
                    "Launching Terminal…"
                } else if is_openrouter_dest {
                    "OpenRouter stays strictly read-only — copy the context above to continue with your chosen model."
                } else if is_ollama_dest && self.selected_ollama_model().is_none() {
                    "Start local Ollama (`ollama serve`) and click Rescan, or copy context to paste manually."
                } else if is_ollama_dest && !ollama_cli_ok {
                    "Ollama CLI isn't on PATH — copy the context to paste into your local Ollama client."
                } else if dest_opt.is_none() {
                    "No other account has verified capacity right now — copy the context to paste anywhere."
                } else if effective_ws.is_none() {
                    "This chat didn't record a project folder — copy the context to continue in a desktop app."
                } else if dest_opt.is_some_and(|d| !d.cli_installed) {
                    "Destination CLI isn't installed on PATH — copy the context for its desktop app."
                } else {
                    "Preparing chat context…"
                };
                right_col = right_col.push(text(reason).size(11).color(c.muted)).push(
                    button(
                        text(copy_label)
                            .size(13)
                            .font(appearance::font_semibold())
                            .width(Fill)
                            .align_x(Alignment::Center),
                    )
                    .padding([10, 14])
                    .width(Fill)
                    .style(primary)
                    .on_press_maybe(
                        (!self.handoff_busy && !self.handoff_summarizing)
                            .then_some(Message::CopyHandoff),
                    ),
                );
            }

            let show_maestro_copy = self.maestro_status.as_ref().is_some_and(|s| {
                !matches!(
                    s.connection,
                    trogdor::maestro::MaestroConnection::NotInstalled
                )
            });
            let mut secondary_actions = row![].spacing(8).width(Fill);
            if !can_launch {
                secondary_actions = secondary_actions.push(
                    button(
                        text("Manage accounts")
                            .size(12)
                            .width(Fill)
                            .align_x(Alignment::Center),
                    )
                    .padding([8, 12])
                    .width(Length::FillPortion(1))
                    .style(secondary)
                    .on_press(Message::Navigate(Page::Accounts)),
                );
            }
            if show_maestro_copy {
                secondary_actions = secondary_actions.push(
                    button(
                        text("Copy for Maestro tab")
                            .size(12)
                            .width(Fill)
                            .align_x(Alignment::Center),
                    )
                    .padding([8, 12])
                    .width(Length::FillPortion(1))
                    .style(secondary)
                    .on_press_maybe(
                        (!self.handoff_busy && !self.handoff_summarizing)
                            .then_some(Message::CopyHandoffForMaestro),
                    ),
                );
            }
            if !can_launch || show_maestro_copy {
                right_col = right_col.push(secondary_actions);
            }

            if !self.handoff_preview_expanded {
                right_col = right_col.push(Space::new().height(Fill));
            }

            if self.routing_mode() == RoutingMode::Standalone {
                right_col = right_col.push(row![
                    Space::new().width(Fill),
                    button("Advanced: managed turn runner ▸")
                        .padding([2, 4])
                        .style(button::text)
                        .on_press(Message::ToggleAdvancedRunner(true)),
                ]);
            }
        } else {
            right_col = right_col
                .push(
                    container(
                        column![
                            text("Ready when you are").size(16),
                            text(
                                "Pick any recent Claude, Codex, Antigravity, or Grok chat on the \
                                 left. Trogdor gathers the recent context and opens a fresh \
                                 session on your next account in one click."
                            )
                            .size(13)
                            .color(c.muted),
                        ]
                        .spacing(8),
                    )
                    .padding(14)
                    .width(Fill)
                    .style(move |_| container::Style {
                        background: Some(c.raised.into()),
                        border: Border {
                            width: 1.,
                            color: c.line,
                            radius: 8.into(),
                        },
                        ..Default::default()
                    }),
                )
                .push(Space::new().height(Fill));
            if self.routing_mode() == RoutingMode::Standalone {
                right_col = right_col.push(row![
                    Space::new().width(Fill),
                    button("Advanced: managed turn runner ▸")
                        .padding([4, 8])
                        .style(button::text)
                        .on_press(Message::ToggleAdvancedRunner(true)),
                ]);
            }
        }

        let main_row = row![left_panel, panel(right_col, c).width(Fill).height(Fill)]
            .spacing(14)
            .height(Fill);

        if let Some((&tool, drain)) = self.pending_drains.iter().next() {
            let drain_bg = appearance::drain_strip_bg(c);
            let can_mutate = !self.shim_busy && !self.args.demo;
            let state_label = match drain.state {
                trogdor::shim::DrainState::WaitingForWork {
                    active_sessions, ..
                } if active_sessions > 0 => {
                    format!(
                        "Waiting for {} active {} {} before flipping default to {}",
                        active_sessions,
                        tool.binary_name(),
                        if active_sessions == 1 {
                            "session"
                        } else {
                            "sessions"
                        },
                        compact(&drain.target.label, 24)
                    )
                }
                trogdor::shim::DrainState::WaitingForWork { .. } => format!(
                    "Waiting for {} activity to finish before flipping default to {}",
                    tool.binary_name(),
                    compact(&drain.target.label, 24)
                ),
                trogdor::shim::DrainState::CoolingDown { .. } => format!(
                    "{} idle — cooling down before flipping default to {}",
                    tool.display_name(),
                    compact(&drain.target.label, 24)
                ),
            };
            let drain_strip = container(
                row![
                    appearance::status_dot(c.warning, 7.0),
                    text(state_label).size(12).color(c.ink).width(Fill),
                    button(text("Flip now").size(11).font(appearance::font_semibold()))
                        .padding([4, 10])
                        .style(secondary)
                        .on_press_maybe(can_mutate.then_some(Message::ShimFlipNow(tool))),
                    button(text("Cancel").size(11))
                        .padding([4, 8])
                        .style(button::text)
                        .on_press(Message::ShimCancelDrain(tool)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([5, 12])
            .height(34)
            .width(Fill)
            .center_y(34)
            .style(move |_| container::Style {
                background: Some(drain_bg.into()),
                border: Border {
                    width: 1.0,
                    color: c.warning,
                    radius: 8.into(),
                },
                ..Default::default()
            });
            column![drain_strip, main_row]
                .spacing(8)
                .height(Fill)
                .into()
        } else {
            main_row.into()
        }
    }
}
