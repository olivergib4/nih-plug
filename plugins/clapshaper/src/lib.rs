//! Clap Shaper: shapes the clap itself after each hit. Put it last on the clap's bus, before the drum bus clip:
//! it lifts the centre of the body (150 Hz to 1.5 kHz) while the clap sounds and dips the tail afterwards.
//! It triggers from its own input, or (with "Trigger from sidechain" on) from the clap fed into its sidechain, which is
//! what to use on a drum bus where kicks pass through as well; 20 ms of latency for the phase-free body filter. See `clapdsp::space` (`ClapTail`) for the details.
use clapdsp::space::{Space, SpaceRole, SpaceSettings};
use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Params)]
pub struct ClapShaperParams {
    #[persist = "editor-state"]
    editor_state: Arc<ViziaState>,
    /// The window: whether the fine settings are shown (sets its size).
    pub more: Arc<AtomicBool>,
    #[id = "on"]
    pub on: BoolParam,
    #[id = "thr"]
    pub thr: FloatParam,
    #[id = "key"]
    pub key: BoolParam,
    #[id = "body_db"]
    pub body_db: FloatParam,
    #[id = "body_side_db"]
    pub body_side_db: FloatParam,
    /// Takes the body out of the sides: the opposite of Width, kept as its own control so sets that hold a Width keep their sound.
    #[id = "body_narrow_db"]
    pub body_narrow_db: FloatParam,
    #[id = "body_from"]
    pub body_from: FloatParam,
    #[id = "body_to"]
    pub body_to: FloatParam,
    #[id = "lean_db"]
    pub lean_db: FloatParam,
    #[id = "tone_db"]
    pub tone_db: FloatParam,
    #[id = "centre_db"]
    pub centre_db: FloatParam,
    #[id = "push_db"]
    pub push_db: FloatParam,
    #[id = "push_from"]
    pub push_from: FloatParam,
    #[id = "push_to"]
    pub push_to: FloatParam,
    #[id = "tail_db"]
    pub tail_db: FloatParam,
    #[id = "tail_from"]
    pub tail_from: FloatParam,
    #[id = "tail_to"]
    pub tail_to: FloatParam,
    #[id = "split"]
    pub split: FloatParam,
}

fn db(name: &str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min, max })
        .with_unit(" dB")
        .with_step_size(0.1)
        .with_value_to_string(formatters::v2s_f32_rounded(1))
}

fn ms(name: &str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Skewed { min, max, factor: FloatRange::skew_factor(-1.5) })
        .with_unit(" ms")
        .with_step_size(0.1)
        .with_value_to_string(formatters::v2s_f32_rounded(1))
}

impl Default for ClapShaperParams {
    fn default() -> Self {
        let more = Arc::new(AtomicBool::new(false));
        ClapShaperParams {
            editor_state: ViziaState::new(|| (380, 430)),
            more,
            on: BoolParam::new("On", true),
            thr: db("Trigger within", 12.0, 3.0, 40.0),
            key: BoolParam::new("Trigger from sidechain", false),
            body_db: db("Body", 8.0, 0.0, 12.0),
            body_side_db: db("Width", 8.0, 0.0, 18.0),
            body_narrow_db: db("Narrow", 0.0, 0.0, 18.0),
            body_from: ms("Body from", 20.0, 5.0, 100.0),
            body_to: ms("Body to", 95.0, 20.0, 300.0),
            lean_db: db("Lean", 0.0, 0.0, 6.0),
            tone_db: db("Left/right split", 0.0, -6.0, 6.0),
            centre_db: db("Tail to centre", 4.0, 0.0, 9.0),
            push_db: db("Push", 0.0, 0.0, 12.0),
            push_from: ms("Push from", 23.0, 5.0, 100.0),
            push_to: ms("Push to", 63.0, 20.0, 300.0),
            tail_db: db("Tail dip", 7.0, -18.0, 24.0),
            tail_from: ms("Tail from", 150.0, 40.0, 500.0),
            tail_to: ms("Tail to", 250.0, 60.0, 800.0),
            split: FloatParam::new("Tail above", 150.0, FloatRange::Skewed { min: 60.0, max: 1000.0, factor: FloatRange::skew_factor(-2.0) })
                .with_unit(" Hz")
                .with_step_size(1.0)
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
        }
    }
}

impl ClapShaperParams {
    pub fn settings(&self) -> SpaceSettings {
        SpaceSettings {
            role: if self.on.value() { SpaceRole::ClapTail } else { SpaceRole::Off },
            thr_db: self.thr.value(),
            split_hz: self.split.value(),
            tail_db: self.tail_db.value(),
            tail_from_ms: self.tail_from.value(),
            tail_to_ms: self.tail_to.value(),
            body_db: self.body_db.value(),
            body_side_db: self.body_side_db.value() - self.body_narrow_db.value(),
            body_from_ms: self.body_from.value(),
            body_to_ms: self.body_to.value(),
            lean_db: self.lean_db.value(),
            tone_split_db: self.tone_db.value(),
            centre_db: self.centre_db.value(),
            push_db: self.push_db.value(),
            push_from_ms: self.push_from.value(),
            push_to_ms: self.push_to.value(),
            tail_keyed: self.key.value(),
            ..SpaceSettings::default()
        }
    }
}

/// What the editor shows about the audio thread.
#[derive(Default)]
pub struct Status {
    pub claps: AtomicU32,
    /// Lowest gain of the last block, in tenths of a dB.
    pub gain_tenths: AtomicI32,
}

pub struct ClapShaper {
    params: Arc<ClapShaperParams>,
    status: Arc<Status>,
    space: Option<Space>,
    latency: u32,
}

impl Default for ClapShaper {
    fn default() -> Self {
        ClapShaper { params: Arc::new(ClapShaperParams::default()), status: Arc::new(Status::default()), space: None, latency: 0 }
    }
}

#[derive(Lens)]
struct Data {
    params: Arc<ClapShaperParams>,
    status: Arc<Status>,
    more: bool,
}

enum Msg {
    More,
}

impl Model for Data {
    fn event(&mut self, _cx: &mut EventContext, event: &mut Event) {
        event.map(|e, _| match e {
            Msg::More => {
                self.more = !self.more;
                self.params.more.store(self.more, Ordering::Relaxed);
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

fn section(cx: &mut Context, name: &str) {
    Label::new(cx, name).class("section").height(Pixels(20.0)).top(Pixels(8.0));
}

/// A main control: the same row with air around it.
fn main_row<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<ClapShaperParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(130.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0)).top(Stretch(1.0)).bottom(Stretch(1.0));
    })
    .height(Pixels(44.0))
    .col_between(Pixels(8.0));
}

fn row<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<ClapShaperParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(130.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0));
    })
    .height(Pixels(28.0))
    .col_between(Pixels(8.0));
}

impl Plugin for ClapShaper {
    const NAME: &'static str = "Clap Shaper";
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
        create_vizia_editor(self.params.editor_state.clone(), ViziaTheming::Custom, move |cx, _| {
            assets::register_noto_sans_regular(cx);
            assets::register_noto_sans_light(cx);
            assets::register_noto_sans_thin(cx);
            let _ = cx.add_stylesheet(include_style!("src/theme.css"));
            Data { params: params.clone(), status: status.clone(), more: params.more.load(Ordering::Relaxed) }.build(cx);
            VStack::new(cx, |cx| {
                Label::new(cx, "Clap Shaper").class("title").height(Pixels(34.0));
                Label::new(cx, "Shapes the clap. Last on the clap's bus").class("sub").height(Pixels(22.0));
                // one window size: "More settings" swaps the seven main controls for the fine ones
                Binding::new(cx, Data::more, |cx, more| {
                    let more = more.get(cx);
                    VStack::new(cx, |cx| {
                        if more {
                            row(cx, "Trigger within", |p| &p.thr);
                            row(cx, "Trigger from sidechain", |p| &p.key);
                            row(cx, "Body from", |p| &p.body_from);
                            row(cx, "Body to", |p| &p.body_to);
                            row(cx, "Push from", |p| &p.push_from);
                            row(cx, "Push to", |p| &p.push_to);
                            row(cx, "Tail from", |p| &p.tail_from);
                            row(cx, "Tail to", |p| &p.tail_to);
                            row(cx, "Tail above", |p| &p.split);
                            row(cx, "Tail to centre by", |p| &p.centre_db);
                            row(cx, "Lean left to right by", |p| &p.lean_db);
                        } else {
                            main_row(cx, "On", |p| &p.on);
                            main_row(cx, "Body", |p| &p.body_db);
                            main_row(cx, "Wider", |p| &p.body_side_db);
                            main_row(cx, "Narrower", |p| &p.body_narrow_db);
                            main_row(cx, "Push into the clip", |p| &p.push_db);
                            main_row(cx, "Tail dip", |p| &p.tail_db);
                            main_row(cx, "Left/right split", |p| &p.tone_db);
                        }
                    })
                    .height(Pixels(308.0));
                });
                HStack::new(cx, |cx| {
                    Tap::new(cx, |cx| cx.emit(Msg::More), |cx| Label::new(cx, Data::more.map(|m| if *m { "Back" } else { "More settings" })));
                    Label::new(
                        cx,
                        Data::status.map(|s| format!("claps {}   gain {:+.1} dB", s.claps.load(Ordering::Relaxed), s.gain_tenths.load(Ordering::Relaxed) as f32 / 10.0)),
                    )
                    .class("sub")
                    .top(Pixels(5.0));
                })
                .height(Pixels(30.0))
                .top(Pixels(10.0))
                .col_between(Pixels(10.0));
            })
            .class("root")
            .child_left(Pixels(16.0))
            .child_right(Pixels(16.0))
            .child_top(Pixels(10.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        let mut space = Space::new(buffer_config.sample_rate);
        let s = self.params.settings();
        space.update(&s);
        self.latency = space.latency(s.role);
        context.set_latency_samples(self.latency);
        self.space = Some(space);
        true
    }

    fn reset(&mut self) {
        if let Some(s) = &mut self.space {
            s.reset();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(space) = &mut self.space else { return ProcessStatus::Normal };
        let len = buffer.samples();
        if len == 0 {
            return ProcessStatus::Normal;
        }
        let s = self.params.settings();
        space.update(&s);
        let latency = space.latency(s.role);
        if latency != self.latency {
            self.latency = latency;
            context.set_latency_samples(latency);
        }
        let side = aux.inputs.first().map(|b| b.as_slice_immutable()).filter(|sc| !sc.is_empty() && sc[0].len() >= len);
        let sc: Option<[&[f32]; 2]> = side.map(|sc| [&sc[0][..len], &sc[if sc.len() > 1 { 1 } else { 0 }][..len]]);
        space.process(buffer.as_slice(), sc, len);
        self.status.claps.store(space.triggers, Ordering::Relaxed);
        self.status.gain_tenths.store((space.gain_db * 10.0).round() as i32, Ordering::Relaxed);
        ProcessStatus::Normal
    }
}

impl ClapPlugin for ClapShaper {
    const CLAP_ID: &'static str = "com.ogii.clap-shaper";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Lifts the body of the clap and dips its tail");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Utility];
}

impl Vst3Plugin for ClapShaper {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIIClapShaper01";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Dynamics];
}

nih_export_clap!(ClapShaper);
nih_export_vst3!(ClapShaper);
