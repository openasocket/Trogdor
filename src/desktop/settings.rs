use super::*;
use appearance::{panel, primary, secondary};
use iced::{
    Fill,
    widget::{Space, button, checkbox, column, pick_list, row, slider, text, text_input},
};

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
        let active = self.refresh.get(&self.refresh_provider);
        let mut controls = column![
            text("Refresh rates").size(24),
            text("Choose how often Trogdor reads each provider.")
                .size(13)
                .color(c.muted),
            pick_list(
                refresh::PROVIDERS
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>(),
                Some(self.refresh_provider.clone()),
                Message::RefreshProvider
            )
            .padding(10)
            .width(Fill),
            row![
                text(if cloud {
                    "Local recorded usage · seconds"
                } else {
                    "Local CLI usage · seconds"
                })
                .size(13)
                .width(Fill),
                text_input("5", &self.refresh_usage)
                    .on_input(Message::RefreshUsage)
                    .padding(10)
                    .width(135)
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center),
            text(if cloud {
                "Crew’s local model-use records, when available. No API request."
            } else {
                "Read local transcripts for tokens and velocity. 1–3,600 seconds."
            })
            .size(12)
            .color(c.muted),
        ]
        .spacing(10);
        if no_probe {
            controls = controls.push(text("No native quota adapter is available for this provider. Local usage remains configurable.").size(13).color(c.muted));
        } else {
            controls = controls
                .push(
                    row![
                        text(if cloud {
                            "OpenRouter API · seconds"
                        } else {
                            "Provider quota checks · seconds"
                        })
                        .size(13)
                        .width(Fill),
                        text_input(if cloud { "60" } else { "45" }, &self.refresh_quota)
                            .on_input(Message::RefreshQuota)
                            .padding(10)
                            .width(135)
                    ]
                    .spacing(12)
                    .align_y(iced::Alignment::Center),
                )
                .push(
                    text(if cloud {
                        "Balance, key usage, models and activity. 60–86,400 seconds."
                    } else {
                        "Native allowance probes · 15–86,400 seconds."
                    })
                    .size(12)
                    .color(c.muted),
                );
        }
        controls = controls
            .push(
                text(
                    valid
                        .as_ref()
                        .err()
                        .map(String::as_str)
                        .unwrap_or("Changes apply without restarting Trogdor.")
                        .to_owned(),
                )
                .size(12)
                .color(if valid.is_ok() { c.muted } else { c.negative }),
            )
            .push(
                row![
                    button("Save provider rates")
                        .padding(10)
                        .style(primary)
                        .on_press_maybe(
                            (valid.is_ok() && !self.preferences_saving)
                                .then_some(Message::SaveRefresh)
                        ),
                    button("Use defaults")
                        .padding(10)
                        .style(secondary)
                        .on_press(Message::ResetRefresh)
                ]
                .spacing(8),
            );
        let summary = column![
            text("Independent schedules").size(22),
            text(format!("{} · applied intervals", appearance::provider_name(&self.refresh_provider))).size(15).color(c.accent),
            text(format!("Local usage interval: {} s", active.usage_secs)).size(14),
            text(if no_probe { "Quota checks: unavailable".into() } else { format!("Quota/API interval: {} s", active.quota_secs) }).size(14),
            text("Local usage keeps updating during quota/API checks. Running checks finish normally; at most four native probes run at once.").size(13).color(c.muted),
            text("Slower polling leaves older readings on screen. Observation ages and routing freshness limits stay unchanged; stale quota cannot authorize a handoff.").size(13).color(c.muted),
            text("Refresh on an account or provider page checks now, without waiting for the timer. These settings only control Trogdor; Crew’s own refresh rates are unchanged.").size(13).color(c.muted),
            Space::new().height(Fill),
            text(if self.preferences_saving { "Saving preferences…" } else { "Save provider rates keeps these intervals for the next launch." }).size(12).color(c.muted),
        ].spacing(12);
        row![
            panel(controls, c).width(Fill).height(Fill),
            panel(summary, c).width(Fill).height(Fill)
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
    pub(super) fn settings_view(&self) -> Element<'_, Message> {
        let c = appearance::colors(self.theme);
        let sound = column![
            text("Console music").size(24),
            text("Your soundtrack while Trogdor is open.").color(c.muted),
            checkbox(self.music.enabled).label("Enable background music").on_toggle(Message::MusicEnabled),
            text("Track").size(13).color(c.muted),
            pick_list(MusicTrack::ALL, Some(self.music.track), Message::MusicTrack).padding(12).width(Fill),
            text(format!("Volume · {}%", self.music.volume)).size(13),
            slider(0..=100, self.music.volume, Message::MusicVolume),
            text("Both tracks loop and are included in the app. Playback stops when you close Trogdor.").size(13).color(c.muted),
            Space::new().height(8),
            text(if self.args.capture.is_some() { "Audio is silent in preview captures.".into() }
                else if let Some(error) = self.player.as_ref().and_then(music::Player::error) { error }
                else if self.player.is_none() { "The music player could not start. Reopen Trogdor to retry.".into() }
                else if self.music.enabled && self.player.as_ref().and_then(music::Player::applied) != Some(self.music) { "Starting audio…".into() }
                else if self.music.enabled { format!("Playing · {}", self.music.track) }
                else { "Music is off".into() }).size(13),
        ].spacing(16);
        let appearance = column![
            row![
                text("Appearance").size(20),
                Space::new().width(Fill),
                pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance)
                    .padding(10)
                    .width(145)
            ],
            checkbox(self.motion)
                .label("Animate token burn")
                .on_toggle(Message::Motion),
            checkbox(self.menu_bar_enabled)
                .label(if cfg!(target_os = "macos") {
                    "Show menu-bar status"
                } else if cfg!(target_os = "windows") {
                    "Show system-tray status"
                } else {
                    "Show top-bar status icon"
                })
                .on_toggle(Message::MenuBar),
            text("Status icon opens visual account graphs and provisional routes. Closing Trogdor also closes its status icon.").size(12).color(c.muted),
            Space::new().height(4),
            text(self.routing_header()).size(12).color(c.accent),
            self.crew_mode_toggle(),
            button("Routing policies").style(secondary).padding(10).on_press(Message::Navigate(Page::Routing)),
            Space::new().height(Fill),
            text(if self.preferences_saving {
                "Saving preferences…"
            } else {
                "Settings are saved on this computer."
            })
            .size(11)
            .color(c.muted),
        ]
        .spacing(10);
        let valid = self.fire_values();
        let mut fire = column![
            text("Fire stages").size(24),
            text("Observed tokens per minute · separate from routing limits")
                .size(12)
                .color(c.muted),
            text(format!(
                "Current burn: {:.0} tokens/min · {:.0}% intensity",
                self.live_burn(),
                self.fire.intensity(self.live_burn()) * 100.
            ))
            .size(14),
        ]
        .spacing(12);
        for (i, label) in [
            "Embers · 25%",
            "Flames · 50%",
            "Blaze · 75%",
            "Full fire · 100%",
        ]
        .into_iter()
        .enumerate()
        {
            fire = fire.push(
                row![
                    text(label).width(Fill),
                    text_input("tokens/min", &self.fire_draft[i])
                        .on_input(move |v| Message::FireThreshold(i, v))
                        .padding(9)
                        .width(150)
                ]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            );
        }
        fire = fire.push(text(valid.as_ref().err().map(String::as_str).unwrap_or("Intensity rises smoothly between stages. Full fire begins at the final threshold.").to_owned()).size(12).color(if valid.is_ok() { c.muted } else { c.negative }))
            .push(button("Save fire stages").style(primary).padding(10).on_press_maybe((valid.is_ok() && !self.preferences_saving).then_some(Message::SaveFire)));
        let left: Element<'_, Message> = if self.settings_music {
            sound.into()
        } else {
            fire.into()
        };
        let content: Element<'_, Message> = if self.settings_refresh {
            self.refresh_view()
        } else {
            row![
                panel(left, c).width(Fill).height(Fill),
                panel(appearance, c).width(Fill).height(Fill)
            ]
            .spacing(14)
            .height(Fill)
            .into()
        };
        column![
            row![
                button("Appearance & fire")
                    .padding(10)
                    .style(if self.settings_music || self.settings_refresh {
                        secondary
                    } else {
                        primary
                    })
                    .on_press(Message::SettingsMusic(false)),
                button("Music")
                    .padding(10)
                    .style(if self.settings_music && !self.settings_refresh {
                        primary
                    } else {
                        secondary
                    })
                    .on_press(Message::SettingsMusic(true)),
                button("Refresh rates")
                    .padding(10)
                    .style(if self.settings_refresh {
                        primary
                    } else {
                        secondary
                    })
                    .on_press(Message::SettingsRefresh)
            ]
            .spacing(8),
            content
        ]
        .spacing(12)
        .height(Fill)
        .into()
    }
}
