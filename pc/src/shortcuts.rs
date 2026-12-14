// SPDX-License-Identifier: GPL-3.0-or-later
//! Two-key shortcuts that work while any window is in front.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use crate::platform::keys;

const ESC: Key = 0x1B;

/// The shortcuts in use, shared by the window and the thread that watches the keys.
#[derive(Default)]
pub struct Board {
    pub shortcuts: Shortcuts,
    /// The key being changed: the next one pressed takes its place.
    pub changing: Option<(Action, usize)>,
    pub problem: Option<String>,
}

pub type SharedBoard = Arc<Mutex<Board>>;

pub fn lock(board: &SharedBoard) -> MutexGuard<'_, Board> {
    board.lock().unwrap_or_else(|e| e.into_inner())
}

/// Watches the keyboard from now on, and calls `run` for each shortcut pressed.
pub fn watch(board: SharedBoard, mut run: impl FnMut(Action) + Send + 'static, changed: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        let mut held = [false; Action::ALL.len()];
        let mut before = [false; 256];
        loop {
            std::thread::sleep(Duration::from_millis(15));
            // Left and right Shift, Ctrl and Alt count as the plain ones.
            let mut new = None;
            for key in (4u16..255).filter(|k| !(0xA0..=0xA5).contains(k)) {
                let now = keys::down(key);
                if now && !std::mem::replace(&mut before[usize::from(key)], now) {
                    new.get_or_insert(key);
                }
                before[usize::from(key)] = now;
            }
            let mut board = lock(&board);
            let fired = board.shortcuts.fired(&mut held, keys::down);
            if let Some((action, part)) = board.changing {
                let Some(key) = new else { continue };
                board.changing = None;
                if key != ESC {
                    board.problem = board.shortcuts.set(action, part, key).and_then(|()| board.shortcuts.save()).err();
                    // The keys just chosen are still down: that isn't a press.
                    board.shortcuts.fired(&mut held, keys::down);
                }
                drop(board);
                changed();
                continue;
            }
            drop(board);
            for action in fired {
                run(action);
                changed();
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Mic,
    Friends,
    Music,
    Party,
    Fill,
}

impl Action {
    pub const ALL: [Action; 5] = [Action::Mic, Action::Friends, Action::Music, Action::Party, Action::Fill];

    pub fn label(self) -> &'static str {
        match self {
            Action::Mic => "Mute mic",
            Action::Friends => "Mute mobile",
            Action::Music => "Mute PC",
            Action::Party => "Move party",
            Action::Fill => "Fill window",
        }
    }
}

/// Windows' virtual-key code.
pub type Key = u16;

/// Each action's two keys, in the order of [`Action::ALL`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcuts([[Key; 2]; Action::ALL.len()]);

impl Default for Shortcuts {
    /// Alt with M, D, End, Enter and F.
    fn default() -> Self {
        Shortcuts([[0x12, 0x4D], [0x12, 0x44], [0x12, 0x23], [0x12, 0x0D], [0x12, 0x46]])
    }
}

impl Shortcuts {
    pub fn get(&self, action: Action) -> [Key; 2] {
        self.0[action as usize]
    }

    /// Changes one of the two keys, unless the pair would then be no shortcut.
    pub fn set(&mut self, action: Action, part: usize, key: Key) -> Result<(), String> {
        let mut pair = self.get(action);
        pair[part] = key;
        if pair[0] == pair[1] {
            return Err("Pick two different keys.".into());
        }
        let same = |other: [Key; 2]| other == pair || other == [pair[1], pair[0]];
        if let Some(taken) = Action::ALL.into_iter().find(|&a| a != action && same(self.get(a))) {
            return Err(format!("{} already uses those keys.", taken.label()));
        }
        self.0[action as usize] = pair;
        Ok(())
    }

    /// The actions whose two keys have just become held. `held` remembers
    /// which were held last time.
    pub fn fired(&self, held: &mut [bool; Action::ALL.len()], down: impl Fn(Key) -> bool) -> Vec<Action> {
        Action::ALL
            .into_iter()
            .filter(|&action| {
                let now = self.get(action).into_iter().all(&down);
                let before = std::mem::replace(&mut held[action as usize], now);
                now && !before
            })
            .collect()
    }

    pub fn to_text(&self) -> String {
        self.0.iter().map(|[a, b]| format!("{a} {b}\n")).collect()
    }

    /// The saved shortcuts; any line that isn't one keeps its default.
    pub fn from_text(text: &str) -> Self {
        let mut shortcuts = Self::default();
        for (pair, line) in shortcuts.0.iter_mut().zip(text.lines()) {
            let keys: Vec<Key> = line.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            if let [a, b] = keys[..]
                && a != b
                && a < 0xFF
                && b < 0xFF
            {
                *pair = [a, b];
            }
        }
        shortcuts
    }

    fn file() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("EQcall").join("shortcuts.txt"))
    }

    pub fn load() -> Self {
        Self::file().and_then(|f| std::fs::read_to_string(f).ok()).map_or_else(Self::default, |t| Self::from_text(&t))
    }

    pub fn save(&self) -> Result<(), String> {
        let file = Self::file().ok_or("Windows gave no settings folder.")?;
        let written = file.parent().map_or(Ok(()), std::fs::create_dir_all);
        written.and_then(|()| std::fs::write(&file, self.to_text())).map_err(|e| format!("Couldn't save: {e}"))
    }
}

/// What a key is called on the keyboard.
pub fn name(key: Key) -> String {
    let fixed = match key {
        0x04 => "Mouse 3",
        0x05 => "Mouse 4",
        0x06 => "Mouse 5",
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0x13 => "Pause",
        0x14 => "Caps Lock",
        0x20 => "Space",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B | 0x5C => "Win",
        0x6A => "Num *",
        0x6B => "Num +",
        0x6D => "Num -",
        0x6E => "Num .",
        0x6F => "Num /",
        0x90 => "Num Lock",
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => "",
    };
    match key {
        _ if !fixed.is_empty() => fixed.into(),
        0x30..=0x39 | 0x41..=0x5A => char::from(key as u8).into(),
        0x60..=0x69 => format!("Num {}", key - 0x60),
        0x70..=0x87 => format!("F{}", key - 0x6F),
        _ => format!("Key {key}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_readable_names() {
        assert_eq!(name(0x11), "Ctrl");
        assert_eq!(name(0x4D), "M");
        assert_eq!(name(0x78), "F9");
        assert_eq!(name(0x61), "Num 1");
        assert_eq!(name(0x05), "Mouse 4");
        assert_eq!(name(0xE8), "Key 232");
    }

    #[test]
    fn the_shortcuts_to_start_with_are_alt_with_m_d_end_enter_and_f() {
        let names = Action::ALL.map(|a| Shortcuts::default().get(a).map(name).join(" + "));
        assert_eq!(names, ["Alt + M", "Alt + D", "Alt + End", "Alt + Enter", "Alt + F"]);
        assert_eq!(Action::Friends.label(), "Mute mobile");
    }

    #[test]
    fn shortcuts_survive_saving() {
        let mut shortcuts = Shortcuts::default();
        shortcuts.set(Action::Mic, 1, 0x4E).unwrap();
        assert_eq!(Shortcuts::from_text(&shortcuts.to_text()), shortcuts);
        assert_eq!(Shortcuts::from_text("nonsense\n99999 1"), Shortcuts::default());
    }

    #[test]
    fn shortcuts_saved_before_fill_window_get_its_default() {
        let saved = Shortcuts::from_text("18 78\n18 68\n18 35\n18 13\n");
        assert_eq!(saved.get(Action::Mic), [18, 78]);
        assert_eq!(saved.get(Action::Fill).map(name), ["Alt", "F"]);
    }

    #[test]
    fn a_shortcut_needs_two_different_keys_nobody_else_has() {
        let mut shortcuts = Shortcuts::default();
        assert!(shortcuts.set(Action::Mic, 1, 0x12).is_err(), "Alt + Alt");
        let friends = shortcuts.get(Action::Friends)[1];
        assert!(shortcuts.set(Action::Mic, 1, friends).is_err(), "taken by Mute mobile");
        assert_eq!(shortcuts, Shortcuts::default());
    }

    #[test]
    fn fires_once_when_both_keys_go_down() {
        let shortcuts = Shortcuts::default();
        let [first, second] = shortcuts.get(Action::Mic);
        let mut held = [false; Action::ALL.len()];
        assert!(shortcuts.fired(&mut held, |k| k == first).is_empty());
        assert_eq!(shortcuts.fired(&mut held, |k| k == first || k == second), vec![Action::Mic]);
        assert!(shortcuts.fired(&mut held, |k| k == first || k == second).is_empty(), "still held");
        assert!(shortcuts.fired(&mut held, |_| false).is_empty());
        assert_eq!(shortcuts.fired(&mut held, |k| k == first || k == second), vec![Action::Mic]);
    }
}
