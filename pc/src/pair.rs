// SPDX-License-Identifier: GPL-3.0-or-later
//! Pairs a phone over Wi-Fi with a QR code, for Android's "Pair device with QR
//! code": the phone scans a name and a one-time password, announces that name,
//! and `adb` pairs with it.

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use qrcode::{Color, QrCode};

use crate::{adb, remote};

const NOBODY: &str = "No phone scanned the code. Put the phone on the same Wi-Fi as this PC and try again.";
/// How long a code is waited on.
const WAIT: Duration = Duration::from_secs(120);

/// What Android's scanner reads.
fn payload(name: &str, password: &str) -> String {
    format!("WIFI:T:ADB;S:{name};P:{password};;")
}

/// A QR code: `side` squares across and down, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub side: usize,
    pub dark: Vec<bool>,
}

impl Code {
    fn new(text: &str) -> Result<Self, String> {
        let code = QrCode::new(text).map_err(|e| e.to_string())?;
        let dark = code.to_colors().into_iter().map(|c| c == Color::Dark).collect();
        Ok(Code { side: code.width(), dark })
    }
}

/// Where the mDNS service `name` of this `kind` is, in what `adb` listed.
fn address(services: &str, name: &str, kind: &str) -> Option<String> {
    services.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let (found, service, address) = (words.next()?, words.next()?, words.next()?);
        (found == name && service.starts_with(kind)).then(|| address.to_owned())
    })
}

/// Waits for the phone that scanned the code, pairs with it and connects.
/// `more` waits a moment and says whether to keep looking.
fn pair_with(
    name: &str,
    password: &str,
    mut adb: impl FnMut(&[&str]) -> Result<String, String>,
    mut more: impl FnMut() -> bool,
) -> Result<(), String> {
    let mut find = |adb: &mut dyn FnMut(&[&str]) -> Result<String, String>, name: &str, kind: &str| {
        while more() {
            if let Some(found) = adb(&["mdns", "services"]).ok().and_then(|all| address(&all, name, kind)) {
                return Some(found);
            }
        }
        None
    };
    let phone = find(&mut adb, name, "_adb-tls-pairing").ok_or(NOBODY)?;
    let said = adb(&["pair", &phone, password]).unwrap_or_else(|why| why);
    if !said.contains("Successfully paired") {
        return Err(format!("Couldn't pair: {}", said.trim()));
    }
    // Newer adb connects by itself; this covers one that doesn't.
    let guid = said.split_once("[guid=").and_then(|(_, rest)| rest.split_once(']')).map(|(guid, _)| guid);
    if let Some(guid) = guid
        && let Some(phone) = find(&mut adb, guid, "_adb-tls-connect")
    {
        let _ = adb(&["connect", &phone]);
    }
    Ok(())
}

/// How pairing stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    /// The code is on screen.
    Waiting(Code),
    Done,
    Failed(String),
}

#[derive(Debug, Default)]
struct Inner {
    /// Which start this is; an older one's thread stops when it changes.
    turn: u64,
    state: State,
}

#[derive(Debug, Clone, Default)]
pub struct Pairing(Arc<Mutex<Inner>>);

impl Pairing {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> State {
        self.lock().state.clone()
    }

    pub fn cancel(&self) {
        let mut inner = self.lock();
        inner.turn += 1;
        inner.state = State::Idle;
    }

    /// Makes a fresh name and password, shows their code and waits for a phone.
    pub fn start(&self, changed: impl Fn() + Send + 'static) {
        let name = format!("eqcall-{}", &remote::token()[..8]);
        let password = remote::token()[..16].to_owned();
        let turn = {
            let mut inner = self.lock();
            inner.turn += 1;
            inner.state = match Code::new(&payload(&name, &password)) {
                Ok(code) => State::Waiting(code),
                Err(why) => State::Failed(why),
            };
            inner.turn
        };
        let pairing = self.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let done = pair_with(&name, &password, |args| adb::run(None, args), || {
                std::thread::sleep(Duration::from_secs(1));
                pairing.lock().turn == turn && started.elapsed() < WAIT
            });
            let mut inner = pairing.lock();
            if inner.turn == turn {
                inner.state = done.map_or_else(State::Failed, |()| State::Done);
                changed();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICES: &str = "List of discovered mdns services\n\
        adb-ABC-xyz\t_adb-tls-connect._tcp\t192.168.0.9:41000\n\
        eqcall-12\t_adb-tls-pairing._tcp\t192.168.0.9:37000\n";

    /// `adb` as it answers a pairing; the phone shows up after `scans_after` looks.
    fn run(scans_after: usize, pair_says: &str) -> (Vec<String>, Result<(), String>) {
        let (mut ran, mut looks) = (Vec::new(), 0);
        let done = pair_with("eqcall-12", "secret", |args| {
            ran.push(args.join(" "));
            Ok(match args[0] {
                "mdns" => {
                    looks += 1;
                    if looks > scans_after { SERVICES.into() } else { "List of discovered mdns services\n".into() }
                }
                "pair" => pair_says.into(),
                _ => "connected".into(),
            })
        }, || looks_left(3));
        (ran, done)
    }

    /// Lets the wait run `n` times.
    fn looks_left(n: usize) -> bool {
        thread_local!(static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
        SEEN.with(|seen| {
            seen.set(seen.get() + 1);
            seen.get() <= n
        })
    }

    #[test]
    fn the_code_is_the_one_android_reads() {
        assert_eq!(payload("eqcall-12", "secret"), "WIFI:T:ADB;S:eqcall-12;P:secret;;");
    }

    #[test]
    fn the_code_is_drawn_square() {
        let code = Code::new("WIFI:T:ADB;S:eqcall-12;P:secret;;").unwrap();
        assert_eq!(code.dark.len(), code.side * code.side);
        assert!(code.side >= 21);
    }

    #[test]
    fn pairs_with_the_phone_that_scanned_then_connects() {
        let (ran, done) = run(1, "Successfully paired to 192.168.0.9:37000 [guid=adb-ABC-xyz]");
        assert_eq!(done, Ok(()));
        assert_eq!(
            ran,
            [
                "mdns services",
                "mdns services",
                "pair 192.168.0.9:37000 secret",
                "mdns services",
                "connect 192.168.0.9:41000",
            ]
        );
    }

    #[test]
    fn a_refused_pairing_says_so() {
        let (ran, done) = run(0, "Failed: Wrong password or connection was dropped.");
        assert_eq!(done, Err("Couldn't pair: Failed: Wrong password or connection was dropped.".into()));
        assert!(!ran.iter().any(|c| c.starts_with("connect")));
    }

    #[test]
    fn gives_up_when_nothing_scans_it() {
        let (ran, done) = run(usize::MAX, "");
        assert_eq!(done, Err(NOBODY.into()));
        assert_eq!(ran.len(), 3);
    }
}
