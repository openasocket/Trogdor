use super::*;
use appearance::{panel, primary, secondary};
use iced::{
    Fill,
    widget::{Space, button, checkbox, column, pick_list, row, slider, text, text_input},
};

impl App {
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
            checkbox(self.menu_bar_enabled).label("Show macOS menu-bar status").on_toggle(Message::MenuBar),
            text("Menu shows accounts, usage and provisional routes. Closing Trogdor also closes its menu.").size(12).color(c.muted),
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
        column![
            row![
                button("Appearance & fire")
                    .padding(10)
                    .style(if self.settings_music {
                        secondary
                    } else {
                        primary
                    })
                    .on_press(Message::SettingsMusic(false)),
                button("Music")
                    .padding(10)
                    .style(if self.settings_music {
                        primary
                    } else {
                        secondary
                    })
                    .on_press(Message::SettingsMusic(true))
            ]
            .spacing(8),
            row![
                panel(left, c).width(Fill).height(Fill),
                panel(appearance, c).width(Fill).height(Fill)
            ]
            .spacing(14)
            .height(Fill)
        ]
        .spacing(12)
        .height(Fill)
        .into()
    }
}
