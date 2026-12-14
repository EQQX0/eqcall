// SPDX-License-Identifier: GPL-3.0-or-later
//! The party on this PC: starts the helper on the phone and carries the sound
//! both ways until told to stop.

use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    process::{Child, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{adb, core::CALLS_AUDIO_RATE, platform, share_audio, voice::Chain};

const PARTY_APP: &str = "com.scee.psxandroid";
const HELPER: &[u8] = include_bytes!("../helper.jar");
const HELPER_ON_PHONE: &str = "/data/local/tmp/eqcall.jar";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    #[default]
    Off,
    Connecting,
    Live,
    Failed(String),
}

#[derive(Default)]
struct Inner {
    status: Status,
    /// Counts sessions: an old one's thread must not touch a newer one.
    number: u64,
    link: Option<TcpStream>,
    mic: Option<String>,
    speakers: Option<String>,
}

#[derive(Clone, Default)]
pub struct Session(Arc<Mutex<Inner>>);

impl Session {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> Status {
        self.inner().status.clone()
    }

    /// The microphone to talk with; none is Windows' default for calls.
    pub fn mic(&self) -> Option<String> {
        self.inner().mic.clone()
    }

    pub fn set_mic(&self, id: Option<String>) {
        self.inner().mic = id;
    }

    /// Where the party plays; none is Windows' default output.
    pub fn speakers(&self) -> Option<String> {
        self.inner().speakers.clone()
    }

    pub fn set_speakers(&self, id: Option<String>) {
        self.inner().speakers = id;
    }

    pub fn start(&self, serial: String, changed: impl Fn() + Send + 'static) {
        let number = {
            let mut inner = self.inner();
            inner.number += 1;
            inner.status = Status::Connecting;
            inner.number
        };
        let session = self.clone();
        std::thread::spawn(move || {
            let result = session.run(number, &serial, &changed);
            let mut inner = session.inner();
            if inner.number == number {
                inner.link = None;
                inner.status = match result {
                    Ok(()) => Status::Off,
                    Err(why) => Status::Failed(why),
                };
            }
            drop(inner);
            changed();
        });
    }

    /// Moves the party here, or sends it back if it's here already.
    pub fn toggle(&self, serial: Option<String>, changed: impl Fn() + Send + 'static) {
        match (self.status(), serial) {
            (Status::Connecting | Status::Live, _) => self.stop(),
            (_, Some(serial)) => self.start(serial, changed),
            (_, None) => {}
        }
    }

    /// Sends the party's sound back to the phone.
    pub fn stop(&self) {
        let mut inner = self.inner();
        inner.number += 1;
        inner.status = Status::Off;
        if let Some(link) = inner.link.take() {
            let _ = link.shutdown(Shutdown::Both);
        }
    }

    fn current(&self, number: u64) -> bool {
        self.inner().number == number
    }

    fn run(&self, number: u64, serial: &str, changed: &dyn Fn()) -> Result<(), String> {
        let serial = Some(serial);
        let packages = adb::run(serial, &["shell", "pm", "list", "packages", "-U", PARTY_APP])?;
        let uid: u32 = packages
            .lines()
            .find(|l| l.split_whitespace().next() == Some(concat!("package:", "com.scee.psxandroid")))
            .and_then(|l| l.split("uid:").nth(1)?.split(',').next()?.trim().parse().ok())
            .ok_or("PS App isn't installed on this phone.")?;

        let jar = std::env::temp_dir().join("eqcall-helper.jar");
        std::fs::write(&jar, HELPER).map_err(|e| e.to_string())?;
        adb::run(serial, &["push", &jar.to_string_lossy(), HELPER_ON_PHONE])?;
        let forwarded = adb::run(serial, &["forward", "tcp:0", "localabstract:eqcall"])?;
        let port: u16 = forwarded.trim().parse().map_err(|_| "adb gave no port")?;

        let helper = adb::command(serial)
            .args(["shell", &format!("CLASSPATH={HELPER_ON_PHONE} app_process / Helper {uid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let result = self.carry(number, port, helper, changed);
        let _ = adb::run(serial, &["forward", "--remove", &format!("tcp:{port}")]);
        result
    }

    fn carry(&self, number: u64, port: u16, mut helper: Child, changed: &dyn Fn()) -> Result<(), String> {
        let result = self.carry_sound(number, port, &mut helper, changed);
        // The socket is closed by now, so the helper ends by itself.
        for _ in 0..20 {
            if !matches!(helper.try_wait(), Ok(None)) {
                return result;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = helper.kill();
        result
    }

    fn carry_sound(&self, number: u64, port: u16, helper: &mut Child, changed: &dyn Fn()) -> Result<(), String> {
        let mut chunk = [0u8; 4096];
        // adb accepts before the phone listens, then hangs up: try until sound comes.
        let (mut link, mut have) = 'connect: {
            for _ in 0..80 {
                if !self.current(number) {
                    return Ok(());
                }
                let mut link = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
                link.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
                match link.read(&mut chunk) {
                    Ok(n) if n > 0 => break 'connect (link, n),
                    _ => {}
                }
                if !matches!(helper.try_wait(), Ok(None)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            return Err("The phone refused. Join the party first, then try again.".into());
        };
        {
            let mut inner = self.inner();
            if inner.number != number {
                return Ok(());
            }
            inner.link = Some(link.try_clone().map_err(|e| e.to_string())?);
            inner.status = Status::Live;
        }
        changed();

        let mut speakers = self.speakers();
        let mut player = play(speakers.clone())?;
        let mut mic = self.mic();
        let mut recorder = Some(record(mic.clone(), &link)?);
        loop {
            let whole = have - have % 2;
            if whole > 0 {
                let mut party = chunk[..whole].to_vec();
                share_audio::hear(&mut party);
                player.push(party);
                chunk.copy_within(whole..have, 0);
                have -= whole;
            }
            if self.speakers() != speakers {
                speakers = self.speakers();
                player = play(speakers.clone())?;
            }
            if self.mic() != mic {
                mic = self.mic();
                drop(recorder.take());
                recorder = Some(record(mic.clone(), &link)?);
            }
            match link.read(&mut chunk[have..]) {
                Ok(n) if n > 0 => have += n,
                _ if !self.current(number) => return Ok(()),
                _ => return Err("The phone stopped. Check the cable or Wi-Fi.".into()),
            }
        }
    }
}

/// Your own voice on this PC's speakers, through the voice mixer, until
/// dropped. It takes the same microphone and speakers as the party.
pub struct VoiceTest {
    _recorder: platform::audio_in::Recorder,
    pub mic: Option<String>,
    pub speakers: Option<String>,
}

impl VoiceTest {
    pub fn start(mic: Option<String>, speakers: Option<String>) -> Result<Self, String> {
        let player = play(speakers.clone())?;
        let mut chain = Chain::default();
        let recorder = platform::audio_in::Recorder::start(mic.clone(), CALLS_AUDIO_RATE, move |mut pcm| {
            share_audio::preview(&mut chain, &mut pcm);
            player.push(pcm);
        })
        .map_err(|e| format!("Can't use the microphone: {e}"))?;
        Ok(VoiceTest { _recorder: recorder, mic, speakers })
    }
}

fn play(speakers: Option<String>) -> Result<platform::audio_out::Player, String> {
    platform::audio_out::Player::start_on(speakers, CALLS_AUDIO_RATE, 1)
        .map_err(|e| format!("Can't play on this PC: {e}"))
}

/// Sends the microphone, with any shared music, to the phone.
fn record(mic: Option<String>, link: &TcpStream) -> Result<platform::audio_in::Recorder, String> {
    let mut link = link.try_clone().map_err(|e| e.to_string())?;
    platform::audio_in::Recorder::start(mic, CALLS_AUDIO_RATE, move |mut pcm| {
        share_audio::speak(&mut pcm);
        let _ = link.write_all(&pcm);
    })
    .map_err(|e| format!("Can't use the microphone: {e:?}"))
}
