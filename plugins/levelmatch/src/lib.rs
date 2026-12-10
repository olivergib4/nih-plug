//! Level Match: sets one track to a fixed level, so the Focus knob after it always starts from the
//! same balance, whatever the patch.
//!
//! Put one copy last on the growl group and one last on the sub track, set "This is" on each, play the
//! drop for a few seconds and press Match. The copy works out a trim that puts the level on the target
//! and then holds it: it never rides the level while the song plays.
pub mod level;

use level::{matched_trim, Band, Level};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

const NONE: i32 = i32::MIN;

#[derive(Enum, Debug, PartialEq, Eq, Clone, Copy)]
pub enum Role {
    /// Read between 400 Hz and 2.5 kHz.
    #[name = "Growls"]
    Growls,
    /// Read below 150 Hz.
    #[name = "Sub"]
    Sub,
}

#[derive(Params)]
pub struct LevelMatchParams {
    #[persist = "editor-state-1"]
    editor_state: Arc<ViziaState>,
    #[id = "role"]
    pub role: EnumParam<Role>,
    /// The level this track should leave at, in the band its role reads.
    #[id = "target"]
    pub target: FloatParam,
    /// Every change of this switch (on or off) is one press of Match.
    #[id = "match"]
    pub match_now: BoolParam,
    /// Every change of this switch puts the trim back to 0 dB.
    #[id = "reset"]
    pub reset: BoolParam,
    /// The trim Match worked out, in dB. Saved with the project.
    #[persist = "trim"]
    pub trim: Arc<AtomicF32>,
}

impl Default for LevelMatchParams {
    fn default() -> Self {
        LevelMatchParams {
            editor_state: ViziaState::new(|| (440, 330)),
            role: EnumParam::new("This is", Role::Growls),
            target: FloatParam::new("Target", -12.0, FloatRange::Linear { min: -40.0, max: 0.0 })
                .with_unit(" dB")
                .with_step_size(0.1)
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            match_now: BoolParam::new("Match", false),
            reset: BoolParam::new("Reset trim", false),
            trim: Arc::new(AtomicF32::new(0.0)),
        }
    }
}

pub struct Status {
    /// The level before the trim, in tenths of a dB.
    pub level: AtomicI32,
}

impl Default for Status {
    fn default() -> Self {
        Status { level: AtomicI32::new(NONE) }
    }
}

pub struct LevelMatch {
    params: Arc<LevelMatchParams>,
    status: Arc<Status>,
    level: Option<Level>,
    gain: f32,
    coef: f32,
    last_match: Option<bool>,
    last_reset: Option<bool>,
}

impl Default for LevelMatch {
    fn default() -> Self {
        LevelMatch {
            params: Arc::new(LevelMatchParams::default()),
            status: Arc::new(Status::default()),
            level: None,
            gain: 1.0,
            coef: 1.0,
            last_match: None,
            last_reset: None,
        }
    }
}

/// The two lines the window shows: where the track is against its target, and the trim in use.
fn lines(p: &LevelMatchParams, s: &Status) -> (String, String) {
    let trim = p.trim.load(Ordering::Relaxed);
    let lv = s.level.load(Ordering::Relaxed);
    let now = if lv == NONE {
        String::from("play the drop for a few seconds")
    } else {
        let off = lv as f32 / 10.0 + trim - p.target.value();
        if off.abs() < 0.25 {
            String::from("on target")
        } else if off > 0.0 {
            format!("{off:.1} dB over target")
        } else {
            format!("{:.1} dB under target", -off)
        }
    };
    (now, format!("trim in use: {trim:+.1} dB"))
}

#[derive(Lens)]
struct Data {
    params: Arc<LevelMatchParams>,
    status: Arc<Status>,
    now: String,
    trim: String,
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
                if self.tick % 3 == 0 {
                    let (now, trim) = lines(&self.params, &self.status);
                    if now != self.now {
                        self.now = now;
                    }
                    if trim != self.trim {
                        self.trim = trim;
                    }
                }
            }
        });
    }
}

fn setting<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<LevelMatchParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).width(Pixels(150.0)).child_top(Stretch(1.0)).child_bottom(Stretch(1.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0));
    })
    .height(Pixels(30.0))
    .col_between(Pixels(8.0));
}

impl Plugin for LevelMatch {
    const NAME: &'static str = "Level Match";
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
        let status = self.status.clone();
        let state_for_ticker = self.params.editor_state.clone();
        create_vizia_editor(self.params.editor_state.clone(), ViziaTheming::Custom, move |cx, _| {
            assets::register_noto_sans_light(cx);
            assets::register_noto_sans_thin(cx);
            let (now, trim) = lines(&params, &status);
            Data { params: params.clone(), status: status.clone(), now, trim, tick: 0 }.build(cx);

            // the reading changes without anybody touching the window, so it refreshes itself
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
                Label::new(cx, "Level Match")
                    .font_family(vec![FamilyOwned::Name(String::from(assets::NOTO_SANS))])
                    .font_weight(FontWeightKeyword::Thin)
                    .font_size(28.0)
                    .height(Pixels(40.0));
                Label::new(cx, Data::now).font_size(22.0).height(Pixels(40.0)).width(Pixels(400.0));
                HStack::new(cx, |cx| {
                    ParamButton::new(cx, Data::params, |p| &p.match_now).with_label("Match").width(Pixels(150.0));
                    Label::new(cx, Data::trim).width(Pixels(220.0)).child_top(Stretch(1.0)).child_bottom(Stretch(1.0));
                })
                .height(Pixels(34.0))
                .col_between(Pixels(12.0));
                Label::new(cx, "Play the drop for a few seconds, then press Match.").height(Pixels(22.0)).top(Pixels(10.0));
                Label::new(cx, "The trim then stays put until you press it again.").height(Pixels(26.0));
                setting(cx, "This is", |p| &p.role);
                setting(cx, "Target", |p| &p.target);
                HStack::new(cx, |cx| {
                    Label::new(cx, "").width(Pixels(150.0));
                    ParamButton::new(cx, Data::params, |p| &p.reset).with_label("Trim back to 0 dB").width(Pixels(200.0));
                })
                .height(Pixels(30.0))
                .top(Pixels(4.0))
                .col_between(Pixels(8.0));
            })
            .child_left(Pixels(20.0))
            .child_top(Pixels(10.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, _context: &mut impl InitContext<Self>) -> bool {
        self.level = Some(Level::new(buffer_config.sample_rate, Band::Growls));
        // the trim moves over about 20 ms, so pressing Match does not click
        self.coef = 1.0 - (-1.0 / (0.02 * buffer_config.sample_rate)).exp();
        true
    }

    fn reset(&mut self) {
        // the reading is kept: stopping and starting the transport should not empty it
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, _context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(level) = &mut self.level else { return ProcessStatus::Normal };
        let band = match self.params.role.value() {
            Role::Growls => Band::Growls,
            Role::Sub => Band::Sub,
        };
        if level.band != band {
            level.set_band(band);
        }
        let reading = level.reading();

        // a switch that changed since the last block is one press; the first block only notes where it stands
        let m = self.params.match_now.value();
        if let (Some(prev), Some(r)) = (self.last_match, reading) {
            if prev != m {
                self.params.trim.store(matched_trim(r, self.params.target.value()), Ordering::Relaxed);
            }
        }
        self.last_match = Some(m);
        let z = self.params.reset.value();
        if let Some(prev) = self.last_reset {
            if prev != z {
                self.params.trim.store(0.0, Ordering::Relaxed);
            }
        }
        self.last_reset = Some(z);

        let goal = 10f32.powf(self.params.trim.load(Ordering::Relaxed) / 20.0);
        let ch = buffer.as_slice();
        if ch.is_empty() {
            return ProcessStatus::Normal;
        }
        let n = ch[0].len();
        let right = if ch.len() > 1 { 1 } else { 0 };
        for i in 0..n {
            let l = ch[0][i];
            let r = ch[right][i];
            level.push(l, r);
            self.gain += self.coef * (goal - self.gain);
            ch[0][i] = l * self.gain;
            if right == 1 {
                ch[1][i] = r * self.gain;
            }
        }
        let stored = level.reading().map(|v| (v * 10.0).round() as i32).unwrap_or(NONE);
        self.status.level.store(stored, Ordering::Relaxed);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for LevelMatch {
    const CLAP_ID: &'static str = "com.ogii.levelmatch";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Sets one track to a fixed level with one press");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Utility];
}

impl Vst3Plugin for LevelMatch {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIILevelMatch01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nih_export_clap!(LevelMatch);
nih_export_vst3!(LevelMatch);
