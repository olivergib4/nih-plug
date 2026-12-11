//! The carving side of Mix Box: turns "this much less in this row, at this point of the bar" into sound.
//!
//! One bell per row of the box, minimum phase (no pre-ringing, no latency), gains moved smoothly so a
//! cut that starts or ends in the middle of a note does not click. The bells of neighbouring rows
//! overlap, so the gains are trimmed a few times round until every row sits at its wanted cut; the bells
//! only ever cut, so a row next to a cut one gives up a little (under a dB for a 9 dB cut).
//!
//! No plugin types in here, so it can be tested on its own.

use crate::grid::{BANDS, EDGES};

/// The deepest cut a cell can hold, in dB.
pub const MAX_CUT_DB: f32 = 24.0;
/// How fast a cut comes in and goes out (time constant, ms).
const SMOOTH_MS: f64 = 6.0;
/// The bells are retuned every this many samples while a gain is moving.
const EVERY: u32 = 16;

#[derive(Clone, Copy, Default)]
struct Bell {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Bell {
    fn set(&mut self, sr: f64, f0: f64, q: f64, gain_db: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * std::f64::consts::PI * f0 / sr;
        let (c, s) = (w.cos(), w.sin());
        let al = s / (2.0 * q);
        let a0 = 1.0 + al / a;
        self.b0 = (1.0 + al * a) / a0;
        self.b1 = -2.0 * c / a0;
        self.b2 = (1.0 - al * a) / a0;
        self.a1 = -2.0 * c / a0;
        self.a2 = (1.0 - al / a) / a0;
    }
    fn db_at(&self, sr: f64, f: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * f / sr;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let (nr, ni) = (self.b0 + self.b1 * c1 + self.b2 * c2, -self.b1 * s1 - self.b2 * s2);
        let (dr, di) = (1.0 + self.a1 * c1 + self.a2 * c2, -self.a1 * s1 - self.a2 * s2);
        10.0 * ((nr * nr + ni * ni) / (dr * dr + di * di)).log10()
    }
    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.s1;
        self.s1 = self.b1 * x - self.a1 * y + self.s2;
        self.s2 = self.b2 * x - self.a2 * y;
        y
    }
}

pub struct Carver {
    sr: f64,
    bell: [[Bell; BANDS]; 2],
    f0: [f64; BANDS],
    q: [f64; BANDS],
    /// What a cut of 1 dB in row j does at the centre of row i.
    over: [[f64; BANDS]; BANDS],
    /// Wanted cut per row (dB, 0 or negative), smoothed, and what the bells are set to.
    want: [f64; BANDS],
    now: [f64; BANDS],
    set: [f64; BANDS],
    k: f64,
    count: u32,
    /// True while any bell is away from 0 dB (the sound is being changed).
    pub active: bool,
}

impl Carver {
    pub fn new(sample_rate: f32) -> Carver {
        let sr = sample_rate as f64;
        let mut c = Carver {
            sr,
            bell: [[Bell::default(); BANDS]; 2],
            f0: [0.0; BANDS],
            q: [1.0; BANDS],
            over: [[0.0; BANDS]; BANDS],
            want: [0.0; BANDS],
            now: [0.0; BANDS],
            set: [0.0; BANDS],
            k: 1.0 - (-1.0 / (SMOOTH_MS / 1000.0 * sr)).exp(),
            count: 0,
            active: false,
        };
        let mut a = [[0.0f64; BANDS]; BANDS];
        for j in 0..BANDS {
            let (lo, hi) = (EDGES[j] as f64, (EDGES[j + 1] as f64).min(0.45 * sr));
            c.f0[j] = (lo * hi).sqrt();
            // a little narrower than the row, so less of it spills into the rows next to it
            c.q[j] = 1.5 * c.f0[j] / (hi - lo);
            let mut b = Bell::default();
            b.set(sr, c.f0[j], c.q[j], -6.0);
            for i in 0..BANDS {
                let (l2, h2) = (EDGES[i] as f64, (EDGES[i + 1] as f64).min(0.45 * sr));
                a[i][j] = b.db_at(sr, (l2 * h2).sqrt()) / -6.0;
            }
            for ch in 0..2 {
                c.bell[ch][j].set(sr, c.f0[j], c.q[j], 0.0);
            }
        }
        c.over = a;
        c
    }

    /// The cut wanted in every row from now on (dB; positive values count as 0).
    pub fn want(&mut self, cut_db: &[f32; BANDS]) {
        for b in 0..BANDS {
            self.want[b] = (cut_db[b].min(0.0).max(-MAX_CUT_DB)) as f64;
        }
    }

    /// One stereo sample.
    #[inline]
    pub fn run(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut moving = false;
        for b in 0..BANDS {
            let d = self.want[b] - self.now[b];
            if d != 0.0 {
                self.now[b] += d * self.k;
                if (self.want[b] - self.now[b]).abs() < 0.01 {
                    self.now[b] = self.want[b];
                }
                moving = true;
            }
        }
        if moving || self.count != 0 {
            self.count += 1;
            if self.count >= EVERY || !moving {
                self.count = 0;
                let mut any = false;
                // trim the gains until every row's centre sits at its wanted cut; cuts only
                let mut gains = self.now;
                for _ in 0..4 {
                    for i in 0..BANDS {
                        let mut got = 0.0;
                        for j in 0..BANDS {
                            got += self.over[i][j] * gains[j];
                        }
                        gains[i] = (gains[i] + (self.now[i] - got)).clamp(-(MAX_CUT_DB as f64) * 1.25, 0.0);
                    }
                }
                for i in 0..BANDS {
                    let g = gains[i];
                    if (g - self.set[i]).abs() > 0.02 || (g == 0.0 && self.set[i] != 0.0) {
                        self.set[i] = g;
                        for ch in 0..2 {
                            self.bell[ch][i].set(self.sr, self.f0[i], self.q[i], g);
                        }
                    }
                    any |= self.set[i] != 0.0;
                }
                self.active = any;
            }
        }
        if !self.active && !moving {
            return (l, r);
        }
        let (mut yl, mut yr) = (l as f64, r as f64);
        for b in 0..BANDS {
            yl = self.bell[0][b].run(yl);
            yr = self.bell[1][b].run(yr);
        }
        (yl as f32, yr as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(hz: f32, cut: [f32; BANDS]) -> f32 {
        let mut c = Carver::new(44100.0);
        c.want(&cut);
        let n = 44100;
        let (mut a, mut b) = (0.0f64, 0.0f64);
        for i in 0..n {
            let w = 2.0 * std::f64::consts::PI * hz as f64 * i as f64 / 44100.0;
            let (y, _) = c.run(w.sin() as f32, w.sin() as f32);
            if i >= n / 2 {
                a += y as f64 * w.sin();
                b += y as f64 * w.cos();
            }
        }
        (20.0 * ((4.0 / n as f64) * (a * a + b * b).sqrt()).log10()) as f32
    }

    #[test]
    fn nothing_painted_changes_nothing() {
        let mut c = Carver::new(44100.0);
        for i in 0..2000 {
            let x = (i as f32 * 0.07).sin();
            assert_eq!(c.run(x, -x), (x, -x));
        }
    }

    #[test]
    fn a_cut_lands_in_its_own_row_at_its_own_depth() {
        // row 4 is 600 Hz to 1.2 kHz, centre 849 Hz
        let mut cut = [0.0; BANDS];
        cut[4] = -9.0;
        assert!((level(849.0, cut) - (-9.0)).abs() < 0.6, "{:.2}", level(849.0, cut));
        // the centres of the rows next to it stay within a dB, two rows away within half a dB
        assert!(level(387.0, cut).abs() < 1.0, "{:.2}", level(387.0, cut));
        assert!(level(1732.0, cut).abs() < 1.0, "{:.2}", level(1732.0, cut));
        assert!(level(173.0, cut).abs() < 0.5 && level(3536.0, cut).abs() < 0.5);
    }

    #[test]
    fn two_rows_cut_together_each_reach_their_depth() {
        let mut cut = [0.0; BANDS];
        cut[3] = -6.0;
        cut[4] = -12.0;
        assert!((level(387.0, cut) - (-6.0)).abs() < 1.0, "{:.2}", level(387.0, cut));
        assert!((level(849.0, cut) - (-12.0)).abs() < 1.0, "{:.2}", level(849.0, cut));
        assert!(level(3536.0, cut).abs() < 0.8, "{:.2}", level(3536.0, cut));
    }

    #[test]
    fn a_cut_comes_in_without_a_jump() {
        let mut c = Carver::new(44100.0);
        let mut cut = [0.0; BANDS];
        cut[4] = -24.0;
        let mut prev = 0.0f32;
        let mut worst = 0.0f32;
        for i in 0..8000 {
            if i == 2000 {
                c.want(&cut);
            }
            if i == 5000 {
                c.want(&[0.0; BANDS]);
            }
            let x = (2.0 * std::f32::consts::PI * 849.0 * i as f32 / 44100.0).sin();
            let (y, _) = c.run(x, x);
            worst = worst.max((y - prev).abs());
            prev = y;
        }
        // an untouched 849 Hz sine moves 0.121 per sample at most
        assert!(worst < 0.14, "{worst}");
    }
}
