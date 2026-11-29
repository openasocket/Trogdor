use super::*;
use appearance::{Colors, compact, hint, page_range, panel, primary, secondary};
use iced::{
    Alignment, Fill, Font,
    widget::{
        Space, button, column, container, image, pick_list, progress_bar, row, scrollable, text,
        text_editor, text_input,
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
        let header = row![
            image(self.wordmark.clone()).width(42).height(42),
            column![
                text("TROGDOR")
                    .size(22)
                    .line_height(1.0)
                    .font(Font::MONOSPACE),
                text(icon::TAGLINE)
                    .size(12)
                    .line_height(1.0)
                    .color(c.accent),
                text(self.routing_header())
                    .size(11)
                    .line_height(1.0)
                    .color(c.muted)
            ]
            .spacing(0),
            Space::new().width(Fill),
            text(status)
                .size(12)
                .color(if running { c.positive } else { c.muted }),
            self.crew_mode_toggle(),
            pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance)
                .width(132)
                .padding(11),
            button(if running {
                "Stop monitor"
            } else {
                "Start monitor"
            })
            .padding([12, 14])
            .style(secondary)
            .on_press_maybe(
                (!self.busy && !locked && !self.args.demo).then_some(if running {
                    Message::Stop
                } else {
                    Message::Start
                })
            )
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .height(48);
        let mut nav = row![].spacing(6).align_y(Alignment::Center);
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
            nav = nav.push(
                button(text(label).size(14))
                    .padding([12, 14])
                    .on_press_maybe((!locked).then_some(target))
                    .style(move |theme, status| {
                        if active {
                            primary(theme, status)
                        } else {
                            button::text(theme, status)
                        }
                    }),
            );
        }
        nav = nav.push(Space::new().width(Fill)).push(
            button("Setup / import")
                .padding([12, 16])
                .style(secondary)
                .on_press_maybe(
                    (!self.busy && !locked && !self.args.demo).then_some(Message::OpenSetup),
                ),
        );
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
                            text(format!("{:.0}%", w.used_pct))
                                .size(12)
                                .font(Font::MONOSPACE)
                        ]
                        .spacing(6),
                        progress_bar(0.0..=100.0, w.used_pct as f32).girth(4)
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
        let valid = self
            .threshold
            .trim()
            .parse::<f64>()
            .is_ok_and(|n| n.is_finite() && (1.0..=100.0).contains(&n));
        let controls = column![
            row![
                text("Routing rules").size(24),
                Space::new().width(Fill),
                text(if self.policy_edited {
                    "Unsaved changes"
                } else {
                    "Saved"
                })
                .size(12)
                .color(c.muted)
            ]
            .align_y(Alignment::Center),
            text("Choose when the next turn moves to another account.")
                .size(13)
                .color(c.muted),
            row![
                column![
                    text("Allowance").size(12).color(c.muted),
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
                    .padding(12)
                    .width(Fill)
                ]
                .spacing(6),
                column![
                    text("Switch at % used").size(12).color(c.muted),
                    text_input("1–100", &self.threshold)
                        .on_input(Message::Threshold)
                        .padding(12)
                ]
                .width(140)
                .spacing(6)
            ]
            .spacing(16),
            column![
                text("Account selection").size(12).color(c.muted),
                pick_list(
                    [
                        Strategy::FillThenSwitch,
                        Strategy::LeastUsed,
                        Strategy::RoundRobin
                    ],
                    Some(self.strategy),
                    Message::Strategy
                )
                .padding(12)
                .width(Fill)
            ]
            .spacing(6),
            Space::new().height(Fill),
            row![
                button("Save routing rules")
                    .padding(12)
                    .style(primary)
                    .on_press_maybe((!self.busy && valid).then_some(Message::Save)),
                button("Reset").padding(12).style(secondary).on_press_maybe(
                    (!self.busy && self.policy_edited).then_some(Message::ResetRouting)
                ),
                button(if s.policy.paused {
                    "Resume routing"
                } else {
                    "Pause routing"
                })
                .padding(12)
                .style(secondary)
                .on_press_maybe((!self.busy).then_some(Message::Pause))
            ]
            .spacing(10)
        ]
        .spacing(18);
        let controls = if valid {
            controls
        } else {
            controls.push(
                text("Enter a number between 1 and 100.")
                    .size(13)
                    .color(c.negative),
            )
        };
        let order = if s.policy.provider_order.is_empty() {
            "Within each provider".into()
        } else {
            s.policy
                .provider_order
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" → ")
        };
        row![panel(controls,c).height(Fill),panel(column![text("Provider order").size(20),text(order).size(18),
            text("Context only crosses providers you approved. Existing conversations keep their own sharing choices.").size(14).color(c.muted),
            button("Providers & client policies").padding(12).style(primary).on_press(Message::RoutingClients(true)),
            button("Configure provider order").padding(12).style(secondary).on_press_maybe((!self.busy&&!self.args.demo).then_some(Message::ConfigureProviders)),
            Space::new().height(Fill),self.routing_controls(true)
        ].spacing(14),c).width(310).height(Fill)].spacing(14).height(Fill).into()
    }
    fn activity_view<'a>(&'a self, s: &'a Snapshot, c: Colors) -> Element<'a, Message> {
        let tabs = row![
            button("Context handoffs")
                .padding(10)
                .on_press(Message::RoutingDecisions(false))
                .style(if self.routing_decisions {
                    secondary
                } else {
                    primary
                }),
            button("Account decisions")
                .padding(10)
                .on_press(Message::RoutingDecisions(true))
                .style(if self.routing_decisions {
                    primary
                } else {
                    secondary
                }),
        ]
        .spacing(8);
        if !self.routing_decisions {
            let range = page_range(self.event_page, s.handoffs.len(), 3);
            let page = range.start / 3;
            let mut body = column![
                text("Trogdor handoffs").size(24),
                text("Account changes with a saved context checkpoint. Delivery and completion are recorded separately.").size(12).color(c.muted),
                tabs,
            ].spacing(10);
            for h in &s.handoffs[range] {
                let route = format!(
                    "{} · {} → {} · {}",
                    h.from_provider, h.from_account, h.to_provider, h.to_account
                );
                body = body.push(
                    row![
                        column![
                            hint(compact(&route, 85), route, c),
                            text(format!(
                                "{} · {} prior turns · {} bytes of context",
                                h.conversation, h.completed_turns, h.context_bytes
                            ))
                            .size(12)
                            .color(c.muted),
                            text(h.status.to_string()).size(12).color(
                                if h.status == HandoffStatus::ReviewRequired {
                                    c.negative
                                } else {
                                    c.accent
                                }
                            ),
                        ]
                        .spacing(4)
                        .width(Fill),
                        button("Review context")
                            .padding(10)
                            .style(secondary)
                            .on_press_maybe(
                                (!self.busy)
                                    .then(|| Message::ReviewHandoff(h.conversation.clone()))
                            ),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                );
            }
            if s.handoffs.is_empty() {
                body = body.push(text("No managed conversation has changed accounts yet.").size(18))
                    .push(text("Trogdor hands off before the next turn when its routing rules select another eligible account. Saved requests, responses and tool activity go with it.").size(13).color(c.muted))
                    .push(button(if s.accounts.is_empty() {"Connect accounts"} else {"Open conversation"}).padding(12).style(primary)
                        .on_press_maybe((!self.busy && !self.args.demo).then_some(if s.accounts.is_empty() {Message::OpenSetup} else {Message::OpenChat})));
            }
            return panel(
                body.push(Space::new().height(Fill)).push(pager(
                    page,
                    s.handoffs.len(),
                    3,
                    Message::EventsPage,
                    c,
                )),
                c,
            )
            .height(Fill)
            .into();
        }
        let range = page_range(self.event_page, s.events.len(), 4);
        let page = range.start / 4;
        let mut body = column![
            text("Trogdor account decisions").size(24),
            text("Selections for new work. Context delivery is recorded under Context handoffs.")
                .size(13)
                .color(c.muted),
            tabs,
        ]
        .spacing(8);
        for e in &s.events[range] {
            let stamp = chrono::DateTime::from_timestamp_millis(e.at_ms)
                .map(|d| d.format("%H:%M UTC").to_string())
                .unwrap_or_default();
            body = body.push(
                container(
                    row![
                        text(stamp).size(12).font(Font::MONOSPACE).width(90),
                        container(hint(
                            compact(
                                &format!(
                                    "{} → {}",
                                    e.provider,
                                    e.to.as_deref().unwrap_or("waiting")
                                ),
                                35
                            ),
                            format!("{} → {}", e.provider, e.to.as_deref().unwrap_or("waiting")),
                            c
                        ))
                        .width(270),
                        container(hint(compact(&e.reason, 72), &e.reason, c)).width(Fill)
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                )
                .padding(12)
                .height(52),
            );
        }
        if s.events.is_empty() {
            body = body.push(
                text("No routing changes yet. Decisions will appear here as you use Trogdor.")
                    .color(c.muted),
            );
        }
        panel(
            body.push(Space::new().height(Fill)).push(pager(
                page,
                s.events.len(),
                4,
                Message::EventsPage,
                c,
            )),
            c,
        )
        .height(Fill)
        .into()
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
