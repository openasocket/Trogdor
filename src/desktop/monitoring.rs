use super::*;
use appearance::{Colors, compact, hint, page_range, panel, primary, secondary};
use iced::{
    Alignment, Element, Fill, Font, Length,
    widget::{
        Space, button, column, container, image, pick_list, progress_bar, row, shader, text,
        tooltip,
    },
};
use trogdor::{analytics::Metrics, crew};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Detail {
    #[default]
    Usage,
    Limits,
    Routing,
}
fn amount(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}m", n as f64 / 1_000_000.)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.)
    } else {
        n.to_string()
    }
}
fn rate(n: f64) -> String {
    amount(n.max(0.).round() as u64)
}
fn age(at: i64, now: i64) -> String {
    if at <= 0 {
        "Not observed".into()
    } else {
        let secs = now.saturating_sub(at).max(0) / 1000;
        if secs < 60 {
            format!("{secs}s ago")
        } else if secs < 3600 {
            format!("{}m ago", secs / 60)
        } else {
            format!("{}h ago", secs / 3600)
        }
    }
}
fn reset(at: Option<i64>, now: i64) -> String {
    match at {
        None => "Reset not reported".into(),
        Some(t) if t <= now => "Reset due · awaiting Crew".into(),
        Some(t) => {
            let mins = (t - now) / 60_000;
            format!("Resets in {}h {}m", mins / 60, mins % 60)
        }
    }
}
fn change(current: u64, prior: u64) -> String {
    if prior == 0 {
        if current == 0 {
            "No change".into()
        } else {
            "New activity".into()
        }
    } else {
        format!(
            "{:+.0}% vs prior",
            (current as f64 / prior as f64 - 1.) * 100.
        )
    }
}
fn metric<'a>(label: &str, value: String, caption: String, c: Colors) -> Element<'a, Message> {
    column![
        text(label.to_string()).size(12).color(c.muted),
        text(value).size(26).font(Font::MONOSPACE),
        text(caption).size(11).color(c.muted)
    ]
    .spacing(3)
    .width(Fill)
    .into()
}
fn bars<'a>(values: &[u64], height: f32, c: Colors, unit: &str) -> Element<'a, Message> {
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let mut chart = row![]
        .spacing(if values.len() > 10 { 2 } else { 8 })
        .height(height);
    for (i, v) in values.iter().copied().enumerate() {
        let h = if v == 0 {
            1.
        } else {
            (height * (v as f32 / max as f32)).max(2.)
        };
        let bar = container(Space::new().height(h))
            .width(Fill)
            .height(h)
            .style(move |_| container::Style {
                background: Some(if v == 0 { c.line } else { c.accent }.into()),
                ..Default::default()
            });
        let col = column![Space::new().height(Fill), bar]
            .width(Length::FillPortion(1))
            .height(height);
        chart = chart.push(tooltip(
            col,
            text(format!(
                "{} {unit} ago · {} tokens",
                values.len() - 1 - i,
                v
            ))
            .size(12),
            tooltip::Position::Top,
        ));
    }
    chart.into()
}
impl App {
    pub fn monitoring_view(&self) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);
        let now = now_ms();
        let snap = self.crew_snapshot.as_ref();
        let status = if self.polling {
            "Reading sources…".into()
        } else {
            snap.map(|s| {
                format!(
                    "{} · {}",
                    if s.fresh(now) { "Observed" } else { "Stale" },
                    age(s.observed_at, now)
                )
            })
            .unwrap_or_else(|| "Connecting to Crew…".into())
        };
        let header = row![
            image(self.wordmark.clone()).width(42).height(42),
            column![
                text("TROGDOR").size(22).font(Font::MONOSPACE),
                text(self.routing_header()).size(11).color(c.accent)
            ]
            .spacing(0),
            Space::new().width(Fill),
            text(status).size(12).color(c.muted),
            pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance)
                .width(132)
                .padding(11),
            button("Refresh")
                .padding([12, 16])
                .style(secondary)
                .on_press_maybe((!self.polling).then_some(Message::Refresh))
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .height(48);
        let mut nav = row![].spacing(6).align_y(Alignment::Center);
        for (page, label) in [
            (Page::Usage, "Usage"),
            (Page::Accounts, "Accounts"),
            (Page::Routing, "Routing"),
            (Page::Activity, "Handoffs"),
            (Page::Settings, "Settings"),
        ] {
            let active = self.page == page;
            nav = nav.push(
                button(text(label).size(14))
                    .padding([12, 18])
                    .style(move |t, s| {
                        if active {
                            primary(t, s)
                        } else {
                            button::text(t, s)
                        }
                    })
                    .on_press(Message::Navigate(page)),
            );
        }
        let mut providers = vec!["All providers".to_string()];
        if let Some(s) = snap {
            providers.extend(s.providers.iter().map(|p| p.harness.clone()));
        }
        nav = nav.push(Space::new().width(Fill)).push(
            pick_list(
                providers,
                Some(self.usage_provider.clone()),
                Message::UsageProvider,
            )
            .width(170)
            .padding(11),
        );
        let content = if self.page == Page::Settings {
            self.settings_view()
        } else if self.page == Page::Routing {
            self.crew_routing(snap, c)
        } else {
            match snap {
                Some(s) => match self.page {
                    Page::Settings => self.settings_view(),
                    Page::Usage => self.usage_view(s, c),
                    Page::Accounts => self.crew_accounts(s, c),
                    Page::Routing | Page::Conversation => self.crew_routing(Some(s), c),
                    Page::Activity => self.crew_activity(s, c),
                },
                None => panel(
                    column![
                        text(if self.error.is_some() {
                            "Crew data is unavailable"
                        } else {
                            "Reading your existing setup…"
                        })
                        .size(24),
                        text("Crew mode is selected. Trogdor observes the existing setup.")
                            .color(c.muted),
                        text("Change the routing engine in Routing or Settings.").color(c.muted)
                    ]
                    .spacing(12),
                    c,
                )
                .height(Fill)
                .into(),
            }
        };
        let footer = if let Some(e) = &self.error {
            hint(
                compact(e, 100),
                e,
                Colors {
                    ink: c.negative,
                    ..c
                },
            )
        } else if let Some(s) = snap {
            let text = format!(
                "Read-only · {} source files · {}ms scan · {}",
                s.source_files,
                s.scan_ms,
                s.notices
                    .first()
                    .map(String::as_str)
                    .unwrap_or("Local usage only; provider quota may include other devices.")
            );
            hint(compact(&text, 116), text, c)
        } else {
            text("Connecting to local sources; no credentials are imported.")
                .size(11)
                .color(c.muted)
                .into()
        };
        container(
            column![
                container(header).id("app-header"),
                container(nav).id("app-nav"),
                container(content).id("workspace").height(Fill),
                container(footer).height(28).id("app-footer")
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Fill)
        .height(Fill)
        .id("viewport")
        .into()
    }
    fn selected_metrics<'a>(&self, s: &'a crew::Snapshot) -> &'a Metrics {
        if let Some(a) = s.accounts.iter().find(|a| a.key == self.usage_account) {
            return &a.metrics;
        }
        s.providers
            .iter()
            .find(|p| p.harness == self.usage_provider)
            .map_or(&s.metrics, |p| &p.metrics)
    }
    pub(super) fn usage_view<'a>(
        &'a self,
        s: &'a crew::Snapshot,
        c: Colors,
    ) -> Element<'a, Message> {
        let m = self.selected_metrics(s);
        let mut accounts = vec!["All accounts".into()];
        accounts.extend(
            s.accounts
                .iter()
                .filter(|a| {
                    self.usage_provider == "All providers" || a.harness == self.usage_provider
                })
                .map(|a| a.key.clone()),
        );
        let title = if self.usage_account != "All accounts" {
            self.usage_account.clone()
        } else if self.usage_provider != "All providers" {
            format!("{} usage", self.usage_provider)
        } else {
            "Across your providers".into()
        };
        let totals = row![
            metric(
                "Last minute",
                amount(m.tokens_1m),
                change(m.tokens_1m, m.previous_1m),
                c
            ),
            metric(
                "Last hour",
                amount(m.tokens_1h),
                change(m.tokens_1h, m.previous_1h),
                c
            ),
            metric(
                "Last 24 hours",
                amount(m.tokens_24h),
                change(m.tokens_24h, m.previous_24h),
                c
            )
        ]
        .spacing(16);
        let main = panel(
            column![
                row![
                    text(title).size(22),
                    Space::new().width(Fill),
                    pick_list(
                        accounts,
                        Some(self.usage_account.clone()),
                        Message::UsageAccount
                    )
                    .width(240)
                    .padding(10)
                ]
                .align_y(Alignment::Center),
                text(if m.last_activity.is_none() {
                    "No usage observed for this selection. Check account source coverage."
                        .to_string()
                } else {
                    s.accounts
                        .iter()
                        .find(|a| a.key == self.usage_account)
                        .map(|a| a.coverage.clone())
                        .or_else(|| {
                            s.providers
                                .iter()
                                .find(|p| p.harness == self.usage_provider)
                                .map(|p| p.coverage.clone())
                        })
                        .unwrap_or_else(|| {
                            "Local session usage · account ownership verified where available"
                                .into()
                        })
                })
                .size(11)
                .color(c.muted),
                totals,
                row![
                    text(if s.notices.is_empty() {
                        "TOKEN BURN · LAST HOUR"
                    } else {
                        "TOKEN BURN · LAST HOUR · PARTIAL HISTORY"
                    })
                    .size(11)
                    .color(c.muted),
                    Space::new().width(Fill),
                    text(format!(
                        "Peak {} / minute",
                        amount(m.minute_burn.iter().copied().max().unwrap_or(0))
                    ))
                    .size(11)
                    .color(c.muted)
                ],
                bars(&m.minute_burn, 80., c, "minutes"),
                row![
                    text("60 minutes ago").size(10).color(c.muted),
                    Space::new().width(Fill),
                    text("Now").size(10).color(c.muted)
                ],
                row![
                    text("DAILY USAGE · 7 DAYS").size(11).color(c.muted),
                    Space::new().width(Fill),
                    text(format!("{} tokens", amount(m.tokens_7d))).size(12)
                ],
                bars(&m.daily_burn, 38., c, "days"),
                row![
                    text("7 days ago").size(10).color(c.muted),
                    Space::new().width(Fill),
                    text("Last 24h").size(10).color(c.muted)
                ]
            ]
            .spacing(10),
            c,
        )
        .height(Fill);
        let toggle = row![
            button("Tokens")
                .padding([10, 12])
                .style(secondary)
                .on_press(Message::UsageDetail(Detail::Usage)),
            button("Models & value")
                .padding([10, 12])
                .style(secondary)
                .on_press(Message::UsageDetail(Detail::Routing))
        ]
        .spacing(6);
        let mut detail = column![toggle].spacing(10);
        if self.usage_detail != Detail::Routing {
            detail = detail
                .push(
                    row![
                        text("15-minute pace").size(20),
                        Space::new().width(Fill),
                        shader(flame::Flame {
                            time: self.elapsed,
                            intensity: if s.fresh(now_ms()) {
                                (m.velocity / 25000.).clamp(0., 1.) as f32
                            } else {
                                0.
                            }
                        })
                        .width(64)
                        .height(26)
                    ]
                    .align_y(Alignment::Center),
                )
                .push(
                    row![
                        text(if s.fresh(now_ms()) {
                            rate(m.velocity)
                        } else {
                            "—".into()
                        })
                        .size(34)
                        .font(Font::MONOSPACE),
                        text("tok / min").size(12).color(c.muted)
                    ]
                    .align_y(Alignment::Center),
                )
                .push(
                    text(format!(
                        "{:.1} tok/s · 5m activity average",
                        m.tokens_per_second
                    ))
                    .size(11)
                    .color(c.muted),
                )
                .push(
                    text("tok/min uses the last 15m of activity")
                        .size(10)
                        .color(c.muted),
                )
                .push(text("Token mix · last 5 hours").size(14))
                .push(self.composition(m, c))
                .push(
                    text(format!(
                        "{} usage events · {} sessions",
                        m.turns_5h, m.sessions_5h
                    ))
                    .size(11)
                    .color(c.muted),
                )
                .push(
                    text(format!(
                        "Last 5h: {} · {}",
                        amount(m.tokens_5h),
                        change(m.tokens_5h, m.previous_5h)
                    ))
                    .size(12),
                )
                .push(
                    text(format!(
                        "Last activity: {}",
                        m.last_activity
                            .map_or("None observed".into(), |t| age(t, now_ms()))
                    ))
                    .size(11)
                    .color(c.muted),
                );
        } else {
            detail = detail.push(text("Top models · last 5h").size(18));
            if m.top_models.is_empty() {
                detail = detail.push(text("No model usage reported").size(12).color(c.muted));
            } else {
                for model in &m.top_models {
                    detail = detail.push(
                        row![
                            hint(compact(&model.model, 23), &model.model, c),
                            Space::new().width(Fill),
                            text(amount(model.tokens)).size(12)
                        ]
                        .spacing(5),
                    );
                }
            }
            detail=detail.push(text(format!("API equivalent · 5h  ${:.2}",m.estimated_api_5h)).size(14)).push(text(format!("API equivalent · 7d  ${:.2}",m.estimated_api_7d)).size(14)).push(text(format!("Cache savings · 5h  ${:.2}",m.cache_savings_5h)).size(14)).push(text(format!("{} of {} tokens priced",amount(m.priced_tokens_7d),amount(m.tokens_7d))).size(11).color(c.muted)).push(text("Estimates use Crew’s pricing rules from Nov 28, 2026. They are not a bill or live vendor prices; unknown models are unpriced.").size(11).color(c.muted));
        }
        let unassigned: u64 = s
            .providers
            .iter()
            .filter(|p| self.usage_provider == "All providers" || p.harness == self.usage_provider)
            .map(|p| p.unassigned_tokens_24h)
            .sum();
        detail=detail.push(Space::new().height(Fill)).push(text(if unassigned>0{format!("{} tokens / 24h have no confirmed account owner; counted once in provider totals.",amount(unassigned))}else{"Local logs measure this device. Missing history is marked in source coverage.".into()}).size(11).color(c.muted));
        row![main, panel(detail, c).width(300).height(Fill)]
            .spacing(14)
            .height(Fill)
            .into()
    }
    fn composition<'a>(&self, m: &Metrics, c: Colors) -> Element<'a, Message> {
        let t = &m.composition_5h;
        let mut col = column![].spacing(5);
        for (label, n) in [
            ("Input", t.input),
            ("Output", t.output),
            ("Cache read", t.cache_read),
            ("Cache write", t.cache_write),
        ] {
            col = col.push(
                row![
                    text(label).size(12).width(82),
                    progress_bar(0.0..=t.total().max(1) as f32, n as f32)
                        .girth(5)
                        .length(Fill),
                    text(amount(n)).size(12).width(48)
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        col.push(
            text(format!(
                "Cache hit {} · reasoning {} (included in output)",
                m.cache_hit().map_or("—".into(), |v| format!("{v:.0}%")),
                amount(t.reasoning)
            ))
            .size(10)
            .color(c.muted),
        )
        .into()
    }
    fn crew_accounts<'a>(&'a self, s: &'a crew::Snapshot, c: Colors) -> Element<'a, Message> {
        let mut rows: Vec<_> = s
            .accounts
            .iter()
            .filter(|a| self.usage_provider == "All providers" || a.harness == self.usage_provider)
            .collect();
        rows.sort_by(|a, b| {
            b.metrics
                .velocity
                .total_cmp(&a.metrics.velocity)
                .then_with(|| a.key.cmp(&b.key))
        });
        let peak = rows
            .iter()
            .map(|a| a.metrics.velocity)
            .fold(1.0_f64, f64::max);
        let range = page_range(self.account_page, rows.len(), 4);
        let page = range.start / 4;
        let mut list = column![
            row![
                text("Accounts").size(22),
                Space::new().width(Fill),
                text(format!("{} observed", rows.len()))
                    .size(12)
                    .color(c.muted)
            ],
            row![
                text("ACCOUNT / SOURCE").size(10).width(Fill),
                text("VELOCITY").size(10).width(80),
                text("24H USE").size(10).width(65)
            ]
            .spacing(8)
        ]
        .spacing(8);
        for a in rows.iter().skip(range.start).take(range.len()) {
            let active = self.inspected.as_deref() == Some(&a.key);
            let row = row![
                column![
                    hint(compact(&a.label, 32), format!("{} · {}", a.label, a.id), c),
                    text(format!("{} · {}", a.harness, a.coverage))
                        .size(10)
                        .color(c.muted)
                ]
                .spacing(4)
                .width(Fill),
                column![
                    text(if s.fresh(now_ms()) && a.metrics.last_activity.is_some() {
                        rate(a.metrics.velocity)
                    } else {
                        "—".into()
                    })
                    .size(16)
                    .font(Font::MONOSPACE),
                    text("tok/min").size(10).color(c.muted)
                ]
                .width(80),
                column![
                    text(if a.metrics.last_activity.is_some() {
                        amount(a.metrics.tokens_24h)
                    } else {
                        "—".into()
                    })
                    .size(14),
                    text(if a.active { "Crew active" } else { &a.health })
                        .size(9)
                        .color(c.muted)
                ]
                .width(65)
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            list = list.push(
                button(
                    column![
                        row,
                        progress_bar(0.0..=peak as f32, a.metrics.velocity as f32).girth(4)
                    ]
                    .spacing(6),
                )
                .padding(10)
                .width(Fill)
                .height(70)
                .style(move |t, s| {
                    if active {
                        primary(t, s)
                    } else {
                        secondary(t, s)
                    }
                })
                .on_press(Message::Inspect(a.key.clone())),
            );
        }
        if rows.is_empty() {
            list = list.push(
                text(
                    "No accounts reported for this provider. Configure them in Crew, then refresh.",
                )
                .color(c.muted),
            );
        }
        list = list
            .push(Space::new().height(Fill))
            .push(super::views::pager_for_monitor(
                page,
                rows.len(),
                4,
                Message::AccountsPage,
                c,
            ));
        let inspector = if let Some(a) = s
            .accounts
            .iter()
            .find(|a| Some(a.key.as_str()) == self.inspected.as_deref())
        {
            self.crew_inspector(a, c)
        } else {
            let mut col = column![
                text("Provider activity").size(20),
                text("Select an account for limits, reset times and routing details.")
                    .size(12)
                    .color(c.muted)
            ]
            .spacing(8);
            let mut providers: Vec<_> = s
                .providers
                .iter()
                .filter(|p| {
                    self.usage_provider == "All providers" || p.harness == self.usage_provider
                })
                .collect();
            providers.sort_by(|a, b| b.metrics.velocity.total_cmp(&a.metrics.velocity));
            let peak = providers
                .iter()
                .map(|p| p.metrics.velocity)
                .fold(1.0_f64, f64::max);
            for p in providers.into_iter().take(8) {
                col = col.push(
                    column![
                        row![
                            text(&p.harness).width(Fill).size(13),
                            text(if s.fresh(now_ms()) && p.metrics.last_activity.is_some() {
                                format!("{} /min", rate(p.metrics.velocity))
                            } else {
                                "—".into()
                            })
                            .size(13)
                        ]
                        .spacing(8),
                        progress_bar(0.0..=peak as f32, p.metrics.velocity as f32).girth(4)
                    ]
                    .spacing(4),
                );
            }
            col = col.push(Space::new().height(Fill)).push(
                text(
                    "Crew remains the only routing engine. No accounts or credentials were copied.",
                )
                .size(12)
                .color(c.muted),
            );
            panel(col, c).width(316).height(Fill).into()
        };
        row![panel(list, c).height(Fill), inspector]
            .spacing(14)
            .height(Fill)
            .into()
    }
    fn crew_inspector<'a>(&'a self, a: &'a crew::Account, c: Colors) -> Element<'a, Message> {
        let mut tabs = row![].spacing(4);
        for (d, label) in [
            (Detail::Usage, "Usage"),
            (Detail::Limits, "Limits"),
            (Detail::Routing, "Details"),
        ] {
            let active = d == self.usage_detail;
            tabs = tabs.push(
                button(label)
                    .padding([10, 12])
                    .style(move |t, s| {
                        if active {
                            primary(t, s)
                        } else {
                            secondary(t, s)
                        }
                    })
                    .on_press(Message::UsageDetail(d)),
            );
        }
        let mut col = column![
            hint(compact(&a.label, 26), &a.label, c),
            text(format!("{} · {}", a.harness, a.health))
                .size(12)
                .color(c.muted),
            tabs
        ]
        .spacing(12);
        match self.usage_detail {
            Detail::Usage => {
                let m = &a.metrics;
                col = col
                    .push(row![
                        metric("Pace", rate(m.velocity), "tokens / minute".into(), c),
                        metric(
                            "24h use",
                            amount(m.tokens_24h),
                            change(m.tokens_24h, m.previous_24h),
                            c
                        )
                    ])
                    .push(text("Seven-day burn").size(12))
                    .push(bars(&m.daily_burn, 50., c, "days"))
                    .push(
                        button("Explore account trends")
                            .padding(12)
                            .width(Fill)
                            .style(secondary)
                            .on_press(Message::UsageAccount(a.key.clone())),
                    );
            }
            Detail::Limits => {
                if let Some(plan) = &a.plan_type {
                    col = col.push(text(format!("Plan · {plan}")).size(12));
                }
                if !a.vendor_source.is_empty() {
                    col = col.push(text(&a.vendor_source).size(11).color(c.muted));
                }
                if a.limits.is_empty() {
                    col = col
                        .push(
                            text("Full provider windows are not published in Crew’s ledger.")
                                .size(13),
                        )
                        .push(text("Crew-reported aggregate").size(12).color(c.muted));
                    if let Some(p) = a.cached_quota {
                        col = col
                            .push(text(format!("{p:.1}% used · cached")).size(24))
                            .push(progress_bar(0.0..=100., p as f32).girth(7))
                            .push(text(reset(a.reset_at, now_ms())).size(12));
                    } else {
                        col = col.push(text("Allowance unavailable").size(20));
                    }
                } else {
                    let range = page_range(self.limits_page, a.limits.len(), 2);
                    for limit in a.limits.iter().skip(range.start).take(range.len()) {
                        col = col
                            .push(
                                text(format!("{} · {:.1}%", limit.label, limit.used_pct)).size(13),
                            )
                            .push(progress_bar(0.0..=100., limit.used_pct as f32).girth(7))
                            .push(
                                text(format!(
                                    "{} · {}observed {}",
                                    reset(limit.reset_at, now_ms()),
                                    if now_ms() - limit.observed_at > 45_000 {
                                        "stale · "
                                    } else {
                                        ""
                                    },
                                    age(limit.observed_at, now_ms())
                                ))
                                .size(10)
                                .color(c.muted),
                            );
                    }
                }
                if a.limits.len() > 2 {
                    let page = self.limits_page.min(a.limits.len().div_ceil(2) - 1);
                    col = col.push(
                        row![
                            button("Previous")
                                .padding(10)
                                .style(secondary)
                                .on_press_maybe(
                                    (page > 0)
                                        .then_some(Message::LimitsPage(page.saturating_sub(1)))
                                ),
                            text(format!("{} / {}", page + 1, a.limits.len().div_ceil(2))).size(12),
                            button("Next").padding(10).style(secondary).on_press_maybe(
                                ((page + 1) * 2 < a.limits.len())
                                    .then_some(Message::LimitsPage(page + 1))
                            )
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    );
                }
                col=col.push(text("Token runway: unavailable without a published capacity. Quota percentage is not a token budget.").size(12).color(c.muted));
            }
            Detail::Routing => {
                col=col.push(text(format!("Crew owns routing · {} live sessions",a.active_sessions)).size(17)).push(text(format!("Strategy: {}",a.strategy.replace('_'," "))).size(13)).push(text(if a.active{"Active account alias"}else{"No active alias confirmed"}).size(12)).push(text(format!("Crew recorded {} tokens",amount(a.crew_tokens))).size(13)).push(text(format!("Crew API-value estimate: {}",a.estimated_api_usd.map_or("Not reported".into(),|v|format!("${v:.2}")))).size(12)).push(text("Estimate from Crew, not a bill. Source period and model pricing follow Crew’s collector.").size(11).color(c.muted));
            }
        }
        col = col.push(Space::new().height(Fill)).push(
            text(format!(
                "{} · Crew updated {}",
                a.coverage,
                age(a.updated_at, now_ms())
            ))
            .size(11)
            .color(c.muted),
        );
        panel(col, c).width(316).height(Fill).into()
    }
    fn crew_routing<'a>(
        &'a self,
        s: Option<&'a crew::Snapshot>,
        c: Colors,
    ) -> Element<'a, Message> {
        let mut left=column![text("Crew compatibility mode").size(24),text("Trogdor monitors this setup without changing it.").size(14).color(c.muted),text("Account selection, failover, credentials, shared context and active aliases remain managed by Crew.").size(14),text("Provider routing").size(17)].spacing(16);
        for p in s
            .into_iter()
            .flat_map(|snapshot| &snapshot.providers)
            .filter(|p| self.usage_provider == "All providers" || p.harness == self.usage_provider)
            .take(8)
        {
            let strategies: BTreeSet<_> = s
                .into_iter()
                .flat_map(|snapshot| &snapshot.accounts)
                .filter(|a| a.harness == p.harness)
                .map(|a| a.strategy.replace('_', " "))
                .collect();
            left = left.push(
                row![
                    text(&p.harness).width(110).size(14),
                    text(strategies.into_iter().collect::<Vec<_>>().join(" / "))
                        .size(12)
                        .color(c.muted)
                ]
                .spacing(12),
            );
        }
        let right = column![self.routing_controls(false), Space::new().height(Fill),
            text("Crew’s saved strategies are shown here. Process presence does not confirm router health.").size(12).color(c.muted)].spacing(16);
        row![
            panel(left, c).height(Fill),
            panel(right, c).width(316).height(Fill)
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }
    fn crew_activity<'a>(&'a self, s: &'a crew::Snapshot, c: Colors) -> Element<'a, Message> {
        let range = page_range(self.event_page, s.handoffs.len(), 4);
        let page = range.start / 4;
        let mut list=column![text("Crew handoffs").size(24),text("The recorded transition, resume method and outcome — observed without replaying work.").size(12).color(c.muted)].spacing(14);
        for h in s.handoffs.iter().skip(range.start).take(range.len()) {
            list = list.push(
                column![
                    row![
                        text(format!(
                            "{} → {}",
                            if h.from.is_empty() {
                                "Unassigned"
                            } else {
                                &h.from
                            },
                            if h.to.is_empty() { "Unassigned" } else { &h.to }
                        ))
                        .size(15),
                        Space::new().width(Fill),
                        text(age(h.at, now_ms())).size(11).color(c.muted)
                    ],
                    hint(compact(&h.reason, 90), &h.reason, c),
                    text(format!("{} · {}", h.resume_mode, h.status))
                        .size(11)
                        .color(c.muted)
                ]
                .spacing(5),
            );
        }
        if s.handoffs.is_empty() {
            list = list.push(text("No handoffs recorded yet").size(20)).push(
                text("Crew’s next recorded account transition will appear here.").color(c.muted),
            );
        }
        list = list
            .push(Space::new().height(Fill))
            .push(super::views::pager_for_monitor(
                page,
                s.handoffs.len(),
                4,
                Message::EventsPage,
                c,
            ));
        panel(list, c).height(Fill).into()
    }
}
use std::collections::BTreeSet;
