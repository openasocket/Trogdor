use super::*;
use appearance::{panel, primary, secondary};
use iced::{
    Alignment, Border, Fill, Font, Length,
    widget::{
        Space, button, checkbox, column, container, image, pick_list, row, shader, slider, stack,
        text, text_input,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    Appearance,
    Music,
    Refresh,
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
                .size(20)
                .font(appearance::font_semibold()),
            text("Choose how often Trogdor reads each provider's local usage and quota.")
                .size(12)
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
                    .padding(9)
                    .width(120)
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(11);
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
                        .padding(9)
                        .width(120)
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
        if let Err(err) = &valid {
            controls = controls.push(text(err.clone()).size(12).color(c.negative));
        }
        controls = controls.push(Space::new().height(Fill)).push(
            row![
                button(
                    text("Save provider rates")
                        .size(13)
                        .font(appearance::font_semibold())
                )
                .padding([9, 14])
                .style(primary)
                .on_press_maybe(
                    (valid.is_ok() && !self.preferences_saving).then_some(Message::SaveRefresh)
                ),
                button("Use defaults")
                    .padding([9, 14])
                    .style(secondary)
                    .on_press(Message::ResetRefresh)
            ]
            .spacing(8),
        );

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

        matrix = matrix.push(Space::new().height(Fill)).push(
            appearance::well_box(
                text(if self.preferences_saving {
                    "Saving preferences…"
                } else {
                    "Active accounts use these intervals; inactive standby accounts run a daily read-only check for overage readiness."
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

        // Theme visual swatch cards (clickable 1-click switching!)
        let mut theme_swatches = row![].spacing(8);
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
                        background: Some(tc.accent.into()),
                        border: Border {
                            radius: 3.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            ]
            .spacing(3);
            theme_swatches = theme_swatches.push(
                button(
                    column![
                        swatch_bar,
                        text(choice.to_string())
                            .size(12)
                            .font(if active {
                                appearance::font_semibold()
                            } else {
                                Font::DEFAULT
                            })
                            .color(c.ink),
                    ]
                    .spacing(6),
                )
                .padding([8, 10])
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
                        .on_toggle(Message::MusicEnabled),
                    appearance::kicker("Track", c),
                    pick_list(MusicTrack::ALL, Some(self.music.track), Message::MusicTrack)
                        .padding(10)
                        .width(Fill),
                    row![
                        appearance::kicker("Volume", c),
                        Space::new().width(Fill),
                        text(format!("{}%", self.music.volume))
                            .size(12)
                            .font(appearance::font_mono_bold()),
                    ],
                    slider(0..=100, self.music.volume, Message::MusicVolume),
                ]
                .spacing(10),
                c,
            ),
            appearance::well_box(text(audio_status).size(12).color(c.muted), c),
        ]
        .spacing(12);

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
                        .on_toggle(Message::Motion),
                    row![
                        checkbox(self.burnination_splash)
                            .label("Celebrate 1M+ tok/min burnination")
                            .on_toggle(Message::BurninationSplash)
                            .width(Fill),
                        button(text("Preview").size(11).font(appearance::font_semibold()))
                            .padding([5, 10])
                            .style(secondary)
                            .on_press_maybe(
                                self.routing_target
                                    .is_none()
                                    .then_some(Message::PreviewBurnination),
                            ),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    checkbox(self.menu_bar_enabled)
                        .label(if cfg!(target_os = "macos") {
                            "Show menu-bar status"
                        } else if cfg!(target_os = "windows") {
                            "Show system-tray status"
                        } else {
                            "Show top-bar status icon"
                        })
                        .on_toggle(Message::MenuBar),
                ]
                .spacing(9),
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
                            text("Routing policies →")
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
            appearance = appearance
                .push(Space::new().height(Fill))
                .push(text("Saving preferences…").size(11).color(c.muted));
        }

        let valid = self.fire_values();
        let live_burn = self.live_burn();
        let live_intensity = self.fire.intensity(live_burn);
        let preview_intensity = if live_intensity > 0.05 {
            live_intensity
        } else {
            0.78
        };
        let preview_time = if self.motion { self.elapsed } else { 2.7 };
        let preview_bg = if self.theme == DesktopTheme::Paper {
            c.raised
        } else {
            c.well
        };
        let fire_preview = container(
            stack![
                shader(flame::Flame::hearth(
                    preview_time,
                    preview_intensity,
                    self.theme,
                    !self.motion || self.args.capture.is_some(),
                ))
                .width(Fill)
                .height(62),
                container(
                    row![
                        column![
                            appearance::kicker("Live burn intensity", c),
                            text(format!(
                                "{:.0} tok/m · {:.0}%",
                                live_burn,
                                live_intensity * 100.0
                            ))
                            .size(14)
                            .font(appearance::font_mono_bold()),
                        ]
                        .spacing(2),
                        Space::new().width(Fill),
                        appearance::pill(
                            if live_intensity > 0.05 {
                                "Live"
                            } else {
                                "Preview"
                            },
                            c.accent,
                            appearance::mix(c.surface, c.accent, 0.14),
                            appearance::mix(c.border_subtle, c.accent, 0.45),
                        ),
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
                color: c.border_subtle,
                radius: 9.into(),
            },
            ..Default::default()
        });

        let mut fire = column![
            text("Fire stages")
                .size(20)
                .font(appearance::font_semibold()),
            text("Observed tokens/min thresholds · visual only, separate from routing limits.")
                .size(12)
                .color(c.muted),
            fire_preview,
        ]
        .spacing(10);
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
                    text(label).size(13).width(Fill),
                    text_input("tokens/min", &self.fire_draft[i])
                        .on_input(move |v| Message::FireThreshold(i, v))
                        .padding(8)
                        .width(142)
                ]
                .spacing(12)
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
            .height(74);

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

            let left_col = column![
                row![
                    image(self.wordmark.clone()).width(56).height(56),
                    column![
                        text("TROGDOR").size(22).font(appearance::font_mono_bold()),
                        text(format!(
                            "{} · v{}",
                            icon::TAGLINE,
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(12)
                        .font(appearance::font_semibold())
                        .color(c.accent),
                        text("Consummate V's. One beefy arm. Zero credential tampering.")
                            .size(11)
                            .color(c.muted),
                    ]
                    .spacing(2),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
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
                Space::new().height(Fill),
                text("Keep the fire burning — and burninate responsibly.")
                    .size(12)
                    .color(c.muted),
            ]
            .spacing(11);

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

            let right_col = column![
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
                appearance::sub_card(
                    text(
                        "Not affiliated with Homestar Runner in any way — we're just nostalgic fans \
                         who own a plushie and some merch of theirs (and you should become a fan as well!).",
                    )
                    .size(11)
                    .color(c.muted),
                    c,
                ),
                Space::new().height(Fill),
                row![
                    appearance::well_box(
                        text("https://homestarrunner.com")
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(c.accent),
                        c,
                    ),
                    button(
                        text("Copy link")
                            .size(12)
                            .font(appearance::font_semibold())
                    )
                    .padding([9, 14])
                    .style(primary)
                    .on_press(Message::CopyHomestarUrl),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(9);

            row![
                panel(left_col, c).width(Fill).height(Fill),
                panel(right_col, c).width(Fill).height(Fill),
            ]
            .spacing(14)
            .height(Fill)
            .into()
        };

        let content: Element<'_, Message> = match self.settings_tab {
            SettingsTab::Refresh => self.refresh_view(),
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
                panel(appearance, c).width(Fill).height(Fill)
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
                    tab_button("About", SettingsTab::About),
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
