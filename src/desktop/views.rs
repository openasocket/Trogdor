use super::*;
use appearance::{Colors, PAGE_SIZE, compact, hint, page_range, panel, primary, secondary};
use iced::{
    Alignment, Fill, Font,
    widget::{
        Space, button, checkbox, column, container, image, pick_list, progress_bar, row,
        scrollable, shader, text, text_editor, text_input,
    },
};

impl App {
    pub fn view(&self) -> Element<'_, Message> {
        if self.crew_locations.is_some() {
            return self.monitoring_view();
        }
        let c = appearance::colors(self.theme);
        let running = self
            .snapshot
            .as_ref()
            .is_some_and(Snapshot::service_running);
        let locked = self.setup.as_ref().is_some_and(|s| s.busy);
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
                text("TROGDOR").size(22).font(Font::MONOSPACE),
                text("Account control").size(11).color(c.muted)
            ]
            .spacing(0),
            Space::new().width(Fill),
            text(status)
                .size(12)
                .color(if running { c.positive } else { c.muted }),
            text("Theme").size(12).color(c.muted),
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
            (Page::Conversation, "Conversation"),
            (Page::Routing, "Routing"),
            (Page::Activity, "Activity"),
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
        } else if let Some(s) = &self.snapshot {
            match self.page {
                Page::Settings => self.settings_view(),
                Page::Usage => self.crew_snapshot.as_ref().map_or_else(
                    || panel(text("Reading local usage…"), c).height(Fill).into(),
                    |usage| self.usage_view(usage, c),
                ),
                Page::Accounts => self.accounts_view(s, c),
                Page::Conversation => self.conversation_view(c),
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
        let mut footer = row![].spacing(8).align_y(Alignment::Center).height(28);
        if let Some(message) = self.error.as_ref().or(self.notice.as_ref()) {
            footer = footer
                .push(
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
                )
                .push(hint(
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
                ))
                .push(Space::new().width(Fill))
                .push(
                    button("Copy")
                        .style(button::text)
                        .on_press(Message::CopyNotice),
                )
                .push(
                    button("Dismiss")
                        .style(button::text)
                        .on_press(Message::Dismiss),
                );
        } else {
            footer = footer.push(text(if self.busy { "Working… your current task stays active when you switch views." } else { "Context follows managed turns. Running native sessions stay on their current account." }).size(11).color(c.muted));
        }
        container(
            column![
                container(header).id("app-header"),
                container(nav).id("app-nav"),
                container(content).id("workspace").height(Fill),
                container(footer).id("app-footer")
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Fill)
        .height(Fill)
        .id("viewport")
        .into()
    }
    fn accounts_view<'a>(&'a self, s: &'a Snapshot, c: Colors) -> Element<'a, Message> {
        let filter = self.account_filter.to_lowercase();
        let accounts: Vec<_> = s
            .accounts
            .iter()
            .filter(|a| {
                format!("{} {} {}", a.account.id, a.account.provider, a.readiness)
                    .to_lowercase()
                    .contains(&filter)
            })
            .collect();
        let range = page_range(self.account_page, accounts.len(), PAGE_SIZE);
        let page = range.start / PAGE_SIZE;
        let ready = s
            .accounts
            .iter()
            .filter(|a| a.readiness == Readiness::Ready)
            .count();
        let mut list = column![
            row![
                text("Accounts").size(24),
                Space::new().width(Fill),
                text(format!("{ready}/{} ready", s.accounts.len()))
                    .size(13)
                    .color(c.muted)
            ]
            .align_y(Alignment::Center),
            row![
                text_input("Find an account or provider…", &self.account_filter)
                    .on_input(Message::Filter)
                    .padding(12),
                button("Refresh")
                    .padding(12)
                    .style(secondary)
                    .on_press_maybe((!self.busy && !self.args.demo).then_some(Message::Refresh)),
                button("Add account")
                    .padding(12)
                    .style(primary)
                    .on_press_maybe((!self.busy && !self.args.demo).then_some(Message::AddForm))
            ]
            .spacing(8),
            row![
                text("ACCOUNT").size(11).width(Fill),
                text("PROVIDER").size(11).width(62),
                text("STATUS").size(11).width(100),
                text("USED").size(11).width(70)
            ]
            .spacing(12)
        ]
        .spacing(6);
        if accounts.is_empty() {
            list = list.push(
                container(
                    column![
                        text(if s.accounts.is_empty() {
                            "Bring your accounts together"
                        } else {
                            "No matching accounts"
                        })
                        .size(21),
                        text(if s.accounts.is_empty() {
                            "Import an existing Crew setup or connect your first account."
                        } else {
                            "Try an account name, provider, or status."
                        })
                        .size(14)
                        .color(c.muted),
                        button(if s.accounts.is_empty() {
                            "Set up accounts"
                        } else {
                            "Clear search"
                        })
                        .padding(12)
                        .on_press_maybe((!self.args.demo).then_some(if s.accounts.is_empty() {
                            Message::OpenSetup
                        } else {
                            Message::Filter(String::new())
                        }))
                    ]
                    .spacing(14),
                )
                .center_y(Fill)
                .height(Fill),
            );
        } else {
            for a in accounts[range.clone()].iter() {
                let color = state_color(&a.readiness, c);
                let used = a
                    .observation
                    .as_ref()
                    .and_then(|o| o.windows.iter().map(|w| w.used_pct).reduce(f64::max));
                let status = if a.active && a.readiness == Readiness::Ready {
                    "Next up"
                } else {
                    state_label(&a.readiness)
                };
                let selected = self.inspected.as_deref() == Some(a.account.id.as_str());
                list = list.push(
                    button(
                        row![
                            container(hint(compact(&a.account.id, 26), &a.account.id, c))
                                .width(Fill),
                            text(a.account.provider.to_string())
                                .size(12)
                                .color(c.muted)
                                .width(62),
                            text(status).size(12).color(color).width(100),
                            text(used.map_or("—".into(), |n| format!("{n:.0}%")))
                                .size(13)
                                .font(Font::MONOSPACE)
                                .width(70)
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .padding([12, 10])
                    .width(Fill)
                    .height(46)
                    .on_press(Message::Inspect(a.account.id.clone()))
                    .style(move |_, status| button::Style {
                        background: Some(
                            if selected || matches!(status, button::Status::Hovered) {
                                c.raised
                            } else {
                                c.surface
                            }
                            .into(),
                        ),
                        text_color: c.ink,
                        border: iced::Border {
                            radius: 6.into(),
                            width: if selected { 1. } else { 0. },
                            color: c.accent,
                        },
                        ..Default::default()
                    }),
                );
            }
            list = list.push(Space::new().height(Fill));
        }
        list = list.push(pager(
            page,
            accounts.len(),
            PAGE_SIZE,
            Message::AccountsPage,
            c,
        ));
        let inspector = match self
            .inspected
            .as_ref()
            .and_then(|id| s.accounts.iter().find(|a| &a.account.id == id))
        {
            Some(a) => self.account_detail(a, c),
            None => {
                let fire: Element<'_, Message> = if s.burn() > 0. {
                    shader(flame::Flame {
                        time: self.elapsed,
                        intensity: (s.burn() / 25000.).min(1.) as f32,
                    })
                    .width(Fill)
                    .height(90)
                    .into()
                } else {
                    container(text("No recent token activity").size(12).color(c.muted))
                        .center_x(Fill)
                        .center_y(90)
                        .into()
                };
                panel(
                    column![
                        text(if s.policy.paused {
                            "Routing paused"
                        } else if ready == 0 {
                            "Waiting for capacity"
                        } else {
                            "Ready for the next turn"
                        })
                        .size(20),
                        text("Select an account to see its allowances and actions.")
                            .size(13)
                            .color(c.muted),
                        Space::new().height(Fill),
                        text("TOKEN BURN / MIN").size(11).color(c.muted),
                        text(format!("{:.1}k", s.burn() / 1000.))
                            .size(36)
                            .font(Font::MONOSPACE),
                        container(fire).style(|_| container::Style {
                            background: Some(iced::Color::from_rgb8(17, 21, 27).into()),
                            border: iced::Border {
                                radius: 8.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                        text("5-minute average · local usage")
                            .size(11)
                            .color(c.muted),
                        checkbox(self.motion)
                            .label("Animate fire")
                            .on_toggle(Message::Motion),
                        text(format!(
                            "{} running sessions",
                            s.accounts.iter().map(|a| a.sessions).sum::<usize>()
                        ))
                        .size(12)
                        .color(c.muted)
                    ]
                    .spacing(12),
                    c,
                )
                .height(Fill)
                .into()
            }
        };
        row![
            panel(list, c).height(Fill),
            container(inspector).width(316).height(Fill)
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }
    fn account_detail<'a>(&'a self, a: &'a AccountView, c: Colors) -> Element<'a, Message> {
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
                button("Copy sign-in")
                    .width(Fill)
                    .padding(12)
                    .style(secondary)
                    .on_press_maybe(
                        (!self.args.demo).then(|| Message::Login(a.account.id.clone()))
                    ),
                button(if a.account.enabled { "Pause" } else { "Enable" })
                    .width(Fill)
                    .padding(12)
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
            text(if valid {
                "Limits apply to new turns. Active work is never replayed."
            } else {
                "Enter a number between 1 and 100."
            })
            .size(13)
            .color(if valid { c.muted } else { c.negative }),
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
            button("Configure providers").padding(12).style(secondary).on_press_maybe((!self.busy&&!self.args.demo).then_some(Message::ConfigureProviders)),
            Space::new().height(Fill),text("Appearance").size(16),checkbox(self.motion).label("Animate token burn").on_toggle(Message::Motion),
            text("Turn this off for a still flame and fewer redraws.").size(12).color(c.muted)
        ].spacing(14),c).width(310).height(Fill)].spacing(14).height(Fill).into()
    }
    fn activity_view<'a>(&'a self, s: &'a Snapshot, c: Colors) -> Element<'a, Message> {
        let range = page_range(self.event_page, s.events.len(), 5);
        let page = range.start / 5;
        let mut body = column![
            text("Routing activity").size(24),
            text("Why an account changed, and where the next turn will go.")
                .size(13)
                .color(c.muted)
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
                5,
                Message::EventsPage,
                c,
            )),
            c,
        )
        .height(Fill)
        .into()
    }
    fn conversation_view(&self, c: Colors) -> Element<'_, Message> {
        let can_send = !self.busy
            && !self.args.demo
            && !self.chat_request.text().trim().is_empty()
            && !self
                .chat_saved
                .as_ref()
                .is_some_and(|s| s.pending.is_some());
        let form = column![
            text("Conversation").size(24),
            row![
                column![
                    text("Name").size(12).color(c.muted),
                    text_input("work", &self.chat_id)
                        .padding(12)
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
                    .padding(12)
                ]
                .spacing(6)
            ]
            .spacing(12),
            column![
                text("Project directory").size(12).color(c.muted),
                text_input("Workspace path", &self.chat_workspace)
                    .padding(12)
                    .on_input(Message::ChatWorkspace)
            ]
            .spacing(6),
            text_editor(&self.chat_request)
                .placeholder("What should we work on?")
                .padding(12)
                .height(Fill)
                .on_action(Message::ChatInput),
            text("Saved requests, responses and tool activity travel with the next turn.")
                .size(12)
                .color(c.muted),
            row![
                button(if self.busy { "Working…" } else { "Send turn" })
                    .padding(12)
                    .style(primary)
                    .on_press_maybe(can_send.then_some(Message::ChatSend)),
                button("Load history")
                    .padding(12)
                    .style(secondary)
                    .on_press_maybe((!self.busy).then_some(Message::ChatReview))
            ]
            .spacing(8)
        ]
        .spacing(12);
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
                    "YOU\n{}\n\n{} · {}\n{}\n\nREPORTED TOOL ACTIVITY\n{}",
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
                        s.policy
                            .provider_order
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "codex".into());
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
            button("Previous")
                .padding(10)
                .height(44)
                .width(90)
                .style(secondary)
                .on_press_maybe((page > 0).then(|| on_page(page - 1))),
            button("Next")
                .padding(10)
                .height(44)
                .width(70)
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
