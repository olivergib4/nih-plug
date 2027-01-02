//! OGII True Peak: trims only the peaks between samples, down to a ceiling. Put it last on the master.
//! See `peak` for how it works.
pub mod peak;

use nih_plug::prelude::*;
use nih_plug::util;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use peak::{TruePeak, LATENCY};

#[derive(Params)]
pub struct TruePeakParams {
    #[persist = "editor-state-1"]
    editor_state: Arc<ViziaState>,
    #[id = "on"]
    pub on: BoolParam,
    #[id = "ceiling"]
    pub ceiling: FloatParam,
}

impl Default for TruePeakParams {
    fn default() -> Self {
        TruePeakParams {
            editor_state: ViziaState::new(|| (380, 190)),
            on: BoolParam::new("On", true),
            ceiling: FloatParam::new("Ceiling", 3.0, FloatRange::Linear { min: 0.0, max: 6.0 })
                .with_unit(" dB")
                .with_step_size(0.5)
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
        }
    }
}

const SILENT: f32 = -999.0;

pub struct Status {
    on: AtomicBool,
    peak_in: AtomicF32,
    peak_out: AtomicF32,
}

pub struct OgiiTruePeak {
    params: Arc<TruePeakParams>,
    status: Arc<Status>,
    peak: TruePeak,
    hold: [f32; 2],
    held: f32,
    rate: f32,
}

impl Default for OgiiTruePeak {
    fn default() -> Self {
        let status = Status { on: AtomicBool::new(true), peak_in: AtomicF32::new(SILENT), peak_out: AtomicF32::new(SILENT) };
        OgiiTruePeak { params: Arc::new(TruePeakParams::default()), status: Arc::new(status), peak: TruePeak::new(), hold: [0.0; 2], held: 0.0, rate: 44100.0 }
    }
}

fn line(s: &Status) -> String {
    let (i, o) = (s.peak_in.load(Ordering::Relaxed), s.peak_out.load(Ordering::Relaxed));
    if i <= SILENT {
        String::from("Nothing playing")
    } else if !s.on.load(Ordering::Relaxed) {
        format!("Off. True peak {i:+.1} dB")
    } else if i - o < 0.05 {
        format!("True peak {i:+.1} dB, nothing to do")
    } else {
        format!("True peak {i:+.1} dB in, {o:+.1} dB out")
    }
}

#[derive(Lens)]
struct Data {
    params: Arc<TruePeakParams>,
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
    FMap: Fn(&Arc<TruePeakParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(130.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0));
    })
    .height(Pixels(28.0))
    .col_between(Pixels(8.0));
}

impl Plugin for OgiiTruePeak {
    const NAME: &'static str = "OGII True Peak";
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
                Label::new(cx, "OGII True Peak").class("title").height(Pixels(34.0));
                Label::new(cx, "Trims only the peaks between samples").class("sub").height(Pixels(22.0));
                row(cx, "On", |p| &p.on);
                row(cx, "Ceiling", |p| &p.ceiling);
                Label::new(cx, Data::line).class("sub").height(Pixels(22.0)).top(Pixels(8.0));
            })
            .class("root")
            .child_left(Pixels(16.0))
            .child_right(Pixels(16.0))
            .child_top(Pixels(10.0))
            .row_between(Pixels(2.0));
        })
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, buffer_config: &BufferConfig, context: &mut impl InitContext<Self>) -> bool {
        self.rate = buffer_config.sample_rate;
        context.set_latency_samples(LATENCY as u32);
        true
    }

    fn reset(&mut self) {
        self.peak.reset();
        self.hold = [0.0; 2];
        self.held = 0.0;
        self.status.peak_in.store(SILENT, Ordering::Relaxed);
        self.status.peak_out.store(SILENT, Ordering::Relaxed);
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, _context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        if let [l, r] = buffer.as_slice() {
            let on = self.params.on.value();
            self.peak.process(l, r, on, util::db_to_gain(self.params.ceiling.value()));
            // the window shows the highest peak of the last 3 seconds or so
            let (i, o) = self.peak.take_peaks();
            self.held += l.len() as f32 / self.rate;
            if self.held > 3.0 {
                self.held = 0.0;
                self.hold = [0.0; 2];
            }
            self.hold = [self.hold[0].max(i), self.hold[1].max(o)];
            let db = |v: f32| if v > 1e-4 { util::gain_to_db(v) } else { SILENT };
            self.status.on.store(on, Ordering::Relaxed);
            self.status.peak_in.store(db(self.hold[0]), Ordering::Relaxed);
            self.status.peak_out.store(db(self.hold[1]), Ordering::Relaxed);
        }
        // the delayed end still has to come out
        ProcessStatus::Tail(LATENCY as u32)
    }
}

impl ClapPlugin for OgiiTruePeak {
    const CLAP_ID: &'static str = "com.ogii.truepeak";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Trims only the peaks between samples");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Utility];
}

impl Vst3Plugin for OgiiTruePeak {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIITruePeak0001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nih_export_clap!(OgiiTruePeak);
nih_export_vst3!(OgiiTruePeak);
