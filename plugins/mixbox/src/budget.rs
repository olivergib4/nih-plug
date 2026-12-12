//! The budget side of Mix Box: what a move would buy, worked out from what the copies can measure.
//!
//! The master is a ceiling on everything added up. Whatever rides on top of a big wave only gets through
//! while the sum is under that ceiling, so the share of time the mix spends under it is what the growl's
//! top end has to live on. Every bus copy keeps, per column of the bar, how its waveform is spread over
//! level (a histogram). Buses that do not move together add up like independent draws, so the spread of
//! the sum is the histograms folded into each other, and "how much of the time is the sum under the
//! ceiling" can be read off it: for the mix as it is, and for the mix with one bus a dB up or down.
//!
//! Checked on distructo's stems against the real clip: the share of time under the ceiling comes out
//! within one point, and what a move does to the growl that is heard within about 0.2 dB.
//!
//! No plugin types in here, so it can be tested on its own.

/// The histograms run from -4 to +4 (full scale = 1) in steps of 1/16; a sample beyond lands in the last bin.
pub const NB: usize = 129;
const HALF: i32 = 64;
const PER_UNIT: f32 = 16.0;
/// The buses that are folded together: drums, growls, sub, other.
pub const BUSES: usize = 4;

#[inline]
pub fn bin(x: f32) -> usize {
    ((x * PER_UNIT).round() as i32 + HALF).clamp(0, NB as i32 - 1) as usize
}

/// Counts to shares. A bus nothing was heard from is silence: everything at zero.
pub fn shares(counts: &[u32]) -> [f32; NB] {
    let mut out = [0.0; NB];
    let total: u64 = counts.iter().map(|c| *c as u64).sum();
    if total == 0 || counts.len() != NB {
        out[HALF as usize] = 1.0;
        return out;
    }
    for i in 0..NB {
        out[i] = counts[i] as f32 / total as f32;
    }
    out
}

/// The same bus `gain_db` louder or quieter: every bin moves out or in, split between the two bins it lands between.
pub fn scaled(h: &[f32; NB], gain_db: f32) -> [f32; NB] {
    let g = 10f32.powf(gain_db / 20.0);
    let mut out = [0.0; NB];
    for i in 0..NB {
        if h[i] <= 0.0 {
            continue;
        }
        let at = ((i as i32 - HALF) as f32 * g + HALF as f32).clamp(0.0, (NB - 1) as f32);
        let lo = at.floor() as usize;
        let f = at - lo as f32;
        out[lo] += h[i] * (1.0 - f);
        if lo + 1 < NB {
            out[lo + 1] += h[i] * f;
        } else {
            out[lo] += h[i] * f;
        }
    }
    out
}

/// Two spreads folded into the spread of their sum.
pub fn fold(a: &[f32], b: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0; a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        if *x > 0.0 {
            for (j, y) in b.iter().enumerate() {
                out[i + j] += x * y;
            }
        }
    }
    out
}

/// The share of time `x + y` is under the ceiling. `x` is `folded` histograms folded together.
pub fn under(x: &[f32], folded: usize, y: &[f32; NB]) -> f32 {
    // running sum of y, so every bin of x costs one look
    let mut run = [0.0f32; NB + 1];
    for i in 0..NB {
        run[i + 1] = run[i] + y[i];
    }
    let centre = (folded as i32 + 1) * HALF;
    let edge = PER_UNIT as i32;
    let sum = |lo: i32, hi: i32| -> f32 {
        // y's bins lo..=hi
        let (lo, hi) = (lo.clamp(0, NB as i32), (hi + 1).clamp(0, NB as i32));
        if hi > lo {
            run[hi as usize] - run[lo as usize]
        } else {
            0.0
        }
    };
    let mut out = 0.0;
    for (i, p) in x.iter().enumerate() {
        if *p <= 0.0 {
            continue;
        }
        // i + j within `edge` of the centre; the two bins that sit on the ceiling itself count half
        let (lo, hi) = (centre - edge - i as i32, centre + edge - i as i32);
        out += p * (sum(lo + 1, hi - 1) + 0.5 * (sum(lo, lo) + sum(hi, hi)));
    }
    out.clamp(0.0, 1.0)
}

/// How loud a spread is (mean square, full scale = 1).
pub fn power(h: &[f32; NB]) -> f32 {
    let mut p = 0.0;
    for i in 0..NB {
        let v = (i as i32 - HALF) as f32 / PER_UNIT;
        p += h[i] * v * v;
    }
    p
}

/// What the moves are worth, for one bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Worth {
    /// Per column: the share of time the mix is at the ceiling (0..1), as the buses predict it.
    pub at_ceiling: Vec<f32>,
    /// Per column: the bus that holds the mix against the ceiling (0 drums, 1 growls, 2 sub, 3 other), or 255
    /// where it is hardly ever there.
    pub cause: Vec<u8>,
    /// The share of time at the ceiling over the columns the drums do not hold.
    pub between_hits: f32,
    /// How many dB louder the growls are heard for: the growls 1 dB up, the sub 1 dB down, the sub 1 dB up.
    pub growl_for_growl_up: f32,
    pub growl_for_sub_down: f32,
    pub growl_for_sub_up: f32,
    /// False while there is too little to go on (no growls or nothing near the ceiling).
    pub known: bool,
}

/// `h[bus][column]` = the spread of that bus in that column of the bar.
pub fn worth(h: &[Vec<[f32; NB]>; BUSES]) -> Worth {
    let cols = h[0].len();
    let mut w = Worth { at_ceiling: vec![0.0; cols], cause: vec![255; cols], between_hits: 0.0, growl_for_growl_up: 0.0, growl_for_sub_down: 0.0, growl_for_sub_up: 0.0, known: false };
    // growl heard = its power times the square of the share of time it gets through, summed over the bar
    let (mut heard, mut g_up, mut s_down, mut s_up) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut held, mut n) = (0.0f32, 0);
    for c in 0..cols {
        let (d, g, s, o) = (&h[0][c], &h[1][c], &h[2][c], &h[3][c]);
        let d_o = fold(d, o);
        let dos = fold(&d_o, s);
        let dog = fold(&d_o, g);
        let gso = fold(&fold(g, s), o);
        let u = under(&dos, 3, g);
        w.at_ceiling[c] = 1.0 - u;
        if 1.0 - u >= 0.05 {
            let gain = [under(&gso, 3, &scaled(d, -3.0)) - u, under(&dos, 3, &scaled(g, -3.0)) - u, under(&dog, 3, &scaled(s, -3.0)) - u];
            let mut best = 0;
            for k in 1..3 {
                if gain[k] > gain[best] {
                    best = k;
                }
            }
            if gain[best] > 0.0 {
                w.cause[c] = best as u8;
            }
        }
        if w.cause[c] != 0 {
            held += 1.0 - u;
            n += 1;
        }
        let pg = power(g) as f64;
        if pg > 1e-7 {
            let sq = |x: f32| (x as f64) * (x as f64);
            heard += pg * sq(u);
            g_up += pg * 10f64.powf(0.1) * sq(under(&dos, 3, &scaled(g, 1.0)));
            s_down += pg * sq(under(&dog, 3, &scaled(s, -1.0)));
            s_up += pg * sq(under(&dog, 3, &scaled(s, 1.0)));
        }
    }
    if n > 0 {
        w.between_hits = held / n as f32;
    }
    if heard > 1e-9 {
        let db = |x: f64| (10.0 * (x / heard).log10()) as f32;
        w.growl_for_growl_up = db(g_up);
        w.growl_for_sub_down = db(s_down);
        w.growl_for_sub_up = db(s_up);
        w.known = true;
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spread(samples: impl Iterator<Item = f32>) -> [f32; NB] {
        let mut c = [0u32; NB];
        for x in samples {
            c[bin(x)] += 1;
        }
        shares(&c)
    }

    fn sine(amp: f32, cycles: f32) -> impl Iterator<Item = f32> {
        (0..20000).map(move |i| amp * (2.0 * std::f32::consts::PI * cycles * i as f32 / 20000.0).sin())
    }

    #[test]
    fn silence_is_always_under_the_ceiling() {
        let z = shares(&[0u32; NB]);
        assert!((under(&fold(&fold(&z, &z), &z), 3, &z) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_sine_twice_full_scale_is_under_the_ceiling_a_third_of_the_time() {
        // |2 sin x| < 1 for a third of the cycle
        let z = shares(&[0u32; NB]);
        let s = spread(sine(2.0, 7.0));
        let u = under(&fold(&fold(&z, &z), &z), 3, &s);
        assert!((u - 1.0 / 3.0).abs() < 0.03, "{u}");
    }

    #[test]
    fn two_buses_that_do_not_move_together_fold_like_the_real_sum() {
        let (a, b) = (spread(sine(1.2, 7.0)), spread(sine(0.7, 113.0)));
        let z = shares(&[0u32; NB]);
        let predicted = under(&fold(&fold(&z, &a), &z), 3, &b);
        let real = sine(1.2, 7.0).zip(sine(0.7, 113.0)).filter(|(x, y)| (x + y).abs() < 1.0).count() as f32 / 20000.0;
        assert!((predicted - real).abs() < 0.03, "predicted {predicted}, real {real}");
    }

    #[test]
    fn scaling_keeps_everything_and_moves_the_level() {
        let a = spread(sine(1.0, 7.0));
        let up = scaled(&a, 3.0);
        assert!((up.iter().sum::<f32>() - 1.0).abs() < 1e-4);
        assert!((10.0 * (power(&up) / power(&a)).log10() - 3.0).abs() < 0.15);
    }

    #[test]
    fn a_quieter_sub_lets_more_growl_through_and_a_louder_one_less() {
        let z = shares(&[0u32; NB]);
        let h: [Vec<[f32; NB]>; BUSES] = [vec![z], vec![spread(sine(0.8, 113.0))], vec![spread(sine(0.9, 7.0))], vec![z]];
        let w = worth(&h);
        assert!(w.known);
        assert!(w.growl_for_sub_down > 0.05 && w.growl_for_sub_up < -0.05, "{w:?}");
        assert!(w.growl_for_growl_up > 0.2 && w.growl_for_growl_up < 1.0, "{w:?}");
        assert!(w.at_ceiling[0] > 0.1 && w.cause[0] != 255);
    }

    #[test]
    fn a_mix_under_the_ceiling_gives_a_growl_its_full_db() {
        let z = shares(&[0u32; NB]);
        let h: [Vec<[f32; NB]>; BUSES] = [vec![z], vec![spread(sine(0.2, 113.0))], vec![spread(sine(0.3, 7.0))], vec![z]];
        let w = worth(&h);
        assert!((w.growl_for_growl_up - 1.0).abs() < 0.05 && w.growl_for_sub_down.abs() < 0.05, "{w:?}");
        assert_eq!(w.cause[0], 255);
    }
}
