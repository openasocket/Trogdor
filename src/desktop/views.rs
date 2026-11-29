use super::*;
use appearance::{Colors, compact, hint, page_range, panel, primary, secondary};
use iced::{
    Alignment, Fill, Font,
    widget::{
        Space, button, column, container, image, pick_list, row, scrollable, text, text_editor,
        text_input,
    },
};

impl App {
    pub fn view(&self) -> Element<'_, Message> {
        if self.routing_mode() == RoutingMode::Crew {
            return self.monitoring_view();
        }
        let c = appearance::colors(self.theme);
        let running = self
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
                .width(120)
                .padding([8, 10]),
            button(
                text(if running {
                    "Stop monitor"
                } else {
                    "Start monitor"
                })
                .size(13)
                .font(appearance::font_semibold())
            )
            .padding([9, 14])
            .style(secondary)
            .on_press_maybe(
                (!self.busy && !locked && !self.args.demo).then_some(if running {
                    Message::Stop
                } else {
                    Message::Start
                })
            )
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
            let active = self.setup.is_none() && self.page == page;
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
        } else if self.page == Page::Accounts {
            self.account_tiles(c)
        } else if self.page == Page::Providers {
            self.providers_view(c)
        } else if self.page == Page::Conversation {
            self.continue_view(c)
        } else if let Some(s) = &self.snapshot {
            match self.page {
                Page::Settings => self.settings_view(),
                Page::Usage => self.usage_snapshot().map_or_else(
                    || panel(text("Reading local usage…"), c).height(Fill).into(),
                    |usage| self.usage_view(&usage, c),
                ),
                Page::Accounts => self.account_tiles(c),
                Page::Providers => self.providers_view(c),
                Page::Conversation => self.continue_view(c),
                Page::Routing => self.routing_view(s, c),
                Page::Activity => self.activity_view(s, c),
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
                        hint(
                            compact(message, 83),
                            message,
                            if self.error.is_some() {
                                Colors {
                                    ink: c.negative,
                                    ..c
                                }
                            } else {
                                c
                            },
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
            root_col = root_col.push(container(footer).id("app-footer"));
        }
        let base = container(root_col).padding(16).width(Fill).height(Fill);
        container(self.with_burnination_overlay(base.into(), c))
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
                        ]
                        .spacing(6),
                        accounts::capacity_bar(valid_pct, true, 5.0, c),
                    ]
                    .spacing(4),
                );
            }
            if let Some(note) = &o.note {
                body = body.push(hint(compact(note, 84), note, Colors { ink: c.muted, ..c }));
            }
        }
        if a.observation.as_ref().is_none_or(|o| o.windows.is_empty()) {
            body = body.push(
                text("Sign in, then refresh to check capacity.")
                    .size(13)
                    .color(c.muted),
            );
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
                    .padding(11)
                    .width(Fill)
                ]
                .spacing(6),
                column![
                    appearance::kicker("Switch at % used", c),
                    text_input("1–100", &self.threshold)
                        .on_input(Message::Threshold)
                        .padding(11)
                ]
                .width(148)
                .spacing(6)
            ]
            .spacing(14),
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
                .padding(11)
                .width(Fill)
            ]
            .spacing(6),
            appearance::well_box(
                column![
                    appearance::kicker("Active rule preview", c),
                    text(preview_summary).size(13).color(c.ink),
                ]
                .spacing(4),
                c,
            )
            .padding([10, 12]),
            Space::new().height(Fill),
            row![
                button(
                    text("Save routing rules")
                        .size(13)
                        .font(appearance::font_semibold())
                )
                .padding([10, 14])
                .style(primary)
                .on_press_maybe((!self.busy && valid).then_some(Message::Save)),
                button("Reset")
                    .padding([10, 14])
                    .style(secondary)
                    .on_press_maybe(
                        (!self.busy && self.policy_edited).then_some(Message::ResetRouting)
                    ),
                button(if s.policy.paused {
                    "Resume routing"
                } else {
                    "Pause routing"
                })
                .padding([10, 14])
                .style(secondary)
                .on_press_maybe((!self.busy).then_some(Message::Pause))
            ]
            .spacing(10)
        ]
        .spacing(14);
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
    fn activity_view<'a>(&'a self, s: &'a Snapshot, c: Colors) -> Element<'a, Message> {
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
                .padding([6, 12])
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
                .padding([6, 12])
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
                    column![
                        text("Trogdor handoffs")
                            .size(21)
                            .font(appearance::font_semibold()),
                        text("Account changes with a saved context checkpoint. Delivery and completion are recorded separately.")
                            .size(12)
                            .color(c.muted),
                    ]
                    .spacing(3)
                    .width(Fill),
                    tabs,
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            ]
            .spacing(12);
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
                body = body.push(
                    appearance::rail_card(
                        row![
                            column![
                                row![
                                    hint(compact(&route, 76), route, c),
                                    appearance::status_pill(h.status.to_string(), status_col, c),
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                                text(format!(
                                    "{} · {} prior turns · {} bytes of context",
                                    compact(&h.conversation, 36),
                                    h.completed_turns,
                                    h.context_bytes
                                ))
                                .size(12)
                                .font(Font::MONOSPACE)
                                .color(c.muted),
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
                    .height(72),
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
            return panel(body, c).height(Fill).into();
        }
        let range = page_range(self.event_page, s.events.len(), 4);
        let page = range.start / 4;
        let mut body = column![
            row![
                column![
                    text("Account decisions")
                        .size(21)
                        .font(appearance::font_semibold()),
                    text("Routing selections for new work. Saved context checkpoints live under Context handoffs.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(3)
                .width(Fill),
                tabs,
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(10);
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
        panel(body, c).height(Fill).into()
    }
    pub(super) fn conversation_view(&self, c: Colors) -> Element<'_, Message> {
        let can_send = !self.busy
            && !self.args.demo
            && !self.chat_request.text().trim().is_empty()
            && !self
                .chat_saved
                .as_ref()
                .is_some_and(|s| s.pending.is_some());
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
    let pages = len.div_ceil(size).max(1);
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
