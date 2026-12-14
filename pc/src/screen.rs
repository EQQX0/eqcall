// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone's screen, shown on this PC: Android's screenrecord sends H.264
//! over adb, and ffmpeg (installed separately) turns it into pictures.

use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
};

use crate::adb;

/// The pictures are this wide and high: the screen is fitted inside, whichever
/// way the phone is turned.
pub const SIDE: usize = 960;
const NO_WINDOW: u32 = 0x0800_0000;

/// Hands on each whole `size` bytes of `stream` until it ends or `picture` says
/// no more. Gives back how many there were.
fn read_pictures(mut stream: impl Read, size: usize, mut picture: impl FnMut(Vec<u8>) -> bool) -> usize {
    let mut count = 0;
    loop {
        let mut pixels = vec![0; size];
        if stream.read_exact(&mut pixels).is_err() {
            return count;
        }
        count += 1;
        if !picture(pixels) {
            return count;
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// Which start this is; an older one's thread stops when it changes.
    turn: u64,
    running: bool,
    /// The newest picture not yet shown, RGB.
    picture: Option<Vec<u8>>,
    problem: Option<String>,
    programs: Vec<Child>,
}

impl Inner {
    fn end_programs(&mut self) {
        for mut program in self.programs.drain(..) {
            let _ = program.kill();
            let _ = program.wait();
        }
    }
}

/// The one screen view, shared by the window and the thread that reads it.
#[derive(Debug, Clone, Default)]
pub struct Screen(Arc<Mutex<Inner>>);

/// ffmpeg beside this program, where winget links it, or on the path.
fn ffmpeg_path() -> std::path::PathBuf {
    let beside = std::env::current_exe().ok().map(|exe| exe.with_file_name("ffmpeg.exe"));
    let linked = std::env::var_os("LOCALAPPDATA")
        .map(|local| std::path::PathBuf::from(local).join(r"Microsoft\WinGet\Links\ffmpeg.exe"));
    beside.into_iter().chain(linked).find(|p| p.is_file()).unwrap_or("ffmpeg".into())
}

/// ffmpeg turning the phone's H.264 into pictures as it arrives.
fn decoder() -> Command {
    let fit = format!(
        "scale={SIDE}:{SIDE}:force_original_aspect_ratio=decrease,pad={SIDE}:{SIDE}:(ow-iw)/2:(oh-ih)/2"
    );
    let mut ffmpeg = Command::new(ffmpeg_path());
    ffmpeg
        // Not "-fflags nobuffer": with it no picture ever comes out of a pipe.
        .args(["-hide_banner", "-loglevel", "error", "-flags", "low_delay"])
        .args(["-probesize", "32", "-analyzeduration", "0", "-f", "h264", "-i", "pipe:0"])
        .args(["-vf", &fit, "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"])
        .creation_flags(NO_WINDOW);
    ffmpeg
}

/// Starts the phone recording and ffmpeg reading it.
fn open(serial: &str) -> Result<(Child, Child), String> {
    let mut phone = adb::command(Some(serial))
        .args(["exec-out", "screenrecord", "--output-format=h264", "--bit-rate", "8000000", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Can't start adb: {e}"))?;
    let video = phone.stdout.take().ok_or("adb gave no video")?;
    let ffmpeg = decoder()
        .stdin(Stdio::from(video))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    match ffmpeg {
        Ok(ffmpeg) => Ok((phone, ffmpeg)),
        Err(e) => {
            let _ = phone.kill();
            Err(format!("Screen view needs ffmpeg ({e}). Install it with: winget install Gyan.FFmpeg"))
        }
    }
}

impl Screen {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn running(&self) -> bool {
        self.lock().running
    }

    pub fn problem(&self) -> Option<String> {
        self.lock().problem.clone()
    }

    pub fn take_picture(&self) -> Option<Vec<u8>> {
        self.lock().picture.take()
    }

    pub fn start(&self, serial: String, changed: impl Fn() + Send + 'static) {
        self.stop();
        let turn = {
            let mut inner = self.lock();
            inner.running = true;
            inner.problem = None;
            inner.turn
        };
        let screen = self.clone();
        std::thread::spawn(move || {
            let problem = loop {
                let (phone, mut ffmpeg) = match open(&serial) {
                    Ok(both) => both,
                    Err(why) => break Some(why),
                };
                let Some(pictures) = ffmpeg.stdout.take() else { break None };
                {
                    let mut inner = screen.lock();
                    inner.programs = vec![phone, ffmpeg];
                    if inner.turn != turn {
                        inner.end_programs();
                        break None;
                    }
                }
                let count = read_pictures(pictures, SIDE * SIDE * 3, |pixels| {
                    let mut inner = screen.lock();
                    let wanted = inner.turn == turn;
                    if wanted {
                        inner.picture = Some(pixels);
                        changed();
                    }
                    wanted
                });
                let mut inner = screen.lock();
                if inner.turn != turn {
                    break None;
                }
                inner.end_programs();
                // Android ends a recording after three minutes; one that gave
                // nothing won't do better next time.
                if count == 0 {
                    break Some("Couldn't read the phone's screen. Unlock it and try again.".to_owned());
                }
            };
            let mut inner = screen.lock();
            if inner.turn == turn {
                inner.running = false;
                inner.problem = problem;
                changed();
            }
        });
    }

    pub fn stop(&self) {
        let mut inner = self.lock();
        inner.turn += 1;
        inner.running = false;
        inner.picture = None;
        inner.problem = None;
        inner.end_programs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stream_is_cut_into_whole_pictures() {
        let stream: Vec<u8> = [[1; 6], [2; 6]].concat().into_iter().chain([3; 4]).collect();
        let mut pictures = Vec::new();
        let count = read_pictures(stream.as_slice(), 6, |p| {
            pictures.push(p);
            true
        });
        assert_eq!((count, pictures), (2, vec![vec![1; 6], vec![2; 6]]), "the cut-off one is dropped");
    }

    /// Needs ffmpeg: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn ffmpeg_makes_pictures_of_a_live_stream() {
        let h264 = Command::new(ffmpeg_path())
            .args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=540x1170:rate=30", "-t", "3"])
            .args(["-c:v", "libx264", "-profile:v", "baseline", "-pix_fmt", "yuv420p", "-f", "h264", "pipe:1"])
            .output()
            .unwrap()
            .stdout;
        let mut ffmpeg = decoder().stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (mut into, out) = (ffmpeg.stdin.take().unwrap(), ffmpeg.stdout.take().unwrap());
        let writing = std::thread::spawn(move || {
            for piece in h264.chunks(4096) {
                std::io::Write::write_all(&mut into, piece).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        });
        let count = read_pictures(out, SIDE * SIDE * 3, |_| true);
        writing.join().unwrap();
        let _ = ffmpeg.wait();
        assert!(count > 60, "only {count} pictures of 90");
    }

    #[test]
    fn reading_stops_when_no_more_are_wanted() {
        assert_eq!(read_pictures([0; 12].as_slice(), 6, |_| false), 1);
    }
}
