//! render <ceiling dB> < stereo f32 raw > stereo f32 raw
use std::io::{Read, Write};
fn main() {
    let c: f32 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut b = Vec::new();
    std::io::stdin().read_to_end(&mut b).unwrap();
    let x: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
    let (mut l, mut r): (Vec<f32>, Vec<f32>) = x.chunks_exact(2).map(|c| (c[0], c[1])).unzip();
    let t0 = std::time::Instant::now();
    truepeak::peak::TruePeak::new().process(&mut l, &mut r, true, 10f32.powf(c / 20.0));
    eprintln!("{:.1}x realtime at 44.1k", l.len() as f64 / 44100.0 / t0.elapsed().as_secs_f64());
    let out: Vec<u8> = l.iter().zip(&r).flat_map(|(a, b)| [a.to_le_bytes(), b.to_le_bytes()].concat()).collect();
    std::io::stdout().write_all(&out).unwrap();
}
