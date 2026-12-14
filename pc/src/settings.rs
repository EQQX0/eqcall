// SPDX-License-Identifier: GPL-3.0-or-later
//! What the settings page keeps, and what the sound code reads.

use crate::share_audio;
use crate::voice::{self, Knob, Voice};
use std::path::PathBuf;

/// How much of the party's sound waits before it plays.
pub fn phone_sound_buffer_ms() -> u32 {
    60
}

/// What the settings page keeps. Running at startup lives in Windows' own list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Closing the window leaves EQcall in the tray.
    pub close_to_tray: bool,
    /// Started with Windows, it shows only its tray icon.
    pub start_in_tray: bool,
    pub auto_update: bool,
    /// The voice mixer.
    pub voice: Voice,
    /// The volume sliders, in percent: Mobile, your mic and PC.
    pub volumes: [u32; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self { close_to_tray: true, start_in_tray: true, auto_update: true, voice: Voice::default(), volumes: [100, 100, share_audio::VOLUME] }
    }
}

impl Settings {
    pub fn to_text(mut self) -> String {
        let mut text = format!(
            "close_to_tray={}\nstart_in_tray={}\nauto_update={}\neq={}\n",
            self.close_to_tray, self.start_in_tray, self.auto_update, self.voice.eq
        );
        let [low, mid, high] = self.voice.bands;
        text += &format!("low={low}\nmid={mid}\nhigh={high}\n");
        for (name, volume) in VOLUMES.into_iter().zip(self.volumes) {
            text += &format!("{name}={volume}\n");
        }
        for (name, knob, _) in knobs(&mut self.voice) {
            text += &format!("{name}={} {}\n", knob.on, knob.value);
        }
        text
    }

    /// Any line that isn't a setting keeps its default.
    pub fn from_text(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let mut words = value.split_whitespace();
            let (first, second) = (words.next().unwrap_or_default(), words.next());
            let name = name.trim();
            if let Ok(on) = first.parse::<bool>() {
                match name {
                    "close_to_tray" => settings.close_to_tray = on,
                    "start_in_tray" => settings.start_in_tray = on,
                    "auto_update" => settings.auto_update = on,
                    "eq" => settings.voice.eq = on,
                    _ => {
                        if let Some((_, knob, range)) = knobs(&mut settings.voice).into_iter().find(|k| k.0 == name) {
                            knob.on = on;
                            if let Some(value) = second.and_then(|v| v.parse::<i32>().ok()) {
                                knob.value = value.clamp(*range.start(), *range.end());
                            }
                        }
                    }
                }
            } else if let Ok(db) = first.parse::<i32>()
                && let Some(band) = ["low", "mid", "high"].iter().position(|&b| b == name)
            {
                settings.voice.bands[band] = db.clamp(*voice::EQ_DB.start(), *voice::EQ_DB.end());
            } else if let Ok(percent) = first.parse::<u32>()
                && let Some(slider) = VOLUMES.iter().position(|&v| v == name)
            {
                settings.volumes[slider] = percent.min(share_audio::LOUDEST);
            }
        }
        settings
    }

    pub fn load() -> Self {
        folder()
            .and_then(|f| std::fs::read_to_string(f.join("settings.txt")).ok())
            .map_or_else(Self::default, |text| Self::from_text(&text))
    }

    pub fn save(self) -> Result<(), String> {
        let folder = folder().ok_or("Windows gave no settings folder.")?;
        std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::write(folder.join("settings.txt"), self.to_text()))
            .map_err(|e| format!("Couldn't save: {e}"))
    }
}

/// The volume sliders, under the names they're saved as.
const VOLUMES: [&str; 3] = ["mobile_volume", "mic_volume", "pc_volume"];

/// The voice mixer's filters, under the names they're saved as.
fn knobs(voice: &mut Voice) -> [(&'static str, &mut Knob, std::ops::RangeInclusive<i32>); 7] {
    [
        ("high_pass", &mut voice.high_pass, voice::HIGH_PASS_HZ),
        ("noise", &mut voice.noise, voice::NOISE_DB),
        ("gate", &mut voice.gate, voice::GATE_DB),
        ("compressor", &mut voice.compressor, voice::COMPRESSOR_DB),
        ("de_esser", &mut voice.de_esser, voice::DE_ESSER_DB),
        ("de_popper", &mut voice.de_popper, voice::DE_POPPER_DB),
        ("limiter", &mut voice.limiter, voice::LIMITER_DB),
    ]
}

/// Where EQcall keeps its files.
pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("EQcall"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_voice_mixer_survives_saving() {
        let on = |value| Knob { on: true, value };
        let voice = Voice {
            high_pass: on(90),
            eq: true,
            bands: [-7, 3, 12],
            noise: on(12),
            gate: on(-40),
            compressor: on(-12),
            de_esser: on(-20),
            de_popper: on(-10),
            limiter: on(6),
        };
        let settings = Settings { voice, ..Settings::default() };
        assert_eq!(Settings::from_text(&settings.to_text()).voice, voice);
        let wild = Settings::from_text("low=900\ngate=true -999\nnoise=x").voice;
        assert_eq!((wild.bands, wild.gate, wild.noise), ([12, 0, 0], on(-80), Voice::default().noise));
    }

    #[test]
    fn the_volumes_survive_saving() {
        let settings = Settings { volumes: [250, 0, 1000], ..Settings::default() };
        assert_eq!(Settings::from_text(&settings.to_text()).volumes, [250, 0, 1000]);
        assert_eq!(Settings::from_text("mic_volume=5000\npc_volume=-1").volumes, [100, 1000, 30]);
    }

    #[test]
    fn settings_survive_saving() {
        let all_on = Settings::default();
        assert!(all_on.close_to_tray && all_on.start_in_tray && all_on.auto_update);
        let changed = Settings { close_to_tray: false, start_in_tray: true, auto_update: false, ..Settings::default() };
        assert_eq!(Settings::from_text(&changed.to_text()), changed);
        assert_eq!(Settings::from_text("nonsense\nauto_update=maybe"), all_on);
    }
}
