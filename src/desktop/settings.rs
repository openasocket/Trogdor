use super::*;
use appearance::panel;
use iced::{
    Fill,
    widget::{Space, checkbox, column, pick_list, row, slider, text},
};

impl App {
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
            text("Appearance").size(24),
            text("Theme").size(13).color(c.muted),
            pick_list(DesktopTheme::ALL, Some(self.theme), Message::Appearance).padding(12).width(Fill),
            checkbox(self.motion).label("Animate token burn").on_toggle(Message::Motion),
            Space::new().height(12),
            text("Routing").size(20),
            text(if self.crew_locations.is_some() { "Crew compatibility mode" } else { "Trogdor standalone mode" }).size(16),
            text(if self.crew_locations.is_some() { "Crew manages account selection and failover. Trogdor reads the existing accounts and usage sources." } else { "Trogdor manages its private account profiles. Monitoring runs inside this app." }).size(13).color(c.muted),
            text(if self.preferences_saving { "Saving preferences…" } else { "Preferences are saved on this computer." }).size(12).color(c.muted),
        ].spacing(16);
        row![
            panel(sound, c).width(Fill).height(Fill),
            panel(appearance, c).width(Fill).height(Fill)
        ]
        .spacing(14)
        .into()
    }
}
