//! The rule side of Mix Box: a bus that gives way to whatever is on its sidechain.
//!
//! The copy on the sub gets the growls on its sidechain. While the growls are near their loudest the sub
//! steps back by up to the set amount; where the growls rest it comes back to full. On distructo the
//! master (a hard clip of everything added up) cuts the growls' top end whenever growl and sub peak
//! together, so a sub that steps back only in those moments hands the growls more than a sub turned
//! down all the time, for less sub given up.
//!
//! "Near their loudest" is judged against the loudest the sidechain has been (it sinks slowly while
//! something quieter plays, and stays put through silence), so nothing has to be set per song.
//!
//! No plugin types in here, so it can be tested on its own.

/// The sidechain is listened to between these two frequencies (the growls' own range, not their lows).
const KEY_LOW_HZ: f64 = 250.0;
const KEY_HIGH_HZ: f64 = 8000.0;
/// How fast the sidechain's level is followed (time constant, ms).
const FOLLOW_MS: f64 = 30.0;
/// The bus starts to give way when the sidechain is this far under its loudest, and gives way fully at its loudest.
pub const SPAN_DB: f64 = 12.0;
/// How fast the remembered loudest sinks while something quieter plays, dB per second.
const SINK_DB_PER_S: f64 = 0.25;
/// Under this (against the remembered loudest) the sidechain counts as silent and the loudest stays put.
const SILENT_UNDER_DB: f64 = 30.0;
/// Under this level nothing counts as heard at all, dB.
const FLOOR_DB: f64 = -90.0;
/// How fast the gain itself moves (time constant, ms): no steps in the sound.
const GAIN_MS: f64 = 3.0;
/// "Nothing heard yet".
pub const UNSET_DB: f32 = -200.0;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Biquad {
    fn pass(sr: f64, f0: f64, high: bool) -> Biquad {
        let w = 2.0 * std::f64::consts::PI * f0 / sr;
        let (c, s) = (w.cos(), w.sin());
        let al = s / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + al;
        let (b0, b1, b2) = if high { ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0) } else { ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0) };
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: -2.0 * c / a0, a2: (1.0 - al) / a0, s1: 0.0, s2: 0.0 }
    }
    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct GiveWay {
    hp: [Biquad; 2],
    lp: [Biquad; 2],
    power: f64,
    follow: f64,
    top_db: f64,
    sink: f64,
    gain: f64,
    gain_step: f64,
    target: f64,
    count: u32,
    /// The cut being asked for right now, in dB (0 or more).
    now_db: f32,
}

impl GiveWay {
    pub fn new(sample_rate: f32) -> GiveWay {
        let sr = sample_rate as f64;
        GiveWay {
            hp: [Biquad::pass(sr, KEY_LOW_HZ, true); 2],
            lp: [Biquad::pass(sr, KEY_HIGH_HZ.min(0.45 * sr), false); 2],
            power: 0.0,
            follow: 1.0 - (-1.0 / (FOLLOW_MS * 0.001 * sr)).exp(),
            top_db: UNSET_DB as f64,
            sink: SINK_DB_PER_S / sr,
            gain: 1.0,
            gain_step: 1.0 - (-1.0 / (GAIN_MS * 0.001 * sr)).exp(),
            target: 1.0,
            count: 0,
            now_db: 0.0,
        }
    }

    /// The loudest the sidechain has been, in dB (`UNSET_DB` before anything was heard).
    pub fn top_db(&self) -> f32 {
        self.top_db as f32
    }

    /// Takes over a remembered loudest (kept with the project, so a bounce starts where playing left off).
    pub fn set_top_db(&mut self, db: f32) {
        self.top_db = db as f64;
    }

    /// The cut asked for right now, in dB (0 = none).
    pub fn now_db(&self) -> f32 {
        self.now_db
    }

    /// One sample of the sidechain in, the gain for the bus out. `depth_db` 0 = the rule is off (the
    /// sidechain is still followed, so switching it on needs no run-in).
    #[inline]
    pub fn run(&mut self, key_l: f32, key_r: f32, depth_db: f32) -> f32 {
        let mut p = 0.0;
        for (c, x) in [key_l as f64, key_r as f64].into_iter().enumerate() {
            let y = self.lp[c].run(self.hp[c].run(x));
            p += 0.5 * y * y;
        }
        self.power += self.follow * (p - self.power);
        if self.count == 0 {
            let level = 10.0 * (self.power + 1e-20).log10();
            let heard = level > FLOOR_DB;
            if heard && level > self.top_db {
                self.top_db = level;
            } else if heard && level > self.top_db - SILENT_UNDER_DB {
                self.top_db -= self.sink * 8.0;
            }
            let near = if heard { ((level - (self.top_db - SPAN_DB)) / SPAN_DB).clamp(0.0, 1.0) } else { 0.0 };
            let cut = (depth_db.max(0.0) as f64) * near;
            self.now_db = cut as f32;
            self.target = 10f64.powf(-cut / 20.0);
        }
        self.count = (self.count + 1) % 8;
        if depth_db <= 0.0 && (self.gain - 1.0).abs() < 1e-9 {
            self.gain = 1.0;
            return 1.0;
        }
        self.gain += self.gain_step * (self.target - self.gain);
        self.gain as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(g: &mut GiveWay, amp: f32, depth: f32, seconds: f32) -> f32 {
        let n = (44100.0 * seconds) as usize;
        let mut last = 1.0;
        for i in 0..n {
            let x = amp * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44100.0).sin();
            last = g.run(x, x, depth);
        }
        last
    }

    #[test]
    fn off_changes_nothing() {
        let mut g = GiveWay::new(44100.0);
        for i in 0..44100 {
            let x = (i as f32 * 0.3).sin();
            assert_eq!(g.run(x, x, 0.0), 1.0);
        }
    }

    #[test]
    fn silence_on_the_sidechain_changes_nothing() {
        let mut g = GiveWay::new(44100.0);
        for _ in 0..44100 {
            assert!((g.run(0.0, 0.0, 6.0) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn full_cut_at_the_loudest_none_twelve_under() {
        let mut g = GiveWay::new(44100.0);
        let at_top = tone(&mut g, 0.5, 6.0, 1.0);
        assert!((20.0 * at_top.log10() + 6.0).abs() < 0.2, "at the loudest: {} dB", 20.0 * at_top.log10());
        let half = tone(&mut g, 0.5 * 10f32.powf(-6.0 / 20.0), 6.0, 1.0);
        assert!((20.0 * half.log10() + 3.0).abs() < 0.3, "6 dB under: {} dB", 20.0 * half.log10());
        let under = tone(&mut g, 0.5 * 10f32.powf(-13.0 / 20.0), 6.0, 1.0);
        assert!(20.0 * under.log10() > -0.2, "13 dB under: {} dB", 20.0 * under.log10());
    }

    #[test]
    fn lows_on_the_sidechain_do_not_count() {
        let mut g = GiveWay::new(44100.0);
        tone(&mut g, 0.5, 6.0, 0.5);
        let mut last = 1.0;
        for i in 0..44100 {
            let x = 0.9 * (2.0 * std::f32::consts::PI * 50.0 * i as f32 / 44100.0).sin();
            last = g.run(x, x, 6.0);
        }
        assert!(20.0 * last.log10() > -0.2, "a 50 Hz key cut {} dB", 20.0 * last.log10());
    }

    #[test]
    fn the_loudest_stays_put_through_silence_and_comes_back_with_the_project() {
        let mut g = GiveWay::new(44100.0);
        tone(&mut g, 0.5, 6.0, 0.5);
        let top = g.top_db();
        for _ in 0..(44100 * 5) {
            g.run(0.0, 0.0, 6.0);
        }
        assert!((g.top_db() - top).abs() < 0.2, "moved {} dB", g.top_db() - top);
        let mut h = GiveWay::new(44100.0);
        h.set_top_db(top);
        let quiet = tone(&mut h, 0.5 * 10f32.powf(-13.0 / 20.0), 6.0, 0.5);
        assert!(20.0 * quiet.log10() > -0.3);
    }

    #[test]
    fn no_step_in_the_gain() {
        let mut g = GiveWay::new(44100.0);
        let mut prev = 1.0f32;
        let mut worst = 0.0f32;
        for i in 0..44100 {
            let amp = if (i / 4410) % 2 == 0 { 0.5 } else { 0.0 };
            let x = amp * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44100.0).sin();
            let v = g.run(x, x, 9.0);
            worst = worst.max((v - prev).abs());
            prev = v;
        }
        assert!(worst < 0.01, "largest step {worst}");
    }
}
