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
pub mod grid;

use grid::{column_at, marks, to_db, Grid, BANDS, CELLS, COLS, ROW_NAMES, SILENT};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// What one copy heard: the mean power of every cell, centre and sides, as `f32` bits.
struct Slot {
    mid: [AtomicU32; CELLS],
    side: [AtomicU32; CELLS],
    /// When this slot was last written, in ms since the first copy started. 0 = never.
    stamp: AtomicU64,
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: AtomicU32 = AtomicU32::new(0);

impl Slot {
    const fn new() -> Slot {
        Slot { mid: [EMPTY; CELLS], side: [EMPTY; CELLS], stamp: AtomicU64::new(0) }
    }
    fn clear(&self) {
        for i in 0..CELLS {
            self.mid[i].store(0, Ordering::Relaxed);
            self.side[i].store(0, Ordering::Relaxed);
        }
        self.stamp.store(0, Ordering::Relaxed);
    }
    fn seen(&self) -> bool {
        self.stamp.load(Ordering::Relaxed) != 0
    }
    /// The power of every cell for one view.
    fn power(&self, view: Show) -> [f32; CELLS] {
        let mut out = [0.0; CELLS];
        for i in 0..CELLS {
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
    /// The cells in dB for one view.
    fn read(&self, view: Show) -> [f32; CELLS] {
        let p = self.power(view);
        let mut out = [SILENT; CELLS];
        for i in 0..CELLS {
            out[i] = to_db(p[i]);
        }
        out
    }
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
            editor_state: ViziaState::new(|| (900, 790)),
            role: EnumParam::new("This is", Role::Drums),
            view: EnumParam::new("Show", Show::Whole),
            margin: db("Drums ahead at the hit", 10.0),
            runup: db("Drums ahead in the run-up", 8.0),
            hold: BoolParam::new("Hold reference", false),
            clear: BoolParam::new("Clear", false),
            held: Arc::new(RwLock::new(Vec::new())),
        }
    }
}

pub struct MixBox {
    params: Arc<MixBoxParams>,
    grid: Option<Grid>,
    sample_rate: f32,
    last_clear: Option<bool>,
    was_playing: bool,
}

impl Default for MixBox {
    fn default() -> Self {
        MixBox { params: Arc::new(MixBoxParams::default()), grid: None, sample_rate: 44100.0, last_clear: None, was_playing: false }
    }
}

/// The sub and the other buses together, in dB: what the drums compete with besides the growl.
fn rest_db(view: Show) -> [f32; CELLS] {
    let (s, o) = (SUB.read(view), OTHER.read(view));
    let mut out = [SILENT; CELLS];
    for i in 0..CELLS {
        out[i] = s[i].max(o[i]);
    }
    out
}

/// How much quieter each cell leaves the master than the copies on the buses sent it in, in dB.
/// Only where the buses are loud enough to judge, and only once a Master copy has been heard.
fn master_loss(view: Show) -> Option<[f32; CELLS]> {
    if !MASTER.seen() {
        return None;
    }
    let (d, g, s, o, m) = (DRUMS.power(view), GROWLS.power(view), SUB.power(view), OTHER.power(view), MASTER.power(view));
    let mut out = [0.0; CELLS];
    for i in 0..CELLS {
        let sent = d[i] + g[i] + s[i] + o[i];
        if sent > 1e-5 && m[i] > 1e-9 {
            out[i] = to_db(sent) - to_db(m[i]);
        }
    }
    Some(out)
}

/// The lines under the box.
fn lines(p: &MixBoxParams) -> [String; 4] {
    let view = p.view.value();
    let (d, g, s) = (DRUMS.read(view), GROWLS.read(view), rest_db(view));
    let m = marks(&d, &g, &s, p.margin.value(), p.runup.value());
    let hit = if !DRUMS.seen() {
        String::from("At the hits: no copy on the drums yet (or nothing has played)")
    } else {
        match m.closest_hit {
            None => String::from("At the hits: nothing else is playing where the drums are"),
            Some(c) if m.hits == 0 => format!("At the hits: clear. The closest anything gets to the drums is {c:.1} dB under them"),
            Some(c) => format!(
                "At the hits: {} of {} drum spots have something else within {:.0} dB (closest: {c:.1} dB under the drums)",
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
        "Copies heard: drums {}, growls {}, sub {}, other {}, master {}, reference {reference}",
        yes(DRUMS.seen()),
        yes(GROWLS.seen()),
        yes(SUB.seen()),
        yes(OTHER.seen()),
        yes(MASTER.seen())
    );
    let lost = match master_loss(view) {
        None => String::from("Lost at the master: put a copy set to Master last on the master to see it"),
        Some(loss) => {
            // overall, and the row that gives up the most
            let (dp, gp, sp, op, mp) = (DRUMS.power(view), GROWLS.power(view), SUB.power(view), OTHER.power(view), MASTER.power(view));
            let sent: f32 = (0..CELLS).map(|i| dp[i] + gp[i] + sp[i] + op[i]).sum();
            let out: f32 = mp.iter().sum();
            let mut worst = (0, 0.0f32);
            for row in 0..BANDS {
                let cells = &loss[row * COLS..(row + 1) * COLS];
                let used = cells.iter().filter(|v| **v != 0.0).count().max(1);
                let mean = cells.iter().sum::<f32>() / used as f32;
                if mean > worst.1 {
                    worst = (row, mean);
                }
            }
            if sent > 1e-9 && out > 1e-9 {
                format!(
                    "Lost at the master: {:.1} dB overall. Most in the {} row ({:.1} dB). White corners mark spots that lose 2 dB or more",
                    to_db(sent) - to_db(out),
                    ROW_NAMES[worst.0],
                    worst.1
                )
            } else {
                String::from("Lost at the master: waiting for the song to play")
            }
        }
    };
    [hit, run, lost, seen]
}

#[derive(Lens)]
struct Data {
    params: Arc<MixBoxParams>,
    lines: Vec<String>,
    tick: u64,
}

enum Msg {
    Tick,
}

impl Model for Data {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|e, _| match e {
            Msg::Tick => {
                self.tick = self.tick.wrapping_add(1);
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
}

impl BoxView {
    fn new(cx: &mut Context, reference: bool) -> Handle<'_, Self> {
        Self { reference }.build(cx, |cx| {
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

impl View for BoxView {
    fn element(&self) -> Option<&'static str> {
        Some("mixbox")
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
            let r = REFERENCE.read(view);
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
            let (d, g, s, o) = (DRUMS.read(view), GROWLS.read(view), SUB.read(view), OTHER.read(view));
            let m = marks(&d, &g, &rest_db(view), params.margin.value(), params.runup.value());
            let loss = master_loss(view);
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
                    if loss.as_ref().map_or(false, |l| l[i] >= 2.0) {
                        fill(canvas, x + cw - 6.5, y + 1.5, 5.0, 5.0, vg::Color::rgbaf(1.0, 1.0, 1.0, 0.95));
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
            let x = b.x + PLAYHEAD.load(Ordering::Relaxed) as f32 * cw;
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
            Data { params: params.clone(), lines: lines(&params).to_vec(), tick: 0 }.build(cx);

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
                Label::new(cx, "One bar. Blue drums, orange growl, green sub, violet other. Red frame: in the drums' way at the hit. Amber: in the way just before it.")
                    .height(Pixels(24.0));
                labelled_box(cx, false);
                HStack::new(cx, |cx| {
                    Label::new(cx, "").width(Pixels(LABEL_W + 6.0));
                    for beat in ["beat 1", "beat 2", "beat 3", "beat 4"] {
                        Label::new(cx, beat).width(Pixels(BOX_W / 4.0));
                    }
                })
                .height(Pixels(20.0));
                for i in 0..4 {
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
                    ParamButton::new(cx, Data::params, |p| &p.hold).with_label("Hold reference").width(Pixels(180.0));
                    ParamButton::new(cx, Data::params, |p| &p.clear).with_label("Clear all boxes").width(Pixels(180.0));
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
        // a held reference comes back with the project
        if self.params.role.value() == Role::Reference && self.params.hold.value() {
            if let Ok(held) = self.params.held.read() {
                if held.len() == 2 * CELLS {
                    for i in 0..CELLS {
                        REFERENCE.mid[i].store(held[i].to_bits(), Ordering::Relaxed);
                        REFERENCE.side[i].store(held[CELLS + i].to_bits(), Ordering::Relaxed);
                    }
                    REFERENCE.stamp.store(clock_ms(), Ordering::Relaxed);
                    REFERENCE_HELD.store(true, Ordering::Relaxed);
                }
            }
        } else if let Ok(mut held) = self.params.held.write() {
            // room for the cells, so nothing is allocated while audio runs
            if held.len() != 2 * CELLS {
                held.clear();
                held.resize(2 * CELLS, 0.0);
            }
        }
        true
    }

    fn reset(&mut self) {
        if let Some(g) = &mut self.grid {
            g.restart();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(grid) = &mut self.grid else { return ProcessStatus::Normal };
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

        let transport = context.transport();
        let (playing, pos, tempo) = (transport.playing, transport.pos_beats(), transport.tempo);
        let bar = transport.time_sig_numerator.unwrap_or(4).max(1) as f64 * 4.0 / transport.time_sig_denominator.unwrap_or(4).max(1) as f64;
        let (Some(pos), Some(tempo), true) = (pos, tempo, playing) else {
            if self.was_playing {
                grid.restart();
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
        };
        let main = buffer.as_slice_immutable();
        if main.is_empty() {
            return ProcessStatus::Normal;
        }
        let n = main[0].len();
        let right = if main.len() > 1 { 1 } else { 0 };
        let step = tempo / 60.0 / self.sample_rate as f64;
        let now = clock_ms();
        let mut wrote = false;
        for i in 0..n {
            let col = column_at(pos + i as f64 * step, bar);
            if let Some(done) = grid.push(main[0][i], main[right][i], col) {
                // each bar counts half, so the box settles in a few bars and still follows a change
                let fresh = slot.seen();
                for b in 0..BANDS {
                    let k = b * COLS + done.col;
                    for (cell, new) in [(&slot.mid[k], done.mid[b]), (&slot.side[k], done.side[b])] {
                        let old = f32::from_bits(cell.load(Ordering::Relaxed));
                        let v = if fresh && old > 0.0 { 0.5 * old + 0.5 * new } else { new };
                        cell.store(v.to_bits(), Ordering::Relaxed);
                    }
                }
                wrote = true;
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
                    if held.len() == 2 * CELLS {
                        for i in 0..CELLS {
                            held[i] = f32::from_bits(REFERENCE.mid[i].load(Ordering::Relaxed));
                            held[CELLS + i] = f32::from_bits(REFERENCE.side[i].load(Ordering::Relaxed));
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
