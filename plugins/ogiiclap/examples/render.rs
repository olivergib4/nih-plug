//! Writes one hit as raw f64 stereo: render <sample rate> <tick> <thump> <highs> <ott> <tail> <width> <hit width> <kick> <dip> <zap> <snap> <file>
use ogiiclap::synth::{Controls, Synth};
use std::io::Write;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let v = |i: usize| a[i].parse::<f64>().unwrap();
    let mut s = Synth::new(v(1));
    s.start(Controls { tick_db: v(2), thump_db: v(3), highs_db: v(4), ott: v(5), tail: v(6), width: v(7), hit_width: v(8), kick: v(9), dip: v(10), zap: v(11), snap: v(12) });
    let mut f = std::io::BufWriter::new(std::fs::File::create(&a[13]).unwrap());
    while s.playing() {
        for x in s.next() {
            f.write_all(&x.to_le_bytes()).unwrap();
        }
    }
}
