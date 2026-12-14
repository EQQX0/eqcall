// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone, reached through Google's `adb` over USB or wireless debugging.

use std::{
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
};

/// No console window for adb.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone {
    pub serial: String,
    pub model: String,
}

impl Phone {
    pub fn label(&self) -> String {
        let how = if self.serial.contains(':') || self.serial.contains("._adb") { "Wi-Fi" } else { "USB" };
        format!("{} ({how})", self.model.replace('_', " "))
    }
}

/// adb.exe: next to EQcall, where WinGet or Android Studio put it, else on PATH.
fn path() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("adb.exe")));
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    let known = [
        r"Microsoft\WinGet\Packages\Google.PlatformTools_Microsoft.Winget.Source_8wekyb3d8bbwe\platform-tools\adb.exe",
        r"Android\Sdk\platform-tools\adb.exe",
    ];
    beside.into_iter().chain(known.iter().map(|p| local.join(p))).find(|p| p.is_file()).unwrap_or("adb".into())
}

pub fn command(serial: Option<&str>) -> Command {
    let mut command = Command::new(path());
    command.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null());
    if let Some(serial) = serial {
        command.args(["-s", serial]);
    }
    command
}

/// Runs adb and gives back what it printed.
pub fn run(serial: Option<&str>, args: &[&str]) -> Result<String, String> {
    let out = command(serial)
        .args(args)
        .output()
        .map_err(|e| format!("Can't start adb ({e}). Install Android platform-tools."))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The phones ready to use, USB ones first.
pub fn phones() -> Result<Vec<Phone>, String> {
    let mut phones: Vec<Phone> = run(None, &["devices", "-l"])?
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let serial = words.next()?;
            if words.next()? != "device" {
                return None;
            }
            let model = words.find_map(|w| w.strip_prefix("model:")).unwrap_or(serial);
            Some(Phone { serial: serial.to_owned(), model: model.to_owned() })
        })
        .collect();
    phones.sort_by_key(|p| p.label().ends_with("(Wi-Fi)"));
    Ok(phones)
}
