//! OGII Clap: one synthesized clap, played by any MIDI note. See `synth` for how it works.
pub mod noise;
pub mod synth;

use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::Arc;
use synth::{Controls, Synth, TAIL_MAX};

#[derive(Params)]
pub struct OgiiClapParams {
    #[persist = "editor-state-1"]
    editor_state: Arc<ViziaState>,
    #[id = "tick"]
    pub tick: FloatParam,
    #[id = "thump"]
    pub thump: FloatParam,
    #[id = "highs"]
    pub highs: FloatParam,
    #[id = "ott"]
    pub ott: FloatParam,
    #[id = "tail"]
    pub tail: FloatParam,
    #[id = "width"]
    pub width: FloatParam,
    #[id = "hitwidth"]
    pub hit_width: FloatParam,
    #[id = "kick"]
    pub kick: FloatParam,
    #[id = "dip"]
    pub dip: FloatParam,
    #[id = "zap"]
    pub zap: FloatParam,
    #[id = "snap"]
    pub snap: FloatParam,
    #[id = "level"]
    pub level: FloatParam,
}

fn decibels(name: &str, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, 0.0, FloatRange::Linear { min, max })
        .with_unit(" dB")
        .with_step_size(0.1)
        .with_value_to_string(formatters::v2s_f32_rounded(1))
}

fn percent(name: &str, min: f32, max: f32) -> FloatParam {
    FloatParam::new(name, 100.0, FloatRange::Linear { min, max })
        .with_unit(" %")
        .with_step_size(1.0)
        .with_value_to_string(formatters::v2s_f32_rounded(0))
}

impl Default for OgiiClapParams {
    fn default() -> Self {
        OgiiClapParams {
            editor_state: ViziaState::new(|| (380, 444)),
            tick: decibels("Tick", -12.0, 6.0),
            thump: decibels("Thump", -12.0, 6.0),
            highs: decibels("Highs", -12.0, 6.0),
            ott: percent("OTT", 0.0, 150.0),
            tail: percent("Tail", 40.0, TAIL_MAX as f32 * 100.0),
            width: percent("Width", 0.0, 130.0),
            hit_width: percent("Hit width", 0.0, 130.0),
            // Off by default, so sets saved with an older version sound the same.
            kick: FloatParam::new("Kick", 0.0, FloatRange::Linear { min: 0.0, max: 200.0 })
                .with_unit(" %")
                .with_step_size(1.0)
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
            dip: FloatParam::new("Dip", 0.0, FloatRange::Linear { min: 0.0, max: 200.0 })
                .with_unit(" %")
                .with_step_size(1.0)
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
            zap: FloatParam::new("Zap", 0.0, FloatRange::Linear { min: 0.0, max: 100.0 })
                .with_unit(" %")
                .with_step_size(1.0)
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
            snap: FloatParam::new("Snap", 0.0, FloatRange::Linear { min: 0.0, max: 100.0 })
                .with_unit(" %")
                .with_step_size(1.0)
                .with_value_to_string(formatters::v2s_f32_rounded(0)),
            level: decibels("Level", -24.0, 6.0).with_smoother(SmoothingStyle::Linear(10.0)),
        }
    }
}

impl OgiiClapParams {
    fn controls(&self) -> Controls {
        Controls {
            tick_db: self.tick.value() as f64,
            thump_db: self.thump.value() as f64,
            highs_db: self.highs.value() as f64,
            ott: self.ott.value() as f64 / 100.0,
            tail: self.tail.value() as f64 / 100.0,
            width: self.width.value() as f64 / 100.0,
            hit_width: self.hit_width.value() as f64 / 100.0,
            kick: self.kick.value() as f64 / 100.0,
            dip: self.dip.value() as f64 / 100.0,
            zap: self.zap.value() as f64 / 100.0,
            snap: self.snap.value() as f64 / 100.0,
        }
    }
}

pub struct OgiiClap {
    params: Arc<OgiiClapParams>,
    synth: Option<Synth>,
    /// What was still sounding when a new note arrived fades out from here, so a retrigger does not click.
    left_over: [f64; 2],
    last: [f64; 2],
    fade: f64,
}

impl Default for OgiiClap {
    fn default() -> Self {
        OgiiClap { params: Arc::default(), synth: None, left_over: [0.0; 2], last: [0.0; 2], fade: 0.0 }
    }
}

#[derive(Lens)]
struct Data {
    params: Arc<OgiiClapParams>,
}

impl Model for Data {}

fn row<P, FMap>(cx: &mut Context, label: &str, map: FMap)
where
    P: Param + 'static,
    FMap: Fn(&Arc<OgiiClapParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(130.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0));
    })
    .height(Pixels(28.0))
    .col_between(Pixels(8.0));
}

impl Plugin for OgiiClap {
    const NAME: &'static str = "OGII Clap";
    const VENDOR: &'static str = "OGII";
    const URL: &'static str = env!("CARGO_PKG_HOMEPAGE");
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];

    const MIDI_INPUT: MidiConfig = MidiConfig::Basic;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        create_vizia_editor(self.params.editor_state.clone(), ViziaTheming::Custom, move |cx, _| {
            assets::register_noto_sans_regular(cx);
            assets::register_noto_sans_light(cx);
            assets::register_noto_sans_thin(cx);
            let _ = cx.add_stylesheet(include_str!("theme.css"));
            Data { params: params.clone() }.build(cx);
            VStack::new(cx, |cx| {
                Label::new(cx, "OGII Clap").class("title").height(Pixels(34.0));
                Label::new(cx, "Any note plays it. Every hit is the same.").class("sub").height(Pixels(22.0));
                row(cx, "Tick", |p| &p.tick);
                row(cx, "Thump", |p| &p.thump);
                row(cx, "Highs", |p| &p.highs);
                row(cx, "OTT", |p| &p.ott);
                row(cx, "Tail", |p| &p.tail);
                row(cx, "Width", |p| &p.width);
                row(cx, "Hit width", |p| &p.hit_width);
                row(cx, "Zap", |p| &p.zap);
                row(cx, "Kick", |p| &p.kick);
                row(cx, "Dip", |p| &p.dip);
                row(cx, "Snap", |p| &p.snap);
                row(cx, "Level", |p| &p.level);
            })
            .class("root")
            .child_left(Pixels(16.0))
            .child_right(Pixels(16.0))
            .child_top(Pixels(10.0))
            .row_between(Pixels(2.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, _context: &mut impl InitContext<Self>) -> bool {
        self.synth = Some(Synth::new(buffer_config.sample_rate as f64));
        self.fade = 1000.0 / buffer_config.sample_rate as f64;
        true
    }

    fn reset(&mut self) {
        if let Some(s) = &mut self.synth {
            s.stop();
        }
        self.left_over = [0.0; 2];
        self.last = [0.0; 2];
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(synth) = &mut self.synth else { return ProcessStatus::Normal };
        // Before any note, so a changed snap setting is worked out between hits.
        synth.prepare(self.params.controls());
        let mut event = context.next_event();
        for (n, frame) in buffer.iter_samples().enumerate() {
            while let Some(e) = event {
                if e.timing() as usize > n {
                    break;
                }
                if let NoteEvent::NoteOn { velocity, .. } = e {
                    if velocity > 0.0 {
                        self.left_over = self.last;
                        synth.start(self.params.controls());
                    }
                }
                event = context.next_event();
            }
            let hit = synth.next();
            let level = nih_plug::util::db_to_gain(self.params.level.smoothed.next()) as f64;
            for (c, out) in frame.into_iter().enumerate().take(2) {
                self.last[c] = hit[c] + self.left_over[c];
                *out = (self.last[c] * level) as f32;
                // About one millisecond.
                self.left_over[c] *= 1.0 - self.fade;
                if self.left_over[c].abs() < 1e-6 {
                    self.left_over[c] = 0.0;
                }
            }
        }
        if synth.playing() { ProcessStatus::KeepAlive } else { ProcessStatus::Normal }
    }
}

impl ClapPlugin for OgiiClap {
    const CLAP_ID: &'static str = "com.ogii.clap";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("One synthesized clap");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::Instrument, ClapFeature::Synthesizer, ClapFeature::Drum, ClapFeature::Stereo];
}

impl Vst3Plugin for OgiiClap {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIIClapSynth001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Synth, Vst3SubCategory::Drum];
}

nih_export_clap!(OgiiClap);
nih_export_vst3!(OgiiClap);
