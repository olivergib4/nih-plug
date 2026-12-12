//! Mix Box: one bar of the mix drawn as a box. Time runs left to right, frequency bottom to top, the
//! colour says whose spot it is (drums, growl or sub) and its strength how loud. Where the growl or the
//! sub is in the drums' way the cell gets a frame: red while the drums sound, amber in the run-up to them.
//!
//! Put one copy last on the drums, one on the growls and one on the sub, and set "This is" on each. Any
//! copy shows the whole box. A copy set to Master, last on the master, adds where the master takes level
//! away: the cells that leave it quieter than the buses sent them in. A copy set to Reference on a reference track draws a second box to
//! compare with; switch "Hold reference" on once it has played and that box stays.
//!
//! The copies only listen, with two exceptions: what is painted out of the growls or the sub in the box is
//! cut by the copy on that bus, and a copy can give way to whatever is fed to its sidechain (the sub's
//! copy gets the growls: while they are loud the sub steps back, where they rest it is back in full).
pub mod budget;
pub mod carve;
pub mod giveway;
pub mod grid;

use grid::{beat_offset, coarse, lags, marks, match_shift, step_at, to_db, Grid, BANDS, CELLS, COLS, FCELLS, FINE, ROW_NAMES, SILENT, SUBS};
use budget::{worth, BUSES, NB};
use carve::{Carver, MAX_CUT_DB};
use giveway::{GiveWay, UNSET_DB};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use nih_plug_vizia::widgets::util::ModifiersExt;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU32, AtomicU64, Ordering};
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
/// The longest pattern of cuts, in bars. The cuts repeat every 1, 2, 4 or 8 bars, counted from the start
/// of the song, so an eight bar drop can have its fourth and eighth bar cut differently.
pub const PAT: usize = 8;
#[allow(clippy::declare_interior_mutable_const)]
const NO_BARS: [[AtomicU32; CELLS]; PAT] = [NO_CUTS; PAT];
static CUT: [[[AtomicU32; CELLS]; PAT]; 2] = [NO_BARS; 2];
/// After how many bars the cuts repeat (1, 2, 4 or 8). One for the whole project, kept with the cuts.
static PAT_LEN: AtomicU32 = AtomicU32::new(1);
/// The bar of the song the picture is in (counted from 0), from the Master copy; also while stopped.
static PIC_BAR: AtomicI64 = AtomicI64::new(0);
/// The cell painted last (bus * PAT * CELLS + bar * CELLS + cell, or u32::MAX), for the readout under the box.
static LAST_PAINT: AtomicU32 = AtomicU32::new(u32::MAX);
/// The cell the mouse was over last (or u32::MAX), for the readout under the box.
static HOVER: AtomicU32 = AtomicU32::new(u32::MAX);
/// The rule "give way to the sidechain", as the copy that runs it reports it: how far it may go and how
/// far it is and lately was (dB as `f32` bits), which bus it is on (0 = none), whether anything arrives on
/// its sidechain, and when it last ran.
static GIVE_DEPTH: AtomicU32 = AtomicU32::new(0);
static GIVE_NOW: AtomicU32 = AtomicU32::new(0);
static GIVE_MOST: AtomicU32 = AtomicU32::new(0);
static GIVE_ROLE: AtomicU32 = AtomicU32::new(0);
static GIVE_KEYED: AtomicBool = AtomicBool::new(false);
static GIVE_AT: AtomicU64 = AtomicU64::new(0);

/// How each bus's waveform is spread over level in every column of the bar (counts per level step), lined
/// up with the picture: drums, growls, sub, other. What a move would buy is worked out from these.
#[allow(clippy::declare_interior_mutable_const)]
const NO_SPREAD: [AtomicU32; NB] = [EMPTY; NB];
#[allow(clippy::declare_interior_mutable_const)]
const NO_SPREADS: [[AtomicU32; NB]; COLS] = [NO_SPREAD; COLS];
static SPREAD: [[[AtomicU32; NB]; COLS]; BUSES] = [NO_SPREADS; BUSES];
/// Per column: the share of time the master's output sits at the ceiling, as the Master copy measures it
/// (`f32` bits), and what the buses predict for it; and the bus that holds the mix there (255 = none).
static AT_CEILING: [AtomicU32; COLS] = [EMPTY; COLS];
static PREDICTED: [AtomicU32; COLS] = [EMPTY; COLS];
#[allow(clippy::declare_interior_mutable_const)]
const NO_CAUSE: AtomicU32 = AtomicU32::new(255);
static CAUSE: [AtomicU32; COLS] = [NO_CAUSE; COLS];

/// Works out what the moves are worth from what the copies heard (done by the window, about once a second):
/// the line about the ceiling, and the two about what a dB on the growls or the sub buys.
fn weigh() -> Vec<String> {
    if !GROWLS.seen() && !SUB.seen() && !DRUMS.seen() {
        return vec![String::from("Ceiling: waiting for the song to play"), String::from("Play the drop to see what a move is worth"), String::new()];
    }
    // a copy hears its bus before the track's fader and before whatever the growl + sub bus does to it.
    // The Bus copy hears both after all that: the growls' level change is read off the rows only they
    // fill (600 Hz up), the sub's off the two lowest rows
    let pic = picture(Show::Whole, false);
    let arrives = |rows: std::ops::Range<usize>, part: &[f32; CELLS]| -> f32 {
        let (mut after, mut before) = (0.0f32, 0.0f32);
        for row in rows {
            for c in 0..COLS {
                after += pic.bus[row * COLS + c];
                before += part[row * COLS + c];
            }
        }
        if BUS.seen() && after > 1e-9 && before > 1e-9 {
            (10.0 * (after / before).log10()).clamp(-24.0, 12.0)
        } else {
            0.0
        }
    };
    let (growl_db, sub_db) = (arrives(4..BANDS, &pic.g), arrives(0..2, &pic.s));
    let mut h: [Vec<[f32; NB]>; BUSES] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut counts = [0u32; NB];
    for k in 0..BUSES {
        for c in 0..COLS {
            for b in 0..NB {
                counts[b] = SPREAD[k][c][b].load(Ordering::Relaxed);
            }
            let spread = budget::shares(&counts);
            h[k].push(match k {
                1 if growl_db.abs() > 0.05 => budget::scaled(&spread, growl_db),
                2 if sub_db.abs() > 0.05 => budget::scaled(&spread, sub_db),
                _ => spread,
            });
        }
    }
    let w = worth(&h);
    let (mut real, mut said, mut n) = (0.0f32, 0.0f32, 0);
    for c in 0..COLS {
        PREDICTED[c].store(w.at_ceiling[c].to_bits(), Ordering::Relaxed);
        CAUSE[c].store(w.cause[c] as u32, Ordering::Relaxed);
        if w.cause[c] != 0 {
            real += f32::from_bits(AT_CEILING[c].load(Ordering::Relaxed));
            said += w.at_ceiling[c];
            n += 1;
        }
    }
    let ceiling = if n == 0 {
        String::from("Ceiling: the drums hold the mix at it all the way through")
    } else if !MASTER.seen() {
        format!("Ceiling: between drum hits the buses add up to over it {:.0}% of the time", 100.0 * said / n as f32)
    } else {
        let (real, said) = (100.0 * real / n as f32, 100.0 * said / n as f32);
        let check = if (real - said).abs() > 8.0 { format!(" (the buses say {said:.0}%: something reaches the master without a copy)") } else { String::new() };
        format!("Ceiling: the mix is at it {real:.0}% of the time between drum hits{check}")
    };
    let arrive = if BUS.seen() { format!("After their copies the growls reach the bus {growl_db:+.1} dB, the sub {sub_db:+.1} dB") } else { String::new() };
    if !w.known {
        return vec![ceiling, String::from("No growls heard yet"), arrive];
    }
    vec![
        ceiling,
        format!(
            "Growls +1 dB: heard {:+.1} dB.    Sub -1 dB: growls {:+.1} dB.    Sub +1 dB: growls {:+.1} dB",
            w.growl_for_growl_up, w.growl_for_sub_down, w.growl_for_sub_up
        ),
        arrive,
    ]
}

/// Which bar of the pattern the picture is in.
fn pattern_bar() -> usize {
    let len = PAT_LEN.load(Ordering::Relaxed).clamp(1, PAT as u32) as i64;
    PIC_BAR.load(Ordering::Relaxed).rem_euclid(len) as usize
}

/// Empties every box (a held reference stays).
fn clear_boxes() {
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
    for bus in SPREAD.iter() {
        for col in bus.iter() {
            for b in col.iter() {
                b.store(0, Ordering::Relaxed);
            }
        }
    }
    if !REFERENCE_HELD.load(Ordering::Relaxed) {
        REFERENCE.clear();
    }
}

fn clear_cuts(k: usize) {
    for bar in CUT[k].iter() {
        for c in bar.iter() {
            c.store(0, Ordering::Relaxed);
        }
    }
}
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
/// How many fine steps the reference box is moved back so its kick sits on beat 1 too.
static REF_SNAP: AtomicI32 = AtomicI32::new(0);
/// The length of one bar in ms, as `f32` bits, for saying delays in ms.
static BAR_MS: AtomicU32 = AtomicU32::new(0);
/// The longest delay looked for, in fine steps (half a bar: about 860 ms at 140 bpm). A quarter of a bar
/// was too short once the growls carried a 170 ms lookahead on top of the rest of the chain.
const MAX_LAG: usize = FINE / 2;
/// The column being played, for the line that runs across the box.
static PLAYHEAD: AtomicU32 = AtomicU32::new(0);
static PLAYING_AT: AtomicU64 = AtomicU64::new(0);
static REFERENCE_HELD: AtomicBool = AtomicBool::new(false);
/// The timing, once found, is kept: how late each bus is and where the kick sits do not change while the
/// song plays, but working them out afresh in a part without drums moved the whole picture off the beat.
/// `KICK` is where the kick was found; `TIMING_STABLE` counts looks that agreed; `TIMING_REV` goes up when
/// the kept timing changes, so the Master copy saves it with the project.
static TIMING_LOCKED: AtomicBool = AtomicBool::new(false);
static KICK: AtomicI32 = AtomicI32::new(0);
static TIMING_STABLE: AtomicU32 = AtomicU32::new(0);
#[allow(clippy::declare_interior_mutable_const)]
const NO_TIMING: AtomicI32 = AtomicI32::new(i32::MIN);
static TIMING_LAST: [AtomicI32; 6] = [NO_TIMING; 6];
static TIMING_REV: AtomicU32 = AtomicU32::new(0);
/// A press of "Hold reference" in any window, for the copy on the reference track to act on: 1 = hold
/// what it has, 2 = let go and listen again.
static REF_WANT: AtomicU32 = AtomicU32::new(0);
/// "Hold the box": no copy writes into the picture, so it stays as it is when the song moves on.
static FROZEN: AtomicBool = AtomicBool::new(false);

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

/// How the box is drawn.
#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Look {
    #[name = "Who is loudest"]
    Loudest,
    #[name = "Stack against the ceiling"]
    Stack,
    /// The finished mix against the reference, spot by spot.
    #[name = "Gap to the reference"]
    Gap,
    /// The held reference itself.
    #[name = "The reference"]
    Reference,
}

/// After how many bars the cuts repeat.
#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Bars {
    #[name = "1 bar"]
    One,
    #[name = "2 bars"]
    Two,
    #[name = "4 bars"]
    Four,
    #[name = "8 bars"]
    Eight,
}

impl Bars {
    fn count(self) -> u32 {
        match self {
            Bars::One => 1,
            Bars::Two => 2,
            Bars::Four => 4,
            Bars::Eight => 8,
        }
    }
}

#[derive(Params)]
pub struct MixBoxParams {
    #[persist = "editor-state-4"]
    editor_state: Arc<ViziaState>,
    /// The window: whether the details are shown (sets its size).
    pub more: Arc<AtomicBool>,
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
    /// The cuts of the bus this copy sits on (one per cell of every bar of the pattern, then the shift they
    /// were painted at and the length of the pattern), saved with the project.
    #[persist = "cuts"]
    pub cuts: Arc<RwLock<Vec<f32>>>,
    /// The cuts repeat after this many bars. Changing it in any window sets it for the project.
    #[id = "bars"]
    pub bars: EnumParam<Bars>,
    /// Off: this copy leaves what was painted out of its bus alone. Automate it to cut only part of a song.
    #[id = "cuts_on"]
    pub cuts_on: BoolParam,
    /// This copy's bus steps back by up to this much while its sidechain is loud. 0 = off.
    #[id = "give"]
    pub give: FloatParam,
    /// The loudest the sidechain has been, saved with the project so a bounce starts where playing left off.
    #[persist = "top"]
    pub top: Arc<RwLock<Vec<f32>>>,
    #[id = "look"]
    pub look: EnumParam<Look>,
    /// Every copy stops updating the picture (all boxes and lines keep what they show).
    #[id = "freeze"]
    pub freeze: BoolParam,
    /// A Reference copy stops listening and keeps its box.
    /// Older projects held the reference with this switch; it is only read when the project loads.
    #[id = "hold"]
    pub hold: BoolParam,
    /// The Master copy: the kept timing (how late each of the five buses is, where the kick is, kept or not).
    #[persist = "timing"]
    pub timing: Arc<RwLock<Vec<f32>>>,
    /// Whether this copy (on the reference track) holds its reference. Saved with the project.
    #[persist = "held-on"]
    pub held_on: Arc<RwLock<Vec<f32>>>,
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
        let more = Arc::new(AtomicBool::new(false));
        MixBoxParams {
            editor_state: ViziaState::new(|| (900, 512)),
            more,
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
            bars: EnumParam::new("Cuts repeat every", Bars::One),
            cuts_on: BoolParam::new("Cuts on", true),
            give: FloatParam::new("Give way to the sidechain, up to", 0.0, FloatRange::Linear { min: 0.0, max: 9.0 })
                .with_unit(" dB")
                .with_step_size(0.5)
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            top: Arc::new(RwLock::new(vec![UNSET_DB])),
            look: EnumParam::new("Draw", Look::Stack),
            freeze: BoolParam::new("Hold the box", false),
            hold: BoolParam::new("Hold reference", false),
            held_on: Arc::new(RwLock::new(vec![0.0])),
            timing: Arc::new(RwLock::new(vec![0.0; 7])),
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
    /// Steps this copy's bus back while its sidechain is loud.
    give: Option<GiveWay>,
    saved_top: f32,
    give_most: f32,
    /// The copy on the reference track: whether it holds its reference.
    ref_on: bool,
    /// The Master copy: the kept timing it last saved.
    timing_rev_seen: u32,
    /// How this copy's bus is spread over level in the column being played, and which column that is.
    tally: [u32; NB],
    tally_col: usize,
    /// The Master copy: samples at the ceiling and samples in all, in the column being played.
    ceiling_hit: u32,
    ceiling_n: u32,
    last_clear_cuts: [Option<bool>; 2],
    cut_rev_seen: u32,
    saved_shift: i32,
    sample_rate: f32,
    last_clear: Option<bool>,
    was_playing: bool,
}

impl Default for MixBox {
    fn default() -> Self {
        MixBox { params: Arc::new(MixBoxParams::default()), grid: None, grid_c: None, carver: None, give: None, saved_top: UNSET_DB, give_most: 0.0, ref_on: false, timing_rev_seen: 0, tally: [0; NB], tally_col: usize::MAX, ceiling_hit: 0, ceiling_n: 0, last_clear_cuts: [None; 2], cut_rev_seen: u32::MAX, saved_shift: i32::MIN, sample_rate: 44100.0, last_clear: None, was_playing: false }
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
    let mut lag = [0usize; 5];
    if TIMING_LOCKED.load(Ordering::Relaxed) {
        for k in 0..5 {
            lag[k] = LAG[k].load(Ordering::Relaxed).max(0) as usize;
        }
    } else {
        let (d, g, s, o) = (DRUMS.fine(Show::Whole), GROWLS.fine(Show::Whole), SUB.fine(Show::Whole), OTHER.fine(Show::Whole));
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
        KICK.store(kick, Ordering::Relaxed);
        // five seconds of looks that agree (to a step) with drums, growls or bus, and master all playing: keep it
        let now = [lag[0] as i32, lag[1] as i32, lag[2] as i32, lag[3] as i32, lag[4] as i32, kick];
        let same = (0..6).all(|i| (TIMING_LAST[i].load(Ordering::Relaxed) - now[i]).abs() <= 1);
        let full = DRUMS.seen() && MASTER.seen() && (GROWLS.seen() || BUS.seen()) && clock_ms().saturating_sub(PLAYING_AT.load(Ordering::Relaxed)) < 500;
        if same && full {
            if TIMING_STABLE.fetch_add(1, Ordering::Relaxed) + 1 >= 10 {
                TIMING_LOCKED.store(true, Ordering::Relaxed);
                TIMING_REV.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            TIMING_STABLE.store(0, Ordering::Relaxed);
            for i in 0..6 {
                TIMING_LAST[i].store(now[i], Ordering::Relaxed);
            }
        }
    }
    SNAP.store(KICK.load(Ordering::Relaxed) - nudge * (FINE / 8) as i32, Ordering::Relaxed);
    // the reference is laid over the finished mix by its hits (it is a whole mix: no kick to pick out)
    let ref_late = if snap && REFERENCE.seen() && MASTER.seen() {
        let (m, back) = (MASTER.fine(Show::Whole), SNAP.load(Ordering::Relaxed));
        let mut mix = vec![0.0f32; FCELLS];
        for row in 0..BANDS {
            for t in 0..FINE {
                mix[row * FINE + (t as i32 - back).rem_euclid(FINE as i32) as usize] = m[row * FINE + t];
            }
        }
        match_shift(&REFERENCE.fine(Show::Whole), &mix)
    } else {
        0
    };
    REF_SNAP.store(ref_late, Ordering::Relaxed);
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

/// The finished mix against the reference: per cell, how many dB the mix is over (+) or under (-) it, both
/// with their kick on beat 1 and each at its own level. `None` in a cell where neither plays.
fn gap(view: Show) -> Option<([Option<f32>; CELLS], [f32; CELLS], [f32; CELLS])> {
    // only against a held reference: one that is still listening is whatever its track last played
    if !MASTER.seen() || !REFERENCE.seen() || !REFERENCE_HELD.load(Ordering::Relaxed) {
        return None;
    }
    let m = MASTER.power(view, -SNAP.load(Ordering::Relaxed));
    let r = REFERENCE.power(view, -REF_SNAP.load(Ordering::Relaxed));
    let mut out = [None; CELLS];
    for i in 0..CELLS {
        if m[i].max(r[i]) > 1e-5 {
            out[i] = Some((to_db(m[i].max(1e-9)) - to_db(r[i].max(1e-9))).clamp(-24.0, 24.0));
        }
    }
    Some((out, m, r))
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
fn lines(p: &MixBoxParams, weighed: &[String]) -> [String; 12] {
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
    let seen = if FROZEN.load(Ordering::Relaxed) { format!("{seen}. THE BOX IS HELD: nothing updates until Hold the box is switched off") } else { seen };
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
            "Timing {}: drums {:.0} ms, growls {:.0} ms, sub {:.0} ms ahead of the master; picture moved back {snap:.0} ms (kick on beat 1)",
            if TIMING_LOCKED.load(Ordering::Relaxed) { "kept (Line up again redoes it)" } else { "settling: play the drop for five seconds" },
            ms(0),
            ms(1),
            ms(2)
        )
    };
    let len = PAT_LEN.load(Ordering::Relaxed).clamp(1, PAT as u32) as usize;
    let cut_of = |k: usize| {
        let (mut n, mut deep) = (0, 0.0f32);
        for bar in CUT[k].iter().take(len) {
            for c in bar.iter() {
                let v = f32::from_bits(c.load(Ordering::Relaxed));
                if v < 0.0 {
                    n += 1;
                    deep = deep.min(v);
                }
            }
        }
        if n == 0 {
            String::from("nothing")
        } else {
            format!("{n} spots, deepest {:.0} dB", -deep)
        }
    };
    let last = LAST_PAINT.load(Ordering::Relaxed) as usize;
    let last = if last < 2 * PAT * CELLS {
        let (k, bar, i) = (last / (PAT * CELLS), last / CELLS % PAT, last % CELLS);
        let v = f32::from_bits(CUT[k][bar][i].load(Ordering::Relaxed));
        format!(" Last: {} {}, column {}: {:.0} dB.", if k == 0 { "growls" } else { "sub" }, ROW_NAMES[i / COLS], i % COLS + 1, -v)
    } else {
        String::new()
    };
    let pattern = if len == 1 {
        String::from("the same in every bar")
    } else {
        format!("bar {} of {} shown (song bar {})", pattern_bar() + 1, len, PIC_BAR.load(Ordering::Relaxed) + 1)
    };
    let carving = format!("Carved out, {pattern}: growls {}; sub {}.{last} Shift or right click puts a spot back", cut_of(0), cut_of(1));
    // what is under the mouse, as the buses leave, and what the master does with it
    let hover = HOVER.load(Ordering::Relaxed) as usize;
    let under = if hover < CELLS {
        let (row, col) = (hover / COLS, hover % COLS);
        let level = |x: f32| if x > 1e-9 { format!("{:.0}", to_db(x)) } else { String::from("none") };
        let sent = pic.d[hover] + pic.g[hover] + pic.s[hover] + pic.o[hover];
        let master = if !MASTER.seen() || sent <= 1e-9 || pic.m[hover] <= 1e-9 {
            String::new()
        } else {
            let l = to_db(sent) - to_db(pic.m[hover]);
            if l >= 0.5 {
                format!(" Master takes {l:.1} dB.")
            } else {
                String::from(" All fits.")
            }
        };
        let against = match gap(view) {
            Some((g, _, _)) => match g[hover] {
                Some(x) => format!(" Reference: {x:+.1} dB"),
                None => String::new(),
            },
            None => String::new(),
        };
        format!(
            "Here ({}, beat {} + {}/12): drums {}, growls {}, sub {}, other {} dB.{master}{against}",
            ROW_NAMES[row],
            col / 12 + 1,
            col % 12,
            level(pic.d[hover]),
            level(pic.g[hover]),
            level(pic.s[hover]),
            level(pic.o[hover])
        )
    } else {
        match p.carve.value() {
            Carve::Off => String::from("Point at a spot in the box to read it. To cut: set Carve to Growls or Sub, then click spots"),
            Carve::Growls => String::from("Carving the growls: click a spot to take 3 dB out, drag to paint, right-click to put it back"),
            Carve::Sub => String::from("Carving the sub: click a spot to take 3 dB out, drag to paint, right-click to put it back"),
        }
    };
    let depth = f32::from_bits(GIVE_DEPTH.load(Ordering::Relaxed));
    let who = match GIVE_ROLE.load(Ordering::Relaxed) {
        1 => "growls",
        2 => "sub",
        3 => "other bus",
        _ => "",
    };
    let running = clock_ms().saturating_sub(GIVE_AT.load(Ordering::Relaxed)) < 1000;
    let rule = if depth <= 0.0 || who.is_empty() {
        String::from("Rule: off. On the sub's copy, feed the growls to the sidechain and set \"Give way\": the sub then steps back only while the growls are loud")
    } else if !GIVE_KEYED.load(Ordering::Relaxed) {
        format!("Rule: the {who} would give way by up to {depth:.1} dB, but nothing arrives on that copy's sidechain")
    } else if !running {
        format!("Rule: the {who} gives way to its sidechain by up to {depth:.1} dB (the song is stopped)")
    } else {
        format!(
            "Rule: the {who} gives way to its sidechain by up to {depth:.1} dB. Now {:.1} dB, most lately {:.1} dB",
            f32::from_bits(GIVE_NOW.load(Ordering::Relaxed)),
            f32::from_bits(GIVE_MOST.load(Ordering::Relaxed))
        )
    };
    let part = |i: usize| weighed.get(i).cloned().unwrap_or_default();
    let reference_line = match gap(view) {
        None if REFERENCE_HELD.load(Ordering::Relaxed) => String::from("Reference: held. Play your drop to compare"),
        None if REFERENCE.seen() => String::from("Reference: listening. Play the reference track's drop, then press Hold reference"),
        None => String::from("Reference: none. Needs a Mix Box set to \"Reference\" on your reference track; play its drop, then press Hold reference"),
        Some((_, mine, theirs)) => {
            let (all_m, all_r): (f32, f32) = (mine.iter().sum(), theirs.iter().sum());
            let (mut under_row, mut over_row) = ((0usize, 0.0f32), (0usize, 0.0f32));
            for row in 0..BANDS {
                let a: f32 = mine[row * COLS..(row + 1) * COLS].iter().sum();
                let b: f32 = theirs[row * COLS..(row + 1) * COLS].iter().sum();
                if a.max(b) > 0.01 * all_m.max(all_r) {
                    let d = to_db(a.max(1e-9)) - to_db(b.max(1e-9));
                    if d < under_row.1 {
                        under_row = (row, d);
                    }
                    if d > over_row.1 {
                        over_row = (row, d);
                    }
                }
            }
            let under = if under_row.1 < -0.05 { format!("    Furthest under: {} {:.1} dB.", ROW_NAMES[under_row.0], -under_row.1) } else { String::from("    Under it in no row.") };
            let over = if over_row.1 > 0.05 { format!("    Furthest over: {} {:.1} dB", ROW_NAMES[over_row.0], over_row.1) } else { String::new() };
            format!("Reference: whole mix {:+.1} dB.{under}{over}", to_db(all_m.max(1e-9)) - to_db(all_r.max(1e-9)))
        }
    };
    // the first four are always shown, the rest only with Details
    [part(0), part(1), reference_line, under, hit, run, lost_line, timing, part(2), rule, carving, seen]
}

#[derive(Lens)]
struct Data {
    params: Arc<MixBoxParams>,
    lines: Vec<String>,
    tick: u64,
    /// Where the two "clear cuts" switches stood at the last look: a change is one press.
    clear_seen: [bool; 2],
    /// The pattern length this window last showed: a change sets it for the project.
    bars_seen: u32,
    /// What the moves are worth, as last worked out.
    weighed: Vec<String>,
    /// Where "Hold the box" stood at the last look: a change sets it for every copy.
    freeze_seen: bool,
    /// Whether the details are shown.
    more: bool,
    /// Whether a reference is held (for the button's name).
    ref_held: bool,
}

enum Msg {
    Tick,
    More,
    /// "Hold reference" / "Release reference".
    HoldRef,
    /// "Line up again": the kept timing is dropped and worked out afresh.
    LineUp,
    /// The three "clear" buttons: growl cuts, sub cuts, every box.
    ClearCuts(usize),
    ClearBoxes,
}

impl Model for Data {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|e, _| match e {
            Msg::More => {
                self.more = !self.more;
                self.params.more.store(self.more, Ordering::Relaxed);
            }
            Msg::ClearCuts(k) => {
                clear_cuts(*k);
                LAST_PAINT.store(u32::MAX, Ordering::Relaxed);
                CUT_REV.fetch_add(1, Ordering::Relaxed);
            }
            Msg::ClearBoxes => clear_boxes(),
            Msg::LineUp => {
                TIMING_LOCKED.store(false, Ordering::Relaxed);
                TIMING_STABLE.store(0, Ordering::Relaxed);
                TIMING_REV.fetch_add(1, Ordering::Relaxed);
            }
            Msg::HoldRef => REF_WANT.store(if REFERENCE_HELD.load(Ordering::Relaxed) { 2 } else { 1 }, Ordering::Relaxed),
            Msg::Tick => {
                self.tick = self.tick.wrapping_add(1);
                // the "clear cuts" switches also work while nothing plays (the audio side only looks
                // while it is being run)
                for (k, now) in [(0usize, self.params.clear_g.value()), (1usize, self.params.clear_s.value())] {
                    if now != self.clear_seen[k] {
                        self.clear_seen[k] = now;
                        clear_cuts(k);
                        LAST_PAINT.store(u32::MAX, Ordering::Relaxed);
                        CUT_REV.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let freeze = self.params.freeze.value();
                if freeze != self.freeze_seen {
                    self.freeze_seen = freeze;
                    FROZEN.store(freeze, Ordering::Relaxed);
                }
                let bars = self.params.bars.value().count();
                if bars != self.bars_seen {
                    self.bars_seen = bars;
                    PAT_LEN.store(bars, Ordering::Relaxed);
                    CUT_REV.fetch_add(1, Ordering::Relaxed);
                }
                if self.tick % 10 == 0 {
                    line_up(self.params.snap.value(), self.params.nudge.value());
                }
                if self.tick % 20 == 5 {
                    self.weighed = weigh();
                }
                if self.tick % 6 == 0 {
                    let held = REFERENCE_HELD.load(Ordering::Relaxed);
                    if held != self.ref_held {
                        self.ref_held = held;
                    }
                    let l = lines(&self.params, &self.weighed).to_vec();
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
        let bar = pattern_bar();
        let cell = &CUT[k][bar][row * COLS + col];
        let old = f32::from_bits(cell.load(Ordering::Relaxed));
        let new = if erase { 0.0 } else { (old - params.cut_step.value()).max(-MAX_CUT_DB) };
        cell.store(new.to_bits(), Ordering::Relaxed);
        // a press with Ctrl held sets the whole row to it (this bus out of that range for the whole bar),
        // with Alt held the whole column (out of that moment in every range)
        if press && cx.modifiers().command() {
            for c in 0..COLS {
                CUT[k][bar][row * COLS + c].store(new.to_bits(), Ordering::Relaxed);
            }
        } else if press && cx.modifiers().alt() {
            for r in 0..BANDS {
                CUT[k][bar][r * COLS + col].store(new.to_bits(), Ordering::Relaxed);
            }
        }
        LAST_PAINT.store((k * PAT * CELLS + bar * CELLS + row * COLS + col) as u32, Ordering::Relaxed);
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
                let b = cx.cache.get_bounds(cx.current());
                let (x, y) = (cx.mouse().cursorx, cx.mouse().cursory);
                if b.w > 0.0 && b.h > 0.0 && x >= b.x && y >= b.y && x < b.x + b.w && y < b.y + b.h {
                    let col = ((((x - b.x) / b.w) * COLS as f32) as usize).min(COLS - 1);
                    let row = BANDS - 1 - ((((y - b.y) / b.h) * BANDS as f32) as usize).min(BANDS - 1);
                    HOVER.store((row * COLS + col) as u32, Ordering::Relaxed);
                }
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

        if self.reference || params.look.value() == Look::Reference {
            // every spot against the reference's own loudest spot: 30 dB from dark to full, as a bar that
            // fills the cell from the bottom, so loud and quiet read at a glance (plain grey cells all looked alike)
            let r = db_of(&REFERENCE.power(view, -REF_SNAP.load(Ordering::Relaxed)));
            let top = r.iter().cloned().fold(SILENT, f32::max);
            for row in 0..BANDS {
                for col in 0..COLS {
                    let a = ((r[row * COLS + col] - (top - 30.0)) / 30.0).clamp(0.0, 1.0);
                    if a > 0.02 && top > SILENT {
                        let (x, y) = cell(row, col);
                        let h = (ch - 1.0) * a;
                        fill(canvas, x + 0.5, y + 0.5 + (ch - 1.0) - h, cw - 1.0, h, vg::Color::rgbaf(0.93, 0.80, 0.42, 0.35 + 0.65 * a));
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
            let sent = picture(view, false);
            let loss = master_loss(&sent);
            let stack = params.look.value() == Look::Stack;
            let gaps = if params.look.value() == Look::Gap { Some(gap(view)) } else { None };
            for row in 0..BANDS {
                for col in 0..COLS {
                    let i = row * COLS + col;
                    let (x, y) = cell(row, col);
                    if let Some(gaps) = &gaps {
                        // green: the mix is over the reference here; red: under it. Full colour at 9 dB
                        if let Some((g, _, _)) = gaps {
                            if let Some(d) = g[i] {
                                let a = (d.abs() / 9.0).clamp(0.0, 1.0);
                                let color = if d >= 0.0 { (0.25, 0.80, 0.50) } else { (0.95, 0.25, 0.32) };
                                if a > 0.03 {
                                    fill(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, vg::Color::rgbaf(color.0, color.1, color.2, a));
                                }
                            }
                        }
                        continue;
                    }
                    if stack {
                        // the spot is a container whose top is full scale. It is filled as far as the master
                        // lets the mix through, split by who sent how much; what the master throws away sits
                        // on top in red
                        let parts = [(sent.d[i], (0.20, 0.55, 0.93)), (sent.s[i], (0.0, 0.72, 0.58)), (sent.g[i], (0.96, 0.45, 0.19)), (sent.o[i], (0.62, 0.53, 0.94))];
                        let total: f32 = parts.iter().map(|p| p.0).sum();
                        if total > 1e-9 {
                            let over = loss.as_ref().map_or(0.0, |l| l[i].max(0.0));
                            let through = if MASTER.seen() && sent.m[i] > 1e-9 { to_db(sent.m[i]) } else { to_db(total) };
                            let full = ch - 1.0;
                            let fit = ((through + 42.0) / 42.0).clamp(0.0, 1.0) * full;
                            let mut top = y + 0.5 + full;
                            for (power, color) in parts {
                                let h = fit * power / total;
                                if h >= 0.4 {
                                    top -= h;
                                    fill(canvas, x + 0.5, top, cw - 1.0, h, vg::Color::rgbaf(color.0, color.1, color.2, 0.95));
                                }
                            }
                            let red = (over / 42.0 * full).min(full - fit).max(0.0);
                            if over >= 0.5 && fit > 0.0 {
                                let red = red.max(1.5).min((full - fit).max(1.5));
                                fill(canvas, x + 0.5, y + 0.5 + full - fit - red, cw - 1.0, red, vg::Color::rgbaf(0.95, 0.22, 0.25, 1.0));
                            }
                        }
                        if m.hit[i] {
                            frame(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, 1.5, vg::Color::rgbaf(1.0, 1.0, 1.0, 0.85));
                        } else if m.run[i] {
                            frame(canvas, x + 0.5, y + 0.5, cw - 1.0, ch - 1.0, 1.5, vg::Color::rgbaf(0.98, 0.78, 0.20, 1.0));
                        }
                        continue;
                    }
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
            let bar = pattern_bar();
            for (k, edge) in [(0usize, (1.0, 0.80, 0.55)), (1usize, (0.55, 1.0, 0.88))] {
                for row in 0..BANDS {
                    for col in 0..COLS {
                        let c = f32::from_bits(CUT[k][bar][row * COLS + col].load(Ordering::Relaxed));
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

        // along the top: who holds the mix against the ceiling in that column, brighter the more of the time
        if !self.reference {
            fill(canvas, b.x, b.y, b.w, 8.0, vg::Color::rgbaf(0.09, 0.09, 0.10, 1.0));
            for col in 0..COLS {
                let color = match CAUSE[col].load(Ordering::Relaxed) {
                    0 => (0.20, 0.55, 0.93),
                    1 => (0.96, 0.45, 0.19),
                    2 => (0.0, 0.72, 0.58),
                    _ => continue,
                };
                let share = f32::from_bits(PREDICTED[col].load(Ordering::Relaxed)).clamp(0.0, 1.0);
                fill(canvas, b.x + col as f32 * cw + 0.5, b.y, cw - 1.0, 6.0, vg::Color::rgbaf(color.0, color.1, color.2, 0.35 + 0.65 * (share * 2.0).min(1.0)));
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

const ROW_H: f32 = 30.0;
const BOX_W: f32 = 768.0;
const LABEL_W: f32 = 70.0;

/// A box with the names of its rows in front of it, highest row on top.
fn labelled_box(cx: &mut Context, reference: bool) {
    HStack::new(cx, |cx| {
        VStack::new(cx, |cx| {
            for row in (0..BANDS).rev() {
                Label::new(cx, ROW_NAMES[row]).class("sub").height(Pixels(ROW_H)).width(Pixels(LABEL_W)).child_top(Stretch(1.0)).child_bottom(Stretch(1.0));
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
        Label::new(cx, label).class("plabel").width(Pixels(190.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(170.0));
    })
    .height(Pixels(30.0))
    .width(Pixels(380.0))
    .col_between(Pixels(8.0));
}

/// A setting with a short name in front, for the row of main controls.
fn pick<P, FMap>(cx: &mut Context, label: &str, label_w: f32, slider_w: f32, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<MixBoxParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(label_w));
        ParamSlider::new(cx, Data::params, map).width(Pixels(slider_w));
    })
    .height(Pixels(30.0))
    .width(Pixels(label_w + slider_w + 6.0))
    .col_between(Pixels(6.0));
}

/// A plain push button. The toolkit's own button kept hold of the mouse after one press (seen in Live:
/// every later click anywhere in the window pressed it again), so this one acts on the press and holds nothing.
struct Tap {
    action: Box<dyn Fn(&mut EventContext)>,
}

impl Tap {
    fn new<A, C, V>(cx: &mut Context, action: A, content: C) -> Handle<Self>
    where
        A: 'static + Fn(&mut EventContext),
        C: FnOnce(&mut Context) -> Handle<V>,
        V: 'static + View,
    {
        Self { action: Box::new(action) }.build(cx, move |cx| {
            (content)(cx).hoverable(false);
        })
    }
}

impl View for Tap {
    fn element(&self) -> Option<&'static str> {
        Some("button")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|window_event, meta| {
            if let WindowEvent::MouseDown(MouseButton::Left) = window_event {
                (self.action)(cx);
                meta.consume();
            }
        });
    }
}

fn section(cx: &mut Context, name: &str) {
    Label::new(cx, name).class("section").height(Pixels(20.0)).top(Pixels(8.0));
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
        aux_input_ports: &[new_nonzero_u32(2)],
        names: PortNames { layout: None, main_input: None, main_output: None, aux_inputs: &["Give way to"], aux_outputs: &[] },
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
            assets::register_noto_sans_regular(cx);
            let _ = cx.add_stylesheet(include_style!("src/theme.css"));
            if params.freeze.value() {
                FROZEN.store(true, Ordering::Relaxed);
            }
            assets::register_noto_sans_light(cx);
            assets::register_noto_sans_thin(cx);
            Data { params: params.clone(), lines: lines(&params, &[]).to_vec(), tick: 0, weighed: Vec::new(), freeze_seen: params.freeze.value(), more: params.more.load(Ordering::Relaxed), ref_held: REFERENCE_HELD.load(Ordering::Relaxed), clear_seen: [params.clear_g.value(), params.clear_s.value()], bars_seen: params.bars.value().count() }.build(cx);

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
                HStack::new(cx, |cx| {
                    Label::new(cx, "Mix Box").class("title").width(Pixels(110.0));
                    Label::new(cx, "blue drums  ·  green sub  ·  orange growl  ·  violet other  ·  red: the master throws it away  ·  top strip: who holds the ceiling")
                        .class("sub")
                        .top(Pixels(11.0));
                })
                .height(Pixels(36.0));
                // one window size: Details swaps the box for the readings and settings
                Binding::new(cx, Data::more, |cx, more| {
                    if !more.get(cx) {
                        VStack::new(cx, |cx| {
                            labelled_box(cx, false);
                            HStack::new(cx, |cx| {
                                Label::new(cx, "").width(Pixels(LABEL_W + 6.0));
                                for beat in ["beat 1", "beat 2", "beat 3", "beat 4"] {
                                    Label::new(cx, beat).class("sub").width(Pixels(BOX_W / 4.0));
                                }
                            })
                            .height(Pixels(20.0));
                            for i in 0..4 {
                                Label::new(cx, Data::lines.map(move |l| l.get(i).cloned().unwrap_or_default())).class("read").height(Pixels(24.0)).width(Pixels(860.0));
                            }
                        })
                        .height(Pixels(ROW_H * BANDS as f32 + 20.0 + 96.0 + 16.0));
                    } else {
                        VStack::new(cx, |cx| {
                            section(cx, "MORE READINGS");
                            for i in 4..12 {
                                Label::new(cx, Data::lines.map(move |l| l.get(i).cloned().unwrap_or_default())).class("sub").height(Pixels(20.0)).width(Pixels(860.0));
                            }
                            section(cx, "SETTINGS");
                            HStack::new(cx, |cx| {
                                setting(cx, "Drums ahead at the hit", |p| &p.margin);
                                setting(cx, "Drums ahead in the run-up", |p| &p.runup);
                            })
                            .height(Pixels(30.0))
                            .col_between(Pixels(20.0));
                            HStack::new(cx, |cx| {
                                setting(cx, "Give way to the sidechain by", |p| &p.give);
                                setting(cx, "Move the picture (half beats)", |p| &p.nudge);
                            })
                            .height(Pixels(30.0))
                            .col_between(Pixels(20.0));
                            HStack::new(cx, |cx| {
                                setting(cx, "Carve", |p| &p.carve);
                                setting(cx, "Cut per click", |p| &p.cut_step);
                            })
                            .height(Pixels(30.0))
                            .col_between(Pixels(20.0));
                            HStack::new(cx, |cx| {
                                setting(cx, "Cuts repeat every", |p| &p.bars);
                                ParamButton::new(cx, Data::params, |p| &p.cuts_on).with_label("Cuts on (this copy)").width(Pixels(170.0)).top(Pixels(3.0));
                                Tap::new(cx, |cx| cx.emit(Msg::LineUp), |cx| Label::new(cx, "Line up again")).width(Pixels(130.0)).top(Pixels(3.0));
                            })
                            .height(Pixels(30.0))
                            .col_between(Pixels(20.0));
                            HStack::new(cx, |cx| {
                                Tap::new(cx, |cx| cx.emit(Msg::ClearCuts(0)), |cx| Label::new(cx, "Clear growl cuts")).width(Pixels(150.0));
                                Tap::new(cx, |cx| cx.emit(Msg::ClearCuts(1)), |cx| Label::new(cx, "Clear sub cuts")).width(Pixels(150.0));
                                Tap::new(cx, |cx| cx.emit(Msg::ClearBoxes), |cx| Label::new(cx, "Clear all boxes")).width(Pixels(150.0));
                                ParamButton::new(cx, Data::params, |p| &p.snap).with_label("Kick on beat 1").width(Pixels(150.0));
                                ParamButton::new(cx, Data::params, |p| &p.ceil).with_label("After the ceiling").width(Pixels(150.0));
                            })
                            .height(Pixels(30.0))
                            .top(Pixels(6.0))
                            .col_between(Pixels(14.0));
                        })
                        .height(Pixels(ROW_H * BANDS as f32 + 20.0 + 96.0 + 16.0));
                    }
                });
                HStack::new(cx, |cx| {
                    pick(cx, "This is", 50.0, 190.0, |p| &p.role);
                    pick(cx, "Draw", 36.0, 190.0, |p| &p.look);
                    pick(cx, "Show", 38.0, 100.0, |p| &p.view);
                })
                .height(Pixels(30.0))
                .top(Pixels(8.0))
                .col_between(Pixels(14.0));
                HStack::new(cx, |cx| {
                    pick(cx, "Carve", 50.0, 190.0, |p| &p.carve);
                    Tap::new(cx, |cx| cx.emit(Msg::HoldRef), |cx| Label::new(cx, Data::ref_held.map(|h| if *h { "Release reference" } else { "Hold reference" }))).top(Pixels(3.0)).width(Pixels(150.0));
                    ParamButton::new(cx, Data::params, |p| &p.freeze).with_label("Hold the box").width(Pixels(110.0)).top(Pixels(3.0));
                    Tap::new(cx, |cx| cx.emit(Msg::More), |cx| Label::new(cx, Data::more.map(|m| if *m { "Back" } else { "Details" }))).top(Pixels(3.0)).width(Pixels(80.0));
                })
                .height(Pixels(30.0))
                .top(Pixels(4.0))
                .col_between(Pixels(14.0));
            })
            .class("root")
            .child_left(Pixels(14.0))
            .child_right(Pixels(14.0))
            .child_top(Pixels(8.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, _context: &mut impl InitContext<Self>) -> bool {
        self.sample_rate = buffer_config.sample_rate;
        self.grid = Some(Grid::new(buffer_config.sample_rate));
        self.grid_c = Some(Grid::new(buffer_config.sample_rate));
        self.carver = Some(Carver::new(buffer_config.sample_rate));
        let mut give = GiveWay::new(buffer_config.sample_rate);
        if let Ok(top) = self.params.top.read() {
            if let Some(t) = top.first() {
                give.set_top_db(*t);
                self.saved_top = *t;
            }
        }
        self.give = Some(give);
        // the cuts of this copy's bus come back with the project
        let owner = match self.params.role.value() {
            Role::Growls => Some(0usize),
            Role::Sub => Some(1usize),
            _ => None,
        };
        if let Ok(mut cuts) = self.params.cuts.write() {
            if cuts.len() == CELLS + 1 {
                // a project from before the cuts had bars: what it has is bar 1 of a one bar pattern
                let shift = cuts[CELLS];
                cuts.truncate(CELLS);
                cuts.resize(PAT * CELLS, 0.0);
                cuts.push(shift);
                cuts.push(1.0);
            } else if cuts.len() != PAT * CELLS + 2 {
                cuts.clear();
                cuts.resize(PAT * CELLS + 2, 0.0);
                cuts[PAT * CELLS + 1] = 1.0;
            }
            // the copy on a carved bus is the keeper of that bus's cuts: what it has saved (nothing, for a
            // new copy or an older project) replaces whatever another project left behind in this session
            if let Some(k) = owner {
                for bar in 0..PAT {
                    for i in 0..CELLS {
                        CUT[k][bar][i].store(cuts[bar * CELLS + i].min(0.0).to_bits(), Ordering::Relaxed);
                    }
                }
                if cuts[..PAT * CELLS].iter().any(|c| *c < 0.0) {
                    CUT_SHIFT[k].store(cuts[PAT * CELLS] as i32, Ordering::Relaxed);
                    SHIFT_SET[k].store(true, Ordering::Relaxed);
                }
                PAT_LEN.store((cuts[PAT * CELLS + 1] as u32).clamp(1, PAT as u32), Ordering::Relaxed);
                LAST_PAINT.store(u32::MAX, Ordering::Relaxed);
                CUT_REV.fetch_add(1, Ordering::Relaxed);
            }
        }
        // a held reference comes back with the project
        // the Master copy brings the kept timing back with the project
        if self.params.role.value() == Role::Master {
            if let Ok(t) = self.params.timing.read() {
                if t.len() == 7 && t[6] > 0.5 {
                    for k in 0..5 {
                        LAG[k].store(t[k] as i32, Ordering::Relaxed);
                    }
                    KICK.store(t[5] as i32, Ordering::Relaxed);
                    TIMING_LOCKED.store(true, Ordering::Relaxed);
                }
            }
            self.timing_rev_seen = TIMING_REV.load(Ordering::Relaxed);
        }
        self.ref_on = self.params.hold.value() || self.params.held_on.read().map(|h| h.first().map_or(false, |v| *v > 0.5)).unwrap_or(false);
        if self.params.role.value() == Role::Reference && self.ref_on {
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

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(grid) = &mut self.grid else { return ProcessStatus::Normal };
        let Some(grid_c) = &mut self.grid_c else { return ProcessStatus::Normal };
        let role = self.params.role.value();

        // a switch that changed since the last block is one press; the first block only notes where it stands
        let c = self.params.clear.value();
        if let Some(prev) = self.last_clear {
            if prev != c {
                clear_boxes();
            }
        }
        self.last_clear = Some(c);

        if role == Role::Master {
            let rev = TIMING_REV.load(Ordering::Relaxed);
            if rev != self.timing_rev_seen {
                if let Ok(mut t) = self.params.timing.try_write() {
                    if t.len() == 7 {
                        for k in 0..5 {
                            t[k] = LAG[k].load(Ordering::Relaxed) as f32;
                        }
                        t[5] = KICK.load(Ordering::Relaxed) as f32;
                        t[6] = if TIMING_LOCKED.load(Ordering::Relaxed) { 1.0 } else { 0.0 };
                        self.timing_rev_seen = rev;
                    }
                }
            }
        }
        if role == Role::Reference {
            let was = self.ref_on;
            match REF_WANT.swap(0, Ordering::Relaxed) {
                1 => self.ref_on = true,
                2 => self.ref_on = false,
                _ => {}
            }
            if self.ref_on != was {
                if let Ok(mut on) = self.params.held_on.try_write() {
                    if let Some(v) = on.first_mut() {
                        *v = if self.ref_on { 1.0 } else { 0.0 };
                    }
                }
            }
            REFERENCE_HELD.store(self.ref_on, Ordering::Relaxed);
        }
        let hold = self.ref_on;

        // the two "clear cuts" switches work from any copy
        for (k, now) in [(0usize, self.params.clear_g.value()), (1usize, self.params.clear_s.value())] {
            if let Some(prev) = self.last_clear_cuts[k] {
                if prev != now {
                    clear_cuts(k);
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
                    if cuts.len() == PAT * CELLS + 2 {
                        for bar in 0..PAT {
                            for i in 0..CELLS {
                                cuts[bar * CELLS + i] = f32::from_bits(CUT[k][bar][i].load(Ordering::Relaxed));
                            }
                        }
                        cuts[PAT * CELLS] = shift as f32;
                        cuts[PAT * CELLS + 1] = PAT_LEN.load(Ordering::Relaxed) as f32;
                        self.cut_rev_seen = rev;
                        self.saved_shift = shift;
                    }
                }
            }
        }

        let transport = context.transport();
        let (playing, pos, tempo) = (transport.playing, transport.pos_beats(), transport.tempo);
        let bar = (transport.time_sig_numerator.unwrap_or(4).max(1) as f64 * 4.0 / transport.time_sig_denominator.unwrap_or(4).max(1) as f64).max(0.25);
        // the Master copy says which bar of the song the picture is in. While the song plays the picture
        // runs behind the song's clock by what the tracks delay it; stopped, it is the bar the playhead is in
        if role == Role::Master {
            if let Some(pos) = pos {
                let late = if playing { SNAP.load(Ordering::Relaxed) as i64 } else { 0 };
                let steps = (pos / bar * FINE as f64).floor() as i64 - late;
                PIC_BAR.store(steps.div_euclid(FINE as i64), Ordering::Relaxed);
            }
        }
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
        let pattern = PAT_LEN.load(Ordering::Relaxed).clamp(1, PAT as u32) as i64;
        let cuts_on = self.params.cuts_on.value();
        // the rule: a bus copy steps back while whatever is on its sidechain is loud
        let gives = matches!(role, Role::Growls | Role::Sub | Role::Other);
        let depth = if gives { self.params.give.value() } else { 0.0 };
        let side = aux.inputs.first().map(|b| b.as_slice_immutable()).filter(|sc| !sc.is_empty() && sc[0].len() >= n);
        // where this copy's column sits in the picture
        let tally_bus = match role {
            Role::Drums => Some(0usize),
            Role::Growls => Some(1),
            Role::Sub => Some(2),
            Role::Other => Some(3),
            _ => None,
        };
        let frozen = FROZEN.load(Ordering::Relaxed);
        let tally_shift = match tally_bus {
            Some(k) => shift_of(k),
            None => -SNAP.load(Ordering::Relaxed),
        };
        for i in 0..n {
            let here = pos + i as f64 * step;
            let col = step_at(here, bar);
            // what this copy takes out of its bus goes first, so the box shows the bus as it now is
            let (mut l, mut r) = (main[0][i], main[right][i]);
            let mut changed = false;
            if let (true, Some(give), Some(sc)) = (gives, self.give.as_mut(), side.as_ref()) {
                let v = give.run(sc[0][i], sc[if sc.len() > 1 { 1 } else { 0 }][i], depth);
                if v != 1.0 {
                    l *= v;
                    r *= v;
                    changed = true;
                }
            }
            if let (Some((k, _)), Some(carver)) = (owner, self.carver.as_mut()) {
                if i % 16 == 0 {
                    // three steps (13 ms) early: the cut takes a few ms to come in, and on distructo a
                    // painted cell was otherwise heard about a third of a column late
                    let pic = (here / bar).floor() as i64 * FINE as i64 + col as i64 + shift as i64 + 3;
                    let pb = pic.div_euclid(FINE as i64).rem_euclid(pattern) as usize;
                    let p = pic.rem_euclid(FINE as i64) as usize / SUBS;
                    let mut want = [0.0f32; BANDS];
                    if cuts_on {
                        for b in 0..BANDS {
                            want[b] = f32::from_bits(CUT[k][pb][b * COLS + p].load(Ordering::Relaxed));
                        }
                    }
                    carver.want(&want);
                }
                let (a, b) = carver.run(l, r);
                l = a;
                r = b;
                changed = true;
            }
            if changed {
                main[0][i] = l;
                if right == 1 {
                    main[1][i] = r;
                }
            }
            let tc = (col as i32 + tally_shift).rem_euclid(FINE as i32) as usize / SUBS;
            if tc != self.tally_col {
                if self.tally_col < COLS && !frozen {
                    // each bar counts a quarter: what a move is worth differs from bar to bar (on distructo the
                    // first bar of every four reads about 0.3 dB lower), so one bar alone made the lines jump
                    if let Some(k) = tally_bus {
                        let cells = &SPREAD[k][self.tally_col];
                        let had: u64 = cells.iter().map(|c| c.load(Ordering::Relaxed) as u64).sum();
                        for b in 0..NB {
                            let new = self.tally[b] * 4;
                            let v = if had > 0 { (3 * cells[b].load(Ordering::Relaxed) + new) / 4 } else { new };
                            cells[b].store(v, Ordering::Relaxed);
                        }
                    } else if role == Role::Master && self.ceiling_n > 0 {
                        let new = self.ceiling_hit as f32 / self.ceiling_n as f32;
                        let old = f32::from_bits(AT_CEILING[self.tally_col].load(Ordering::Relaxed));
                        let v = if old > 0.0 && old.is_finite() { 0.75 * old + 0.25 * new } else { new };
                        AT_CEILING[self.tally_col].store(v.to_bits(), Ordering::Relaxed);
                    }
                }
                self.tally = [0; NB];
                self.ceiling_hit = 0;
                self.ceiling_n = 0;
                self.tally_col = tc;
            }
            if tally_bus.is_some() {
                self.tally[budget::bin(l)] += 1;
                self.tally[budget::bin(r)] += 1;
            } else if role == Role::Master {
                self.ceiling_n += 2;
                self.ceiling_hit += (l.abs() >= 0.999) as u32 + (r.abs() >= 0.999) as u32;
            }
            // each bar counts half, so the box settles in a few bars and still follows a change. With cuts
            // that differ from bar to bar the box shows the bar just played, unmixed with the one before
            let fresh = slot.seen() && pattern == 1;
            if let (Some(done), false) = (grid.push(l, r, col), frozen) {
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
                if let (Some(done), false) = (grid_c.push(l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0), col), frozen) {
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
        if gives {
            let mine = match role {
                Role::Growls => 1,
                Role::Sub => 2,
                _ => 3,
            };
            if let (true, Some(give)) = (depth > 0.0, self.give.as_ref()) {
                let cut = give.now_db();
                self.give_most = cut.max(self.give_most - n as f32 / self.sample_rate);
                GIVE_DEPTH.store(depth.to_bits(), Ordering::Relaxed);
                GIVE_NOW.store(cut.to_bits(), Ordering::Relaxed);
                GIVE_MOST.store(self.give_most.to_bits(), Ordering::Relaxed);
                GIVE_ROLE.store(mine, Ordering::Relaxed);
                GIVE_KEYED.store(give.top_db() > UNSET_DB + 50.0, Ordering::Relaxed);
                GIVE_AT.store(now, Ordering::Relaxed);
            } else if GIVE_ROLE.load(Ordering::Relaxed) == mine {
                GIVE_DEPTH.store(0, Ordering::Relaxed);
            }
            // the loudest the sidechain has been goes into the project file
            if let Some(give) = self.give.as_ref() {
                let top = give.top_db();
                if (top - self.saved_top).abs() > 0.1 {
                    if let Ok(mut kept) = self.params.top.try_write() {
                        if let Some(t) = kept.first_mut() {
                            *t = top;
                            self.saved_top = top;
                        }
                    }
                }
            }
        }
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
