//! Finds the peaks that sit between samples and go over a ceiling, and subtracts a tiny band-limited pulse
//! from each one. Anything that stays under the ceiling passes through bit for bit, just delayed.
//! A pulse disturbs its neighbours a little, so the same thing is done several times in a row.

/// Kernel reach in samples, each way.
const H: usize = 16;
/// Points checked per sample.
const OS: usize = 8;
const PASSES: usize = 8;
const RING: usize = 64;
const PASS_DELAY: usize = 2 * H + 1;
/// After a pass trims something, the next one looks for this many samples. Long enough for every sample the
/// pulse touched to travel through the next pass's window; anywhere else it has nothing to find.
const LOOK: usize = 4 * H + PASS_DELAY;
/// Delay of the whole thing, in samples.
pub const LATENCY: usize = PASSES * PASS_DELAY;

type Table = [[f32; 2 * H]; OS];

fn bessel0(x: f64) -> f64 {
    let (mut s, mut t) = (1.0, 1.0);
    for k in 1..40 {
        t *= (x / (2.0 * k as f64)).powi(2);
        s += t;
    }
    s
}

/// Windowed sinc. Row k holds the weights for a point k/OS after sample c, for samples c-H+1 ..= c+H.
fn table() -> Table {
    let mut t = [[0.0; 2 * H]; OS];
    for (k, row) in t.iter_mut().enumerate() {
        for (i, v) in row.iter_mut().enumerate() {
            let d = (i as f64 - (H as f64 - 1.0)) - k as f64 / OS as f64;
            let sinc = if d.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * d).sin() / (std::f64::consts::PI * d) };
            let w = (1.0 - (d / H as f64).powi(2)).max(0.0).sqrt();
            *v = (sinc * bessel0(5.0 * w) / bessel0(5.0)) as f32;
        }
    }
    t
}

/// Sum of products in eight lanes, so the compiler can use wide instructions.
fn dot(a: &[f32; 2 * H], b: &[f32; 2 * H]) -> f32 {
    let mut s = [0.0f32; 8];
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            s[i] += x[i] * y[i];
        }
    }
    s.iter().sum()
}

#[derive(Clone, Copy)]
struct Run {
    /// Highest point so far, signed. 0 = no run.
    top: f32,
    k: usize,
    /// How many samples ago the point was.
    age: usize,
    len: usize,
}
const NO_RUN: Run = Run { top: 0.0, k: 0, age: 0, len: 0 };

struct Pass {
    /// Every sample is stored twice, RING apart, so any window can be read in one piece.
    buf: [f32; 2 * RING],
    n: usize,
    run: Run,
    /// Samples left to look at. The first pass always looks.
    look: usize,
    trimmed: bool,
}

impl Pass {
    fn new() -> Self {
        Pass { buf: [0.0; 2 * RING], n: 0, run: NO_RUN, look: 0, trimmed: false }
    }

    /// Takes the next sample, gives back the one from PASS_DELAY ago and the highest point just seen.
    fn step(&mut self, x: f32, ceiling: f32, t: &Table) -> (f32, f32) {
        self.n = (self.n + 1) % RING;
        self.buf[self.n] = x;
        self.buf[self.n + RING] = x;
        self.trimmed = false;
        if self.look == 0 {
            self.run = NO_RUN;
            return (self.buf[(self.n + RING - PASS_DELAY) % RING], 0.0);
        }
        self.look -= 1;
        // first sample of the window, c-H+1 with c = n-H
        let first = self.n + RING + 1 - 2 * H;
        let mut win = [0.0f32; 2 * H];
        win.copy_from_slice(&self.buf[first..first + 2 * H]);
        let mut high = 0.0f32;
        self.run.age += 1;
        for (k, row) in t.iter().enumerate() {
            let u = dot(row, &win);
            high = high.max(u.abs());
            let over = u.abs() > ceiling;
            if self.run.top != 0.0 && (!over || u.signum() != self.run.top.signum() || self.run.len >= OS) {
                self.cancel(ceiling, t);
                win.copy_from_slice(&self.buf[first..first + 2 * H]);
            }
            if over {
                self.run.len += 1;
                if u.abs() > self.run.top.abs() {
                    self.run = Run { top: u, k, age: 0, len: self.run.len };
                }
            }
        }
        (self.buf[(self.n + RING - PASS_DELAY) % RING], high)
    }

    fn cancel(&mut self, ceiling: f32, t: &Table) {
        let Run { top, k, age, .. } = self.run;
        self.run = NO_RUN;
        self.trimmed = true;
        let amount = top - ceiling * top.signum();
        let first = self.n + RING + 1 - 2 * H - age;
        for (i, w) in t[k].iter().enumerate() {
            let j = (first + i) % RING;
            let s = self.buf[j];
            // never lift a sample over full scale, unless it already was
            let m = s.abs().max(1.0);
            let v = (s - amount * w).clamp(-m, m);
            self.buf[j] = v;
            self.buf[j + RING] = v;
        }
    }
}

struct Channel {
    passes: Vec<Pass>,
    meter: Pass,
}

pub struct TruePeak {
    table: Table,
    ch: [Channel; 2],
    /// Highest points in and out since the last take_peaks().
    peak_in: f32,
    peak_out: f32,
}

impl Default for TruePeak {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeak {
    pub fn new() -> Self {
        let ch = || Channel { passes: (0..PASSES).map(|_| Pass::new()).collect(), meter: Pass::new() };
        TruePeak { table: table(), ch: [ch(), ch()], peak_in: 0.0, peak_out: 0.0 }
    }

    pub fn reset(&mut self) {
        for c in &mut self.ch {
            c.passes.iter_mut().for_each(|p| *p = Pass::new());
            c.meter = Pass::new();
        }
        self.peak_in = 0.0;
        self.peak_out = 0.0;
    }

    pub fn take_peaks(&mut self) -> (f32, f32) {
        let p = (self.peak_in, self.peak_out);
        self.peak_in = 0.0;
        self.peak_out = 0.0;
        p
    }

    /// Ceiling in linear gain. Off still delays, so switching does not move the audio.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], on: bool, ceiling: f32) {
        let c = if on { ceiling.max(1e-3) } else { f32::INFINITY };
        for (ch, x) in self.ch.iter_mut().zip([l, r]) {
            for s in x.iter_mut() {
                let mut v = if s.is_finite() { *s } else { 0.0 };
                let mut trimmed = true;
                for (i, p) in ch.passes.iter_mut().enumerate() {
                    if trimmed {
                        p.look = LOOK;
                    }
                    let (y, high) = p.step(v, c, &self.table);
                    if i == 0 {
                        self.peak_in = self.peak_in.max(high);
                    }
                    v = y;
                    trimmed = p.trimmed;
                }
                ch.meter.look = 1;
                self.peak_out = self.peak_out.max(ch.meter.step(v, f32::INFINITY, &self.table).1);
                *s = v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, drive: f32) -> Vec<f32> {
        let mut s = 1u32;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                ((s as f32 / u32::MAX as f32 * 2.0 - 1.0) * drive).clamp(-1.0, 1.0)
            })
            .collect()
    }
    fn run(x: &[f32], on: bool, c: f32, block: usize) -> (Vec<f32>, (f32, f32)) {
        let (mut l, mut r) = (x.to_vec(), x.to_vec());
        let mut t = TruePeak::new();
        for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
            t.process(a, b, on, c);
        }
        assert_eq!(l, r);
        (l, t.take_peaks())
    }

    #[test]
    fn off_and_quiet_are_only_delayed() {
        for (on, drive) in [(false, 20.0), (true, 0.2)] {
            let x = noise(20000, drive);
            let (y, _) = run(&x, on, 1.41, 512);
            assert!(y[..LATENCY].iter().all(|v| *v == 0.0));
            assert!(y[LATENCY..].iter().zip(&x).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }

    #[test]
    fn hard_clipped_noise_comes_down_to_the_ceiling() {
        let x = noise(44100, 20.0);
        let (y, (pin, pout)) = run(&x, true, 1.4125, 512);
        assert!(pin > 1.8, "{pin}");
        assert!(20.0 * (pout / 1.4125).log10() < 0.5, "{pout}");
        assert!(y.iter().all(|v| v.abs() <= 1.0));
    }

    #[test]
    fn block_size_does_not_matter_and_bad_input_recovers() {
        let mut x = noise(9000, 20.0);
        assert_eq!(run(&x, true, 1.41, 1).0, run(&x, true, 1.41, 9000).0);
        x[100] = f32::NAN;
        x[200] = f32::INFINITY;
        x[300] = 1e30;
        assert!(run(&x, true, 1.41, 64).0.iter().all(|v| v.is_finite()));
    }
}
