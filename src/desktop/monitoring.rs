use super::*;
use appearance::{Colors, compact, hint, page_range, panel, secondary};
use iced::{
    Alignment, Border, Color, Element, Fill, Font, Length,
    widget::{
        Space, button, column, container, image, pick_list, row, shader, stack, text, tooltip,
    },
};
use trogdor::{
    analytics::{Metrics, finite_non_neg},
    crew,
    valuation::ModelPricing,
};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Detail {
    #[default]
    Usage,
    Routing,
}
pub(super) fn amount(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2}m", n as f64 / 1_000_000.)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.)
    } else {
        n.to_string()
    }
}
pub(super) fn rate(n: f64) -> String {
    amount(finite_non_neg(n).min(u64::MAX as f64).round() as u64)
}
pub(super) fn age(at: i64, now: i64) -> String {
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
pub(super) fn reset(at: Option<i64>, now: i64) -> String {
    match at {
        None => "Reset not reported".into(),
        Some(t) if t <= now => "Reset due · awaiting refresh".into(),
        Some(t) => {
            let mins = t.saturating_sub(now) / 60_000;
            format!("Resets in {}h {}m", mins / 60, mins % 60)
        }
    }
}
fn change_styled(current: u64, prior: u64, c: Colors) -> (String, Color) {
    if prior == 0 {
        if current == 0 {
            ("No change".into(), c.muted)
        } else {
            ("New activity".into(), c.positive)
        }
    } else {
        let pct = (current as f64 / prior as f64 - 1.) * 100.;
        let tone = if pct > 5. {
            c.accent
        } else if pct < -5. {
            c.positive
        } else {
            c.muted
        };
        (format!("{pct:+.0}% vs prior"), tone)
    }
}
fn sub_card<'a>(
    content: impl Into<Element<'a, Message>>,
    c: Colors,
) -> container::Container<'a, Message> {
    appearance::sub_card(content, c)
}
fn swatch<'a>(color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new().width(size).height(size))
        .width(size)
        .height(size)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: (size * 0.35).into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
fn fire_stage_name(intensity: f32, fresh: bool) -> &'static str {
    if !fresh {
        "Stale"
    } else if intensity <= 0.01 {
        "Idle"
    } else if intensity < 0.38 {
        "Embers"
    } else if intensity < 0.63 {
        "Flames"
    } else if intensity < 0.88 {
        "Blaze"
    } else {
        "Full fire"
    }
}
fn metric<'a>(
    label: &str,
    value: String,
    caption: String,
    caption_color: Color,
    c: Colors,
) -> Element<'a, Message> {
    sub_card(
        column![
            appearance::kicker(label, c),
            text(value).size(23).font(appearance::font_mono_bold()),
            text(caption)
                .size(11)
                .font(appearance::font_semibold())
                .color(caption_color)
        ]
        .spacing(3)
        .width(Fill),
        c,
    )
    .width(Length::FillPortion(1))
    .into()
}
pub(super) fn bars<'a>(values: &[u64], height: f32, c: Colors, unit: &str) -> Element<'a, Message> {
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
        let snap = self.crew_snapshot.as_ref();
        let crew_dot = if self.crew_availability.running == Some(true) {
            c.positive
        } else {
            c.muted
        };
        let header = row![
            image(self.wordmark.clone()).width(38).height(38),
            column![
                row![
                    text("TROGDOR")
                        .size(19)
                        .line_height(1.0)
                        .font(appearance::font_mono_bold()),
                    text(icon::TAGLINE)
                        .size(12)
                        .line_height(1.0)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                row![
                    appearance::status_dot(crew_dot, 6.0),
                    text(self.routing_header())
                        .size(11)
                        .line_height(1.0)
                        .color(c.muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(3),
            Space::new().width(Fill),
            self.crew_mode_toggle(),
            pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance)
                .width(120)
                .padding([8, 10]),
            button(text("Refresh").size(13).font(appearance::font_semibold()))
                .padding([9, 14])
                .style(secondary)
                .on_press_maybe((!self.polling).then_some(Message::Refresh))
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(46);
        let mut nav_items = row![].spacing(3).align_y(Alignment::Center);
        for (page, label) in [
            (Page::Usage, "Usage"),
            (Page::Accounts, "Accounts"),
            (Page::Providers, "Providers"),
            (Page::Conversation, "Continue"),
            (Page::Routing, "Routing"),
            (Page::Activity, "Handoffs"),
            (Page::Settings, "Settings"),
        ] {
            let active = self.page == page;
            let target = if page == Page::Conversation {
                Message::OpenChat
            } else {
                Message::Navigate(page)
            };
            nav_items = nav_items.push(
                button(text(label).size(13).font(if active {
                    appearance::font_semibold()
                } else {
                    Font::DEFAULT
                }))
                .padding([7, 13])
                .style(appearance::nav_button(active))
                .on_press(target),
            );
        }
        let mut nav = row![appearance::segmented_track(nav_items, c)]
            .spacing(10)
            .align_y(Alignment::Center);
        let mut providers = vec!["All providers".to_string()];
        if let Some(s) = snap {
            providers.extend(s.providers.iter().map(|p| p.harness.clone()));
        }
        if !matches!(
            self.page,
            Page::Accounts | Page::Providers | Page::Usage | Page::Settings | Page::Conversation
        ) {
            nav = nav.push(Space::new().width(Fill)).push(
                pick_list(
                    providers,
                    Some(self.usage_provider.clone()),
                    Message::UsageProvider,
                )
                .width(164)
                .padding([8, 10]),
            );
        }
        let content = if self.page == Page::Settings {
            self.settings_view()
        } else if self.page == Page::Conversation {
            self.continue_view(c)
        } else if self.page == Page::Usage {
            self.usage_snapshot().map_or_else(
                || {
                    panel(
                        column![
                            text(if self.error.is_some() {
                                "Usage data is unavailable"
                            } else {
                                "Reading local usage…"
                            })
                            .size(24),
                            text(
                                "Trogdor observes local provider logs without changing credentials."
                            )
                            .color(c.muted)
                        ]
                        .spacing(12),
                        c,
                    )
                    .height(Fill)
                    .into()
                },
                |usage| self.usage_view(&usage, c),
            )
        } else if self.page == Page::Accounts {
            self.account_tiles(c)
        } else if self.page == Page::Providers {
            self.providers_view(c)
        } else if self.page == Page::Routing {
            self.crew_routing(snap, c)
        } else {
            match snap {
                Some(s) => match self.page {
                    Page::Settings => self.settings_view(),
                    Page::Usage => self.usage_view(s, c),
                    Page::Accounts => self.account_tiles(c),
                    Page::Providers => self.providers_view(c),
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
        let footer: Option<Element<'_, Message>> = if let Some(e) = &self.error {
            Some(
                row![
                    hint(
                        compact(e, 100),
                        e,
                        Colors {
                            ink: c.negative,
                            ..c
                        },
                    ),
                    Space::new().width(Fill),
                    button("Copy")
                        .padding([3, 8])
                        .style(button::text)
                        .on_press(Message::CopyNotice),
                    button("Dismiss")
                        .padding([3, 10])
                        .style(secondary)
                        .on_press(Message::Dismiss),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            )
        } else {
            self.notice.as_ref().map(|note| {
                row![
                    hint(compact(note, 100), note, Colors { ink: c.accent, ..c }),
                    Space::new().width(Fill),
                    button("Dismiss")
                        .padding([3, 10])
                        .style(secondary)
                        .on_press(Message::Dismiss),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into()
            })
        };
        let mut root_col = column![
            container(header).id("app-header"),
            container(nav).id("app-nav"),
        ]
        .spacing(10);
        if let Some(banner) = self.limit_banner(c) {
            root_col = root_col.push(banner);
        }
        root_col = root_col.push(container(content).id("workspace").height(Fill));
        if let Some(footer) = footer {
            root_col = root_col.push(container(footer).height(28).id("app-footer"));
        }
        let base = container(root_col).padding(16).width(Fill).height(Fill);
        container(self.with_burnination_overlay(base.into(), c))
            .width(Fill)
            .height(Fill)
            .id("viewport")
            .into()
    }
    /// Combine disjoint native/Crew and private Trogdor usage inventories for the Usage page,
    /// flame animation, Dock icon, Settings burn meter, and menu bar.
    pub(super) fn usage_snapshot(&self) -> Option<crew::Snapshot> {
        let crew = self.crew_inventory.as_ref().or_else(|| {
            (self.routing_mode() == RoutingMode::Crew)
                .then_some(self.crew_snapshot.as_ref())
                .flatten()
        });
        let private = self.private_inventory.as_ref().or_else(|| {
            (self.routing_mode() == RoutingMode::Standalone)
                .then_some(self.crew_snapshot.as_ref())
                .flatten()
        });
        if crew.is_none() && private.is_none() {
            return None;
        }
        let crew_keys: BTreeSet<&str> = crew
            .into_iter()
            .flat_map(|s| s.accounts.iter().map(|a| a.key.as_str()))
            .collect();
        let private_keys: BTreeSet<&str> = private
            .into_iter()
            .flat_map(|s| s.accounts.iter().map(|a| a.key.as_str()))
            .collect();
        let mut accounts = Vec::new();
        for (prefix, snap) in [("crew", crew), ("private", private)] {
            let Some(snap) = snap else { continue };
            for a in &snap.accounts {
                let full_key = format!("{prefix}:{}", a.key);
                if self.removed_accounts.contains(&full_key) {
                    continue;
                }
                let mut account = a.clone();
                if crew_keys.contains(a.key.as_str()) && private_keys.contains(a.key.as_str()) {
                    account.key = full_key;
                }
                accounts.push(account);
            }
        }
        let mut providers_map: BTreeMap<String, crew::ProviderUsage> = BTreeMap::new();
        for snap in [crew, private].into_iter().flatten() {
            for p in &snap.providers {
                providers_map
                    .entry(p.harness.clone())
                    .and_modify(|existing| {
                        existing.accounts = existing.accounts.saturating_add(p.accounts);
                        let existing_empty = existing.metrics.observed_at == 0
                            && existing.metrics.last_activity.is_none();
                        let incoming_empty =
                            p.metrics.observed_at == 0 && p.metrics.last_activity.is_none();
                        if existing_empty && !incoming_empty {
                            existing.metrics = p.metrics.clone();
                            existing.unassigned_tokens_24h = p.unassigned_tokens_24h;
                            existing.coverage = p.coverage.clone();
                        } else if !incoming_empty {
                            existing.metrics =
                                Metrics::combine([&existing.metrics, &p.metrics].into_iter());
                            existing.unassigned_tokens_24h = existing
                                .unassigned_tokens_24h
                                .saturating_add(p.unassigned_tokens_24h);
                            if existing.coverage != p.coverage {
                                existing.coverage = "Local & private profile logs".into();
                            }
                        }
                    })
                    .or_insert_with(|| p.clone());
            }
        }
        let providers: Vec<_> = providers_map.into_values().collect();
        let mut metrics = if !providers.is_empty() {
            Metrics::combine(providers.iter().map(|p| &p.metrics))
        } else {
            Metrics::combine([crew, private].into_iter().flatten().map(|s| &s.metrics))
        };
        if metrics.minute_burn.len() < 60 {
            metrics.minute_burn.resize(60, 0);
        }
        if metrics.daily_burn.len() < 7 {
            metrics.daily_burn.resize(7, 0);
        }
        let observed_at = crew
            .map_or(0, |s| s.observed_at)
            .max(private.map_or(0, |s| s.observed_at));
        let mut notices = Vec::new();
        let mut seen_notices = BTreeSet::new();
        for snap in [crew, private].into_iter().flatten() {
            for n in &snap.notices {
                if seen_notices.insert(n.as_str()) {
                    notices.push(n.clone());
                }
            }
        }
        Some(crew::Snapshot {
            observed_at,
            accounts,
            providers,
            metrics,
            handoffs: vec![],
            notices,
            source_files: crew
                .map_or(0, |s| s.source_files)
                .saturating_add(private.map_or(0, |s| s.source_files)),
            bytes_read: crew
                .map_or(0, |s| s.bytes_read)
                .saturating_add(private.map_or(0, |s| s.bytes_read)),
            scan_ms: crew
                .map_or(0, |s| s.scan_ms)
                .saturating_add(private.map_or(0, |s| s.scan_ms)),
        })
    }
    fn selected_metrics<'a>(
        s: &'a crew::Snapshot,
        selected_provider: &str,
        selected_account: &str,
    ) -> &'a Metrics {
        if let Some(a) = s.accounts.iter().find(|a| a.key == selected_account) {
            return &a.metrics;
        }
        s.providers
            .iter()
            .find(|p| p.harness == selected_provider)
            .map_or(&s.metrics, |p| &p.metrics)
    }
    pub(super) fn usage_view(&self, s: &crew::Snapshot, c: Colors) -> Element<'_, Message> {
        let now = now_ms();
        let mut providers = vec!["All providers".to_string()];
        providers.extend(s.providers.iter().map(|p| p.harness.clone()));
        let selected_provider = if providers.iter().any(|p| p == &self.usage_provider) {
            self.usage_provider.as_str()
        } else {
            "All providers"
        };
        let mut accounts = vec!["All accounts".to_string()];
        accounts.extend(
            s.accounts
                .iter()
                .filter(|a| selected_provider == "All providers" || a.harness == selected_provider)
                .map(|a| a.key.clone()),
        );
        let selected_account = if accounts.iter().any(|a| a == &self.usage_account) {
            self.usage_account.as_str()
        } else {
            "All accounts"
        };
        let provider = s
            .accounts
            .iter()
            .find(|a| a.key == selected_account)
            .map(|a| a.harness.as_str())
            .unwrap_or(selected_provider);
        let c = if provider == "All providers" {
            c
        } else {
            appearance::provider_colors(provider, c)
        };
        let m = Self::selected_metrics(s, selected_provider, selected_account);
        let all_selected =
            selected_provider == "All providers" && selected_account == "All accounts";
        let title = if selected_account != "All accounts" {
            selected_account.to_string()
        } else if selected_provider != "All providers" {
            format!("{} usage", appearance::provider_name(selected_provider))
        } else {
            "Across your providers".into()
        };
        let (pace_fresh, pace_velocity, pace_tps, observed_line) = if all_selected {
            let newest = s
                .providers
                .iter()
                .map(|p| p.metrics.observed_at)
                .max()
                .unwrap_or(m.observed_at);
            let any_fresh =
                s.fresh(now) && (s.providers.iter().any(|p| p.metrics.fresh(now)) || m.fresh(now));
            let some_stale = s
                .providers
                .iter()
                .any(|p| p.metrics.observed_at > 0 && !p.metrics.fresh(now));
            let fresh_tps: f64 = if s.fresh(now) && !s.providers.is_empty() {
                s.providers
                    .iter()
                    .filter(|p| p.metrics.fresh(now))
                    .map(|p| finite_non_neg(p.metrics.tokens_per_second))
                    .sum()
            } else if any_fresh {
                finite_non_neg(m.tokens_per_second)
            } else {
                0.0
            };
            let line = format!(
                "Usage observed {}{}",
                age(newest, now),
                if !any_fresh {
                    " · stale"
                } else if some_stale {
                    " · mixed cadence"
                } else {
                    ""
                }
            );
            (any_fresh, s.burn(now), fresh_tps, line)
        } else {
            let fresh = s.fresh(now) && m.fresh(now);
            let line = format!(
                "Usage observed {}{}",
                age(m.observed_at, now),
                if fresh { "" } else { " · stale" }
            );
            (
                fresh,
                finite_non_neg(m.velocity),
                if fresh {
                    finite_non_neg(m.tokens_per_second)
                } else {
                    0.0
                },
                line,
            )
        };
        let models_proj =
            (self.usage_detail == Detail::Routing).then(|| projections::models_value(m));
        let coverage_line = if m.last_activity.is_none() {
            "No usage observed for this selection. Check account source coverage.".to_string()
        } else {
            s.accounts
                .iter()
                .find(|a| a.key == selected_account)
                .map(|a| a.coverage.clone())
                .or_else(|| {
                    s.providers
                        .iter()
                        .find(|p| p.harness == selected_provider)
                        .map(|p| p.coverage.clone())
                })
                .unwrap_or_else(|| {
                    "Local session usage · account ownership verified where available".into()
                })
        };
        let header_bar = row![
            column![
                text(compact(&title, 24)).size(20),
                text(observed_line).size(11).color(c.muted)
            ],
            Space::new().width(Fill),
            pick_list(
                providers,
                Some(selected_provider.to_string()),
                Message::UsageProvider
            )
            .width(142)
            .padding(9),
            pick_list(
                accounts,
                Some(selected_account.to_string()),
                Message::UsageAccount
            )
            .width(188)
            .padding(9)
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let main = if self.usage_detail != Detail::Routing {
            let (d1m, c1m) = change_styled(m.tokens_1m, m.previous_1m, c);
            let (d1h, c1h) = change_styled(m.tokens_1h, m.previous_1h, c);
            let (d24h, c24h) = change_styled(m.tokens_24h, m.previous_24h, c);
            let totals = row![
                metric("Last minute", amount(m.tokens_1m), d1m, c1m, c),
                metric("Last hour", amount(m.tokens_1h), d1h, c1h, c),
                metric("Last 24 hours", amount(m.tokens_24h), d24h, c24h, c)
            ]
            .spacing(10);
            let peak_1h = m.minute_burn.iter().copied().max().unwrap_or(0);
            let avg_1h = if m.minute_burn.is_empty() {
                0
            } else {
                m.minute_burn
                    .iter()
                    .copied()
                    .fold(0u64, u64::saturating_add)
                    / m.minute_burn.len() as u64
            };
            let area_well = container(
                shader(charts::AreaChart {
                    values: m.minute_burn.clone(),
                    theme: self.theme,
                    colors: c,
                })
                .width(Fill)
                .height(Fill),
            )
            .padding([6, 8])
            .height(Fill)
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(c.background.into()),
                border: Border {
                    width: 1.,
                    color: c.line,
                    radius: 8.into(),
                },
                ..Default::default()
            });
            let (y_top, y_mid) = if peak_1h >= 2 {
                (amount(peak_1h), amount(peak_1h / 2))
            } else if peak_1h == 1 {
                (amount(1), String::new())
            } else {
                ("—".into(), String::new())
            };
            let y_axis = container(
                column![
                    Space::new().height(Length::FillPortion(8)),
                    text(y_top)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(Fill)
                        .align_x(Alignment::End),
                    Space::new().height(Length::FillPortion(42)),
                    text(y_mid)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(Fill)
                        .align_x(Alignment::End),
                    Space::new().height(Length::FillPortion(42)),
                    text("0")
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(Fill)
                        .align_x(Alignment::End),
                    Space::new().height(Length::FillPortion(8)),
                ]
                .height(Fill),
            )
            .padding([6, 0])
            .width(44)
            .height(Fill);
            let burn_plot = row![y_axis, area_well]
                .spacing(6)
                .height(Length::FillPortion(2))
                .width(Fill);
            panel(
                column![
                    header_bar,
                    hint(compact(&coverage_line, 82), coverage_line, c),
                    totals,
                    row![
                        text(if s.notices.is_empty() {
                            "TOKEN BURN · LAST HOUR (TOK/M)"
                        } else {
                            "TOKEN BURN · LAST HOUR (TOK/M) · PARTIAL"
                        })
                        .size(10)
                        .color(c.muted),
                        Space::new().width(Fill),
                        text(format!(
                            "Peak {}/m · Avg {}/m",
                            amount(peak_1h),
                            amount(avg_1h)
                        ))
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                    ],
                    burn_plot,
                    row![
                        Space::new().width(50),
                        text("60m ago").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text("30m").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text("Now").size(10).color(c.muted)
                    ],
                    row![
                        text("DAILY USAGE · 7 DAYS").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text(format!("{} tokens", amount(m.tokens_7d)))
                            .size(11)
                            .font(Font::MONOSPACE)
                    ],
                    charts::daily_columns(&m.daily_burn, 44., c),
                    row![
                        text("6d").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text("3d").size(10).color(c.muted),
                        Space::new().width(Fill),
                        text("Last 24h").size(10).color(c.muted)
                    ]
                ]
                .spacing(8),
                c,
            )
            .height(Fill)
        } else {
            let mv = models_proj
                .as_ref()
                .expect("models_value computed for Routing tab");
            let donut_segments: Vec<(Color, f32)> = mv
                .models
                .iter()
                .map(|row| (charts::model_slot_color(row.slot, c), row.share as f32))
                .collect();
            let donut = container(
                stack![
                    shader(charts::DonutChart {
                        segments: donut_segments,
                        theme: self.theme,
                        colors: c,
                    })
                    .width(146)
                    .height(146),
                    container(
                        column![
                            text(amount(mv.total_5h_tokens))
                                .size(18)
                                .font(Font::MONOSPACE),
                            text("5h tokens").size(10).color(c.muted),
                        ]
                        .align_x(Alignment::Center)
                        .spacing(1),
                    )
                    .width(146)
                    .height(146)
                    .center_x(146)
                    .center_y(146),
                ]
                .width(146)
                .height(146),
            )
            .width(156)
            .center_x(156);

            let mut model_rows = column![row![
                text("TOP MODELS · LAST 5H").size(10).color(c.muted),
                Space::new().width(Fill),
                text(format!("{} active", mv.active_model_count))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
            ]]
            .spacing(6)
            .width(Fill);

            if mv.models.is_empty() {
                model_rows = model_rows.push(
                    sub_card(
                        text("No model usage reported in the last 5 hours.")
                            .size(12)
                            .color(c.muted),
                        c,
                    )
                    .width(Fill),
                );
            } else {
                for row_data in &mv.models {
                    let slot_col = charts::model_slot_color(row_data.slot, c);
                    let (pricing_tag, tag_col) = match row_data.pricing {
                        ModelPricing::Priced => ("Priced", c.muted),
                        ModelPricing::LocalFree => ("Local $0", c.positive),
                        ModelPricing::Unpriced => ("Unpriced", c.accent),
                    };
                    let pct_str = format!("{:.0}%", row_data.share * 100.0);
                    model_rows = model_rows.push(
                        column![
                            row![
                                swatch(slot_col, 8.),
                                hint(compact(&row_data.name, 24), row_data.name.clone(), c),
                                Space::new().width(Fill),
                                text(pricing_tag).size(10).color(tag_col),
                                text(format!("{} · {pct_str}", amount(row_data.tokens)))
                                    .size(11)
                                    .font(Font::MONOSPACE),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                            row![
                                charts::rank_bar(row_data.bar_ratio as f32, slot_col, true, 5., c),
                                text(format!(
                                    "{} {}",
                                    row_data.turns,
                                    if row_data.turns == 1 { "turn" } else { "turns" }
                                ))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(c.muted)
                                .width(56)
                                .align_x(Alignment::End),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        ]
                        .spacing(3),
                    );
                }
            }

            let mut value_card_col = column![
                row![
                    text("5H COMPARATIVE VALUE · NET API VS CACHE SAVED")
                        .size(10)
                        .color(c.muted),
                    Space::new().width(Fill),
                    text(format!("Gross ${:.2}", mv.gross_uncached_5h))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                ],
                charts::stacked_bar(
                    &[
                        (c.accent, mv.net_share as f32),
                        (c.positive, mv.savings_share as f32),
                    ],
                    10.,
                    c,
                ),
                row![
                    swatch(c.accent, 8.),
                    text(format!(
                        "API equiv ${:.2} ({:.0}%)",
                        mv.estimated_api_5h,
                        mv.net_share * 100.0
                    ))
                    .size(11)
                    .font(Font::MONOSPACE),
                    Space::new().width(Fill),
                    swatch(c.positive, 8.),
                    text(format!(
                        "Cache saved ${:.2} ({:.0}%)",
                        mv.cache_savings_5h,
                        mv.savings_share * 100.0
                    ))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(c.positive),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(6);
            if let Some(cov) = mv.pricing_coverage {
                value_card_col = value_card_col.push(
                    column![
                        row![
                            text("7D PRICING COVERAGE").size(10).color(c.muted),
                            Space::new().width(Fill),
                            text(format!(
                                "{:.0}% · {} of {} tokens",
                                cov * 100.0,
                                amount(mv.priced_tokens_7d),
                                amount(mv.tokens_7d)
                            ))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                        ],
                        charts::rank_bar(cov as f32, c.accent, true, 5., c),
                    ]
                    .spacing(3),
                );
            }
            let value_card = sub_card(value_card_col, c).width(Fill);

            panel(
                column![
                    header_bar,
                    hint(compact(&coverage_line, 82), coverage_line, c),
                    row![donut, model_rows]
                        .spacing(14)
                        .align_y(Alignment::Center)
                        .height(Fill),
                    value_card,
                ]
                .spacing(8),
                c,
            )
            .height(Fill)
        };

        let tokens_active = self.usage_detail != Detail::Routing;
        let toggle = appearance::segmented_track(
            row![
                button(
                    text("Tokens")
                        .size(13)
                        .font(if tokens_active {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 10])
                .width(Length::FillPortion(1))
                .style(appearance::segment_button(tokens_active))
                .on_press(Message::UsageDetail(Detail::Usage)),
                button(
                    text("Models & value")
                        .size(13)
                        .font(if !tokens_active {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([7, 10])
                .width(Length::FillPortion(1))
                .style(appearance::segment_button(!tokens_active))
                .on_press(Message::UsageDetail(Detail::Routing))
            ]
            .spacing(3),
            c,
        )
        .width(Fill);

        let mut detail = column![toggle].spacing(10);
        if self.usage_detail != Detail::Routing {
            let fire_intensity = if pace_fresh {
                self.fire.intensity(pace_velocity)
            } else {
                0.
            };
            let fire_time = if self.motion { self.elapsed } else { 2.7 };
            let stage = fire_stage_name(fire_intensity, pace_fresh);
            let stage_color = if pace_fresh && fire_intensity > 0.01 {
                c.accent
            } else {
                c.muted
            };
            let stage_pill = appearance::pill(
                stage,
                stage_color,
                appearance::mix(c.surface, stage_color, 0.14),
                appearance::mix(c.border_subtle, stage_color, 0.45),
            );
            let pace_overlay = container(
                column![
                    row![
                        appearance::kicker("15-min pace", c),
                        Space::new().width(Fill),
                        stage_pill,
                    ]
                    .align_y(Alignment::Center),
                    row![
                        text(if pace_fresh {
                            rate(pace_velocity)
                        } else {
                            "—".into()
                        })
                        .size(30)
                        .font(appearance::font_mono_bold()),
                        text("tok/m").size(11).color(c.muted)
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                    Space::new().height(Fill),
                    text(if pace_fresh {
                        format!("{pace_tps:.1} tok/s · 5m avg")
                    } else {
                        "Stale · refresh needed".into()
                    })
                    .size(11)
                    .color(c.muted),
                    text(format!(
                        "Active {} · 5h {}",
                        m.last_activity.map_or("None".into(), |t| age(t, now)),
                        amount(m.tokens_5h)
                    ))
                    .size(10)
                    .color(c.muted),
                ]
                .spacing(4),
            )
            .padding(11)
            .width(Fill)
            .height(122);
            let hearth_bg = if self.theme == DesktopTheme::Paper {
                c.raised
            } else {
                c.well
            };
            let pace_card = container(
                stack![
                    shader(flame::Flame::hearth(
                        fire_time,
                        fire_intensity,
                        self.theme,
                        !self.motion || self.args.capture.is_some(),
                    ))
                    .width(Fill)
                    .height(122),
                    pace_overlay,
                ]
                .width(Fill)
                .height(122),
            )
            .clip(true)
            .width(Fill)
            .style(move |_| container::Style {
                background: Some(hearth_bg.into()),
                border: Border {
                    width: 1.,
                    color: c.border_subtle,
                    radius: 10.into(),
                },
                ..Default::default()
            });

            let (delta_label, delta_color) = change_styled(m.tokens_5h, m.previous_5h, c);
            let activity_strip = sub_card(
                column![
                    appearance::kicker("5h session activity", c),
                    row![
                        column![
                            text(m.turns_5h.to_string())
                                .size(16)
                                .font(appearance::font_mono_bold()),
                            text(if m.turns_5h == 1 { "event" } else { "events" })
                                .size(10)
                                .color(c.muted),
                        ]
                        .width(Length::FillPortion(1)),
                        column![
                            text(m.sessions_5h.to_string())
                                .size(16)
                                .font(appearance::font_mono_bold()),
                            text(if m.sessions_5h == 1 {
                                "session"
                            } else {
                                "sessions"
                            })
                            .size(10)
                            .color(c.muted),
                        ]
                        .width(Length::FillPortion(1)),
                        column![
                            text(delta_label.replace(" vs prior", ""))
                                .size(14)
                                .font(appearance::font_mono_bold())
                                .color(delta_color),
                            text("vs prior 5h").size(10).color(c.muted),
                        ]
                        .align_x(Alignment::End)
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
                c,
            );

            detail = detail
                .push(pace_card)
                .push(self.composition(m, c))
                .push(activity_strip);
        } else {
            let mv = models_proj
                .as_ref()
                .expect("models_value computed for Routing tab");
            let value_pair = row![
                sub_card(
                    column![
                        appearance::kicker("API equiv · 5h", c),
                        text(format!("${:.2}", mv.estimated_api_5h))
                            .size(21)
                            .font(appearance::font_mono_bold()),
                    ]
                    .spacing(3),
                    c,
                )
                .width(Length::FillPortion(1)),
                sub_card(
                    column![
                        appearance::kicker("Cache saved · 5h", c),
                        text(format!("${:.2}", mv.cache_savings_5h))
                            .size(21)
                            .font(appearance::font_mono_bold())
                            .color(c.positive),
                    ]
                    .spacing(3),
                    c,
                )
                .width(Length::FillPortion(1)),
            ]
            .spacing(8);

            let week_card = sub_card(
                row![
                    column![
                        appearance::kicker("API equiv · 7 days", c),
                        text(format!("${:.2}", mv.estimated_api_7d))
                            .size(22)
                            .font(appearance::font_mono_bold()),
                    ]
                    .spacing(3)
                    .width(Fill),
                    column![
                        appearance::kicker("Cache hit", c),
                        text(mv.cache_hit_pct.map_or("—".into(), |v| format!("{v:.0}%")))
                            .size(19)
                            .font(appearance::font_mono_bold())
                            .color(c.positive),
                    ]
                    .align_x(Alignment::End)
                    .spacing(3),
                ]
                .align_y(Alignment::Center),
                c,
            )
            .width(Fill);

            let t = &m.composition_5h;
            let mix_card = sub_card(
                column![
                    row![
                        appearance::kicker("Token mix · 5h", c),
                        Space::new().width(Fill),
                        text(amount(t.total()))
                            .size(11)
                            .font(appearance::font_mono_bold()),
                    ],
                    charts::stacked_bar(
                        &[
                            (c.positive, t.cache_read as f32),
                            (c.accent, t.input as f32),
                            (charts::model_slot_color(2, c), t.output as f32),
                            (c.muted, t.cache_write as f32),
                        ],
                        8.,
                        c,
                    ),
                    row![
                        text(format!("Cache rd {}", amount(t.cache_read)))
                            .size(10)
                            .font(appearance::font_semibold())
                            .color(c.positive),
                        Space::new().width(Fill),
                        text(format!("In {} · Out {}", amount(t.input), amount(t.output)))
                            .size(10)
                            .color(c.muted),
                    ],
                ]
                .spacing(6),
                c,
            )
            .width(Fill);

            let multiplier = if mv.estimated_api_5h > 0.01 && mv.gross_uncached_5h.is_finite() {
                let ratio = mv.gross_uncached_5h / mv.estimated_api_5h;
                if !ratio.is_finite() || ratio < 0.0 {
                    "—".into()
                } else if ratio > 999.0 {
                    ">999×".into()
                } else {
                    format!("{ratio:.1}×")
                }
            } else {
                "—".into()
            };
            let efficiency_card = sub_card(
                column![
                    row![
                        appearance::kicker("Cache leverage · 5h", c),
                        Space::new().width(Fill),
                        text(format!("{} active", mv.models.len()))
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                    ],
                    row![
                        column![
                            text(multiplier)
                                .size(22)
                                .font(appearance::font_mono_bold())
                                .color(c.positive),
                            text("effective value").size(10).color(c.muted),
                        ]
                        .width(Length::FillPortion(1)),
                        column![
                            text(format!("${:.2}", mv.gross_uncached_5h))
                                .size(16)
                                .font(appearance::font_mono_bold()),
                            text(format!("{:.0}% saved via cache", mv.savings_share * 100.0))
                                .size(10)
                                .color(c.muted),
                        ]
                        .align_x(Alignment::End)
                        .width(Length::FillPortion(1)),
                    ]
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
                c,
            )
            .width(Fill);

            detail = detail
                .push(value_pair)
                .push(week_card)
                .push(mix_card)
                .push(efficiency_card);
            if mv
                .models
                .iter()
                .any(|row| matches!(row.pricing, ModelPricing::Unpriced))
            {
                detail = detail.push(
                    text("Unpriced models are excluded from USD estimates.")
                        .size(10)
                        .color(c.muted),
                );
            }
        }
        let unassigned: u64 = s
            .providers
            .iter()
            .filter(|p| selected_provider == "All providers" || p.harness == selected_provider)
            .map(|p| p.unassigned_tokens_24h)
            .fold(0u64, u64::saturating_add);
        if unassigned > 0 {
            detail = detail.push(Space::new().height(Fill)).push(
                text(format!(
                    "{} tokens / 24h have no confirmed account owner; counted once in provider totals.",
                    amount(unassigned)
                ))
                .size(10)
                .color(c.muted),
            );
        }
        row![main, panel(detail, c).width(308).height(Fill)]
            .spacing(14)
            .height(Fill)
            .into()
    }
    fn composition<'a>(&self, m: &Metrics, c: Colors) -> Element<'a, Message> {
        let t = &m.composition_5h;
        let total = t.total();
        let out_color = charts::model_slot_color(2, c);
        let items = [
            ("Cache read", t.cache_read, c.positive),
            ("Input", t.input, c.accent),
            ("Output", t.output, out_color),
            ("Cache write", t.cache_write, c.muted),
        ];
        let mut col = column![
            row![
                text("TOKEN MIX · 5H").size(10).color(c.muted),
                Space::new().width(Fill),
                text(format!("{} tokens", amount(total)))
                    .size(10)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
            ],
            charts::stacked_bar(
                &[
                    (c.positive, t.cache_read as f32),
                    (c.accent, t.input as f32),
                    (out_color, t.output as f32),
                    (c.muted, t.cache_write as f32),
                ],
                9.,
                c,
            ),
        ]
        .spacing(5);
        for (label, n, tone) in items {
            let pct = if total > 0 {
                format!("{:.0}%", n as f64 / total as f64 * 100.0)
            } else {
                "—".into()
            };
            col = col.push(
                row![
                    swatch(tone, 8.),
                    text(label).size(11).width(Fill),
                    text(pct)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted)
                        .width(34),
                    text(amount(n)).size(11).font(Font::MONOSPACE).width(48)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        col.push(
            row![
                sub_card(
                    text(format!(
                        "Cache hit {}",
                        m.cache_hit().map_or("—".into(), |v| format!("{v:.0}%"))
                    ))
                    .size(11)
                    .font(appearance::font_mono_bold())
                    .color(c.positive),
                    c,
                )
                .width(Length::Shrink)
                .padding([4, 9]),
                Space::new().width(Fill),
                tooltip(
                    sub_card(
                        text(format!("Reasoning {}", amount(t.reasoning)))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.muted),
                        c,
                    )
                    .width(Length::Shrink)
                    .padding([4, 9]),
                    text("Reasoning tokens are included inside Output tokens.").size(11),
                    tooltip::Position::Top,
                ),
            ]
            .align_y(Alignment::Center),
        )
        .into()
    }
    fn crew_routing<'a>(
        &'a self,
        s: Option<&'a crew::Snapshot>,
        c: Colors,
    ) -> Element<'a, Message> {
        let mut left = column![
            row![
                column![
                    text("Crew compatibility mode")
                        .size(21)
                        .font(appearance::font_semibold()),
                    text("Trogdor monitors this setup read-only — Crew owns selection, failover, credentials, and shared context.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(3)
                .width(Fill),
                appearance::status_pill(
                    if self.crew_availability.running == Some(true) {
                        "Crew active"
                    } else {
                        "Crew standby"
                    },
                    if self.crew_availability.running == Some(true) {
                        c.positive
                    } else {
                        c.warning
                    },
                    c,
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            appearance::kicker("Provider routing strategies", c),
        ]
        .spacing(12);

        let filtered: Vec<_> = s
            .into_iter()
            .flat_map(|snapshot| &snapshot.providers)
            .filter(|p| self.usage_provider == "All providers" || p.harness == self.usage_provider)
            .take(8)
            .collect();

        if filtered.is_empty() {
            left = left.push(appearance::sub_card(
                column![
                    text("No Crew providers reported yet")
                        .size(15)
                        .font(appearance::font_semibold()),
                    text("Refresh once Crew writes its local inventory, or switch Crew mode OFF to manage private Trogdor accounts.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(4),
                c,
            ));
        } else {
            for pair in filtered.chunks(2) {
                let mut r = row![].spacing(10);
                for p in pair {
                    let pc = appearance::provider_colors(&p.harness, c);
                    let strategies: BTreeSet<_> = s
                        .into_iter()
                        .flat_map(|snapshot| &snapshot.accounts)
                        .filter(|a| a.harness == p.harness)
                        .map(|a| a.strategy.replace('_', " "))
                        .collect();
                    let strat_label = if strategies.is_empty() {
                        "Crew default".into()
                    } else {
                        strategies.into_iter().collect::<Vec<_>>().join(" / ")
                    };
                    let accts = s
                        .into_iter()
                        .flat_map(|snapshot| &snapshot.accounts)
                        .filter(|a| a.harness == p.harness)
                        .count();
                    let card = appearance::rail_card(
                        column![
                            row![
                                text(compact(appearance::provider_name(&p.harness), 22))
                                    .size(14)
                                    .font(appearance::font_semibold())
                                    .color(pc.accent)
                                    .width(Fill),
                                text(format!(
                                    "{accts} {}",
                                    if accts == 1 { "acct" } else { "accts" }
                                ))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
                            ]
                            .align_y(Alignment::Center),
                            text(compact(&strat_label, 34)).size(12).color(c.ink),
                        ]
                        .spacing(5),
                        pc.accent,
                        pc,
                    )
                    .height(66)
                    .width(Length::FillPortion(1));
                    r = r.push(card);
                }
                if pair.len() == 1 {
                    r = r.push(Space::new().width(Length::FillPortion(1)));
                }
                left = left.push(r);
            }
        }

        let mode_ref = appearance::sub_card(
            column![
                appearance::kicker("Mode reference", c),
                column![
                    text("Crew mode (ON)")
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                    text("Read-only dashboard & telemetry. Crew manages credentials and switching.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(2),
                appearance::divider(c),
                column![
                    text("Trogdor mode (OFF)")
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(c.ink),
                    text("Private isolated profiles, custom thresholds, and managed context handoffs.")
                        .size(11)
                        .color(c.muted),
                ]
                .spacing(2),
            ]
            .spacing(8),
            c,
        );

        let right = column![
            self.routing_controls(false),
            Space::new().height(Fill),
            mode_ref,
        ]
        .spacing(12);
        row![
            panel(left, c).height(Fill),
            panel(right, c).width(316).height(Fill)
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }
    fn crew_activity<'a>(&'a self, s: &'a crew::Snapshot, c: Colors) -> Element<'a, Message> {
        let range = page_range(self.event_page, s.handoffs.len(), 3);
        let page = range.start / 3;
        let mut list = column![
            row![
                column![
                    text("Crew handoffs")
                        .size(21)
                        .font(appearance::font_semibold()),
                    text("Recorded account transitions, resume methods, and outcomes — observed without replaying work.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(3)
                .width(Fill),
                appearance::pill(
                    format!("{} recorded", s.handoffs.len()),
                    c.muted,
                    c.raised,
                    c.border_subtle,
                ),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(12);
        for h in s.handoffs.iter().skip(range.start).take(range.len()) {
            let status_col = if h.status.to_lowercase().contains("fail")
                || h.status.to_lowercase().contains("error")
            {
                c.negative
            } else {
                c.positive
            };
            let from_label = if h.from.is_empty() {
                "Unassigned".into()
            } else {
                compact(&h.from, 28)
            };
            let to_label = if h.to.is_empty() {
                "Unassigned".into()
            } else {
                compact(&h.to, 28)
            };
            list = list.push(
                appearance::rail_card(
                    column![
                        row![
                            text(format!("{from_label} → {to_label}"))
                                .size(14)
                                .font(appearance::font_semibold()),
                            Space::new().width(Fill),
                            appearance::status_pill(compact(&h.status, 24), status_col, c),
                            text(age(h.at, now_ms()))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.muted)
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        hint(compact(&h.reason, 96), &h.reason, c),
                        text(format!("Resume: {}", compact(&h.resume_mode, 32)))
                            .size(11)
                            .color(c.muted)
                    ]
                    .spacing(4),
                    status_col,
                    c,
                )
                .height(82),
            );
        }
        if s.handoffs.is_empty() {
            let step_chip = |num: &'static str, label: &'static str| {
                appearance::well_box(
                    row![
                        text(num)
                            .size(11)
                            .font(appearance::font_mono_bold())
                            .color(c.accent),
                        text(label).size(11).color(c.ink),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                    c,
                )
                .padding([5, 9])
                .width(Length::Shrink)
            };
            let empty_card = appearance::sub_card(
                column![
                    text("No Crew handoffs recorded yet")
                        .size(17)
                        .font(appearance::font_semibold()),
                    text("When Crew rotates an active session to another account, the transition and resume summary appear here.")
                        .size(12)
                        .color(c.muted),
                    row![
                        step_chip("1", "Hit limit"),
                        text("→").size(12).color(c.muted),
                        step_chip("2", "Save context"),
                        text("→").size(12).color(c.muted),
                        step_chip("3", "Continue seamlessly"),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    button(
                        text("Open Continue")
                            .size(12)
                            .font(appearance::font_semibold())
                    )
                    .padding([8, 14])
                    .style(appearance::primary)
                    .on_press(Message::OpenChat),
                ]
                .spacing(12),
                c,
            )
            .padding(20)
            .max_width(540);
            list = list.push(
                container(empty_card)
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .center_y(Fill),
            );
        } else {
            list = list.push(Space::new().height(Fill));
        }
        if s.handoffs.len() > 3 {
            list = list.push(super::views::pager_for_monitor(
                page,
                s.handoffs.len(),
                3,
                Message::EventsPage,
                c,
            ));
        }
        panel(list, c).height(Fill).into()
    }
}
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests {
    use super::*;
    fn metrics(now: i64, tokens_24h: u64, velocity: f64) -> Metrics {
        Metrics {
            observed_at: now,
            tokens_24h,
            tokens_7d: tokens_24h,
            velocity,
            minute_burn: vec![10; 60],
            daily_burn: vec![tokens_24h / 7; 7],
            last_activity: (tokens_24h > 0).then_some(now - 1000),
            ..Default::default()
        }
    }
    #[test]
    fn standalone_usage_plumbs_crew_inventory_and_disambiguates_owners_without_zeroing_freshness() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("private")).unwrap();
        let mut args = Args::try_parse_from(["trogdor-desktop", "--standalone"]).unwrap();
        args.capture = Some(dir.path().join("proof.png"));
        args.capture_home = Some(dir.path().into());
        let mut app = App::new(store, args).0;
        let now = now_ms();
        let crew_snap = crew::Snapshot {
            observed_at: now,
            accounts: vec![
                crew::Account {
                    key: "codex:work".into(),
                    id: "work".into(),
                    harness: "codex".into(),
                    metrics: metrics(now, 500, 120.),
                    coverage: "Local logs".into(),
                    ..Default::default()
                },
                crew::Account {
                    key: "antigravity:antigravity-local".into(),
                    id: "antigravity-local".into(),
                    harness: "antigravity".into(),
                    metrics: metrics(now, 800, 200.),
                    coverage: "Local logs".into(),
                    ..Default::default()
                },
            ],
            providers: vec![
                crew::ProviderUsage {
                    harness: "codex".into(),
                    accounts: 1,
                    metrics: metrics(now, 500, 120.),
                    coverage: "Local session logs".into(),
                    ..Default::default()
                },
                crew::ProviderUsage {
                    harness: "antigravity".into(),
                    accounts: 1,
                    metrics: metrics(now, 800, 200.),
                    coverage: "Local session logs".into(),
                    ..Default::default()
                },
            ],
            metrics: metrics(now, 1300, 320.),
            source_files: 12,
            ..Default::default()
        };
        // Standalone private inventory has an imported account with no local logs yet (observed_at == 0).
        let empty_private = crew::Snapshot {
            observed_at: now,
            accounts: vec![crew::Account {
                key: "codex:work".into(),
                id: "work".into(),
                harness: "codex".into(),
                metrics: Metrics::default(),
                coverage: "Private profile logs".into(),
                ..Default::default()
            }],
            providers: vec![crew::ProviderUsage {
                harness: "codex".into(),
                accounts: 1,
                metrics: Metrics::default(),
                coverage: "No local activity observed".into(),
                ..Default::default()
            }],
            metrics: Metrics::default(),
            ..Default::default()
        };
        let _ = app.update(Message::InventoryLoaded(true, Ok(crew_snap), None));
        let _ = app.update(Message::StandaloneUsage(app.mode_epoch, Ok(empty_private)));
        let usage = app.usage_snapshot().expect("unified usage snapshot");
        assert_eq!(usage.metrics.tokens_24h, 1300);
        assert_eq!(usage.metrics.observed_at, now);
        assert!(usage.metrics.fresh(now));
        assert_eq!(usage.providers.len(), 2);
        assert!((app.live_burn() - 320.).abs() < 1e-6);
        let keys: Vec<_> = usage.accounts.iter().map(|a| a.key.as_str()).collect();
        assert!(keys.contains(&"crew:codex:work"));
        assert!(keys.contains(&"private:codex:work"));
        assert!(keys.contains(&"antigravity:antigravity-local"));
        // Removed accounts are excluded from Usage account selection.
        app.removed_accounts.insert("private:codex:work".into());
        let filtered = app.usage_snapshot().unwrap();
        assert!(
            !filtered
                .accounts
                .iter()
                .any(|a| a.key == "private:codex:work")
        );
    }
    #[test]
    fn demo_mode_live_burn_uses_demo_snapshot_without_local_logs() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("demo")).unwrap();
        service::seed_demo(&store).unwrap();
        let mut args = Args::try_parse_from([
            "trogdor-desktop",
            "--data-dir",
            dir.path().join("demo").to_str().unwrap(),
            "--demo",
        ])
        .unwrap();
        args.capture = Some(dir.path().join("demo.png"));
        let mut app = App::new(store.clone(), args).0;
        app.snapshot = Some(store.snapshot(now_ms()).unwrap());
        app.private_inventory = Some(crew::Snapshot::default());
        assert!(app.live_burn() > 0.);
    }
}
