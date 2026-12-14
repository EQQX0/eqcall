// SPDX-License-Identifier: GPL-3.0-or-later
// The noise gate and compressor are ported from OBS Studio's
// plugins/obs-filters (https://github.com/obsproject/obs-studio, commit
// 107ddab, GPL-2.0-or-later), for one channel at 16 kHz. The equaliser and
// high-pass use the formulas of Robert Bristow-Johnson's Audio EQ Cookbook.
//! What's done to your voice before it goes to the party.

use std::ops::RangeInclusive;

/// One filter: whether it's on, and where its slider is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Knob {
    pub on: bool,
    pub value: i32,
}

const fn off(value: i32) -> Knob {
    Knob { on: false, value }
}

/// The sliders' ranges.
pub const HIGH_PASS_HZ: RangeInclusive<i32> = 20..=400;
pub const EQ_DB: RangeInclusive<i32> = -12..=12;
pub const NOISE_DB: RangeInclusive<i32> = 0..=40;
pub const GATE_DB: RangeInclusive<i32> = -80..=-6;
pub const COMPRESSOR_DB: RangeInclusive<i32> = -40..=0;
pub const DE_ESSER_DB: RangeInclusive<i32> = -50..=0;
pub const DE_POPPER_DB: RangeInclusive<i32> = -50..=0;
pub const LIMITER_DB: RangeInclusive<i32> = -20..=20;
/// Where the equaliser works, in Hz: low, mid and high.
pub const EQ_HZ: [i32; 3] = [125, 700, 5000];

/// The voice mixer's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Voice {
    pub high_pass: Knob,
    pub eq: bool,
    /// Low, mid and high, in dB.
    pub bands: [i32; 3],
    pub noise: Knob,
    pub gate: Knob,
    pub compressor: Knob,
    pub de_esser: Knob,
    pub de_popper: Knob,
    pub limiter: Knob,
}

impl Default for Voice {
    /// Everything off.
    fn default() -> Self {
        Voice {
            high_pass: off(70),
            eq: false,
            bands: [0; 3],
            noise: off(5),
            gate: off(-50),
            compressor: off(-20),
            de_esser: off(-25),
            de_popper: off(-15),
            limiter: off(0),
        }
    }
}

const RATE: f32 = 16_000.0;
/// The gate opens above its threshold and closes this far under it.
const GATE_HYSTERESIS_DB: f32 = 6.0;
const GATE_ATTACK: f32 = 0.025;
const GATE_HOLD: f32 = 0.2;
const GATE_RELEASE: f32 = 0.15;
const RATIO: f32 = 10.0;
const ATTACK: f32 = 0.006;
const RELEASE: f32 = 0.06;
/// The limiter lets nothing past this.
const CEILING_DB: f32 = -1.0;
/// The most the de-esser and de-popper take off.
const MOST_CUT_DB: f32 = 24.0;

fn from_db(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

fn to_db(level: f32) -> f32 {
    20.0 * level.log10()
}

/// How much of a level is left one sample later, falling away over `seconds`.
fn fall(seconds: f32) -> f32 {
    (-1.0 / (RATE * seconds)).exp()
}

/// A second-order filter, from the Audio EQ Cookbook.
#[derive(Debug, Default, Clone, Copy)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Biquad {
    /// Takes these coefficients and keeps what it remembers.
    fn tune(&mut self, b: [f32; 3], a: [f32; 3]) {
        self.b = b.map(|b| b / a[0]);
        self.a = [a[1] / a[0], a[2] / a[0]];
    }

    /// Cosine of the frequency, and the cookbook's alpha for this Q.
    fn angle(hz: f32, q: f32) -> (f32, f32) {
        let w = std::f32::consts::TAU * hz / RATE;
        (w.cos(), w.sin() / (2.0 * q))
    }

    fn high_pass(&mut self, hz: f32) {
        let (cos, alpha) = Self::angle(hz, std::f32::consts::FRAC_1_SQRT_2);
        let b = (1.0 + cos) / 2.0;
        self.tune([b, -2.0 * b, b], [1.0 + alpha, -2.0 * cos, 1.0 - alpha]);
    }

    fn low_pass(&mut self, hz: f32) {
        let (cos, alpha) = Self::angle(hz, std::f32::consts::FRAC_1_SQRT_2);
        let b = (1.0 - cos) / 2.0;
        self.tune([b, 2.0 * b, b], [1.0 + alpha, -2.0 * cos, 1.0 - alpha]);
    }

    fn peak(&mut self, hz: f32, db: f32) {
        let (cos, alpha) = Self::angle(hz, 1.0);
        let a = from_db(db / 2.0);
        self.tune([1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a]);
    }

    /// Raises or lowers everything below `hz`, or above it with `high`.
    fn shelf(&mut self, hz: f32, db: f32, high: bool) {
        let (cos, alpha) = Self::angle(hz, std::f32::consts::FRAC_1_SQRT_2);
        let a = from_db(db / 2.0);
        let root = 2.0 * a.sqrt() * alpha;
        // A high shelf is a low shelf mirrored: cosine and the middle terms turn over.
        let s = if high { -1.0 } else { 1.0 };
        let c = s * cos;
        let (up, down) = (a + 1.0, a - 1.0);
        self.tune(
            [a * (up - down * c + root), s * 2.0 * a * (down - up * c), a * (up - down * c - root)],
            [up + down * c + root, s * -2.0 * (down + up * c), up + down * c - root],
        );
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z = [self.b[1] * x - self.a[0] * y + self.z[1], self.b[2] * x - self.a[1] * y];
        y
    }
}

/// Cuts one end of your voice while that end is louder than a threshold: the
/// de-esser at the top, the de-popper at the bottom.
#[derive(Debug, Default)]
struct Tamer {
    listen: Biquad,
    cut: Biquad,
    envelope: f32,
    count: u8,
}

impl Tamer {
    fn run(&mut self, x: f32, threshold: i32, hz: f32, high: bool) -> f32 {
        self.envelope = self.listen.run(x).abs().max(self.envelope * fall(0.05));
        // Retuned once a millisecond.
        if self.count == 0 {
            let over = (to_db(self.envelope) - threshold as f32).clamp(0.0, MOST_CUT_DB);
            self.cut.shelf(hz, -over, high);
        }
        self.count = (self.count + 1) % 16;
        self.cut.run(x)
    }
}

/// Noise reduction works on this many samples at once, half of them new.
const FRAME: usize = 256;
const HOP: usize = FRAME / 2;

/// The Fourier transform of `re` and `im`, in place; `FRAME` of each.
fn fft(re: &mut [f32; FRAME], im: &mut [f32; FRAME]) {
    let mut j = 0;
    for i in 1..FRAME {
        let mut bit = FRAME >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= FRAME {
        let step = -std::f32::consts::TAU / size as f32;
        for start in (0..FRAME).step_by(size) {
            for k in 0..size / 2 {
                let (sin, cos) = (step * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + size / 2);
                let (x, y) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - x, im[a] - y);
                (re[a], im[a]) = (re[a] + x, im[a] + y);
            }
        }
        size *= 2;
    }
}

/// Turns down the parts of the sound that stay at the same level, as a fan or
/// hiss does, by taking the quietest each pitch has lately been as noise.
/// It adds 16 ms of delay.
#[derive(Debug)]
struct Denoise {
    heard: [f32; FRAME],
    new: usize,
    ready: std::collections::VecDeque<f32>,
    tail: [f32; HOP],
    power: [f32; HOP + 1],
    noise: [f32; HOP + 1],
    gain: [f32; HOP + 1],
    started: bool,
}

impl Default for Denoise {
    fn default() -> Self {
        Denoise {
            heard: [0.0; FRAME],
            new: 0,
            ready: std::iter::repeat_n(0.0, HOP).collect(),
            tail: [0.0; HOP],
            power: [0.0; HOP + 1],
            noise: [0.0; HOP + 1],
            gain: [1.0; HOP + 1],
            started: false,
        }
    }
}

impl Denoise {
    fn run(&mut self, x: f32, most_db: i32) -> f32 {
        self.heard[HOP + self.new] = x;
        self.new += 1;
        if self.new == HOP {
            self.new = 0;
            self.frame(from_db(-most_db as f32));
            self.heard.copy_within(HOP.., 0);
        }
        self.ready.pop_front().unwrap_or(0.0)
    }

    fn frame(&mut self, floor: f32) {
        let window = |i: usize| (std::f32::consts::PI * i as f32 / FRAME as f32).sin();
        let mut re: [f32; FRAME] = std::array::from_fn(|i| self.heard[i] * window(i));
        let mut im = [0.0; FRAME];
        fft(&mut re, &mut im);
        for k in 0..=HOP {
            let power = re[k] * re[k] + im[k] * im[k];
            self.power[k] = if self.started { 0.8 * self.power[k] + 0.2 * power } else { power };
            // Noise is what a pitch falls back to; it creeps up if that rises.
            self.noise[k] = if self.started { self.power[k].min(self.noise[k] * 1.01) } else { self.power[k] };
            let keep = (1.0 - 4.0 * self.noise[k] / self.power[k].max(1e-12)).max(floor);
            self.gain[k] = 0.5 * self.gain[k] + 0.5 * keep;
        }
        self.started = true;
        for k in 0..FRAME {
            let keep = self.gain[k.min(FRAME - k)];
            re[k] *= keep;
            // Turned over, a second transform brings the sound back.
            im[k] *= -keep;
        }
        fft(&mut re, &mut im);
        let out: [f32; FRAME] = std::array::from_fn(|i| re[i] / FRAME as f32 * window(i));
        self.ready.extend((0..HOP).map(|i| self.tail[i] + out[i]));
        self.tail.copy_from_slice(&out[HOP..]);
    }
}

/// What the filters remember from one piece of sound to the next.
#[derive(Debug, Default)]
pub struct Chain {
    pub voice: Voice,
    high_pass: Biquad,
    noise: Option<Box<Denoise>>,
    /// The gate: how loud it's been lately, whether it's open, how far open,
    /// and how long it's been closing.
    level: f32,
    open: bool,
    opening: f32,
    held: f32,
    popper: Tamer,
    esser: Tamer,
    bands: [Biquad; 3],
    /// The compressor's and limiter's ideas of how loud you are.
    squeeze: f32,
    peak: f32,
}

impl Chain {
    /// Runs 16-bit mono PCM through whatever is on.
    pub fn process(&mut self, pcm: &mut [u8]) {
        let voice = self.voice;
        let Voice { high_pass, eq, bands, noise, gate, compressor, de_esser, de_popper, limiter } = voice;
        let eq = eq && bands != [0; 3];
        if !noise.on {
            self.noise = None;
        }
        if !(eq || [high_pass, noise, gate, compressor, de_esser, de_popper, limiter].iter().any(|k| k.on)) {
            return;
        }
        self.high_pass.high_pass(high_pass.value as f32);
        self.popper.listen.low_pass(150.0);
        self.esser.listen.high_pass(4500.0);
        let [low, mid, high] = bands.map(|db| db as f32);
        let [low_hz, mid_hz, high_hz] = EQ_HZ.map(|hz| hz as f32);
        self.bands[0].shelf(low_hz, low, false);
        self.bands[1].peak(mid_hz, mid);
        self.bands[2].shelf(high_hz, high, true);
        for bytes in pcm.as_chunks_mut::<2>().0 {
            let mut x = f32::from(i16::from_le_bytes(*bytes)) / 32768.0;
            if high_pass.on {
                x = self.high_pass.run(x);
            }
            if noise.on {
                x = self.noise.get_or_insert_default().run(x, noise.value);
            }
            if gate.on {
                x = self.gate(x, gate.value);
            }
            if de_popper.on {
                x = self.popper.run(x, de_popper.value, 150.0, false);
            }
            if de_esser.on {
                x = self.esser.run(x, de_esser.value, 4000.0, true);
            }
            if eq {
                x = self.bands.iter_mut().fold(x, |x, band| band.run(x));
            }
            if compressor.on {
                x = self.compress(x, compressor.value);
            }
            if limiter.on {
                x = self.limit(x, limiter.value);
            }
            // The cast holds at full scale instead of wrapping.
            *bytes = ((x * 32768.0) as i16).to_le_bytes();
        }
    }

    fn gate(&mut self, x: f32, threshold: i32) -> f32 {
        let open_at = from_db(threshold as f32);
        let close_at = from_db(threshold as f32 - GATE_HYSTERESIS_DB);
        let now = x.abs();
        if now > open_at {
            self.open = true;
        }
        if self.level < close_at && self.open {
            self.held = 0.0;
            self.open = false;
        }
        let decay = (open_at - close_at) / (RATE / 75.0);
        self.level = self.level.max(now) - decay;
        if self.open {
            self.opening = (self.opening + 1.0 / (GATE_ATTACK * RATE)).min(1.0);
        } else {
            self.held += 1.0 / RATE;
            if self.held > GATE_HOLD {
                self.opening = (self.opening - 1.0 / (GATE_RELEASE * RATE)).max(0.0);
            }
        }
        x * self.opening
    }

    fn compress(&mut self, x: f32, threshold: i32) -> f32 {
        let now = x.abs();
        let time = if self.squeeze < now { ATTACK } else { RELEASE };
        self.squeeze = now + fall(time) * (self.squeeze - now);
        let over = threshold as f32 - to_db(self.squeeze);
        x * from_db(((1.0 - 1.0 / RATIO) * over).min(0.0))
    }

    fn limit(&mut self, x: f32, gain: i32) -> f32 {
        let x = x * from_db(gain as f32);
        // Caught at once, let go slowly.
        self.peak = x.abs().max(self.peak * fall(RELEASE));
        let ceiling = from_db(CEILING_DB);
        if self.peak > ceiling { x * ceiling / self.peak } else { x }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(samples: impl Iterator<Item = f32>) -> Vec<u8> {
        samples.flat_map(|s| ((s * 32767.0) as i16).to_le_bytes()).collect()
    }

    /// A tone at `hz`, `level` of full scale.
    fn tone(hz: f32, level: f32, samples: usize) -> Vec<u8> {
        bytes((0..samples).map(|i| level * (std::f32::consts::TAU * hz * i as f32 / 16_000.0).sin()))
    }

    /// Steady hiss, the same every time.
    fn hiss(level: f32, samples: usize) -> Vec<u8> {
        let mut seed = 1u32;
        bytes((0..samples).map(move |_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            level * (seed as f32 / u32::MAX as f32 * 2.0 - 1.0)
        }))
    }

    /// The loudest sample of the second half, once the filters have settled.
    fn peak(pcm: &[u8]) -> f32 {
        let samples = pcm.as_chunks::<2>().0;
        let loudest = samples[samples.len() / 2..].iter().map(|s| i16::from_le_bytes(*s).unsigned_abs()).max();
        f32::from(loudest.unwrap_or(0)) / 32767.0
    }

    /// How loud a tone comes out, against how it went in.
    fn gain(voice: Voice, hz: f32, level: f32) -> f32 {
        let mut pcm = tone(hz, level, 16_000);
        Chain { voice, ..Chain::default() }.process(&mut pcm);
        peak(&pcm) / level
    }

    const fn on(value: i32) -> Knob {
        Knob { on: true, value }
    }

    #[test]
    fn with_everything_off_the_voice_is_untouched() {
        let mut pcm = tone(440.0, 0.5, 320);
        let before = pcm.clone();
        // Sliders moved, but nothing switched on.
        let voice = Voice { bands: [12; 3], high_pass: off(400), ..Voice::default() };
        Chain { voice, ..Chain::default() }.process(&mut pcm);
        assert_eq!(pcm, before);
    }

    #[test]
    fn the_high_pass_takes_out_rumble() {
        let voice = Voice { high_pass: on(200), ..Voice::default() };
        assert!(gain(voice, 50.0, 0.5) < 0.2);
        assert!(gain(voice, 1500.0, 0.5) > 0.9);
    }

    #[test]
    fn each_band_of_the_equaliser_moves_its_own_part() {
        let bands = |bands| Voice { eq: true, bands, ..Voice::default() };
        assert!(gain(bands([12, 0, 0]), 40.0, 0.1) > 3.0);
        assert!(gain(bands([12, 0, 0]), 3000.0, 0.1) < 1.1);
        assert!(gain(bands([0, -12, 0]), 700.0, 0.5) < 0.3);
        assert!(gain(bands([0, -12, 0]), 60.0, 0.5) > 0.9);
        assert!(gain(bands([0, 0, 12]), 7000.0, 0.1) > 3.0);
        assert!(gain(bands([0, 0, 12]), 300.0, 0.1) < 1.1);
    }

    #[test]
    fn noise_reduction_quietens_hiss_and_keeps_what_stands_out_of_it() {
        let voice = Voice { noise: on(20), ..Voice::default() };
        let mut chain = Chain { voice, ..Chain::default() };
        let mut room = hiss(0.05, 32_000);
        let before = peak(&room);
        chain.process(&mut room);
        assert!(peak(&room) < before * 0.35, "{}", peak(&room) / before);
        // Then someone speaks, in pieces no bigger than the mic gives.
        let mut word = tone(500.0, 0.5, 4_800);
        word.chunks_mut(320).for_each(|piece| chain.process(piece));
        assert!(peak(&word) > 0.4, "{}", peak(&word));
    }

    #[test]
    fn the_gate_silences_the_room_and_lets_speech_through() {
        let voice = Voice { gate: on(-26), ..Voice::default() };
        assert!(gain(voice, 300.0, 0.01) < 0.1, "-40 dB is under the gate");
        assert!(gain(voice, 300.0, 0.5) > 0.9, "-6 dB opens it");
    }

    #[test]
    fn the_compressor_holds_loud_speech_down_and_leaves_quiet_speech() {
        let voice = Voice { compressor: on(-18), ..Voice::default() };
        assert!(gain(voice, 300.0, 0.9) < 0.3);
        assert!(gain(voice, 300.0, 0.05) > 0.9);
    }

    #[test]
    fn the_de_esser_softens_hissing_letters_only() {
        let voice = Voice { de_esser: on(-30), ..Voice::default() };
        assert!(gain(voice, 6000.0, 0.5) < 0.5);
        assert!(gain(voice, 500.0, 0.5) > 0.9);
    }

    #[test]
    fn the_de_popper_softens_thumps_only() {
        let voice = Voice { de_popper: on(-30), ..Voice::default() };
        assert!(gain(voice, 50.0, 0.5) < 0.5);
        assert!(gain(voice, 1500.0, 0.5) > 0.9);
    }

    #[test]
    fn the_limiter_turns_you_up_but_never_past_full() {
        let louder = Voice { limiter: on(12), ..Voice::default() };
        assert!((3.8..4.1).contains(&gain(louder, 300.0, 0.1)));
        assert!(gain(louder, 300.0, 0.9) * 0.9 <= 0.9);
        assert!(gain(Voice { limiter: on(-12), ..Voice::default() }, 300.0, 0.5) < 0.3);
    }
}
