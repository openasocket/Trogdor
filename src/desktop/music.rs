//! Audio stays in this process. Decode from embedded bytes; never extract or launch a player.
use rodio::{Decoder, OutputStreamBuilder, Sink};
use std::{
    io::Cursor,
    sync::{Arc, Mutex, mpsc},
    thread,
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

pub struct Player {
    sender: Option<mpsc::SyncSender<()>>,
    latest: Arc<Mutex<MusicPreferences>>,
    worker: Option<thread::JoinHandle<()>>,
    error: Arc<Mutex<Option<String>>>,
    applied: Arc<Mutex<Option<MusicPreferences>>>,
}
impl Player {
    pub fn new() -> std::io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<()>(1);
        let latest = Arc::new(Mutex::new(MusicPreferences::default()));
        let pending = latest.clone();
        let error = Arc::new(Mutex::new(None));
        let status = error.clone();
        let applied = Arc::new(Mutex::new(None));
        let worker_applied = applied.clone();
        let worker = thread::Builder::new().name("trogdor-music".into()).spawn(move || {
            let mut output = None;
            let mut playing: Option<(MusicTrack, Sink)> = None;
            while receiver.recv().is_ok() {
                // Store the newest value separately: a full wake queue must not lose a final slider change.
                let Ok(preferences) = pending.lock().map(|p| *p) else { break; };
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
                    if playing.as_ref().is_none_or(|(track, _)| *track != preferences.track) {
                        let sink = Sink::connect_new(output.as_ref().unwrap().mixer());
                        sink.set_volume(preferences.volume.min(100) as f32 / 100.);
                        // LoopedDecoder seeks the compressed stream, avoiding a full PCM buffer.
                        sink.append(Decoder::new_looped(Cursor::new(bytes(preferences.track)))?);
                        playing = Some((preferences.track, sink));
                    }
                    if let Some((_, sink)) = &playing { sink.set_volume(preferences.volume.min(100) as f32 / 100.); }
                    Ok(())
                })();
                if let Ok(mut applied) = worker_applied.lock() { *applied = result.as_ref().ok().map(|_| preferences); }
                if let Ok(mut error) = status.lock() {
                    *error = result.err().map(|_| "Audio output is unavailable. Check your output device, then turn music off and on to retry.".into());
                }
            }
        })?;
        Ok(Self {
            sender: Some(sender),
            latest,
            worker: Some(worker),
            error,
            applied,
        })
    }
    pub fn update(&self, preferences: MusicPreferences) {
        if let Ok(mut latest) = self.latest.lock() {
            *latest = preferences;
        }
        if let Some(sender) = &self.sender {
            let _ = sender.try_send(());
        }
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
                thread::sleep(std::time::Duration::from_millis(10));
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
    fn both_embedded_tracks_decode_and_loop_without_a_device() {
        for track in MusicTrack::ALL {
            let decoder = Decoder::try_from(Cursor::new(bytes(track))).unwrap();
            let frames = decoder.count();
            assert!(frames > 44100);
            let mut looped = Decoder::new_looped(Cursor::new(bytes(track))).unwrap();
            assert!(looped.sample_rate() > 0);
            assert_eq!(looped.by_ref().take(frames + 1000).count(), frames + 1000);
        }
    }
}
