use super::*;
use appearance::{panel, primary, secondary};
use iced::{
    Alignment, Border, Fill, Font, Length,
    widget::{
        Space, button, checkbox, column, container, image, pick_list, row, scrollable, shader,
        slider, stack, text, text_input,
    },
};

/// Settings → About. Display names stay aligned with `MusicTrack`.
const SOUNDTRACK_ATTRIBUTION: &str =
    "Burnished Grove and Dragon of the Build Forge are original MP3s compiled into this build.";

const HOMESTAR_DISCLAIMER: &str = "Not affiliated with Homestar Runner in any way — we're just nostalgic fans \
     who own a plushie and some merch of theirs (and you should become a fan as well!).";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    Appearance,
    Music,
    Refresh,
    Shims,
    About,
}

impl App {
    pub(super) fn edit_refresh_provider(&mut self, provider: String) {
        if !refresh::PROVIDERS.contains(&provider.as_str()) {
            return;
        }
        let rate = self.refresh.get(&provider);
        self.refresh_usage = rate.usage_secs.to_string();
        self.refresh_quota = rate.quota_secs.to_string();
        self.refresh_provider = provider;
    }
    pub(super) fn refresh_values(&self) -> Result<refresh::Rate, String> {
        let parse = |s: &str| {
            s.trim()
                .parse::<u64>()
                .map_err(|_| "Use whole seconds for each refresh interval.".to_string())
        };
        let rate = refresh::Rate {
            usage_secs: parse(&self.refresh_usage)?,
            quota_secs: parse(&self.refresh_quota)?,
        };
        rate.validate(&self.refresh_provider)
            .map_err(|e| e.to_string())?;
        Ok(rate)
    }
    fn refresh_view(&self) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);
        let cloud = self.refresh_provider == "openrouter";
        let no_probe = ["opencode", "pi"].contains(&self.refresh_provider.as_str());
        let valid = self.refresh_values();
        let mut controls = column![
            text("Refresh rates")
                .size(19)
                .font(appearance::font_semibold()),
            text("Choose how often Trogdor reads each provider's local usage and quota.")
                .size(11)
                .color(c.muted),
            pick_list(
                refresh::PROVIDERS
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>(),
                Some(self.refresh_provider.clone()),
                Message::RefreshProvider
            )
            .padding(8)
            .width(Fill),
            row![
                column![
                    text(if cloud {
                        "Local recorded usage (sec)"
                    } else {
                        "Local CLI usage (sec)"
                    })
                    .size(13)
                    .font(appearance::font_semibold()),
                    text(if cloud {
                        "Crew local model records · no API request"
                    } else {
                        "Local transcripts for tokens & pace · 1–3,600s"
                    })
                    .size(11)
                    .color(c.muted),
                ]
                .spacing(2)
                .width(Fill),
                text_input("5", &self.refresh_usage)
                    .on_input(Message::RefreshUsage)
                    .padding(8)
                    .width(110)
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(8);
        if no_probe {
            controls = controls.push(
                appearance::well_box(
                    text("No native quota adapter is available for this provider. Local usage remains configurable.")
                        .size(12)
                        .color(c.muted),
                    c,
                ),
            );
        } else {
            controls = controls.push(
                row![
                    column![
                        text(if cloud {
                            "OpenRouter API (sec)"
                        } else {
                            "Provider quota checks (sec)"
                        })
                        .size(13)
                        .font(appearance::font_semibold()),
                        text(if cloud {
                            "Balance, key usage, models · 60–86,400s"
                        } else {
                            "Native allowance probes · 15–86,400s"
                        })
                        .size(11)
                        .color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    text_input(if cloud { "60" } else { "45" }, &self.refresh_quota)
                        .on_input(Message::RefreshQuota)
                        .padding(8)
                        .width(110)
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        if let Err(err) = &valid {
            controls = controls.push(text(err.clone()).size(12).color(c.negative));
        }
        let standby_switcher = appearance::chart_switcher(
            trogdor::model::STANDBY_QUOTA_PRESETS,
            self.standby_quota_secs,
            Message::StandbyQuotaInterval,
            c,
        );
        let session_keepalive_card = appearance::sub_card(
            column![
                row![
                    appearance::tip(
                        checkbox(self.auto_refresh_sessions)
                            .label("Background session keep-alive")
                            .size(15)
                            .spacing(8)
                            .style(appearance::checkbox_style)
                            .on_toggle(Message::AutoRefreshSessions),
                        "Runs headless `agy --no-server usage --json` in an isolated sandbox ~5 min before a 60m session expires (zero terminal windows, browser popups, Keychain prompts, or LLM requests; 15-minute backoff on failure).",
                        iced::widget::tooltip::Position::Top,
                        c,
                    ),
                    Space::new().width(Fill),
                    appearance::status_pill(
                        if self.auto_refresh_sessions {
                            "Auto (~55m)"
                        } else {
                            "Manual"
                        },
                        if self.auto_refresh_sessions {
                            c.positive
                        } else {
                            c.muted
                        },
                        c,
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Silently refreshes expiring 60m Antigravity tokens in the background — no terminal, browser, or LLM spend.")
                    .size(11)
                    .color(c.muted),
            ]
            .spacing(4),
            c,
        );
        controls = controls
            .push(appearance::sub_card(
                column![
                    row![
                        column![
                            text("Standby check-ins")
                                .size(13)
                                .font(appearance::font_semibold()),
                            text("Standby cadence · catches expired sign-ins")
                                .size(11)
                                .color(c.muted),
                        ]
                        .spacing(2)
                        .width(Fill),
                        standby_switcher,
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(3),
                c,
            ))
            .push(session_keepalive_card);
        let controls = column![
            scrollable(controls.padding(iced::padding::right(4))).height(Fill),
            row![
                button(
                    text("Save provider rates")
                        .size(13)
                        .font(appearance::font_semibold())
                )
                .padding([8, 14])
                .style(primary)
                .on_press_maybe(
                    (valid.is_ok() && !self.preferences_saving).then_some(Message::SaveRefresh)
                ),
                button("Use defaults")
                    .padding([8, 14])
                    .style(secondary)
                    .on_press(Message::ResetRefresh)
            ]
            .spacing(8),
        ]
        .spacing(8)
        .height(Fill);

        // Right panel: interactive all-9-providers schedule matrix (eliminates empty right void!)
        let mut matrix = column![
            row![
                text("All provider schedules")
                    .size(18)
                    .font(appearance::font_semibold())
                    .width(Fill),
                text("Click any row to edit").size(11).color(c.muted),
            ]
            .align_y(Alignment::Center),
            container(
                row![
                    container(appearance::kicker("Provider", c)).width(Fill),
                    container(appearance::kicker("Usage", c))
                        .width(68)
                        .align_x(Alignment::End),
                    container(appearance::kicker("Quota / API", c))
                        .width(84)
                        .align_x(Alignment::End),
                ]
                .spacing(8),
            )
            .padding([2, 10]),
        ]
        .spacing(5);

        for pid in refresh::PROVIDERS {
            let r = self.refresh.get(pid);
            let selected = pid == self.refresh_provider;
            let pc = appearance::provider_colors(pid, c);
            let quota_str = if ["opencode", "pi"].contains(&pid) {
                "—".into()
            } else {
                format!("{} s", r.quota_secs)
            };
            let bg = if selected {
                appearance::selected_card_bg(self.theme, pc.accent)
            } else {
                c.raised
            };
            let border_col = if selected { pc.accent } else { c.border_subtle };
            matrix = matrix.push(
                button(
                    row![
                        appearance::status_dot(pc.accent, 7.0),
                        text(appearance::provider_name(pid))
                            .size(12)
                            .font(if selected {
                                appearance::font_semibold()
                            } else {
                                Font::DEFAULT
                            })
                            .color(c.ink)
                            .width(Fill),
                        text(format!("{} s", r.usage_secs))
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(c.ink)
                            .width(68)
                            .align_x(Alignment::End),
                        text(quota_str)
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(c.muted)
                            .width(84)
                            .align_x(Alignment::End),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([5, 10])
                .width(Fill)
                .style(move |_, status| {
                    let hovered = matches!(status, button::Status::Hovered) && !selected;
                    button::Style {
                        background: Some(if hovered { c.surface } else { bg }.into()),
                        text_color: c.ink,
                        border: Border {
                            width: 1.0,
                            color: if hovered { c.line } else { border_col },
                            radius: 7.into(),
                        },
                        ..Default::default()
                    }
                })
                .on_press(Message::RefreshProvider(pid.to_string())),
            );
        }

        let standby_cadence = monitoring::standby_cadence_label(self.standby_quota_secs);
        matrix = matrix.push(Space::new().height(Fill)).push(
            appearance::well_box(
                text(if self.preferences_saving {
                    "Saving preferences…".into()
                } else {
                    format!(
                        "Active accounts use these intervals; inactive standby accounts check every {standby_cadence} (read-only) for overage readiness."
                    )
                })
                .size(11)
                .color(c.muted),
                c,
            ),
        );

        row![
            panel(controls, c)
                .width(Length::FillPortion(10))
                .height(Fill),
            panel(matrix, c).width(Length::FillPortion(11)).height(Fill)
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }

    fn maestro_card(&self, c: appearance::Colors) -> Element<'_, Message> {
        use trogdor::maestro::{MaestroConnection, ToolWireState, connection_pill};
        let connection = self.maestro_status.as_ref().map(|status| status.connection);
        let (pill, pill_color) = match connection {
            Some(conn) => (
                connection_pill(conn),
                match conn {
                    MaestroConnection::Connected => c.positive,
                    MaestroConnection::NotInstalled => c.muted,
                    MaestroConnection::Disconnected | MaestroConnection::Partial => c.warning,
                },
            ),
            None if self.maestro_loading => ("Checking…", c.accent),
            None => ("Not connected", c.muted),
        };
        let locked = self.host_mutation_busy() || self.args.demo;
        let maestro_missing = connection == Some(MaestroConnection::NotInstalled);
        let show_disconnect = matches!(
            connection,
            Some(MaestroConnection::Connected | MaestroConnection::Partial)
        );
        let show_connect = !matches!(connection, Some(MaestroConnection::Connected));
        let connect_label = if self.maestro_busy && self.maestro_connecting {
            "Connecting…"
        } else {
            "Connect Maestro"
        };
        let disconnect_label = if self.maestro_busy && !self.maestro_connecting {
            "Disconnecting…"
        } else {
            "Disconnect"
        };
        let mut actions = row![].spacing(8).align_y(Alignment::Center);
        if show_connect {
            actions = actions.push(
                button(
                    text(connect_label)
                        .size(12)
                        .font(appearance::font_semibold()),
                )
                .padding([6, 12])
                .style(primary)
                .on_press_maybe((!locked && !maestro_missing).then_some(Message::MaestroConnect)),
            );
        }
        if show_disconnect {
            actions = actions.push(
                button(
                    text(disconnect_label)
                        .size(12)
                        .font(appearance::font_semibold()),
                )
                .padding([6, 12])
                .style(secondary)
                .on_press_maybe((!locked).then_some(Message::MaestroDisconnect)),
            );
        }
        let mut body = column![
            row![
                text("Maestro integration")
                    .size(13)
                    .font(appearance::font_semibold())
                    .width(Fill),
                appearance::status_pill(pill, pill_color, c),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(
                "New Maestro turns use Trogdor's system default. Already-running agents stay pinned.",
            )
            .size(11)
            .color(c.muted)
            .width(Fill),
            actions,
        ]
        .spacing(6);
        if connection == Some(MaestroConnection::Partial)
            && let Some(status) = &self.maestro_status
        {
            let pinned = status
                .tools
                .iter()
                .filter(|tool| tool.state == ToolWireState::Shimmed)
                .count();
            body = body.push(
                text(format!("{pinned} of 5 tools pinned"))
                    .size(11)
                    .color(c.muted),
            );
        }
        if let Some(error) = &self.maestro_error {
            body = body.push(
                text(appearance::compact(error, 120))
                    .size(11)
                    .color(c.negative),
            );
        }
        appearance::sub_card(body, c)
            .id("maestro-integration")
            .into()
    }

    fn clean_uninstall_card(&self, c: appearance::Colors) -> Element<'_, Message> {
        let locked = self.host_mutation_busy() || self.args.demo;
        let card: Element<'_, Message> = if let Some(outcome) = &self.uninstall_outcome {
            let mut body = column![
                row![
                    text("Clean uninstall complete")
                        .size(13)
                        .font(appearance::font_semibold())
                        .width(Fill),
                    appearance::status_pill("Reverted", c.positive, c),
                    button(text("Done").size(11).font(appearance::font_semibold()))
                        .padding([4, 9])
                        .style(secondary)
                        .on_press_maybe(
                            (!self.host_mutation_busy()).then_some(Message::UninstallCancel)
                        ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(format!(
                    "{} reverted · {} unchanged. Native provider accounts & credentials stay untouched.",
                    outcome.reverted.len(),
                    outcome.skipped.len()
                ))
                .size(11)
                .color(c.positive),
            ]
            .spacing(5);

            if let Some(reload) = &outcome.shell_reload_hint {
                body = body.push(
                    appearance::well_box(
                        row![
                            text(reload)
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.ink)
                                .width(Fill),
                            button(
                                text(if self.uninstall_reload_copied {
                                    "Copied ✓"
                                } else {
                                    "Copy"
                                })
                                .size(11)
                                .font(appearance::font_semibold())
                            )
                            .padding([3, 8])
                            .style(secondary)
                            .on_press(Message::UninstallCopyReloadHint),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    )
                    .padding([5, 8]),
                );
            }

            body = body.push(
                text(appearance::compact(&outcome.manual_app_removal_hint, 130))
                    .size(11)
                    .color(c.muted),
            );

            if !outcome.warnings.is_empty() {
                let warn = outcome.warnings.join(" ");
                body = body.push(appearance::hint_colored(
                    appearance::compact(&warn, 90),
                    c.warning,
                    warn,
                    c,
                ));
            }
            appearance::sub_card(body, c)
                .id("clean-uninstall-card")
                .padding([8, 10])
                .into()
        } else if let Some(plan) = &self.uninstall_plan {
            fn wrap_tip<'a>(
                content: Element<'a, Message>,
                full: &str,
                c: appearance::Colors,
            ) -> Element<'a, Message> {
                appearance::tip_styled(
                    content,
                    full,
                    iced::widget::tooltip::Position::Top,
                    c.line,
                    440.0,
                    c,
                )
            }

            let mut steps_col = column![].spacing(4);
            for step in plan
                .steps
                .iter()
                .filter(|s| s.id != "purge_data" || s.will_modify)
            {
                let dot = if step.will_modify { c.warning } else { c.muted };
                let full_tip = format!("{}: {}", step.label, step.detail);
                let step_row = row![
                    appearance::status_dot(dot, 6.0),
                    text(appearance::compact(&step.label, 34))
                        .size(11)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .font(appearance::font_semibold())
                        .color(c.ink)
                        .width(204),
                    text(appearance::compact(&step.detail, 48))
                        .size(11)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .color(c.muted)
                        .width(Fill),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .width(Fill);
                steps_col = steps_col.push(wrap_tip(step_row.into(), &full_tip, c));
            }

            let mut body = column![
                row![
                    text("Clean uninstall (revert system changes)")
                        .size(13)
                        .font(appearance::font_semibold())
                        .width(Fill),
                    appearance::status_pill("Preview", c.warning, c),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                wrap_tip(
                    text("Native provider accounts & credentials stay untouched.")
                        .size(11)
                        .color(c.positive)
                        .into(),
                    &plan.preserves_note,
                    c,
                ),
                scrollable(container(steps_col).padding(iced::padding::right(6))).height(86),
                checkbox(self.uninstall_purge_defaults)
                    .label("Also clear saved default accounts")
                    .size(15)
                    .text_size(11)
                    .style(appearance::checkbox_style)
                    .on_toggle_maybe((!locked).then_some(Message::UninstallTogglePurgeDefaults)),
                row![
                    button(
                        text(if self.uninstall_busy {
                            "Reverting…"
                        } else {
                            "Confirm clean revert"
                        })
                        .size(12)
                        .font(appearance::font_semibold())
                    )
                    .padding([6, 12])
                    .style(primary)
                    .on_press_maybe((!locked).then_some(Message::UninstallConfirm)),
                    button(text("Cancel").size(12))
                        .padding([6, 10])
                        .style(secondary)
                        .on_press_maybe(
                            (!self.host_mutation_busy()).then_some(Message::UninstallCancel)
                        ),
                    Space::new().width(Fill),
                    text(if self.args.demo {
                        "Disabled in demo"
                    } else {
                        "Data store preserved"
                    })
                    .size(10)
                    .color(c.muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(5);

            if let Some(err) = &self.uninstall_error {
                body = body.push(
                    text(appearance::compact(err, 110))
                        .size(11)
                        .color(c.negative),
                );
            }

            appearance::sub_card(body, c)
                .id("clean-uninstall-card")
                .padding([8, 10])
                .into()
        } else {
            let mut body = column![
                row![
                    column![
                        text("Clean uninstall (revert system changes)")
                            .size(13)
                            .font(appearance::font_semibold()),
                        text("Reverts Maestro paths, PATH shims, and shell RC blocks. Native accounts stay untouched.")
                            .size(11)
                            .color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    button(
                        text(if self.uninstall_busy {
                            "Scanning…"
                        } else {
                            "Preview clean uninstall"
                        })
                        .size(12)
                        .font(appearance::font_semibold())
                    )
                    .padding([6, 11])
                    .style(secondary)
                    .on_press_maybe((!locked).then_some(Message::UninstallPreview)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(4);
            if let Some(err) = &self.uninstall_error {
                body = body.push(
                    text(appearance::compact(err, 110))
                        .size(11)
                        .color(c.negative),
                );
            }
            appearance::sub_card(body, c)
                .id("clean-uninstall-card")
                .padding([8, 10])
                .into()
        };
        card
    }

    fn reset_system_card(&self, c: appearance::Colors) -> Element<'_, Message> {
        let locked = self.host_mutation_busy() || self.args.demo;
        let card: Element<'_, Message> = if let Some(outcome) = &self.reset_outcome {
            let mut body = column![
                row![
                    text("System reset complete")
                        .size(13)
                        .font(appearance::font_semibold())
                        .width(Fill),
                    appearance::status_pill("Clean baseline", c.positive, c),
                    button(text("Dismiss").size(11))
                        .padding([3, 8])
                        .style(secondary)
                        .on_press(Message::ResetSystemCancel),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(5);

            for line in outcome.reverted.iter().take(6) {
                body = body.push(
                    row![
                        appearance::status_dot(c.positive, 6.0),
                        text(appearance::compact(line, 88)).size(11).color(c.ink),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            if let Some(reload) = &outcome.shell_reload_hint {
                body = body.push(
                    appearance::sub_card(
                        row![
                            text(format!("Reload shell: {reload}"))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(c.ink)
                                .width(Fill),
                            button(
                                text(if self.reset_reload_copied {
                                    "Copied"
                                } else {
                                    "Copy"
                                })
                                .size(11)
                                .font(appearance::font_semibold())
                            )
                            .padding([4, 9])
                            .style(secondary)
                            .on_press(Message::ResetSystemCopyReloadHint),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        c,
                    )
                    .padding([5, 8]),
                );
            }
            body = body.push(
                text(appearance::compact(&outcome.next_step_hint, 130))
                    .size(11)
                    .color(c.muted),
            );
            if !outcome.warnings.is_empty() {
                let warn = outcome.warnings.join(" ");
                body = body.push(appearance::hint_colored(
                    appearance::compact(&warn, 90),
                    c.warning,
                    warn,
                    c,
                ));
            }
            appearance::sub_card(body, c)
                .id("reset-system-card")
                .padding([8, 10])
                .into()
        } else if let Some(plan) = &self.reset_plan {
            let mut steps_col = column![].spacing(4);
            for step in &plan.steps {
                let dot = if step.will_modify { c.warning } else { c.muted };
                let full_tip = format!("{}: {}", step.label, step.detail);
                let step_row = row![
                    appearance::status_dot(dot, 6.0),
                    text(appearance::compact(&step.label, 34))
                        .size(11)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .font(appearance::font_semibold())
                        .color(c.ink)
                        .width(204),
                    text(appearance::compact(&step.detail, 48))
                        .size(11)
                        .wrapping(iced::widget::text::Wrapping::None)
                        .color(c.muted)
                        .width(Fill),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .width(Fill);
                steps_col = steps_col.push(appearance::tip_styled(
                    step_row,
                    full_tip,
                    iced::widget::tooltip::Position::Top,
                    c.line,
                    440.0,
                    c,
                ));
            }

            let mut body = column![
                row![
                    text("Reset system (fresh single-account baseline)")
                        .size(13)
                        .font(appearance::font_semibold())
                        .width(Fill),
                    appearance::status_pill("Preview", c.warning, c),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                appearance::tip_styled(
                    text("Native single-account logins (~/.claude, ~/.codex, ~/.grok, ~/.gemini, default Keychain) stay untouched.")
                        .size(11)
                        .color(c.positive),
                    plan.preserves_note.clone(),
                    iced::widget::tooltip::Position::Top,
                    c.line,
                    440.0,
                    c,
                ),
                scrollable(container(steps_col).padding(iced::padding::right(6))).height(104),
                checkbox(self.reset_remove_extra_profiles)
                    .label("Remove extra multi-account profile folders (~/.claude-*, ~/.codex-*, ~/.crew-homes/*)")
                    .size(15)
                    .text_size(11)
                    .style(appearance::checkbox_style)
                    .on_toggle_maybe((!locked).then_some(Message::ResetSystemToggleExtraProfiles)),
                checkbox(self.reset_remove_extra_keychain)
                    .label("Clear non-default hashed Claude Keychain items (keeps default native Keychain)")
                    .size(15)
                    .text_size(11)
                    .style(appearance::checkbox_style)
                    .on_toggle_maybe(
                        (!locked && self.reset_remove_extra_profiles)
                            .then_some(Message::ResetSystemToggleExtraKeychain)
                    ),
                row![
                    button(
                        text(if self.reset_busy {
                            "Resetting…"
                        } else {
                            "Confirm full reset"
                        })
                        .size(12)
                        .font(appearance::font_semibold())
                    )
                    .padding([6, 12])
                    .style(primary)
                    .on_press_maybe((!locked).then_some(Message::ResetSystemConfirm)),
                    button(text("Cancel").size(12))
                        .padding([6, 10])
                        .style(secondary)
                        .on_press_maybe(
                            (!self.host_mutation_busy()).then_some(Message::ResetSystemCancel)
                        ),
                    Space::new().width(Fill),
                    text(if self.args.demo {
                        "Disabled in demo"
                    } else {
                        "CLI: trogdor reset-system --dry-run"
                    })
                    .size(10)
                    .color(c.muted),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(5);

            if let Some(err) = &self.reset_error {
                body = body.push(
                    text(appearance::compact(err, 110))
                        .size(11)
                        .color(c.negative),
                );
            }
            appearance::sub_card(body, c)
                .id("reset-system-card")
                .padding([8, 10])
                .into()
        } else {
            let mut body = column![
                row![
                    column![
                        text("Reset system (fresh single-account baseline)")
                            .size(13)
                            .font(appearance::font_semibold()),
                        text("Reverts shims, Maestro overrides, Trogdor data, and extra multi-account profiles to test onboarding from scratch.")
                            .size(11)
                            .color(c.muted),
                    ]
                    .spacing(2)
                    .width(Fill),
                    button(
                        text(if self.reset_busy {
                            "Scanning…"
                        } else {
                            "Preview system reset"
                        })
                        .size(12)
                        .font(appearance::font_semibold())
                    )
                    .padding([6, 11])
                    .style(secondary)
                    .on_press_maybe((!locked).then_some(Message::ResetSystemPreview)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(4);
            if let Some(err) = &self.reset_error {
                body = body.push(
                    text(appearance::compact(err, 110))
                        .size(11)
                        .color(c.negative),
                );
            }
            appearance::sub_card(body, c)
                .id("reset-system-card")
                .padding([8, 10])
                .into()
        };
        card
    }

    fn shims_view(&self) -> Element<'_, Message> {
        use trogdor::shim::{MasterShimState, PathResolutionState, ShimTool};

        let c = appearance::colors(self.theme);
        let status = self.shim_status.as_ref();
        let master = status.map_or(MasterShimState::NotInstalled, |s| s.master.clone());
        let (master_label, master_color) = match master {
            MasterShimState::Active => ("App PATH active", c.positive),
            MasterShimState::ShellConfigured => ("Shell configured", c.muted),
            MasterShimState::NeedsPath => ("Check PATH", c.warning),
            MasterShimState::NotInstalled => ("Not installed", c.muted),
        };
        let path_snippet = status
            .map(|s| s.path_snippet.clone())
            .unwrap_or_else(trogdor::shim::path_export_snippet);
        let can_mutate = cfg!(unix) && !self.host_mutation_busy() && !self.args.demo;
        let can_refresh = !self.host_mutation_busy() && !self.shim_loading && !self.args.demo;
        let refresh_label = if self.shim_loading {
            "Checking…"
        } else {
            "Refresh"
        };

        let action_row: Element<'_, Message> = match master {
            MasterShimState::NotInstalled => row![
                button(
                    text(if self.shim_busy {
                        "Installing…"
                    } else {
                        "Install shims"
                    })
                    .size(12)
                    .font(appearance::font_semibold())
                )
                .padding([8, 14])
                .style(primary)
                .on_press_maybe(can_mutate.then_some(Message::ShimInstall)),
                button(text(refresh_label).size(12))
                    .padding([8, 12])
                    .style(secondary)
                    .on_press_maybe(can_refresh.then_some(Message::RefreshShimStatus)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            MasterShimState::NeedsPath => row![
                button(
                    text(if self.shim_busy {
                        "Fixing PATH…"
                    } else {
                        "Fix PATH"
                    })
                    .size(12)
                    .font(appearance::font_semibold())
                )
                .padding([8, 14])
                .style(primary)
                .on_press_maybe(can_mutate.then_some(Message::ShimFixPath)),
                button(text("Uninstall").size(12))
                    .padding([8, 12])
                    .style(secondary)
                    .on_press_maybe(can_mutate.then_some(Message::ShimUninstall)),
                button(text(refresh_label).size(12))
                    .padding([8, 10])
                    .style(secondary)
                    .on_press_maybe(can_refresh.then_some(Message::RefreshShimStatus)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            MasterShimState::Active | MasterShimState::ShellConfigured => row![
                button(
                    text(if self.shim_busy {
                        "Updating…"
                    } else {
                        "Reinstall shims"
                    })
                    .size(12)
                    .font(appearance::font_semibold())
                )
                .padding([8, 12])
                .style(secondary)
                .on_press_maybe(can_mutate.then_some(Message::ShimInstall)),
                button(text("Uninstall").size(12))
                    .padding([8, 12])
                    .style(secondary)
                    .on_press_maybe(can_mutate.then_some(Message::ShimUninstall)),
                button(text(refresh_label).size(12))
                    .padding([8, 10])
                    .style(secondary)
                    .on_press_maybe(can_refresh.then_some(Message::RefreshShimStatus)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
        };

        let mut left = column![
            row![
                text("System-wide CLI shims")
                    .size(19)
                    .font(appearance::font_semibold())
                    .width(Fill),
                appearance::status_pill(master_label, master_color, c),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(
                "Routes new agy, claude, codex, grok, and gemini launches to your chosen default \
                 account. Already-running CLI sessions stay pinned."
            )
            .size(12)
            .color(c.muted),
            action_row,
        ]
        // 6px keeps Connect Maestro inside 980×640 when Needs PATH also shows
        // the diagnostic and the demo-mode note. 8px collapsed that button.
        .spacing(6);

        if !cfg!(unix) {
            left = left.push(text("PATH shims are available on macOS and Linux. Windows provider launches use native executables.").size(11).color(c.muted));
        }

        if self.args.demo {
            left = left.push(
                text("Demo mode — shim installs, PATH edits, and Maestro connection are disabled.")
                    .size(11)
                    .color(c.muted),
            );
        }

        if let Some(diag) = status.and_then(|s| s.path_diagnostic.as_deref()) {
            let needs_repair = master == MasterShimState::NeedsPath;
            let warn_bg = if needs_repair {
                appearance::drain_strip_bg(c)
            } else {
                c.surface
            };
            let compact_diag = appearance::compact(diag, 170);
            let callout = container(text(compact_diag).size(11).color(c.ink))
                .width(Fill)
                .padding([7, 10])
                .style(move |_| container::Style {
                    background: Some(warn_bg.into()),
                    border: Border {
                        width: 1.0,
                        color: if needs_repair { c.warning } else { c.line },
                        radius: 8.into(),
                    },
                    ..Default::default()
                });
            let diag_el: Element<'_, Message> = if diag.chars().count() > 170 {
                appearance::tip_styled(
                    callout,
                    diag,
                    iced::widget::tooltip::Position::Bottom,
                    c.line,
                    420.0,
                    c,
                )
            } else {
                callout.into()
            };
            left = left.push(diag_el);
        }

        if let Some(err) = self
            .shim_error
            .as_deref()
            .or_else(|| status.and_then(|s| s.defaults_error.as_deref()))
        {
            left = left.push(
                text(appearance::compact(err, 140))
                    .size(11)
                    .color(c.negative),
            );
        }

        let reload_snippet = status
            .map(|s| s.reload_snippet.clone())
            .unwrap_or_else(trogdor::shim::shell_reload_snippet);
        let primary_well = if matches!(
            master,
            MasterShimState::Active | MasterShimState::ShellConfigured
        ) {
            appearance::well_box(
                column![
                    row![
                        appearance::kicker("Reload already-open terminal tabs", c),
                        Space::new().width(Fill),
                        button(
                            text(if self.shim_reload_copied {
                                "Copied ✓"
                            } else {
                                "Copy"
                            })
                            .size(11)
                            .font(appearance::font_semibold())
                        )
                        .padding([3, 8])
                        .style(secondary)
                        .on_press(Message::ShimCopyReloadSnippet),
                    ]
                    .align_y(Alignment::Center),
                    text(reload_snippet)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                ]
                .spacing(5),
                c,
            )
        } else {
            let path_kicker = match master {
                MasterShimState::NeedsPath => "PATH line written by Fix PATH",
                MasterShimState::NotInstalled
                | MasterShimState::Active
                | MasterShimState::ShellConfigured => "PATH line added by Install shims",
            };
            appearance::well_box(
                column![
                    row![
                        appearance::kicker(path_kicker, c),
                        Space::new().width(Fill),
                        button(
                            text(if self.shim_path_copied {
                                "Copied ✓"
                            } else {
                                "Copy"
                            })
                            .size(11)
                            .font(appearance::font_semibold())
                        )
                        .padding([3, 8])
                        .style(secondary)
                        .on_press(Message::ShimCopyPathSnippet),
                    ]
                    .align_y(Alignment::Center),
                    text(path_snippet)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                ]
                .spacing(5),
                c,
            )
        };
        left = left
            .push(primary_well)
            .push(appearance::well_box(
                column![
                    row![
                        appearance::kicker("Bypass for one command", c),
                        Space::new().width(Fill),
                        button(
                            text(if self.shim_bypass_copied {
                                "Copied ✓"
                            } else {
                                "Copy"
                            })
                            .size(11)
                            .font(appearance::font_semibold())
                        )
                        .padding([3, 8])
                        .style(secondary)
                        .on_press(Message::ShimCopyBypassSnippet),
                    ]
                    .align_y(Alignment::Center),
                    text("TROGDOR_BYPASS_SHIM=1 agy")
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                ]
                .spacing(5),
                c,
            ))
            .push(self.maestro_card(c))
            .push(Space::new().height(Fill))
            .push(
                text(
                    "Older open tabs need one shell reload after install. Apps invoking absolute \
                     paths (e.g. /opt/homebrew/bin/agy) or explicit env overrides bypass PATH shims.",
                )
                .size(11)
                .color(c.muted),
            );

        let configured_count = status
            .map(|s| s.tools.iter().filter(|t| t.default.is_some()).count())
            .unwrap_or(0);

        let mut rows_col = column![].spacing(6);
        for tool in ShimTool::ALL {
            let tool_status = status.and_then(|s| s.tools.iter().find(|t| t.tool == tool));
            let pc = appearance::provider_colors(tool.provider_key(), c);
            let default_entry = tool_status.and_then(|t| t.default.as_ref());
            let pending = self.pending_drains.get(&tool);

            let (path_label, path_color) = match tool_status.map(|t| &t.path_state) {
                Some(PathResolutionState::Shimmed) => ("Shimmed", c.positive),
                Some(PathResolutionState::Shadowed(_))
                    if master == MasterShimState::ShellConfigured =>
                {
                    ("Configured", c.muted)
                }
                Some(PathResolutionState::Shadowed(_)) => ("Needs PATH", c.warning),
                Some(PathResolutionState::NotInstalled) | None => ("Not installed", c.muted),
            };

            let default_cell: Element<'_, Message> = if let Some(drain) = pending {
                let state_note = match drain.state {
                    trogdor::shim::DrainState::WaitingForWork {
                        active_sessions, ..
                    } if active_sessions > 0 => {
                        format!(
                            "Waiting ({active_sessions} active) → {}",
                            appearance::compact(&drain.target.label, 18)
                        )
                    }
                    trogdor::shim::DrainState::WaitingForWork { .. } => {
                        format!(
                            "Waiting for idle → {}",
                            appearance::compact(&drain.target.label, 18)
                        )
                    }
                    trogdor::shim::DrainState::CoolingDown { .. } => {
                        format!(
                            "Cooling down → {}",
                            appearance::compact(&drain.target.label, 18)
                        )
                    }
                };
                column![
                    text(
                        default_entry
                            .map(|d| appearance::compact(&d.label, 24))
                            .unwrap_or_else(|| "Native CLI default".into())
                    )
                    .size(12)
                    .font(appearance::font_semibold())
                    .color(c.ink),
                    text(state_note).size(11).color(c.warning),
                ]
                .spacing(2)
                .width(Fill)
                .into()
            } else if let Some(entry) = default_entry {
                column![
                    text(appearance::compact(&entry.label, 24))
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(c.ink),
                    text(appearance::compact(&entry.account_key, 28))
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(c.muted),
                ]
                .spacing(1)
                .width(Fill)
                .into()
            } else {
                let sub = tool_status
                    .and_then(|t| t.real_binary.as_ref())
                    .map(|p| appearance::compact(&p.display().to_string(), 28))
                    .unwrap_or_else(|| "CLI not found on PATH".into());
                column![
                    text("Native CLI default").size(12).color(c.muted),
                    text(sub).size(10).font(Font::MONOSPACE).color(c.muted),
                ]
                .spacing(1)
                .width(Fill)
                .into()
            };

            let action_cell: Element<'_, Message> = if default_entry.is_some() {
                container(
                    button(text("Reset").size(11))
                        .padding([4, 8])
                        .style(secondary)
                        .on_press_maybe(can_mutate.then_some(Message::ShimClearDefault(tool))),
                )
                .width(58)
                .align_x(Alignment::End)
                .into()
            } else {
                container(text("—").size(12).color(c.muted))
                    .width(58)
                    .align_x(Alignment::End)
                    .into()
            };

            let path_pill: Element<'_, Message> = match tool_status.map(|t| &t.path_state) {
                Some(PathResolutionState::Shadowed(blocker)) => {
                    let tip = if master == MasterShimState::ShellConfigured {
                        "Shell profile configured. This app's inherited PATH is different; check 'trogdor shims status' in your terminal.".to_string()
                    } else if status.is_some_and(|s| *blocker == s.shims_dir) {
                        "~/.trogdor/shims is not on your shell PATH".to_string()
                    } else {
                        format!(
                            "Shadowed by {}",
                            appearance::compact(&blocker.display().to_string(), 52)
                        )
                    };
                    appearance::tip(
                        appearance::status_pill(path_label, path_color, c),
                        tip,
                        iced::widget::tooltip::Position::Top,
                        c,
                    )
                }
                _ => appearance::status_pill(path_label, path_color, c),
            };

            let tool_row = appearance::sub_card(
                row![
                    row![
                        appearance::status_dot(pc.accent, 7.0),
                        text(tool.binary_name())
                            .size(12)
                            .font(appearance::font_mono_bold())
                            .color(c.ink),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .width(72),
                    default_cell,
                    container(path_pill).width(114).align_x(Alignment::Center),
                    action_cell,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                c,
            )
            .padding([7, 10]);

            rows_col = rows_col.push(tool_row);
        }

        let mut right = column![
            row![
                text("Active system defaults")
                    .size(18)
                    .font(appearance::font_semibold())
                    .width(Fill),
                text(format!("{configured_count} of 5 set"))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(c.muted),
            ]
            .align_y(Alignment::Center),
            container(
                row![
                    container(appearance::kicker("Tool", c)).width(72),
                    container(appearance::kicker("System default", c)).width(Fill),
                    container(appearance::kicker("PATH", c))
                        .width(114)
                        .align_x(Alignment::Center),
                    container(appearance::kicker("Action", c))
                        .width(58)
                        .align_x(Alignment::End),
                ]
                .spacing(8),
            )
            .padding(iced::Padding {
                top: 2.0,
                right: 18.0,
                bottom: 2.0,
                left: 10.0,
            }),
            rows_col,
        ]
        .spacing(8);

        if let Some((&tool, drain)) = self.pending_drains.iter().next() {
            let drain_bg = appearance::drain_strip_bg(c);
            let msg = format!(
                "Queued {} → {} · flips after idle cooldown",
                tool.binary_name(),
                appearance::compact(&drain.target.label, 22)
            );
            right = right.push(
                container(
                    row![
                        appearance::status_dot(c.warning, 7.0),
                        text(msg).size(11).color(c.ink).width(Fill),
                        button(text("Flip now").size(11).font(appearance::font_semibold()))
                            .padding([4, 9])
                            .style(secondary)
                            .on_press_maybe(can_mutate.then_some(Message::ShimFlipNow(tool))),
                        button(text("Cancel").size(11))
                            .padding([4, 7])
                            .style(button::text)
                            .on_press(Message::ShimCancelDrain(tool)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(drain_bg.into()),
                    border: Border {
                        width: 1.0,
                        color: c.warning,
                        radius: 8.into(),
                    },
                    ..Default::default()
                }),
            );
        }

        right = right
            .push(self.clean_uninstall_card(c))
            .push(self.reset_system_card(c));

        row![
            panel(left, c).width(Length::FillPortion(9)).height(Fill),
            panel(
                scrollable(container(right).padding(iced::padding::right(14))).height(Fill),
                c,
            )
            .width(Length::FillPortion(12))
            .height(Fill),
        ]
        .spacing(14)
        .height(Fill)
        .into()
    }
    pub(super) fn fire_values(&self) -> Result<FirePreferences, String> {
        let mut thresholds = [0; 4];
        for (i, value) in self.fire_draft.iter().enumerate() {
            thresholds[i] = value
                .trim()
                .parse()
                .map_err(|_| "Use whole tokens/minute for each fire stage.".to_string())?;
        }
        let fire = FirePreferences { thresholds };
        fire.validate().map_err(|e| e.to_string())?;
        Ok(fire)
    }
    fn updates_card(&self, c: appearance::Colors) -> Element<'_, Message> {
        let version = format!("v{}", env!("CARGO_PKG_VERSION"));
        let (pill_label, pill_color) = match &self.update_state {
            trogdor::updater::UpdateCheckState::Idle => ("Not checked".to_string(), c.muted),
            trogdor::updater::UpdateCheckState::Checking => ("Checking…".to_string(), c.accent),
            trogdor::updater::UpdateCheckState::UpToDate => ("Up to date".to_string(), c.positive),
            trogdor::updater::UpdateCheckState::NoPublishedRelease => {
                ("No published release".to_string(), c.muted)
            }
            trogdor::updater::UpdateCheckState::Available(info) => {
                (format!("Update v{} available", info.version), c.warning)
            }
            trogdor::updater::UpdateCheckState::Installing => ("Installing…".to_string(), c.accent),
            trogdor::updater::UpdateCheckState::ReadyToRelaunch => {
                ("Ready to relaunch".to_string(), c.positive)
            }
            trogdor::updater::UpdateCheckState::Error(_) => {
                ("Check failed".to_string(), c.negative)
            }
        };
        let action = |label: &'static str, message: Message, primary_style: bool| {
            let style: fn(&iced::Theme, button::Status) -> button::Style =
                if primary_style { primary } else { secondary };
            button(text(label).size(12).font(appearance::font_semibold()))
                .padding([7, 11])
                .style(style)
                .on_press_maybe(self.update_press(message))
        };
        let mut header = row![
            column![
                appearance::kicker("Updates", c),
                text(version).size(15).font(Font::MONOSPACE).color(c.ink),
            ]
            .spacing(1),
            appearance::status_pill(pill_label, pill_color, c),
            Space::new().width(Fill),
            action("Check for updates", Message::CheckForUpdates, false),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if matches!(
            self.update_state,
            trogdor::updater::UpdateCheckState::ReadyToRelaunch
        ) {
            header = header.push(action("Relaunch", Message::RelaunchUpdate, true));
        } else if self.update_state.update().is_some() {
            let install_label = if self.update_installable {
                "Install & relaunch"
            } else {
                "Download release"
            };
            header = header.push(action(install_label, Message::InstallUpdate, true));
        }
        if self.update_state.update().is_some() || self.update_offer.is_some() {
            header = header.push(action("Release notes", Message::OpenReleaseNotes, false));
        }
        let mut body = column![
            header,
            checkbox(self.auto_check_updates)
                .label("Check automatically on launch")
                .style(appearance::checkbox_style)
                .on_toggle(Message::AutoCheckUpdates),
            checkbox(self.update_channel == trogdor::updater::UpdateChannel::Rc)
                .label("Include release candidates (RC)")
                .style(appearance::checkbox_style)
                .on_toggle_maybe(
                    (!matches!(
                        self.update_state,
                        trogdor::updater::UpdateCheckState::Installing
                            | trogdor::updater::UpdateCheckState::ReadyToRelaunch
                    ))
                    .then_some(Message::IncludeReleaseCandidates)
                ),
            text("RCs are preview releases. Installation always requires your confirmation.")
                .size(11)
                .color(c.muted),
        ]
        .spacing(8);
        if let trogdor::updater::UpdateCheckState::Error(message) = &self.update_state {
            body = body.push(
                text(appearance::compact(message, 110))
                    .size(11)
                    .color(c.negative),
            );
        } else if matches!(
            self.update_state,
            trogdor::updater::UpdateCheckState::NoPublishedRelease
        ) {
            body = body.push(
                text(trogdor::updater::NO_PUBLISHED_RELEASE)
                    .size(11)
                    .color(c.muted),
            );
        } else if self.update_verified_path.is_some() {
            body = body.push(
                text("Verified archive saved in the Trogdor data directory.")
                    .size(11)
                    .color(c.muted),
            );
        }
        appearance::sub_card(body, c).id("updates-card").into()
    }

    pub(super) fn settings_view(&self) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);

        // Theme visual swatch cards (5-up single-row 1-click switching!)
        let mut theme_swatches = row![].spacing(6);
        for choice in DesktopTheme::ALL {
            let tc = appearance::colors(choice);
            let active = choice == self.theme;
            let swatch_bar = row![
                container(Space::new().width(Fill).height(8))
                    .width(Length::FillPortion(3))
                    .style(move |_| container::Style {
                        background: Some(tc.background.into()),
                        border: Border {
                            radius: 3.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                container(Space::new().width(Fill).height(8))
                    .width(Length::FillPortion(3))
                    .style(move |_| container::Style {
                        background: Some(tc.surface.into()),
                        border: Border {
                            radius: 3.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                container(Space::new().width(Fill).height(8))
                    .width(Length::FillPortion(2))
                    .style(move |_| container::Style {
                        background: Some(tc.primary_bg.into()),
                        border: Border {
                            radius: 3.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            ]
            .spacing(2);
            theme_swatches = theme_swatches.push(
                button(
                    column![
                        swatch_bar,
                        text(choice.to_string())
                            .size(11)
                            .wrapping(iced::widget::text::Wrapping::None)
                            .font(if active {
                                appearance::font_semibold()
                            } else {
                                Font::DEFAULT
                            })
                            .color(c.ink),
                    ]
                    .spacing(5),
                )
                .padding([7, 6])
                .width(Length::FillPortion(1))
                .style(move |_, status| {
                    let hovered = matches!(status, button::Status::Hovered);
                    button::Style {
                        background: Some(if active { c.raised } else { c.well }.into()),
                        text_color: c.ink,
                        border: Border {
                            width: if active { 1.5 } else { 1.0 },
                            color: if active {
                                c.accent
                            } else if hovered {
                                c.line
                            } else {
                                c.border_subtle
                            },
                            radius: 8.into(),
                        },
                        ..Default::default()
                    }
                })
                .on_press(Message::Appearance(choice)),
            );
        }

        let audio_status = if self.args.capture.is_some() {
            "Audio is silent in preview captures.".into()
        } else if let Some(error) = self.player.as_ref().and_then(music::Player::error) {
            error
        } else if self.player.is_none() {
            "The music player could not start. Reopen Trogdor to retry.".into()
        } else if self.music.enabled
            && self.player.as_ref().and_then(music::Player::applied) != Some(self.music)
        {
            "Starting audio…".into()
        } else if self.music.enabled {
            format!("Playing · {}", self.music.track)
        } else {
            "Music is off".into()
        };

        let duration_ms =
            u64::try_from(music::track_duration(self.music.track).as_millis()).unwrap_or(u64::MAX);
        let duration_secs = (duration_ms as f32 / 1000.0).max(1.0);
        let display_pos_ms = if self.music.enabled {
            self.music_scrub_ms
                .unwrap_or(self.music_status.pos_ms)
                .min(duration_ms)
        } else {
            0
        };
        let display_pos_secs = display_pos_ms as f32 / 1000.0;
        let is_paper = self.theme == DesktopTheme::Paper;
        let music_enabled = self.music.enabled && self.args.capture.is_none();

        let mut timeline_header = row![appearance::kicker("Timeline", c)]
            .spacing(6)
            .align_y(Alignment::Center);
        if music_enabled && display_pos_ms > 2_000 {
            timeline_header = timeline_header.push(
                button(text("↺ Restart").size(10).color(c.accent))
                    .padding([2, 6])
                    .style(button::text)
                    .on_press(Message::MusicResetPosition),
            );
        }
        timeline_header = timeline_header.push(Space::new().width(Fill)).push(
            row![
                text(if duration_ms > 0 {
                    music::format_mm_ss(display_pos_ms)
                } else {
                    "--:--".into()
                })
                .size(12)
                .font(appearance::font_mono_bold())
                .color(if music_enabled { c.ink } else { c.muted }),
                text(format!(
                    " / {}",
                    if duration_ms > 0 {
                        music::format_mm_ss(duration_ms)
                    } else {
                        "--:--".into()
                    }
                ))
                .size(12)
                .font(Font::MONOSPACE)
                .color(c.muted),
            ]
            .align_y(Alignment::Center),
        );

        let scrub_slider = {
            let mut s = slider(0.0..=duration_secs, display_pos_secs, move |v| {
                if music_enabled {
                    Message::MusicScrub(v)
                } else {
                    Message::MusicTick
                }
            })
            .step(0.5_f32)
            .style(move |_, status| {
                let active_rail = if music_enabled { c.accent } else { c.line };
                let handle_bg = if is_paper { c.surface } else { c.ink };
                let hovered = matches!(status, slider::Status::Hovered | slider::Status::Dragged);
                slider::Style {
                    rail: slider::Rail {
                        backgrounds: (active_rail.into(), c.well.into()),
                        width: 5.0,
                        border: Border {
                            width: 1.0,
                            color: c.border_subtle,
                            radius: 3.0.into(),
                        },
                    },
                    handle: slider::Handle {
                        shape: slider::HandleShape::Circle {
                            radius: if hovered && music_enabled { 7.0 } else { 6.0 },
                        },
                        background: if music_enabled { handle_bg } else { c.raised }.into(),
                        border_width: 2.0,
                        border_color: if music_enabled { c.accent } else { c.muted },
                    },
                }
            });
            if music_enabled {
                s = s.on_release(Message::MusicSeekCommit);
            }
            s
        };

        let sound = column![
            row![
                column![
                    text("Console music")
                        .size(20)
                        .font(appearance::font_semibold()),
                    text("Your soundtrack while Trogdor is open.")
                        .size(12)
                        .color(c.muted),
                ]
                .spacing(2)
                .width(Fill),
                appearance::status_pill(
                    if self.music.enabled {
                        "Playing"
                    } else {
                        "Muted"
                    },
                    if self.music.enabled {
                        c.positive
                    } else {
                        c.muted
                    },
                    c,
                ),
            ]
            .align_y(Alignment::Center),
            appearance::sub_card(
                column![
                    checkbox(self.music.enabled)
                        .label("Enable background music")
                        .style(appearance::checkbox_style)
                        .on_toggle(Message::MusicEnabled),
                    appearance::kicker("Track", c),
                    pick_list(MusicTrack::ALL, Some(self.music.track), Message::MusicTrack)
                        .padding(10)
                        .width(Fill),
                    column![timeline_header, scrub_slider].spacing(4),
                    row![
                        appearance::kicker("Volume", c),
                        Space::new().width(Fill),
                        text(format!("{}%", self.music.volume))
                            .size(12)
                            .font(appearance::font_mono_bold()),
                    ],
                    slider(0..=100, self.music.volume, Message::MusicVolume),
                ]
                .spacing(9),
                c,
            ),
            appearance::well_box(text(audio_status).size(12).color(c.muted), c),
        ]
        .spacing(12);

        let streak_days = self.current_streak_days();
        let hearth_tier = self.active_streak_tier();
        let tier_label = match hearth_tier {
            3 => "Tier 3 · Dragon Breath",
            2 => "Tier 2 · 30d Golden Core",
            1 => "Tier 1 · 7d Embers",
            _ => "Standard hearth",
        };
        let streak_caption = if streak_days > 0 {
            format!("Current hearth tier: {tier_label} ({streak_days}d streak)")
        } else {
            format!("Current hearth tier: {tier_label}")
        };
        let preview_enabled = self.routing_target.is_none();
        let mut preview_header = row![
            appearance::kicker("Milestone animation previews", c),
            Space::new().width(Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if self.celebrations.is_active() {
            preview_header = preview_header.push(
                button(text("Stop").size(11).font(appearance::font_semibold()))
                    .padding([4, 10])
                    .style(secondary)
                    .on_press(Message::DismissCelebration),
            );
        }
        let mut preview_rows = column![].spacing(6);
        for kind in celebrations::CelebrationKind::ALL {
            let is_playing = self
                .celebrations
                .active()
                .is_some_and(|active| active.kind == kind);
            let raw_btn = button(
                text(if is_playing { "Playing" } else { "Preview" })
                    .size(11)
                    .font(appearance::font_semibold()),
            )
            .padding([5, 10])
            .style(secondary)
            .on_press_maybe(preview_enabled.then_some(Message::PreviewCelebration(kind)));
            let action_btn: Element<'_, Message> = if preview_enabled {
                raw_btn.into()
            } else {
                appearance::tip(
                    raw_btn,
                    "Wait for routing switch to finish before previewing.",
                    iced::widget::tooltip::Position::Left,
                    c,
                )
            };
            preview_rows = preview_rows.push(
                row![
                    column![
                        text(kind.title())
                            .size(12)
                            .font(appearance::font_semibold())
                            .color(c.ink),
                        text(kind.trigger_hint()).size(11).color(c.muted),
                    ]
                    .spacing(1)
                    .width(Fill),
                    action_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }

        let mut appearance = column![
            text("Appearance & experience")
                .size(20)
                .font(appearance::font_semibold()),
            appearance::kicker("Color theme", c),
            theme_swatches,
            appearance::sub_card(
                column![
                    appearance::kicker("Motion & celebrations", c),
                    checkbox(self.motion)
                        .label("Animate token burn")
                        .style(appearance::checkbox_style)
                        .on_toggle(Message::Motion),
                    row![
                        column![
                            text("Milestone animations")
                                .size(12)
                                .font(appearance::font_semibold()),
                            appearance::tip(
                                text(self.celebration_level.description())
                                    .size(11)
                                    .color(c.muted),
                                "Full plays all GPU spectacles and flourishes; Subtle shows quiet corner badges without full-screen motion; Off silences overlays while keeping personal records saved.",
                                iced::widget::tooltip::Position::Top,
                                c,
                            ),
                        ]
                        .spacing(2)
                        .width(Fill),
                        pick_list(
                            trogdor::model::CelebrationLevel::ALL,
                            Some(self.celebration_level),
                            Message::CelebrationLevelChanged,
                        )
                        .width(104)
                        .padding([6, 10]),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    row![
                        checkbox(self.burnination_splash)
                            .label("Celebrate 1M+ tok/min burnination")
                            .style(appearance::checkbox_style)
                            .on_toggle(Message::BurninationSplash)
                            .width(Fill),
                        {
                            let raw_btn = button(
                                text("Preview").size(11).font(appearance::font_semibold()),
                            )
                            .padding([5, 10])
                            .style(secondary)
                            .on_press_maybe(
                                preview_enabled.then_some(Message::PreviewBurnination),
                            );
                            if preview_enabled {
                                Element::from(raw_btn)
                            } else {
                                appearance::tip(
                                    raw_btn,
                                    "Wait for routing switch to finish before previewing.",
                                    iced::widget::tooltip::Position::Left,
                                    c,
                                )
                            }
                        },
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    column![
                        checkbox(self.milestone_records.dragon_breath_hearth)
                            .label("Dragon Breath hearth (twin plumes)")
                            .style(appearance::checkbox_style)
                            .on_toggle(Message::DragonBreathHearth),
                        text(streak_caption).size(11).color(c.muted),
                    ]
                    .spacing(2),
                    checkbox(self.menu_bar_enabled)
                        .style(appearance::checkbox_style)
                        .label(if cfg!(target_os = "macos") {
                            "Show menu-bar status"
                        } else if cfg!(target_os = "windows") {
                            "Show system-tray status"
                        } else {
                            "Show top-bar status icon"
                        })
                        .on_toggle(Message::MenuBar),
                    row![
                        column![
                            text(if cfg!(target_os = "macos") {
                                "Default menu-bar display"
                            } else {
                                "Default system-bar display"
                            })
                            .size(12)
                            .font(appearance::font_semibold()),
                            text("Screen shown first when you open the status bar icon (normal default: Token burn).")
                                .size(11)
                                .color(c.muted),
                        ]
                        .spacing(2)
                        .width(Fill),
                        pick_list(
                            trogdor::model::StatusBarView::ALL,
                            Some(self.status_bar_view),
                            Message::StatusBarDefault,
                        )
                        .width(142)
                        .padding([6, 10]),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                ]
                .spacing(9),
                c,
            ),
            appearance::sub_card(
                column![
                    preview_header,
                    text("Preview any milestone animation on demand (respects Animate token burn).")
                        .size(11)
                        .color(c.muted),
                    preview_rows,
                ]
                .spacing(8),
                c,
            ),
            appearance::sub_card(
                column![
                    row![
                        appearance::kicker("Routing engine", c),
                        Space::new().width(Fill),
                        text(self.routing_header()).size(11).color(c.accent),
                    ]
                    .align_y(Alignment::Center),
                    row![
                        self.crew_mode_toggle(),
                        Space::new().width(Fill),
                        button(
                            text("Policies →")
                                .size(12)
                                .font(appearance::font_semibold())
                        )
                        .padding([7, 12])
                        .style(secondary)
                        .on_press(Message::Navigate(Page::Routing)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(8),
                c,
            ),
        ]
        .spacing(10);
        if self.preferences_saving {
            appearance = appearance.push(text("Saving preferences…").size(11).color(c.muted));
        }

        let valid = self.fire_values();
        let live_burn = self.live_burn();
        let live_intensity = self.fire.intensity(live_burn);
        const STAGE_META: [(&str, &str, f32); 4] = [
            ("Embers · 25%", "Embers", 0.25),
            ("Flames · 50%", "Flames", 0.50),
            ("Blaze · 75%", "Blaze", 0.75),
            ("Full fire · 100%", "Full fire", 1.00),
        ];
        let preview_stage = self.fire_preview_stage.filter(|&i| i < 4);
        let preview_intensity = match preview_stage {
            Some(i) => STAGE_META[i].2,
            None if live_intensity > 0.05 => live_intensity,
            None => 0.78,
        };
        let preview_time = if self.motion {
            self.elapsed
        } else {
            2.7 + preview_stage.map_or(0.0, |i| i as f32 * 0.6)
        };
        let preview_bg = if self.theme == DesktopTheme::Paper {
            c.raised
        } else {
            c.well
        };
        let preview_kicker = match preview_stage {
            Some(_) if !self.motion => "Previewing stage · static",
            Some(_) => "Previewing stage",
            None => "Live burn intensity",
        };
        let preview_headline = match preview_stage {
            Some(i) => {
                let (_, short_name, pct) = STAGE_META[i];
                let draft = self.fire_draft[i].trim();
                if draft.is_empty() {
                    format!("{short_name} · {:.0}%", pct * 100.0)
                } else {
                    format!("{short_name} · {:.0}% ({draft}/m)", pct * 100.0)
                }
            }
            None => format!("{:.0} tok/m · {:.0}%", live_burn, live_intensity * 100.0),
        };
        let preview_right: Element<'_, Message> = if preview_stage.is_some() {
            let live_bg = appearance::mix(c.surface, c.positive, 0.16);
            let live_border = appearance::mix(c.border_subtle, c.positive, 0.55);
            button(
                row![
                    appearance::status_dot(c.positive, 6.0),
                    text("↺ Live").size(11).font(appearance::font_semibold()),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 10])
            .style(move |_, status| {
                let hovered = matches!(status, button::Status::Hovered);
                button::Style {
                    background: Some(if hovered { c.raised } else { live_bg }.into()),
                    text_color: c.ink,
                    border: Border {
                        width: 1.0,
                        color: if hovered { c.positive } else { live_border },
                        radius: 999.into(),
                    },
                    ..Default::default()
                }
            })
            .on_press(Message::FirePreviewStage(None))
            .into()
        } else {
            appearance::pill(
                if live_intensity > 0.05 {
                    "Live"
                } else {
                    "Idle demo"
                },
                c.accent,
                appearance::mix(c.surface, c.accent, 0.14),
                appearance::mix(c.border_subtle, c.accent, 0.45),
            )
        };
        let fire_preview = container(
            stack![
                shader(
                    flame::Flame::settings_hearth(
                        preview_time,
                        preview_intensity,
                        self.theme,
                        !self.motion || self.args.capture.is_some(),
                    )
                    .with_capture_stick(self.args.capture_stick)
                    .with_streak_tier(self.active_streak_tier()),
                )
                .width(Fill)
                .height(62),
                container(
                    row![
                        column![
                            appearance::kicker(preview_kicker, c),
                            text(preview_headline)
                                .size(14)
                                .font(appearance::font_mono_bold()),
                        ]
                        .spacing(2),
                        Space::new().width(Fill),
                        preview_right,
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .width(Fill)
                .height(62),
            ]
            .width(Fill)
            .height(62),
        )
        .clip(true)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(preview_bg.into()),
            border: Border {
                width: 1.0,
                color: if preview_stage.is_some() {
                    appearance::mix(c.border_subtle, c.accent, 0.55)
                } else {
                    c.border_subtle
                },
                radius: 9.into(),
            },
            ..Default::default()
        });

        let mut fire = column![
            text("Fire stages")
                .size(20)
                .font(appearance::font_semibold()),
            text(
                "Observed tokens/min thresholds · click Preview beside any tier to test its blaze."
            )
            .size(12)
            .color(c.muted),
            fire_preview,
        ]
        .spacing(10);
        let stage_dots = [c.muted, c.warning, c.accent, c.negative];
        for (i, (label, _, _)) in STAGE_META.into_iter().enumerate() {
            let active = preview_stage == Some(i);
            let active_bg = appearance::mix(c.surface, c.accent, 0.16);
            let preview_btn = button(if active {
                Element::from(
                    row![
                        appearance::status_dot(c.accent, 6.0),
                        text("Active").size(11).font(appearance::font_semibold()),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
            } else {
                Element::from(
                    text("Preview")
                        .size(11)
                        .font(appearance::font_semibold())
                        .width(Fill)
                        .align_x(Alignment::Center),
                )
            })
            .padding([6, 10])
            .width(78)
            .style(move |_, status| {
                let hovered = matches!(status, button::Status::Hovered);
                button::Style {
                    background: Some(
                        if active {
                            active_bg
                        } else if hovered {
                            c.surface
                        } else {
                            c.raised
                        }
                        .into(),
                    ),
                    text_color: c.ink,
                    border: Border {
                        width: if active { 1.5 } else { 1.0 },
                        color: if active || hovered { c.accent } else { c.line },
                        radius: 999.into(),
                    },
                    ..Default::default()
                }
            })
            .on_press(Message::FirePreviewStage(if active {
                None
            } else {
                Some(i)
            }));

            fire = fire.push(
                row![
                    row![
                        appearance::status_dot(stage_dots[i], 7.0),
                        text(label).size(13).font(if active {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        }),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center)
                    .width(Fill),
                    text_input("tokens/min", &self.fire_draft[i])
                        .on_input(move |v| Message::FireThreshold(i, v))
                        .padding([7, 9])
                        .width(116),
                    preview_btn,
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        if let Err(err) = &valid {
            fire = fire.push(text(err.clone()).size(12).color(c.negative));
        }
        fire = fire.push(Space::new().height(Fill)).push(
            button(
                text("Save fire stages")
                    .size(13)
                    .font(appearance::font_semibold()),
            )
            .style(primary)
            .padding([9, 14])
            .on_press_maybe(
                (valid.is_ok() && !self.preferences_saving).then_some(Message::SaveFire),
            ),
        );

        let about_view = || -> Element<'_, Message> {
            let tribute_card = appearance::rail_card(
                column![
                    text("In honor of QZW, RIP Homie.")
                        .size(16)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                    text("\"Cookie fall on floor, same time pick up!\"")
                        .size(14)
                        .font(Font::MONOSPACE)
                        .color(c.ink),
                ]
                .spacing(6),
                c.accent,
                c,
            )
            .height(56);

            let info_tile = |k: &'static str, v: &'static str| {
                appearance::well_box(
                    column![
                        appearance::kicker(k, c),
                        text(v).size(12).font(Font::MONOSPACE).color(c.ink),
                    ]
                    .spacing(2),
                    c,
                )
                .width(Length::FillPortion(1))
            };

            let rerun_setup_btn: Element<'_, Message> = {
                let can_rerun = !self.busy
                    && !self.args.demo
                    && !self.host_mutation_busy()
                    && self.routing_mode() == RoutingMode::Standalone;
                let btn = button(
                    text("Re-run setup wizard")
                        .size(12)
                        .font(appearance::font_semibold()),
                )
                .padding([6, 11])
                .style(secondary)
                .on_press_maybe(can_rerun.then_some(Message::OpenSetup));
                if self.routing_mode() == RoutingMode::Crew {
                    appearance::tip(
                        btn,
                        "Switch to Trogdor standalone mode to run the setup wizard.",
                        iced::widget::tooltip::Position::Top,
                        c,
                    )
                } else {
                    btn.into()
                }
            };

            let left_scroll = column![
                row![
                    image(self.wordmark.clone()).width(44).height(44),
                    column![
                        text("TROGDOR").size(20).font(appearance::font_mono_bold()),
                        text(format!(
                            "{} · v{}",
                            icon::TAGLINE,
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(11)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                    ]
                    .spacing(2)
                    .width(Fill),
                    rerun_setup_btn,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                text("Consummate V's. One beefy arm. Zero credential tampering.")
                    .size(11)
                    .color(c.muted),
                text("Why Trogdor?")
                    .size(15)
                    .font(appearance::font_semibold()),
                text(
                    "We chose this visual and name to honor a friend who passed some time ago. \
                     He was a huge fan of Homestar Runner and Trogdor — the kind of friend whose \
                     humor, energy, and one-liners stay with you forever.",
                )
                .size(12)
                .color(c.muted),
                tribute_card,
                row![
                    info_tile("Storage", "Local SQLite"),
                    info_tile("Probes", "Read-only"),
                    info_tile("Renderer", "Iced + wgpu"),
                ]
                .spacing(8),
                appearance::well_box(
                    column![
                        appearance::kicker("Original soundtrack", c),
                        text(SOUNDTRACK_ATTRIBUTION).size(12).color(c.ink),
                    ]
                    .spacing(2),
                    c,
                ),
                appearance::well_box(
                    row![
                        column![
                            appearance::kicker("Burnination celebration", c),
                            text("Trigger the full-screen 1M+ tok/min dragon animation.")
                                .size(11)
                                .color(c.muted),
                        ]
                        .spacing(2)
                        .width(Fill),
                        {
                            let raw_btn = button(
                                text("Test celebration")
                                    .size(11)
                                    .font(appearance::font_semibold()),
                            )
                            .padding([6, 12])
                            .style(secondary)
                            .on_press_maybe(
                                self.routing_target
                                    .is_none()
                                    .then_some(Message::PreviewBurnination),
                            );
                            if self.routing_target.is_none() {
                                Element::from(raw_btn)
                            } else {
                                appearance::tip(
                                    raw_btn,
                                    "Wait for routing switch to finish before previewing.",
                                    iced::widget::tooltip::Position::Left,
                                    c,
                                )
                            }
                        },
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    c,
                ),
                text("Keep the fire burning — and burninate responsibly.")
                    .size(12)
                    .color(c.muted),
            ]
            .spacing(8);

            let support_item = |title: &'static str, detail: &'static str| {
                appearance::well_box(
                    column![
                        text(title)
                            .size(13)
                            .font(appearance::font_semibold())
                            .color(c.ink),
                        text(detail).size(11).color(c.muted),
                    ]
                    .spacing(2),
                    c,
                )
            };

            let right_scroll = column![
                text("Support Homestar Runner")
                    .size(19)
                    .font(appearance::font_semibold()),
                text(
                    "If Trogdor brings a grin to your terminal, please support Homestar Runner \
                     and keep the spirit alive:",
                )
                .size(12)
                .color(c.muted),
                support_item(
                    "Buy some merch",
                    "Grab a shirt, hoodie, or classic Trogdor gear from their official shop.",
                ),
                support_item(
                    "Watch their videos",
                    "Queue up classic Strong Bad Emails, toons, and shorts.",
                ),
                support_item(
                    "Play their games",
                    "Fire up Trogdor!, Peasant's Quest, and the arcade classics.",
                ),
                appearance::sub_card(text(HOMESTAR_DISCLAIMER).size(11).color(c.muted), c,),
            ]
            .spacing(8);

            let right_actions = row![
                button(
                    text("Visit homestarrunner.com ↗")
                        .size(13)
                        .font(appearance::font_semibold())
                        .width(Fill)
                        .align_x(Alignment::Center)
                )
                .padding([9, 14])
                .width(Fill)
                .style(primary)
                .on_press(Message::OpenHomestarUrl),
                appearance::tip(
                    button(text("Copy").size(12).font(appearance::font_semibold()))
                        .padding([9, 13])
                        .style(secondary)
                        .on_press(Message::CopyHomestarUrl),
                    "Copy https://homestarrunner.com",
                    iced::widget::tooltip::Position::Top,
                    c,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let left_col =
                scrollable(container(left_scroll).padding(iced::padding::right(8))).height(Fill);
            let right_col = column![
                scrollable(container(right_scroll).padding(iced::padding::right(8))).height(Fill),
                right_actions,
            ]
            .spacing(8)
            .height(Fill);

            let body = row![
                panel(left_col, c).width(Fill).height(Fill),
                panel(right_col, c).width(Fill).height(Fill),
            ]
            .spacing(12)
            .height(Fill);

            column![self.updates_card(c), body]
                .spacing(8)
                .height(Fill)
                .into()
        };

        let content: Element<'_, Message> = match self.settings_tab {
            SettingsTab::Refresh => self.refresh_view(),
            SettingsTab::Shims => self.shims_view(),
            SettingsTab::About => about_view(),
            SettingsTab::Music => row![
                panel(sound, c).width(Fill).height(Fill),
                panel(appearance, c).width(Fill).height(Fill)
            ]
            .spacing(14)
            .height(Fill)
            .into(),
            SettingsTab::Appearance => row![
                panel(fire, c).width(Fill).height(Fill),
                panel(
                    scrollable(container(appearance).padding(iced::padding::right(14)))
                        .height(Fill),
                    c,
                )
                .width(Fill)
                .height(Fill)
            ]
            .spacing(14)
            .height(Fill)
            .into(),
        };
        let tab_button = |label: &'static str, tab: SettingsTab| {
            let active = self.settings_tab == tab;
            button(text(label).size(12).font(if active {
                appearance::font_semibold()
            } else {
                Font::DEFAULT
            }))
            .padding([7, 13])
            .style(appearance::segment_button(active))
            .on_press(Message::SettingsTab(tab))
        };
        column![
            appearance::segmented_track(
                row![
                    tab_button("Appearance & fire", SettingsTab::Appearance),
                    tab_button("Music", SettingsTab::Music),
                    tab_button("Refresh rates", SettingsTab::Refresh),
                    tab_button("System shims", SettingsTab::Shims),
                    {
                        let active = self.settings_tab == SettingsTab::About;
                        let label = text("About").size(12).font(if active {
                            appearance::font_semibold()
                        } else {
                            Font::DEFAULT
                        });
                        let body: Element<'_, Message> = if self.update_badge_visible() {
                            row![label, appearance::status_dot(c.accent, 6.0)]
                                .spacing(6)
                                .align_y(Alignment::Center)
                                .into()
                        } else {
                            label.into()
                        };
                        button(body)
                            .padding([7, 13])
                            .style(appearance::segment_button(active))
                            .on_press(Message::SettingsTab(SettingsTab::About))
                    },
                ]
                .spacing(3),
                c,
            ),
            content
        ]
        .spacing(12)
        .height(Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::{HOMESTAR_DISCLAIMER, SOUNDTRACK_ATTRIBUTION};

    #[test]
    fn about_attributes_original_tracks_and_homestar_disclaimer() {
        for track in trogdor::model::MusicTrack::ALL {
            assert!(
                SOUNDTRACK_ATTRIBUTION.contains(&track.to_string()),
                "About must name {track}"
            );
        }
        assert!(SOUNDTRACK_ATTRIBUTION.contains("original MP3"));
        assert!(HOMESTAR_DISCLAIMER.contains("Not affiliated with Homestar Runner"));
    }
}
