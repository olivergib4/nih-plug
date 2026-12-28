//! render <in.f32> <clap.f32> <out.f32> <rate> <tempo> <width> <attack> <lift>: interleaved stereo 32-bit float.
use growlfront::front::{Front, Settings};
use std::io::{Read, Write};
fn load(p: &str) -> [Vec<f32>; 2] {
    let mut b = Vec::new();
    std::fs::File::open(p).unwrap().read_to_end(&mut b).unwrap();
    let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    [v.iter().step_by(2).copied().collect(), v.iter().skip(1).step_by(2).copied().collect()]
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n = |i: usize| a[i].parse::<f32>().unwrap();
    let ([mut l, mut r], c) = (load(&a[1]), load(&a[2]));
    let s = Settings { on: true, width: n(6), attack: n(7), lift_db: n(8), beats: [true; 3] };
    let mut f = Front::new(n(4));
    let start = std::time::Instant::now();
    let beat = n(4) as f64 * 60.0 / n(5) as f64;
    let mut p = 0;
    while p < l.len() {
        let e = (p + 512).min(l.len());
        let (x, y) = (&mut l[p..e], &mut r[p..e]);
        f.process(&mut [x, y], Some([&c[0][p..e], &c[1][p..e]]), e - p, n(5) as f64, Some(p as f64 / beat - 2.0), &s);
        p = e;
    }
    eprintln!("claps {} body {:.1} dB, {:.1}x real time", f.claps, 10.0 * f.body.log10(), l.len() as f32 / n(4) / start.elapsed().as_secs_f32());
    let mut o = std::fs::File::create(&a[3]).unwrap();
    let mut b = Vec::with_capacity(l.len() * 8);
    for (x, y) in l.iter().zip(&r) {
        b.extend(x.to_le_bytes());
        b.extend(y.to_le_bytes());
    }
    o.write_all(&b).unwrap();
}
