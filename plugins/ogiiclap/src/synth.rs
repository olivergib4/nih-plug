//! One clap from one voice. A sine falls from 13 kHz to 46 Hz without restarting (the tick and the thump are
//! the same oscillator), three noise bands go through two-way multiband dynamics, and both share one
//! saturator. Everything is calculated while the note plays; there is no audio inside the plugin.
//! With every control at its default this is the approved offline design (Codex clap 1), sample for sample.
use crate::noise::Normal;
use std::f64::consts::{PI, SQRT_2};

type Points = &'static [(f64, f64)];

const CRACK: Points = &[(0., -100.), (9.7, -85.), (10.05, 1.), (13., 1.), (16., -4.), (17.7, 1.), (23., -2.), (26., -6.), (28., -1.), (42., -4.), (63., -8.), (104., -16.), (176., -21.), (222., -24.), (262., -29.), (340., -100.)];
const CORE: Points = &[(0., -100.), (9.5, -85.), (10.55, -13.), (20., -10.), (46., -6.), (76., -6.), (111., -8.), (142., -7.), (164., -8.), (190., -9.), (236., -13.), (267., -21.), (305., -34.), (351., -100.)];
const AIR: Points = &[(0., -100.), (9.85, -85.), (10.25, -6.), (17., -9.), (22., -8.), (40., -9.), (66., -10.), (112., -14.), (155., -18.), (190., -21.), (230., -30.), (270., -41.), (340., -90.)];
const WIDTH: Points = &[(10., 0.32), (15., 0.39), (23., 0.55), (35., 0.69), (65., 0.79), (120., 0.98), (160., 0.99), (245., 0.77)];
/// How much of the hit width control applies: all of it at the slap, none by the body.
const HIT: Points = &[(0., 1.), (12., 1.), (16., 0.55), (24., 0.4), (34., 0.)];
/// Where the kick control lifts the thump, and where it holds the noise back.
const PUNCH: Points = &[(0., 0.), (10.4, 0.), (13., 1.), (24., 1.), (31., 0.45), (46., 0.45), (62., 0.)];
const ROOM: Points = &[(0., 0.), (11., 0.), (14., 1.), (45., 1.), (75., 0.25), (170., 0.25), (190., 0.)];
/// Where the dip control lowers the crash after the hit.
const DIP: Points = &[(0., 0.), (35., 0.), (60., 0.5), (100., 0.5), (120., 2.2), (145., 3.), (190., 4.), (240., 3.), (354., 3.)];
/// Where the zap control squares up the falling tone: the last stretch before the slap.
const ZAP: Points = &[(0., 0.), (3.5, 0.), (4.5, 1.), (9.8, 1.), (10.05, 0.)];
const ZAP_DRIVE: f64 = 4.;
/// Peak of the tone there at the default settings.
const ZAP_PEAK: f64 = 1.3594023886615072;
/// The snap control: the finished hit above the thump split into six bands, each with its own gain over time, so the body holds
/// for about 120 ms and then lets go, highs first. Band edges in Hz, times in ms, gains in dB.
const SNAP_HZ: [f64; 6] = [170., 700., 1100., 1700., 3000., 6000.];
const SNAP_MS: [f64; 13] = [0., 10.3, 12.75, 20., 32.5, 50., 70., 90., 110., 130., 155., 195., 260.];
const SNAP_DB: [[f64; 11]; 6] = [
    [3., 3., 3., 3., -2.912, -4.688, -11.133, -5.318, -4.082, -4.275, 3.],
    [7., 7., 7., 7., 7., 6.277, 1.682, -11.19, -23.531, -16.097, -14.253],
    [1.159, 7., 7., 7., 4.779, 0.425, -1.426, -12.152, -21.053, -26., -9.581],
    [-18.28, -8.028, 0.711, -5.478, 7., 7., 7., -0.874, -8.705, -13.696, -9.315],
    [-2.202, -2.309, -0.078, 1.921, -3.122, -6.842, -10.652, -11.391, -20.608, -24.713, 1.285],
    [7., -0.536, 5.871, 1.639, -0.879, -11.873, -15.584, -16.131, -26., -26., -0.91],
];
/// Silence around the hit while it is filtered, so the filters can ring out.
const SNAP_PAD_MS: f64 = 46.;
const THUMP_UP_DB: f64 = 2.;
const NOISE_BACK_DB: f64 = 3.;
const RIDE: Points = &[(0., 20.5), (12., 20.5), (17., 18.3), (24., 16.8), (35., 15.7), (65., 14.8), (100., 14.4), (128., 14.2), (160., 14.5), (191., 15.2), (230., 13.7), (260., 12.4), (290., 7.), (336., -18.), (350., -100.)];
const HZ: Points = &[(0., 13400.), (0.45, 12800.), (1.2, 6150.), (2.4, 2900.), (3.45, 1390.), (4.8, 730.), (7., 505.), (9.9, 362.), (12.5, 235.), (19., 159.), (31., 94.), (48., 54.), (70., 48.), (145., 46.)];
const SINE: Points = &[(0., 15.), (2., 13.5), (7., 11.), (10., 9.), (10.7, -4.), (15., -3.), (21., 2.4), (27., -0.2), (38., -1.), (55., 1.1), (70., 3.1), (100., 4.3), (116., 3.4), (136., -3.5), (159., -10.), (175., -26.), (186., -100.)];
const GATE: Points = &[(0., 1.), (306., 1.), (354., 0.)];
/// Seed state, stream, high-pass, low-pass.
const LAYERS: [(u128, u128, f64, f64); 3] = [
    (0x3be5ff200771c6fc3a240245fdc1d55c, 0xa2a76a6ea6bda4d973c9c2b9edf89877, 1870., 3180.),
    (0x8bd2947e4166f22918ae0db74247c0a6, 0x7020072fea982faab30cd149a020ccb9, 720., 1770.),
    (0x9edddff3082b1ce23f16e8001b58dedb, 0xab07b862b24e66006bf81d7f89234689, 2820., 11800.),
];
/// Hz, Q, dB.
const BELLS: [(f64, f64, f64); 5] = [(580., 1.25, -3.), (1090., 1.8, 1.5), (2460., 2.35, 3.6), (4110., 1.35, -3.8), (9610., 0.75, 2.3)];
/// Below, above, up ratio, down ratio, attack ms, release ms, makeup dB.
const DYNAMICS: [[f64; 7]; 3] = [[-24., -15., 2.0, 3.0, 3., 22., 0.], [-16., -11., 3.1, 4.5, 1.4, 18., 1.], [-19., -15., 3.0, 3.5, 0.65, 14., 2.1]];
/// The tail control only stretches what comes after this.
const TAIL_FROM_MS: f64 = 40.;
pub const TAIL_MAX: f64 = 1.3;

fn db(x: f64) -> f64 {
    10f64.powf(x / 20.)
}

fn at(p: Points, t: f64) -> f64 {
    if t <= p[0].0 {
        return p[0].1;
    }
    for w in p.windows(2) {
        let ((a, x), (b, y)) = (w[0], w[1]);
        if t <= b {
            return x + (y - x) * (t - a) / (b - a);
        }
    }
    p[p.len() - 1].1
}

fn at_log(p: Points, t: f64) -> f64 {
    if t <= p[0].0 {
        return p[0].1;
    }
    for w in p.windows(2) {
        let ((a, x), (b, y)) = (w[0], w[1]);
        if t <= b {
            return (x.ln() + (y.ln() - x.ln()) * (t - a) / (b - a)).exp();
        }
    }
    p[p.len() - 1].1
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Biquad {
    fn pass(hz: f64, q: f64, sr: f64, high: bool) -> Self {
        let k = (PI * hz / sr).tan();
        let n = 1. / (1. + k / q + k * k);
        let b = if high { [n, -2. * n, n] } else { [k * k * n, 2. * k * k * n, k * k * n] };
        Biquad { b, a: [2. * (k * k - 1.) * n, (1. - k / q + k * k) * n], z: [[0.; 2]; 2] }
    }

    fn first(hz: f64, sr: f64, high: bool) -> Self {
        let k = (PI * hz / sr).tan();
        let n = 1. / (1. + k);
        let b = if high { [n, -n, 0.] } else { [k * n, k * n, 0.] };
        Biquad { b, a: [(k - 1.) * n, 0.], z: [[0.; 2]; 2] }
    }

    fn bell(hz: f64, q: f64, gain: f64, sr: f64) -> Self {
        let a = 10f64.powf(gain / 40.);
        let w = 2. * PI * hz / sr;
        let h = w.sin() / (2. * q);
        let n = 1. / (1. + h / a);
        let c = -2. * w.cos() * n;
        Biquad { b: [(1. + h * a) * n, c, (1. - h * a) * n], a: [c, (1. - h / a) * n], z: [[0.; 2]; 2] }
    }

    fn run(&mut self, x: [f64; 2]) -> [f64; 2] {
        let mut y = [0.; 2];
        for c in 0..2 {
            let z = &mut self.z[c];
            y[c] = self.b[0] * x[c] + z[0];
            z[0] = self.b[1] * x[c] - self.a[0] * y[c] + z[1];
            z[1] = self.b[2] * x[c] - self.a[1] * y[c];
        }
        y
    }

    fn clear(&mut self) {
        self.z = [[0.; 2]; 2];
    }
}

/// The controls, read once when a note starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    /// Gains on the falling part of the sine, the low part of it, and the noise above 3.35 kHz.
    pub tick_db: f64,
    pub thump_db: f64,
    pub highs_db: f64,
    /// 1 is the design.
    pub ott: f64,
    pub tail: f64,
    pub width: f64,
    /// Width of the first moment of the slap only, on top of `width`.
    pub hit_width: f64,
    /// How far the noise steps back after the first moment of the slap while the thump comes up.
    /// 0 is the original design, 1 is the balance Ollie picked.
    pub kick: f64,
    /// How far the crash falls away after the hit, 1 is the shape from the listening tests.
    pub dip: f64,
    /// How square the end of the falling tone is, 0 to 1.
    pub zap: f64,
    /// How far the crash follows the snap shape, 1 is the one from the listening tests.
    pub snap: f64,
}

impl Default for Controls {
    fn default() -> Self {
        Controls { tick_db: 0., thump_db: 0., highs_db: 0., ott: 1., tail: 1., width: 1., hit_width: 1., kick: 0., dip: 0., zap: 0., snap: 0. }
    }
}

pub struct Synth {
    sr: f64,
    /// Filtered noise at unit RMS, made once from the seeds when the sample rate is known.
    noise: [Vec<[f64; 2]>; 3],
    air_lp: Biquad,
    // Four sections per LR4 split half: low split, high split, then the upper split on each branch.
    lo: [Biquad; 2],
    hi: [Biquad; 2],
    lo_lo: [Biquad; 2],
    lo_hi: [Biquad; 2],
    hi_lo: [Biquad; 2],
    hi_hi: [Biquad; 2],
    power: [f64; 3],
    rate: [[f64; 2]; 3],
    bells: [Biquad; 5],
    /// The finished hit when snap is on, the controls it belongs to, and working space.
    shaped: Vec<[f64; 2]>,
    shaped_len: usize,
    shaped_for: Option<Controls>,
    work: [Vec<[f64; 2]>; 3],
    phase: f64,
    c: Controls,
    n: usize,
    playing: bool,
}

fn snap_at(band: &[f64; 11], ms: f64) -> f64 {
    let point = |k: usize| if k < 2 { 0. } else { band[k - 2] };
    let i = SNAP_MS.iter().rposition(|&t| t <= ms).unwrap_or(0);
    if i + 1 == SNAP_MS.len() {
        return point(i);
    }
    point(i) + (point(i + 1) - point(i)) * (ms - SNAP_MS[i]) / (SNAP_MS[i + 1] - SNAP_MS[i])
}

fn two(f: &mut [Biquad; 2], x: [f64; 2]) -> [f64; 2] {
    let y = f[0].run(x);
    f[1].run(y)
}

impl Synth {
    pub fn new(sr: f64) -> Self {
        let design = (0.390 * sr).round() as usize;
        let longest = ((TAIL_FROM_MS + (354. - TAIL_FROM_MS) * TAIL_MAX) * sr / 1000.).ceil() as usize + 2;
        let noise = LAYERS.map(|(state, inc, low, high)| {
            let mut rng = Normal::new(state, inc);
            let mut f = [
                Biquad::pass(low, 1., sr, true),
                Biquad::first(low, sr, true),
                Biquad::pass(high, 1., sr, false),
                Biquad::first(high, sr, false),
            ];
            let mut v: Vec<[f64; 2]> = (0..longest.max(design))
                .map(|_| {
                    let l = rng.next();
                    let r = rng.next();
                    f.iter_mut().fold([l, r], |x, s| s.run(x))
                })
                .collect();
            let mean = v[..design].iter().map(|x| x[0] * x[0] + x[1] * x[1]).sum::<f64>() / (2 * design) as f64;
            let g = 1. / mean.sqrt();
            v.iter_mut().for_each(|x| *x = [x[0] * g, x[1] * g]);
            v
        });
        let q = 1. / SQRT_2;
        let half = |hz: f64, high: bool| [Biquad::pass(hz, q, sr, high); 2];
        Synth {
            sr,
            noise,
            air_lp: Biquad::first(6800., sr, false),
            lo: half(720., false),
            hi: half(720., true),
            lo_lo: half(3350., false),
            lo_hi: half(3350., true),
            hi_lo: half(3350., false),
            hi_hi: half(3350., true),
            power: [0.; 3],
            rate: DYNAMICS.map(|d| [d[4], d[5]].map(|ms| 1. - (-1000. / (sr * ms)).exp())),
            bells: BELLS.map(|(hz, q, g)| Biquad::bell(hz, q, g, sr)),
            shaped: vec![[0.; 2]; longest],
            shaped_len: 0,
            shaped_for: None,
            work: std::array::from_fn(|_| vec![[0.; 2]; longest + 2 * (SNAP_PAD_MS * sr / 1000.) as usize + 2]),
            phase: 0.,
            c: Controls::default(),
            n: 0,
            playing: false,
        }
    }

    /// Every note starts from the same state, so every hit is identical.
    pub fn start(&mut self, c: Controls) {
        self.stop();
        self.prepare(c);
        self.c = c;
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.n = 0;
        self.phase = 0.;
        self.power = [0.; 3];
        self.air_lp.clear();
        for f in [&mut self.lo, &mut self.hi, &mut self.lo_lo, &mut self.lo_hi, &mut self.hi_lo, &mut self.hi_hi] {
            f.iter_mut().for_each(Biquad::clear);
        }
        self.bells.iter_mut().for_each(Biquad::clear);
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Works out the shaped hit when the controls have changed. Does not allocate. Call it at the start of
    /// a block, so it is ready before the note.
    pub fn prepare(&mut self, c: Controls) {
        if c.snap == 0. || self.shaped_for == Some(c) || self.playing {
            return;
        }
        self.c = c;
        self.playing = true;
        let mut len = 0;
        while self.playing && len < self.shaped.len() {
            self.shaped[len] = self.raw();
            len += 1;
        }
        self.stop();
        let pad = (SNAP_PAD_MS * self.sr / 1000.) as usize;
        let total = len + 2 * pad;
        let first = (10.3 * self.sr / 1000.) as usize;
        let [input, below, upto] = &mut self.work;
        input[..total].fill([0.; 2]);
        input[pad..pad + len].copy_from_slice(&self.shaped[..len]);
        for b in 0..7 {
            upto[..total].copy_from_slice(&input[..total]);
            if b < 6 {
                let mut f = [Biquad::first(SNAP_HZ[b], self.sr, false), Biquad::pass(SNAP_HZ[b], 1., self.sr, false)];
                // Forwards and backwards, so the bands stay in time with each other.
                upto[..total].iter_mut().for_each(|x| *x = f.iter_mut().fold(*x, |v, s| s.run(v)));
                f.iter_mut().for_each(Biquad::clear);
                upto[..total].iter_mut().rev().for_each(|x| *x = f.iter_mut().fold(*x, |v, s| s.run(v)));
            }
            for n in first..len {
                let ms = n as f64 * 1000. / self.sr;
                // The lowest band is the thump and stays as it is.
                let g = if b == 0 { 0. } else { db(c.snap * snap_at(&SNAP_DB[b - 1], ms)) - 1. };
                for ch in 0..2 {
                    let under = if b == 0 { 0. } else { below[pad + n][ch] };
                    self.shaped[n][ch] += (upto[pad + n][ch] - under) * g;
                }
            }
            std::mem::swap(below, upto);
        }
        self.shaped_len = len;
        self.shaped_for = Some(c);
    }

    pub fn next(&mut self) -> [f64; 2] {
        if self.c.snap == 0. {
            return self.raw();
        }
        if !self.playing || self.n >= self.shaped_len {
            self.stop();
            return [0.; 2];
        }
        self.n += 1;
        self.shaped[self.n - 1]
    }

    fn raw(&mut self) -> [f64; 2] {
        if !self.playing {
            return [0.; 2];
        }
        let real = self.n as f64 * 1000. / self.sr;
        // Envelope time. Only the part after the hit is stretched.
        let t = if real > TAIL_FROM_MS { TAIL_FROM_MS + (real - TAIL_FROM_MS) / self.c.tail } else { real };
        let gate = at(GATE, t);
        if gate <= 0. || self.n >= self.noise[0].len() {
            self.stop();
            return [0.; 2];
        }

        let [crack, core, air] = [&self.noise[0], &self.noise[1], &self.noise[2]].map(|v| v[self.n]);
        let (g_crack, g_core, g_air) = (db(at(CRACK, t)), db(at(CORE, t)), db(at(AIR, t)));
        let air = self.air_lp.run([air[0] * g_air, air[1] * g_air]);
        let x = [0, 1].map(|c| crack[c] * g_crack + core[c] * g_core + air[c]);
        let mid = 0.5 * (x[0] + x[1]);
        let front = at(HIT, real);
        let w = at(WIDTH, t) * self.c.width * (1. + (self.c.hit_width - 1.) * front);
        let x = x.map(|v| (mid + (v - mid) * w) * 0.36);

        let lo = two(&mut self.lo, x);
        let hi = two(&mut self.hi, x);
        let (a, b) = (two(&mut self.lo_lo, lo), two(&mut self.lo_hi, lo));
        let bands = [[a[0] + b[0], a[1] + b[1]], two(&mut self.hi_lo, hi), two(&mut self.hi_hi, hi)];
        let mut slap = [0.; 2];
        for (i, y) in bands.iter().enumerate() {
            let [below, above, up, down, _, _, makeup] = DYNAMICS[i];
            let p = 0.5 * (y[0] * y[0] + y[1] * y[1]);
            let e = &mut self.power[i];
            *e += self.rate[i][usize::from(p <= *e)] * (p - *e);
            let level = 10. * (*e + 1e-14).log10();
            let gain = 13f64.min((below - level).max(0.) * (1. - 1. / up)) - (level - above).max(0.) * (1. - 1. / down);
            let highs = if i == 2 { self.c.highs_db } else { 0. };
            let g = db(self.c.ott * gain + makeup + highs);
            slap[0] += y[0] * g;
            slap[1] += y[1] * g;
        }
        let slap = self.bells.iter_mut().fold(slap, |x, f| f.run(x));
        let ride = db(at(RIDE, t));

        let mix = ((real - 10.2) / 5.8).clamp(0., 1.);
        let sine_gain = db(self.c.tick_db) * (1. - mix) + db(self.c.thump_db) * mix;
        let sine = (2. * PI * self.phase).sin() * db(at(SINE, t) + THUMP_UP_DB * self.c.kick * at(PUNCH, real)) * sine_gain;
        let ride = ride * db(-NOISE_BACK_DB * self.c.kick * at(ROOM, real) - self.c.dip * at(DIP, t));
        // The pitch keeps its own time, the tail control does not bend it.
        self.phase = (self.phase + at_log(HZ, real) / self.sr).fract();
        self.n += 1;
        let sharp = self.c.zap * at(ZAP, real);
        [0, 1].map(|c| {
            let y = 1.36 * ((slap[c] * ride + sine) / 1.05).tanh() * gate;
            let square = (y / ZAP_PEAK * ZAP_DRIVE).tanh() / ZAP_DRIVE.tanh() * ZAP_PEAK.max(1.);
            y + (square - y) * sharp
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(sr: f64, c: Controls) -> Vec<[f64; 2]> {
        let mut s = Synth::new(sr);
        s.start(c);
        std::iter::from_fn(|| s.playing().then(|| s.next())).collect()
    }

    fn db_of(v: &[[f64; 2]]) -> f64 {
        10. * (v.iter().map(|x| x[0] * x[0] + x[1] * x[1]).sum::<f64>() / v.len() as f64).log10()
    }

    #[test]
    fn every_hit_is_the_same_even_when_cut_off() {
        let mut s = Synth::new(44100.);
        s.start(Controls::default());
        let a: Vec<_> = (0..9000).map(|_| s.next()).collect();
        s.start(Controls::default());
        let b: Vec<_> = (0..9000).map(|_| s.next()).collect();
        assert_eq!(a, b);
    }

    #[test]
    fn it_ends_and_stays_finite_at_every_setting() {
        for sr in [44100., 48000., 96000., 192000.] {
            for tail in [0.4, 1., TAIL_MAX] {
                let v = hit(sr, Controls { tick_db: 6., thump_db: 6., highs_db: 6., ott: 1.5, tail, width: 1.3, hit_width: 1.3, kick: 2., dip: 2., zap: 1., snap: 0. });
                assert!(v.iter().flatten().all(|x| x.is_finite() && x.abs() <= 1.3601));
                let ms = v.len() as f64 * 1000. / sr;
                assert!((ms - (40. + 314. * tail)).abs() < 2., "{ms}");
            }
        }
    }

    #[test]
    fn other_sample_rates_sound_the_same_level() {
        let part = |sr: f64, a: f64, b: f64| {
            let v = hit(sr, Controls::default());
            db_of(&v[(a * sr) as usize..(b * sr) as usize])
        };
        for (a, b) in [(0., 0.01), (0.01, 0.1), (0.1, 0.2), (0.2, 0.3)] {
            let d = part(48000., a, b) - part(44100., a, b);
            assert!(d.abs() < 1., "{a} {d}");
        }
    }

    #[test]
    fn hit_width_only_changes_the_front() {
        let a = hit(44100., Controls::default());
        let b = hit(44100., Controls { hit_width: 0.5, ..Default::default() });
        let side = |v: &[[f64; 2]], from: usize, to: usize| 10. * (v[from..to].iter().map(|x| (x[0] - x[1]).powi(2)).sum::<f64>()).log10();
        assert!(side(&b, 450, 700) < side(&a, 450, 700) - 2.);
        // The dynamics take a moment to forget, then it is the same clap.
        assert!((side(&b, 4000, 8000) - side(&a, 4000, 8000)).abs() < 0.2);
    }

    #[test]
    fn kick_leaves_the_tick_and_the_end_alone() {
        let a = hit(44100., Controls::default());
        let b = hit(44100., Controls { kick: 1., ..Default::default() });
        assert_eq!(a[..450], b[..450]);
        assert_eq!(a[8400..], b[8400..]);
        assert!(a[500..8000] != b[500..8000]);
    }

    #[test]
    fn zap_only_changes_the_end_of_the_tone() {
        let a = hit(44100., Controls::default());
        let b = hit(44100., Controls { zap: 1., ..Default::default() });
        assert_eq!(a[..150], b[..150]);
        assert_eq!(a[450..], b[450..]);
        assert!(a[200..400] != b[200..400]);
    }

    #[test]
    fn dip_leaves_the_hit_alone() {
        let a = hit(44100., Controls::default());
        let b = hit(44100., Controls { dip: 1., ..Default::default() });
        assert_eq!(a[..1540], b[..1540]);
        assert!(a[3000..] != b[3000..]);
    }

    #[test]
    fn snap_ends_and_stays_finite_at_every_rate() {
        for sr in [44100., 48000., 96000., 192000.] {
            for tail in [0.4, 1., TAIL_MAX] {
                let mut s = Synth::new(sr);
                let t = std::time::Instant::now();
                s.prepare(Controls { tail, kick: 2., zap: 1., snap: 1.5, ..Default::default() });
                let took = t.elapsed();
                s.start(Controls { tail, kick: 2., zap: 1., snap: 1.5, ..Default::default() });
                let mut n = 0;
                while s.playing() {
                    let x = s.next();
                    assert!(x.iter().all(|x| x.is_finite() && x.abs() < 6.));
                    n += 1;
                }
                let ms = n as f64 * 1000. / sr;
                assert!((ms - (40. + 314. * tail)).abs() < 2., "{ms}");
                println!("{sr} tail {tail}: prepared in {took:?}");
            }
        }
    }

    #[test]
    fn snap_keeps_the_zap_and_repeats_exactly() {
        let c = Controls { kick: 1., zap: 1., hit_width: 0.8, snap: 1., ..Default::default() };
        let plain = hit(44100., Controls { snap: 0., ..c });
        let mut s = Synth::new(44100.);
        let mut play = |s: &mut Synth, c| {
            s.start(c);
            let mut v = vec![];
            while s.playing() {
                v.push(s.next());
            }
            v
        };
        let a = play(&mut s, c);
        let other = play(&mut s, Controls { kick: 0.5, ..c });
        let b = play(&mut s, c);
        assert_eq!(a, b);
        assert!(a != other);
        assert_eq!(a[..450], plain[..450]);
        assert!(a.iter().flatten().all(|x| x.is_finite()));
    }

    #[test]
    fn width_zero_is_mono() {
        assert!(hit(44100., Controls { width: 0., ..Default::default() }).iter().all(|x| (x[0] - x[1]).abs() < 1e-9));
    }
}
