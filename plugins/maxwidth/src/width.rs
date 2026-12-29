//! Turns the sides down when they are louder than a limit compared to the centre. Agreed design, 29 Dec 2026.

const DETECT_HZ: f64 = 150.0;
const POWER_MS: f64 = 30.0;
const SMOOTH_MS: f64 = 20.0;
/// The target never asks for more side cut than this (power), or for more than 4.5 dB of the sound to go. Smoothing
/// means a sudden change can pass either for a moment.
const MAX_CUT: f64 = 0.125_892_541_179_416_73; // -9 dB
const KEEP: f64 = 0.354_813_389_233_575_4; // -4.5 dB
const QUIET: f64 = 1e-10;
/// Switched off, the cut that is left fades out in at most this long. After that the samples are untouched.
const OFF_MS: f64 = 5.0;

#[derive(Default, Clone, Copy)]
struct HighPass {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl HighPass {
    fn new(fs: f64) -> Self {
        let k = (std::f64::consts::PI * DETECT_HZ / fs).tan();
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let n = 1.0 / (1.0 + k / q + k * k);
        HighPass { b: [n, -2.0 * n, n], a: [2.0 * (k * k - 1.0) * n, (1.0 - k / q + k * k) * n], z: [0.0; 2] }
    }
    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

pub struct Width {
    hp: [HighPass; 2],
    power: [f64; 2],
    gain: f64,
    power_k: f64,
    gain_k: f64,
    off_step: f64,
    fs: f64,
}

impl Width {
    pub fn new(fs: f32) -> Self {
        let fs = fs as f64;
        let k = |ms: f64| (-1000.0 / (ms * fs)).exp();
        Width { hp: [HighPass::new(fs); 2], power: [0.0; 2], gain: 1.0, power_k: k(POWER_MS), gain_k: k(SMOOTH_MS), off_step: 1000.0 / (OFF_MS * fs), fs }
    }

    pub fn reset(&mut self) {
        *self = Width::new(self.fs as f32);
    }

    /// Side gain (power) wanted for these centre and side powers.
    fn target(m: f64, s: f64, limit: f64) -> f64 {
        if s < QUIET {
            return 1.0;
        }
        (limit * m / s).max(MAX_CUT).max((KEEP * (m + s) - m) / s).min(1.0)
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], on: bool, limit_db: f32) {
        let limit = 10f64.powf(limit_db as f64 / 10.0);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (a, b) = (*l as f64, *r as f64);
            if !(a.is_finite() && b.is_finite()) {
                self.reset();
                (*l, *r) = (0.0, 0.0);
                continue;
            }
            let (mid, side) = ((a + b) * 0.5, (a - b) * 0.5);
            for (i, v) in [mid, side].into_iter().enumerate() {
                let h = self.hp[i].tick(v);
                self.power[i] = h * h + self.power_k * (self.power[i] - h * h);
            }
            let want = if on { Self::target(self.power[0], self.power[1], limit).sqrt() } else { 1.0 };
            self.gain = if on { want + self.gain_k * (self.gain - want) } else { (self.gain + self.off_step).min(1.0) };
            if self.gain > 0.999_99 {
                if want == 1.0 {
                    self.gain = 1.0;
                }
                continue; // the samples go through untouched
            }
            let d = side * (1.0 - self.gain);
            *l = (a - d) as f32;
            *r = (b + d) as f32;
        }
    }

    /// How wide the input is (side against centre, dB), or nothing when it is silent.
    pub fn width_db(&self) -> Option<f32> {
        (self.power[0] + self.power[1] > 1e-7).then(|| (10.0 * ((self.power[1] + 1e-12) / (self.power[0] + 1e-12)).log10()) as f32)
    }

    pub fn cut_db(&self) -> f32 {
        (-20.0 * self.gain.log10()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, mid: f32, side: f32) -> (Vec<f32>, Vec<f32>) {
        let mut x = 0x2545_F491u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32 - 0.5
        };
        (0..n)
            .map(|_| {
                let (m, s) = (next() * mid, next() * side);
                (m + s, m - s)
            })
            .unzip()
    }
    fn ratio(l: &[f32], r: &[f32]) -> f64 {
        let p = |g: f32| l.iter().zip(r).map(|(a, b)| ((a + g * b) as f64).powi(2)).sum::<f64>();
        10.0 * (p(-1.0) / p(1.0)).log10()
    }

    #[test]
    fn off_and_narrow_are_untouched() {
        for (on, side) in [(false, 1.0), (true, 0.1)] {
            let (l0, r0) = noise(44100, 0.5, side);
            let (mut l, mut r) = (l0.clone(), r0.clone());
            Width::new(44100.0).process(&mut l, &mut r, on, -6.0);
            assert!(l.iter().zip(&l0).chain(r.iter().zip(&r0)).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }

    #[test]
    fn wide_comes_down_to_the_limit_and_mono_stays() {
        for fs in [44100.0, 48000.0, 96000.0] {
            let (l0, r0) = noise(88200, 0.5, 0.5);
            let (mut l, mut r) = (l0.clone(), r0.clone());
            Width::new(fs).process(&mut l, &mut r, true, -6.0);
            let w = ratio(&l[44100..], &r[44100..]);
            assert!((w + 6.0).abs() < 0.5, "{w}");
            assert!(l.iter().zip(&r).zip(l0.iter().zip(&r0)).all(|((a, b), (c, d))| ((a + b) - (c + d)).abs() < 1e-6));
        }
    }

    #[test]
    fn almost_no_centre_is_not_muted() {
        let (l0, r0) = noise(88200, 0.005, 1.0);
        let (mut l, mut r) = (l0.clone(), r0.clone());
        Width::new(44100.0).process(&mut l, &mut r, true, -8.0);
        let p = |a: &[f32]| a[44100..].iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        let loss = 10.0 * (p(&l0) / p(&l)).log10();
        assert!((loss - 4.5).abs() < 0.3, "{loss}");
    }

    #[test]
    fn block_size_does_not_matter_and_bad_input_recovers() {
        let (l0, r0) = noise(20000, 0.5, 0.8);
        let run = |n: usize| {
            let (mut l, mut r) = (l0.clone(), r0.clone());
            let mut w = Width::new(44100.0);
            for (a, b) in l.chunks_mut(n).zip(r.chunks_mut(n)) {
                w.process(a, b, true, -6.0);
            }
            (l, r)
        };
        assert_eq!(run(1), run(20000));
        assert_eq!(run(64), run(333));
        let mut w = Width::new(44100.0);
        let (mut a, mut b) = ([f32::NAN], [0.5]);
        w.process(&mut a, &mut b, true, -6.0);
        assert_eq!((a[0], b[0]), (0.0, 0.0));
        let (mut l, mut r) = (l0.clone(), r0.clone());
        w.process(&mut l, &mut r, true, -6.0);
        assert!(l.iter().chain(&r).all(|v| v.is_finite()));
    }

    #[test]
    fn switching_off_lets_go_in_5_ms_without_a_jump() {
        for fs in [44100.0f32, 48000.0, 96000.0] {
            let n = fs as usize;
            let x: Vec<f32> = (0..2 * n).map(|i| (i as f32 * 1000.0 * std::f32::consts::TAU / fs).sin() * 0.5).collect();
            let (mut l, mut r) = (x.clone(), vec![0.0; 2 * n]);
            let mut w = Width::new(fs);
            w.process(&mut l[..n], &mut r[..n], true, -6.0);
            assert!(w.cut_db() > 5.0);
            w.process(&mut l[n..], &mut r[n..], false, -6.0);
            let end = n + (fs * 0.005) as usize + 2;
            assert!(l[end..].iter().zip(&x[end..]).all(|(a, b)| a.to_bits() == b.to_bits()) && r[end..].iter().all(|v| *v == 0.0));
            assert_eq!(w.cut_db(), 0.0);
            // no step between samples bigger than the tone itself makes
            let step = |v: &[f32]| v.windows(2).map(|p| (p[1] - p[0]).abs()).fold(0.0, f32::max);
            assert!(step(&l[n - 50..end + 50]) <= step(&x) * 1.05 && step(&r[n - 50..end + 50]) <= step(&x));
        }
    }
}
