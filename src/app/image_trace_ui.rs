//! Layer › Image Trace: the active layer's pixels traced into shape
//! layers, one per color, like Illustrator's Image Trace panel (preset,
//! mode, colors or threshold; advanced: paths, corners, noise, method,
//! ignore white). Traced by the window's own thread (one tracing at a
//! time, the latest settings win; while a slider is dragged, once they
//! rest), previewed on the canvas at the traced size; Trace makes the
//! shape layers on that thread too (in a group), one undo step. Anything
//! under way can be cancelled.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex, mpsc};

use image::RgbaImage;

use super::dialogs::{DialogSpec, Track, block, floating_dialog, gap_between_blocks, slider_row};
use super::*;
use crate::document::{TracedLayer, traced_bytes, traced_layers};
use crate::vector::image_trace::{
    self, Job, MAX_COLORS, MAX_NOISE, Method, Mode, Preset, Settings, Traced,
};
use crate::vector::{Paint, Shape, ShapeStroke, pt};

/// Settings changed while the pointer is down (a slider dragged) are
/// traced once they have rested this long (seconds).
const REST: f64 = 0.15;
/// Share of a job's progress its tracing fills, before the rendering.
const TRACE_SHARE: f32 = 0.7;

/// The window and a tracing being applied.
#[derive(Default)]
pub(super) struct ImageTrace {
    pub(super) window: Option<Box<TraceWindow>>,
    applying: Option<Box<TraceWindow>>,
}

impl ImageTrace {
    /// The window or a tracing under way keep the keyboard.
    pub(super) fn busy(&self) -> bool {
        self.window.is_some() || self.applying.is_some()
    }

    /// Its layers being made (the window's close waits for them).
    pub(super) fn applying(&self) -> bool {
        self.applying.is_some()
    }
}

/// What a tracing is for.
enum Goal {
    /// The preview: rendered at the size traced, brought to the layer's.
    Preview,
    /// The shape layers: the traced paths moved by `offset`, rendered
    /// within `limit`, unless they need more than `free` bytes.
    Layers {
        offset: (i64, i64),
        limit: crate::document::PixelRect,
        free: u64,
    },
}

/// A request to the window's thread.
struct Order {
    id: u64,
    settings: Settings,
    job: Arc<Job>,
    /// Already traced with these settings: only the goal is left.
    traced: Option<Arc<Traced>>,
    goal: Goal,
    /// Fails (for the tests).
    #[cfg(test)]
    panic: bool,
}

/// What the window's thread sends back.
enum Outcome {
    /// Traced (the goal follows).
    Traced(u64, Arc<Traced>),
    /// The order done: `None` if cancelled, `Err` if it failed.
    Done(u64, Result<Option<Product>, ()>),
}

enum Product {
    Preview(RgbaImage),
    Layers(Arc<Traced>, Vec<TracedLayer>),
    /// The layers would need these bytes, more than is free.
    TooLarge(u64),
}

/// The order the window's thread takes next (the latest wins), or the
/// thread told to end.
#[derive(Default)]
pub(super) struct Slot {
    next: Option<Order>,
    closed: bool,
}

/// The window's tracing thread: one order at a time. Dropped, it cancels
/// what it does and ends.
struct Tracer {
    slot: Arc<(Mutex<Slot>, Condvar)>,
    rx: mpsc::Receiver<Outcome>,
    next_id: u64,
    /// The job of the last order.
    job: Option<Arc<Job>>,
    #[cfg(test)]
    fail_next: bool,
}

impl Tracer {
    fn new(source: Arc<RgbaImage>, ctx: &egui::Context) -> Self {
        let slot: Arc<(Mutex<Slot>, Condvar)> = Arc::default();
        let (tx, rx) = mpsc::channel();
        let (theirs, ctx) = (Arc::clone(&slot), ctx.clone());
        std::thread::spawn(move || {
            while let Some(order) = take(&theirs) {
                let id = order.id;
                let _job = crate::diag::job("Image Trace");
                let traced = |t: &Arc<Traced>| {
                    let _ = tx.send(Outcome::Traced(id, Arc::clone(t)));
                    ctx.request_repaint();
                };
                let done = catch_unwind(AssertUnwindSafe(|| work(&source, order, traced)));
                if tx.send(Outcome::Done(id, done.map_err(|_| ()))).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            slot,
            rx,
            next_id: 0,
            job: None,
            #[cfg(test)]
            fail_next: false,
        }
    }

    /// Asks for `settings` traced for `goal` (from `traced` if given):
    /// the order before it is cancelled, or replaced if not started.
    fn order(
        &mut self,
        settings: Settings,
        traced: Option<Arc<Traced>>,
        goal: Goal,
        before: Option<&Pending>,
        now: f64,
    ) -> Pending {
        if let Some(p) = before {
            p.job.cancel.store(true, Ordering::Relaxed);
        }
        self.next_id += 1;
        let job = Arc::new(Job::with_share(if traced.is_some() {
            0.0
        } else {
            TRACE_SHARE
        }));
        self.job = Some(Arc::clone(&job));
        let (lock, wake) = &*self.slot;
        lock_slot(lock).next = Some(Order {
            id: self.next_id,
            settings,
            job: Arc::clone(&job),
            traced,
            goal,
            #[cfg(test)]
            panic: self.fail_next,
        });
        wake.notify_one();
        Pending {
            id: self.next_id,
            settings,
            job,
            started: now,
        }
    }
}

impl Drop for Tracer {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
        let (lock, wake) = &*self.slot;
        let mut slot = lock_slot(lock);
        slot.closed = true;
        slot.next = None;
        wake.notify_one();
    }
}

fn lock_slot(m: &Mutex<Slot>) -> std::sync::MutexGuard<'_, Slot> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The next order, waiting for it; `None` once the window is gone.
fn take(slot: &(Mutex<Slot>, Condvar)) -> Option<Order> {
    let (lock, wake) = slot;
    let mut s = lock_slot(lock);
    loop {
        if s.closed {
            return None;
        }
        if let Some(o) = s.next.take() {
            return Some(o);
        }
        s = wake.wait(s).unwrap_or_else(|e| e.into_inner());
    }
}

/// An order carried out on the window's thread; `traced` is told the
/// tracing first. `None` if cancelled.
fn work(source: &RgbaImage, order: Order, traced: impl Fn(&Arc<Traced>)) -> Option<Product> {
    let job = &*order.job;
    if job.cancelled() {
        return None;
    }
    #[cfg(test)]
    assert!(!order.panic, "a tracing that fails");
    let t = match order.traced {
        Some(t) => t,
        None => {
            // On the background pool: the frame never waits for its tasks.
            let settings = &order.settings;
            let t = super::jobs::pool().install(|| image_trace::trace_image(source, settings, job));
            let t = Arc::new(t?);
            traced(&t);
            t
        }
    };
    match order.goal {
        Goal::Preview => {
            let size = t.size;
            let image = t.render_unless(preview_scale(&t), job)?;
            if image.dimensions() == size {
                return Some(Product::Preview(image));
            }
            let filter = image::imageops::FilterType::Triangle;
            let image = crate::pixel_ops::resize_unless(&image, size.0, size.1, filter, &job.cancel);
            Some(Product::Preview(image?))
        }
        Goal::Layers {
            offset,
            limit,
            free,
        } => {
            let o = pt(offset.0 as f32, offset.1 as f32);
            let shapes: Vec<Shape> = t
                .colors
                .iter()
                .map(|c| Shape {
                    path: c.path.translated(o),
                    fill: Paint::Color(c.color),
                    stroke: ShapeStroke::default(),
                    live: None,
                })
                .collect();
            let need = traced_bytes(&shapes, limit);
            if need > free {
                return Some(Product::TooLarge(need));
            }
            let layers = traced_layers(shapes, limit, &job.cancel, &|f| job.report_after(f))?;
            Some(Product::Layers(t, layers))
        }
    }
}

/// The scale a tracing's preview is rendered at: that of the image traced.
pub(super) fn preview_scale(t: &Traced) -> f32 {
    t.reduced.map_or(1.0, |(w, _)| w as f32 / t.size.0.max(1) as f32)
}

/// The order under way.
pub(super) struct Pending {
    id: u64,
    settings: Settings,
    job: Arc<Job>,
    started: f64,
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
    tracer: Option<Tracer>,
    pub(super) pending: Option<Pending>,
    pub(super) done: Option<(Settings, Arc<Traced>)>,
    /// The settings the preview shown is for.
    shown: Option<Settings>,
    /// Settings whose tracing failed: not tried again by themselves.
    failed: Option<Settings>,
    /// The settings last seen, and since when.
    seen: (Settings, f64),
    /// Threads made, orders given, the next order failing (for the tests).
    #[cfg(test)]
    pub(super) made: (usize, usize, bool),
}

impl TraceWindow {
    /// Orders `goal` for the current settings (from the tracing done if it
    /// is theirs).
    fn order(&mut self, goal: Goal, now: f64, ctx: &egui::Context) {
        let traced = self
            .done
            .as_ref()
            .filter(|d| d.0 == self.settings)
            .map(|d| Arc::clone(&d.1));
        let source = &self.source;
        #[cfg(test)]
        {
            self.made.0 += usize::from(self.tracer.is_none());
            self.made.1 += 1;
        }
        let tracer = self
            .tracer
            .get_or_insert_with(|| Tracer::new(Arc::clone(source), ctx));
        #[cfg(test)]
        let tracer = {
            tracer.fail_next = std::mem::take(&mut self.made.2);
            tracer
        };
        let before = self.pending.take();
        self.pending = Some(tracer.order(self.settings, traced, goal, before.as_ref(), now));
    }

    /// What the thread sent: the tracing kept, the product of the order
    /// under way (an older one's is dropped).
    fn poll(&mut self) -> Option<Result<Option<Product>, ()>> {
        let tracer = self.tracer.as_ref()?;
        let current = self.pending.as_ref().map(|p| (p.id, p.settings));
        loop {
            match tracer.rx.try_recv() {
                Ok(Outcome::Traced(id, t)) => {
                    if let Some((_, s)) = current.filter(|c| c.0 == id) {
                        self.done = Some((s, t));
                    }
                }
                Ok(Outcome::Done(id, out)) => {
                    if current.is_some_and(|c| c.0 == id) {
                        return Some(out);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                // The thread is gone: so is what it did.
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.tracer = None;
                    return current.map(|_| Err(()));
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn source(&self) -> &Arc<RgbaImage> {
        &self.source
    }

    /// The thread's hold on what it shares with the window (gone once it
    /// has ended).
    #[cfg(test)]
    pub(super) fn thread_hold(&self) -> Option<std::sync::Weak<(Mutex<Slot>, Condvar)>> {
        self.tracer.as_ref().map(|t| Arc::downgrade(&t.slot))
    }

    /// The order under way failed: its settings aren't tried again.
    fn failed(&mut self) {
        if let Some(p) = self.pending.take() {
            self.failed = Some(p.settings);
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
            let advanced =
                ui.add(egui::Button::new(format!("{arrow} {}", t!("trc-advanced"))).frame(false));
            ui_kit::tab_button(ui, &advanced);
            if advanced.clicked() {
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
                    anchors = i18n::grouped(t.anchor_count() as u64)
                ),
                _ if self.pending.is_some() => t!("trc-tracing"),
                _ if self.failed == Some(self.settings) => t!("trc-failed"),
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
            && layer.size().0 > 0
            && layer.size().1 > 0;
        if !traceable {
            self.status_cannot(t!("trc-status-no-pixels"));
            return;
        }
        if self.refuse_new_layer_locked() {
            return;
        }
        let Some(doc) = &self.doc else { return };
        let layer = doc.active_layer();
        let settings = Preset::Default.settings();
        let window = TraceWindow {
            preset: Some(Preset::Default),
            settings,
            advanced: false,
            preview: true,
            group: true,
            layer: layer.id,
            name: layer.name.clone(),
            // Shared with the layer, not copied.
            source: layer.shared_image(),
            offset: layer.offset,
            tracer: None,
            pending: None,
            done: None,
            shown: None,
            failed: None,
            seen: (settings, f64::NEG_INFINITY),
            #[cfg(test)]
            made: (0, 0, false),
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
        // The layer went (undo in another way…): the window closes (and
        // its thread stops).
        let present = self
            .doc
            .as_ref()
            .is_some_and(|d| d.active_layer().id == window.layer);
        if !present {
            self.end_layer_preview();
            return;
        }
        // A preview done.
        match window.poll() {
            Some(Ok(Some(Product::Preview(image)))) => {
                let p = window.pending.take().expect("pending");
                if window.preview && p.settings == window.settings {
                    let fp = fingerprint(window.layer, &p.settings);
                    self.show_preview_at(LayerPreview::Filter(fp), image, window.offset, None);
                    window.shown = Some(p.settings);
                }
            }
            Some(Ok(_)) => window.pending = None,
            Some(Err(())) => window.failed(),
            None => {}
        }
        // Settings changed: traced again (the tracing under way stops),
        // once they rest while a slider is dragged.
        if window.seen.0 != window.settings {
            window.seen = (window.settings, now);
            // A preview of other settings is no longer wanted.
            if let Some(p) = window.pending.take_if(|p| p.settings != window.settings) {
                p.job.cancel.store(true, Ordering::Relaxed);
            }
        }
        let shown = window.shown == Some(window.settings);
        let under_way = window
            .pending
            .as_ref()
            .is_some_and(|p| p.settings == window.settings);
        let failed = window.failed == Some(window.settings);
        let dragging = ctx.input(|i| i.pointer.any_down());
        let resting = now - window.seen.1 >= REST;
        if window.preview && !shown && !under_way && !failed {
            if !dragging || resting {
                window.order(Goal::Preview, now, ctx);
            } else {
                let wait = REST - (now - window.seen.1);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.0)));
            }
        }
        if !window.preview {
            if let Some(p) = window.pending.take() {
                p.job.cancel.store(true, Ordering::Relaxed);
            }
            window.shown = None;
            self.end_layer_preview();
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
        window.preview = preview;
        if out.cancel {
            // Dropped, the window's thread stops.
            self.end_layer_preview();
            return;
        }
        if out.ok {
            // The layers made on the window's thread (from the tracing done
            // if it is the settings'), added once they are.
            let Some(doc) = &self.doc else { return };
            let goal = Goal::Layers {
                offset: window.offset,
                limit: doc.traced_limit(),
                free: crate::document::free_memory(),
            };
            window.order(goal, now, ctx);
            self.image_trace.applying = Some(window);
            return;
        }
        self.image_trace.window = Some(window);
    }

    /// The layers being made: their progress (cancellable), then the
    /// layers.
    fn poll_trace_applying(&mut self, ctx: &egui::Context) {
        let Some(a) = &mut self.image_trace.applying else {
            return;
        };
        match a.poll() {
            Some(Ok(Some(Product::Layers(traced, layers)))) => {
                let a = self.image_trace.applying.take().expect("applying");
                self.end_layer_preview();
                self.add_traced(&a, &traced, layers);
            }
            Some(Ok(Some(Product::TooLarge(need)))) => {
                // Back to the window, for other settings.
                let mut a = self.image_trace.applying.take().expect("applying");
                a.pending = None;
                self.image_trace.window = Some(a);
                let memory = i18n::memory(need);
                self.status_cannot(t!("trc-status-low-memory", memory = memory));
            }
            Some(Ok(_)) => {
                self.image_trace.applying = None;
                self.end_layer_preview();
            }
            Some(Err(())) => {
                self.image_trace.applying = None;
                self.end_layer_preview();
                self.task_failed(&t!("trc-title"));
            }
            None => {
                let Some(p) = &a.pending else {
                    self.image_trace.applying = None;
                    return;
                };
                let (fraction, started) = (p.job.fraction(), p.started);
                // The command, as the other jobs say theirs.
                let name = t!("trc-title");
                if filters_ui::cancellable_indicator(
                    ctx,
                    "image_trace_busy",
                    &name,
                    started,
                    Some(fraction),
                ) {
                    // Dropped, the window's thread stops.
                    self.image_trace.applying = None;
                    self.end_layer_preview();
                    self.status
                        .set(t!("retouch-status-cancelled", name = name.as_str()));
                }
            }
        }
    }

    /// The traced colors' layers above the traced one (in a group if
    /// asked), one undo step.
    fn add_traced(&mut self, window: &TraceWindow, traced: &Traced, layers: Vec<TracedLayer>) {
        if layers.is_empty() {
            self.status_cannot(t!("trc-status-nothing"));
            return;
        }
        let named = traced
            .colors
            .iter()
            .map(|c| t!("trc-layer-name", color = hex_color(c.color)))
            .zip(layers)
            .collect();
        let group = window.group.then(|| t!("trc-group-name"));
        let Some(doc) = &mut self.doc else { return };
        doc.add_traced_layers(t!("trc-title"), group, named);
        self.status.set(t!(
            "trc-status-done",
            name = window.name.as_str(),
            colors = traced.colors.len(),
            anchors = i18n::grouped(traced.anchor_count() as u64)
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
