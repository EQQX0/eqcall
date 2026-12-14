// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows' list of programs to start at sign-in, for this user.

#![allow(unsafe_code)]

use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW},
    },
    core::{HSTRING, PCWSTR, w},
};

const LIST: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("EQcall");

pub fn enabled() -> bool {
    // SAFETY: only asks whether the value is there.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, LIST, NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

/// What Windows runs: this program, in the tray if asked.
fn command(exe: &str, tray: bool) -> String {
    format!("\"{exe}\"{}", if tray { " --tray" } else { "" })
}

pub fn set(on: bool, tray: bool) -> Result<(), String> {
    let done = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let text = HSTRING::from(command(&exe.to_string_lossy(), tray));
        let bytes = (text.len() + 1) * 2;
        // SAFETY: `text` is NUL-terminated UTF-16, `bytes` long with its NUL.
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, LIST, NAME, REG_SZ.0, Some(text.as_ptr().cast()), bytes as u32)
        }
    } else {
        // SAFETY: removes one value, ours.
        let gone = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, LIST, NAME) };
        if gone == ERROR_FILE_NOT_FOUND { ERROR_SUCCESS } else { gone }
    };
    done.ok().map_err(|e| format!("Couldn't change what starts with Windows: {e}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_path_with_spaces_is_quoted() {
        assert_eq!(super::command(r"C:\My Apps\EQcall.exe", true), r#""C:\My Apps\EQcall.exe" --tray"#);
        assert_eq!(super::command(r"C:\EQcall.exe", false), r#""C:\EQcall.exe""#);
    }
}
