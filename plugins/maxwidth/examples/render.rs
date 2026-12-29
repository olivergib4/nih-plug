//! render <limit dB> < stereo f32 raw > stereo f32 raw, 44.1 kHz
use std::io::{Read, Write};
fn main() {
    let limit: f32 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mut b = Vec::new();
    std::io::stdin().read_to_end(&mut b).unwrap();
    let x: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
    let (mut l, mut r): (Vec<f32>, Vec<f32>) = x.chunks_exact(2).map(|c| (c[0], c[1])).unzip();
    maxwidth::width::Width::new(44100.0).process(&mut l, &mut r, true, limit);
    let out: Vec<u8> = l.iter().zip(&r).flat_map(|(a, b)| [a.to_le_bytes(), b.to_le_bytes()].concat()).collect();
    std::io::stdout().write_all(&out).unwrap();
}
