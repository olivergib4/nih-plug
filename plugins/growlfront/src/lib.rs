//! Growl Front: brings the start of each growl forward. Put it on the growl bus and feed the clap into its
//! sidechain: the clap tells it where the beats are. See `front` for what the three knobs do.
pub mod front;

use front::{Front, Settings};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Params)]
pub struct GrowlFrontParams {
    #[persist = "editor-state-1"]
    editor_state: Arc<ViziaState>,
    /// How far the host's playhead is from the claps, in beats, so the first beats of a drop are right
    /// from the start; `UNKNOWN` until a clap was heard.
    #[persist = "playhead-offset"]
    offset: Arc<AtomicF32>,
    #[id = "on"]
    pub on: BoolParam,
    #[id = "width"]
    pub width: FloatParam,
    #[id = "attack"]
    pub attack: FloatParam,
    #[id = "lift"]
    pub lift: FloatParam,
    /// The beats it works on, named for a clap on beat 3.
    #[id = "beat4"]
    pub beat4: BoolParam,
    #[id = "beat1"]
    pub beat1: BoolParam,
    #[id = "beat2"]
    pub beat2: BoolParam,
}

const UNKNOWN: f32 = 99.0;

fn percent(name: &str, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 100.0 })
        .with_unit(" %")
        .with_step_size(1.0)
        .with_value_to_string(formatters::v2s_f32_rounded(0))
}

impl Default for GrowlFrontParams {
    fn default() -> Self {
        GrowlFrontParams {
            editor_state: ViziaState::new(|| (380, 300)),
            offset: Arc::new(AtomicF32::new(UNKNOWN)),
            on: BoolParam::new("On", true),
            width: percent("Width", 100.0),
            attack: percent("Attack", 100.0),
            lift: FloatParam::new("Lift", 3.0, FloatRange::Linear { min: 0.0, max: 6.0 })
                .with_unit(" dB")
                .with_step_size(0.1)
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
            beat4: BoolParam::new("Beat 4", true),
            beat1: BoolParam::new("Beat 1", true),
            beat2: BoolParam::new("Beat 2", true),
        }
    }
}

impl GrowlFrontParams {
    pub fn settings(&self) -> Settings {
        Settings {
            on: self.on.value(),
            width: self.width.value() / 100.0,
            attack: self.attack.value() / 100.0,
            lift_db: self.lift.value(),
            beats: [self.beat4.value(), self.beat1.value(), self.beat2.value()],
        }
    }
}

#[derive(Default)]
pub struct Status {
    pub claps: AtomicU32,
}

pub struct GrowlFront {
    params: Arc<GrowlFrontParams>,
    status: Arc<Status>,
    front: Option<Front>,
}

impl Default for GrowlFront {
    fn default() -> Self {
        GrowlFront { params: Arc::new(GrowlFrontParams::default()), status: Arc::new(Status::default()), front: None }
    }
}

fn line(s: &Status) -> String {
    match s.claps.load(Ordering::Relaxed) {
        0 => String::from("No clap heard yet: set the sidechain to the clap"),
        n => format!("Following the clap ({n} so far)"),
    }
}

#[derive(Lens)]
struct Data {
    params: Arc<GrowlFrontParams>,
    status: Arc<Status>,
    line: String,
}

enum Msg {
    Tick,
}

impl Model for Data {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|e, _| match e {
            Msg::Tick => {
                let l = line(&self.status);
                if l != self.line {
                    self.line = l;
                }
            }
        });
    }
}

fn row<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<GrowlFrontParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(130.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0));
    })
    .height(Pixels(28.0))
    .col_between(Pixels(8.0));
}

impl Plugin for GrowlFront {
    const NAME: &'static str = "Growl Front";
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
            Data { params: params.clone(), status: status.clone(), line: line(&status) }.build(cx);
            let state = state_for_ticker.clone();
            cx.spawn(move |proxy| {
                std::thread::sleep(Duration::from_millis(200));
                while state.is_open() {
                    if proxy.emit(Msg::Tick).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            VStack::new(cx, |cx| {
                Label::new(cx, "Growl Front").class("title").height(Pixels(34.0));
                Label::new(cx, "Brings the start of each growl forward").class("sub").height(Pixels(22.0));
                row(cx, "On", |p| &p.on);
                row(cx, "Width", |p| &p.width);
                row(cx, "Attack", |p| &p.attack);
                row(cx, "Lift", |p| &p.lift);
                HStack::new(cx, |cx| {
                    Label::new(cx, "Works on").class("plabel").width(Pixels(130.0));
                    ParamButton::new(cx, Data::params, |p| &p.beat1).with_label("Beat 1").width(Pixels(61.0));
                    ParamButton::new(cx, Data::params, |p| &p.beat2).with_label("Beat 2").width(Pixels(61.0));
                    ParamButton::new(cx, Data::params, |p| &p.beat4).with_label("Beat 4").width(Pixels(61.0));
                })
                .height(Pixels(30.0))
                .col_between(Pixels(8.0));
                Label::new(cx, Data::line).class("sub").height(Pixels(22.0)).top(Pixels(8.0));
            })
            .class("root")
            .child_left(Pixels(16.0))
            .child_right(Pixels(16.0))
            .child_top(Pixels(10.0))
            .row_between(Pixels(2.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, _context: &mut impl InitContext<Self>) -> bool {
        self.front = Some(Front::new(buffer_config.sample_rate));
        true
    }

    fn reset(&mut self) {
        if let Some(f) = &mut self.front {
            f.reset();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(front) = &mut self.front else { return ProcessStatus::Normal };
        let len = buffer.samples();
        if len == 0 {
            return ProcessStatus::Normal;
        }
        let t = context.transport();
        if front.offset.is_none() {
            let v = self.params.offset.load(Ordering::Relaxed);
            front.offset = (v.abs() <= 2.0).then_some(v as f64);
        }
        let tempo = t.tempo.unwrap_or(140.0);
        // beats since a clap on beat 3, for the stretch before the first clap is heard
        let from_clap = if t.playing { t.pos_beats().map(|p| p - 2.0) } else { None };
        let side = aux.inputs.first().map(|b| b.as_slice_immutable()).filter(|sc| !sc.is_empty() && sc[0].len() >= len);
        let sc: Option<[&[f32]; 2]> = side.map(|sc| [&sc[0][..len], &sc[if sc.len() > 1 { 1 } else { 0 }][..len]]);
        front.process(buffer.as_slice(), sc, len, tempo, from_clap, &self.params.settings());
        if let Some(v) = front.offset {
            self.params.offset.store(v as f32, Ordering::Relaxed);
        }
        self.status.claps.store(front.claps, Ordering::Relaxed);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for GrowlFront {
    const CLAP_ID: &'static str = "com.ogii.growlfront";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Brings the start of each growl forward");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Utility];
}

impl Vst3Plugin for GrowlFront {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIIGrowlFront01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nih_export_clap!(GrowlFront);
nih_export_vst3!(GrowlFront);
