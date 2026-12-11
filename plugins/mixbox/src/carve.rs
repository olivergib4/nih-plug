//! The carving side of Mix Box: turns "this much less in this row, at this point of the bar" into sound.
//!
//! Every row has a gain; a shelf on each edge between two rows steps from one row's gain to the next,
//! minimum phase (no pre-ringing, no latency). Rows cut by the same amount next to each other come out
//! flat across all of them. The gains are moved smoothly, so a cut that starts or ends in the middle of
//! a note does not click, and trimmed a few times round until the average of every row sits at its
//! wanted cut (a row next to a cut one still gives up a little at their shared edge).
//!
//! No plugin types in here, so it can be tested on its own.

use crate::grid::{BANDS, EDGES};

/// The deepest cut a cell can hold, in dB.
pub const MAX_CUT_DB: f32 = 24.0;
/// How fast a cut comes in and goes out (time constant, ms).
const SMOOTH_MS: f64 = 6.0;
/// The filters are retuned every this many samples while a gain is moving (every sample: coarser steps were audible as a jump on a deep cut).
const EVERY: u32 = 1;

#[derive(Clone, Copy, Default)]
struct Shelf {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Shelf {
    /// A high shelf: `gain_db` above `f0`, nothing below.
    fn set(&mut self, sr: f64, f0: f64, gain_db: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let w = 2.0 * std::f64::consts::PI * f0 / sr;
        let (c, s) = (w.cos(), w.sin());
        let al = s / (2.0 * SHELF_Q);
        let sq = 2.0 * a.sqrt() * al;
        let a0 = (a + 1.0) - (a - 1.0) * c + sq;
        self.b0 = a * ((a + 1.0) + (a - 1.0) * c + sq) / a0;
        self.b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * c) / a0;
        self.b2 = a * ((a + 1.0) + (a - 1.0) * c - sq) / a0;
        self.a1 = 2.0 * ((a - 1.0) - (a + 1.0) * c) / a0;
        self.a2 = ((a + 1.0) - (a - 1.0) * c - sq) / a0;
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

/// The shelves are a little sharper than a plain one, so a single row keeps most of its cut to itself.
const SHELF_Q: f64 = 1.0;
/// The edges between the rows: one shelf sits on each.
const SPLITS: usize = BANDS - 1;

/// What row gains (dB) do on average inside `row`: the lowest row sets the level of everything, and a
/// shelf on every edge between two rows steps to the next row's gain.
fn row_average(sr: f64, gains: &[f64; BANDS], row: usize) -> f64 {
    let (lo, hi) = (EDGES[row] as f64, (EDGES[row + 1] as f64).min(0.45 * sr));
    let mut pow = 0.0;
    const N: usize = 12;
    for n in 0..N {
        let f = lo * (hi / lo).powf((n as f64 + 0.5) / N as f64);
        let mut db = gains[0];
        for j in 0..SPLITS {
            let step = gains[j + 1] - gains[j];
            if step != 0.0 {
                let mut sh = Shelf::default();
                sh.set(sr, EDGES[j + 1] as f64, step);
                db += sh.db_at(sr, f);
            }
        }
        pow += 10f64.powf(db / 10.0);
    }
    10.0 * (pow / N as f64).log10()
}

pub struct Carver {
    sr: f64,
    shelf: [[Shelf; SPLITS]; 2],
    /// What a cut of 1 dB in row j does to the average of row i.
    over: [[f64; BANDS]; BANDS],
    /// Wanted cut per row (dB, 0 or negative), smoothed, and the row gains the filters are set to.
    want: [f64; BANDS],
    now: [f64; BANDS],
    set: [f64; BANDS],
    flat: f64,
    k: f64,
    count: u32,
    /// True while the sound is being changed.
    pub active: bool,
}

impl Carver {
    pub fn new(sample_rate: f32) -> Carver {
        let sr = sample_rate as f64;
        let mut c = Carver {
            sr,
            shelf: [[Shelf::default(); SPLITS]; 2],
            over: [[0.0; BANDS]; BANDS],
            want: [0.0; BANDS],
            now: [0.0; BANDS],
            set: [0.0; BANDS],
            flat: 1.0,
            k: 1.0 - (-1.0 / (SMOOTH_MS / 1000.0 * sr)).exp(),
            count: 0,
            active: false,
        };
        for ch in 0..2 {
            for j in 0..SPLITS {
                c.shelf[ch][j].set(sr, EDGES[j + 1] as f64, 0.0);
            }
        }
        for j in 0..BANDS {
            let mut probe = [0.0f64; BANDS];
            probe[j] = -6.0;
            for i in 0..BANDS {
                c.over[i][j] = row_average(sr, &probe, i) / -6.0;
            }
        }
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
                // trim the row gains until every row's average sits at its wanted cut; cuts only
                let mut gains = self.now;
                for _ in 0..4 {
                    for i in 0..BANDS {
                        let mut got = 0.0;
                        for j in 0..BANDS {
                            got += self.over[i][j] * gains[j];
                        }
                        gains[i] = (gains[i] + (self.now[i] - got)).clamp(-(MAX_CUT_DB as f64) * 1.5, 0.0);
                    }
                }
                let mut any = false;
                for i in 0..BANDS {
                    if (gains[i] - self.set[i]).abs() > 0.02 || (gains[i] == 0.0 && self.set[i] != 0.0) {
                        self.set[i] = gains[i];
                    }
                    any |= self.set[i] != 0.0;
                }
                self.flat = 10f64.powf(self.set[0] / 20.0);
                for j in 0..SPLITS {
                    let step = self.set[j + 1] - self.set[j];
                    for ch in 0..2 {
                        self.shelf[ch][j].set(self.sr, EDGES[j + 1] as f64, step);
                    }
                }
                self.active = any;
            }
        }
        if !self.active && !moving {
            return (l, r);
        }
        let (mut yl, mut yr) = (l as f64 * self.flat, r as f64 * self.flat);
        for j in 0..SPLITS {
            yl = self.shelf[0][j].run(yl);
            yr = self.shelf[1][j].run(yr);
        }
        (yl as f32, yr as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far a tone at `hz` comes down with these cuts set, in dB.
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

    /// The average over a row (in power), from tones spread across it.
    fn row_level(row: usize, cut: [f32; BANDS]) -> f32 {
        let (lo, hi) = (EDGES[row], EDGES[row + 1]);
        let mut p = 0.0f32;
        for n in 0..6 {
            let f = lo * (hi / lo).powf((n as f32 + 0.5) / 6.0);
            p += 10f32.powf(level(f, cut) / 10.0);
        }
        10.0 * (p / 6.0).log10()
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
    fn a_cut_takes_its_own_row_down_by_what_was_painted() {
        // row 4 is 600 Hz to 1.2 kHz
        let mut cut = [0.0; BANDS];
        cut[4] = -9.0;
        assert!((row_level(4, cut) - (-9.0)).abs() < 0.7, "{:.2}", row_level(4, cut));
        // the rows next to it give up a little at the shared edge, the ones beyond next to nothing
        assert!(row_level(3, cut) > -2.2 && row_level(5, cut) > -2.2, "{:.2} {:.2}", row_level(3, cut), row_level(5, cut));
        assert!(row_level(2, cut).abs() < 0.4 && row_level(6, cut).abs() < 0.4, "{:.2} {:.2}", row_level(2, cut), row_level(6, cut));
    }

    #[test]
    fn rows_cut_together_come_out_flat_across_all_of_them() {
        let mut cut = [0.0; BANDS];
        cut[3] = -6.0;
        cut[4] = -6.0;
        cut[5] = -6.0;
        for hz in [300.0, 600.0, 849.0, 1200.0, 2000.0] {
            assert!((level(hz, cut) - level(849.0, cut)).abs() < 1.2, "{hz}: {:.2} vs {:.2}", level(hz, cut), level(849.0, cut));
        }
        assert!((row_level(4, cut) - (-6.0)).abs() < 0.7, "{:.2}", row_level(4, cut));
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
