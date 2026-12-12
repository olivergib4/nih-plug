//! Budget: shows how loud the growls and the sub may get before they take room from the clap.
//!
//! Put one copy last on the drums, one on the growls and one on the sub (or a single "Growls + Sub bus"
//! copy after the clip the two share), set "This is" on each, and feed
//! the clap into the sidechain of all three (the same signal Clap Space listens to). The
//! copies share what they measure, so every one of them shows the whole table: each row is a level
//! relative to the clap, its budget (how far under the clap it has to stay) and how much is left.
//!
//! The window is meant to stay open while producing: the line at the top says whether anything is pushed
//! too far, and every row has a lamp (green: fine, amber: within 1 dB of its limit, red: over).
pub mod meter;

use meter::{Meter, Readings, Role};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::vizia::vg;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const NONE: i32 = i32::MIN;

/// What one bus last measured, in tenths of a dB, and when (milliseconds on the shared clock).
struct BusSlot {
    during: AtomicI32,
    before: AtomicI32,
    after: AtomicI32,
    rest: AtomicI32,
    body_band: AtomicI32,
    bed_band: AtomicI32,
    mono_loss: AtomicI32,
    stamp: AtomicU64,
}

impl BusSlot {
    const fn new() -> Self {
        BusSlot {
            during: AtomicI32::new(NONE),
            before: AtomicI32::new(NONE),
            after: AtomicI32::new(NONE),
            rest: AtomicI32::new(NONE),
            body_band: AtomicI32::new(NONE),
            bed_band: AtomicI32::new(NONE),
            mono_loss: AtomicI32::new(NONE),
            stamp: AtomicU64::new(0),
        }
    }
    fn store(&self, r: &Readings, trim_db: f32, now: u64) {
        let t = |v: Option<f32>| v.map(|v| ((v + trim_db) * 10.0).round() as i32).unwrap_or(NONE);
        self.during.store(t(r.during), Ordering::Relaxed);
        self.before.store(t(r.before), Ordering::Relaxed);
        self.after.store(t(r.after), Ordering::Relaxed);
        self.rest.store(t(r.rest), Ordering::Relaxed);
        self.body_band.store(t(r.body_band), Ordering::Relaxed);
        self.bed_band.store(t(r.bed_band), Ordering::Relaxed);
        // a difference of two levels: the trim does not apply
        self.mono_loss.store(r.mono_loss.map(|v| (v * 10.0).round() as i32).unwrap_or(NONE), Ordering::Relaxed);
        self.stamp.store(now, Ordering::Relaxed);
    }
    /// A value, unless this bus has not reported for two seconds (its copy is gone or the transport stopped).
    fn get(&self, which: &AtomicI32, now: u64) -> Option<f32> {
        let v = which.load(Ordering::Relaxed);
        let fresh = now.saturating_sub(self.stamp.load(Ordering::Relaxed)) < 2000;
        (v != NONE && fresh).then(|| v as f32 / 10.0)
    }
}

/// Shared by every copy of the plugin in the project (they all live in the same process).
static DRUMS: BusSlot = BusSlot::new();
static GROWLS: BusSlot = BusSlot::new();
static SUB: BusSlot = BusSlot::new();
/// The sub as a copy with the kick on its sidechain reads it.
static KICK: BusSlot = BusSlot::new();

fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Bus {
    #[name = "Drums"]
    Drums,
    #[name = "Growls"]
    Growls,
    #[name = "Sub"]
    Sub,
    /// A bus that carries the growls and the sub together (after its clip): above 150 Hz counts as the
    /// growls, below 90 Hz as the sub.
    #[name = "Growls + Sub bus"]
    Bed,
    /// An extra copy on the sub track with the kick (not the clap) on its sidechain: reads how far the sub
    /// is down while the kick sounds.
    #[name = "Sub, kick on the sidechain"]
    SubKick,
}

#[derive(Params)]
pub struct BudgetParams {
    // a new key: the window grew, and a size saved by the older version would cut it off
    #[persist = "editor-state-3"]
    editor_state: Arc<ViziaState>,
    /// The window: whether the setup rows are shown (sets its size).
    pub more: Arc<AtomicBool>,
    #[id = "bus"]
    pub bus: EnumParam<Bus>,
    #[id = "thr"]
    pub thr: FloatParam,
    /// Whatever changes this bus's level after this copy (its fader, a later clip's drive).
    #[id = "trim"]
    pub trim: FloatParam,
    /// A clip at full scale follows after that level change (the bus clip the growls and the sub run into).
    #[id = "clip_after"]
    pub clip_after: BoolParam,
    #[id = "g_after"]
    pub g_after: FloatParam,
    #[id = "g_rest"]
    pub g_rest: FloatParam,
    #[id = "g_before"]
    pub g_before: FloatParam,
    #[id = "s_under"]
    pub s_under: FloatParam,
    #[id = "s_rest"]
    pub s_rest: FloatParam,
    /// How far the clap body has to stand above the growls between 400 Hz and 2.5 kHz.
    #[id = "margin"]
    pub margin: FloatParam,
    /// How much of the clap body may be lost in mono.
    #[id = "mono_max"]
    pub mono_max: FloatParam,
    /// How far the sub has to be down while the kick sounds, against its own level later in the bar.
    #[id = "k_under"]
    pub k_under: FloatParam,
}

fn db(name: &str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min, max })
        .with_unit(" dB")
        .with_step_size(0.5)
        .with_value_to_string(formatters::v2s_f32_rounded(1))
}

impl Default for BudgetParams {
    fn default() -> Self {
        let more = Arc::new(AtomicBool::new(false));
        BudgetParams {
            editor_state: ViziaState::new(|| (760, 520)),
            more,
            bus: EnumParam::new("This is", Bus::Drums),
            thr: db("Trigger within", 12.0, 3.0, 40.0),
            trim: db("Level change after this", 0.0, -24.0, 24.0),
            clip_after: BoolParam::new("Then clipped", false),
            // how far under the clap each one has to stay (below 0: it may be that far over the clap); the defaults are what sounded right in the
            // tough session (growls) and what the reference does (sub)
            g_after: db("Budget: growls right after the clap", 8.0, -6.0, 30.0),
            g_rest: db("Budget: growls rest of the bar", 3.0, -6.0, 30.0),
            g_before: db("Budget: growls just before the clap", 20.0, 0.0, 60.0),
            s_under: db("Budget: sub under the clap", 12.0, 0.0, 60.0),
            s_rest: db("Budget: sub rest of the bar", 0.0, -6.0, 30.0),
            // by ear in the distructo session: the clap read as quiet at 5.0 and as right at 6.9
            margin: db("Clap above the growls, at least", 6.0, 0.0, 20.0),
            // the reference clap loses 2.1 dB in mono; the wider one that sat back lost 2.5
            mono_max: db("Clap lost in mono, at most", 2.4, 0.0, 12.0),
            // the template holds the sub 24 dB down until the kick is over; at full level on the kick's tail
            // it read 6 dB down
            k_under: db("Sub down while the kick sounds, at least", 12.0, 0.0, 60.0),
        }
    }
}

#[derive(Default)]
pub struct Status {
    pub claps: AtomicU32,
}

pub struct Budget {
    params: Arc<BudgetParams>,
    status: Arc<Status>,
    meter: Option<Meter>,
    /// The low half of a "Growls + Sub bus" copy.
    lows: Option<Meter>,
}

impl Default for Budget {
    fn default() -> Self {
        Budget { params: Arc::new(BudgetParams::default()), status: Arc::new(Status::default()), meter: None, lows: None }
    }
}

/// One row of the table as the window shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowView {
    pub now: String,
    pub left: String,
    /// 0: no reading, 1: fine, 2: within 1 dB of the limit, 3: over.
    pub state: u8,
}

const R_MARGIN: usize = 0;
const R_G_AFTER: usize = 1;
const R_G_REST: usize = 2;
const R_G_BEFORE: usize = 3;
const R_S_UNDER: usize = 4;
const R_S_REST: usize = 5;
const R_MONO: usize = 6;
const R_K_UNDER: usize = 7;
/// The line at the top: everything together.
const R_ALL: usize = 8;
const NROWS: usize = 9;
const NAMES: [&str; 8] = [
    "growls over the clap",
    "growls right after the clap",
    "growls in the rest of the bar",
    "growls before the clap",
    "sub under the clap",
    "sub in the rest of the bar",
    "clap too wide",
    "sub on the kick",
];

fn state_of(left: f32) -> u8 {
    if left < 0.0 {
        3
    } else if left < 1.0 {
        2
    } else {
        1
    }
}

fn left_text(left: f32, over: &str) -> String {
    if left >= 0.0 {
        format!("{left:.1} dB left")
    } else {
        format!("{over} by {:.1} dB", -left)
    }
}

/// A row that has to stay `budget` dB under the clap.
fn under_row(level: Option<f32>, clap: Option<f32>, budget: f32) -> RowView {
    match (level, clap) {
        (Some(l), Some(c)) => {
            let under = c - l;
            let left = under - budget;
            let now = if under >= 0.0 { format!("{under:.1} dB under") } else { format!("{:.1} dB OVER the clap", -under) };
            RowView { now, left: left_text(left, "OVER"), state: state_of(left) }
        }
        (None, _) => RowView { now: String::from("-"), left: String::from("no reading"), state: 0 },
        (_, None) => RowView { now: String::from("-"), left: String::from("no clap level"), state: 0 },
    }
}

/// Everything the window shows, from what the copies last measured.
fn rows(p: &BudgetParams) -> Vec<RowView> {
    let now = clock_ms();
    let clap = DRUMS.get(&DRUMS.during, now);
    let mut r = vec![RowView::default(); NROWS];
    r[R_MARGIN] = match (DRUMS.get(&DRUMS.body_band, now), GROWLS.get(&GROWLS.bed_band, now)) {
        (Some(c), Some(g)) => {
            let above = c - g;
            let left = above - p.margin.value();
            RowView { now: format!("{above:.1} dB above"), left: left_text(left, "GROWLS TOO LOUD"), state: state_of(left) }
        }
        (None, _) => RowView { now: String::from("-"), left: String::from("no clap level"), state: 0 },
        (_, None) => RowView { now: String::from("-"), left: String::from("no reading"), state: 0 },
    };
    r[R_G_AFTER] = under_row(GROWLS.get(&GROWLS.after, now), clap, p.g_after.value());
    r[R_G_REST] = under_row(GROWLS.get(&GROWLS.rest, now), clap, p.g_rest.value());
    r[R_G_BEFORE] = under_row(GROWLS.get(&GROWLS.before, now), clap, p.g_before.value());
    r[R_S_UNDER] = under_row(SUB.get(&SUB.during, now), clap, p.s_under.value());
    r[R_S_REST] = under_row(SUB.get(&SUB.rest, now), clap, p.s_rest.value());
    r[R_MONO] = match DRUMS.get(&DRUMS.mono_loss, now) {
        Some(v) => {
            let lost = -v;
            let left = p.mono_max.value() - lost;
            RowView { now: format!("{lost:.1} dB lost"), left: left_text(left, "TOO WIDE"), state: state_of(left) }
        }
        None => RowView { now: String::from("-"), left: String::from("no clap level"), state: 0 },
    };
    r[R_K_UNDER] = match (KICK.get(&KICK.during, now), KICK.get(&KICK.rest, now)) {
        (Some(d), Some(full)) => {
            let down = full - d;
            let left = down - p.k_under.value();
            RowView { now: format!("{down:.1} dB down"), left: left_text(left, "SUB ON THE KICK"), state: state_of(left) }
        }
        _ => RowView { now: String::from("-"), left: String::from("no reading"), state: 0 },
    };
    let list = |state: u8| -> String {
        let mut names: Vec<&str> = Vec::new();
        for i in 0..R_ALL {
            if r[i].state == state {
                names.push(NAMES[i]);
            }
        }
        // the headline is one line: more than two names would run off the window
        if names.len() > 2 {
            format!("{}, {} and {} more", names[0], names[1], names.len() - 2)
        } else {
            names.join(", ")
        }
    };
    let (over, close) = (list(3), list(2));
    let fine = r[..R_ALL].iter().any(|x| x.state == 1);
    let all = if !over.is_empty() {
        RowView { now: format!("TOO FAR: {over}"), left: String::new(), state: 3 }
    } else if !close.is_empty() {
        RowView { now: format!("OK, close to the limit: {close}"), left: String::new(), state: 2 }
    } else if fine {
        RowView { now: String::from("ALL OK"), left: String::new(), state: 1 }
    } else {
        RowView { now: String::from("waiting for claps (play the drop)"), left: String::new(), state: 0 }
    };
    r[R_ALL] = all;
    r
}

#[derive(Lens)]
struct Data {
    params: Arc<BudgetParams>,
    status: Arc<Status>,
    rows: Vec<RowView>,
    clap: String,
    tick: u64,
    more: bool,
}

enum Msg {
    Tick,
    More,
}

impl Model for Data {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|e, _| match e {
            Msg::More => {
                self.more = !self.more;
                self.params.more.store(self.more, Ordering::Relaxed);
            }
            Msg::Tick => {
                self.tick = self.tick.wrapping_add(1);
                // ten updates a second are plenty for numbers that change once per clap
                if self.tick % 3 == 0 {
                    let r = rows(&self.params);
                    if r != self.rows {
                        self.rows = r;
                    }
                    let clap = match DRUMS.get(&DRUMS.during, clock_ms()) {
                        Some(c) => format!("clap level {c:.1} dBFS"),
                        None => String::from("clap level --  (no Budget on the drums, or nothing playing)"),
                    };
                    let clap = format!("{clap}      claps seen by this copy {}", self.status.claps.load(Ordering::Relaxed));
                    if clap != self.clap {
                        self.clap = clap;
                    }
                }
            }
        });
    }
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

/// The lamp in front of a row.
struct Lamp {
    index: usize,
}

impl Lamp {
    fn new(cx: &mut Context, index: usize) -> Handle<'_, Self> {
        Self { index }.build(cx, |cx| {
            Binding::new(cx, Data::tick, |cx, _| cx.needs_redraw());
        })
    }
}

impl View for Lamp {
    fn element(&self) -> Option<&'static str> {
        Some("lamp")
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &mut Canvas) {
        let b = cx.bounds();
        if b.w <= 0.0 || b.h <= 0.0 {
            return;
        }
        let all = Data::rows.get(cx);
        let state = all.get(self.index).map(|r| r.state).unwrap_or(0);
        let color = match state {
            1 => vg::Color::rgbaf(0.36, 0.78, 0.47, 1.0),
            2 => vg::Color::rgbaf(0.95, 0.72, 0.25, 1.0),
            3 => vg::Color::rgbaf(0.92, 0.36, 0.33, 1.0),
            _ => vg::Color::rgbaf(0.55, 0.55, 0.57, 1.0),
        };
        let mut path = vg::Path::new();
        path.rounded_rect(b.x, b.y, b.w, b.h, 3.0);
        canvas.fill_path(&path, &vg::Paint::color(color));
    }
}

fn setting<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<BudgetParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(190.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(170.0));
    })
    .height(Pixels(28.0))
    .col_between(Pixels(8.0));
}

/// One line of the table: a lamp, what, where it is now, its limit (a slider) and what is left.
fn line(cx: &mut Context, index: usize, label: &str, map: fn(&Arc<BudgetParams>) -> &FloatParam) {
    HStack::new(cx, |cx| {
        Lamp::new(cx, index).width(Pixels(14.0)).height(Pixels(14.0)).top(Pixels(8.0));
        Label::new(cx, label).class("plabel").width(Pixels(200.0));
        Label::new(cx, Data::rows.map(move |r| r.get(index).map(|x| x.now.clone()).unwrap_or_default()))
            .width(Pixels(150.0))
            .child_top(Stretch(1.0))
            .child_bottom(Stretch(1.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(110.0));
        Label::new(cx, Data::rows.map(move |r| r.get(index).map(|x| x.left.clone()).unwrap_or_default()))
            .width(Pixels(210.0))
            .child_top(Stretch(1.0))
            .child_bottom(Stretch(1.0));
    })
    .height(Pixels(30.0))
    .col_between(Pixels(8.0));
}

impl Plugin for Budget {
    const NAME: &'static str = "Budget";
    const VENDOR: &'static str = "OGII";
    const URL: &'static str = env!("CARGO_PKG_HOMEPAGE");
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: NonZeroU32::new(2),
        main_output_channels: NonZeroU32::new(2),
        aux_input_ports: &[new_nonzero_u32(2)],
        names: PortNames { layout: None, main_input: None, main_output: None, aux_inputs: &["Clap"], aux_outputs: &[] },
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
        let status = self.status.clone();
        let state_for_ticker = self.params.editor_state.clone();
        create_vizia_editor(self.params.editor_state.clone(), ViziaTheming::Custom, move |cx, _| {
            assets::register_noto_sans_regular(cx);
            assets::register_noto_sans_light(cx);
            assets::register_noto_sans_thin(cx);
            let _ = cx.add_stylesheet(include_style!("src/theme.css"));
            Data { params: params.clone(), status: status.clone(), rows: rows(&params), clap: String::new(), tick: 0, more: params.more.load(Ordering::Relaxed) }.build(cx);

            // the readings change without anybody touching the window, so it refreshes itself
            let state = state_for_ticker.clone();
            cx.spawn(move |proxy| {
                std::thread::sleep(Duration::from_millis(200));
                while state.is_open() {
                    if proxy.emit(Msg::Tick).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(33));
                }
            });

            VStack::new(cx, |cx| {
                Label::new(cx, "Budget").class("title").height(Pixels(34.0));
                // everything together, readable from across the room
                HStack::new(cx, |cx| {
                    Lamp::new(cx, R_ALL).width(Pixels(22.0)).height(Pixels(22.0)).top(Pixels(6.0));
                    Label::new(cx, Data::rows.map(|r| r.get(R_ALL).map(|x| x.now.clone()).unwrap_or_default()))
                        .class("big")
                        .width(Pixels(700.0))
                        .child_top(Stretch(1.0))
                        .child_bottom(Stretch(1.0));
                })
                .height(Pixels(36.0))
                .col_between(Pixels(10.0));
                // one window size: Setup swaps the table for the setup rows
                Binding::new(cx, Data::more, |cx, more| {
                    let more = more.get(cx);
                    VStack::new(cx, |cx| {
                        if more {
                            Label::new(cx, "Copies: drums and growl + sub bus (clap on the sidechain), sub track (kick on the sidechain)").class("sub").height(Pixels(22.0)).top(Pixels(6.0));
                            setting(cx, "This is", |p| &p.bus);
                            setting(cx, "Trigger within", |p| &p.thr);
                            setting(cx, "Level change after this", |p| &p.trim);
                            setting(cx, "Then clipped at full scale", |p| &p.clip_after);
                            Label::new(cx, Data::clap).class("sub").height(Pixels(24.0)).top(Pixels(4.0));
                        } else {
                            HStack::new(cx, |cx| {
                                Label::new(cx, "").width(Pixels(14.0));
                                Label::new(cx, "").width(Pixels(200.0));
                                Label::new(cx, "now").class("sub").width(Pixels(150.0));
                                Label::new(cx, "limit").class("sub").width(Pixels(110.0));
                                Label::new(cx, "left").class("sub").width(Pixels(210.0));
                            })
                            .height(Pixels(22.0))
                            .top(Pixels(6.0))
                            .col_between(Pixels(8.0));
                            Label::new(cx, "CLAP OVER THE GROWLS").class("section").height(Pixels(22.0)).top(Pixels(4.0));
                            line(cx, R_MARGIN, "clap above the growls", |p| &p.margin);
                            Label::new(cx, "GROWLS").class("section").height(Pixels(22.0)).top(Pixels(4.0));
                            line(cx, R_G_AFTER, "right after the clap", |p| &p.g_after);
                            line(cx, R_G_REST, "rest of the bar", |p| &p.g_rest);
                            line(cx, R_G_BEFORE, "just before the clap", |p| &p.g_before);
                            Label::new(cx, "SUB").class("section").height(Pixels(22.0)).top(Pixels(4.0));
                            line(cx, R_S_UNDER, "under the clap", |p| &p.s_under);
                            line(cx, R_S_REST, "rest of the bar", |p| &p.s_rest);
                            line(cx, R_K_UNDER, "down while the kick sounds", |p| &p.k_under);
                            Label::new(cx, "CLAP WIDTH").class("section").height(Pixels(22.0)).top(Pixels(4.0));
                            line(cx, R_MONO, "clap body lost in mono", |p| &p.mono_max);
                        }
                    })
                    .height(Pixels(376.0));
                });
                Tap::new(cx, |cx| cx.emit(Msg::More), |cx| Label::new(cx, Data::more.map(|m| if *m { "Back" } else { "Setup" }))).top(Pixels(10.0)).width(Pixels(90.0));
            })
            .class("root")
            .child_left(Pixels(16.0))
            .child_right(Pixels(16.0))
            .child_top(Pixels(10.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, _context: &mut impl InitContext<Self>) -> bool {
        self.meter = Some(Meter::new(buffer_config.sample_rate, Role::Drums));
        self.lows = Some(Meter::new(buffer_config.sample_rate, Role::Lows));
        true
    }

    fn reset(&mut self) {
        if let Some(m) = &mut self.meter {
            m.reset();
        }
        if let Some(m) = &mut self.lows {
            m.reset();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, _context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(meter) = &mut self.meter else { return ProcessStatus::Normal };
        let len = buffer.samples();
        if len == 0 {
            return ProcessStatus::Normal;
        }
        let (role, slot) = match self.params.bus.value() {
            Bus::Drums => (Role::Drums, &DRUMS),
            Bus::Growls => (Role::Growls, &GROWLS),
            Bus::Sub => (Role::Sub, &SUB),
            Bus::Bed => (Role::Growls, &GROWLS),
            Bus::SubKick => (Role::SubKick, &KICK),
        };
        if meter.role != role {
            meter.role = role;
            meter.reset();
        }
        meter.thr_db = self.params.thr.value();
        meter.gain_after = 10f32.powf(self.params.trim.value() / 20.0);
        meter.clip_after = self.params.clip_after.value();
        let main = buffer.as_slice_immutable();
        let right = if main.len() > 1 { 1 } else { 0 };
        let side = aux.inputs.first().map(|b| b.as_slice_immutable()).filter(|sc| !sc.is_empty() && sc[0].len() >= len);
        let sc: Option<[&[f32]; 2]> = side.map(|sc| [&sc[0][..len], &sc[if sc.len() > 1 { 1 } else { 0 }][..len]]);
        meter.process([&main[0][..len], &main[right][..len]], sc);
        slot.store(&meter.readings(), 0.0, clock_ms());
        if self.params.bus.value() == Bus::Bed {
            if let Some(lows) = &mut self.lows {
                lows.thr_db = meter.thr_db;
                lows.gain_after = meter.gain_after;
                lows.clip_after = meter.clip_after;
                lows.process([&main[0][..len], &main[right][..len]], sc);
                SUB.store(&lows.readings(), 0.0, clock_ms());
            }
        }
        self.status.claps.store(meter.triggers, Ordering::Relaxed);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for Budget {
    const CLAP_ID: &'static str = "com.ogii.budget";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("How loud the growls and the sub may get before the clap loses room");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Analyzer, ClapFeature::Utility];
}

impl Vst3Plugin for Budget {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIIBudgetMeter1";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Analyzer];
}

nih_export_clap!(Budget);
nih_export_vst3!(Budget);
