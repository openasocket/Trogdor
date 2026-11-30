//! Read-only quota presentation. Account allowances are normalized, not token balances.
use super::*;
use accounts::{Account, QuotaDisplayState, classify_quota};
use appearance::{Colors, provider_colors, provider_name};
use iced::{
    Alignment, Color, Fill, Length,
    widget::{Space, button, column, container, row, text, tooltip},
};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(super) struct Pool {
    pub provider: String,
    pub accounts: usize,
    pub reported: usize,
    pub remaining: f64,
}

impl Pool {
    pub fn value(&self) -> String {
        if self.reported == 0 {
            "Not reported".into()
        } else {
            format!("{:.2} / {}", self.remaining, self.accounts)
        }
    }

    fn coverage(&self) -> String {
        format!("{} of {} current", self.reported, self.accounts)
    }
}

#[derive(Debug, Default)]
pub(super) struct Capacity {
    pub providers: Vec<Pool>,
    pub total: Pool,
}

/// Shared roots are aliases, even when Crew and Trogdor give them different keys.
/// Distinct profile roots remain distinct: labels and account IDs are not billing identities.
/// No filesystem I/O or credential inspection occurs on the render thread.
pub(super) fn project(accounts: &[Account<'_>], now: i64) -> Capacity {
    let mut unique = BTreeMap::new();
    for account in accounts {
        let Account::Local(_, a) = account else {
            continue;
        };
        let identity = (
            a.harness.clone(),
            a.root.clone(),
            if a.root.as_os_str().is_empty() {
                account.key()
            } else {
                String::new()
            },
        );
        let observed = a
            .limits
            .iter()
            .filter(|l| !l.local_budget)
            .map(|l| l.observed_at)
            .max()
            .unwrap_or(0)
            .max(a.quota_checked_at);
        let remaining = match classify_quota(a, now) {
            QuotaDisplayState::Fresh(used) if observed <= now => Some(1. - used / 100.),
            _ => None,
        };
        unique
            .entry(identity)
            .and_modify(|old: &mut (i64, Option<f64>)| {
                if observed > old.0 {
                    *old = (observed, remaining);
                } else if observed == old.0 {
                    // Conflicting same-age reports cannot inflate the pool.
                    old.1 = old.1.zip(remaining).map(|(a, b)| a.min(b));
                }
            })
            .or_insert((observed, remaining));
    }
    let mut providers = BTreeMap::<String, Pool>::new();
    for ((provider, _, _), (_, remaining)) in unique {
        let pool = providers.entry(provider.clone()).or_insert_with(|| Pool {
            provider,
            ..Pool::default()
        });
        pool.accounts += 1;
        if let Some(remaining) = remaining {
            pool.reported += 1;
            pool.remaining += remaining;
        }
    }
    let providers: Vec<_> = providers.into_values().collect();
    let total = Pool {
        accounts: providers.iter().map(|p| p.accounts).sum(),
        reported: providers.iter().map(|p| p.reported).sum(),
        remaining: providers.iter().map(|p| p.remaining).sum(),
        ..Pool::default()
    };
    Capacity { providers, total }
}

fn segment(value: f64, color: Color) -> Option<Element<'static, Message>> {
    (value > 0.).then(|| {
        container(Space::new().height(8))
            .width(Length::FillPortion((value * 10_000.).round().max(1.) as u16))
            .style(move |_| container::Style {
                background: Some(color.into()),
                ..Default::default()
            })
            .into()
    })
}

fn bar<'a>(pools: &[&Pool], c: Colors) -> Element<'a, Message> {
    let mut chart = row![].height(8).width(Fill);
    let mut used = 0.;
    let mut unknown = 0.;
    let count: usize = pools.iter().map(|p| p.accounts).sum();
    let scale = (count.max(1)) as f64;
    for p in pools {
        if let Some(part) = segment(p.remaining / scale, provider_colors(&p.provider, c).accent) {
            chart = chart.push(tooltip(
                part,
                text(format!(
                    "{}: {} allowances remaining",
                    provider_name(&p.provider),
                    p.value()
                ))
                .size(12),
                tooltip::Position::Top,
            ));
        }
        used += (p.reported as f64 - p.remaining).max(0.);
        unknown += (p.accounts - p.reported) as f64;
    }
    if let Some(part) = segment(used / scale, c.line) {
        chart = chart.push(part);
    }
    if let Some(part) = segment(unknown / scale, c.muted) {
        chart = chart.push(part);
    }
    if count == 0 {
        return container(Space::new().height(8))
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(c.line.into()),
                ..Default::default()
            })
            .into();
    }
    chart.into()
}

fn credit_value(o: &trogdor::openrouter::Overview, now: i64) -> Option<f64> {
    let (total, used) = (o.total_credits?, o.total_usage?);
    (o.configured
        && o.credits_at > 0
        && o.credits_at <= now
        && now.saturating_sub(o.credits_at) < 120_000
        && total.is_finite()
        && used.is_finite()
        && total >= 0.
        && used >= 0.)
        .then(|| (total - used).max(0.))
}

fn credit_label(o: &trogdor::openrouter::Overview, now: i64) -> String {
    if !o.configured {
        "Not linked".into()
    } else {
        credit_value(o, now).map_or("Not reported".into(), |n| format!("${n:.2} credit"))
    }
}

impl App {
    pub(super) fn capacity_overview(&self, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let all = self.all_accounts();
        let capacity = project(&all, now);
        let total = &capacity.total;
        let cloud_visible = all.iter().any(|a| matches!(a, Account::Cloud));
        let title = if total.accounts == 0 {
            "No subscription accounts".into()
        } else if total.reported == 0 {
            "Quota not reported".into()
        } else {
            format!("{} account allowances remaining", total.value())
        };
        let mut heading = row![
            column![
                text("Total quota pool").size(12).color(c.muted),
                text(title).size(20).font(appearance::font_semibold()),
            ]
            .spacing(3)
            .width(Fill)
        ]
        .align_y(Alignment::Center)
        .spacing(12);
        if cloud_visible {
            heading = heading.push(
                button(
                    column![
                        text("OpenRouter · separate API balance")
                            .size(11)
                            .color(c.muted),
                        text(credit_label(&self.openrouter, now))
                            .size(16)
                            .font(appearance::font_mono_bold()),
                    ]
                    .spacing(3),
                )
                .padding([6, 10])
                .style(appearance::secondary)
                .on_press(Message::ProviderInspect(Some("openrouter".into()))),
            );
        }
        let legend = if total.accounts == 0 {
            "Connect an account to see its quota here.".into()
        } else {
            format!(
                "{} · {} need a quota check",
                total.coverage(),
                total.accounts - total.reported
            )
        };
        appearance::sub_card(column![
            heading,
            bar(&capacity.providers.iter().collect::<Vec<_>>(), c),
            row![text(legend).size(11).color(c.muted).width(Fill),
                appearance::status_dot(c.accent, 7.), text("Remaining").size(11).color(c.muted),
                appearance::status_dot(c.line, 7.), text("Used").size(11).color(c.muted),
                appearance::status_dot(c.muted, 7.), text("Unknown").size(11).color(c.muted),
            ].spacing(6).align_y(Alignment::Center),
            text("Each account counts as 1; its tightest window sets the remaining share. Plans differ; API credit is separate.")
                .size(11).color(c.muted),
        ].spacing(7), c).into()
    }

    pub(super) fn capacity_by_provider(&self, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let all = self.all_accounts();
        let capacity = project(&all, now);
        let mut cards: Vec<Element<'_, Message>> = Vec::new();
        for p in &capacity.providers {
            let pc = provider_colors(&p.provider, c);
            let selected = self.usage_provider == p.provider;
            let detail = format!(
                "{}: {} account allowances remaining. {}. Each account contributes its tightest fresh quota window; unknown reports are excluded from remaining capacity. Plans and token allowances differ.",
                provider_name(&p.provider),
                p.value(),
                p.coverage()
            );
            let card = button(
                column![
                    row![
                        text(provider_name(&p.provider).to_owned())
                            .size(12)
                            .font(appearance::font_semibold())
                            .color(pc.accent)
                            .width(Fill),
                        text(p.value()).size(12).font(appearance::font_mono_bold())
                    ]
                    .spacing(4),
                    bar(&[p], c),
                    text(p.coverage()).size(10).color(c.muted),
                ]
                .spacing(5),
            )
            .padding([7, 10])
            .width(Fill)
            .style(appearance::segment_button(selected))
            .on_press(Message::UsageProvider(if selected {
                "All providers".into()
            } else {
                p.provider.clone()
            }));
            cards.push(
                tooltip(
                    card,
                    container(text(detail).size(12)).padding(8).max_width(360),
                    tooltip::Position::Bottom,
                )
                .into(),
            );
        }
        if all.iter().any(|a| matches!(a, Account::Cloud)) {
            let pc = provider_colors("openrouter", c);
            cards.push(
                button(
                    column![
                        text("OpenRouter")
                            .size(12)
                            .font(appearance::font_semibold())
                            .color(pc.accent),
                        text(credit_label(&self.openrouter, now))
                            .size(12)
                            .font(appearance::font_mono_bold()),
                        text("API credit · separate from quota")
                            .size(10)
                            .color(c.muted),
                    ]
                    .spacing(5),
                )
                .padding([7, 10])
                .width(Fill)
                .style(appearance::segment_button(
                    self.usage_provider == "openrouter",
                ))
                .on_press(Message::UsageProvider(
                    if self.usage_provider == "openrouter" {
                        "All providers".into()
                    } else {
                        "openrouter".into()
                    },
                ))
                .into(),
            );
        }
        let mut body = column![
            row![
                text("Capacity by provider")
                    .size(13)
                    .font(appearance::font_semibold()),
                text("All accounts · remaining / total allowances · select to filter")
                    .size(11)
                    .color(c.muted)
                    .width(Fill),
                appearance::status_dot(c.line, 7.),
                text("Used").size(11).color(c.muted),
                appearance::status_dot(c.muted, 7.),
                text("Unknown").size(11).color(c.muted),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
        ]
        .spacing(6);
        let mut cards = cards.into_iter().peekable();
        while cards.peek().is_some() {
            let mut line = row![].spacing(6);
            for _ in 0..5 {
                line = line.push(
                    container(cards.next().unwrap_or_else(|| Space::new().into()))
                        .width(Length::FillPortion(1)),
                );
            }
            body = body.push(line);
        }
        container(body).id("provider-capacity").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trogdor::{crew, usage::Limit};
    const NOW: i64 = 1_800_000_000_000;

    fn account(provider: &str, key: &str, used: &[f64]) -> crew::Account {
        crew::Account {
            key: format!("{provider}:{key}"),
            id: key.into(),
            harness: provider.into(),
            label: key.into(),
            root: PathBuf::from(format!("/fixture/{provider}/{key}")),
            limits: used
                .iter()
                .enumerate()
                .map(|(i, used)| Limit {
                    label: if i == 0 {
                        "Weekly".into()
                    } else {
                        "Five hour".into()
                    },
                    used_pct: *used,
                    reset_at: Some(NOW + 3_600_000),
                    observed_at: NOW,
                    local_budget: false,
                    unconfirmed: false,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn pool_sums_accounts_not_windows_and_keeps_providers_separate() {
        let a = account("claude", "a", &[60., 10.]);
        let b = account("claude", "b", &[0.]);
        let codex = account("codex", "c", &[25.]);
        let agy = account("antigravity", "d", &[100., 0., 0., 0.]);
        let p = project(
            &[
                Account::Local(true, &a),
                Account::Local(false, &b),
                Account::Local(false, &codex),
                Account::Local(true, &agy),
                Account::Cloud,
            ],
            NOW,
        );
        assert_eq!((p.total.accounts, p.total.reported), (4, 4));
        assert!((p.total.remaining - 2.15).abs() < 1e-9);
        assert_eq!(p.providers.len(), 3);
        assert_eq!(p.providers[0].remaining, 0.); // Exhausted weekly cannot become 100%.
        let claude = &p.providers[1];
        assert_eq!(claude.provider, "claude");
        assert_eq!(claude.value(), "1.40 / 2");
    }

    #[test]
    fn stale_missing_hostile_and_local_budgets_never_add_remaining_capacity() {
        let mut cases: Vec<_> = [f64::NAN, f64::INFINITY, -1., 101.]
            .into_iter()
            .enumerate()
            .map(|(i, value)| account("codex", &i.to_string(), &[value]))
            .collect();
        cases.push(account("codex", "missing", &[]));
        for (key, alter) in [
            ("stale", 0),
            ("future", 1),
            ("reset", 2),
            ("unconfirmed", 3),
            ("local", 4),
            ("mixed-invalid", 5),
            ("future-check", 6),
        ] {
            let mut a = account("codex", key, &[0.]);
            match alter {
                0 => {
                    a.limits[0].observed_at = NOW - 120_001;
                    a.quota_status = "standby_daily".into();
                }
                1 => a.limits[0].observed_at = NOW + 1,
                2 => a.limits[0].reset_at = Some(NOW),
                3 => a.limits[0].unconfirmed = true,
                4 => a.limits[0].local_budget = true,
                5 => {
                    let mut bad = a.limits[0].clone();
                    bad.used_pct = f64::NAN;
                    a.limits.push(bad);
                }
                _ => a.quota_checked_at = NOW + 1,
            }
            cases.push(a);
        }
        let rows: Vec<_> = cases.iter().map(|a| Account::Local(false, a)).collect();
        let p = project(&rows, NOW);
        assert_eq!(p.total.accounts, cases.len());
        assert_eq!((p.total.reported, p.total.remaining), (0, 0.));
        assert_eq!(p.total.value(), "Not reported");
        let zero = account("codex", "zero", &[100.]);
        assert_eq!(
            project(&[Account::Local(false, &zero)], NOW).total.value(),
            "0.00 / 1"
        );
    }

    #[test]
    fn duplicate_roots_use_latest_report_and_conflicts_fail_closed() {
        let a = account("claude", "same", &[20.]);
        let mut alias = a.clone();
        alias.key = "other-owner-key".into();
        alias.limits[0].observed_at = NOW - 30_000;
        alias.limits[0].used_pct = 90.;
        let rows = [Account::Local(true, &a), Account::Local(false, &alias)];
        let p = project(&rows, NOW);
        assert_eq!(
            (p.total.accounts, p.total.reported, p.total.remaining),
            (1, 1, 0.8)
        );
        alias.quota_checked_at = NOW;
        alias.limits[0].unconfirmed = true;
        assert_eq!(
            project(
                &[Account::Local(true, &a), Account::Local(false, &alias)],
                NOW
            )
            .total
            .reported,
            0
        );
        alias.root = PathBuf::from("/fixture/other-profile");
        alias.key = a.key.clone();
        assert_eq!(
            project(
                &[Account::Local(true, &a), Account::Local(false, &alias)],
                NOW
            )
            .total
            .accounts,
            2
        );
        alias.root = PathBuf::new();
        let mut a = a;
        a.root = PathBuf::new();
        assert_eq!(
            project(
                &[Account::Local(true, &a), Account::Local(false, &alias)],
                NOW
            )
            .total
            .accounts,
            2
        );
    }

    #[test]
    fn partial_twenty_account_pool_retains_unknown_share() {
        let mut accounts: Vec<_> = (0..20)
            .map(|i| {
                account(
                    if i < 10 { "claude" } else { "codex" },
                    &i.to_string(),
                    &[50.],
                )
            })
            .collect();
        for a in &mut accounts[15..] {
            a.limits.clear();
        }
        let rows: Vec<_> = accounts.iter().map(|a| Account::Local(false, a)).collect();
        let p = project(&rows, NOW);
        assert_eq!(
            (p.total.accounts, p.total.reported, p.total.remaining),
            (20, 15, 7.5)
        );
        assert_eq!((p.providers[1].accounts, p.providers[1].reported), (10, 5));
        assert_eq!(project(&[], NOW).total.value(), "Not reported");
    }

    #[test]
    fn api_credit_requires_current_valid_balance_and_never_uses_key_cap() {
        let mut o = trogdor::openrouter::Overview::default();
        o.configured = true;
        o.credits_at = NOW;
        o.total_credits = Some(100.);
        o.total_usage = Some(30.);
        o.remaining = Some(5.);
        assert_eq!(credit_value(&o, NOW), Some(70.));
        o.credits_at = NOW + 1;
        assert_eq!(credit_value(&o, NOW), None);
        o.credits_at = NOW - 120_000;
        assert_eq!(credit_value(&o, NOW), None);
        o.credits_at = NOW;
        for invalid in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-1.)] {
            o.total_credits = invalid;
            assert_eq!(credit_value(&o, NOW), None);
        }
        o.total_credits = Some(0.);
        assert_eq!(credit_value(&o, NOW), Some(0.));
        o.configured = false;
        assert_eq!(credit_value(&o, NOW), None);
    }

    #[test]
    fn provider_selection_and_pagination_do_not_change_the_pool_or_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["app", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("proof.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        app.private_inventory = Some(crew::Snapshot {
            accounts: vec![
                account("claude", "a", &[25.]),
                account("codex", "b", &[50.]),
            ],
            ..Default::default()
        });
        let mode = app.routing_mode();
        let before = std::fs::read(app.store.root.join("state.sqlite3")).unwrap();
        let _ = app.update(Message::UsageProvider("claude".into()));
        app.account_filter = "missing search".into();
        let _ = app.update(Message::ProvidersPage(99));
        let p = project(&app.all_accounts(), NOW);
        assert_eq!((p.total.accounts, p.total.remaining), (2, 1.25));
        assert_eq!(app.routing_mode(), mode);
        assert_eq!(
            before,
            std::fs::read(app.store.root.join("state.sqlite3")).unwrap()
        );
        app.removed_accounts.insert("private:claude:a".into());
        let p = project(&app.all_accounts(), NOW);
        assert_eq!((p.total.accounts, p.total.remaining), (1, 0.5));
    }
}
