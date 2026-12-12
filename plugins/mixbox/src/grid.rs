//! The measuring side of Mix Box: one bar cut into columns of time and rows of frequency, how loud each
//! cell is in the centre and in the sides, and which cells of the growl and the sub sit in the drums' way.
//!
//! No plugin types in here, so it can be tested on its own.

pub const BANDS: usize = 8;
pub const COLS: usize = 48;
pub const CELLS: usize = BANDS * COLS;
/// Every column is measured in this many finer steps, so a bus that arrives late can be moved back into
/// place by a few milliseconds instead of by a whole column.
pub const SUBS: usize = 8;
pub const FINE: usize = COLS * SUBS;
pub const FCELLS: usize = BANDS * FINE;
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
    fn pass(sr: f32, hz: f32, high: bool, q: f32) -> Biquad {
        let w = 2.0 * std::f32::consts::PI * (hz / sr).min(0.49);
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q);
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

/// One finished step: its place in the bar (0..FINE) and the mean power of each row, centre and sides.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    pub col: usize,
    pub mid: [f32; BANDS],
    pub side: [f32; BANDS],
}

/// Splits a stereo signal into the rows and adds up each row's power, centre and sides, per column.
pub struct Grid {
    // each edge is two filters in a row (24 dB per octave), so a row holds little of its neighbours
    hp_m: [[Biquad; 2]; BANDS],
    lp_m: [[Biquad; 2]; BANDS],
    hp_s: [[Biquad; 2]; BANDS],
    lp_s: [[Biquad; 2]; BANDS],
    acc_m: [f32; BANDS],
    acc_s: [f32; BANDS],
    n: u32,
    col: Option<usize>,
}

impl Grid {
    pub fn new(sr: f32) -> Grid {
        let mut hp = [[Biquad::default(); 2]; BANDS];
        let mut lp = [[Biquad::default(); 2]; BANDS];
        for b in 0..BANDS {
            // the two halves of a 4th-order Butterworth: flat inside the row, 3 dB down at its edges
            for (k, q) in [0.541_196_1, 1.306_563].into_iter().enumerate() {
                hp[b][k] = Biquad::pass(sr, EDGES[b], true, q);
                lp[b][k] = Biquad::pass(sr, EDGES[b + 1], false, q);
            }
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
            let mut ym = m;
            let mut ys = s;
            for k in 0..2 {
                ym = self.hp_m[b][k].run(ym);
                ys = self.hp_s[b][k].run(ys);
            }
            for k in 0..2 {
                ym = self.lp_m[b][k].run(ym);
                ys = self.lp_s[b][k].run(ys);
            }
            self.acc_m[b] += ym * ym;
            self.acc_s[b] += ys * ys;
        }
        self.n += 1;
        done
    }
}

/// Which fine step of the bar a position in quarter notes falls in.
pub fn step_at(pos_beats: f64, beats_per_bar: f64) -> usize {
    let bar = (pos_beats / beats_per_bar.max(0.25)).rem_euclid(1.0);
    ((bar * FINE as f64) as usize).min(FINE - 1)
}

/// The fine steps (row * FINE + step) gathered into the columns of the box, after moving everything
/// `shift` steps later in the bar (negative: earlier).
pub fn coarse(fine: &[f32], shift: i32) -> [f32; CELLS] {
    let mut out = [0.0; CELLS];
    if fine.len() != FCELLS {
        return out;
    }
    for row in 0..BANDS {
        for c in 0..COLS {
            let mut sum = 0.0;
            for k in 0..SUBS {
                let from = ((c * SUBS + k) as i32 - shift).rem_euclid(FINE as i32) as usize;
                sum += fine[row * FINE + from];
            }
            out[row * COLS + c] = sum / SUBS as f32;
        }
    }
    out
}

/// How many fine steps later each bus shows up in the master than in its own copy.
///
/// A host hands every plugin the same song position, but the sound a plugin gets is late by whatever sits
/// before it, and by a different amount on every track. The master is the buses added up, each with its own
/// delay, so the delays are the ones that make the buses add up to the master best. One bus at a time is
/// tried at every delay while the others stay put, twice round.
pub fn lags(parts: &[&[f32]], master: &[f32], max_lag: usize) -> Vec<usize> {
    let mut lag = vec![0usize; parts.len()];
    if master.len() != FCELLS || parts.iter().any(|p| p.len() != FCELLS) {
        return lag;
    }
    let total: f32 = parts.iter().map(|p| p.iter().sum::<f32>()).sum();
    let mtotal: f32 = master.iter().sum();
    if total <= 1e-9 || mtotal <= 1e-9 {
        return lag;
    }
    // the master may be quieter or louder overall than what went in: only the shape is compared
    let scale = mtotal / total;
    let target: Vec<f32> = master.iter().map(|p| p.sqrt()).collect();
    let live: Vec<bool> = parts.iter().map(|p| p.iter().sum::<f32>() > total * 1e-4).collect();
    let mut others = vec![0.0f32; FCELLS];
    for _round in 0..2 {
        for k in 0..parts.len() {
            if !live[k] {
                continue;
            }
            others.iter_mut().for_each(|v| *v = 0.0);
            for (j, p) in parts.iter().enumerate() {
                if j == k || !live[j] {
                    continue;
                }
                for row in 0..BANDS {
                    for t in 0..FINE {
                        others[row * FINE + (t + lag[j]) % FINE] += p[row * FINE + t];
                    }
                }
            }
            let mut best = (f32::MAX, 0usize);
            for l in 0..=max_lag.min(FINE - 1) {
                let mut err = 0.0f32;
                for row in 0..BANDS {
                    let (o, p, m) = (&others[row * FINE..(row + 1) * FINE], &parts[k][row * FINE..(row + 1) * FINE], &target[row * FINE..(row + 1) * FINE]);
                    for t in 0..FINE {
                        let at = (t + l) % FINE;
                        let d = m[at] - (scale * (o[at] + p[t])).sqrt();
                        err += d * d;
                    }
                }
                // a later delay has to be clearly better to win, so a bus that fits anywhere stays put
                if err < best.0 * 0.995 {
                    best = (err, l);
                }
            }
            lag[k] = best.1;
        }
    }
    lag
}

/// The fine step where the kick starts: the hardest hit of the bar below 120 Hz (any row, if the drums
/// have nothing down there). A 4/4 pattern has its kick on beat 1, so this is how late the whole picture
/// is drawn. A kick that starts within a 16th before the bar line counts as early (negative).
pub fn beat_offset(drums: &[f32]) -> i32 {
    if drums.len() != FCELLS {
        return 0;
    }
    let all: f32 = drums.iter().sum();
    let low: f32 = drums[..2 * FINE].iter().sum();
    if all <= 1e-9 {
        return 0;
    }
    let mut env = [0.0f32; FINE];
    let mut lows = [0.0f32; FINE];
    for row in 0..BANDS {
        for t in 0..FINE {
            env[t] += drums[row * FINE + t];
            if row < 2 {
                lows[t] += drums[row * FINE + t];
            }
        }
    }
    let steepest = |e: &[f32; FINE], from: usize, n: usize| {
        let mut best = (0.0f32, from % FINE);
        for k in 0..n {
            let t = (from + k) % FINE;
            let rise = e[t].sqrt() - e[(t + FINE - 1) % FINE].sqrt();
            if rise > best.0 {
                best = (rise, t);
            }
        }
        best.1
    };
    // which hit is the kick is read from the lows; where it starts from the whole hit, because the low
    // end of a kick (and the filter that isolates it) takes tens of ms to build
    let near = if low > 0.02 * all { steepest(&lows, 0, FINE) } else { steepest(&env, 0, FINE) };
    let span = FINE / 12;
    let peak = steepest(&env, (near + FINE - span) % FINE, span + 2);
    let mut t = peak;
    for _ in 0..6 {
        let prev = (t + FINE - 1) % FINE;
        if env[prev] > 0.05 * env[peak] && env[prev] < env[t] {
            t = prev;
        } else {
            break;
        }
    }
    let t = t as i32;
    if t >= (FINE - FINE / 16) as i32 {
        t - FINE as i32
    } else {
        t
    }
}

/// How many fine steps later the reference's hits come than the mix's (negative = earlier).
///
/// A reference is a whole mix, so the kick cannot be picked out of it the way it can from the drums bus
/// (on Creator that search landed a third of a bar off, on the sub coming back). Instead the reference
/// is laid over the mix: in every row, where the level jumps up is a hit, and the move that makes the
/// reference's jumps fall on the mix's is the answer. Kick and clap jump in different rows, so the two
/// do not get swapped.
pub fn match_shift(reference: &[f32], mix: &[f32]) -> i32 {
    if reference.len() != FCELLS || mix.len() != FCELLS {
        return 0;
    }
    // how hard the level rises at every step, per row (dB over the last 3 steps, falls count as nothing)
    let rises = |x: &[f32]| -> Vec<f32> {
        let mut out = vec![0.0f32; FCELLS];
        for row in 0..BANDS {
            let top = x[row * FINE..(row + 1) * FINE].iter().cloned().fold(0.0f32, f32::max);
            if top <= 1e-9 {
                continue;
            }
            // a row is only listened to within 40 dB of its loudest step
            let db = |t: usize| to_db(x[row * FINE + t % FINE].max(top * 1e-4));
            for t in 0..FINE {
                out[row * FINE + t] = (db(t) - db(t + FINE - 3)).clamp(0.0, 30.0);
            }
        }
        out
    };
    let (a, b) = (rises(reference), rises(mix));
    let mut best = (f32::MIN, 0i32);
    for shift in -(FINE as i32 / 4)..=(FINE as i32 / 4) {
        let mut score = 0.0;
        for row in 0..BANDS {
            for t in 0..FINE {
                let from = (t as i32 + shift).rem_euclid(FINE as i32) as usize;
                score += a[row * FINE + from] * b[row * FINE + t];
            }
        }
        // a tie goes to the smaller move
        let score = score * (1.0 - 0.0005 * shift.abs() as f32);
        if score > best.0 {
            best = (score, shift);
        }
    }
    best.1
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
    #[test]
    fn a_reference_is_laid_over_the_mix_by_its_hits() {
        // kick (low rows) on beat 1, clap (high rows) on beat 3, a steady bed in between
        let pattern = |late: usize| {
            let mut x = vec![0.001f32; FCELLS];
            for t in 0..20 {
                for row in 0..2 {
                    x[row * FINE + (t + late) % FINE] = 1.0;
                }
                for row in 5..8 {
                    x[row * FINE + (FINE / 2 + t + late) % FINE] = 1.0;
                }
            }
            x
        };
        let mix = pattern(0);
        assert_eq!(match_shift(&pattern(0), &mix), 0);
        assert_eq!(match_shift(&pattern(13), &mix), 13);
        assert_eq!(match_shift(&pattern(FINE - 13), &mix), -13);
    }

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
    fn steps_follow_the_bar() {
        assert_eq!(step_at(0.0, 4.0), 0);
        assert_eq!(step_at(2.0, 4.0), FINE / 2);
        assert_eq!(step_at(3.999, 4.0), FINE - 1);
        assert_eq!(step_at(6.0, 4.0), FINE / 2);
        assert_eq!(step_at(-2.0, 4.0), FINE / 2);
    }

    #[test]
    fn a_row_holds_little_of_the_row_two_below() {
        // 150 Hz must read at least 30 dB down in the Sub row (27-60 Hz)
        let mut g = Grid::new(44100.0);
        let x = tone(150.0, 0.5, 44100);
        let mut last = None;
        for (i, v) in x.iter().enumerate() {
            if let Some(c) = g.push(*v, *v, i / 11025) {
                last = Some(c);
            }
        }
        let c = last.unwrap();
        assert!(to_db(c.mid[2]) - to_db(c.mid[0]) > 28.0, "{:.1} vs {:.1}", to_db(c.mid[2]), to_db(c.mid[0]));
    }

    #[test]
    fn fine_steps_gather_into_columns_and_move() {
        let mut f = vec![0.0f32; FCELLS];
        for k in 0..SUBS {
            f[3 * FINE + 24 * SUBS + k] = 1.0;
        }
        let c = coarse(&f, 0);
        assert!((c[3 * COLS + 24] - 1.0).abs() < 1e-6 && c[3 * COLS + 25] == 0.0);
        let c = coarse(&f, SUBS as i32);
        assert!((c[3 * COLS + 25] - 1.0).abs() < 1e-6 && c[3 * COLS + 24] == 0.0);
        let c = coarse(&f, -(SUBS as i32) / 2);
        assert!((c[3 * COLS + 24] - 0.5).abs() < 1e-6 && (c[3 * COLS + 23] - 0.5).abs() < 1e-6);
    }

    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (*seed >> 8) as f32 / (1u32 << 24) as f32
    }

    #[test]
    fn the_delay_of_every_bus_is_found_from_the_master() {
        let mut seed = 7u32;
        // drums: a kick on 1 and a clap on 3; growl: a chopped pattern in the mids; sub: held, ducked at the hits
        let mut d = vec![0.0f32; FCELLS];
        let mut g = vec![0.0f32; FCELLS];
        let mut s = vec![0.0f32; FCELLS];
        for t in 0..FINE {
            for (start, rows) in [(0usize, 0..4usize), (FINE / 2, 3..8usize)] {
                if t >= start && t < start + 30 {
                    let fall = (-((t - start) as f32) / 8.0).exp();
                    for row in rows {
                        d[row * FINE + t] = fall;
                    }
                }
            }
            let chop = if (t / 11) % 3 == 0 { 0.02 } else { 0.25 };
            for row in 2..7 {
                g[row * FINE + t] = chop * (0.6 + 0.4 * noise(&mut seed));
            }
            let duck = if t % (FINE / 2) < 40 { 0.01 } else { 0.3 };
            s[t] = duck;
            s[FINE + t] = 0.3 * duck;
        }
        let want = [21usize, 5, 0];
        let mut m = vec![0.0f32; FCELLS];
        for (p, l) in [(&d, want[0]), (&g, want[1]), (&s, want[2])] {
            for row in 0..BANDS {
                for t in 0..FINE {
                    m[row * FINE + (t + l) % FINE] += 0.6 * p[row * FINE + t];
                }
            }
        }
        assert_eq!(lags(&[&d, &g, &s], &m, 96), want.to_vec());
        // a bus that never played stays where it is
        let empty = vec![0.0f32; FCELLS];
        assert_eq!(lags(&[&d, &g, &s, &empty], &m, 96)[3], 0);
    }

    #[test]
    fn the_picture_is_late_by_where_the_kick_lands() {
        // a clap (mids only) on beat 3 and a kick (lows) almost a beat late: the kick decides
        let mut d = vec![0.0f32; FCELLS];
        for t in 0..30 {
            for row in 0..3 {
                d[row * FINE + 88 + t] = (-(t as f32) / 8.0).exp();
            }
            for row in 4..8 {
                d[row * FINE + 280 + t] = 2.0 * (-(t as f32) / 8.0).exp();
            }
        }
        assert_eq!(beat_offset(&d), 88);
        let mut early = vec![0.0f32; FCELLS];
        for t in 0..30 {
            early[(FINE - 6 + t) % FINE] = (-(t as f32) / 8.0).exp();
        }
        assert_eq!(beat_offset(&early), -6);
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
