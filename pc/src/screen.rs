// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone's screen, shown on this PC: Android's screenrecord sends H.264
//! over adb, and ffmpeg (installed separately) turns it into pictures.

use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use crate::{adb, control};

const NO_WINDOW: u32 = 0x0800_0000;
/// ffmpeg hands pictures over as BMPs: this much header, then the pixels.
const BMP_HEADER: usize = 54;
/// An H.264 "a new picture starts here" marker.
const PICTURE_END: [u8; 6] = [0, 0, 0, 1, 9, 0xF0];

/// Passes the phone's video to ffmpeg. ffmpeg only knows a picture is whole
/// when the next one starts, and a still screen sends no next one, so it's told
/// when the video goes quiet. A link that stalls for that long in the middle of
/// a picture would spoil it until the next.
fn relay(mut from: impl Read + Send + 'static, mut into: impl Write) {
    let (send, pieces) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buffer = vec![0; 65536];
        while let Ok(read @ 1..) = from.read(&mut buffer) {
            if send.send(buffer[..read].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut unended = false;
    loop {
        let piece = match pieces.recv_timeout(Duration::from_millis(80)) {
            Ok(piece) => {
                unended = true;
                piece
            }
            Err(RecvTimeoutError::Timeout) if unended => {
                unended = false;
                PICTURE_END.to_vec()
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if into.write_all(&piece).and_then(|()| into.flush()).is_err() {
            return;
        }
    }
}

/// The pictures' width and height for a screen of `size`: a turned phone fills
/// a monitor, so it gets more. The width is a multiple of four, as BMP rows are.
pub fn frame_size((width, height): control::Size) -> (usize, usize) {
    let longest = if width > height { 1920 } else { 960 };
    let scale = longest as f64 / width.max(height).max(1) as f64;
    let [width, height] = [width, height].map(|side| (side as f64 * scale).round() as usize);
    (width & !3, height & !1)
}

/// How long one picture is, as ffmpeg hands it over.
fn picture_len((width, height): (usize, usize)) -> usize {
    BMP_HEADER + (width * 3).next_multiple_of(4) * height
}

/// The pixels of a 24-bit BMP, top row first and red first.
fn rgb(bmp: &[u8], (width, height): (usize, usize)) -> Vec<u8> {
    // Each row is filled out to a multiple of four bytes.
    let row = (width * 3).next_multiple_of(4);
    let mut out = Vec::with_capacity(width * height * 3);
    for line in bmp[BMP_HEADER..].chunks_exact(row).take(height).rev() {
        for pixel in line[..width * 3].chunks_exact(3) {
            out.extend([pixel[2], pixel[1], pixel[0]]);
        }
    }
    out
}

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
    /// The newest picture not yet shown: its size and its RGB.
    picture: Option<([usize; 2], Vec<u8>)>,
    problem: Option<String>,
    /// The phone's own pixels, as of the current recording.
    size: Option<control::Size>,
    /// How many quarter turns it was at.
    facing: u8,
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
fn decoder((width, height): (usize, usize)) -> Command {
    let fit = format!("scale={width}:{height}");
    let mut ffmpeg = Command::new(ffmpeg_path());
    ffmpeg
        // Not "-fflags nobuffer": with it no picture ever comes out of a pipe.
        .args(["-hide_banner", "-loglevel", "error", "-flags", "low_delay"])
        .args(["-probesize", "32", "-analyzeduration", "0", "-f", "h264", "-i", "pipe:0"])
        // Not "-f rawvideo": that holds each picture until the one after it.
        .args(["-vf", &fit, "-fps_mode", "passthrough"])
        .args(["-c:v", "bmp", "-pix_fmt", "bgr24", "-f", "image2pipe", "pipe:1"])
        .creation_flags(NO_WINDOW);
    ffmpeg
}

/// The size the phone is drawing at, and how many quarter turns it's at.
fn size_of(serial: &str) -> Option<(control::Size, u8)> {
    let ask = "dumpsys window displays | grep -m1 -E 'cur='; \
               dumpsys window displays | grep -m1 mCurrentRotation";
    let lines = adb::run(Some(serial), &["shell", ask]).ok()?;
    let mut lines = lines.lines();
    let size = control::parse_size(lines.next()?)?;
    Some((size, lines.next().and_then(control::parse_turn).unwrap_or(0)))
}

/// Starts the phone recording and ffmpeg reading it.
fn open(serial: &str, frame: (usize, usize)) -> Result<(Child, Child), String> {
    let mut phone = adb::command(Some(serial))
        .args(["exec-out", "screenrecord", "--output-format=h264", "--bit-rate", "8000000", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Can't start adb: {e}"))?;
    let video = phone.stdout.take().ok_or("adb gave no video")?;
    let ffmpeg = decoder(frame)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    match ffmpeg {
        Ok(mut ffmpeg) => {
            let into = ffmpeg.stdin.take().ok_or("ffmpeg took no video")?;
            std::thread::spawn(move || relay(video, into));
            Ok((phone, ffmpeg))
        }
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

    pub fn size(&self) -> Option<control::Size> {
        self.lock().size
    }

    pub fn facing(&self) -> u8 {
        self.lock().facing
    }

    pub fn take_picture(&self) -> Option<([usize; 2], Vec<u8>)> {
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
        self.follow_turns(serial.clone(), turn);
        let screen = self.clone();
        std::thread::spawn(move || {
            let problem = loop {
                let now = size_of(&serial);
                let size = now.map(|(size, _)| size);
                {
                    let mut inner = screen.lock();
                    (inner.size, inner.facing) = (size, now.map_or(0, |(_, facing)| facing));
                }
                let frame = frame_size(size.unwrap_or((960, 960)));
                let (phone, mut ffmpeg) = match open(&serial, frame) {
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
                let count = read_pictures(pictures, picture_len(frame), |bmp| {
                    let mut inner = screen.lock();
                    let wanted = inner.turn == turn;
                    if wanted {
                        inner.picture = Some(([frame.0, frame.1], rgb(&bmp, frame)));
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
                if count == 0 && inner.size == size {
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

    /// The recording keeps the shape it started with, so it's started again
    /// when the phone is turned.
    fn follow_turns(&self, serial: String, turn: u64) {
        let screen = self.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let now = size_of(&serial);
                let mut inner = screen.lock();
                if inner.turn != turn || !inner.running {
                    break;
                }
                let Some((size, facing)) = now else { continue };
                inner.facing = facing;
                if inner.size.is_some_and(|was| was != size) {
                    inner.size = Some(size);
                    inner.end_programs();
                }
            }
        });
    }

    pub fn stop(&self) {
        let mut inner = self.lock();
        inner.turn += 1;
        inner.running = false;
        inner.picture = None;
        inner.size = None;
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

    #[test]
    fn a_bmp_is_turned_the_right_way_up_and_to_rgb() {
        // Two by two: a BMP keeps the bottom row first, and blue before red.
        let mut bmp = vec![0; BMP_HEADER];
        bmp.extend([1, 2, 3, 4, 5, 6, 0, 0]);
        bmp.extend([7, 8, 9, 10, 11, 12, 0, 0]);
        assert_eq!(rgb(&bmp, (2, 2)), [9, 8, 7, 12, 11, 10, 3, 2, 1, 6, 5, 4]);
    }

    /// Needs ffmpeg: `cargo test -- --ignored`. A phone with a still screen
    /// sends one picture and then nothing.
    #[test]
    #[ignore]
    fn a_still_screen_shows_at_once() {
        let h264 = Command::new(ffmpeg_path())
            .args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=1080x2340", "-frames:v", "1"])
            .args(["-c:v", "libx264", "-profile:v", "baseline", "-pix_fmt", "yuv420p", "-f", "h264", "pipe:1"])
            .output()
            .unwrap()
            .stdout;
        let (from, mut phone) = std::io::pipe().unwrap();
        let mut ffmpeg = decoder((440, 960)).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (into, out) = (ffmpeg.stdin.take().unwrap(), ffmpeg.stdout.take().unwrap());
        std::thread::spawn(move || relay(from, into));
        phone.write_all(&h264).unwrap();
        let (first, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || read_pictures(out, picture_len((440, 960)), |p| first.send(p).is_ok()));
        let picture = got.recv_timeout(std::time::Duration::from_secs(5));
        let _ = ffmpeg.kill();
        drop(phone);
        assert!(picture.is_ok(), "no picture from a still screen");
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
        let mut ffmpeg = decoder((440, 960)).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (mut into, out) = (ffmpeg.stdin.take().unwrap(), ffmpeg.stdout.take().unwrap());
        let writing = std::thread::spawn(move || {
            for piece in h264.chunks(4096) {
                into.write_all(piece).unwrap();
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        let count = read_pictures(out, picture_len((440, 960)), |_| true);
        writing.join().unwrap();
        let _ = ffmpeg.wait();
        assert!(count > 60, "only {count} pictures of 90");
    }

    #[test]
    fn a_turned_phone_gets_twice_the_pixels() {
        assert_eq!(frame_size((2340, 1080)), (1920, 886));
        assert_eq!(frame_size((1080, 2340)), (440, 960));
    }

    #[test]
    fn reading_stops_when_no_more_are_wanted() {
        assert_eq!(read_pictures([0; 12].as_slice(), 6, |_| false), 1);
    }
}
