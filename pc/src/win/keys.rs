// SPDX-License-Identifier: GPL-3.0-or-later
//! Whether a key or mouse button is held, whichever window is in front.
//! It only looks: keys still reach the game.
#![allow(unsafe_code)]

use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

pub fn down(key: u16) -> bool {
    // SAFETY: takes any value and reads only the key's state.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}
