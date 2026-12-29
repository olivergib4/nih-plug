//! Max Width: keeps the growls from getting wider than a limit, so the clap keeps its room. Put it last on
//! the growl group. See `width` for how it works.
pub mod width;

use nih_plug::prelude::*;
use nih_plug_vizia::vizia::prelude::*;
use nih_plug_vizia::widgets::*;
use nih_plug_vizia::{assets, create_vizia_editor, ViziaState, ViziaTheming};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use width::Width;

#[derive(Params)]
pub struct MaxWidthParams {
    #[persist = "editor-state-1"]
    editor_state: Arc<ViziaState>,
    #[id = "on"]
    pub on: BoolParam,
    #[id = "limit"]
    pub limit: FloatParam,
}

impl Default for MaxWidthParams {
    fn default() -> Self {
        MaxWidthParams {
            editor_state: ViziaState::new(|| (380, 190)),
            on: BoolParam::new("On", true),
            limit: FloatParam::new("Max width", -6.0, FloatRange::Linear { min: -14.0, max: 0.0 })
                .with_unit(" dB")
                .with_step_size(0.5)
                .with_value_to_string(formatters::v2s_f32_rounded(1)),
        }
    }
}

const SILENT: f32 = -999.0;

pub struct Status {
    on: AtomicBool,
    width: AtomicF32,
    cut: AtomicF32,
}

pub struct MaxWidth {
    params: Arc<MaxWidthParams>,
    status: Arc<Status>,
    width: Option<Width>,
}

impl Default for MaxWidth {
    fn default() -> Self {
        let status = Status { on: AtomicBool::new(true), width: AtomicF32::new(SILENT), cut: AtomicF32::new(0.0) };
        MaxWidth { params: Arc::new(MaxWidthParams::default()), status: Arc::new(status), width: None }
    }
}

fn line(s: &Status) -> String {
    let (w, c) = (s.width.load(Ordering::Relaxed), s.cut.load(Ordering::Relaxed));
    if !s.on.load(Ordering::Relaxed) {
        String::from("Off")
    } else if w <= SILENT {
        String::from("Nothing playing")
    } else if w > 6.0 {
        String::from("Almost no centre: this will be very quiet in mono")
    } else if c < 0.1 {
        format!("Coming in at {w:.0} dB, nothing to do")
    } else {
        format!("Coming in at {w:.0} dB, sides turned down {c:.1} dB")
    }
}

#[derive(Lens)]
struct Data {
    params: Arc<MaxWidthParams>,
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
    FMap: Fn(&Arc<MaxWidthParams>) -> &P + Copy + 'static,
{
    HStack::new(cx, |cx| {
        Label::new(cx, label).class("plabel").width(Pixels(130.0));
        ParamSlider::new(cx, Data::params, map).width(Pixels(200.0));
    })
    .height(Pixels(28.0))
    .col_between(Pixels(8.0));
}

impl Plugin for MaxWidth {
    const NAME: &'static str = "Max Width";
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
                Label::new(cx, "Max Width").class("title").height(Pixels(34.0));
                Label::new(cx, "Stops the growls getting too wide for the clap").class("sub").height(Pixels(22.0));
                row(cx, "On", |p| &p.on);
                row(cx, "Max width", |p| &p.limit);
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
        self.width = Some(Width::new(buffer_config.sample_rate));
        true
    }

    fn reset(&mut self) {
        if let Some(w) = &mut self.width {
            w.reset();
        }
        self.status.width.store(SILENT, Ordering::Relaxed);
        self.status.cut.store(0.0, Ordering::Relaxed);
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, _context: &mut impl ProcessContext<Self>) -> ProcessStatus {
        if let (Some(w), [l, r]) = (&mut self.width, buffer.as_slice()) {
            w.process(l, r, self.params.on.value(), self.params.limit.value());
            self.status.on.store(self.params.on.value(), Ordering::Relaxed);
            self.status.width.store(w.width_db().unwrap_or(SILENT), Ordering::Relaxed);
            self.status.cut.store(w.cut_db(), Ordering::Relaxed);
        }
        ProcessStatus::Normal
    }
}

impl ClapPlugin for MaxWidth {
    const CLAP_ID: &'static str = "com.ogii.maxwidth";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Stops the growls getting too wide for the clap");
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::AudioEffect, ClapFeature::Stereo, ClapFeature::Utility];
}

impl Vst3Plugin for MaxWidth {
    const VST3_CLASS_ID: [u8; 16] = *b"OGIIMaxWidth0001";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Tools];
}

nih_export_clap!(MaxWidth);
nih_export_vst3!(MaxWidth);
