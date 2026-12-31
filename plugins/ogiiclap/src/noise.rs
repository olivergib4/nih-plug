//! The same random numbers the offline design used: PCG64 (XSL-RR 128/64) and a 256 layer ziggurat.
const MULT: u128 = 0x2360ED051FC65DA44385DF649FCCF645;
const R: f64 = 3.654_152_885_361_009;
const M52: f64 = 4_503_599_627_370_496.0;

struct Tables {
    k: [u64; 256],
    w: [f64; 256],
    f: [f64; 256],
}

impl Tables {
    fn new() -> Self {
        let pdf = |x: f64| (-0.5 * x * x).exp();
        // Area of one layer: the last box plus the tail beyond R.
        let v = 0.004_928_673_233_974_655;
        let mut t = Tables { k: [0; 256], w: [0.0; 256], f: [0.0; 256] };
        t.k[0] = (R * pdf(R) / v * M52) as u64;
        t.w[0] = v / pdf(R) / M52;
        t.f[0] = 1.0;
        t.w[255] = R / M52;
        t.f[255] = pdf(R);
        let mut x = R;
        for i in (1..255).rev() {
            let next = (-2.0 * (v / x + pdf(x)).ln()).sqrt();
            t.k[i + 1] = (next / x * M52) as u64;
            t.w[i] = next / M52;
            t.f[i] = pdf(next);
            x = next;
        }
        t.k[1] = 0;
        t
    }
}

pub struct Normal {
    state: u128,
    inc: u128,
    t: Tables,
}

impl Normal {
    pub fn new(state: u128, inc: u128) -> Self {
        Normal { state, inc, t: Tables::new() }
    }

    fn bits(&mut self) -> u64 {
        self.state = self.state.wrapping_mul(MULT).wrapping_add(self.inc);
        ((self.state >> 64) as u64 ^ self.state as u64).rotate_right((self.state >> 122) as u32)
    }

    fn unit(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / 9_007_199_254_740_992.0
    }

    pub fn next(&mut self) -> f64 {
        loop {
            let b = self.bits();
            let i = (b & 0xff) as usize;
            let b = b >> 8;
            let mag = (b >> 1) & 0x000f_ffff_ffff_ffff;
            let mut x = mag as f64 * self.t.w[i];
            if b & 1 == 1 {
                x = -x;
            }
            if mag < self.t.k[i] {
                return x;
            }
            if i == 0 {
                loop {
                    let xx = -(-self.unit()).ln_1p() / R;
                    let yy = -(-self.unit()).ln_1p();
                    if yy + yy > xx * xx {
                        return if (mag >> 8) & 1 == 1 { -(R + xx) } else { R + xx };
                    }
                }
            }
            let f = &self.t.f;
            let (a, c) = (f[i - 1], f[i]);
            if (a - c) * self.unit() + c < (-0.5 * x * x).exp() {
                return x;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_offline_generator() {
        let mut n = Normal::new(0x3be5ff200771c6fc3a240245fdc1d55c, 0xa2a76a6ea6bda4d973c9c2b9edf89877);
        for want in [1.1962558, -0.62611211, -0.20068792, -2.1649446] {
            let got = n.next();
            assert!((got - want).abs() < 1e-7, "{got} {want}");
        }
    }
}
