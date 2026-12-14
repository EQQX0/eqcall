// SPDX-License-Identifier: GPL-3.0-or-later
//! What the settings page keeps, and what the sound code reads.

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
}

impl Default for Settings {
    fn default() -> Self {
        Self { close_to_tray: true, start_in_tray: true, auto_update: true }
    }
}

impl Settings {
    pub fn to_text(self) -> String {
        format!(
            "close_to_tray={}\nstart_in_tray={}\nauto_update={}\n",
            self.close_to_tray, self.start_in_tray, self.auto_update
        )
    }

    /// Any line that isn't a setting keeps its default.
    pub fn from_text(text: &str) -> Self {
        let mut settings = Self::default();
        for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let Ok(value) = value.trim().parse() else { continue };
            match name.trim() {
                "close_to_tray" => settings.close_to_tray = value,
                "start_in_tray" => settings.start_in_tray = value,
                "auto_update" => settings.auto_update = value,
                _ => {}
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

/// Where EQcall keeps its files.
pub fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("EQcall"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_saving() {
        let all_on = Settings::default();
        assert!(all_on.close_to_tray && all_on.start_in_tray && all_on.auto_update);
        let changed = Settings { close_to_tray: false, start_in_tray: true, auto_update: false };
        assert_eq!(Settings::from_text(&changed.to_text()), changed);
        assert_eq!(Settings::from_text("nonsense\nauto_update=maybe"), all_on);
    }
}
