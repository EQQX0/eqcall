// SPDX-License-Identifier: GPL-3.0-or-later
//! Newer versions, from this project's releases on GitHub. Windows' own curl
//! fetches them. The phone app is updated over adb.

use std::{
    os::windows::process::CommandExt,
    path::Path,
    process::Command,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use crate::{adb, settings, setup};

const PAGE: &str = "https://github.com/EQQX0/eqcall/releases";
const PHONE_APP: &str = "com.eqq.eqcall";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.').map(|p| p.parse().ok());
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn newer(candidate: &str, than: &str) -> bool {
    matches!((numbers(candidate), numbers(than)), (Some(a), Some(b)) if a > b)
}

/// The release's tag, from the address GitHub sends "latest" to.
fn tag_of(url: &str) -> Option<&str> {
    let tag = url.trim().strip_prefix(PAGE)?.strip_prefix("/tag/")?;
    numbers(tag).map(|_| tag)
}

fn version_of(dumpsys: &str) -> Option<&str> {
    dumpsys.lines().find_map(|line| line.trim().strip_prefix("versionName="))
}

/// Runs Windows' curl, which follows GitHub's redirects, and gives back what it printed.
fn curl(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let windows = std::env::var_os("SystemRoot").ok_or("Windows' folder is unknown.")?;
    let out = Command::new(Path::new(&windows).join(r"System32\curl.exe"))
        .args(["--silent", "--show-error", "--location", "--fail", "--proto", "=https", "--max-time", "300"])
        .args(args)
        .creation_flags(0x0800_0000) // No console window.
        .output()
        .map_err(|e| format!("Can't start curl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The tag of a release newer than this program, if there is one.
pub fn latest() -> Result<Option<String>, String> {
    let page = format!("{PAGE}/latest");
    let args = ["--head", "--output", "NUL", "--write-out", "%{url_effective}", &page];
    let url = curl(&args.map(std::ffi::OsStr::new))?;
    Ok(tag_of(&url).filter(|tag| newer(tag, VERSION)).map(str::to_owned))
}

/// Downloads a release's file, which must start as its kind of file does.
fn download(tag: &str, name: &str, to: &Path, magic: &[u8]) -> Result<(), String> {
    let url = format!("{PAGE}/download/{tag}/{name}");
    curl(&["--output".as_ref(), to.as_os_str(), url.as_ref()])?;
    let bytes = std::fs::read(to).map_err(|e| e.to_string())?;
    if !bytes.starts_with(magic) {
        let _ = std::fs::remove_file(to);
        return Err(format!("{name} didn't download as it should."));
    }
    Ok(())
}

/// Puts release `tag` in this program's place, for the next start, and keeps
/// its phone app for [`update_phone`].
pub fn install(tag: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let folder = settings::folder().ok_or("Windows gave no settings folder.")?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    download(tag, "EQcall.apk", &setup::saved_app().ok_or("Windows gave no settings folder.")?, b"PK")?;
    download(tag, "EQcall.exe", &exe.with_extension("new"), b"MZ")?;
    swap(&exe, &folder.join("EQcall.old"))
}

/// Puts the downloaded file (`.new`) where `exe` is, and `exe` at `away`, or
/// beside itself as `.old` when `away` is on another drive. A running program
/// can be renamed, not written over.
fn swap(exe: &Path, away: &Path) -> Result<(), String> {
    let new = exe.with_extension("new");
    if !new.is_file() {
        return Err("The new version isn't there.".into());
    }
    let failed = |e: std::io::Error| format!("Couldn't replace EQcall: {e}");
    let _ = std::fs::remove_file(away);
    let old = if std::fs::rename(exe, away).is_ok() {
        away.to_owned()
    } else {
        let beside = exe.with_extension("old");
        let _ = std::fs::remove_file(&beside);
        std::fs::rename(exe, &beside).map_err(failed)?;
        beside
    };
    std::fs::rename(&new, exe).map_err(|e| {
        let _ = std::fs::rename(&old, exe);
        failed(e)
    })
}

/// How far an update has got.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Unchecked,
    Checking,
    UpToDate,
    Available(String),
    Installing(String),
    /// In place: used from the next start.
    Ready(String),
    Failed(String),
}

/// The one update shared by the window and the thread that checks by itself.
#[derive(Debug, Clone, Default)]
pub struct Updater(Arc<Mutex<State>>);

impl Updater {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> State {
        self.lock().clone()
    }

    /// Looks for a newer release, and puts it in place if `and_install`.
    /// Does nothing while that's going on, or once one is in place.
    pub fn check(&self, and_install: bool, changed: impl Fn() + Send + 'static) {
        {
            let mut state = self.lock();
            if matches!(*state, State::Checking | State::Installing(_) | State::Ready(_)) {
                return;
            }
            *state = State::Checking;
        }
        let updater = self.clone();
        std::thread::spawn(move || {
            let next = match latest() {
                Ok(None) => State::UpToDate,
                Ok(Some(tag)) if !and_install => State::Available(tag),
                Ok(Some(tag)) => {
                    *updater.lock() = State::Installing(tag.clone());
                    changed();
                    install(&tag).map_or_else(State::Failed, |()| State::Ready(tag))
                }
                Err(why) => State::Failed(why),
            };
            *updater.lock() = next;
            changed();
        });
    }
}

/// The version to restart into now, if one is in place and nothing is in use.
/// `just_restarted` is the one this copy was already restarted for.
pub fn restart_for<'a>(state: &'a State, busy: bool, just_restarted: Option<&str>) -> Option<&'a str> {
    match state {
        State::Ready(tag) if !busy && just_restarted != Some(tag) => Some(tag),
        _ => None,
    }
}

/// Removes what the last update left behind.
pub fn clean_up() {
    let beside = std::env::current_exe().ok().map(|exe| exe.with_extension("old"));
    let away = settings::folder().map(|f| f.join("EQcall.old"));
    let left: Vec<_> = beside.into_iter().chain(away).collect();
    std::thread::spawn(move || remove_leftovers(&left));
}

/// Deletes these files, trying for ten seconds: after a restart the old
/// program is still closing.
fn remove_leftovers(left: &[std::path::PathBuf]) {
    for _ in 0..20 {
        for file in left {
            let _ = std::fs::remove_file(file);
        }
        if !left.iter().any(|f| f.exists()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The phone app to set a phone up with: this version's from its release, or
/// the one already downloaded if that can't be fetched.
pub fn phone_app() -> Result<String, String> {
    let apk = setup::saved_app().ok_or("Windows gave no settings folder.")?;
    if let Some(folder) = apk.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    // Downloaded aside, so a broken download doesn't take the good one's place.
    let new = apk.with_extension("new");
    match download(&format!("v{VERSION}"), "EQcall.apk", &new, b"PK") {
        Ok(()) => std::fs::rename(&new, &apk).map_err(|e| e.to_string())?,
        Err(why) if !apk.is_file() => return Err(why),
        Err(why) => tracing::warn!(error = %why, "using the phone app downloaded before"),
    }
    apk.into_os_string().into_string().map_err(|_| "The settings folder's name can't be used.".into())
}

/// Brings an older phone app up to the downloaded one. A phone without the app
/// is left alone.
pub fn update_phone(serial: &str) {
    let Some(apk) = setup::saved_app().filter(|apk| apk.is_file()) else { return };
    let Ok(about) = adb::run(Some(serial), &["shell", "dumpsys", "package", PHONE_APP]) else { return };
    if version_of(&about).is_some_and(|installed| newer(VERSION, installed))
        && let Some(apk) = apk.to_str()
        && let Err(why) = adb::run(Some(serial), &["install", "-r", apk])
    {
        tracing::warn!(error = %why, "can't update the phone app");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("v0.10.0", "0.9.9"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(!newer("v0.2.0", "0.2.0"));
        assert!(!newer("v0.1.0", "0.2.0"));
        assert!(!newer("nonsense", "0.2.0"));
    }

    #[test]
    fn the_latest_release_is_read_from_where_github_sends_us() {
        assert_eq!(tag_of("https://github.com/EQQX0/eqcall/releases/tag/v0.3.0"), Some("v0.3.0"));
        // No releases: GitHub stays on the list.
        assert_eq!(tag_of("https://github.com/EQQX0/eqcall/releases"), None);
        assert_eq!(tag_of("https://example.com/releases/tag/v9.0.0"), None);
        assert_eq!(tag_of("https://github.com/EQQX0/eqcall/releases/tag/v1.0.0/../x"), None);
    }

    #[test]
    fn a_new_version_takes_the_programs_place_and_a_missing_one_changes_nothing() {
        // The old one is put out of sight, or beside the program if it can't be.
        let folder = std::env::temp_dir().join(format!("eqcall-swap-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("EQcall.exe");
        std::fs::write(&exe, "first").unwrap();

        let away = folder.join("away").join("EQcall.old");
        std::fs::create_dir_all(away.parent().unwrap()).unwrap();
        assert!(swap(&exe, &away).is_err(), "nothing was downloaded");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "first");

        std::fs::write(exe.with_extension("new"), "second").unwrap();
        swap(&exe, &away).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "second");
        assert_eq!(std::fs::read_to_string(&away).unwrap(), "first");
        assert!(!exe.with_extension("old").exists());

        std::fs::write(exe.with_extension("new"), "third").unwrap();
        swap(&exe, &folder.join("no such folder").join("EQcall.old")).unwrap();
        assert_eq!(std::fs::read_to_string(exe.with_extension("old")).unwrap(), "second");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_new_version_restarts_as_soon_as_nothing_is_in_use() {
        let ready = State::Ready("v9".to_owned());
        assert_eq!(restart_for(&ready, false, None), Some("v9"));
        assert_eq!(restart_for(&ready, true, None), None, "a job on the phone is running");
        assert_eq!(restart_for(&State::UpToDate, false, None), None);
        // A release whose program doesn't say its own version would restart forever.
        assert_eq!(restart_for(&ready, false, Some("v9")), None);
        assert_eq!(restart_for(&ready, false, Some("v8")), Some("v9"));
    }

    #[test]
    fn a_leftover_still_in_use_goes_once_its_let_go() {
        use std::os::windows::fs::OpenOptionsExt;
        let left = std::env::temp_dir().join(format!("eqcall-left-{}.old", std::process::id()));
        std::fs::write(&left, "old").unwrap();
        // Opened so that nobody else may delete it, as a running program is.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&left).unwrap();
        let lets_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            drop(held);
        });
        remove_leftovers(std::slice::from_ref(&left));
        lets_go.join().unwrap();
        assert!(!left.exists());
    }

    #[test]
    fn the_phone_app_version_is_read_from_android() {
        assert_eq!(version_of("  Packages:\n    versionCode=2 minSdk=31\n    versionName=0.2.0\n"), Some("0.2.0"));
        assert_eq!(version_of("Unable to find package: com.eqq.eqcall"), None);
    }
}
