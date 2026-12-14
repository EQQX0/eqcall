// SPDX-License-Identifier: GPL-3.0-or-later
//! Using the phone from this PC: the mouse becomes a pen on the phone, made with
//! Android's `hid` tool. A pen says where it is, so it follows the mouse over
//! the picture exactly. The wheel, keys and rotation go through an `adb shell`
//! that stays open.

use std::{
    io::Write,
    process::Stdio,
    sync::mpsc::{self, Sender},
};

use crate::adb;

/// The phone's screen in its own pixels: width and height.
pub type Size = (u32, u32);

/// The size the phone is drawing at, turned as it is now, from a line of
/// `dumpsys window displays`.
pub fn parse_size(line: &str) -> Option<Size> {
    let (width, height) = line.split_once("cur=")?.1.split_whitespace().next()?.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// The window the phone fills: its width and height. It's the phone's shape, so
/// nothing is cut off or left over.
pub fn window_for((width, height): Size) -> (f32, f32) {
    let shape = width.max(1) as f32 / height.max(1) as f32;
    if shape > 1.0 { (1300.0, (1300.0 / shape).round()) } else { ((900.0 * shape).round(), 900.0) }
}

/// A pen with a tip, which can also say it's near the screen but not on it, as
/// USB describes one.
const PEN: &str =
    "[5,13,9,2,161,1,9,32,161,0,9,66,9,50,21,0,37,1,117,1,149,2,129,2,149,6,129,3,\
    5,1,9,48,9,49,21,0,38,255,127,117,16,149,2,129,2,192,192]";

/// The pen near the screen, and touching it: the bits of its first byte.
pub const NEAR: u8 = 2;
pub const TOUCHING: u8 = 3;

/// Which quarter turn the phone is at, from a line of `dumpsys window displays`.
pub fn parse_turn(line: &str) -> Option<u8> {
    match line.split_once("mCurrentRotation=ROTATION_")?.1.trim() {
        "0" => Some(0),
        "90" => Some(1),
        "180" => Some(2),
        "270" => Some(3),
        _ => None,
    }
}

/// Where to tell the pen it is for a point on the screen, `[x, y]` from 0 to 1.
/// The pen counts the way the phone is held upright, whatever way it's turned.
fn pen_place([x, y]: [f32; 2], turn: u8) -> [u16; 2] {
    let at = match turn {
        1 => [1.0 - y, x],
        2 => [1.0 - x, 1.0 - y],
        3 => [y, 1.0 - x],
        _ => [x, y],
    };
    at.map(|side| (side.clamp(0.0, 1.0) * 32767.0).round() as u16)
}

fn pen_line(buttons: u8, [x, y]: [u16; 2]) -> String {
    let ([x_low, x_high], [y_low, y_high]) = (x.to_le_bytes(), y.to_le_bytes());
    format!(r#"{{"id":1,"command":"report","report":[{buttons},{x_low},{x_high},{y_low},{y_high}]}}"#)
}

/// How long the phone takes over a swipe, about.
const SWIPE_TIME: f64 = 0.25;

/// Wheel turns on their way to the phone. One swipe for each would queue up and
/// run on after the wheel stopped, so those made during a swipe are added up.
#[derive(Debug, Default)]
pub struct Wheel {
    notches: f32,
    /// Until when the phone is swiping. The pen stays off it that long.
    pub busy_until: f64,
}

impl Wheel {
    pub fn turn(&mut self, notches: f32) {
        self.notches += notches;
    }

    /// The notches to swipe for now, if there are any and the phone is free.
    pub fn due(&mut self, now: f64) -> Option<f32> {
        if now < self.busy_until || !self.waiting() {
            return None;
        }
        self.busy_until = now + SWIPE_TIME;
        Some(std::mem::take(&mut self.notches))
    }

    pub fn waiting(&self) -> bool {
        self.notches != 0.0
    }
}

/// The wheel, `notches` up (or down, when negative), with the mouse at `[x, y]`.
/// The home screen's pages lie side by side, so there it swipes sideways; the
/// phone says which it is, as the command runs. Lift the pen first: Android
/// drops a swipe while one hovers.
pub fn scroll((width, height): Size, [x, y]: [f32; 2], notches: f32) -> String {
    let swipe = |from: (u32, u32), to: (u32, u32)| format!("input swipe {} {} {} {} 90", from.0, from.1, to.0, to.1);
    let at = ((x * width as f32) as u32, (y * height as f32) as u32);
    let far = (at.1 as f32 + notches * height as f32 / 5.0).max(0.0) as u32;
    let up_or_down = swipe(at, (at.0, far.min(height.saturating_sub(1))));
    let (left, right, middle) = (width * 15 / 100, width * 85 / 100, height / 2);
    // Wheel down goes to the next page, as a finger moving left does.
    let (from, to) = if notches < 0.0 { (right, left) } else { (left, right) };
    let sideways = swipe((from, middle), (to, middle));
    format!(
        "sleep 0.05; case \"$(dumpsys window | grep -m1 mCurrentFocus)\" in \
         *[Ll]auncher*) cmd {sideways} ;; *) cmd {up_or_down} ;; esac"
    )
}

/// Turns the phone to the other way up from `size`. Apps that only work upright,
/// the home screen among them, stay as they are.
pub fn rotate((width, height): Size) -> String {
    format!("wm user-rotation lock {}", u8::from(width < height))
}

/// Puts rotation back as it was: `was` is `accelerometer_rotation` then
/// `user_rotation`, as the phone's settings had them.
pub fn restore(was: &str) -> String {
    let mut was = was.split_whitespace();
    let (auto, Some(turn @ ("0" | "1" | "2" | "3"))) = (was.next(), was.next()) else {
        return "wm user-rotation free".to_owned();
    };
    let back = format!("wm user-rotation lock {turn}");
    if auto == Some("0") { back } else { format!("{back}; sleep 1; wm user-rotation free") }
}

/// Sends the pen and keys to the phone, in order, off the window's thread.
#[derive(Debug, Default)]
pub struct Control {
    keys: Option<(String, Sender<String>)>,
    pen: Option<(String, Sender<String>)>,
}

impl Control {
    /// A shell command; `input` ones are run the quick way.
    pub fn send(&mut self, serial: &str, command: String) {
        // "cmd input" skips the second or so "input" takes to start.
        let cmd = if command.starts_with("input ") { "cmd " } else { "" };
        let keys = to(&mut self.keys, serial, &["shell"], Vec::new);
        let _ = keys.send(format!("{cmd}{command}"));
    }

    /// Puts the pen at `at` on the screen, the phone being at `turn`; with no
    /// `buttons` it's taken away.
    pub fn pen(&mut self, serial: &str, buttons: u8, at: [f32; 2], turn: u8) {
        let plug_in = || {
            vec![
                format!(
                    r#"{{"id":1,"command":"register","name":"EQcall pen","vid":6353,"pid":20200,"bus":"usb","descriptor":{PEN}}}"#
                ),
                // Android takes a moment to see a new pen.
                r#"{"id":1,"command":"delay","duration":800}"#.to_owned(),
            ]
        };
        let pen = to(&mut self.pen, serial, &["shell", "-T", "hid", "-"], plug_in);
        let _ = pen.send(pen_line(buttons, pen_place(at, turn)));
    }

    /// Unplugs the pen and closes the shell.
    pub fn stop(&mut self) {
        *self = Self::default();
    }
}

/// The program on `serial` that `slot` holds, started with `first` if there's
/// none or it's another phone's.
fn to<'a>(
    slot: &'a mut Option<(String, Sender<String>)>,
    serial: &str,
    args: &'static [&'static str],
    first: impl FnOnce() -> Vec<String>,
) -> &'a Sender<String> {
    if slot.as_ref().is_some_and(|(on, _)| on != serial) {
        *slot = None;
    }
    &slot
        .get_or_insert_with(|| {
            let lines = feed(serial.to_owned(), args);
            for line in first() {
                let _ = lines.send(line);
            }
            (serial.to_owned(), lines)
        })
        .1
}

/// A thread writing lines to `adb args` until the sender is dropped.
fn feed(serial: String, args: &'static [&'static str]) -> Sender<String> {
    let (to, lines) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let program = adb::command(Some(&serial))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut program) = program else { return };
        if let Some(mut stdin) = program.stdin.take() {
            for line in lines {
                if writeln!(stdin, "{line}").and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        }
        let _ = program.wait();
    });
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_size_the_phone_is_drawing_at() {
        let line = "    init=1440x3088 600dpi cur=1080x2316 app=1080x2316 rng=1080x1005-2316x2268";
        assert_eq!(parse_size(line), Some((1080, 2316)));
        assert_eq!(parse_size(""), None);
    }

    #[test]
    fn a_swipe_waits_for_the_pen_to_be_gone() {
        // Android drops a swipe made while a pen hovers over the screen.
        assert!(scroll((1080, 2340), [0.5, 0.5], -1.0).starts_with("sleep 0.05; "));
    }

    #[test]
    fn wheel_turns_made_during_a_swipe_go_as_one() {
        let mut wheel = Wheel::default();
        wheel.turn(-1.0);
        assert_eq!(wheel.due(10.0), Some(-1.0), "the first goes at once");
        for _ in 0..3 {
            wheel.turn(-1.0);
        }
        assert_eq!(wheel.due(10.1), None, "the phone is still swiping");
        assert!(wheel.waiting());
        assert_eq!(wheel.due(wheel.busy_until), Some(-3.0));
        assert!(!wheel.waiting());
        assert_eq!(wheel.due(99.0), None);
    }

    #[test]
    fn a_window_filled_by_the_phone_takes_its_shape() {
        assert_eq!(window_for((2340, 1080)), (1300.0, 600.0));
        assert_eq!(window_for((1080, 2340)), (415.0, 900.0));
    }

    #[test]
    fn the_pen_is_told_where_in_the_way_the_phone_is_held() {
        // A quarter across and three quarters down what's on the screen.
        let at = [0.25, 0.75];
        assert_eq!(pen_place(at, 0), [8192, 24575]);
        assert_eq!(pen_place(at, 1), [8192, 8192]);
        assert_eq!(pen_place(at, 2), [24575, 8192]);
        assert_eq!(pen_place(at, 3), [24575, 24575]);
    }

    #[test]
    fn the_pen_is_described_in_nothing_but_numbers() {
        let numbers = PEN.strip_prefix('[').and_then(|p| p.strip_suffix(']')).unwrap();
        assert!(numbers.split(',').all(|n| n.trim().parse::<u8>().is_ok()), "{PEN}");
    }

    #[test]
    fn a_pen_report_is_one_line_for_androids_hid_tool() {
        assert_eq!(pen_line(3, [258, 4]), r#"{"id":1,"command":"report","report":[3,2,1,4,0]}"#);
    }

    #[test]
    fn reads_which_way_up_the_phone_is() {
        assert_eq!(parse_turn("      mCurrentRotation=ROTATION_90"), Some(1));
        assert_eq!(parse_turn("      mCurrentRotation=ROTATION_270"), Some(3));
        assert_eq!(parse_turn(""), None);
    }

    #[test]
    fn the_wheel_turns_pages_on_the_home_screen_and_scrolls_elsewhere() {
        let down = scroll((1000, 2000), [0.5, 0.45], -1.0);
        assert!(down.contains("*[Ll]auncher*) cmd input swipe 850 1000 150 1000 90 ;;"), "{down}");
        assert!(down.contains("*) cmd input swipe 500 900 500 500 90 ;;"), "{down}");
        let up = scroll((1000, 2000), [0.5, 0.45], 1.0);
        assert!(up.contains("cmd input swipe 150 1000 850 1000 90 ;;"), "{up}");
        assert!(up.contains("cmd input swipe 500 900 500 1300 90 ;;"), "{up}");
    }

    #[test]
    fn rotate_leaves_upright_apps_alone_and_is_undone_as_it_was() {
        // Never "fixed-to-user-rotation": it turned the home screen, which
        // rearranges its apps.
        assert_eq!(rotate((1080, 2340)), "wm user-rotation lock 1");
        assert_eq!(rotate((2340, 1080)), "wm user-rotation lock 0");
        // Android loses "free" if it's asked while the screen is still turning.
        assert_eq!(restore("1\n0"), "wm user-rotation lock 0; sleep 1; wm user-rotation free");
        assert_eq!(restore("0\n3"), "wm user-rotation lock 3");
        assert_eq!(restore("1\nnull"), "wm user-rotation free");
    }
}
