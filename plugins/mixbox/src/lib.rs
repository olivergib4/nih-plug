//! Mix Box: one bar of the mix drawn as a box. Time runs left to right, frequency bottom to top, the
//! colour says whose spot it is (drums, growl or sub) and its strength how loud. Where the growl or the
//! sub is in the drums' way the cell gets a frame: red while the drums sound, amber in the run-up to them.
//!
//! Put one copy last on the drums, one on the growls and one on the sub, and set "This is" on each. Any
//! copy shows the whole box. A copy set to Master, last on the master, adds where the master takes level
//! away: the cells that leave it quieter than the buses sent them in. A copy set to Reference on a reference track draws a second box to
//! compare with; switch "Hold reference" on once it has played and that box stays.
//!
//! The copies only listen: the sound passes through untouched.
pub mod carve;
pub mod grid;

use grid::{beat_offset, coarse, lags, marks, step_at, to_db, Grid, BANDS, CELLS, COLS, FCELLS, FINE, ROW_NAMES, SILENT, SUBS};
use carve::{Carver, MAX_CUT_DB};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use nih_plug_vizia::widgets::util::ModifiersExt;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// What one copy heard: the mean power of every fine step of the bar, centre and sides, as `f32` bits.
struct Slot {
    mid: [AtomicU32; FCELLS],
    side: [AtomicU32; FCELLS],
    /// When this slot was last written, in ms since the first copy started. 0 = never.
    stamp: AtomicU64,
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: AtomicU32 = AtomicU32::new(0);

impl Slot {
    const fn new() -> Slot {
        Slot { mid: [EMPTY; FCELLS], side: [EMPTY; FCELLS], stamp: AtomicU64::new(0) }
    }
    fn clear(&self) {
        for i in 0..FCELLS {
            self.mid[i].store(0, Ordering::Relaxed);
            self.side[i].store(0, Ordering::Relaxed);
        }
        self.stamp.store(0, Ordering::Relaxed);
    }
    fn seen(&self) -> bool {
        self.stamp.load(Ordering::Relaxed) != 0
    }
    /// The power of every fine step for one view, as the copy heard it (not yet lined up).
    fn fine(&self, view: Show) -> Vec<f32> {
        let mut out = vec![0.0; FCELLS];
        for i in 0..FCELLS {
            let m = f32::from_bits(self.mid[i].load(Ordering::Relaxed));
            let s = f32::from_bits(self.side[i].load(Ordering::Relaxed));
            out[i] = match view {
                Show::Whole => m + s,
                Show::Centre => m,
                Show::Sides => s,
            };
        }
        out
    }
    /// The power of every cell of the box for one view, moved `shift` fine steps later.
    fn power(&self, view: Show, shift: i32) -> [f32; CELLS] {
        coarse(&self.fine(view), shift)
    }
}

fn db_of(p: &[f32; CELLS]) -> [f32; CELLS] {
    let mut out = [SILENT; CELLS];
    for i in 0..CELLS {
        out[i] = to_db(p[i]);
    }
    out
}

/// Shared by every copy of the plugin in the project (they all live in the same process).
static DRUMS: Slot = Slot::new();
static GROWLS: Slot = Slot::new();
static SUB: Slot = Slot::new();
/// Anything else that has a copy on it (an FX bus, vocals).
static OTHER: Slot = Slot::new();
/// The whole mix after the last device on the master, to see what the master takes away.
static MASTER: Slot = Slot::new();
static REFERENCE: Slot = Slot::new();
/// The same buses as they are once a ceiling at full scale has cut them: what they can still be in the mix.
/// A clap that leaves its bus 24 dB over full scale does not arrive that loud, so the picture and the
/// collision marks are judged on these.
static DRUMS_C: Slot = Slot::new();
static GROWLS_C: Slot = Slot::new();
static SUB_C: Slot = Slot::new();
static OTHER_C: Slot = Slot::new();
/// What has been painted out of the growls (0) and the sub (1): a cut in dB (0 or negative) per cell of the
/// picture, as `f32` bits. Painted in any copy's window, applied by the copy on that bus.
#[allow(clippy::declare_interior_mutable_const)]
const NO_CUTS: [AtomicU32; CELLS] = [EMPTY; CELLS];
static CUT: [[AtomicU32; CELLS]; 2] = [NO_CUTS; 2];
/// The cell painted last (bus * CELLS + cell, or u32::MAX), for the readout under the box.
static LAST_PAINT: AtomicU32 = AtomicU32::new(u32::MAX);
/// Counts every change to the cuts, so the copy that owns them knows to keep them with the project.
static CUT_REV: AtomicU32 = AtomicU32::new(0);
/// How far the picture is from each carving copy's own clock, in fine steps (its delay against the master
/// minus the move onto the beat). Kept with the cuts, so they land right before any window has been opened.
static CUT_SHIFT: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
/// The shift the window last worked out for each carved bus, and for how many rounds it has stayed the
/// same. A shift is only taken over once it has held still for a few seconds, and then only if it is
/// new or clearly different: while a song starts or a bounce runs the estimate wobbles, and a cut must
/// not wander with it.
static SHIFT_CAND: [AtomicI32; 2] = [AtomicI32::new(0), AtomicI32::new(0)];
static SHIFT_HELD: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
static SHIFT_SET: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
/// The growl + sub bus after its own devices: only used to say where level is lost.
static BUS: Slot = Slot::new();
/// How many fine steps later each bus shows up in the master than in its own copy: drums, growls, sub,
/// other, growl + sub bus. Worked out by the window from what the copies heard.
static LAG: [AtomicI32; 5] = [AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0), AtomicI32::new(0)];
/// How many fine steps the whole picture is moved back so the drums sit on the beat lines.
static SNAP: AtomicI32 = AtomicI32::new(0);
/// The length of one bar in ms, as `f32` bits, for saying delays in ms.
static BAR_MS: AtomicU32 = AtomicU32::new(0);
/// The longest delay looked for, in fine steps (half a bar: about 860 ms at 140 bpm). A quarter of a bar
/// was too short once the growls carried a 170 ms lookahead on top of the rest of the chain.
const MAX_LAG: usize = FINE / 2;
/// The column being played, for the line that runs across the box.
static PLAYHEAD: AtomicU32 = AtomicU32::new(0);
static PLAYING_AT: AtomicU64 = AtomicU64::new(0);
static REFERENCE_HELD: AtomicBool = AtomicBool::new(false);

fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Role {
    #[name = "Drums"]
    Drums,
    #[name = "Growls"]
    Growls,
    #[name = "Sub"]
    Sub,
    /// Any other bus you want in the box.
    #[name = "Other"]
    Other,
    /// Last on the master: the box then shows where the master takes level away.
    #[name = "Master (last on the master)"]
    Master,
    /// A reference track: drawn as a second box, in one colour.
    #[name = "Reference"]
    Reference,
    /// Last on the bus the growls and the sub run into: splits the lost level into bus and master.
    #[name = "Growl + sub bus"]
    Bus,
}

#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Show {
    #[name = "Whole"]
    Whole,
    #[name = "Centre"]
    Centre,
    #[name = "Sides"]
    Sides,
}

/// Which bus a click in the box carves.
#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Carve {
    #[name = "Off"]
    Off,
    #[name = "Growls"]
    Growls,
    #[name = "Sub"]
    Sub,
}

#[derive(Params)]
pub struct MixBoxParams {
    #[persist = "editor-state-1"]
    editor_state: Arc<ViziaState>,
    #[id = "role"]
    pub role: EnumParam<Role>,
    #[id = "view"]
    pub view: EnumParam<Show>,
    /// While the drums sound, everything else has to stay this far under them.
    #[id = "margin"]
    pub margin: FloatParam,
    /// In the run-up to a drum, the growl has to be this far under that drum.
    #[id = "runup"]
    pub runup: FloatParam,
    /// Moves the picture so the kick sits on beat 1 (the copies hear the song late).
    #[id = "snap"]
    pub snap: BoolParam,
    /// Moves the picture on by this many half beats, for a pattern whose kick is not on beat 1.
    #[id = "nudge"]
    pub nudge: IntParam,
    /// Judge the buses as they are after a ceiling at full scale (the master clip) instead of as they leave.
    #[id = "ceil"]
    pub ceil: BoolParam,
    /// Clicking in the box cuts this bus there.
    #[id = "carve"]
    pub carve: EnumParam<Carve>,
    #[id = "cut_step"]
    pub cut_step: FloatParam,
    /// Every change of these switches removes all cuts from that bus.
    #[id = "clear_g"]
    pub clear_g: BoolParam,
    #[id = "clear_s"]
    pub clear_s: BoolParam,
    /// The cuts of the bus this copy sits on (one per cell, then the shift they were painted at), saved with the project.
    #[persist = "cuts"]
    pub cuts: Arc<RwLock<Vec<f32>>>,
    /// A Reference copy stops listening and keeps its box.
    #[id = "hold"]
    pub hold: BoolParam,
    /// Every change of this switch empties all boxes.
    #[id = "clear"]
    pub clear: BoolParam,
    /// The held reference box (centre cells, then sides), saved with the project.
    #[persist = "reference"]
    pub held: Arc<RwLock<Vec<f32>>>,
}

impl Default for MixBoxParams {
    fn default() -> Self {
        let db = |name: &'static str, default: f32| {
            FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 30.0 })
                .with_unit(" dB")
                .with_step_size(0.5)
                .with_value_to_string(formatters::v2s_f32_rounded(1))
        };
        MixBoxParams {
            editor_state: ViziaState::new(|| (900, 964)),
            role: EnumParam::new("This is", Role::Drums),
            view: EnumParam::new("Show", Show::Whole),
            margin: db("Drums ahead at the hit", 10.0),
            runup: db("Drums ahead in the run-up", 8.0),
            snap: BoolParam::new("Kick on beat 1", true),
            nudge: IntParam::new("Move the picture (half beats)", 0, IntRange::Linear { min: 0, max: 7 }),
            ceil: BoolParam::new("After the master ceiling", true),
            carve: EnumParam::new("Carve", Carve::Off),
            cut_step: FloatParam::new("Cut per click", 3.0, FloatRange::Linear { min: 1.0, max: 12.0 })
                .with_unit(" dB")
                .with_step_size(0.5)
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            clear_g: BoolParam::new("Clear growl cuts", false),
            clear_s: BoolParam::new("Clear sub cuts", false),
            cuts: Arc::new(RwLock::new(Vec::new())),
            hold: BoolParam::new("Hold reference", false),
            clear: BoolParam::new("Clear", false),
            held: Arc::new(RwLock::new(Vec::new())),
        }
    }
}

pub struct MixBox {
    params: Arc<MixBoxParams>,
    grid: Option<Grid>,
    /// The same measurement on the signal cut at full scale.
    grid_c: Option<Grid>,
    /// Applies what has been carved out of this copy's bus.
    carver: Option<Carver>,
    last_clear_cuts: [Option<bool>; 2],
    cut_rev_seen: u32,
    saved_shift: i32,
    sample_rate: f32,
    last_clear: Option<bool>,
    was_playing: bool,
}

impl Default for MixBox {
    fn default() -> Self {
        MixBox { params: Arc::new(MixBoxParams::default()), grid: None, grid_c: None, carver: None, last_clear_cuts: [None; 2], cut_rev_seen: u32::MAX, saved_shift: i32::MIN, sample_rate: 44100.0, last_clear: None, was_playing: false }
    }
}

/// Everything the window draws and counts, lined up in time: the power of every cell per bus.
struct Picture {
    d: [f32; CELLS],
    g: [f32; CELLS],
    s: [f32; CELLS],
    o: [f32; CELLS],
    bus: [f32; CELLS],
    m: [f32; CELLS],
}

fn shift_of(k: usize) -> i32 {
    LAG[k].load(Ordering::Relaxed) - SNAP.load(Ordering::Relaxed)
}

fn picture(view: Show, ceil: bool) -> Picture {
    let (d, g, s, o) = if ceil { (&DRUMS_C, &GROWLS_C, &SUB_C, &OTHER_C) } else { (&DRUMS, &GROWLS, &SUB, &OTHER) };
    Picture {
        d: d.power(view, shift_of(0)),
        g: g.power(view, shift_of(1)),
        s: s.power(view, shift_of(2)),
        o: o.power(view, shift_of(3)),
        bus: BUS.power(view, shift_of(4)),
        m: MASTER.power(view, -SNAP.load(Ordering::Relaxed)),
    }
}

/// Works out how late every bus is against the master and how late the whole picture is against the beat.
/// Done by the window a couple of times a second, never while audio runs.
fn line_up(snap: bool, nudge: i32) {
    let (d, g, s, o) = (DRUMS.fine(Show::Whole), GROWLS.fine(Show::Whole), SUB.fine(Show::Whole), OTHER.fine(Show::Whole));
    let mut lag = [0usize; 5];
    if MASTER.seen() {
        let m = MASTER.fine(Show::Whole);
        let l = lags(&[&d[..], &g[..], &s[..], &o[..]], &m, MAX_LAG);
        lag[..4].copy_from_slice(&l[..4]);
        if BUS.seen() {
            // the master is the drums, the bus and the rest: the bus takes the place of the growls and the sub
            let bus = BUS.fine(Show::Whole);
            lag[4] = lags(&[&d[..], &bus[..], &o[..]], &m, MAX_LAG)[1];
        }
    }
    for k in 0..5 {
        LAG[k].store(lag[k] as i32, Ordering::Relaxed);
    }
    let mut moved = vec![0.0f32; FCELLS];
    for row in 0..BANDS {
        for t in 0..FINE {
            moved[row * FINE + (t + lag[0]) % FINE] = d[row * FINE + t];
        }
    }
    let kick = if snap && DRUMS.seen() { beat_offset(&moved) } else { 0 };
    SNAP.store(kick - nudge * (FINE / 8) as i32, Ordering::Relaxed);
    if MASTER.seen() {
        for (k, lag_of) in [(0usize, 1usize), (1usize, 2usize)] {
            let cand = lag[lag_of] as i32 - SNAP.load(Ordering::Relaxed);
            let held = if cand == SHIFT_CAND[k].load(Ordering::Relaxed) { SHIFT_HELD[k].load(Ordering::Relaxed) + 1 } else { 0 };
            SHIFT_CAND[k].store(cand, Ordering::Relaxed);
            SHIFT_HELD[k].store(held, Ordering::Relaxed);
            let current = CUT_SHIFT[k].load(Ordering::Relaxed);
            if held >= 6 && (!SHIFT_SET[k].load(Ordering::Relaxed) || (cand - current).abs() > 2) {
                CUT_SHIFT[k].store(cand, Ordering::Relaxed);
                SHIFT_SET[k].store(true, Ordering::Relaxed);
            }
        }
    }
}

/// How much quieter each cell leaves the master than the copies on the buses sent it in, in dB.
/// Only where the buses are loud enough to judge, and only once a Master copy has been heard.
fn master_loss(p: &Picture) -> Option<[f32; CELLS]> {
    if !MASTER.seen() {
        return None;
    }
    let mut out = [0.0; CELLS];
    for i in 0..CELLS {
        let sent = p.d[i] + p.g[i] + p.s[i] + p.o[i];
        if sent > 1e-4 && p.m[i] > 1e-9 {
            out[i] = to_db(sent) - to_db(p.m[i]);
        }
    }
    Some(out)
}

/// What one stage takes away: overall, and the row that gives up the most (rows that carry next to nothing
/// are left out). Negative = it comes out louder.
fn stage(sent: &[f32; CELLS], out: &[f32; CELLS]) -> Option<(f32, usize, f32)> {
    let (st, ot): (f32, f32) = (sent.iter().sum(), out.iter().sum());
    if st <= 1e-9 || ot <= 1e-9 {
        return None;
    }
    let mut worst = (0usize, f32::MIN);
    for row in 0..BANDS {
        let sr: f32 = sent[row * COLS..(row + 1) * COLS].iter().sum();
        let or: f32 = out[row * COLS..(row + 1) * COLS].iter().sum();
        if sr > 0.01 * st && or > 1e-9 {
            let l = to_db(sr) - to_db(or);
            if l > worst.1 {
                worst = (row, l);
            }
        }
    }
    Some((to_db(st) - to_db(ot), worst.0, worst.1.max(-99.0)))
}

fn lost(x: f32) -> String {
    if x >= 0.05 {
        format!("{x:.1} dB lost")
    } else if x <= -0.05 {
        format!("{:.1} dB gained", -x)
    } else {
        String::from("nothing lost")
    }
}

/// The lines under the box.
fn lines(p: &MixBoxParams) -> [String; 6] {
    let view = p.view.value();
    let ceil = p.ceil.value();
    let shown = picture(view, ceil);
    // what is lost is counted on the buses as they leave
    let pic = picture(view, false);
    let (d, g) = (db_of(&shown.d), db_of(&shown.g));
    let mut rest = [0.0f32; CELLS];
    for i in 0..CELLS {
        rest[i] = shown.s[i].max(shown.o[i]);
    }
    let m = marks(&d, &g, &db_of(&rest), p.margin.value(), p.runup.value());
    let at = if ceil { "At the hits, after the ceiling" } else { "At the hits, as the buses leave" };
    let hit = if !DRUMS.seen() {
        String::from("At the hits: no copy on the drums yet (or nothing has played)")
    } else {
        match m.closest_hit {
            None => format!("{at}: nothing else is playing where the drums are"),
            Some(c) if m.hits == 0 => format!("{at}: clear. The closest anything gets to the drums is {c:.1} dB under them"),
            Some(c) => format!(
                "{at}: {} of {} drum spots have something else within {:.0} dB (closest: {c:.1} dB under the drums)",
                m.hits,
                m.drum_cells,
                p.margin.value()
            ),
        }
    };
    let run = match m.closest_run {
        None => String::from("Before the hits: no growl in the run-up to the drums"),
        Some(c) if m.runs == 0 => format!("Before the hits: clear. The growl is at least {c:.1} dB under the drum that follows"),
        Some(c) => format!(
            "Before the hits: {} spots where the growl is within {:.0} dB of the drum that follows (closest: {c:.1} dB under)",
            m.runs,
            p.runup.value()
        ),
    };
    let yes = |b: bool| if b { "yes" } else { "no" };
    let reference = if REFERENCE_HELD.load(Ordering::Relaxed) {
        "held"
    } else if REFERENCE.seen() {
        "listening"
    } else {
        "none"
    };
    let seen = format!(
        "Copies heard: drums {}, growls {}, sub {}, other {}, bus {}, master {}, reference {reference}",
        yes(DRUMS.seen()),
        yes(GROWLS.seen()),
        yes(SUB.seen()),
        yes(OTHER.seen()),
        yes(BUS.seen()),
        yes(MASTER.seen())
    );
    let part = |name: &str, r: Option<(f32, usize, f32)>| match r {
        Some((all, row, worst)) if worst > 0.5 => format!("{name}: {} (most in {}: {worst:.1} dB)", lost(all), ROW_NAMES[row]),
        Some((all, _, _)) => format!("{name}: {}", lost(all)),
        None => format!("{name}: waiting for the song to play"),
    };
    let lost_line = if !MASTER.seen() {
        String::from("Level lost: put a copy set to Master last on the master to see it")
    } else if BUS.seen() {
        let mut into_bus = [0.0f32; CELLS];
        let mut into_master = [0.0f32; CELLS];
        for i in 0..CELLS {
            into_bus[i] = pic.g[i] + pic.s[i];
            into_master[i] = pic.d[i] + pic.bus[i] + pic.o[i];
        }
        format!("Level lost. {}. {}", part("On the growl + sub bus", stage(&into_bus, &pic.bus)), part("At the master", stage(&into_master, &pic.m)))
    } else {
        let mut sent = [0.0f32; CELLS];
        for i in 0..CELLS {
            sent[i] = pic.d[i] + pic.g[i] + pic.s[i] + pic.o[i];
        }
        format!("Level lost. {} (faders and bus devices after a copy count too)", part("Between the copies and the master", stage(&sent, &pic.m)))
    };
    let step_ms = f32::from_bits(BAR_MS.load(Ordering::Relaxed)) / FINE as f32;
    let ms = |k: usize| (LAG[k].load(Ordering::Relaxed) as f32 * step_ms).round();
    let snap = (SNAP.load(Ordering::Relaxed) as f32 * step_ms).round();
    let timing = if !MASTER.seen() {
        String::from("Timing: not lined up. Every track hears the song late by a different amount; the Master copy is what lines them up")
    } else {
        format!(
            "Timing: lined up from the master. Ahead of it: drums {:.0} ms, growls {:.0} ms, sub {:.0} ms. Picture moved back {snap:.0} ms (kick on beat 1)",
            ms(0),
            ms(1),
            ms(2)
        )
    };
    let cut_of = |k: usize| {
        let (mut n, mut deep) = (0, 0.0f32);
        for c in CUT[k].iter() {
            let v = f32::from_bits(c.load(Ordering::Relaxed));
            if v < 0.0 {
                n += 1;
                deep = deep.min(v);
            }
        }
        if n == 0 {
            String::from("nothing")
        } else {
            format!("{n} spots, deepest {:.0} dB", -deep)
        }
    };
    let last = LAST_PAINT.load(Ordering::Relaxed) as usize;
    let last = if last < 2 * CELLS {
        let (k, i) = (last / CELLS, last % CELLS);
        let v = f32::from_bits(CUT[k][i].load(Ordering::Relaxed));
        format!(" Last: {} {}, column {}: {:.0} dB.", if k == 0 { "growls" } else { "sub" }, ROW_NAMES[i / COLS], i % COLS + 1, -v)
    } else {
        String::new()
    };
    let carving = format!("Carved out: growls {}; sub {}.{last} Shift or right click puts a spot back", cut_of(0), cut_of(1));
    [hit, run, lost_line, timing, carving, seen]
}

#[derive(Lens)]
struct Data {
    params: Arc<MixBoxParams>,
    lines: Vec<String>,
    tick: u64,
    /// Where the two "clear cuts" switches stood at the last look: a change is one press.
    clear_seen: [bool; 2],
}

enum Msg {
    Tick,
}

impl Model for Data {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|e, _| match e {
            Msg::Tick => {
                self.tick = self.tick.wrapping_add(1);
                // the "clear cuts" switches also work while nothing plays (the audio side only looks
                // while it is being run)
                for (k, now) in [(0usize, self.params.clear_g.value()), (1usize, self.params.clear_s.value())] {
                    if now != self.clear_seen[k] {
                        self.clear_seen[k] = now;
                        for c in CUT[k].iter() {
                            c.store(0, Ordering::Relaxed);
                        }
                        LAST_PAINT.store(u32::MAX, Ordering::Relaxed);
                        CUT_REV.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if self.tick % 10 == 0 {
                    line_up(self.params.snap.value(), self.params.nudge.value());
                }
                if self.tick % 6 == 0 {
                    let l = lines(&self.params).to_vec();
                    if l != self.lines {
                        self.lines = l;
                    }
                }
            }
        });
    }
}

/// One box: the mix (drums, growl and sub in their colours, with the collisions framed) or the reference.
struct BoxView {
    reference: bool,
    /// Painting: the cell painted last (so a drag paints each cell once).
    last: Option<(usize, usize)>,
}

impl BoxView {
    fn new(cx: &mut Context, reference: bool) -> Handle<'_, Self> {
        Self { reference, last: None }.build(cx, |cx| {
            Binding::new(cx, Data::tick, |cx, _| cx.needs_redraw());
        })
    }
}

fn fill(canvas: &mut Canvas, x: f32, y: f32, w: f32, h: f32, color: vg::Color) {
    let mut path = vg::Path::new();
    path.rect(x, y, w, h);
    canvas.fill_path(&path, &vg::Paint::color(color));
}

/// A frame made of four thin bars, inside the cell.
fn frame(canvas: &mut Canvas, x: f32, y: f32, w: f32, h: f32, t: f32, color: vg::Color) {
    fill(canvas, x, y, w, t, color);
    fill(canvas, x, y + h - t, w, t, color);
    fill(canvas, x, y, t, h, color);
    fill(canvas, x + w - t, y, t, h, color);
}

/// How strong a cell is drawn: nothing at -48 dB, full at -6 dB.
fn strength(db: f32) -> f32 {
    ((db + 48.0) / 42.0).clamp(0.0, 1.0)
}

impl BoxView {
    /// Cuts (or puts back) the cell under the mouse on the bus chosen with "Carve". `press` = a new
    /// click (always counts); otherwise a drag, which paints a cell only when the mouse enters it.
    fn paint(&mut self, cx: &mut EventContext, erase: bool, press: bool) {
        let b = cx.cache.get_bounds(cx.current());
        let (x, y) = (cx.mouse().cursorx, cx.mouse().cursory);
        if b.w <= 0.0 || b.h <= 0.0 || x < b.x || y < b.y || x >= b.x + b.w || y >= b.y + b.h {
            return;
        }
        let col = ((((x - b.x) / b.w) * COLS as f32) as usize).min(COLS - 1);
        let row = BANDS - 1 - ((((y - b.y) / b.h) * BANDS as f32) as usize).min(BANDS - 1);
        if !press && self.last == Some((row, col)) {
            return;
        }
        self.last = Some((row, col));
        let params = Data::params.get(cx);
        let k = match params.carve.value() {
            Carve::Off => return,
            Carve::Growls => 0,
            Carve::Sub => 1,
        };
        let cell = &CUT[k][row * COLS + col];
        let old = f32::from_bits(cell.load(Ordering::Relaxed));
        let new = if erase { 0.0 } else { (old - params.cut_step.value()).max(-MAX_CUT_DB) };
        cell.store(new.to_bits(), Ordering::Relaxed);
        LAST_PAINT.store((k * CELLS + row * COLS + col) as u32, Ordering::Relaxed);
        CUT_REV.fetch_add(1, Ordering::Relaxed);
    }
}

impl View for BoxView {
    fn element(&self) -> Option<&'static str> {
        Some("mixbox")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        if self.reference {
            return;
        }
        event.map(|window_event, meta| match window_event {
            // every press is one cut; quick presses on one spot arrive as double and triple clicks
            WindowEvent::MouseDown(MouseButton::Left)
            | WindowEvent::MouseDoubleClick(MouseButton::Left)
            | WindowEvent::MouseTripleClick(MouseButton::Left) => {
                let erase = cx.modifiers().shift();
                self.paint(cx, erase, true);
                meta.consume();
            }
            WindowEvent::MouseDown(MouseButton::Right) => {
                self.paint(cx, true, true);
                meta.consume();
            }
            // dragging with the button held paints every cell the mouse enters, once
            WindowEvent::MouseMove(_, _) => {
                if cx.mouse().left.state == MouseButtonState::Pressed {
                    let erase = cx.modifiers().shift();
                    self.paint(cx, erase, false);
                }
            }
            _ => {}
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w <= 0.0 || b.h <= 0.0 {
            return;
        }
        let params = Data::params.get(cx);
        let view = params.view.value();
        let (cw, ch) = (b.w / COLS as f32, b.h / BANDS as f32);
        fill(canvas, b.x, b.y, b.w, b.h, vg::Color::rgbaf(0.09, 0.09, 0.10, 1.0));
        // the lowest row is drawn at the bottom
        let cell = |row: usize, col: usize| (b.x + col as f32 * cw, b.y + (BANDS - 1 - row) as f32 * ch);

        if self.reference {
            let r = db_of(&REFERENCE.power(view, 0));
            for row in 0..BANDS {
                for col in 0..COLS {
                    let a = strength(r[row * COLS + col]);
                    if a > 0.0 {
                        let (x, y) = cell(row, col);
                        fill(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, vg::Color::rgbaf(0.78, 0.78, 0.80, a));
                    }
                }
            }
        } else {
            let pic = picture(view, params.ceil.value());
            let (d, g, s, o) = (db_of(&pic.d), db_of(&pic.g), db_of(&pic.s), db_of(&pic.o));
            let mut rest = [SILENT; CELLS];
            for i in 0..CELLS {
                rest[i] = s[i].max(o[i]);
            }
            let m = marks(&d, &g, &rest, params.margin.value(), params.runup.value());
            let loss = master_loss(&picture(view, false));
            for row in 0..BANDS {
                for col in 0..COLS {
                    let i = row * COLS + col;
                    let (x, y) = cell(row, col);
                    // whose spot it is: the loudest of the three
                    let (level, color) = if d[i] >= g[i] && d[i] >= s[i] && d[i] >= o[i] {
                        (d[i], (0.20, 0.55, 0.93))
                    } else if g[i] >= s[i] && g[i] >= o[i] {
                        (g[i], (0.96, 0.45, 0.19))
                    } else if s[i] >= o[i] {
                        (s[i], (0.0, 0.72, 0.58))
                    } else {
                        (o[i], (0.62, 0.53, 0.94))
                    };
                    let a = strength(level);
                    if a > 0.0 {
                        fill(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, vg::Color::rgbaf(color.0, color.1, color.2, a));
                    }
                    if m.hit[i] {
                        frame(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, 2.0, vg::Color::rgbaf(0.95, 0.22, 0.25, 1.0));
                    } else if m.run[i] {
                        frame(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, 2.0, vg::Color::rgbaf(0.98, 0.78, 0.20, 1.0));
                    }
                    // the master gives back less here than the buses sent in
                    if loss.as_ref().map_or(false, |l| l[i] >= 3.0) {
                        fill(canvas, x + cw - 6.5, y + 1.5, 5.0, 5.0, vg::Color::rgbaf(1.0, 1.0, 1.0, 0.95));
                    }
                }
            }
        }

        // what has been carved out: a dark notch from the top of the cell, as deep as the cut
        if !self.reference {
            for (k, edge) in [(0usize, (1.0, 0.80, 0.55)), (1usize, (0.55, 1.0, 0.88))] {
                for row in 0..BANDS {
                    for col in 0..COLS {
                        let c = f32::from_bits(CUT[k][row * COLS + col].load(Ordering::Relaxed));
                        if c < 0.0 {
                            let (x, y) = cell(row, col);
                            let h = ((ch - 1.0) * (-c / MAX_CUT_DB)).clamp(3.0, ch - 1.0);
                            fill(canvas, x + 0.5, y + 0.5, cw - 1.0, h, vg::Color::rgbaf(0.0, 0.0, 0.0, 0.62));
                            fill(canvas, x + 0.5, y + 0.5 + h - 1.5, cw - 1.0, 1.5, vg::Color::rgbaf(edge.0, edge.1, edge.2, 1.0));
                        }
                    }
                }
            }
        }

        // the four beats of the bar, and where the song is now
        for beat in 1..4 {
            let x = b.x + (beat * COLS / 4) as f32 * cw;
            fill(canvas, x - 0.5, b.y, 1.0, b.h, vg::Color::rgbaf(1.0, 1.0, 1.0, 0.18));
        }
        if !self.reference && clock_ms().saturating_sub(PLAYING_AT.load(Ordering::Relaxed)) < 300 {
            let step = (PLAYHEAD.load(Ordering::Relaxed) as i32 - SNAP.load(Ordering::Relaxed)).rem_euclid(FINE as i32);
            let x = b.x + step as f32 / SUBS as f32 * cw;
            fill(canvas, x, b.y, 1.5, b.h, vg::Color::rgbaf(1.0, 1.0, 1.0, 0.7));
        }
    }
}

const ROW_H: f32 = 26.0;
const BOX_W: f32 = 768.0;
const LABEL_W: f32 = 70.0;

/// A box with the names of its rows in front of it, highest row on top.
fn labelled_box(cx: &mut Context, reference: bool) {
    HStack::new(cx, |cx| {
        VStack::new(cx, |cx| {
            for row in (0..BANDS).rev() {
                Label::new(cx, ROW_NAMES[row]).height(Pixels(ROW_H)).width(Pixels(LABEL_W)).child_top(Stretch(1.0)).child_bottom(Stretch(1.0));
            }
        })
        .width(Pixels(LABEL_W))
        .height(Pixels(ROW_H * BANDS as f32));
        BoxView::new(cx, reference).width(Pixels(BOX_W)).height(Pixels(ROW_H * BANDS as f32));
    })
    .height(Pixels(ROW_H * BANDS as f32))
    .col_between(Pixels(6.0));
}

fn setting<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<MixBoxParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).width(Pixels(190.0)).child_top(Stretch(1.0)).child_bottom(Stretch(1.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(170.0));
    })
    .height(Pixels(30.0))
    .width(Pixels(380.0))
    .col_between(Pixels(8.0));
}

impl Plugin for MixBox {
    const NAME: &'static str = "Mix Box";
    const VENDOR: &'static str = "OGII";
    const URL: &'static str = env!("CARGO_PKG_HOMEPAGE");
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: NonZeroU32::new(2),
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];

    const SAMPLE_ACCURATE_AUTOMATION: bool = false;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        let state_for_ticker = self.params.editor_state.clone();
        create_vizia_editor(self.params.editor_state.clone(), ViziaTheming::Custom, move |cx, _| {
            assets::register_noto_sans_light(cx);
            assets::register_noto_sans_thin(cx);
            Data { params: params.clone(), lines: lines(&params).to_vec(), tick: 0, clear_seen: [params.clear_g.value(), params.clear_s.value()] }.build(cx);

            // the boxes change without anybody touching the window, so it refreshes itself
            let state = state_for_ticker.clone();
            cx.spawn(move |proxy| {
                std::thread::sleep(Duration::from_millis(200));
                while state.is_open() {
                    if proxy.emit(Msg::Tick).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            });

            VStack::new(cx, |cx| {
                Label::new(cx, "Mix Box")
                    .font_family(vec![FamilyOwned::Name(String::from(assets::NOTO_SANS))])
                    .font_weight(FontWeightKeyword::Thin)
                    .font_size(28.0)
                    .height(Pixels(40.0));
                Label::new(cx, "One bar. Each spot shows who is loudest there: blue drums, orange growl, green sub, violet other.").height(Pixels(22.0));
                Label::new(cx, "Red frame: in the drums' way at the hit. Amber frame: in the way just before it. White corner: 3 dB or more lost.").height(Pixels(24.0));
                labelled_box(cx, false);
                HStack::new(cx, |cx| {
                    Label::new(cx, "").width(Pixels(LABEL_W + 6.0));
                    for beat in ["beat 1", "beat 2", "beat 3", "beat 4"] {
                        Label::new(cx, beat).width(Pixels(BOX_W / 4.0));
                    }
                })
                .height(Pixels(20.0));
                for i in 0..6 {
                    Label::new(cx, Data::lines.map(move |l| l.get(i).cloned().unwrap_or_default())).height(Pixels(22.0)).width(Pixels(860.0));
                }
                Label::new(cx, "Reference (a copy set to Reference on a reference track; play it once, then hold)").height(Pixels(24.0)).top(Pixels(8.0));
                labelled_box(cx, true);
                HStack::new(cx, |cx| {
                    setting(cx, "This is", |p| &p.role);
                    setting(cx, "Show", |p| &p.view);
                })
                .height(Pixels(30.0))
                .top(Pixels(10.0))
                .col_between(Pixels(20.0));
                HStack::new(cx, |cx| {
                    setting(cx, "Drums ahead at the hit", |p| &p.margin);
                    setting(cx, "Drums ahead in the run-up", |p| &p.runup);
                })
                .height(Pixels(30.0))
                .col_between(Pixels(20.0));
                HStack::new(cx, |cx| {
                    setting(cx, "Move the picture (half beats)", |p| &p.nudge);
                })
                .height(Pixels(30.0));
                HStack::new(cx, |cx| {
                    setting(cx, "Carve", |p| &p.carve);
                    setting(cx, "Cut per click", |p| &p.cut_step);
                })
                .height(Pixels(30.0))
                .col_between(Pixels(20.0));
                HStack::new(cx, |cx| {
                    ParamButton::new(cx, Data::params, |p| &p.clear_g).with_label("Clear growl cuts").width(Pixels(180.0));
                    ParamButton::new(cx, Data::params, |p| &p.clear_s).with_label("Clear sub cuts").width(Pixels(180.0));
                })
                .height(Pixels(30.0))
                .top(Pixels(4.0))
                .col_between(Pixels(20.0));
                HStack::new(cx, |cx| {
                    ParamButton::new(cx, Data::params, |p| &p.hold).with_label("Hold reference").width(Pixels(180.0));
                    ParamButton::new(cx, Data::params, |p| &p.clear).with_label("Clear all boxes").width(Pixels(180.0));
                    ParamButton::new(cx, Data::params, |p| &p.snap).with_label("Kick on beat 1").width(Pixels(160.0));
                    ParamButton::new(cx, Data::params, |p| &p.ceil).with_label("After the master ceiling").width(Pixels(210.0));
                })
                .height(Pixels(30.0))
                .top(Pixels(4.0))
                .col_between(Pixels(20.0));
            })
            .child_left(Pixels(20.0))
            .child_top(Pixels(10.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, _context: &mut impl InitContext<Self>) -> bool {
        self.sample_rate = buffer_config.sample_rate;
        self.grid = Some(Grid::new(buffer_config.sample_rate));
        self.grid_c = Some(Grid::new(buffer_config.sample_rate));
        self.carver = Some(Carver::new(buffer_config.sample_rate));
        // the cuts of this copy's bus come back with the project
        let owner = match self.params.role.value() {
            Role::Growls => Some(0usize),
            Role::Sub => Some(1usize),
            _ => None,
        };
        if let Ok(mut cuts) = self.params.cuts.write() {
            if cuts.len() != CELLS + 1 {
                cuts.clear();
                cuts.resize(CELLS + 1, 0.0);
            }
            // the copy on a carved bus is the keeper of that bus's cuts: what it has saved (nothing, for a
            // new copy or an older project) replaces whatever another project left behind in this session
            if let Some(k) = owner {
                for i in 0..CELLS {
                    CUT[k][i].store(cuts[i].min(0.0).to_bits(), Ordering::Relaxed);
                }
                if cuts[..CELLS].iter().any(|c| *c < 0.0) {
                    CUT_SHIFT[k].store(cuts[CELLS] as i32, Ordering::Relaxed);
                    SHIFT_SET[k].store(true, Ordering::Relaxed);
                }
                LAST_PAINT.store(u32::MAX, Ordering::Relaxed);
                CUT_REV.fetch_add(1, Ordering::Relaxed);
            }
        }
        // a held reference comes back with the project
        if self.params.role.value() == Role::Reference && self.params.hold.value() {
            if let Ok(held) = self.params.held.read() {
                if held.len() == 2 * FCELLS {
                    for i in 0..FCELLS {
                        REFERENCE.mid[i].store(held[i].to_bits(), Ordering::Relaxed);
                        REFERENCE.side[i].store(held[FCELLS + i].to_bits(), Ordering::Relaxed);
                    }
                    REFERENCE.stamp.store(clock_ms(), Ordering::Relaxed);
                    REFERENCE_HELD.store(true, Ordering::Relaxed);
                }
            }
        } else if let Ok(mut held) = self.params.held.write() {
            // room for the cells, so nothing is allocated while audio runs
            if held.len() != 2 * FCELLS {
                held.clear();
                held.resize(2 * FCELLS, 0.0);
            }
        }
        true
    }

    fn reset(&mut self) {
        if let Some(g) = &mut self.grid {
            g.restart();
        }
        if let Some(g) = &mut self.grid_c {
            g.restart();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(grid) = &mut self.grid else { return ProcessStatus::Normal };
        let Some(grid_c) = &mut self.grid_c else { return ProcessStatus::Normal };
        let role = self.params.role.value();

        // a switch that changed since the last block is one press; the first block only notes where it stands
        let c = self.params.clear.value();
        if let Some(prev) = self.last_clear {
            if prev != c {
                DRUMS.clear();
                GROWLS.clear();
                SUB.clear();
                OTHER.clear();
                MASTER.clear();
                BUS.clear();
                DRUMS_C.clear();
                GROWLS_C.clear();
                SUB_C.clear();
                OTHER_C.clear();
                if !REFERENCE_HELD.load(Ordering::Relaxed) {
                    REFERENCE.clear();
                }
            }
        }
        self.last_clear = Some(c);

        let hold = self.params.hold.value();
        if role == Role::Reference {
            REFERENCE_HELD.store(hold, Ordering::Relaxed);
        }

        // the two "clear cuts" switches work from any copy
        for (k, now) in [(0usize, self.params.clear_g.value()), (1usize, self.params.clear_s.value())] {
            if let Some(prev) = self.last_clear_cuts[k] {
                if prev != now {
                    for c in CUT[k].iter() {
                        c.store(0, Ordering::Relaxed);
                    }
                    CUT_REV.fetch_add(1, Ordering::Relaxed);
                }
            }
            self.last_clear_cuts[k] = Some(now);
        }
        // the copy on a carved bus keeps the cuts with the project and knows where the picture is on its clock
        let owner = match role {
            Role::Growls => Some((0usize, 1usize)),
            Role::Sub => Some((1usize, 2usize)),
            _ => None,
        };
        let mut shift = 0i32;
        if let Some((k, _)) = owner {
            shift = CUT_SHIFT[k].load(Ordering::Relaxed);
            let rev = CUT_REV.load(Ordering::Relaxed);
            if rev != self.cut_rev_seen || shift != self.saved_shift {
                if let Ok(mut cuts) = self.params.cuts.try_write() {
                    if cuts.len() == CELLS + 1 {
                        for i in 0..CELLS {
                            cuts[i] = f32::from_bits(CUT[k][i].load(Ordering::Relaxed));
                        }
                        cuts[CELLS] = shift as f32;
                        self.cut_rev_seen = rev;
                        self.saved_shift = shift;
                    }
                }
            }
        }

        let transport = context.transport();
        let (playing, pos, tempo) = (transport.playing, transport.pos_beats(), transport.tempo);
        let bar = transport.time_sig_numerator.unwrap_or(4).max(1) as f64 * 4.0 / transport.time_sig_denominator.unwrap_or(4).max(1) as f64;
        let (Some(pos), Some(tempo), true) = (pos, tempo, playing) else {
            if self.was_playing {
                grid.restart();
                grid_c.restart();
                self.was_playing = false;
            }
            return ProcessStatus::Normal;
        };
        self.was_playing = true;
        if role == Role::Reference && hold {
            return ProcessStatus::Normal;
        }

        let slot = match role {
            Role::Drums => &DRUMS,
            Role::Growls => &GROWLS,
            Role::Sub => &SUB,
            Role::Other => &OTHER,
            Role::Master => &MASTER,
            Role::Reference => &REFERENCE,
            Role::Bus => &BUS,
        };
        BAR_MS.store(((bar * 60_000.0 / tempo) as f32).to_bits(), Ordering::Relaxed);
        let slot_c = match role {
            Role::Drums => Some(&DRUMS_C),
            Role::Growls => Some(&GROWLS_C),
            Role::Sub => Some(&SUB_C),
            Role::Other => Some(&OTHER_C),
            _ => None,
        };
        let main = buffer.as_slice();
        if main.is_empty() {
            return ProcessStatus::Normal;
        }
        let n = main[0].len();
        let right = if main.len() > 1 { 1 } else { 0 };
        let step = tempo / 60.0 / self.sample_rate as f64;
        let now = clock_ms();
        let mut wrote = false;
        for i in 0..n {
            let col = step_at(pos + i as f64 * step, bar);
            // what has been carved out of this bus goes first, so the box shows the bus as it now is
            let (mut l, mut r) = (main[0][i], main[right][i]);
            if let (Some((k, _)), Some(carver)) = (owner, self.carver.as_mut()) {
                if i % 16 == 0 {
                    // three steps (13 ms) early: the cut takes a few ms to come in, and on distructo a
                    // painted cell was otherwise heard about a third of a column late
                    let p = (col as i32 + shift + 3).rem_euclid(FINE as i32) as usize / SUBS;
                    let mut want = [0.0f32; BANDS];
                    for b in 0..BANDS {
                        want[b] = f32::from_bits(CUT[k][b * COLS + p].load(Ordering::Relaxed));
                    }
                    carver.want(&want);
                }
                let (a, b) = carver.run(l, r);
                l = a;
                r = b;
                main[0][i] = l;
                if right == 1 {
                    main[1][i] = r;
                }
            }
            // each bar counts half, so the box settles in a few bars and still follows a change
            let fresh = slot.seen();
            if let Some(done) = grid.push(l, r, col) {
                for b in 0..BANDS {
                    let k = b * FINE + done.col;
                    for (cell, new) in [(&slot.mid[k], done.mid[b]), (&slot.side[k], done.side[b])] {
                        let old = f32::from_bits(cell.load(Ordering::Relaxed));
                        let v = if fresh && old > 0.0 { 0.5 * old + 0.5 * new } else { new };
                        cell.store(v.to_bits(), Ordering::Relaxed);
                    }
                }
                wrote = true;
            }
            if let Some(sc) = slot_c {
                if let Some(done) = grid_c.push(l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0), col) {
                    for b in 0..BANDS {
                        let k = b * FINE + done.col;
                        for (cell, new) in [(&sc.mid[k], done.mid[b]), (&sc.side[k], done.side[b])] {
                            let old = f32::from_bits(cell.load(Ordering::Relaxed));
                            let v = if fresh && old > 0.0 { 0.5 * old + 0.5 * new } else { new };
                            cell.store(v.to_bits(), Ordering::Relaxed);
                        }
                    }
                }
            }
            if i == n - 1 {
                PLAYHEAD.store(col as u32, Ordering::Relaxed);
            }
        }
        PLAYING_AT.store(now, Ordering::Relaxed);
        if wrote {
            slot.stamp.store(now, Ordering::Relaxed);
            if role == Role::Reference {
                // kept for the project file; skipped when the window happens to be reading it
                if let Ok(mut held) = self.params.held.try_write() {
                    if held.len() == 2 * FCELLS {
                        for i in 0..FCELLS {
                            held[i] = f32::from_bits(REFERENCE.mid[i].load(Ordering::Relaxed));
                            held[FCELLS + i] = f32::from_bits(REFERENCE.side[i].load(Ordering::Relaxed));
                        }
                    }
                }
            }
        }
        ProcessStatus::Normal
    }
}

impl ClapPlugin for MixBox {
    const CLAP_ID: &'static str = "com.ogii.mixbox";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("One bar of the mix as a box: who fills what, and where it collides with the drums");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Analyzer, ClapFeature::Utility];
}

impl Vst3Plugin for MixBox {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIIMixBoxPlug01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Analyzer];
}

nih_export_clap!(MixBox);
nih_export_vst3!(MixBox);
