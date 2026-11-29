//! Streamlined one-click context harvesting, global limit-reached banner, and `Continue` view.
use super::*;
use appearance::{
    Colors, compact, ember_banner, hint, panel, primary, provider_colors, provider_name, secondary,
    selected_card_bg,
};
use iced::{
    Alignment, Border, Fill, Font, Length,
    widget::{Space, button, column, container, pick_list, row, scrollable, text},
};
use monitoring::age;
use std::path::Path;
use trogdor::{
    handoff::{
        CandidateAccount, LaunchOutcome, LimitAlert, evaluate_alerts, recommend_destination,
    },
    harvest::{Harness, LiveSession, ProfileSource, discover_sessions, harvest_context},
};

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
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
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
        let home = self
            .crew_candidate
            .as_ref()
            .map(|l| l.home.clone())
            .or_else(|| directories_next::BaseDirs::new().map(|b| b.home_dir().to_path_buf()));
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
                tokio::task::spawn_blocking(trogdor::handoff::probe_installed_clis)
                    .await
                    .unwrap_or([false; 4])
            },
            Message::CliInstalledChecked,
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
                out.push(CandidateAccount {
                    account_key: full_key,
                    account_id: a.id.clone(),
                    harness,
                    label: a.label.clone(),
                    active: standalone_view.map_or_else(
                        || trogdor::quota::is_active_account(a, now),
                        |v| v.active || v.sessions > 0,
                    ),
                    enabled: standalone_view.is_none_or(|v| v.account.enabled),
                    removed: false,
                    cli_installed: is_installed(harness),
                    health: a.health.clone(),
                    limits: a.limits.clone(),
                    standalone_readiness: standalone_view.map(|v| v.readiness.clone()),
                    env_home: env_home_for_account(a, harness),
                    config_root: a.root.clone(),
                });
            }
        }
        out
    }

    pub(super) fn effective_policy(&self) -> Policy {
        self.snapshot
            .as_ref()
            .map(|s| s.policy.clone())
            .unwrap_or_default()
    }

    /// Top active non-dismissed limit-reached alert, fail-closed on fresh quota only.
    pub(super) fn active_limit_alert(&self) -> Option<LimitAlert> {
        if self.setup.is_some() {
            return None;
        }
        let candidates = self.handoff_candidates();
        let policy = self.effective_policy();
        let alerts = evaluate_alerts(&candidates, &policy, now_ms());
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
        let sources = self.profile_sources();
        self.live_sessions = discover_sessions(&sources, now_ms());
        self.selected_session_idx = 0;
        if let Some(sess) = self.selected_session().cloned() {
            self.handoff_preview = harvest_context(&sources, &sess, now_ms()).ok();
        }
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
                let sessions =
                    tokio::task::spawn_blocking(move || discover_sessions(&sources, now_ms()))
                        .await
                        .unwrap_or_default();
                (epoch, sessions)
            },
            |(epoch, sessions)| Message::SessionsScanned(epoch, sessions),
        )
    }

    pub(super) fn load_selected_handoff_preview(&mut self) -> Task<Message> {
        let Some(session) = self.selected_session().cloned() else {
            self.handoff_preview = None;
            return Task::none();
        };
        let sources = self.profile_sources();
        let epoch = self.mode_epoch;
        let acct_key = session.account_key.clone();
        let session_id = session.session_id.clone();
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || {
                    harvest_context(&sources, &session, now_ms()).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("Context reader stopped.".into()));
                (epoch, acct_key, session_id, res)
            },
            |(epoch, acct, sid, res)| Message::HandoffPreviewReady(epoch, acct, sid, res),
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
        if let Ok(rec) = recommend_destination(
            &session.account_key,
            Some(&session.source_config_root),
            session.harness,
            candidates,
            policy,
            now,
        ) && let Some(c) = candidates.iter().find(|c| c.account_key == rec.account_key)
        {
            return (Some(c), true);
        }
        (None, false)
    }

    pub(super) fn launch_selected_handoff(&mut self) -> Task<Message> {
        if self.handoff_busy || self.args.demo {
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
        let (dest, verified) = self.resolve_destination(&session, &candidates, &policy, now);
        let Some(dest) = dest.cloned() else {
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
        self.handoff_busy = true;
        self.handoff_status = None;
        let store = self.store.clone();
        let epoch = self.mode_epoch;
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || -> anyhow::Result<LaunchOutcome> {
                    let prepared = trogdor::handoff::prepare_handoff(
                        &store,
                        &reviewed_context,
                        &dest,
                        &workspace,
                        now_ms(),
                    )?;
                    trogdor::handoff::launch_terminal(&store, &prepared)
                })
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Handoff launcher stopped.")))
                .map_err(|e| e.to_string());
                (epoch, res)
            },
            |(epoch, res)| Message::HandoffLaunched(epoch, res),
        )
    }

    pub(super) fn copy_selected_handoff(&mut self) -> Task<Message> {
        let Some(session) = self.selected_session().cloned() else {
            self.handoff_status = Some((false, "Pick a recent chat first.".into()));
            return Task::none();
        };
        if let Some(ctx) = self
            .handoff_preview
            .as_ref()
            .filter(|ctx| preview_matches(ctx, &session))
        {
            let bytes = format_kb(ctx.markdown.len());
            self.handoff_status = Some((
                true,
                format!(
                    "Copied {bytes} for Desktop app — paste into Claude Desktop, Codex, Antigravity, or Maestro."
                ),
            ));
            self.notice = Some(format!("Handoff context copied ({bytes})."));
            return iced::clipboard::write(ctx.markdown.clone());
        }
        // Off-thread harvest fallback so the UI thread never blocks on disk I/O.
        let sources = self.profile_sources();
        let epoch = self.mode_epoch;
        Task::perform(
            async move {
                let res = tokio::task::spawn_blocking(move || {
                    harvest_context(&sources, &session, now_ms())
                        .map(|ctx| ctx.markdown)
                        .map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|_| Err("Context reader stopped.".into()));
                (epoch, res)
            },
            |(epoch, res)| Message::HandoffCopyReady(epoch, res),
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
            let msg = if let Some(sess) = matched_session {
                format!(
                    "{} is at {:.0}% — switch \"{}\" to {dest_name}?",
                    compact(&alert.source_label, 18),
                    alert.max_used_pct,
                    compact(&sess.project_name, 16),
                )
            } else {
                format!(
                    "{} is at {:.0}% — continue on {dest_name}?",
                    compact(&alert.source_label, 18),
                    alert.max_used_pct,
                )
            };
            row![
                dot,
                container(hint(compact(&msg, 62), msg, c)).width(Fill),
                button("Review & switch")
                    .padding([7, 12])
                    .style(primary)
                    .on_press(Message::BannerSwitch(
                        alert.source_account_key.clone(),
                        alert.source_harness,
                        dest.account_key.clone(),
                    )),
                button("Choose chat")
                    .padding([7, 12])
                    .style(secondary)
                    .on_press(Message::OpenChat),
                button("Dismiss")
                    .padding([7, 10])
                    .style(button::text)
                    .on_press(Message::DismissLimitBanner(dismiss_key)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        } else {
            let msg = format!(
                "{} is at {:.0}% — no other account has confirmed free capacity.",
                compact(&alert.source_label, 18),
                alert.max_used_pct
            );
            row![
                dot,
                container(hint(compact(&msg, 64), msg, c)).width(Fill),
                button("Inspect accounts")
                    .padding([7, 12])
                    .style(secondary)
                    .on_press(Message::Navigate(Page::Accounts)),
                button("Copy context")
                    .padding([7, 12])
                    .style(secondary)
                    .on_press(Message::OpenChat),
                button("Dismiss")
                    .padding([7, 10])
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
                            hint(
                                compact(&sess.title, 46),
                                &sess.title,
                                Colors { ink: c.muted, ..c },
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
        let mode_badge = if self.routing_mode() == RoutingMode::Crew {
            "Read-only · Crew keeps routing"
        } else {
            "Trogdor handoff"
        };
        let mut right_col = column![
            row![
                text("One-click handoff").size(18),
                Space::new().width(Fill),
                text(mode_badge).size(11).color(c.muted),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(10);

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
            let dest_choices: Vec<DestChoice> = ranked.into_iter().map(|(_, _, ch)| ch).collect();

            let selected_dest_choice = dest_opt.and_then(|d| {
                dest_choices
                    .iter()
                    .find(|ch| ch.key == d.account_key)
                    .cloned()
            });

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
            .height(78)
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

            let (to_status_line, to_status_col) = match dest_opt {
                Some(d) if dest_verified => (
                    format!(
                        "{:.0}% remaining · Ready",
                        100.0 - d.peak_used_pct().unwrap_or(0.0)
                    ),
                    c.positive,
                ),
                Some(_) => ("Manual choice · quota unconfirmed".into(), c.muted),
                None => ("No verified ready account".into(), c.negative),
            };

            let to_selector: Element<'_, Message> = if dest_choices.len() > 1 {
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
            } else if let Some(d) = dest_opt {
                text(format_account_display(d.harness, &d.label, 22))
                    .size(13)
                    .color(c.ink)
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
            .height(78)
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
            let (ctx_headline, ctx_chips) = match matching_preview {
                Some(ctx) => {
                    let headline = format!(
                        "Full context · {} {} · {}",
                        ctx.included_turns,
                        if ctx.included_turns == 1 {
                            "turn"
                        } else {
                            "turns"
                        },
                        format_kb(ctx.markdown.len())
                    );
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
            let cross_note = match dest_opt {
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

            let mut ctx_card_col = column![
                row![
                    text(ctx_headline)
                        .size(12)
                        .font(appearance::font_mono_bold())
                        .color(c.ink)
                        .width(Fill),
                    button(
                        text(if self.handoff_preview_expanded {
                            "Hide preview ▾"
                        } else {
                            "Preview ▸"
                        })
                        .size(12)
                        .font(appearance::font_semibold())
                    )
                    .padding([3, 8])
                    .style(secondary)
                    .on_press(Message::ToggleHandoffPreview),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                chip_row,
                hint(
                    compact(&cross_note, 64),
                    ws_full,
                    Colors { ink: c.muted, ..c }
                ),
            ]
            .spacing(6);

            if self.handoff_preview_expanded {
                let preview_text = matching_preview
                    .map(|p| p.markdown.as_str())
                    .unwrap_or("Loading chat context preview…");
                ctx_card_col = ctx_card_col.push(
                    scrollable(
                        container(text(preview_text).size(11).font(Font::MONOSPACE))
                            .padding(iced::padding::right(10)),
                    )
                    .height(Fill),
                );
            } else {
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
                        color: c.line,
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
            let can_launch = !self.handoff_busy
                && !self.args.demo
                && matching_preview.is_some()
                && dest_opt.is_some_and(|d| d.cli_installed)
                && effective_ws.is_some();

            if can_launch {
                right_col = right_col
                    .push(
                        button(
                            text(if self.handoff_busy {
                                "Launching Terminal…"
                            } else {
                                "Launch & continue in Terminal"
                            })
                            .width(Fill)
                            .align_x(Alignment::Center),
                        )
                        .padding([11, 14])
                        .width(Fill)
                        .style(primary)
                        .on_press(Message::LaunchHandoff),
                    )
                    .push(
                        button(
                            text("Copy context for Desktop app")
                                .width(Fill)
                                .align_x(Alignment::Center),
                        )
                        .padding([9, 14])
                        .width(Fill)
                        .style(secondary)
                        .on_press_maybe((!self.handoff_busy).then_some(Message::CopyHandoff)),
                    );
            } else {
                // Explain cleanly why Terminal launch isn't available and promote Copy to Primary.
                let reason = if dest_opt.is_none() {
                    "No other account has verified capacity right now — copy the context to paste anywhere."
                } else if effective_ws.is_none() {
                    "This chat didn't record a project folder — copy the context to continue in a desktop app."
                } else if dest_opt.is_some_and(|d| !d.cli_installed) {
                    "Destination CLI isn't installed on PATH — copy the context for its desktop app."
                } else {
                    "Preparing chat context…"
                };
                right_col = right_col
                    .push(text(reason).size(11).color(c.muted))
                    .push(
                        button(
                            text("Copy context for Desktop app")
                                .width(Fill)
                                .align_x(Alignment::Center),
                        )
                        .padding([11, 14])
                        .width(Fill)
                        .style(primary)
                        .on_press_maybe((!self.handoff_busy).then_some(Message::CopyHandoff)),
                    )
                    .push(
                        button(
                            text("Manage accounts")
                                .width(Fill)
                                .align_x(Alignment::Center),
                        )
                        .padding([9, 14])
                        .width(Fill)
                        .style(secondary)
                        .on_press(Message::Navigate(Page::Accounts)),
                    );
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

        row![left_panel, panel(right_col, c).width(Fill).height(Fill)]
            .spacing(14)
            .height(Fill)
            .into()
    }
}
