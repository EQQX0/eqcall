// SPDX-License-Identifier: GPL-3.0-or-later
//! Puts the phone app on a phone over debugging and allows what it needs, so
//! nothing has to be tapped on the phone. The PC then pairs with it by itself.

use std::sync::{Arc, Mutex, MutexGuard};

use crate::{adb, settings, update};

const APP: &str = "com.eqq.eqcall";

/// What setup runs, through `adb`.
fn steps(apk: &str, mut adb: impl FnMut(&[&str]) -> Result<String, String>) -> Result<(), String> {
    adb(&["install", "-r", apk]).map_err(|why| format!("Couldn't install the app: {why}"))?;
    // Android 12 and older have no such permission, and show the notification anyway.
    let _ = adb(&["shell", "pm", "grant", APP, "android.permission.POST_NOTIFICATIONS"]);
    adb(&["shell", "cmd", "deviceidle", "whitelist", &format!("+{APP}")])
        .map_err(|why| format!("Couldn't let the app run in the background: {why}"))?;
    adb(&["shell", "am", "start", "-n", &format!("{APP}/.Main")])
        .map_err(|why| format!("Couldn't open the app: {why}"))?;
    Ok(())
}

/// How the last setup went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Working,
    Done,
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Setup(Arc<Mutex<State>>);

impl Setup {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> State {
        self.lock().clone()
    }

    /// Sets up the phone `serial`, on its own thread.
    pub fn start(&self, serial: String, changed: impl Fn() + Send + 'static) {
        if std::mem::replace(&mut *self.lock(), State::Working) == State::Working {
            return;
        }
        let setup = self.clone();
        std::thread::spawn(move || {
            let done = update::phone_app().and_then(|apk| {
                steps(&apk, |args| adb::run(Some(&serial), args))
            });
            *setup.lock() = done.map_or_else(State::Failed, |()| State::Done);
            changed();
        });
    }
}

/// Where a downloaded phone app is kept.
pub fn saved_app() -> Option<std::path::PathBuf> {
    settings::folder().map(|f| f.join("EQcall.apk"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(failing: &str) -> (Vec<String>, Result<(), String>) {
        let mut ran = Vec::new();
        let done = steps("app.apk", |args| {
            ran.push(args.join(" "));
            if args.contains(&failing) { Err("no".into()) } else { Ok(String::new()) }
        });
        (ran, done)
    }

    #[test]
    fn setup_installs_allows_and_opens_the_app() {
        let (ran, done) = run("nothing");
        assert_eq!(done, Ok(()));
        assert_eq!(
            ran,
            [
                "install -r app.apk",
                "shell pm grant com.eqq.eqcall android.permission.POST_NOTIFICATIONS",
                "shell cmd deviceidle whitelist +com.eqq.eqcall",
                "shell am start -n com.eqq.eqcall/.Main",
            ]
        );
    }

    #[test]
    fn a_failed_install_stops_there() {
        let (ran, done) = run("install");
        assert_eq!(done, Err("Couldn't install the app: no".into()));
        assert_eq!(ran.len(), 1);
    }

    #[test]
    fn android_12_has_no_notification_permission_to_give() {
        assert_eq!(run("grant").1, Ok(()));
    }
}
