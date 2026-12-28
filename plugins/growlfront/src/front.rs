//! The sound of Growl Front. Three moves on the start of each growl, no latency:
//!
//! * Width: fills the sides from the centre through a short all-pass spread. The mono sum only loses 1 dB
//!   in the growl's body, nothing is added to it.
//! * Attack: brings the bright start (2.5-8 kHz) up to the level the growl's own body has. First by raising
//!   what is there (6 dB at most); where there is nothing, with the bright part of the same beat of an
//!   earlier bar, kept in memory. Nothing synthetic.
//! * Lift: turns the first part of the note up, back to normal by 320 ms.
//!
//! Timing: counted from the clap on the sidechain and the host tempo. A clap is known by its sound (far more
//! top than bottom), not by where the playhead is: a host's playhead can run early or late against the audio
//! by more than 100 ms. Each clap also shows how far off the playhead is, and with that known the playhead is
//! used wherever no clap has played for a while, such as the first beats of a drop. Until then nothing is done there. Never acts on the clap
//! beat, except that Width comes in 200 ms after the clap.

/// Biquad, transposed direct form 2.
#[derive(Clone, Copy, Default)]
pub struct Bq {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Bq {
    fn set(&mut self, b: [f64; 3], a0: f64, a: [f64; 2]) {
        self.b = [b[0] / a0, b[1] / a0, b[2] / a0];
        self.a = [a[0] / a0, a[1] / a0];
    }
    pub fn lp(f: f64, q: f64, sr: f64) -> Self {
        let (w, mut s) = (std::f64::consts::TAU * f / sr, Self::default());
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        s.set([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], 1.0 + al, [-2.0 * c, 1.0 - al]);
        s
    }
    pub fn hp(f: f64, q: f64, sr: f64) -> Self {
        let (w, mut s) = (std::f64::consts::TAU * f / sr, Self::default());
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        s.set([(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0], 1.0 + al, [-2.0 * c, 1.0 - al]);
        s
    }
    pub fn bell(f: f64, db: f64, q: f64, sr: f64) -> Self {
        let (w, mut s) = (std::f64::consts::TAU * f / sr, Self::default());
        let (c, al, g) = (w.cos(), w.sin() / (2.0 * q), 10f64.powf(db / 40.0));
        s.set([1.0 + al * g, -2.0 * c, 1.0 - al * g], 1.0 + al / g, [-2.0 * c, 1.0 - al / g]);
        s
    }
    #[inline]
    pub fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        if self.z[0].abs() < 1e-24 {
            self.z[0] = 0.0;
        }
        if self.z[1].abs() < 1e-24 {
            self.z[1] = 0.0;
        }
        y
    }
    fn clear(&mut self) {
        self.z = [0.0; 2];
    }
}

const Q2: f64 = std::f64::consts::FRAC_1_SQRT_2;
const Q4: [f64; 2] = [0.541_196_1, 1.306_563];

/// All-pass delay line.
struct Ap {
    buf: Vec<f64>,
    pos: usize,
    g: f64,
}

impl Ap {
    fn new(ms: f64, g: f64, sr: f64) -> Self {
        Ap { buf: vec![0.0; ((ms * sr / 1000.0) as usize).max(1)], pos: 0, g }
    }
    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let d = self.buf[self.pos];
        let v = x + self.g * d;
        self.buf[self.pos] = if v.abs() < 1e-24 { 0.0 } else { v };
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        d - self.g * v
    }
    fn clear(&mut self) {
        self.buf.fill(0.0);
    }
}

pub const BANDS: usize = 6;
const EDGES: [f64; BANDS - 1] = [300.0, 600.0, 1200.0, 2500.0, 5000.0];

/// Six bands that add up to the input exactly.
struct Split {
    lp: [Bq; BANDS - 1],
}

impl Split {
    fn new(sr: f64) -> Self {
        let mut lp = [Bq::default(); BANDS - 1];
        for (f, e) in lp.iter_mut().zip(EDGES) {
            *f = Bq::lp(e, Q2, sr);
        }
        Split { lp }
    }
    #[inline]
    fn run(&mut self, x: f64) -> [f64; BANDS] {
        let mut o = [0.0; BANDS];
        let mut last = 0.0;
        for k in 0..BANDS - 1 {
            let l = self.lp[k].run(x);
            o[k] = l - last;
            last = l;
        }
        o[BANDS - 1] = x - last;
        o
    }
    fn clear(&mut self) {
        self.lp.iter_mut().for_each(Bq::clear);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub on: bool,
    /// 0 to 1.
    pub width: f32,
    /// 0 to 1.
    pub attack: f32,
    /// dB.
    pub lift_db: f32,
    /// Which beats it works on: the one after the clap, then the next two (beats 4, 1 and 2 with the clap on 3).
    pub beats: [bool; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Settings { on: true, width: 1.0, attack: 1.0, lift_db: 3.0, beats: [true; 3] }
    }
}

/// Smooth 0 to 1.
#[inline]
fn ramp(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    0.5 - 0.5 * (std::f64::consts::PI * x).cos()
}

/// Straight lines through points.
fn line(t: f64, p: &[(f64, f64)]) -> f64 {
    if t <= p[0].0 {
        return p[0].1;
    }
    for w in p.windows(2) {
        if t < w[1].0 {
            return w[0].1 + (w[1].1 - w[0].1) * (t - w[0].0) / (w[1].0 - w[0].0);
        }
    }
    p[p.len() - 1].1
}

/// How far the bright start may sit over the growl's own body, dB, over the first 240 ms.
const START: [(f64, f64); 6] = [(0.0, -0.8), (20.0, 0.4), (80.0, -0.6), (130.0, -1.4), (170.0, -3.4), (240.0, -17.0)];
/// Sides against the centre at the start of a beat, dB.
const OPEN: [(f64, f64); 3] = [(0.0, -3.0), (25.0, -2.0), (60.0, -1.0)];
/// The borrowed part is taken this far into the earlier growl, where its bright part is full.
const BORROW_MS: f64 = 135.0;
/// The detector fires this long after the clap's own start.
const CLAP_LATE_MS: f64 = 2.5;
/// A sound counts as a clap when its first 25 ms have this much more power above 2 kHz than below 130 Hz (12 dB).
/// The plugin does nothing that early after a clap, so the wait costs nothing.
const CHECK_MS: f64 = 25.0;
const BRIGHTER: f64 = 16.0;
/// And when it is louder than -50 dB there.
const LOUD: f64 = 1e-5;
/// Without a new clap the count runs on for this many beats, then the playhead takes over.
const RUN_ON_BEATS: f64 = 9.0;

pub struct Front {
    sr: f64,
    bands: [Split; 4],
    long: [Ap; 4],
    short: [Ap; 3],
    pw: [[f64; 6]; BANDS],
    kw: f64,
    hx: [[Bq; 2]; 2],
    br: [[Bq; 2]; 2],
    p_br: f64,
    k6: f64,
    mid_p: f64,
    tilt: [[Bq; 2]; 2],
    flat: [[Bq; 2]; 2],
    p_flat: f64,
    lift_lp: [Bq; 2],
    /// Bright part of the last seconds, and its power.
    mem: [Vec<f32>; 2],
    mem_p: Vec<f32>,
    pos: usize,
    filled: usize,
    /// Level of the bright part inside the growl's body, as power.
    pub body: f64,
    acc: f64,
    acc_n: usize,
    /// Samples back in memory where this beat borrows from; 0 for nothing.
    borrow: usize,
    last_t: f64,
    // clap detector
    det: Bq,
    env: f64,
    env_rel: f64,
    peak: f64,
    peak_rel: f64,
    armed: bool,
    det_low: Bq,
    /// A sound being checked: samples so far, power above 2 kHz, power below 130 Hz.
    check: Option<(usize, f64, f64)>,
    /// How far the playhead is from the clap, in beats; stays known when playback stops.
    pub offset: Option<f64>,
    /// Samples since the last clap.
    since: Option<f64>,
    pub claps: u32,
    wet: f64,
    k_wet: f64,
}

impl Front {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sample_rate as f64;
        let k = |ms: f64| 1.0 - (-1000.0 / (ms * sr)).exp();
        let n = (sr * 11.0) as usize;
        Front {
            sr,
            bands: std::array::from_fn(|_| Split::new(sr)),
            long: [Ap::new(3.7, 0.6, sr), Ap::new(7.1, 0.6, sr), Ap::new(11.9, 0.6, sr), Ap::new(17.3, 0.5, sr)],
            short: [Ap::new(1.13, 0.6, sr), Ap::new(2.71, 0.6, sr), Ap::new(4.37, 0.6, sr)],
            pw: [[0.0; 6]; BANDS],
            kw: k(12.0),
            hx: [Q4.map(|q| Bq::hp(2300.0, q, sr)); 2],
            br: [[Bq::hp(2500.0, Q2, sr), Bq::lp(8000.0, Q2, sr)]; 2],
            p_br: 0.0,
            k6: k(6.0),
            mid_p: 0.0,
            tilt: [[Bq::bell(2900.0, -9.0, 1.0, sr), Bq::bell(5600.0, 3.0, 0.8, sr)]; 2],
            flat: [[Bq::hp(2500.0, Q2, sr), Bq::lp(8000.0, Q2, sr)]; 2],
            p_flat: 0.0,
            lift_lp: [Bq::lp(170.0, Q2, sr); 2],
            mem: [vec![0.0; n], vec![0.0; n]],
            mem_p: vec![0.0; n],
            pos: 0,
            filled: 0,
            body: 0.0,
            acc: 0.0,
            acc_n: 0,
            borrow: 0,
            last_t: 1e9,
            det: Bq::hp(2000.0, Q2, sr),
            env: 0.0,
            env_rel: (-1000.0 / (15.0 * sr)).exp(),
            peak: 0.0,
            peak_rel: (-1.0 / (3.0 * sr)).exp(),
            armed: true,
            det_low: Bq::lp(130.0, Q2, sr),
            check: None,
            offset: None,
            since: None,
            claps: 0,
            wet: 0.0,
            k_wet: k(5.0),
        }
    }

    pub fn reset(&mut self) {
        self.bands.iter_mut().for_each(Split::clear);
        self.long.iter_mut().chain(self.short.iter_mut()).for_each(Ap::clear);
        for f in self.hx.iter_mut().chain(&mut self.br).chain(&mut self.tilt).chain(&mut self.flat) {
            f.iter_mut().for_each(Bq::clear);
        }
        self.lift_lp.iter_mut().for_each(Bq::clear);
        self.det.clear();
        self.det_low.clear();
        self.check = None;
        self.pw = [[0.0; 6]; BANDS];
        self.mem.iter_mut().for_each(|m| m.fill(0.0));
        self.mem_p.fill(0.0);
        (self.pos, self.filled, self.borrow, self.acc_n) = (0, 0, 0, 0);
        (self.p_br, self.p_flat, self.mid_p, self.body, self.acc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        (self.env, self.peak, self.armed, self.since, self.last_t) = (0.0, 0.0, true, None, 1e9);
    }

    /// True 25 ms into a clap.
    #[inline]
    fn clap(&mut self, x: f64) -> bool {
        let h = self.det.run(x);
        let l = self.det_low.run(x);
        self.env = h.abs().max(self.env * self.env_rel);
        self.peak = (self.peak * self.peak_rel).max(self.env);
        if self.env < self.peak * 0.1 {
            self.armed = true;
        }
        let free = self.since.map_or(true, |s| s > 0.15 * self.sr);
        if self.check.is_none() && self.armed && free && self.env > 1e-3 && self.env >= self.peak * 0.25 {
            self.armed = false;
            self.check = Some((0, 0.0, 0.0));
        }
        let Some((n, hi, lo)) = self.check else { return false };
        let (n, hi, lo) = (n + 1, hi + h * h, lo + l * l);
        let full = (CHECK_MS * self.sr / 1000.0) as usize;
        self.check = if n < full { Some((n, hi, lo)) } else { None };
        n >= full && hi > lo * BRIGHTER && hi / full as f64 > LOUD
    }

    /// Picks the earlier bar to borrow from at the start of a beat: the furthest of the last four that has
    /// enough bright growl there, so the same piece is not heard twice in a row.
    fn choose(&mut self, beat: f64) {
        self.borrow = 0;
        let n = self.mem_p.len();
        let look = (0.12 * self.sr) as usize;
        for bars in (1..=4).rev() {
            let back = (bars as f64 * 4.0 * beat - BORROW_MS * self.sr / 1000.0).round();
            if back < (0.25 * self.sr) as f64 {
                continue;
            }
            let back = back as usize;
            if back + 1 >= n || back > self.filled {
                continue;
            }
            let mut s = 0.0f64;
            for i in 0..look {
                s += self.mem_p[(self.pos + n - back + i) % n] as f64;
            }
            if s / look as f64 > self.body * 0.2 {
                self.borrow = back;
                return;
            }
        }
    }

    /// `beats_from_clap`: where the playhead is, counted in beats from a clap on beat 3; used until the first clap.
    pub fn process(&mut self, ch: &mut [&mut [f32]], side: Option<[&[f32]; 2]>, len: usize, tempo: f64, beats_from_clap: Option<f64>, s: &Settings) {
        if ch.len() < 2 {
            return;
        }
        let beat = self.sr * 60.0 / tempo.clamp(40.0, 300.0);
        let per_ms = 1000.0 / self.sr;
        let lift = 10f64.powf(s.lift_db as f64 / 20.0) - 1.0;
        let (width, attack) = (s.width.clamp(0.0, 1.0) as f64, s.attack.clamp(0.0, 1.0) as f64);
        let n = self.mem_p.len();
        for i in 0..len {
            if let Some(sc) = side {
                let hit = self.clap(0.5 * (sc[0][i] + sc[1][i]) as f64);
                if hit {
                    self.claps = self.claps.wrapping_add(1);
                    let gone = (CLAP_LATE_MS + CHECK_MS) * self.sr / 1000.0;
                    self.since = Some(gone);
                    self.offset = beats_from_clap.map(|v| {
                        let a = (v + (i as f64 - gone) / beat).rem_euclid(4.0);
                        if a > 2.0 { a - 4.0 } else { a }
                    });
                } else {
                    self.since = self.since.map(|v| v + 1.0);
                }
            } else {
                self.since = None;
            }
            // where in the beat this sample is: b = 0 on the clap beat, then 1, 2, 3
            let at = match self.since {
                Some(v) if v < RUN_ON_BEATS * beat => Some(v / beat),
                _ => beats_from_clap.zip(self.offset).map(|(v, o)| (v - o + i as f64 / beat).rem_euclid(4.0)),
            };
            let (b, t) = match at {
                Some(a) => ((a.floor() as i64).rem_euclid(4) as usize, (a - a.floor()) * beat * per_ms),
                None => (4, 1e9),
            };
            let act = (1..4).contains(&b) && s.beats[b - 1];
            if t < self.last_t {
                if act {
                    self.choose(beat);
                } else {
                    self.borrow = 0;
                }
                (self.acc, self.acc_n) = (0.0, 0);
            }
            self.last_t = t;

            let (l, r) = (ch[0][i] as f64, ch[1][i] as f64);
            let (l, r) = if l.is_finite() && r.is_finite() { (l, r) } else { (0.0, 0.0) };
            let (m, sd) = (0.5 * (l + r), 0.5 * (l - r));

            // width
            let mut v = m;
            for a in self.long.iter_mut() {
                v = a.run(v);
            }
            let mut w = m;
            for a in self.short.iter_mut() {
                w = a.run(w);
            }
            let (bm, bs, bl, bh) = (self.bands[0].run(m), self.bands[1].run(sd), self.bands[2].run(v), self.bands[3].run(w));
            let win = if act {
                ramp(t / 12.0) * ramp((380.0 - t) / 45.0)
            } else if b == 0 {
                ramp((t - 200.0) / 40.0) * ramp((400.0 - t) / 45.0)
            } else {
                0.0
            };
            let open = 10f64.powf(line(t, &OPEN) / 10.0);
            let mut ds = 0.0;
            for k in 1..BANDS {
                let (mm, ss, dd) = (bm[k], bs[k], if k < 4 { bl[k] } else { bh[k] });
                let e = &mut self.pw[k];
                let kw = self.kw;
                e[0] += kw * (mm * mm - e[0]);
                e[1] += kw * (ss * mm - e[1]);
                e[2] += kw * (dd * mm - e[2]);
                let p = e[0] + 1e-10;
                // what is in the sides (and in the spread) without a lean to one speaker
                let s2 = ss - mm * e[1] / p;
                let d2 = dd - mm * e[2] / p;
                e[3] += kw * (s2 * s2 - e[3]);
                e[4] += kw * (d2 * d2 - e[4]);
                if win > 0.0 {
                    let goal = p * open;
                    let keep = if k < 4 { 0.35 } else { 0.8 };
                    let g = (keep * goal / (e[3] + 1e-10)).sqrt().min(4.0);
                    let h = ((goal - g * g * e[3]).max(0.0) / (e[4] + 1e-10)).sqrt().min(4.0);
                    ds += s2 * g + d2 * h - ss;
                }
            }
            let win = win * width;
            let mid = m + (m - bm[0]) * (0.891_250_9 - 1.0) * win;
            let sid = sd + ds * win;
            let mut y = [mid + sid, mid - sid];

            // attack
            let hx = [0, 1].map(|c| {
                let a = self.hx[c][0].run(y[c]);
                self.hx[c][1].run(a)
            });
            let mut e = 0.0;
            for c in 0..2 {
                let a = self.br[c][0].run(y[c]);
                let a = self.br[c][1].run(a);
                e += 0.5 * a * a;
            }
            self.p_br += self.k6 * (e - self.p_br);
            self.mid_p += self.k6 * (m * m - self.mid_p);
            for c in 0..2 {
                self.mem[c][self.pos] = hx[c] as f32;
            }
            self.mem_p[self.pos] = self.p_br as f32;
            let mut don = [0.0; 2];
            if self.borrow > 0 {
                let q = (self.pos + n - self.borrow) % n;
                don = [self.mem[0][q] as f64, self.mem[1][q] as f64];
            }
            let mut e = 0.0;
            for c in 0..2 {
                let a = self.tilt[c][0].run(don[c]);
                don[c] = self.tilt[c][1].run(a);
                let a = self.flat[c][0].run(don[c]);
                let a = self.flat[c][1].run(a);
                e += 0.5 * a * a;
            }
            self.p_flat += self.k6 * (e - self.p_flat);
            if act && t < 245.0 && self.body > 0.0 && attack > 0.0 {
                let goal = self.body * 10f64.powf(line(t, &START) / 10.0);
                let have = self.p_br.max(1e-9);
                let own = (goal / have).clamp(1.0, 4.0);
                // nothing is borrowed into silence: there has to be a growl playing, however quiet its start
                let there = ramp((10.0 * (self.mid_p / self.body + 1e-9).log10() + 34.0) / 6.0);
                let need = (goal - have * own).max(0.0).sqrt() * there;
                let en = ramp(t / 6.0) * ramp((245.0 - t) / 45.0) * attack;
                let fl = (self.p_flat + 1e-7).sqrt().max(0.01);
                for c in 0..2 {
                    y[c] += (hx[c] * (own.sqrt() - 1.0) + don[c] / fl * need) * en;
                }
            }
            // the level the bright part has inside the growl's body, learned from the last few growls
            if act && (110.0..340.0).contains(&t) {
                self.acc += self.p_br;
                self.acc_n += 1;
            } else if self.acc_n > 0 {
                let v = self.acc / self.acc_n as f64;
                if v > 1e-6 {
                    self.body = if self.body == 0.0 { v } else { self.body + 0.35 * (v - self.body) };
                }
                (self.acc, self.acc_n) = (0.0, 0);
            }
            self.pos = if self.pos + 1 == n { 0 } else { self.pos + 1 };
            self.filled = (self.filled + 1).min(n);

            // lift
            let g = if act { lift * ramp(t / 8.0) * ramp((320.0 - t) / 110.0) } else { 0.0 };
            for c in 0..2 {
                let low = self.lift_lp[c].run(y[c]);
                y[c] += (y[c] - low) * g;
            }
            // the switch fades over a few ms and gives back the input untouched when off
            let goal = if s.on { 1.0 } else { 0.0 };
            self.wet += self.k_wet * (goal - self.wet);
            if (self.wet - goal).abs() < 1e-5 {
                self.wet = goal;
            }
            if self.wet > 0.0 {
                ch[0][i] = (l + (y[0] - l) * self.wet) as f32;
                ch[1][i] = (r + (y[1] - r) * self.wet) as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SR: f32 = 48000.0;

    fn noise(n: usize) -> Vec<f32> {
        let mut s = 1u32;
        (0..n).map(|_| {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 8) as f32 / 8388608.0 - 1.0
        }).collect()
    }

    /// 140 BPM, a click on every fourth beat starting at `first`.
    fn clap(n: usize, beat: usize, first: usize) -> Vec<f32> {
        let mut c = vec![0.0; n];
        let nz = noise(2000);
        let mut p = first * beat;
        while p + 2000 < n {
            for i in 0..2000 {
                c[p + i] = nz[i] * (-(i as f32) / 500.0).exp();
            }
            p += 4 * beat;
        }
        c
    }

    fn run(l: &mut [f32], r: &mut [f32], c: &[f32], s: &Settings, block: usize) -> Front {
        let mut f = Front::new(SR);
        let mut a = 0;
        while a < l.len() {
            let e = (a + block).min(l.len());
            let (x, y) = (&mut l[a..e], &mut r[a..e]);
            f.process(&mut [x, y], Some([&c[a..e], &c[a..e]]), e - a, 140.0, None, s);
            a = e;
        }
        f
    }

    #[test]
    fn off_is_untouched() {
        let beat = (SR * 60.0 / 140.0) as usize;
        let n = beat * 16;
        let (mut l, mut r) = (noise(n), noise(n));
        let (l0, r0) = (l.clone(), r.clone());
        run(&mut l, &mut r, &clap(n, beat, 2), &Settings { on: false, ..Default::default() }, 256);
        assert!(l == l0 && r == r0);
    }

    #[test]
    fn counts_claps_and_block_size_does_not_matter() {
        let beat = (SR * 60.0 / 140.0) as usize;
        let n = beat * 24;
        let c = clap(n, beat, 2);
        let nz: Vec<f32> = noise(n).iter().map(|v| v * 0.2).collect();
        let (mut a, mut b, mut d, mut e) = (nz.clone(), nz.clone(), nz.clone(), nz.clone());
        let f = run(&mut a, &mut b, &c, &Settings::default(), 64);
        run(&mut d, &mut e, &c, &Settings::default(), 1000);
        assert_eq!(f.claps, 6);
        assert!(a.iter().zip(&d).all(|(x, y)| (x - y).abs() < 1e-6));
        assert!(a.iter().chain(&b).all(|v| v.is_finite() && v.abs() < 4.0));
    }

    #[test]
    fn a_kick_is_not_a_clap_and_a_late_playhead_does_not_matter() {
        let beat = (SR * 60.0 / 140.0) as usize;
        let n = beat * 16;
        let good = clap(n, beat, 2);
        let mut stray = good.clone();
        for i in 0..2000 {
            // a kick on beat 1: its click is bright, its body is far louder
            stray[i] = 0.3 * good[2 * beat + i] + 0.9 * (i as f32 * 0.0078).sin();
        }
        let go = |c: &[f32], late: f64| {
            let mut l: Vec<f32> = noise(n).iter().map(|v| v * 0.2).collect();
            let mut r = l.clone();
            let mut f = Front::new(SR);
            for a in (0..n).step_by(256) {
                let e = (a + 256).min(n);
                let at = a as f64 / (SR as f64 * 60.0 / 140.0) - 2.0 + late;
                let (x, y) = (&mut l[a..e], &mut r[a..e]);
                f.process(&mut [x, y], Some([&c[a..e], &c[a..e]]), e - a, 140.0, Some(at), &Settings::default());
            }
            (l, f.claps, f.offset.unwrap())
        };
        let ((a, ca, oa), (b, cb, _), (d, cd, od)) = (go(&good, 0.0), go(&stray, 0.0), go(&good, -0.7));
        assert_eq!((ca, cb, cd), (4, 4, 4));
        assert!(oa.abs() < 0.02 && (od + 0.7).abs() < 0.02, "{oa} {od}");
        assert!(a == b && a == d);
    }

    #[test]
    fn the_start_of_a_drop_is_done_once_the_offset_is_known() {
        let beat = (SR * 60.0 / 140.0) as usize;
        // claps on beat 3 of bars 1 and 2, then a break, then a growl alone on beat 1 of bar 7
        let n = beat * 28;
        let mut c = clap(n, beat, 2);
        c[beat * 8..].fill(0.0);
        let go = |offset: Option<f64>, c: &[f32]| {
            let mut l: Vec<f32> = noise(n).iter().map(|v| v * 0.2).collect();
            let l0 = l.clone();
            let mut r = l.clone();
            let mut f = Front::new(SR);
            f.offset = offset;
            for a in (0..n).step_by(256) {
                let e = (a + 256).min(n);
                let at = a as f64 / (SR as f64 * 60.0 / 140.0) - 2.0 - 0.7;
                let (x, y) = (&mut l[a..e], &mut r[a..e]);
                f.process(&mut [x, y], Some([&c[a..e], &c[a..e]]), e - a, 140.0, Some(at), &Settings::default());
            }
            let lift = |b: usize| {
                let w = b * beat + 1000..b * beat + 5000;
                (l[w.clone()].iter().map(|v| v * v).sum::<f32>() / l0[w].iter().map(|v| v * v).sum::<f32>()).sqrt()
            };
            (lift(24), lift(26))
        };
        let quiet = vec![0.0; n];
        let (a, b) = go(None, &c);
        assert!(a > 1.2 && (b - 1.0).abs() < 0.01, "{a} {b}");
        let (a, b) = go(Some(-0.7), &quiet);
        assert!(a > 1.2 && (b - 1.0).abs() < 0.01, "{a} {b}");
        assert!((go(None, &quiet).0 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn nothing_is_borrowed_into_silence() {
        let beat = (SR * 60.0 / 140.0) as usize;
        let n = beat * 32;
        let c = clap(n, beat, 2);
        let mut l: Vec<f32> = noise(n).iter().map(|v| v * 0.2).collect();
        l[beat * 23..].fill(0.0);
        let mut r = l.clone();
        run(&mut l, &mut r, &c, &Settings::default(), 256);
        assert!(l[beat * 23 + 6000..].iter().all(|v| v.abs() < 2e-3));
    }

    #[test]
    fn the_first_200_ms_after_the_clap_are_untouched() {
        let beat = (SR * 60.0 / 140.0) as usize;
        let n = beat * 24;
        let c = clap(n, beat, 2);
        let mut l: Vec<f32> = noise(n).iter().map(|v| v * 0.2).collect();
        let l0 = l.clone();
        let mut r = l.clone();
        run(&mut l, &mut r, &c, &Settings::default(), 256);
        let a = beat * 14 + 480;
        assert!(l[a..a + 8600].iter().zip(&l0[a..a + 8600]).all(|(x, y)| (x - y).abs() < 1e-6));
    }
}
