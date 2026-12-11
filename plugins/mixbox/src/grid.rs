//! The measuring side of Mix Box: one bar cut into columns of time and rows of frequency, how loud each
//! cell is in the centre and in the sides, and which cells of the growl and the sub sit in the drums' way.
//!
//! No plugin types in here, so it can be tested on its own.

pub const BANDS: usize = 8;
pub const COLS: usize = 48;
pub const CELLS: usize = BANDS * COLS;
/// The row edges in Hz, lowest first.
pub const EDGES: [f32; BANDS + 1] = [27.0, 60.0, 120.0, 250.0, 600.0, 1200.0, 2500.0, 5000.0, 16000.0];
pub const ROW_NAMES: [&str; BANDS] = ["Sub", "60-120", "120-250", "250-600", "600-1.2k", "1.2-2.5k", "2.5-5k", "5-16k"];
/// What an empty cell reads, in dB.
pub const SILENT: f32 = -120.0;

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
    fn pass(sr: f32, hz: f32, high: bool) -> Biquad {
        let w = 2.0 * std::f32::consts::PI * (hz / sr).min(0.49);
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = if high { ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0) } else { ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0) };
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: -2.0 * c / a0, a2: (1.0 - alpha) / a0, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// One finished column: its place in the bar and the mean power of each row, centre and sides.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub col: usize,
    pub mid: [f32; BANDS],
    pub side: [f32; BANDS],
}

/// Splits a stereo signal into the rows and adds up each row's power, centre and sides, per column.
pub struct Grid {
    hp_m: [Biquad; BANDS],
    lp_m: [Biquad; BANDS],
    hp_s: [Biquad; BANDS],
    lp_s: [Biquad; BANDS],
    acc_m: [f32; BANDS],
    acc_s: [f32; BANDS],
    n: u32,
    col: Option<usize>,
}

impl Grid {
    pub fn new(sr: f32) -> Grid {
        let mut hp = [Biquad::default(); BANDS];
        let mut lp = [Biquad::default(); BANDS];
        for b in 0..BANDS {
            hp[b] = Biquad::pass(sr, EDGES[b], true);
            lp[b] = Biquad::pass(sr, EDGES[b + 1], false);
        }
        Grid { hp_m: hp, lp_m: lp, hp_s: hp, lp_s: lp, acc_m: [0.0; BANDS], acc_s: [0.0; BANDS], n: 0, col: None }
    }

    /// Forgets the column in progress (the transport stopped or jumped).
    pub fn restart(&mut self) {
        self.acc_m = [0.0; BANDS];
        self.acc_s = [0.0; BANDS];
        self.n = 0;
        self.col = None;
    }

    /// One sample, with the column of the bar it falls in. Hands back the column that just ended, if one did.
    #[inline]
    pub fn push(&mut self, l: f32, r: f32, col: usize) -> Option<Column> {
        let mut done = None;
        if self.col != Some(col) {
            if let (Some(prev), true) = (self.col, self.n > 0) {
                let k = 1.0 / self.n as f32;
                let mut mid = [0.0; BANDS];
                let mut side = [0.0; BANDS];
                for b in 0..BANDS {
                    mid[b] = self.acc_m[b] * k;
                    side[b] = self.acc_s[b] * k;
                }
                done = Some(Column { col: prev, mid, side });
            }
            self.acc_m = [0.0; BANDS];
            self.acc_s = [0.0; BANDS];
            self.n = 0;
            self.col = Some(col);
        }
        let (m, s) = (0.5 * (l + r), 0.5 * (l - r));
        for b in 0..BANDS {
            let ym = self.lp_m[b].run(self.hp_m[b].run(m));
            let ys = self.lp_s[b].run(self.hp_s[b].run(s));
            self.acc_m[b] += ym * ym;
            self.acc_s[b] += ys * ys;
        }
        self.n += 1;
        done
    }
}

/// Which column of the bar a position in quarter notes falls in.
pub fn column_at(pos_beats: f64, beats_per_bar: f64) -> usize {
    let bar = (pos_beats / beats_per_bar.max(0.25)).rem_euclid(1.0);
    ((bar * COLS as f64) as usize).min(COLS - 1)
}

pub fn to_db(power: f32) -> f32 {
    if power > 1e-12 {
        10.0 * power.log10()
    } else {
        SILENT
    }
}

/// The cells where the growl or the sub is in the drums' way.
pub struct Marks {
    /// The growl or the sub is within the margin of the drums while the drums sound here.
    pub hit: [bool; CELLS],
    /// The growl is still this close to the drum that follows, in the run-up to it.
    pub run: [bool; CELLS],
    /// Where the drums sound.
    pub drums: [bool; CELLS],
    pub hits: u32,
    pub runs: u32,
    pub drum_cells: u32,
    /// The smallest distance between the drums and whatever else is there while they sound, in dB.
    pub closest_hit: Option<f32>,
    /// The smallest distance between a drum and the growl in the run-up to it, in dB.
    pub closest_run: Option<f32>,
}

/// How many columns before a drum count as its run-up (about 150 ms at 140 bpm).
pub const RUN_COLS: usize = 4;
/// The run-up is only judged from this row up: below it the sub and the kick share the space on purpose.
pub const RUN_FROM_ROW: usize = 3;

/// `d`, `g` and `s` are the drums, the growl and the sub in dB per cell (row * COLS + column).
pub fn marks(d: &[f32; CELLS], g: &[f32; CELLS], s: &[f32; CELLS], margin_db: f32, runup_db: f32) -> Marks {
    let mut m = Marks { hit: [false; CELLS], run: [false; CELLS], drums: [false; CELLS], hits: 0, runs: 0, drum_cells: 0, closest_hit: None, closest_run: None };
    for b in 0..BANDS {
        let row = &d[b * COLS..(b + 1) * COLS];
        let top = row.iter().cloned().fold(SILENT, f32::max);
        if top < -50.0 {
            continue;
        }
        for c in 0..COLS {
            m.drums[b * COLS + c] = row[c] > top - 15.0 && row[c] > -50.0;
        }
        for c in 0..COLS {
            let i = b * COLS + c;
            if !m.drums[i] {
                continue;
            }
            m.drum_cells += 1;
            let other = g[i].max(s[i]);
            if other > -70.0 {
                let gap = d[i] - other;
                m.closest_hit = Some(m.closest_hit.map_or(gap, |x: f32| x.min(gap)));
                if gap < margin_db {
                    m.hit[i] = true;
                    m.hits += 1;
                }
            }
        }
        if b < RUN_FROM_ROW {
            continue;
        }
        for c in 0..COLS {
            let prev = (c + COLS - 1) % COLS;
            if !(m.drums[b * COLS + c] && !m.drums[b * COLS + prev]) {
                continue;
            }
            // the first column of a hit can be half empty, so the drum is read over its first two
            let drum = row[c].max(row[(c + 1) % COLS]);
            for k in 1..=RUN_COLS {
                let cc = (c + COLS - k) % COLS;
                let i = b * COLS + cc;
                if m.drums[i] {
                    break;
                }
                if g[i] > -70.0 {
                    let gap = drum - g[i];
                    m.closest_run = Some(m.closest_run.map_or(gap, |x: f32| x.min(gap)));
                    if gap < runup_db && !m.run[i] {
                        m.run[i] = true;
                        m.runs += 1;
                    }
                }
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / 44100.0).sin()).collect()
    }

    #[test]
    fn a_tone_lands_in_its_own_row_at_its_own_level() {
        for (hz, row) in [(40.0, 0), (90.0, 1), (400.0, 3), (900.0, 4), (3500.0, 6)] {
            let mut g = Grid::new(44100.0);
            let x = tone(hz, 0.5, 44100);
            let mut last = None;
            for (i, v) in x.iter().enumerate() {
                if let Some(c) = g.push(*v, *v, i / 11025) {
                    last = Some(c);
                }
            }
            let c = last.unwrap();
            let db: Vec<f32> = c.mid.iter().map(|p| to_db(*p)).collect();
            let best = (0..BANDS).max_by(|a, b| db[*a].partial_cmp(&db[*b]).unwrap()).unwrap();
            assert_eq!(best, row, "{hz} Hz: {db:?}");
            assert!((db[row] - (-9.0)).abs() < 2.5, "{hz} Hz reads {:.1}", db[row]);
            assert!(to_db(c.side[row]) < -80.0, "a centred tone has nothing in the sides");
        }
    }

    #[test]
    fn what_is_only_on_one_side_shows_in_centre_and_sides_alike() {
        let mut g = Grid::new(44100.0);
        let x = tone(900.0, 0.5, 44100);
        let mut last = None;
        for (i, v) in x.iter().enumerate() {
            if let Some(c) = g.push(*v, 0.0, i / 11025) {
                last = Some(c);
            }
        }
        let c = last.unwrap();
        assert!((to_db(c.mid[4]) - to_db(c.side[4])).abs() < 0.1);
    }

    #[test]
    fn columns_follow_the_bar() {
        assert_eq!(column_at(0.0, 4.0), 0);
        assert_eq!(column_at(2.0, 4.0), COLS / 2);
        assert_eq!(column_at(3.999, 4.0), COLS - 1);
        assert_eq!(column_at(6.0, 4.0), COLS / 2);
        assert_eq!(column_at(-2.0, 4.0), COLS / 2);
    }

    fn flat(v: f32) -> [f32; CELLS] {
        [v; CELLS]
    }

    #[test]
    fn a_growl_that_never_moves_collides_at_the_hit_and_before_it() {
        let mut d = flat(SILENT);
        for c in 24..27 {
            d[5 * COLS + c] = -6.0;
        }
        let g = flat(-10.0);
        let m = marks(&d, &g, &flat(SILENT), 10.0, 8.0);
        assert_eq!(m.drum_cells, 3);
        assert_eq!(m.hits, 3);
        assert_eq!(m.runs, RUN_COLS as u32);
        assert!(m.run[5 * COLS + 23] && m.run[5 * COLS + 20] && !m.run[5 * COLS + 19]);
        assert!((m.closest_hit.unwrap() - 4.0).abs() < 1e-3 && (m.closest_run.unwrap() - 4.0).abs() < 1e-3);
    }

    #[test]
    fn a_growl_that_gets_out_of_the_way_is_clean() {
        let mut d = flat(SILENT);
        for c in 24..27 {
            d[5 * COLS + c] = -6.0;
        }
        let mut g = flat(-10.0);
        for c in 20..27 {
            g[5 * COLS + c] = -30.0;
        }
        let m = marks(&d, &g, &flat(SILENT), 10.0, 8.0);
        assert_eq!((m.hits, m.runs), (0, 0));
        assert!((m.closest_hit.unwrap() - 24.0).abs() < 1e-3);
    }

    #[test]
    fn the_sub_under_the_kick_counts_at_the_hit_but_low_rows_have_no_run_up_rule() {
        let mut d = flat(SILENT);
        for c in 0..3 {
            d[c] = -4.0;
        }
        let s = flat(-8.0);
        let m = marks(&d, &flat(SILENT), &s, 10.0, 8.0);
        assert_eq!((m.hits, m.runs), (3, 0));
    }
}
