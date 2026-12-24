//! UI sounds and background music. Silent when there is no output device.
//! Everything audio runs on its own thread, so no call here can block the UI.
use crate::{config::Config, theme::Theme, ui::Sfx};
use rodio::{ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, SampleRate, Source, buffer::SamplesBuffer, cpal};
use std::{
    collections::HashMap,
    fs::File,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc},
    time::{Duration, Instant},
};

pub struct Audio { tx: mpsc::Sender<Msg> }

enum Msg {
    Configure { sounds: HashMap<String, PathBuf>, music: Vec<PathBuf>, sfx: f32, music_volume: f32 },
    Play(Sfx),
    Suspend,
    Resume,
}

impl Audio {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        if let Err(e) = std::thread::Builder::new().name("audio".into()).spawn(move || Engine::new().run(rx)) {
            log::warn!("audio thread: {e}");
        }
        Self { tx }
    }
    // A dead audio thread only means silence, so send errors are ignored.
    pub fn configure(&mut self, theme: &Theme, cfg: &Config) {
        let _ = self.tx.send(Msg::Configure { sounds: theme.sounds.clone(), music: theme.music.clone(), sfx: cfg.sfx_volume, music_volume: cfg.music_volume });
    }
    pub fn play(&mut self, s: Sfx) { let _ = self.tx.send(Msg::Play(s)); }
    /// Called when a game starts or the window is hidden. Releases the device.
    pub fn suspend(&mut self) { let _ = self.tx.send(Msg::Suspend); }
    pub fn resume(&mut self) { let _ = self.tx.send(Msg::Resume); }
}
impl Default for Audio { fn default() -> Self { Self::new() } }

const ALL: [Sfx; 13] = [Sfx::Navigate, Sfx::Select, Sfx::Back, Sfx::FolderOpen, Sfx::FolderClose, Sfx::Launch, Sfx::Error,
    Sfx::Notification, Sfx::GridZoomIn, Sfx::GridZoomOut, Sfx::Pop, Sfx::SliderIncrease, Sfx::SliderDecrease];
const RATE: u32 = 44_100;
const VOICES: usize = 4;
const MAX_SOUND_BYTES: u64 = 4 << 20;
const MAX_SOUND_SAMPLES: usize = 48_000 * 2 * 10;

/// Theme file base name.
fn base_name(s: Sfx) -> &'static str {
    match s {
        Sfx::Navigate => "navigate", Sfx::Select => "select", Sfx::Back => "back", Sfx::FolderOpen => "folder_open",
        Sfx::FolderClose => "folder_close", Sfx::Launch => "launch", Sfx::Error => "error", Sfx::Notification => "notification",
        Sfx::GridZoomIn => "grid_zoom_in", Sfx::GridZoomOut => "grid_zoom_out", Sfx::Pop => "pop",
        Sfx::SliderIncrease => "slider_increase", Sfx::SliderDecrease => "slider_decrease",
    }
}

/// Built-in blip: short notes in sequence, each with a 4 ms attack and a squared decay.
fn synth(s: Sfx) -> Vec<f32> {
    // (start Hz, end Hz, milliseconds, triangle)
    let notes: &[(f32, f32, u32, bool)] = match s {
        Sfx::Navigate => &[(880., 880., 35, false)],
        Sfx::Select => &[(660., 660., 45, false), (990., 990., 70, false)],
        Sfx::Back => &[(660., 660., 45, false), (440., 440., 70, false)],
        Sfx::FolderOpen => &[(440., 880., 110, false)],
        Sfx::FolderClose => &[(880., 440., 110, false)],
        Sfx::Launch => &[(523., 523., 70, true), (659., 659., 70, true), (784., 784., 180, true)],
        Sfx::Error => &[(220., 220., 90, true), (185., 185., 140, true)],
        Sfx::Notification => &[(988., 988., 90, false), (1319., 1319., 160, false)],
        Sfx::GridZoomIn => &[(500., 760., 70, true)],
        Sfx::GridZoomOut => &[(760., 500., 70, true)],
        Sfx::Pop => &[(300., 900., 45, false)],
        Sfx::SliderIncrease => &[(1100., 1200., 28, true)],
        Sfx::SliderDecrease => &[(900., 800., 28, true)],
    };
    let mut out = vec![];
    for &(from, to, ms, triangle) in notes {
        let n = (RATE * ms / 1000) as usize;
        let mut phase = 0f32;
        for i in 0..n {
            let t = i as f32 / n as f32;
            phase = (phase + (from + (to - from) * t) / RATE as f32).fract();
            let wave = if triangle { 4. * (phase - 0.5).abs() - 1. } else { (phase * std::f32::consts::TAU).sin() };
            let env = (i as f32 / (RATE as f32 * 0.004)).min(1.) * (1. - t) * (1. - t);
            out.push(wave * env * 0.16);
        }
    }
    out
}

fn builtin(s: Sfx) -> Option<SamplesBuffer> { Some(SamplesBuffer::new(ChannelCount::new(1)?, SampleRate::new(RATE)?, synth(s))) }

fn open_track(p: &PathBuf) -> Option<Decoder<std::io::BufReader<File>>> {
    File::open(p).ok().and_then(|f| Decoder::try_from(f).ok())
}

fn decode(p: &PathBuf) -> Option<SamplesBuffer> {
    if std::fs::metadata(p).ok()?.len() > MAX_SOUND_BYTES { return None }
    let d = open_track(p)?;
    let (channels, rate) = (d.channels(), d.sample_rate());
    let data: Vec<f32> = d.take(MAX_SOUND_SAMPLES).collect();
    (!data.is_empty()).then(|| SamplesBuffer::new(channels, rate, data))
}

#[derive(Default)]
struct Engine {
    stream: Option<MixerDeviceSink>,
    lost: Arc<AtomicBool>,
    /// Set after a failed open so a machine with no device is not retried on every key press.
    failed: bool,
    suspended: bool,
    sounds: HashMap<Sfx, SamplesBuffer>,
    theme_sounds: HashMap<String, PathBuf>,
    voices: Vec<(Sfx, Instant, Player)>,
    sfx_volume: f32,
    music_volume: f32,
    tracks: Vec<PathBuf>,
    next: usize,
    music: Option<Player>,
    resume_at: Duration,
}

impl Engine {
    fn new() -> Self {
        let mut e = Self { sfx_volume: 0.6, music_volume: 0.35, ..Default::default() };
        e.sounds = ALL.iter().filter_map(|&s| Some((s, builtin(s)?))).collect();
        e
    }

    fn run(mut self, rx: mpsc::Receiver<Msg>) {
        loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(m) => self.handle(m),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
            if self.lost.swap(false, Ordering::Relaxed) { self.close(); }
            self.feed_music();
        }
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Configure { sounds, music, sfx, music_volume } => {
                (self.sfx_volume, self.music_volume, self.failed) = (sfx, music_volume, false);
                if sounds != self.theme_sounds {
                    self.sounds = ALL.iter().filter_map(|&s| {
                        Some((s, sounds.get(base_name(s)).and_then(decode).or_else(|| builtin(s))?))
                    }).collect();
                    self.theme_sounds = sounds;
                }
                if music != self.tracks {
                    (self.tracks, self.next, self.music, self.resume_at) = (music, 0, None, Duration::ZERO);
                }
                for (_, _, p) in &self.voices { p.set_volume(self.sfx_volume) }
                if let Some(p) = &self.music { p.set_volume(self.music_volume) }
            }
            Msg::Play(s) => self.play(s),
            Msg::Suspend => { self.suspended = true; self.close(); }
            Msg::Resume => (self.suspended, self.failed) = (false, false),
        }
    }

    /// Drop players and the stream, remembering where the music was.
    fn close(&mut self) {
        if let Some(p) = self.music.take() {
            self.resume_at = p.get_pos();
            // `next` points past the current track.
            self.next = self.next.saturating_sub(1);
        }
        self.voices.clear();
        self.stream = None;
    }

    fn open(&mut self) -> bool {
        if self.suspended || self.failed { return false }
        if self.stream.is_some() { return true }
        let lost = self.lost.clone();
        let opened = DeviceSinkBuilder::from_default_device().and_then(|b| b.with_error_callback(move |e: cpal::Error| {
            if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated) { lost.store(true, Ordering::Relaxed) }
        }).open_sink_or_fallback());
        match opened {
            Ok(mut s) => { s.log_on_drop(false); self.stream = Some(s); }
            Err(e) => { log::warn!("no audio output: {e}"); self.failed = true; }
        }
        self.stream.is_some()
    }

    fn play(&mut self, s: Sfx) {
        if self.sfx_volume <= 0. || !self.open() { return }
        let now = Instant::now();
        // Held directions repeat fast: the same sound restarts rather than stacking.
        if self.voices.iter().any(|(k, at, _)| *k == s && now - *at < Duration::from_millis(30)) { return }
        self.voices.retain(|(k, _, p)| *k != s && !p.empty());
        if self.voices.len() >= VOICES { self.voices.remove(0); }
        let (Some(stream), Some(sound)) = (&self.stream, self.sounds.get(&s)) else { return };
        let p = Player::connect_new(stream.mixer());
        p.set_volume(self.sfx_volume);
        p.append(sound.clone());
        self.voices.push((s, now, p));
    }

    fn feed_music(&mut self) {
        if self.tracks.is_empty() || self.music_volume <= 0. || self.music.as_ref().is_some_and(|p| !p.empty()) || !self.open() { return }
        let Some(stream) = &self.stream else { return };
        let player = self.music.take().unwrap_or_else(|| Player::connect_new(stream.mixer()));
        player.set_volume(self.music_volume);
        for _ in 0..self.tracks.len() {
            let i = self.next % self.tracks.len();
            self.next = i + 1;
            if let Some(track) = self.tracks.get(i).and_then(open_track) {
                player.append(track);
                if !self.resume_at.is_zero() { let _ = player.try_seek(std::mem::take(&mut self.resume_at)); }
                self.music = Some(player);
                return;
            }
        }
        log::warn!("no playable music in this theme");
        self.tracks.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtin_blips_are_short_quiet_and_distinct() {
        let all: Vec<_> = ALL.iter().map(|&s| synth(s)).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(!a.is_empty() && a.len() < RATE as usize / 2);
            assert!(a.iter().all(|v| v.abs() <= 0.17));
            assert!(a.first().unwrap().abs() < 0.01 && a.last().unwrap().abs() < 0.01, "no clicks");
            assert!(all.iter().skip(i + 1).all(|b| a != b));
        }
    }

    #[test]
    fn every_call_is_safe_without_a_theme() {
        let mut a = Audio::new();
        a.configure(&Theme::builtin(true), &Config::default());
        a.suspend();
        a.play(Sfx::Select);
        a.resume();
    }
}
