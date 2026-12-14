// SPDX-License-Identifier: GPL-3.0-or-later
// Taken from NectarLink (https://github.com/thtbee/nectarlink, GPL-3.0-or-later).
//! One PC app's sound shared into a voice chat that's on this PC: what the
//! app plays is added to what the microphone records (docs/guide/calls.md).
//! Only that app's sound, so the other people's voices don't go back to them.
//! Windows only.

#![cfg_attr(not(windows), allow(dead_code))]

use std::{
    collections::VecDeque,
    sync::{LazyLock, Mutex},
};

use crate::voice::{Chain, Voice};

/// Sound held back before mixing starts, so uneven arrival doesn't leave gaps
/// (40 ms at 16 kHz).
const PREBUFFER: usize = 640;
/// The most held: older sound is dropped, so it never lags far behind (200 ms).
const MOST: usize = 3200;
/// The volume sharing starts at, in percent: under the voice.
pub const VOLUME: u32 = 30;
/// The most any volume can be turned up: some apps and mics are very quiet.
pub const LOUDEST: u32 = 1000;

/// The shared app's sound on its way into the microphone's (16-bit mono PCM).
#[derive(Debug, Default)]
struct Mix {
    queue: VecDeque<i16>,
    ready: bool,
}

impl Mix {
    fn push(&mut self, pcm: &[u8]) {
        self.queue.extend(pcm.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s)));
        let over = self.queue.len().saturating_sub(MOST);
        self.queue.drain(..over);
    }

    /// Adds the app's sound to `mic`, at `volume` percent.
    fn add(&mut self, mic: &mut [u8], volume: u32) {
        if !self.ready && self.queue.len() < PREBUFFER {
            return;
        }
        self.ready = true;
        for sample in mic.as_chunks_mut::<2>().0 {
            let Some(app) = self.queue.pop_front() else {
                self.ready = false;
                return;
            };
            let mixed =
                i32::from(i16::from_le_bytes(*sample)) + i32::from(app) * volume.min(LOUDEST) as i32 / 100;
            *sample = (mixed.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes();
        }
    }
}

/// An app playing sound on this PC.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct App {
    pub id: u32,
    pub name: String,
}

struct Shared {
    name: String,
    /// Recording stops when this goes.
    #[cfg(windows)]
    _capture: crate::platform::app_audio::Capture,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);
static MIX: Mutex<Option<Mix>> = Mutex::new(None);
static LEVEL: Mutex<u32> = Mutex::new(VOLUME);
/// The app stays picked, but the others don't hear it.
static PAUSED: Mutex<bool> = Mutex::new(false);

/// The volumes of a chat or call on this PC, in percent (100 is as it comes).
static FRIENDS: Mutex<u32> = Mutex::new(100);
static MIC: Mutex<u32> = Mutex::new(100);
static MUTED: Mutex<bool> = Mutex::new(false);
static DEAFENED: Mutex<bool> = Mutex::new(false);
/// The voice mixer on the microphone.
static VOICE: LazyLock<Mutex<Chain>> = LazyLock::new(Mutex::default);
/// The loudest each source has been since its level was last read.
static LEVELS: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);
/// The quietest a level bar shows.
const FLOOR_DB: f32 = -48.0;

/// Makes 16-bit PCM louder or quieter, without wrapping.
fn scale(pcm: &mut [u8], percent: u32) {
    if percent == 100 {
        return;
    }
    for sample in pcm.as_chunks_mut::<2>().0 {
        let scaled = i32::from(i16::from_le_bytes(*sample)) * percent as i32 / 100;
        *sample = (scaled.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes();
    }
}

pub fn friends_volume() -> u32 {
    *lock(&FRIENDS)
}

pub fn set_friends_volume(percent: u32) {
    *lock(&FRIENDS) = percent.min(LOUDEST);
}

pub fn mic_volume() -> u32 {
    *lock(&MIC)
}

pub fn set_mic_volume(percent: u32) {
    *lock(&MIC) = percent.min(LOUDEST);
}

/// The three volume sliders: Mobile, your mic and PC.
pub fn volumes() -> [u32; 3] {
    [friends_volume(), mic_volume(), volume()]
}

pub fn set_volumes([friends, mic, pc]: [u32; 3]) {
    set_friends_volume(friends);
    set_mic_volume(mic);
    set_volume(pc);
}

pub fn muted() -> bool {
    *lock(&MUTED)
}

pub fn set_muted(muted: bool) {
    *lock(&MUTED) = muted;
}

pub fn deafened() -> bool {
    *lock(&DEAFENED)
}

/// Friends off; the microphone stays as it is.
pub fn set_deafened(deafened: bool) {
    *lock(&DEAFENED) = deafened;
}

#[derive(Debug, Clone, Copy)]
pub enum Source {
    Friends,
    Mic,
    Music,
}

/// How full a level bar is for this sound: 0 at -48 dB and below, 1 at full scale.
pub fn meter(pcm: &[u8]) -> f32 {
    let peak = pcm.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s).unsigned_abs()).max();
    let db = 20.0 * (f32::from(peak.unwrap_or(0)) / 32768.0).log10();
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// Where a level bar turns yellow and then red: -12 dB, and -3 dB where the
/// sound is close to distorting.
const YELLOW_FROM: f32 = 1.0 - 12.0 / -FLOOR_DB;
const RED_FROM: f32 = 1.0 - 3.0 / -FLOOR_DB;

/// The green, yellow and red parts of a bar filled to `level`: each from and
/// to, empty when `to` isn't past `from`.
pub fn bar_parts(level: f32) -> [(f32, f32); 3] {
    [(0.0, level.min(YELLOW_FROM)), (YELLOW_FROM, level.min(RED_FROM)), (RED_FROM, level)]
}

pub fn set_voice(voice: Voice) {
    lock(&VOICE).voice = voice;
}

/// Your voice as the party gets it, without the shared app, for hearing it
/// yourself. `chain` is the test's own, so it leaves the party's alone.
pub fn preview(chain: &mut Chain, mic: &mut [u8]) {
    chain.voice = lock(&VOICE).voice;
    chain.process(mic);
    scale(mic, mic_volume());
    note(Source::Mic, mic);
}

fn note(source: Source, pcm: &[u8]) {
    let level = meter(pcm);
    let held = &mut lock(&LEVELS)[source as usize];
    *held = held.max(level);
}

/// The loudest `source` has been since this was last asked.
pub fn level(source: Source) -> f32 {
    std::mem::take(&mut lock(&LEVELS)[source as usize])
}

/// What the other people's voices play at.
pub fn hear(friends: &mut [u8]) {
    scale(friends, if deafened() { 0 } else { friends_volume() });
    note(Source::Friends, friends);
}

/// What goes to them: the microphone through the voice mixer, at its volume
/// (silent while muted), with the shared app's sound added.
pub fn speak(mic: &mut [u8]) {
    lock(&VOICE).process(mic);
    scale(mic, if muted() { 0 } else { mic_volume() });
    note(Source::Mic, mic);
    mix_into(mic);
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether this system can share an app's sound.
pub fn supported() -> bool {
    cfg!(windows)
}

/// The apps playing sound now.
pub fn apps() -> Vec<App> {
    #[cfg(windows)]
    return crate::platform::app_audio::apps();
    #[cfg(not(windows))]
    Vec::new()
}

/// Shares `app`'s sound from now on, instead of any other's.
pub fn start(app: App) -> Result<(), String> {
    stop();
    #[cfg(windows)]
    {
        *lock(&MIX) = Some(Mix::default());
        let capture = crate::platform::app_audio::Capture::start(app.id, |pcm| {
            if paused() {
                return;
            }
            let mut shown = pcm.to_vec();
            scale(&mut shown, volume());
            note(Source::Music, &shown);
            if let Some(mix) = lock(&MIX).as_mut() {
                mix.push(&pcm);
            }
        })
        .inspect_err(|_| *lock(&MIX) = None)?;
        *lock(&SHARED) = Some(Shared { name: app.name, _capture: capture });
        Ok(())
    }
    #[cfg(not(windows))]
    Err(format!("can't share {} on this system", app.name))
}

pub fn stop() {
    *lock(&PAUSED) = false;
    // Taken out before it goes: its thread may be waiting on MIX.
    let shared = lock(&SHARED).take();
    drop(shared);
    *lock(&MIX) = None;
}

pub fn paused() -> bool {
    *lock(&PAUSED)
}

/// Holds the shared app's sound back, or lets it through again.
pub fn set_paused(paused: bool) {
    *lock(&PAUSED) = paused;
    // What was waiting to be sent is old by the time it could go.
    if let Some(mix) = lock(&MIX).as_mut() {
        *mix = Mix::default();
    }
}

/// The name of the app being shared.
pub fn shared() -> Option<String> {
    lock(&SHARED).as_ref().map(|s| s.name.clone())
}

pub fn volume() -> u32 {
    *lock(&LEVEL)
}

pub fn set_volume(percent: u32) {
    *lock(&LEVEL) = percent.min(LOUDEST);
}

/// Adds the shared app's sound to a piece of the microphone's, if one is shared.
fn mix_into(mic: &mut [u8]) {
    if paused() {
        return;
    }
    let volume = volume();
    if let Some(mix) = lock(&MIX).as_mut() {
        mix.add(mic, volume);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::Knob;

    /// Held by tests that change the mixer every test shares.
    static MIXER: Mutex<()> = Mutex::new(());

    fn pcm(sample: i16) -> Vec<u8> {
        sample.to_le_bytes().repeat(160)
    }

    #[test]
    fn meter_reads_decibels() {
        assert_eq!(meter(&pcm(0)), 0.0);
        assert_eq!(meter(&[]), 0.0);
        assert!((meter(&pcm(i16::MIN)) - 1.0).abs() < 0.001);
        // Half of full scale is -6 dB: 42 of the bar's 48 dB.
        assert!((meter(&pcm(16384)) - 0.875).abs() < 0.001);
        // Quieter than -48 dB shows nothing.
        assert_eq!(meter(&pcm(100)), 0.0);
    }

    #[test]
    fn a_level_bar_is_green_then_yellow_then_red() {
        let filled = |sample| bar_parts(meter(&pcm(sample))).map(|(from, to)| to > from);
        assert_eq!(filled(6_000), [true, false, false], "-15 dB");
        assert_eq!(filled(18_400), [true, true, false], "-5 dB: talking into a loud mic");
        assert_eq!(filled(29_200), [true, true, true], "-1 dB");
    }

    #[test]
    fn the_voice_mixer_works_on_what_goes_to_the_party() {
        let _turn = lock(&MIXER);
        set_voice(Voice { gate: Knob { on: true, value: -26 }, ..Voice::default() });
        let mut mic = pcm(300);
        speak(&mut mic);
        set_voice(Voice::default());
        assert_eq!(mic, pcm(0), "under the gate");
    }

    #[test]
    fn testing_your_voice_gives_what_the_party_would_get() {
        let _turn = lock(&MIXER);
        let was = mic_volume();
        set_mic_volume(200);
        let mut chain = Chain::default();
        set_voice(Voice { gate: Knob { on: true, value: -26 }, ..Voice::default() });
        let mut room = pcm(300);
        preview(&mut chain, &mut room);
        assert_eq!(room, pcm(0), "under the gate");
        set_voice(Voice::default());
        let mut word = pcm(1_000);
        preview(&mut chain, &mut word);
        set_mic_volume(was);
        assert_eq!(word, pcm(2_000), "at the mic's volume");
    }

    #[test]
    fn music_can_be_turned_up_ten_times_without_wrapping() {
        let added = |sample: i16| {
            let mut mix = Mix::default();
            mix.push(&pcm(sample).repeat(8));
            let mut mic = pcm(0);
            mix.add(&mut mic, 1000);
            i16::from_le_bytes([mic[0], mic[1]])
        };
        assert_eq!(added(1000), 10_000);
        assert_eq!(added(10_000), i16::MAX, "held at full scale");
    }

    #[test]
    fn every_volume_goes_to_a_thousand_percent() {
        let _turn = lock(&MIXER);
        let was = [friends_volume(), mic_volume(), volume()];
        set_friends_volume(1500);
        set_mic_volume(1500);
        set_volume(1500);
        assert_eq!([friends_volume(), mic_volume(), volume()], [1000; 3]);
        set_friends_volume(was[0]);
        set_mic_volume(was[1]);
        set_volume(was[2]);
    }

    #[test]
    fn muted_sources_read_zero() {
        let _turn = lock(&MIXER);
        // Muting the phone's side leaves the microphone alone.
        set_deafened(true);
        assert!(!muted());
        let (mut friends, mut mic) = (pcm(16384), pcm(16384));
        hear(&mut friends);
        speak(&mut mic);
        assert_eq!(friends, pcm(0));
        assert_ne!(mic, pcm(0), "you're still heard");
        assert_eq!(level(Source::Friends), 0.0);
        assert!(level(Source::Mic) > 0.0);
        set_deafened(false);

        set_muted(true);
        let mut mic = pcm(16384);
        speak(&mut mic);
        assert_eq!(mic, pcm(0));
        assert_eq!(level(Source::Mic), 0.0);
        set_muted(false);
        let mut friends = pcm(16384);
        hear(&mut friends);
        assert!(level(Source::Friends) > 0.8);
        assert_eq!(level(Source::Friends), 0.0, "a level is read once");
    }

    #[test]
    fn paused_music_is_not_sent_and_comes_back_on_resume() {
        let _turn = lock(&MIXER);
        let play = || lock(&MIX).as_mut().unwrap().push(&pcm(10000).repeat(8));
        let sent = || {
            let mut mic = pcm(0);
            mix_into(&mut mic);
            mic != pcm(0)
        };
        *lock(&MIX) = Some(Mix::default());
        play();
        assert!(sent());
        set_paused(true);
        play();
        assert!(!sent(), "paused");
        set_paused(false);
        assert!(!sent(), "what played during the pause is gone");
        play();
        assert!(sent());
        *lock(&MIX) = None;
    }

    /// Needs a tone playing: `ffplay -nodisp -f lavfi -i sine=duration=30`.
    #[test]
    #[ignore]
    fn a_shared_app_moves_the_music_level() {
        let apps = apps();
        let app = apps.iter().find(|a| a.name.to_lowercase().contains("ffplay")).expect("ffplay isn't playing");
        start(app.clone()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let level = level(Source::Music);
        stop();
        println!("music level {level}");
        assert!(level > 0.1);
    }
}
