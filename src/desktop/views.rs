use super::*;
use appearance::{Colors, compact, hint, page_range, panel, primary, secondary};
use iced::{
    Alignment, Fill, Font,
    widget::{
        Space, button, column, container, image, pick_list, row, scrollable, text, text_editor,
        text_input,
    },
};

/// Single shared top-level navigation definition across Trogdor mode and Crew mode.
pub(super) const NAV_TABS: [(Page, &str); 9] = [
    (Page::Usage, "Usage"),
    (Page::Stats, "Stats"),
    (Page::Accounts, "Accounts"),
    (Page::Providers, "Providers"),
    (Page::Resets, "Resets"),
    (Page::Maestro, "Maestro"),
    (Page::Conversation, "Continue"),
    (Page::Routing, "Policies"),
    (Page::Settings, "Settings"),
];

pub(super) fn account_detail_freshness_and_guidance(
    a: &AccountView,
    stale_after_secs: u64,
    now: i64,
) -> (bool, &'static str) {
    let stale_ms = i64::try_from(stale_after_secs)
        .unwrap_or(180)
        .saturating_mul(1_000);
    let obs_fresh = a.observation.as_ref().is_some_and(|o| {
        o.observed_at_ms > 0
            && o.observed_at_ms <= now + 5_000
            && now.saturating_sub(o.observed_at_ms) <= stale_ms
            && o.windows
                .iter()
                .all(|w| w.resets_at_ms.filter(|&r| r > 0).is_none_or(|r| r > now))
    });
    let bar_fresh = matches!(a.readiness, Readiness::Ready | Readiness::Limited) && obs_fresh;
    let empty_guidance = if a.account.authenticated {
        "Signed in · refresh to check current quota capacity."
    } else {
        "Sign in, then refresh to check capacity."
    };
    (bar_fresh, empty_guidance)
}

pub(super) fn routing_signals_well<'a>(
    criteria: &trogdor::routing::ActiveRoutingCriteria,
    c: Colors,
) -> Element<'a, Message> {
    let mut active_row = row![appearance::kicker("Signals", c)]
        .spacing(6)
        .align_y(Alignment::Center);
    for sig in &criteria.active_signals {
        let chip = appearance::pill(
            sig.label.clone(),
            c.positive,
            appearance::mix(c.surface, c.positive, 0.14),
            appearance::mix(c.border_subtle, c.positive, 0.42),
        );
        active_row = active_row.push(appearance::tip(
            chip,
            sig.detail.clone(),
            iced::widget::tooltip::Position::Top,
            c,
        ));
    }
    active_row = active_row
        .push(Space::new().width(Fill))
        .push(text("Fail-closed").size(10).color(c.muted));

    let mut work_row = row![appearance::kicker("Type of work", c)]
        .spacing(5)
        .align_y(Alignment::Center);
    for wt in &criteria.planned_work_types {
        let chip = appearance::pill(wt.label(), c.muted, c.surface, c.border_subtle);
        work_row = work_row.push(appearance::tip(
            chip,
            "Task-type routing criteria arrives with upcoming Crew intelligence.",
            iced::widget::tooltip::Position::Top,
            c,
        ));
    }
    work_row = work_row
        .push(Space::new().width(Fill))
        .push(appearance::pill(
            "Coming with Crew",
            c.accent,
            appearance::mix(c.surface, c.accent, 0.12),
            appearance::mix(c.border_subtle, c.accent, 0.38),
        ));

    appearance::well_box(column![active_row, work_row].spacing(6), c)
        .padding([7, 10])
        .into()
}

pub(super) fn handoff_safeguard_strip<'a>(
    threshold_pct: Option<f64>,
    c: Colors,
) -> Element<'a, Message> {
    let thresh = threshold_pct.map_or("Quota gate".into(), |t| format!("Trigger ≥ {t:.0}%"));
    appearance::well_box(
        row![
            appearance::kicker("Criteria", c),
            appearance::status_pill(thresh, c.warning, c),
            appearance::status_pill("Fenced & redacted", c.positive, c),
            appearance::status_pill("No auto-replay", c.accent, c),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        c,
    )
    .width(iced::Length::Shrink)
    .padding([5, 9])
    .into()
}

impl App {
    pub(crate) fn nav_button_content(
        &self,
        page: Page,
        label: &'static str,
        active: bool,
    ) -> Element<'_, Message> {
        let label = text(label).size(13).font(if active {
            appearance::font_semibold()
        } else {
            Font::DEFAULT
        });
        if page == Page::Settings && self.update_badge_visible() {
            row![
                label,
                appearance::status_dot(appearance::colors(self.theme).accent, 6.0)
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        } else {
            label.into()
        }
    }
    pub fn view(&self) -> Element<'_, Message> {
        if self.flame_fullscreen {
            let c = appearance::colors(self.theme);
            return self.with_burnination_overlay(
                self.with_celebration_overlay(self.fullscreen_flame_view(c), c),
                c,
            );
        }
        if self.routing_mode() == RoutingMode::Crew {
            return self.monitoring_view();
        }
        let c = appearance::colors(self.theme);
        let running = self.embedded.is_some()
            || self
                .snapshot
                .as_ref()
                .is_some_and(Snapshot::service_running);
        let locked = self.setup.as_ref().is_some_and(setup::Setup::is_locked);
        let status = if self.args.demo {
            "Demo accounts"
        } else if running {
            "Monitoring"
        } else {
            "Monitor off"
        };
        let status_color = if self.args.demo {
            c.accent
        } else if running {
            c.positive
        } else {
            c.muted
        };
        let mut header = row![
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
                    appearance::status_dot(status_color, 6.0),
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
            appearance::status_pill(status, status_color, c),
            self.crew_mode_toggle(),
            pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance)
                .style(appearance::pick_list_style)
                .menu_style(appearance::pick_list_menu_style)
                .width(114)
                .padding([7, 10]),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .height(46);
        if !self.args.demo {
            header = header.push(
                button(
                    text(if running {
                        "Stop monitor"
                    } else {
                        "Start monitor"
                    })
                    .size(13)
                    .font(appearance::font_semibold()),
                )
                .padding([9, 14])
                .style(secondary)
                .on_press_maybe((!self.busy && !locked).then_some(if running {
                    Message::Stop
                } else {
                    Message::Start
                })),
            );
        }
        let mut nav_items = row![].spacing(3).align_y(Alignment::Center);
        for (page, label) in NAV_TABS {
            let active = self.setup.is_none() && self.page == page;
            let target = if page == Page::Conversation {
                Message::OpenChat
            } else {
                Message::Navigate(page)
            };
            nav_items = nav_items.push(
                button(self.nav_button_content(page, label, active))
                    .padding([7, 9])
                    .on_press_maybe((!locked).then_some(target))
                    .style(appearance::nav_button(active)),
            );
        }
        let nav = row![
            appearance::segmented_track(nav_items, c),
            Space::new().width(Fill),
            button(
                text("Setup / import")
                    .size(13)
                    .font(appearance::font_semibold())
            )
            .padding([9, 14])
            .style(secondary)
            .on_press_maybe(
                (!self.busy && !locked && !self.args.demo).then_some(Message::OpenSetup),
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let content: Element<'_, Message> = if let Some(setup) = &self.setup {
            setup.view(self.snapshot.as_ref(), c).map(Message::Setup)
        } else if self.page == Page::Settings {
            self.settings_view()
        } else if self.page == Page::Usage {
            self.usage_snapshot().map_or_else(
                || panel(text("Reading local usage…"), c).height(Fill).into(),
                |usage| self.usage_view(&usage, c),
            )
        } else if self.page == Page::Stats {
            self.stats_view(c)
        } else if self.page == Page::Accounts {
            self.account_tiles(c)
        } else if self.page == Page::Providers {
            self.providers_view(c)
        } else if self.page == Page::Resets {
            self.resets_view(c)
        } else if self.page == Page::Maestro {
            self.maestro_view(c)
        } else if self.page == Page::Conversation {
            self.continue_view(c)
        } else if let Some(s) = &self.snapshot {
            match self.page {
                Page::Settings => self.settings_view(),
                Page::Usage => self.usage_snapshot().map_or_else(
                    || panel(text("Reading local usage…"), c).height(Fill).into(),
                    |usage| self.usage_view(&usage, c),
                ),
                Page::Stats => self.stats_view(c),
                Page::Accounts => self.account_tiles(c),
                Page::Providers => self.providers_view(c),
                Page::Resets => self.resets_view(c),
                Page::Maestro => self.maestro_view(c),
                Page::Conversation => self.continue_view(c),
                Page::Routing => self.routing_view(s, c),
            }
        } else {
            panel(
                column![
                    text("Loading accounts…").size(24),
                    text("Your account store stays on this computer.").color(c.muted)
                ]
                .spacing(8),
                c,
            )
            .height(Fill)
            .into()
        };
        let footer: Option<Element<'_, Message>> =
            if let Some(message) = self.error.as_ref().or(self.notice.as_ref()) {
                Some(
                    row![
                        text(if self.error.is_some() {
                            "Attention"
                        } else {
                            "Notice"
                        })
                        .size(12)
                        .color(if self.error.is_some() {
                            c.negative
                        } else {
                            c.positive
                        }),
                        appearance::hint_colored(
                            compact(message, 83),
                            if self.error.is_some() {
                                c.negative
                            } else {
                                c.ink
                            },
                            message,
                            c,
                        ),
                        Space::new().width(Fill),
                        button("Copy")
                            .style(button::text)
                            .on_press(Message::CopyNotice),
                        button("Dismiss")
                            .style(button::text)
                            .on_press(Message::Dismiss),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .height(28)
                    .into(),
                )
            } else if self.busy {
                Some(
                    row![text("Working…").size(11).color(c.muted)]
                        .align_y(Alignment::Center)
                        .height(28)
                        .into(),
                )
            } else {
                None
            };
        let mut root_col = column![container(header).id("app-header")].spacing(10);
        if self.setup.is_none() {
            root_col = root_col.push(container(nav).id("app-nav"));
        }
        if let Some(banner) = self.limit_banner(c).or_else(|| self.reauth_banner(c)) {
            root_col = root_col.push(banner);
        }
        root_col = root_col.push(container(content).id("workspace").height(Fill));
        if let Some(footer) = footer {
            root_col = root_col.push(container(footer).id("app-footer"));
        }
        let base = container(root_col).padding(16).width(Fill).height(Fill);
        container(self.with_burnination_overlay(self.with_celebration_overlay(base.into(), c), c))
            .width(Fill)
            .height(Fill)
            .id("viewport")
            .into()
    }
    pub(super) fn account_detail<'a>(
        &'a self,
        a: &'a AccountView,
        c: Colors,
    ) -> Element<'a, Message> {
        let mut body = column![
            row![
                container(hint(compact(&a.account.id, 24), &a.account.id, c)).width(Fill),
                button("Overview")
                    .padding([7, 8])
                    .style(secondary)
                    .on_press(Message::CloseInspector)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(format!(
                "{} · {} · {} sessions",
                a.account.provider,
                state_label(&a.readiness),
                a.sessions
            ))
            .size(12)
            .color(state_color(&a.readiness, c))
        ]
        .spacing(8);
        let now = now_ms();
        let (bar_fresh, empty_guidance) =
            account_detail_freshness_and_guidance(a, self.effective_policy().stale_after_secs, now);
        if let Some(o) = &a.observation {
            for w in o.windows.iter().take(3) {
                let valid_pct = (w.used_pct.is_finite() && (0.0..=100.0).contains(&w.used_pct))
                    .then_some(w.used_pct);
                body = body.push(
                    column![
                        row![
                            container(hint(
                                match w.key.as_str() {
                                    "five-hour" => "5-hour allowance".into(),
                                    "weekly" => "Weekly allowance".into(),
                                    "local-daily" => "Daily token budget".into(),
                                    _ => compact(&w.label, 29),
                                },
                                &w.label,
                                c
                            ))
                            .width(Fill),
                            text(valid_pct.map_or("Unavailable".into(), |p| format!("{p:.0}%")))
                                .size(12)
                                .font(Font::MONOSPACE)
                                .color(if bar_fresh { c.ink } else { c.muted })
                        ]
                        .spacing(6),
                        accounts::capacity_bar(valid_pct, bar_fresh, 5.0, c),
                    ]
                    .spacing(4),
                );
            }
            if let Some(note) = &o.note {
                body = body.push(appearance::hint_colored(
                    compact(note, 84),
                    c.muted,
                    note,
                    c,
                ));
            }
        }
        if a.observation.as_ref().is_none_or(|o| o.windows.is_empty()) {
            body = body.push(text(empty_guidance).size(13).color(c.muted));
        }
        body = body.push(Space::new().height(Fill));
        let next = if a.readiness == Readiness::Ready && !a.active {
            Some(Message::Select(a.account.id.clone()))
        } else {
            None
        };
        body = body.push(
            button(if a.active {
                "Selected for next turn"
            } else {
                "Use for next turn"
            })
            .padding(12)
            .style(primary)
            .width(Fill)
            .on_press_maybe((!self.busy).then_some(next).flatten()),
        );
        body = body.push(
            row![
                button(if a.account.authenticated {
                    "Re-auth terminal"
                } else {
                    "Launch sign-in"
                })
                .width(Fill)
                .padding(11)
                .style(if a.account.authenticated {
                    secondary
                } else {
                    primary
                })
                .on_press_maybe(
                    (!self.busy && !self.args.demo)
                        .then(|| Message::LaunchLogin(a.account.id.clone()))
                ),
                button("Verify sign-in")
                    .width(Fill)
                    .padding(11)
                    .style(secondary)
                    .on_press_maybe(
                        (!self.busy && !self.args.demo)
                            .then(|| Message::VerifyAuth(a.account.id.clone()))
                    )
            ]
            .spacing(8),
        );
        body = body.push(
            row![
                button("Copy sign-in")
                    .width(Fill)
                    .padding(11)
                    .style(secondary)
                    .on_press_maybe(
                        (!self.args.demo).then(|| Message::Login(a.account.id.clone()))
                    ),
                button(if a.account.enabled { "Pause" } else { "Enable" })
                    .width(Fill)
                    .padding(11)
                    .style(secondary)
                    .on_press_maybe(
                        (!self.busy)
                            .then(|| Message::Toggle(a.account.id.clone(), !a.account.enabled))
                    )
            ]
            .spacing(8),
        );
        if let Some((id, value)) = &self.budget_edit
            && id == &a.account.id
        {
            body = body.push(
                row![
                    text("Daily token budget").size(12).color(c.muted),
                    Space::new().width(Fill),
                    button("Cancel")
                        .padding([4, 8])
                        .style(button::text)
                        .on_press(Message::CancelBudget)
                ]
                .align_y(Alignment::Center)
                .height(28),
            );
            body = body.push(
                row![
                    text_input("24h tokens", value)
                        .padding(12)
                        .on_input(Message::BudgetValue),
                    button("Save").padding(12).style(primary).on_press_maybe(
                        (!self.busy && value.trim().parse::<u64>().is_ok_and(|n| n > 0))
                            .then_some(Message::SaveBudget)
                    )
                ]
                .spacing(8),
            );
        } else {
            body = body.push(
                button(
                    text(
                        a.account
                            .daily_token_limit
                            .map_or("Set daily budget".into(), |n| format!("Daily budget: {n}")),
                    )
                    .size(13),
                )
                .padding(12)
                .width(Fill)
                .style(secondary)
                .on_press_maybe((!self.busy).then(|| Message::EditBudget(a.account.id.clone()))),
            );
        }
        if !self.args.demo && matches!(a.readiness, Readiness::Unknown | Readiness::Stale) {
            body = body.push(
                button("Copy explicit launch")
                    .padding(10)
                    .style(button::text)
                    .on_press(Message::Launch(a.account.id.clone())),
            );
        }
        panel(body, c).height(Fill).into()
    }
    fn routing_view<'a>(&'a self, s: &'a Snapshot, c: Colors) -> Element<'a, Message> {
        if self.client_controls {
            return self.client_policy_view(s, c);
        }
        self.unified_routing_view(c)
    }
    #[allow(dead_code)]
    fn legacy_routing_view<'a>(&'a self, s: &'a Snapshot, c: Colors) -> Element<'a, Message> {
        let parsed_threshold = self
            .threshold
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && (1.0..=100.0).contains(n));
        let valid = parsed_threshold.is_some();
        let preview_summary = format!(
            "When {} reaches {}%, Trogdor picks the next verified account using {}.",
            if self.window == "All windows" {
                "any allowance window"
            } else {
                self.window.as_str()
            },
            parsed_threshold.map_or("—".into(), |n| format!("{n:.0}")),
            self.strategy,
        );
        let controls = column![
            row![
                column![
                    text("Routing rules")
                        .size(21)
                        .font(appearance::font_semibold()),
                    text("Choose when the next turn moves to another eligible account.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(3)
                .width(Fill),
                appearance::status_pill(
                    if self.policy_edited {
                        "Unsaved changes"
                    } else if s.policy.paused {
                        "Routing paused"
                    } else {
                        "Saved"
                    },
                    if self.policy_edited || s.policy.paused {
                        c.warning
                    } else {
                        c.positive
                    },
                    c,
                ),
            ]
            .align_y(Alignment::Center),
            row![
                column![
                    appearance::kicker("Allowance window", c),
                    pick_list(
                        vec![
                            "All windows".to_string(),
                            "five-hour".into(),
                            "weekly".into(),
                            "local-daily".into()
                        ],
                        Some(self.window.clone()),
                        Message::Window
                    )
                    .padding(9)
                    .width(Fill)
                ]
                .spacing(5),
                column![
                    appearance::kicker("Switch at % used", c),
                    text_input("1–100", &self.threshold)
                        .on_input(Message::Threshold)
                        .padding(9)
                ]
                .width(142)
                .spacing(5)
            ]
            .spacing(12),
            column![
                appearance::kicker("Account selection strategy", c),
                pick_list(
                    [
                        Strategy::FillThenSwitch,
                        Strategy::LeastUsed,
                        Strategy::RoundRobin
                    ],
                    Some(self.strategy),
                    Message::Strategy
                )
                .padding(9)
                .width(Fill)
            ]
            .spacing(5),
            {
                let mut preview_policy = s.policy.clone();
                if let Some(pct) = parsed_threshold {
                    preview_policy.threshold_pct = pct;
                }
                preview_policy.strategy = self.strategy;
                let criteria = trogdor::routing::active_criteria(&preview_policy, false);

                let gauge_bar: Element<'_, Message> = if let Some(t) = parsed_threshold {
                    let safe_p = (t.round() as u16).clamp(1, 99);
                    let over_p = 100u16.saturating_sub(safe_p).max(1);
                    let safe_bg = appearance::mix(c.surface, c.positive, 0.28);
                    let over_bg = appearance::mix(c.surface, c.negative, 0.26);
                    container(
                        row![
                            container(Space::new().height(10))
                                .width(iced::Length::FillPortion(safe_p))
                                .height(10)
                                .style(move |_| container::Style {
                                    background: Some(safe_bg.into()),
                                    ..Default::default()
                                }),
                            container(Space::new().width(3).height(10))
                                .width(3)
                                .height(10)
                                .style(move |_| container::Style {
                                    background: Some(c.accent.into()),
                                    ..Default::default()
                                }),
                            container(Space::new().height(10))
                                .width(iced::Length::FillPortion(over_p))
                                .height(10)
                                .style(move |_| container::Style {
                                    background: Some(over_bg.into()),
                                    ..Default::default()
                                }),
                        ]
                        .width(Fill)
                        .height(10),
                    )
                    .clip(true)
                    .width(Fill)
                    .height(10)
                    .style(move |_| container::Style {
                        background: Some(c.well.into()),
                        border: iced::Border {
                            width: 1.0,
                            color: c.border_subtle,
                            radius: 4.into(),
                        },
                        ..Default::default()
                    })
                    .into()
                } else {
                    charts::dashed_track(10., c)
                };

                let mut chain_row = row![].spacing(5).align_y(Alignment::Center);
                if s.policy.provider_order.is_empty() {
                    chain_row = chain_row.push(appearance::pill(
                        "Within provider only",
                        c.muted,
                        c.surface,
                        c.border_subtle,
                    ));
                } else {
                    for (idx, p) in s.policy.provider_order.iter().take(4).enumerate() {
                        let has_ready = s
                            .accounts
                            .iter()
                            .any(|a| a.account.provider == *p && a.readiness == Readiness::Ready);
                        let has_any = s.accounts.iter().any(|a| a.account.provider == *p);
                        let dot_col = if has_ready {
                            c.positive
                        } else if has_any {
                            c.warning
                        } else {
                            c.muted
                        };
                        if idx > 0 {
                            chain_row = chain_row.push(text("→").size(11).color(c.muted));
                        }
                        chain_row = chain_row.push(appearance::status_pill(
                            format!("{}. {}", idx + 1, appearance::provider_name(&p.to_string())),
                            dot_col,
                            c,
                        ));
                    }
                }
                chain_row = chain_row
                    .push(Space::new().width(Fill))
                    .push(appearance::pill(
                        self.strategy.to_string(),
                        c.ink,
                        c.surface,
                        c.line,
                    ));

                appearance::sub_card(
                    column![
                        row![
                            appearance::kicker("Trigger threshold & flow", c),
                            Space::new().width(Fill),
                            text(format!(
                                "{} · switch at {}%",
                                self.window,
                                parsed_threshold.map_or("—".into(), |t| format!("{t:.0}"))
                            ))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(c.accent),
                        ]
                        .align_y(Alignment::Center),
                        gauge_bar,
                        row![
                            text("0%").size(10).font(Font::MONOSPACE).color(c.muted),
                            Space::new().width(Fill),
                            text(preview_summary).size(10).color(c.muted),
                            Space::new().width(Fill),
                            text("100%").size(10).font(Font::MONOSPACE).color(c.muted),
                        ],
                        chain_row,
                        routing_signals_well(&criteria, c),
                    ]
                    .spacing(6),
                    c,
                )
                .padding([9, 11])
            },
            Space::new().height(Fill),
            row![
                button(
                    text("Save routing rules")
                        .size(13)
                        .font(appearance::font_semibold())
                )
                .padding([9, 14])
                .style(primary)
                .on_press_maybe((!self.busy && valid).then_some(Message::Save)),
                button("Reset")
                    .padding([9, 14])
                    .style(secondary)
                    .on_press_maybe(
                        (!self.busy && self.policy_edited).then_some(Message::ResetRouting)
                    ),
                button(if s.policy.paused {
                    "Resume routing"
                } else {
                    "Pause routing"
                })
                .padding([9, 14])
                .style(secondary)
                .on_press_maybe((!self.busy).then_some(Message::Pause))
            ]
            .spacing(10)
        ]
        .spacing(10);
        let controls = if valid {
            controls
        } else {
            controls.push(
                text("Enter a number between 1 and 100.")
                    .size(12)
                    .color(c.negative),
            )
        };
        let order_chips: Element<'_, Message> = if s.policy.provider_order.is_empty() {
            appearance::well_box(text("Within each provider only").size(12).color(c.muted), c)
                .into()
        } else {
            let mut chips = row![].spacing(6).align_y(Alignment::Center);
            for (idx, p) in s.policy.provider_order.iter().enumerate() {
                let pc = appearance::provider_colors(&p.to_string(), c);
                if idx > 0 {
                    chips = chips.push(text("→").size(11).color(c.muted));
                }
                chips = chips.push(appearance::status_pill(
                    format!("{}. {}", idx + 1, appearance::provider_name(&p.to_string())),
                    pc.accent,
                    c,
                ));
            }
            chips.into()
        };
        let ready_count = s
            .accounts
            .iter()
            .filter(|a| a.readiness == Readiness::Ready && s.policy.permits(a.account.provider))
            .count();
        let total_count = s.accounts.len();
        let pool_card = appearance::sub_card(
            column![
                row![
                    appearance::kicker("Pool readiness", c),
                    Space::new().width(Fill),
                    appearance::status_pill(
                        if s.policy.paused {
                            "Paused"
                        } else if ready_count > 0 {
                            "Ready"
                        } else {
                            "Waiting"
                        },
                        if s.policy.paused {
                            c.warning
                        } else if ready_count > 0 {
                            c.positive
                        } else {
                            c.muted
                        },
                        c,
                    ),
                ]
                .align_y(Alignment::Center),
                text(format!("{ready_count} of {total_count} eligible"))
                    .size(16)
                    .font(appearance::font_mono_bold()),
                text(if total_count == 0 {
                    "Connect accounts to enable automatic switching."
                } else if ready_count == 0 {
                    "Refresh capacity readings before automatic routing."
                } else {
                    "Verified accounts ready to catch the next threshold."
                })
                .size(11)
                .color(c.muted),
            ]
            .spacing(5),
            c,
        );
        row![
            panel(controls, c).height(Fill),
            panel(
                column![
                    appearance::kicker("Provider failover order", c),
                    order_chips,
                    text("Context only crosses providers you approved. Existing conversations keep their own sharing choices.")
                        .size(12)
                        .color(c.muted),
                    button(
                        text("Providers & client policies")
                            .size(13)
                            .font(appearance::font_semibold())
                    )
                    .padding([10, 14])
                    .width(Fill)
                    .style(secondary)
                    .on_press(Message::RoutingClients(true)),
                    button("Configure provider order")
                        .padding([10, 14])
                        .width(Fill)
                        .style(secondary)
                        .on_press_maybe(
                            (!self.busy && !self.args.demo).then_some(Message::ConfigureProviders)
                        ),
                    pool_card,
                    Space::new().height(Fill),
                    appearance::divider(c),
                    self.routing_controls(true)
                ]
                .spacing(10),
                c,
            )
            .width(316)
            .height(Fill)
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }
    pub(super) fn standalone_history_body<'a>(
        &'a self,
        s: &'a Snapshot,
        c: Colors,
    ) -> Element<'a, Message> {
        let tabs = appearance::segmented_track(
            row![
                button(
                    text("Context handoffs")
                        .size(12)
                        .font(if !self.routing_decisions {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                )
                .padding([5, 11])
                .on_press(Message::RoutingDecisions(false))
                .style(appearance::segment_button(!self.routing_decisions)),
                button(
                    text("Account decisions")
                        .size(12)
                        .font(if self.routing_decisions {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        })
                )
                .padding([5, 11])
                .on_press(Message::RoutingDecisions(true))
                .style(appearance::segment_button(self.routing_decisions)),
            ]
            .spacing(3),
            c,
        );
        if !self.routing_decisions {
            let range = page_range(self.event_page, s.handoffs.len(), 3);
            let page = range.start / 3;
            let mut body = column![
                row![
                    handoff_safeguard_strip(Some(s.policy.threshold_pct), c),
                    Space::new().width(Fill),
                    tabs,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(8);
            for h in &s.handoffs[range] {
                let route = format!(
                    "{} · {} → {} · {}",
                    h.from_provider, h.from_account, h.to_provider, h.to_account
                );
                let status_col = if h.status == HandoffStatus::ReviewRequired {
                    c.negative
                } else {
                    c.positive
                };
                let cross = h.from_provider != h.to_provider;
                let payload_ratio = (h.context_bytes as f32 / 65_536.0).clamp(0.06, 1.0);
                let payload_kb = if h.context_bytes < 1024 {
                    format!("{} B", h.context_bytes)
                } else {
                    format!("{:.1} KB", h.context_bytes as f64 / 1024.0)
                };
                body = body.push(
                    appearance::rail_card(
                        row![
                            column![
                                row![
                                    hint(compact(&route, 72), route, c),
                                    appearance::status_pill(h.status.to_string(), status_col, c),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                                row![
                                    appearance::pill(
                                        if cross {
                                            "Cross-provider"
                                        } else {
                                            "Same-provider"
                                        },
                                        if cross { c.warning } else { c.accent },
                                        appearance::mix(
                                            c.surface,
                                            if cross { c.warning } else { c.accent },
                                            0.14
                                        ),
                                        appearance::mix(
                                            c.border_subtle,
                                            if cross { c.warning } else { c.accent },
                                            0.42
                                        ),
                                    ),
                                    container(charts::rank_bar(
                                        payload_ratio,
                                        c.accent,
                                        true,
                                        5.,
                                        c
                                    ))
                                    .width(56),
                                    text(payload_kb).size(11).font(Font::MONOSPACE).color(c.ink),
                                    text(format!(
                                        "{} turns · {}",
                                        h.completed_turns,
                                        compact(&h.conversation, 28)
                                    ))
                                    .size(11)
                                    .font(Font::MONOSPACE)
                                    .color(c.muted),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            ]
                            .spacing(5)
                            .width(Fill),
                            button(
                                text("Review context")
                                    .size(12)
                                    .font(appearance::font_semibold())
                            )
                            .padding([8, 12])
                            .style(secondary)
                            .on_press_maybe(
                                (!self.busy)
                                    .then(|| Message::ReviewHandoff(h.conversation.clone()))
                            ),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                        status_col,
                        c,
                    )
                    .height(66),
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
                    .width(iced::Length::Shrink)
                };
                let empty_card = appearance::sub_card(
                    column![
                        text("No context handoffs yet")
                            .size(17)
                            .font(appearance::font_semibold()),
                        text("When an account reaches its threshold, Trogdor harvests the full context and lets you continue on the next eligible account.")
                            .size(12)
                            .color(c.muted),
                        row![
                            step_chip("1", "Hit threshold"),
                            text("→").size(12).color(c.muted),
                            step_chip("2", "Save checkpoint"),
                            text("→").size(12).color(c.muted),
                            step_chip("3", "Resume on next account"),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        button(
                            text(if s.accounts.is_empty() {
                                "Connect accounts"
                            } else {
                                "Open Continue"
                            })
                            .size(12)
                            .font(appearance::font_semibold())
                        )
                        .padding([9, 14])
                        .style(primary)
                        .on_press_maybe((!self.busy).then_some(
                            if s.accounts.is_empty() {
                                (!self.args.demo).then_some(Message::OpenSetup)
                            } else {
                                Some(Message::OpenChat)
                            }
                        ).flatten()),
                    ]
                    .spacing(12),
                    c,
                )
                .padding(20)
                .max_width(540);
                body = body.push(
                    container(empty_card)
                        .width(Fill)
                        .height(Fill)
                        .center_x(Fill)
                        .center_y(Fill),
                );
            } else {
                body = body.push(Space::new().height(Fill));
            }
            if s.handoffs.len() > 3 {
                body = body.push(pager(page, s.handoffs.len(), 3, Message::EventsPage, c));
            }
            return body.height(Fill).into();
        }
        let range = page_range(self.event_page, s.events.len(), 4);
        let page = range.start / 4;
        let mut body = column![
            row![
                text("Routing selections for new work. Saved context checkpoints live under Context handoffs.")
                    .size(12)
                    .color(c.muted)
                    .width(Fill),
                tabs,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(8);
        if !s.events.is_empty() {
            body = body.push(
                container(
                    row![
                        container(appearance::kicker("Time (UTC)", c)).width(90),
                        container(appearance::kicker("Route", c)).width(270),
                        container(appearance::kicker("Reason", c)).width(Fill),
                    ]
                    .spacing(16),
                )
                .padding([4, 12]),
            );
        }
        for e in &s.events[range] {
            let stamp = chrono::DateTime::from_timestamp_millis(e.at_ms)
                .map(|d| d.format("%H:%M UTC").to_string())
                .unwrap_or_default();
            let pc = appearance::provider_colors(&e.provider.to_string(), c);
            body = body.push(
                appearance::sub_card(
                    row![
                        text(stamp)
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(c.muted)
                            .width(90),
                        row![
                            appearance::status_dot(pc.accent, 7.0),
                            hint(
                                compact(
                                    &format!(
                                        "{} → {}",
                                        e.provider,
                                        e.to.as_deref().unwrap_or("waiting")
                                    ),
                                    32
                                ),
                                format!(
                                    "{} → {}",
                                    e.provider,
                                    e.to.as_deref().unwrap_or("waiting")
                                ),
                                c
                            )
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .width(270),
                        container(hint(compact(&e.reason, 72), &e.reason, c)).width(Fill)
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                    c,
                )
                .height(48),
            );
        }
        if s.events.is_empty() {
            body = body.push(
                container(
                    appearance::sub_card(
                        column![
                            text("No routing decisions yet")
                                .size(16)
                                .font(appearance::font_semibold()),
                            text("Account selections and threshold triggers will be logged here as Trogdor routes work.")
                                .size(12)
                                .color(c.muted),
                        ]
                        .spacing(6),
                        c,
                    )
                    .padding(18)
                    .max_width(480),
                )
                .width(Fill)
                .height(Fill)
                .center_x(Fill)
                .center_y(Fill),
            );
        } else {
            body = body.push(Space::new().height(Fill));
        }
        if s.events.len() > 4 {
            body = body.push(pager(page, s.events.len(), 4, Message::EventsPage, c));
        }
        body.height(Fill).into()
    }
    pub(super) fn conversation_view(&self, c: Colors) -> Element<'_, Message> {
        let can_send = !self.busy
            && !self.args.demo
            && !self.chat_request.text().trim().is_empty()
            && self.chat_saved.as_ref().is_none_or(|s| s.pending.is_none());
        let form = column![
            row![
                text("Conversation").size(22),
                Space::new().width(Fill),
                pick_list(ClientKind::ALL, Some(self.chat_client), Message::ChatClient)
                    .padding(8)
            ].spacing(8).align_y(Alignment::Center),
            row![
                column![
                    text("Name").size(12).color(c.muted),
                    text_input("work", &self.chat_id)
                        .padding(8)
                        .on_input(Message::ChatId)
                ]
                .spacing(6),
                column![
                    text("Start with").size(12).color(c.muted),
                    pick_list(
                        Provider::ALL,
                        Some(self.chat_provider),
                        Message::ChatProvider
                    )
                    .padding(8)
                ]
                .spacing(6)
            ]
            .spacing(12),
            column![
                text("Project directory").size(12).color(c.muted),
                text_input("Workspace path", &self.chat_workspace)
                    .padding(8)
                    .on_input(Message::ChatWorkspace)
            ]
            .spacing(6),
            text(self.chat_plan.as_ref().map_or("External app: paste exported context below. The original session stays unchanged.".into(), |p| format!("Proposed: {} · {}\n{}",p.provider,p.account,p.explanation))).size(12).color(c.muted),
            text_editor(&self.chat_request)
                .placeholder("What should we work on?")
                .padding(12)
                .height(Fill)
                .on_action(Message::ChatInput),
            row![
                button(if self.busy { "Working…" } else if self.chat_plan.is_some() { "Confirm & send" } else { "Review route" })
                    .padding(12)
                    .style(primary)
                    .on_press_maybe(can_send.then_some(Message::ChatSend)),
                button("Cancel review").padding(12).style(secondary).on_press_maybe((!self.busy && self.chat_plan.is_some()).then_some(Message::CancelTransfer)),
                button("Load history")
                    .padding(12)
                    .style(secondary)
                    .on_press_maybe((!self.busy).then_some(Message::ChatReview))
            ]
            .spacing(8)
        ]
        .spacing(8);
        let mut history = column![text("Saved context").size(20)].spacing(12);
        if let Some(saved) = &self.chat_saved {
            let allowed = saved
                .allowed_providers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            history = history.push(
                text(format!("Shared with: {allowed}"))
                    .size(12)
                    .color(c.muted),
            );
            let count = saved.turns.len() + usize::from(saved.pending.is_some());
            let page = self.chat_turn_page.min(count.saturating_sub(1));
            let transcript = if let Some(turn) = saved.turns.get(page) {
                format!(
                    "{}YOU\n{}\n\n{} · {}\n{}\n\nREPORTED TOOL ACTIVITY\n{}",
                    turn.handoff.as_ref().map_or(String::new(), |h| format!(
                        "TROGDOR HANDOFF\n{} · {} → {} · {}\n{} · {} prior turns\n\n",
                        h.from_provider,
                        h.from_account,
                        h.to_provider,
                        h.to_account,
                        h.status,
                        h.completed_turns
                    )),
                    turn.request,
                    turn.provider,
                    turn.account,
                    turn.response,
                    serde_json::to_string_pretty(&turn.activity).unwrap_or_default()
                )
            } else if let Some(pending) = &saved.pending {
                format!(
                    "INTERRUPTED TURN · {} · {}\n\n{}\n\nREPORTED TOOL ACTIVITY\n{}",
                    pending.provider,
                    pending.account,
                    pending.request,
                    serde_json::to_string_pretty(&pending.activity).unwrap_or_default()
                )
            } else {
                "No completed turns yet.".into()
            };
            history = history
                .push(
                    scrollable(
                        container(text(transcript).size(13)).padding(iced::padding::right(16)),
                    )
                    .height(Fill),
                )
                .push(pager(page, count, 1, Message::ChatTurnPage, c));
            let action: Element<'_, Message> = if saved.pending.is_some() {
                history=history.push(text("Interrupted turn. Review the workspace and history, then describe what happened in the request box.").size(12).color(c.negative));
                button("Save recovery")
                    .padding(12)
                    .style(primary)
                    .on_press_maybe(
                        (!self.busy && !self.chat_request.text().trim().is_empty())
                            .then_some(Message::ChatRecover),
                    )
                    .into()
            } else {
                let requested = self
                    .snapshot
                    .as_ref()
                    .map(|s| {
                        let source = saved
                            .turns
                            .last()
                            .map_or(self.chat_provider, |t| t.provider);
                        s.policy
                            .client_rule(self.chat_client, source)
                            .targets
                            .iter()
                            .filter(|p| s.policy.permits(**p))
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "no destinations".into());
                button(text(format!("Allow: {requested}")).size(12))
                    .padding(12)
                    .style(secondary)
                    .on_press_maybe((!self.busy).then_some(Message::ChatApprove))
                    .into()
            };
            history = history.push(
                row![
                    action,
                    button("Copy context")
                        .padding(12)
                        .style(secondary)
                        .on_press(Message::ChatCopy)
                ]
                .spacing(8),
            );
        } else {
            history = history.push(
                container(
                    column![
                        text("Your next turn keeps the thread.").size(18),
                        text(if self.chat_review {
                            "No saved history for this conversation yet."
                        } else {
                            "Choose a conversation and load its history, or send the first turn."
                        })
                        .size(14)
                        .color(c.muted)
                    ]
                    .spacing(12),
                )
                .center_y(Fill)
                .height(Fill),
            );
        }
        row![panel(form, c).height(Fill), panel(history, c).height(Fill)]
            .spacing(14)
            .height(Fill)
            .into()
    }
}
fn state_color(state: &Readiness, c: Colors) -> iced::Color {
    match state {
        Readiness::Ready => c.positive,
        Readiness::Limited => c.negative,
        _ => c.muted,
    }
}
fn state_label(state: &Readiness) -> &'static str {
    match state {
        Readiness::Ready => "Ready",
        Readiness::Limited => "At limit",
        Readiness::Disabled => "Paused",
        Readiness::Stale => "Stale reading",
        Readiness::Unknown => "Unknown quota",
    }
}
pub fn pager<'a, M: Clone + 'a>(
    page: usize,
    len: usize,
    size: usize,
    on_page: impl Fn(usize) -> M,
    c: Colors,
) -> Element<'a, M> {
    let pages = if size == 0 {
        1
    } else {
        len.div_ceil(size).max(1)
    };
    container(
        row![
            text(format!("{} items · page {} of {pages}", len, page + 1))
                .size(12)
                .color(c.muted),
            Space::new().width(Fill),
            button(text("Previous").width(Fill).align_x(Alignment::Center))
                .padding(10)
                .height(44)
                .width(92)
                .style(secondary)
                .on_press_maybe((page > 0).then(|| on_page(page - 1))),
            button(text("Next").width(Fill).align_x(Alignment::Center))
                .padding(10)
                .height(44)
                .width(72)
                .style(secondary)
                .on_press_maybe((page + 1 < pages).then(|| on_page(page + 1)))
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .height(44),
    )
    .height(44)
    .id("collection-pager")
    .into()
}

pub(super) fn pager_for_monitor(
    page: usize,
    total: usize,
    size: usize,
    message: fn(usize) -> Message,
    c: Colors,
) -> Element<'static, Message> {
    pager(page, total, size, message, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_detail_marks_stale_observations_muted_and_never_tells_signed_in_users_to_sign_in() {
        let now = 1_800_000_000_000_i64;
        let mk_view = |authenticated: bool, readiness: Readiness, observed_at_ms: i64| {
            let account = trogdor::model::Account {
                id: "claude-work".into(),
                provider: Provider::Claude,
                enabled: true,
                daily_token_limit: None,
                authenticated,
            };
            AccountView {
                account,
                observation: Some(Observation {
                    observed_at_ms,
                    source: "https".into(),
                    windows: vec![trogdor::model::QuotaWindow {
                        key: "weekly".into(),
                        label: "Weekly allowance".into(),
                        used_pct: 64.0,
                        resets_at_ms: Some(now + 3_600_000),
                    }],
                    tokens_24h: 12_000,
                    tokens_per_minute: 0.0,
                    usage_complete: true,
                    quota_complete: true,
                    note: None,
                }),
                readiness,
                active: false,
                sessions: 0,
            }
        };

        // Fresh Ready -> fresh bar; authenticated guidance avoids "Sign in".
        let (fresh_ok, signed_in_msg) = account_detail_freshness_and_guidance(
            &mk_view(true, Readiness::Ready, now - 15_000),
            180,
            now,
        );
        assert!(fresh_ok);
        assert!(signed_in_msg.starts_with("Signed in"));
        assert!(!signed_in_msg.starts_with("Sign in,"));

        // Stale readiness -> muted stale bar (false), even if windows exist.
        let (stale_bar, _) = account_detail_freshness_and_guidance(
            &mk_view(true, Readiness::Stale, now - 600_000),
            180,
            now,
        );
        assert!(!stale_bar);

        // Limited readiness whose observation aged out (> stale_after_secs) -> muted stale bar (false).
        let (aged_limited_bar, _) = account_detail_freshness_and_guidance(
            &mk_view(true, Readiness::Limited, now - 600_000),
            180,
            now,
        );
        assert!(!aged_limited_bar);

        // Unauthenticated account -> tells user to sign in.
        let (_, unauth_msg) = account_detail_freshness_and_guidance(
            &mk_view(false, Readiness::Unknown, now - 15_000),
            180,
            now,
        );
        assert_eq!(unauth_msg, "Sign in, then refresh to check capacity.");
    }
}
