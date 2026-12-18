//! Layer › Image Trace: the active layer's pixels traced into shape
//! layers, one per color, like Illustrator's Image Trace panel (preset,
//! mode, colors or threshold; advanced: paths, corners, noise, method,
//! ignore white). Traced on another thread at each change, previewed on
//! the canvas; Trace expands the result into shape layers (in a group),
//! one undo step. A tracing can be cancelled.

use std::sync::atomic::Ordering;
use std::sync::mpsc;

use image::RgbaImage;

use super::dialogs::{DialogSpec, Track, block, floating_dialog, gap_between_blocks, slider_row};
use super::*;
use crate::vector::image_trace::{
    self, Job, MAX_COLORS, MAX_NOISE, Method, Mode, Preset, Settings, Traced,
};
use crate::vector::{Paint, Shape, ShapeStroke, pt};

/// The window and a tracing being applied.
#[derive(Default)]
pub(super) struct ImageTrace {
    pub(super) window: Option<Box<TraceWindow>>,
    applying: Option<Applying>,
}

impl ImageTrace {
    /// The window or a tracing under way keep the keyboard.
    pub(super) fn busy(&self) -> bool {
        self.window.is_some() || self.applying.is_some()
    }
}

/// A tracing on another thread.
struct Running {
    settings: Settings,
    job: Arc<Job>,
    rx: mpsc::Receiver<Option<Done>>,
    started: f64,
}

/// A tracing done, and its rendering over the layer.
struct Done {
    settings: Settings,
    traced: Arc<Traced>,
    image: RgbaImage,
}

/// A tracing applied once done (Trace before the preview was ready).
struct Applying {
    run: Running,
    window: Box<TraceWindow>,
}

pub(super) struct TraceWindow {
    /// The preset the settings come from (`None`: changed since: Custom).
    pub(super) preset: Option<Preset>,
    pub(super) settings: Settings,
    pub(super) advanced: bool,
    pub(super) preview: bool,
    /// The shape layers go into a group.
    pub(super) group: bool,
    layer: u64,
    name: String,
    source: Arc<RgbaImage>,
    offset: (i64, i64),
    running: Option<Running>,
    done: Option<(Settings, Arc<Traced>)>,
}

impl TraceWindow {
    fn start(&self, now: f64, ctx: &egui::Context) -> Running {
        let job = Arc::new(Job::default());
        let (tx, rx) = mpsc::channel();
        let (source, settings, flag, ctx) = (
            Arc::clone(&self.source),
            self.settings,
            Arc::clone(&job),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let _job = crate::diag::job("Image Trace");
            let done = image_trace::trace_image(&source, &settings, &flag).map(|traced| {
                let image = traced.render(1.0);
                Done {
                    settings,
                    traced: Arc::new(traced),
                    image,
                }
            });
            let _ = tx.send(done);
            ctx.request_repaint();
        });
        Running {
            settings: self.settings,
            job,
            rx,
            started: now,
        }
    }

    fn body(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        block(ui, |ui| {
            let custom = t!("trc-preset-custom");
            let shown = self.preset.map_or(custom, preset_name);
            ui_kit::field_label(ui, &t!("trc-preset"));
            ui_kit::combo(ui, "trc_preset", None, &shown, width, |ui| {
                for p in Preset::ALL {
                    if ui
                        .selectable_label(self.preset == Some(p), preset_name(p))
                        .clicked()
                    {
                        self.preset = Some(p);
                        self.settings = p.settings();
                    }
                }
            });
            let before = self.settings;
            ui_kit::field_label(ui, &t!("trc-mode"));
            let s = &mut self.settings;
            ui_kit::combo(ui, "trc_mode", None, &mode_name(s.mode), width, |ui| {
                for m in [Mode::Color, Mode::Grayscale, Mode::BlackWhite] {
                    ui.selectable_value(&mut s.mode, m, mode_name(m));
                }
            });
            match s.mode {
                Mode::Color | Mode::Grayscale => {
                    let label = match s.mode {
                        Mode::Color => t!("trc-colors"),
                        _ => t!("trc-grays"),
                    };
                    let mut v = s.colors as f32;
                    let range = 2.0..=MAX_COLORS as f32;
                    if slider_row(ui, &label, None, &mut v, range, "", Track::Accent, 6.0) {
                        s.colors = v.round() as u32;
                    }
                }
                Mode::BlackWhite => {
                    let mut v = s.threshold as f32;
                    let label = t!("trc-threshold");
                    if slider_row(
                        ui,
                        &label,
                        None,
                        &mut v,
                        0.0..=255.0,
                        "",
                        Track::Accent,
                        128.0,
                    ) {
                        s.threshold = v.round() as u8;
                    }
                }
            }
            let arrow = if self.advanced {
                icon::CARET_DOWN
            } else {
                icon::CARET_RIGHT
            };
            if ui
                .add(egui::Button::new(format!("{arrow} {}", t!("trc-advanced"))).frame(false))
                .clicked()
            {
                self.advanced = !self.advanced;
            }
            if self.advanced {
                let pct = i18n::percent("");
                slider_row(
                    ui,
                    &t!("trc-paths"),
                    None,
                    &mut s.paths,
                    0.0..=100.0,
                    &pct,
                    Track::Accent,
                    50.0,
                );
                slider_row(
                    ui,
                    &t!("trc-corners"),
                    None,
                    &mut s.corners,
                    0.0..=100.0,
                    &pct,
                    Track::Accent,
                    75.0,
                );
                let mut noise = s.noise as f32;
                // Units carry their own space ("25 px").
                let px = format!(" {}", t!("trc-px"));
                let range = 1.0..=MAX_NOISE as f32;
                let label = t!("trc-noise");
                if slider_row(
                    ui,
                    &label,
                    None,
                    &mut noise,
                    range,
                    &px,
                    Track::Accent,
                    25.0,
                ) {
                    s.noise = noise.round() as u32;
                }
                ui_kit::field_label(ui, &t!("trc-method"));
                super::dialogs::full_segmented(
                    ui,
                    &mut s.method,
                    &[
                        (Method::Abutting, &t!("trc-method-abutting")),
                        (Method::Overlapping, &t!("trc-method-overlapping")),
                    ],
                );
                ui_kit::checkbox(ui, &mut s.ignore_white, &t!("trc-ignore-white"));
            }
            if self.settings != before {
                self.preset = None;
            }
        });
        gap_between_blocks(ui);
        block(ui, |ui| {
            ui_kit::checkbox(ui, &mut self.group, &t!("trc-group"));
            let info = match &self.done {
                Some((s, t)) if *s == self.settings => t!(
                    "trc-info",
                    paths = t.path_count(),
                    colors = t.colors.len(),
                    anchors = t.anchor_count()
                ),
                _ if self.running.is_some() => t!("trc-tracing"),
                _ => String::new(),
            };
            if !info.is_empty() {
                ui_kit::hint(ui, info);
            }
            if let Some((w, h)) = image_trace::reduced_size(self.source.dimensions()) {
                ui_kit::hint(ui, t!("trc-reduced", width = w, height = h));
            }
        });
    }
}

fn preset_name(p: Preset) -> String {
    match p {
        Preset::Default => t!("trc-preset-default"),
        Preset::HighFidelityPhoto => t!("trc-preset-high-fidelity"),
        Preset::LowFidelityPhoto => t!("trc-preset-low-fidelity"),
        Preset::ThreeColors => t!("trc-preset-colors", count = 3),
        Preset::SixColors => t!("trc-preset-colors", count = 6),
        Preset::SixteenColors => t!("trc-preset-colors", count = 16),
        Preset::ShadesOfGray => t!("trc-preset-grays"),
        Preset::BlackWhiteLogo => t!("trc-preset-logo"),
        Preset::SketchedArt => t!("trc-preset-sketch"),
        Preset::Silhouettes => t!("trc-preset-silhouettes"),
    }
}

fn mode_name(m: Mode) -> String {
    match m {
        Mode::Color => t!("trc-mode-color"),
        Mode::Grayscale => t!("trc-mode-grayscale"),
        Mode::BlackWhite => t!("trc-mode-black-white"),
    }
}

impl AtelierApp {
    /// Layer › Image Trace…: the window, for the active layer's pixels.
    pub(super) fn open_image_trace(&mut self) {
        let Some(doc) = &self.doc else { return };
        let layer = doc.active_layer();
        let traceable = matches!(layer.kind, LayerKind::Pixels)
            && layer.image().width() > 0
            && layer.image().height() > 0;
        if !traceable {
            self.status_cannot(t!("trc-status-no-pixels"));
            return;
        }
        if self.refuse_new_layer_locked() {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let layer = doc.active_layer();
        let window = TraceWindow {
            preset: Some(Preset::Default),
            settings: Preset::Default.settings(),
            advanced: false,
            preview: true,
            group: true,
            layer: layer.id,
            name: layer.name.clone(),
            source: Arc::new(layer.image().clone()),
            offset: layer.offset,
            running: None,
            done: None,
        };
        self.image_trace.window = Some(Box::new(window));
    }

    /// The window, its tracings, a tracing being applied.
    pub(super) fn image_trace_window(&mut self, ctx: &egui::Context) {
        self.poll_trace_applying(ctx);
        let Some(mut window) = self.image_trace.window.take() else {
            return;
        };
        let now = ctx.input(|i| i.time);
        // The layer went (undo in another way…): the window closes.
        let present = self
            .doc
            .as_ref()
            .is_some_and(|d| d.active_layer().id == window.layer);
        if !present {
            self.end_layer_preview();
            return;
        }
        // A tracing done.
        if let Some(run) = &window.running {
            match run.rx.try_recv() {
                Ok(Some(done)) => {
                    window.running = None;
                    if window.preview && done.settings == window.settings {
                        let fp = fingerprint(window.layer, &done.settings);
                        self.show_preview_at(
                            LayerPreview::Filter(fp),
                            done.image,
                            window.offset,
                            None,
                        );
                    }
                    window.done = Some((done.settings, done.traced));
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => window.running = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        // Settings changed: traced again (the tracing under way stops).
        let current = window.done.as_ref().is_some_and(|d| d.0 == window.settings);
        let under_way = window
            .running
            .as_ref()
            .is_some_and(|r| r.settings == window.settings);
        if window.preview && !current && !under_way {
            if let Some(r) = window.running.take() {
                r.job.cancel.store(true, Ordering::Relaxed);
            }
            window.running = Some(window.start(now, ctx));
        }
        if !window.preview {
            self.end_layer_preview();
        }
        if window.running.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let title = t!("trc-title");
        let mut preview = window.preview;
        let out = floating_dialog(
            ctx,
            DialogSpec {
                pivot: egui::Align2::RIGHT_TOP,
                width: 300.0,
                preview: Some(&mut preview),
                ok: t!("trc-trace"),
                first_field: false,
                ..DialogSpec::new("image_trace", title, dialogs::tool_dialog_pos(ctx))
            },
            |ui| window.body(ui),
        );
        if preview != window.preview {
            window.preview = preview;
            // Shown again from the tracing kept.
            window.done = None;
        }
        if out.cancel {
            if let Some(r) = window.running.take() {
                r.job.cancel.store(true, Ordering::Relaxed);
            }
            self.end_layer_preview();
            return;
        }
        if out.ok {
            if let Some((s, traced)) = &window.done
                && *s == window.settings
            {
                let traced = Arc::clone(traced);
                self.end_layer_preview();
                self.apply_trace(&window, &traced);
                return;
            }
            // Not traced yet: applied once it is.
            let run = match window.running.take() {
                Some(r) if r.settings == window.settings => r,
                other => {
                    if let Some(r) = other {
                        r.job.cancel.store(true, Ordering::Relaxed);
                    }
                    window.start(now, ctx)
                }
            };
            self.image_trace.applying = Some(Applying { run, window });
            return;
        }
        self.image_trace.window = Some(window);
    }

    /// The tracing being applied: its progress (cancellable), then the
    /// layers.
    fn poll_trace_applying(&mut self, ctx: &egui::Context) {
        let Some(a) = &self.image_trace.applying else {
            return;
        };
        match a.run.rx.try_recv() {
            Ok(Some(done)) => {
                let a = self.image_trace.applying.take().expect("applying");
                self.end_layer_preview();
                self.apply_trace(&a.window, &done.traced);
            }
            Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                self.image_trace.applying = None;
                self.end_layer_preview();
            }
            Err(mpsc::TryRecvError::Empty) => {
                let fraction = a.run.job.progress.load(Ordering::Relaxed) as f32 / 1000.0;
                let name = a.window.name.clone();
                let started = a.run.started;
                if filters_ui::cancellable_indicator(
                    ctx,
                    "image_trace_busy",
                    &name,
                    started,
                    Some(fraction),
                ) {
                    let a = self.image_trace.applying.take().expect("applying");
                    a.run.job.cancel.store(true, Ordering::Relaxed);
                    self.end_layer_preview();
                    self.status
                        .set(t!("retouch-status-cancelled", name = name.as_str()));
                }
            }
        }
    }

    /// The tracing's colors as shape layers above the traced one (in a
    /// group if asked), one undo step.
    fn apply_trace(&mut self, window: &TraceWindow, traced: &Traced) {
        if traced.colors.is_empty() {
            self.status_cannot(t!("trc-status-nothing"));
            return;
        }
        let o = pt(window.offset.0 as f32, window.offset.1 as f32);
        let shapes: Vec<(String, Shape)> = traced
            .colors
            .iter()
            .map(|c| {
                let shape = Shape {
                    path: c.path.translated(o),
                    fill: Paint::Color(c.color),
                    stroke: ShapeStroke::default(),
                    live: None,
                };
                (t!("trc-layer-name", color = hex_color(c.color)), shape)
            })
            .collect();
        let group = window.group.then(|| t!("trc-group-name"));
        let Some(doc) = &mut self.doc else { return };
        doc.add_traced_layers(t!("trc-title"), group, shapes);
        self.status.set(t!(
            "trc-status-done",
            name = window.name.as_str(),
            colors = traced.colors.len(),
            anchors = traced.anchor_count()
        ));
    }
}

/// Fingerprint of a preview: the layer and the settings.
fn fingerprint(layer: u64, s: &Settings) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        layer,
        s.mode,
        s.colors,
        s.threshold,
        s.paths.to_bits(),
        s.corners.to_bits(),
        s.noise,
        s.method,
        s.ignore_white,
    )
        .hash(&mut h);
    // Never a filter's (those have the top bit clear).
    h.finish() | 1 << 63
}

#[cfg(test)]
#[path = "image_trace_tests.rs"]
mod tests;
