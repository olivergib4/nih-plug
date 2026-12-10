//! The level Level Match reads and the trim it works out.
//!
//! The level is taken before the trim, in the band the Focus trade is made in: 400 Hz to 2.5 kHz for the
//! growls (the clap body's band) and below 150 Hz for the sub. It is the average of the 50 ms frames of
//! the last seven seconds (four bars at 140 bpm) that are within 10 dB of the loudest one, so the gaps
//! the ducking leaves around the kick and the clap do not pull it down. Frames quieter than -70 dBFS
//! are not counted at all: while nothing plays the reading holds.

pub const FRAME_MS: f32 = 50.0;
pub const WINDOW_FRAMES: usize = 140;
pub const GATE_DB: f32 = 10.0;
pub const SILENCE_DB: f32 = -70.0;
pub const MAX_TRIM_DB: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    /// 400 Hz to 2.5 kHz.
    Growls,
    /// Below 150 Hz.
    Sub,
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn lowpass(sr: f32, hz: f32, q: f32) -> Self {
        let w = 2.0 * std::f32::consts::PI * hz / sr;
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        Biquad { b0: (1.0 - c) / 2.0 / a0, b1: (1.0 - c) / a0, b2: (1.0 - c) / 2.0 / a0, a1: -2.0 * c / a0, a2: (1.0 - al) / a0, z1: 0.0, z2: 0.0 }
    }
    fn highpass(sr: f32, hz: f32, q: f32) -> Self {
        let w = 2.0 * std::f32::consts::PI * hz / sr;
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        Biquad { b0: (1.0 + c) / 2.0 / a0, b1: -(1.0 + c) / a0, b2: (1.0 + c) / 2.0 / a0, a1: -2.0 * c / a0, a2: (1.0 - al) / a0, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// 4th-order Butterworth, high-pass or low-pass.
#[derive(Clone, Copy, Default)]
struct F4(Biquad, Biquad);

impl F4 {
    fn high(sr: f32, hz: f32) -> Self {
        F4(Biquad::highpass(sr, hz, 0.541_196_1), Biquad::highpass(sr, hz, 1.306_563))
    }
    fn low(sr: f32, hz: f32) -> Self {
        F4(Biquad::lowpass(sr, hz, 0.541_196_1), Biquad::lowpass(sr, hz, 1.306_563))
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        self.1.run(self.0.run(x))
    }
}

pub fn to_db(power: f32) -> f32 {
    if power > 1e-12 {
        10.0 * power.log10()
    } else {
        -120.0
    }
}

pub struct Level {
    sr: f32,
    pub band: Band,
    hp: [F4; 2],
    lp: [F4; 2],
    frame_len: usize,
    acc: f32,
    n: usize,
    /// Mean power of the last frames that were not silent, oldest overwritten first.
    frames: [f32; WINDOW_FRAMES],
    filled: usize,
    next: usize,
}

impl Level {
    pub fn new(sr: f32, band: Band) -> Self {
        let mut l = Level {
            sr,
            band,
            hp: [F4::default(); 2],
            lp: [F4::default(); 2],
            frame_len: ((sr * FRAME_MS / 1000.0).round() as usize).max(1),
            acc: 0.0,
            n: 0,
            frames: [0.0; WINDOW_FRAMES],
            filled: 0,
            next: 0,
        };
        l.set_band(band);
        l
    }

    pub fn set_band(&mut self, band: Band) {
        self.band = band;
        match band {
            Band::Growls => {
                self.hp = [F4::high(self.sr, 400.0); 2];
                self.lp = [F4::low(self.sr, 2500.0); 2];
            }
            Band::Sub => {
                // no high-pass: a second low-pass in its place would only steepen the slope
                self.hp = [F4::default(); 2];
                self.lp = [F4::low(self.sr, 150.0); 2];
            }
        }
        self.reset();
    }

    /// Forget what was measured (a new patch, or the band changed).
    pub fn reset(&mut self) {
        self.acc = 0.0;
        self.n = 0;
        self.frames = [0.0; WINDOW_FRAMES];
        self.filled = 0;
        self.next = 0;
    }

    #[inline]
    pub fn push(&mut self, l: f32, r: f32) {
        let (a, b) = match self.band {
            Band::Growls => (self.lp[0].run(self.hp[0].run(l)), self.lp[1].run(self.hp[1].run(r))),
            Band::Sub => (self.lp[0].run(l), self.lp[1].run(r)),
        };
        self.acc += 0.5 * (a * a + b * b);
        self.n += 1;
        if self.n >= self.frame_len {
            let p = self.acc / self.n as f32;
            self.acc = 0.0;
            self.n = 0;
            if to_db(p) > SILENCE_DB {
                self.frames[self.next] = p;
                self.next = (self.next + 1) % WINDOW_FRAMES;
                self.filled = (self.filled + 1).min(WINDOW_FRAMES);
            }
        }
    }

    /// The level in dB, once a second of sound has been heard.
    pub fn reading(&self) -> Option<f32> {
        if self.filled < 20 {
            return None;
        }
        let f = &self.frames[..self.filled];
        let top = f.iter().cloned().fold(0.0f32, f32::max);
        let gate = top * 10f32.powf(-GATE_DB / 10.0);
        let (mut sum, mut count) = (0.0f32, 0usize);
        for &p in f {
            if p >= gate {
                sum += p;
                count += 1;
            }
        }
        (count > 0).then(|| to_db(sum / count as f32))
    }
}

/// The trim that puts a level read before the trim on the target.
pub fn matched_trim(level_before_trim: f32, target: f32) -> f32 {
    (target - level_before_trim).clamp(-MAX_TRIM_DB, MAX_TRIM_DB)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SR: f32 = 44100.0;

    fn tone(hz: f32, amp: f32, seconds: f32) -> Vec<f32> {
        (0..(SR * seconds) as usize).map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / SR).sin()).collect()
    }

    fn read(band: Band, x: &[f32]) -> Option<f32> {
        let mut l = Level::new(SR, band);
        for &s in x {
            l.push(s, s);
        }
        l.reading()
    }

    #[test]
    fn a_steady_tone_in_the_band_reads_its_own_level() {
        // amplitude 0.5: mean power 0.125, -9.03 dB
        let r = read(Band::Growls, &tone(1000.0, 0.5, 3.0)).unwrap();
        assert!((r + 9.03).abs() < 0.3, "{r}");
        let r = read(Band::Sub, &tone(40.0, 0.5, 3.0)).unwrap();
        assert!((r + 9.03).abs() < 0.3, "{r}");
    }

    #[test]
    fn what_is_outside_the_band_hardly_counts() {
        let r = read(Band::Growls, &tone(40.0, 0.5, 3.0));
        assert!(r.map_or(true, |v| v < -60.0), "{r:?}");
        let r = read(Band::Sub, &tone(1000.0, 0.5, 3.0));
        assert!(r.map_or(true, |v| v < -60.0), "{r:?}");
    }

    #[test]
    fn gaps_do_not_pull_the_reading_down() {
        // half of every 400 ms is silent, as under a duck
        let mut x = tone(1000.0, 0.5, 4.0);
        for (i, s) in x.iter_mut().enumerate() {
            if (i as f32 / SR * 1000.0) % 400.0 >= 200.0 {
                *s = 0.0;
            }
        }
        let r = read(Band::Growls, &x).unwrap();
        assert!((r + 9.03).abs() < 0.7, "{r}");
    }

    #[test]
    fn silence_holds_the_reading_and_too_little_sound_gives_none() {
        assert!(read(Band::Growls, &tone(1000.0, 0.5, 0.5)).is_none());
        let mut x = tone(1000.0, 0.5, 3.0);
        x.extend(std::iter::repeat(0.0).take((SR * 10.0) as usize));
        let r = read(Band::Growls, &x).unwrap();
        assert!((r + 9.03).abs() < 0.3, "{r}");
    }

    #[test]
    fn the_matched_trim_lands_on_the_target_and_is_limited() {
        assert!((matched_trim(-9.0, -12.5) + 3.5).abs() < 1e-6);
        assert!((matched_trim(-20.0, -12.0) - 8.0).abs() < 1e-6);
        assert_eq!(matched_trim(-80.0, -10.0), MAX_TRIM_DB);
    }
}
