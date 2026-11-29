//! Audio stays in this process. Decode from embedded bytes; never extract or launch a player.
use rodio::{Decoder, OutputStreamBuilder, Sink, Source};
use std::{
    io::Cursor,
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::Duration,
};
use trogdor::model::{MusicPreferences, MusicTrack};

fn bytes(track: MusicTrack) -> &'static [u8] {
    match track {
        MusicTrack::BurnishedGrove => {
            include_bytes!("../../assets/audio/Burnished_Grove_2026-11-29T013741.mp3")
        }
        MusicTrack::DragonOfTheBuildForge => {
            include_bytes!("../../assets/audio/Dragon_of_the_Build_Forge_2026-11-28T214940.mp3")
        }
    }
}

fn build_seekable_decoder(
    track: MusicTrack,
) -> Result<Decoder<Cursor<&'static [u8]>>, rodio::decoder::DecoderError> {
    let raw = bytes(track);
    Decoder::builder()
        .with_data(Cursor::new(raw))
        .with_byte_len(raw.len() as u64)
        .with_hint("mp3")
        .with_seekable(true)
        .build()
}

fn build_seekable_looped(
    track: MusicTrack,
) -> Result<rodio::decoder::LoopedDecoder<Cursor<&'static [u8]>>, rodio::decoder::DecoderError> {
    let raw = bytes(track);
    Decoder::builder()
        .with_data(Cursor::new(raw))
        .with_byte_len(raw.len() as u64)
        .with_hint("mp3")
        .with_seekable(true)
        .build_looped()
}

/// Cached track duration computed once with O(1) heap (never buffers full PCM).
pub fn track_duration(track: MusicTrack) -> Duration {
    static GROVE: OnceLock<Duration> = OnceLock::new();
    static FORGE: OnceLock<Duration> = OnceLock::new();
    let cell = match track {
        MusicTrack::BurnishedGrove => &GROVE,
        MusicTrack::DragonOfTheBuildForge => &FORGE,
    };
    *cell.get_or_init(|| {
        let Ok(decoder) = build_seekable_decoder(track) else {
            return Duration::ZERO;
        };
        if let Some(d) = decoder.total_duration()
            && !d.is_zero()
        {
            return d;
        }
        // Fallback: streaming O(1)-heap sample count.
        let sr = decoder.sample_rate().max(1) as u64;
        let ch = decoder.channels().max(1) as u64;
        let samples = decoder.count() as u64;
        let secs = samples as f64 / (sr * ch) as f64;
        if secs.is_finite() && secs > 0.0 {
            Duration::from_secs_f64(secs)
        } else {
            Duration::ZERO
        }
    })
}

pub fn format_mm_ss(ms: u64) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackStatus {
    pub playing: bool,
    pub track: MusicTrack,
    pub pos_ms: u64,
    pub duration_ms: u64,
    pub applied_seek_seq: u64,
}

impl Default for PlaybackStatus {
    fn default() -> Self {
        let track = MusicPreferences::default().track;
        Self {
            playing: false,
            track,
            pos_ms: 0,
            duration_ms: track_duration(track).as_millis() as u64,
            applied_seek_seq: 0,
        }
    }
}

#[derive(Clone, Copy)]
struct PendingState {
    preferences: MusicPreferences,
    seek_seq: u64,
    seek_target: Option<Duration>,
}

pub struct Player {
    sender: Option<mpsc::SyncSender<()>>,
    latest: Arc<Mutex<PendingState>>,
    worker: Option<thread::JoinHandle<()>>,
    error: Arc<Mutex<Option<String>>>,
    applied: Arc<Mutex<Option<MusicPreferences>>>,
    playback: Arc<Mutex<PlaybackStatus>>,
}

impl Player {
    pub fn new() -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<()>(1);
        let initial_prefs = MusicPreferences::default();
        let latest = Arc::new(Mutex::new(PendingState {
            preferences: initial_prefs,
            seek_seq: 0,
            seek_target: None,
        }));
        let pending = latest.clone();
        let error = Arc::new(Mutex::new(None));
        let status_err = error.clone();
        let applied = Arc::new(Mutex::new(None));
        let worker_applied = applied.clone();
        let playback = Arc::new(Mutex::new(PlaybackStatus::default()));
        let worker_playback = playback.clone();

        let worker = thread::Builder::new().name("trogdor-music".into()).spawn(move || {
            let mut output = None;
            let mut playing: Option<(MusicTrack, Sink, u64)> = None;
            let mut last_seek_seq = 0u64;
            loop {
                // Block indefinitely when stopped (0% idle CPU); poll at 200ms only while playing.
                let woken = if playing.is_some() {
                    match receiver.recv_timeout(Duration::from_millis(200)) {
                        Ok(()) => true,
                        Err(mpsc::RecvTimeoutError::Timeout) => false,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match receiver.recv() {
                        Ok(()) => true,
                        Err(_) => break,
                    }
                };

                if woken {
                    // Copy and drop lock BEFORE touching Sink / try_seek to avoid UI contention.
                    let state = match pending.lock() {
                        Ok(mut guard) => {
                            let s = *guard;
                            guard.seek_target = None;
                            s
                        }
                        Err(_) => break,
                    };
                    // Always advance applied_seek_seq unconditionally so UI scrubber never freezes
                    // across track switches, disable races, or audio device errors.
                    last_seek_seq = last_seek_seq.max(state.seek_seq);
                    let preferences = state.preferences;
                    let result = (|| -> anyhow::Result<()> {
                        if !preferences.enabled {
                            playing = None;
                            output = None;
                            return Ok(());
                        }
                        if output.is_none() {
                            let mut stream = OutputStreamBuilder::open_default_stream()?;
                            stream.log_on_drop(false);
                            output = Some(stream);
                        }
                        let dur_ms =
                            u64::try_from(track_duration(preferences.track).as_millis())
                                .unwrap_or(u64::MAX);
                        if playing
                            .as_ref()
                            .is_none_or(|(track, _, _)| *track != preferences.track)
                        {
                            let sink = Sink::connect_new(output.as_ref().unwrap().mixer());
                            sink.set_volume(preferences.volume.min(100) as f32 / 100.);
                            sink.append(build_seekable_looped(preferences.track)?);
                            playing = Some((preferences.track, sink, dur_ms));
                        }
                        if let Some((track, sink, track_dur_ms)) = &mut playing {
                            sink.set_volume(preferences.volume.min(100) as f32 / 100.);
                            if let Some(raw_target) = state.seek_target {
                                let max_seek_ms = track_dur_ms.saturating_sub(250);
                                let raw_ms =
                                    u64::try_from(raw_target.as_millis()).unwrap_or(u64::MAX);
                                let clamped_ms = raw_ms.min(max_seek_ms);
                                let target = Duration::from_millis(clamped_ms);
                                if sink.try_seek(target).is_err() {
                                    // Clean fallback: rebuild looped source and seek fresh sink.
                                    let fresh = Sink::connect_new(output.as_ref().unwrap().mixer());
                                    fresh.set_volume(preferences.volume.min(100) as f32 / 100.);
                                    fresh.append(build_seekable_looped(*track)?);
                                    let _ = fresh.try_seek(target);
                                    *sink = fresh;
                                }
                            }
                        }
                        Ok(())
                    })();
                    if let Ok(mut applied_guard) = worker_applied.lock() {
                        *applied_guard = result.as_ref().ok().map(|_| preferences);
                    }
                    if let Ok(mut err_guard) = status_err.lock() {
                        *err_guard = result.err().map(|_| {
                            "Audio output is unavailable. Check your output device, then turn music off and on to retry.".into()
                        });
                    }
                }

                // Publish current playback position (modulo track duration for seamless looping).
                let current_track = pending
                    .lock()
                    .map(|p| p.preferences.track)
                    .unwrap_or_default();
                let snapshot = if let Some((track, sink, dur_ms)) = &playing {
                    let raw_ms = u64::try_from(sink.get_pos().as_millis()).unwrap_or(u64::MAX);
                    let pos_ms = if *dur_ms > 0 { raw_ms % *dur_ms } else { 0 };
                    PlaybackStatus {
                        playing: true,
                        track: *track,
                        pos_ms,
                        duration_ms: *dur_ms,
                        applied_seek_seq: last_seek_seq,
                    }
                } else {
                    PlaybackStatus {
                        playing: false,
                        track: current_track,
                        pos_ms: 0,
                        duration_ms: u64::try_from(track_duration(current_track).as_millis())
                            .unwrap_or(u64::MAX),
                        applied_seek_seq: last_seek_seq,
                    }
                };
                if let Ok(mut pb) = worker_playback.lock() {
                    *pb = snapshot;
                }
            }
        })?;
        Ok(Self {
            sender: Some(sender),
            latest,
            worker: Some(worker),
            error,
            applied,
            playback,
        })
    }

    pub fn update(&self, preferences: MusicPreferences) {
        if let Ok(mut latest) = self.latest.lock() {
            if latest.preferences.track != preferences.track {
                latest.seek_target = None;
            }
            latest.preferences = preferences;
        }
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(());
        }
    }

    pub fn seek(&self, seq: u64, target: Duration) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.seek_seq = latest.seek_seq.max(seq);
            latest.seek_target = Some(target);
        }
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(());
        }
    }

    pub fn status(&self) -> PlaybackStatus {
        self.playback.lock().map(|s| *s).unwrap_or_default()
    }

    pub fn applied(&self) -> Option<MusicPreferences> {
        self.applied.lock().ok().and_then(|p| *p)
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|s| s.clone())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::Source;

    #[test]
    #[ignore = "requires a real audio output device; runs silently at zero volume"]
    fn audio_device_start_switch_stop() {
        let player = Player::new().unwrap();
        let wait = |expected| {
            for _ in 0..300 {
                if player.applied() == Some(expected) {
                    return;
                }
                if let Some(error) = player.error() {
                    panic!("{error}");
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("Audio worker did not acknowledge preferences");
        };
        for track in MusicTrack::ALL {
            let preferences = MusicPreferences {
                enabled: true,
                track,
                volume: 0,
            };
            player.update(preferences);
            wait(preferences);
        }
        // Rapid updates must retain the final selection even when the wake channel fills.
        for i in 0..1000 {
            player.update(MusicPreferences {
                enabled: i % 2 == 0,
                volume: 0,
                ..Default::default()
            });
        }
        let stopped = MusicPreferences {
            enabled: false,
            volume: 0,
            ..Default::default()
        };
        player.update(stopped);
        wait(stopped);
    }

    #[test]
    fn both_embedded_tracks_decode_loop_and_seek_forward_and_backward_without_device() {
        for track in MusicTrack::ALL {
            let dur = track_duration(track);
            assert!(dur.as_secs() >= 10, "expected real duration for {track}");
            let mut looped = build_seekable_looped(track).unwrap();
            assert!(looped.sample_rate() > 0);
            // Forward seek to midpoint
            let mid = dur / 2;
            looped.try_seek(mid).expect("forward seek must succeed");
            assert!(looped.by_ref().take(1024).count() == 1024);
            // Backward seek back to 5 seconds
            looped
                .try_seek(Duration::from_secs(5))
                .expect("backward seek must succeed");
            assert!(looped.by_ref().take(1024).count() == 1024);
            // Clamped near-end seek
            let near_end = dur.saturating_sub(Duration::from_millis(500));
            looped
                .try_seek(near_end)
                .expect("near-end seek must succeed");
            assert!(looped.by_ref().take(256).count() == 256);
        }
        assert_eq!(format_mm_ss(0), "00:00");
        assert_eq!(format_mm_ss(65_000), "01:05");
    }

    #[test]
    fn seek_seq_advances_across_track_switch_and_disabled_state() {
        let player = Player::new().unwrap();
        // Queue a seek while disabled, then immediately switch tracks before worker processes.
        player.seek(7, Duration::from_secs(30));
        player.update(MusicPreferences {
            enabled: false,
            track: MusicTrack::DragonOfTheBuildForge,
            volume: 50,
        });
        let mut acked = false;
        for _ in 0..100 {
            let st = player.status();
            if st.applied_seek_seq >= 7 && st.track == MusicTrack::DragonOfTheBuildForge {
                acked = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            acked,
            "worker must advance applied_seek_seq even when disabled or switching tracks"
        );
    }
}
