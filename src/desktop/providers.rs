use super::*;
use accounts::{Account, dollars, model_count, quota_summary, stat, usd_bars};
use appearance::{
    Colors, page_range, panel, provider_button, provider_colors, provider_name, secondary,
};
use iced::{
    Alignment, Fill, Length,
    widget::{Space, button, column, responsive, row, scrollable, text},
};
use monitoring::{age, amount, bars, rate};
use trogdor::crew;

const CARD_HEIGHT: f32 = 166.;
fn page_capacity(size: iced::Size, count: usize) -> usize {
    let rows = ((size.height + 12.) / (CARD_HEIGHT + 12.))
        .floor()
        .clamp(1., 64.) as usize;
    if count <= rows * 3 {
        return rows * 3;
    }
    (((size.height - 44.) / (CARD_HEIGHT + 12.))
        .floor()
        .clamp(1., 64.) as usize)
        * 3
}
impl App {
    pub(super) fn provider_ids(&self) -> Vec<String> {
        // Inventories are independent of the selected routing owner.
        self.all_accounts()
            .iter()
            .map(|a| a.provider())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    fn provider_sources(
        &self,
        id: &str,
    ) -> Vec<(&'static str, &crew::Snapshot, &crew::ProviderUsage)> {
        [
            ("Crew / native", self.crew_inventory.as_ref()),
            ("Trogdor", self.private_inventory.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, s)| {
            let s = s?;
            Some((name, s, s.providers.iter().find(|p| p.harness == id)?))
        })
        .collect()
    }
    pub(super) fn providers_view(&self, c: Colors) -> Element<'_, Message> {
        let ids = self.provider_ids();
        if let Some(id) = self
            .provider_selected
            .as_ref()
            .filter(|id| ids.contains(id))
        {
            return self.provider_detail(id, c);
        }
        let body = column![
            row![
                column![
                    text("Providers")
                        .size(21)
                        .font(appearance::font_semibold()),
                    text("Usage, velocity and quota coverage · select any provider to inspect accounts")
                        .size(12)
                        .color(c.muted)
                ]
                .spacing(3)
                .width(Fill),
                button(
                    text(if self.inventory_polling {
                        "Reading…"
                    } else {
                        "Refresh"
                    })
                    .size(13)
                    .font(appearance::font_semibold())
                )
                .padding([9, 14])
                .style(secondary)
                .on_press_maybe((!self.inventory_polling).then_some(Message::Refresh))
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(12)
        .height(Fill);
        column![
            body.height(Length::Shrink),
            self.capacity_overview(c),
            responsive(move |size| self.provider_grid(&ids, size, c))
        ]
        .spacing(12)
        .height(Fill)
        .into()
    }
    fn provider_grid<'a>(
        &'a self,
        ids: &[String],
        size: iced::Size,
        c: Colors,
    ) -> Element<'a, Message> {
        let per_page = page_capacity(size, ids.len());
        let range = page_range(self.provider_page, ids.len(), per_page);
        let all = self.all_accounts();
        let capacity = capacity::project(&all, now_ms());
        let mut body = column![].spacing(12).height(Fill);
        for chunk in ids[range.clone()].chunks(3) {
            let mut line = row![].spacing(12).height(166);
            for id in chunk {
                let pc = provider_colors(id, c);
                let accounts: Vec<_> = all
                    .iter()
                    .copied()
                    .filter(|a| a.provider() == *id)
                    .collect();
                let sources = self.provider_sources(id);
                let count_pill = appearance::pill(
                    format!(
                        "{} {}",
                        accounts.len(),
                        if accounts.len() == 1 {
                            "account"
                        } else {
                            "accounts"
                        }
                    ),
                    pc.accent,
                    appearance::mix(pc.surface, pc.accent, 0.14),
                    appearance::mix(pc.border_subtle, pc.accent, 0.42),
                );
                let mut card = column![
                    row![
                        text(appearance::compact(provider_name(id), 24))
                            .size(17)
                            .font(appearance::font_semibold())
                            .color(pc.accent)
                            .width(Fill),
                        count_pill,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(5);
                if id == "openrouter" {
                    card = card
                        .push(
                            row![
                                text(format!("{} credit", dollars(self.openrouter.balance())))
                                    .size(13)
                                    .font(iced::Font::MONOSPACE)
                                    .width(Fill),
                                text(if self.openrouter.configured {
                                    format!("{} models", self.openrouter.models.len())
                                } else {
                                    "Not linked".into()
                                })
                                .size(11)
                                .color(pc.muted),
                            ]
                            .align_y(Alignment::Center),
                        )
                        .push(self.provider_cloud_chart(16., pc));
                } else {
                    // Do not add overlapping imported and original histories together.
                    let source = sources
                        .iter()
                        .find(|(_, _, p)| p.metrics.last_activity.is_some())
                        .or(sources.first());
                    card = card.push(
                        row![
                            text(source.map_or("No usage observed".into(), |(name, _, p)| {
                                if p.metrics.last_activity.is_none() {
                                    format!("{name} · idle")
                                } else {
                                    format!("{} / 24h", amount(p.metrics.tokens_24h))
                                }
                            }))
                            .size(13)
                            .font(iced::Font::MONOSPACE)
                            .width(Fill),
                            text(source.map_or("—".into(), |(_, s, p)| {
                                if p.metrics.last_activity.is_some()
                                    && s.fresh(now_ms())
                                    && p.metrics.fresh(now_ms())
                                {
                                    format!("{} /min", rate(p.metrics.velocity))
                                } else {
                                    "—".into()
                                }
                            }))
                            .size(12)
                            .font(appearance::font_mono_bold())
                            .color(pc.accent),
                        ]
                        .align_y(Alignment::Center),
                    );
                    if let Some((_, _, p)) = source {
                        card = card.push(bars(&p.metrics.daily_burn, 16., pc, "days"));
                    } else {
                        card = card.push(Space::new().height(16));
                    }
                    card = card.push(text(coverage(&accounts, now_ms())).size(10).color(pc.muted));
                }
                if id == "openrouter" {
                    let pct = accounts::capacity_percent(
                        self.openrouter.total_usage,
                        self.openrouter.total_credits,
                    );
                    let or_fresh = self.openrouter.credits_at > 0
                        && now_ms().saturating_sub(self.openrouter.credits_at) < 120_000;
                    let fill_col = pct.map_or(pc.muted, |p| {
                        if or_fresh {
                            appearance::semantic_quota_color(p as f32, pc.accent, pc)
                        } else {
                            pc.muted
                        }
                    });
                    card = card.push(appearance::quota_gauge(
                        "Account credits spent",
                        pct.map_or("Not reported".into(), |p| format!("{p:.0}%")),
                        pct.map(|p| (p / 100.0) as f32),
                        if or_fresh { fill_col } else { pc.muted },
                        fill_col,
                        pc,
                    ));
                } else {
                    let pool = capacity.providers.iter().find(|p| p.provider == *id);
                    let remaining = pool
                        .filter(|p| p.reported > 0)
                        .map(|p| p.remaining / p.accounts as f64);
                    card = card.push(appearance::quota_gauge(
                        "Pool remaining",
                        pool.map_or("Not reported".into(), |p| p.value()),
                        remaining.map(|p| p as f32),
                        pc.accent,
                        pc.accent,
                        pc,
                    ));
                }
                let inner = row![
                    iced::widget::container(Space::new().width(3).height(Fill)).style(move |_| {
                        iced::widget::container::Style {
                            background: Some(pc.accent.into()),
                            ..Default::default()
                        }
                    }),
                    iced::widget::container(card)
                        .padding([12, 13])
                        .width(Fill)
                        .height(Fill),
                ]
                .width(Fill)
                .height(Fill);
                line = line.push(
                    button(inner)
                        .padding(0)
                        .clip(true)
                        .width(Length::FillPortion(1))
                        .height(Fill)
                        .style(move |_, s| provider_button(pc, s))
                        .on_press(Message::ProviderInspect(Some(id.clone()))),
                );
            }
            for _ in chunk.len()..3 {
                line = line.push(Space::new().width(Length::FillPortion(1)));
            }
            body = body.push(line);
        }
        if size.height >= CARD_HEIGHT + 130.
            && ids.len() <= 2
            && !self.args.demo
            && self.routing_mode() == RoutingMode::Standalone
        {
            let mut chips = row![].spacing(8);
            for pid in [
                "claude",
                "codex",
                "antigravity",
                "gemini",
                "grok",
                "copilot",
            ] {
                if !ids.iter().any(|x| x == pid) {
                    let pc = provider_colors(pid, c);
                    chips = chips.push(appearance::status_pill(provider_name(pid), pc.accent, c));
                }
            }
            body = body.push(appearance::sub_card(
                column![
                    row![
                        column![
                            text("Supported local & cloud providers")
                                .size(14)
                                .font(appearance::font_semibold()),
                            text("Connect CLI profiles or import Crew metadata to monitor usage, burn velocity, and quota windows.")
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
                        .style(appearance::primary)
                        .on_press_maybe((!self.busy).then_some(Message::OpenSetup)),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                    chips,
                ]
                .spacing(10),
                c,
            ));
        }
        if ids.len() > per_page {
            return column![
                body,
                super::views::pager_for_monitor(
                    range.start / per_page,
                    ids.len(),
                    per_page,
                    Message::ProvidersPage,
                    c,
                )
            ]
            .spacing(12)
            .height(Fill)
            .into();
        }
        body.into()
    }
    fn provider_detail<'a>(&'a self, id: &'a str, c: Colors) -> Element<'a, Message> {
        let c = provider_colors(id, c);
        let accounts: Vec<_> = self
            .all_accounts()
            .into_iter()
            .filter(|a| a.provider() == id)
            .collect();
        let mut body = column![
            row![
                column![
                    text(provider_name(id)).size(24).color(c.accent),
                    text(format!(
                        "{} account{} · {}",
                        accounts.len(),
                        if accounts.len() == 1 { "" } else { "s" },
                        if id == "openrouter" {
                            "API credit and model access".into()
                        } else {
                            coverage(&accounts, now_ms())
                        }
                    ))
                    .size(12)
                    .color(c.muted)
                ]
                .spacing(4)
                .width(Fill),
                button("All providers")
                    .padding(10)
                    .style(secondary)
                    .on_press(Message::ProviderInspect(None)),
                button("View accounts")
                    .padding(10)
                    .style(secondary)
                    .on_press(Message::ProviderAccounts(id.to_string()))
            ]
            .spacing(10)
            .align_y(Alignment::Center)
        ]
        .spacing(12)
        .height(Fill);
        if id == "openrouter" {
            body = body.push(panel(
                column![
                    row![
                        stat("Account credit", dollars(self.openrouter.balance()), c),
                        stat("Catalog", model_count(&self.openrouter), c)
                    ]
                    .spacing(20),
                    text(
                        self.cloud_burn()
                            .map_or("Recorded spend (USD)", |(label, _)| label)
                    )
                    .size(12),
                    self.provider_cloud_chart(60., c),
                    text(format!(
                        "Observed {}",
                        age(self.openrouter.observed_at, now_ms())
                    ))
                    .size(12)
                    .color(c.muted)
                ]
                .spacing(12),
                c,
            ));
        } else {
            let sources = self.provider_sources(id);
            let mut lanes = row![].spacing(12);
            for (name, s, p) in &sources {
                let m = &p.metrics;
                let known = m.last_activity.is_some();
                let value = |n| if known { amount(n) } else { "—".into() };
                lanes = lanes.push(
                    panel(
                        column![
                            row![
                                text(*name).size(16).width(Fill),
                                text(if s.fresh(now_ms()) && p.metrics.fresh(now_ms()) {
                                    "Current telemetry"
                                } else {
                                    "Stale telemetry"
                                })
                                .size(11)
                                .color(c.muted)
                            ],
                            row![
                                stat("24h tokens", value(m.tokens_24h), c),
                                stat("7d tokens", value(m.tokens_7d), c),
                                stat(
                                    "Tokens / min",
                                    if known && s.fresh(now_ms()) && p.metrics.fresh(now_ms()) {
                                        rate(m.velocity)
                                    } else {
                                        "—".into()
                                    },
                                    c
                                )
                            ]
                            .spacing(12),
                            row![
                                column![
                                    text("Last hour").size(11),
                                    bars(&m.minute_burn, 34., c, "minutes")
                                ]
                                .spacing(4)
                                .width(Fill),
                                column![
                                    text("Last 7 days").size(11),
                                    bars(&m.daily_burn, 34., c, "days")
                                ]
                                .spacing(4)
                                .width(Fill)
                            ]
                            .spacing(18),
                            text(if m.from_crew {
                                p.coverage.clone()
                            } else {
                                format!(
                                    "{} · {} unassigned tokens / 24h",
                                    p.coverage,
                                    amount(p.unassigned_tokens_24h)
                                )
                            })
                            .size(11)
                            .color(c.muted)
                        ]
                        .spacing(10),
                        c,
                    )
                    .width(Length::FillPortion(1)),
                );
            }
            if sources.is_empty() {
                body=body.push(panel(text("Usage is not available yet. Refresh to read this provider’s configured accounts."),c));
            } else {
                body = body.push(lanes);
            }
            if sources.len() > 1 {
                body=body.push(text("Crew and Trogdor histories can overlap; their totals are shown separately.").size(11).color(c.muted));
            }
        }
        let mut rows = column![text("Account allowances").size(16)].spacing(8);
        for account in accounts {
            let summary = match account {
                Account::Local(_, a) => quota_summary(a, now_ms()),
                Account::Cloud => format!(
                    "{} credit · balance & models",
                    dollars(self.openrouter.balance())
                ),
            };
            let key = account.key();
            let message = if matches!(account, Account::Cloud) {
                Message::ProviderAccounts(id.into())
            } else {
                Message::ProviderAccountLimits(key)
            };
            rows = rows.push(
                button(
                    column![
                        row![
                            text(appearance::compact(&account.label(), 45))
                                .size(14)
                                .width(Fill),
                            text(account.owner()).size(11).color(c.muted),
                            text(summary).size(12),
                            text("View →").size(12).color(c.accent)
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                        self.account_gauge(account, c)
                    ]
                    .spacing(8),
                )
                .padding(12)
                .width(Fill)
                .style(move |_, s| provider_button(c, s))
                .on_press(message),
            );
        }
        body.push(scrollable(rows.padding([0, 4])).height(Fill))
            .into()
    }
    fn provider_cloud_chart(&self, height: f32, c: Colors) -> Element<'_, Message> {
        if let Some((_, values)) = self.cloud_burn() {
            usd_bars(&values, height, c)
        } else {
            iced::widget::container(
                text("Spend history not reported yet")
                    .size(11)
                    .color(c.muted),
            )
            .height(height)
            .center_y(height)
            .into()
        }
    }
}
fn coverage(accounts: &[Account<'_>], now: i64) -> String {
    let mut current = 0;
    let mut stale = 0;
    for a in accounts {
        if let Account::Local(_, a) = a {
            let limits: Vec<_> = a.limits.iter().filter(|l| !l.local_budget).collect();
            if !limits.is_empty() {
                if limits.iter().all(|l| l.fresh(now)) {
                    current += 1;
                } else {
                    stale += 1;
                }
            }
        }
    }
    format!(
        "Quota: {current} current · {stale} stale · {} unavailable",
        accounts.len().saturating_sub(current + stale)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_pagination_reserves_a_full_pager_below_the_pool() {
        assert_eq!(page_capacity(iced::Size::new(948., 222.), 9), 3);
        assert_eq!(page_capacity(iced::Size::new(948., 344.), 6), 6);
        assert_eq!(page_capacity(iced::Size::new(948., 344.), 9), 3);
        assert_eq!(page_capacity(iced::Size::new(948., 400.), 9), 6);
        let capacity = page_capacity(iced::Size::new(948., 222.), 9);
        let shown: Vec<_> = (0..3).flat_map(|p| page_range(p, 9, capacity)).collect();
        assert_eq!(shown, (0..9).collect::<Vec<_>>());
        assert_eq!(page_range(99, 9, capacity), 6..9);
    }
    #[test]
    fn provider_drilldown_keeps_both_owners_and_never_changes_routing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["app", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("proof.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let original = app.routing_mode();
        let account = crew::Account {
            key: "codex:work".into(),
            id: "work".into(),
            harness: "codex".into(),
            ..Default::default()
        };
        let snapshot = crew::Snapshot {
            accounts: vec![account],
            providers: vec![crew::ProviderUsage {
                harness: "codex".into(),
                accounts: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        app.crew_inventory = Some(snapshot.clone());
        app.private_inventory = Some(snapshot);
        assert_eq!(app.provider_ids(), vec!["codex", "openrouter"]);
        assert_eq!(app.provider_sources("codex").len(), 2);
        app.account_filter = "does not match".into();
        app.account_page = 99;
        let _ = app.update(Message::ProviderAccounts("codex".into()));
        assert_eq!(app.page, Page::Accounts);
        assert!(app.account_filter.is_empty());
        assert_eq!(app.account_page, 0);
        assert_eq!(
            app.all_accounts()
                .iter()
                .filter(|a| a.provider() == "codex")
                .count(),
            2
        );
        for key in [
            "crew:codex:work",
            "private:codex:work",
            "private:codex:work",
        ] {
            let _ = app.update(Message::ProviderAccountLimits(key.into()));
            assert_eq!(app.inspected.as_deref(), Some(key));
            assert_eq!(app.account_tab, accounts::Detail::Limits);
        }
        let _ = app.update(Message::ProviderAccountLimits("crew:codex:forged".into()));
        assert_eq!(app.inspected.as_deref(), Some("private:codex:work"));
        assert_eq!(app.routing_mode(), original);
    }
    #[test]
    fn local_budgets_and_expired_windows_never_claim_current_provider_quota() {
        let now = now_ms();
        let mut a = crew::Account {
            limits: vec![trogdor::usage::Limit {
                label: "Budget".into(),
                used_pct: 10.,
                observed_at: now,
                reset_at: None,
                local_budget: true,
                unconfirmed: false,
            }],
            ..Default::default()
        };
        assert!(coverage(&[Account::Local(false, &a)], now).contains("1 unavailable"));
        assert!(quota_summary(&a, now).contains("unavailable"));
        a.limits[0].local_budget = false;
        a.limits[0].reset_at = Some(now);
        assert!(coverage(&[Account::Local(false, &a)], now).contains("1 stale"));
        assert!(quota_summary(&a, now).contains("last known"));
        a.limits[0].reset_at = Some(now + 60000);
        assert!(coverage(&[Account::Local(false, &a)], now).contains("1 current"));
        assert!(coverage(&[Account::Local(false, &a)], now + 180000).contains("1 stale"));
    }
}
