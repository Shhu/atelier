//! Canvas: tool input, drawing of the image and frames, texture uploads.

use super::keys;
use super::*;
use crate::i18n::t;

/// A crop box drawn by a drag of this many screen pixels, at least: a slip
/// of the hand while clicking draws none (a thin banner can be drawn).
pub(super) const CROP_SLIP: f32 = 8.0;

/// What was going to happen when "Crop the image?" was asked.
pub(super) enum CropThen {
    Tool(Tool),
    Tab(usize),
    Run(Action),
    /// Anything else: an open, a drop, a paste, a played action…
    Later(super::Then),
}

impl std::fmt::Debug for CropThen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CropThen::Tool(tool) => write!(f, "Tool({tool:?})"),
            CropThen::Tab(i) => write!(f, "Tab({i})"),
            CropThen::Run(action) => write!(f, "Run({action:?})"),
            CropThen::Later(_) => write!(f, "Later"),
        }
    }
}

impl CropThen {
    /// Carries on with what was asked for.
    fn resume(self, app: &mut AtelierApp) {
        match self {
            CropThen::Tool(tool) => app.set_tool(tool),
            CropThen::Tab(i) => app.switch_tab(i),
            CropThen::Run(action) => app.run(action),
            CropThen::Later(then) => then(app),
        }
    }
}

impl AtelierApp {
    /// Preview of the open dialog (transparent color, image adjustment) on
    /// the active layer (inside the selection), without touching the
    /// document.
    pub(super) fn sync_layer_preview(&mut self) {
        if let Some(dialog) = &self.filters.fade {
            if dialog.preview {
                let preview = LayerPreview::Fade(dialog.fade.clone());
                self.adjust_preview(preview);
            } else {
                self.forget_adjust_preview();
                self.end_layer_preview();
            }
            return;
        }
        let preview = match (self.transparency, &self.adjust) {
            (Some(t), _) if t.preview => LayerPreview::Transparency(t),
            (None, Some(dialog)) if dialog.preview => {
                LayerPreview::Adjust(dialog.adjustment.clone())
            }
            // Preview unchecked: the layer shows its real pixels.
            (Some(_), _) | (None, Some(_)) => {
                self.forget_adjust_preview();
                return self.end_layer_preview();
            }
            (None, None) => return self.forget_adjust_preview(),
        };
        // Computed on another thread (24 MP take tens of milliseconds).
        self.adjust_preview(preview);
    }

    /// Shows `image` (the result of a dialog's processing, see
    /// [`Document::processed_active`]) instead of what the active layer's
    /// target holds: its pixels, or its mask.
    pub(super) fn show_preview(
        &mut self,
        preview: LayerPreview,
        image: image::RgbaImage,
        reduced: render::Reduction,
    ) {
        let Some(doc) = &self.doc else { return };
        let Some(target) = doc.target_layer() else {
            return;
        };
        if image.dimensions() != target.image().dimensions() {
            return;
        }
        let offset = target.offset;
        drop(target);
        self.show_preview_at(preview, image, offset, reduced);
    }

    /// [`Self::show_preview`] of what fills another box than the target's,
    /// at `offset` in the canvas (see [`Document::target_as_painted`]).
    pub(super) fn show_preview_at(
        &mut self,
        preview: LayerPreview,
        image: image::RgbaImage,
        offset: (i64, i64),
        reduced: render::Reduction,
    ) {
        let Some(doc) = &self.doc else { return };
        let shown = ShownPreview {
            // A mask's preview is for its revision.
            rev: doc.target_rev(),
            ..ShownPreview::new(preview, doc.active_layer(), image)
        };
        let shown = if doc.quick_mask().is_some() {
            shown.on_quick_mask(offset)
        } else if doc.mask_targeted() {
            shown.on_mask(offset)
        } else {
            ShownPreview {
                origin: Some(offset),
                reduced,
                ..shown
            }
        };
        let (layer, version, size) = (shown.layer, shown.fingerprint, shown.image.dimensions());
        if shown.mask.is_none() {
            self.seed_reduction(layer, version, offset, size, &shown.reduced);
        }
        self.preview_shown = Some(shown);
    }

    /// End of preview: the layer shows its real pixels again.
    pub(super) fn end_layer_preview(&mut self) {
        self.preview_shown = None;
    }

    pub(super) fn canvas(&mut self, ui: &mut egui::Ui) {
        let whole = ui.available_rect_before_wrap();
        // The full screen modes go without the document tabs.
        let screen = self.workspace.screen;
        let strip_height = match screen {
            workspace::ScreenMode::Standard => TAB_STRIP_HEIGHT,
            _ => 0.0,
        };
        let (strip, area) = whole.split_top_bottom_at_y(whole.top() + strip_height);
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(files::DROP_AREA), area));
        if screen == workspace::ScreenMode::Standard {
            self.document_tabs(ui, strip);
        }
        if screen == workspace::ScreenMode::Full {
            ui.painter_at(area).rect_filled(area, 0.0, Color32::BLACK);
        } else {
            paint_backdrop(&ui.painter_at(area), area);
        }
        let Some(full) = self.full_rect() else {
            self.rulers.forget_area();
            self.welcome(ui, area);
            return;
        };
        let area = self.rulers.layout(area);
        let response = ui.allocate_rect(area, Sense::click_and_drag());
        // Everything below works upright; the view turns at the end.
        let ctx = ui.ctx().clone();
        self.set_view_center(area, ctx.pixels_per_point());
        let turn = self.view_turn;
        let screen_clip = ui.painter_at(area).clip_rect();
        let upright = turn.upright_bounds(area);
        let painter = if upright == area {
            ui.painter_at(area)
        } else {
            Painter::new(ctx.clone(), ui.layer_id(), upright)
        };
        let first_shape = ctx.graphics_mut(|g| g.entry(ui.layer_id()).next_idx());

        if let Some(max_zoom) = self.fit_pending
            && area.width() > 0.0
        {
            // An artboard (double-click on its thumbnail), or the canvas.
            let target = self.artboards.fit_to.take().map_or(full, to_rect);
            let target_size = turn.turned_size(target.size());
            let fit = ((area.width() - 40.0) / target_size.x)
                .min((area.height() - 40.0) / target_size.y);
            let ppp = ui.ctx().pixels_per_point();
            self.zoom = (fit * ppp).clamp(MIN_ZOOM, max_zoom);
            self.pan = (full.center() - target.center()) * self.zoom / ppp;
            self.fit_pending = None;
        }

        let screen_pointer = ctx.input(|i| i.pointer.latest_pos());
        let pointer = screen_pointer.map(|p| turn.to_upright(p));
        // The floating zoom bar covers the canvas: no tool under it.
        let (bar, ..) = zoom_bar_geometry(ui, area);
        // (None in Full Screen.)
        let bar_shown = screen != workspace::ScreenMode::Full;
        // Nor under the indicator of a change computed aside (its Cancel),
        // even on the frames it fades in.
        let hovered = response.hovered()
            && !(bar_shown && screen_pointer.is_some_and(|p| bar.contains(p)))
            && !screen_pointer.is_some_and(|p| self.busy_indicator_at(p));

        // Mouse wheel, like Photoshop: scrolling (Shift: horizontal), zoom with
        // Alt; Ctrl+wheel or pinch zoom too. Centered on the cursor.
        if hovered && let Some(pos) = pointer {
            let (scroll, pinch, alt) =
                ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.alt));
            let wheel_zoom = if alt { scroll.y + scroll.x } else { 0.0 };
            let factor = pinch * (wheel_zoom * WHEEL_ZOOM_RATE).exp();
            if factor != 1.0 {
                self.set_zoom_around(self.zoom * factor, pos, area.center());
            }
            if !alt {
                self.pan += turn.vec_to_upright(scroll);
            }
        }

        // Panning the view: middle click, or Space (or Hand tool) + left
        // click. Decided at the press: Space held during a stroke or a
        // marquee doesn't turn it into a pan (it moves the marquee).
        let space_key = ctx.input(|i| i.key_down(Key::Space))
            && !ctx.egui_wants_keyboard_input()
            && !self.typing_on_canvas();
        // A view tool over a transform or a crop box being prepared.
        self.view_tool_over_ended();
        let over = self.rotate_view.over;
        let space = space_key || self.tool == Tool::Hand || over == Some(Tool::Hand);
        let (press, zoom_keys) = ctx.input(|i| {
            let m = i.modifiers;
            (i.pointer.primary_pressed(), (m.command, m.alt))
        });
        if press {
            self.space_pan = space && hovered;
            // Ctrl+Space + click: the Zoom tool, for a moment; with Alt
            // (Alt+Space or Ctrl+Alt+Space), zooming out.
            if self.space_pan
                && space_key
                && (zoom_keys.0 || zoom_keys.1)
                && let Some(p) = pointer
            {
                self.zoom_step(!zoom_keys.1, p, area.center());
            }
        }
        let panning = response.dragged_by(PointerButton::Middle)
            || (self.space_pan && response.dragged_by(PointerButton::Primary));
        if panning && !(space_key && (zoom_keys.0 || zoom_keys.1)) {
            self.pan += turn.vec_to_upright(response.drag_delta());
        }

        // On the grid of physical pixels: at 100 %, one image pixel is
        // exactly one pixel of the screen, as in Photoshop.
        let ppp = ctx.pixels_per_point();
        let size = full.size() * self.zoom / ppp;
        let corner = area.center() + self.pan - size / 2.0;
        let corner = (corner.to_vec2() * ppp).round().to_pos2() / ppp;
        let canvas_screen = Rect::from_min_size(corner, size);
        let view = View {
            origin: canvas_screen.min,
            zoom: self.zoom / ppp,
        };
        self.last_view = Some(view);

        self.hover_pixel = pointer.filter(|_| hovered).map(|p| {
            let ip = view.to_image(p);
            (ip.x.floor() as i64, ip.y.floor() as i64)
        });

        let (pressed, down, released, shift, alt) = ctx.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.modifiers.shift,
                i.modifiers.alt,
            )
        });
        self.guides = Snap::default();
        self.snap_off = ctx.input(|i| i.modifiers.command);
        // A press that closed a menu doesn't start anything either.
        let mut start = pressed && hovered && !space && !panning && !self.popup_press;
        // The view tool takes the press: what is being prepared stays as it is.
        let over_start = start && over.is_some();
        start &= over.is_none();
        if start {
            let reads = matches!(
                self.tool,
                Tool::Eyedropper | Tool::ColorSampler | Tool::Ruler
            );
            self.canvas_edit_held = !self.tool.only_views() && !reads;
        }
        self.canvas_edit_held &= down;
        // A double click for the tool (closing a lasso, applying a transform
        // or a crop): not while panning, nor with a view tool over the tool.
        let double = hovered
            && !space
            && !panning
            && !self.popup_press
            && over.is_none()
            && ctx.input(|i| i.pointer.button_double_clicked(PointerButton::Primary));

        // "Transparent color" dialog open: the click picks the color.
        if start
            && let (Some(t), Some(p), Some(doc)) = (&mut self.transparency, pointer, &self.doc)
            && t.picking
        {
            let ip = view.to_image(p);
            if let Some([r, g, b, _]) = doc
                .active_layer()
                .pixel_at(ip.x.floor() as i64, ip.y.floor() as i64)
            {
                t.color = Color32::from_rgb(r, g, b);
            }
            start = false;
        }

        // Alt + click (brush, bucket, gradient, eyedropper): pick a color,
        // like Photoshop.
        // A selection still being computed applies before anything else;
        // a Magic Wand click is chained after it instead (see
        // `select_later`), without holding up the interface.
        let ctrl = ctx.input(|i| i.modifiers.command);
        if start && (self.tool != Tool::MagicWand || ctrl) {
            self.wait_select_job();
        }
        // (Ctrl with the Eyedropper: the Move tool for a moment, below.)
        // (Ctrl+Alt: the Move tool for a moment, dragging a copy.)
        let picks = (self.tool == Tool::Eyedropper && !self.snap_off)
            || (alt && !ctrl && matches!(self.tool, Tool::Brush | Tool::Bucket | Tool::Gradient));
        // Shift + click with the Eyedropper: a Color Sampler point.
        if start
            && self.tool == Tool::Eyedropper
            && shift
            && !self.snap_off
            && let Some(p) = pointer
        {
            self.add_sampler(view.to_image(p));
            start = false;
        }
        if start
            && picks
            && let Some(p) = pointer
        {
            let ip = view.to_image(p);
            let to_background = self.tool == Tool::Eyedropper && alt;
            self.pick_color(ip, to_background);
            start = false;
        }

        // Alt + click (Clone Stamp, Healing Brush): the source point.
        if start
            && alt
            && !ctrl
            && self.tool.clones()
            && let Some(p) = pointer
        {
            self.set_clone_source(view.to_image(p));
            start = false;
        }

        let guide_cursor = self.guides_input(ui, view, pointer, hovered, &mut start);

        // Color Range picks colors on the image; Select and Mask and
        // Transform Selection take the pointer from the tools.
        if start && self.select_window_click(view, pointer) {
            start = false;
        }
        let transforming = self.sel.transform.is_some().then_some(start);
        if transforming.is_some() {
            start = false;
        }

        // Pointer used by tools: over the canvas, or button held (dragging off
        // the canvas), up to the release of that drag.
        let drag_end = released && response.drag_stopped_by(PointerButton::Primary);
        let tool_pointer = pointer.filter(|_| hovered || down || drag_end);
        let mut cursor = None;
        // Ctrl with a painting tool, a lasso, the Magic Wand, Object
        // Selection or the Eyedropper, or with a marquee and no selection
        // (with one, the marquee moves its pixels itself): the Move tool for
        // a moment, like Photoshop (with a selection, its pixels; else the
        // selected layers, or with Auto-Select the one under the pointer).
        // The tool sees neither the press nor the drag.
        let paints = matches!(
            self.tool,
            Tool::Brush
                | Tool::Eraser
                | Tool::Dodge
                | Tool::Burn
                | Tool::Sponge
                | Tool::Blur
                | Tool::Sharpen
                | Tool::Smudge
                | Tool::CloneStamp
                | Tool::HealingBrush
                | Tool::SpotHealing
                | Tool::Patch
                | Tool::RedEye
                | Tool::Gradient
                | Tool::Bucket
        );
        // Not while a lasso is being drawn.
        let selects = matches!(
            self.tool,
            Tool::FreeLasso
                | Tool::PolyLasso
                | Tool::Lasso
                | Tool::MagicWand
                | Tool::ObjectSelect
                | Tool::Eyedropper
        ) && self.lasso.is_none()
            && self.sel.free_lasso.is_none();
        let paints_or_selects = paints || selects;
        let marquee = matches!(self.tool, Tool::Select | Tool::Ellipse)
            && self.selection.is_none()
            && self.marquee.is_none();
        let ctrl = self.snap_off;
        let temp_move = ((paints_or_selects || marquee)
            && (self.layer_drag.is_some()
                || (paints_or_selects && self.select_move.is_some())
                || (start && ctrl)))
            // A drag of the quick mask goes on (a marquee's too: the
            // selection it moves doesn't make it a marquee drag).
            || ((paints_or_selects || matches!(self.tool, Tool::Select | Tool::Ellipse))
                && self.xform.quick.dragging());
        if temp_move {
            // Its Ctrl is the Move tool's, not "no snapping".
            self.snap_off = false;
            cursor = self.temporary_move(view, tool_pointer, start, down, shift);
            start = false;
        }
        // Said before the press.
        let temp_move_hover = !temp_move && (paints_or_selects || marquee) && ctrl && !down;
        let down = down && !temp_move;
        // Type and shapes make layers: not in Quick Mask Mode.
        if start && self.quick_mask_refuses_tool() {
            start = false;
        }
        match self.tool {
            Tool::Brush
            | Tool::Eraser
            | Tool::Dodge
            | Tool::Burn
            | Tool::Sponge
            | Tool::Blur
            | Tool::Sharpen
            | Tool::Smudge => {
                if alt && self.tool == Tool::Brush && self.stroke.is_none() {
                    // Temporary eyedropper.
                    cursor = Some(CursorIcon::Crosshair);
                }
                self.brush_input(view, pointer, start, down, released, shift);
            }
            Tool::CloneStamp | Tool::HealingBrush | Tool::SpotHealing => {
                if alt && self.tool.clones() && self.stroke.is_none() {
                    cursor = Some(CursorIcon::Crosshair);
                }
                self.brush_input(view, pointer, start, down, released, shift);
            }
            Tool::Patch => {
                cursor = Some(self.patch_input(view, tool_pointer, start, down, double));
            }
            Tool::RedEye => {
                cursor = Some(CursorIcon::Crosshair);
                if start && let Some(p) = pointer {
                    self.red_eye_click(view.to_image(p));
                }
            }
            Tool::Gradient => {
                cursor = Some(CursorIcon::Crosshair);
                self.gradient_input(view, pointer, start, down, released, shift);
            }
            Tool::Eyedropper => cursor = Some(CursorIcon::Crosshair),
            Tool::ColorSampler => {
                cursor = Some(self.sampler_input(view, tool_pointer, start, down, alt));
            }
            Tool::Ruler => {
                cursor = Some(self.ruler_input(view, tool_pointer, start, down, shift, alt));
            }
            Tool::Artboard => {
                cursor = Some(self.artboard_input(view, tool_pointer, start, down, shift, alt));
            }
            // The hand goes through view panning (like Space).
            Tool::Hand => {}
            Tool::RotateView => {
                cursor = Some(self.rotate_view_input(screen_pointer, start, down, shift));
            }
            Tool::Zoom => {
                cursor = Some(if alt {
                    CursorIcon::ZoomOut
                } else {
                    CursorIcon::ZoomIn
                });
                if start && let Some(p) = pointer {
                    self.zoom_step(!alt, p, area.center());
                }
            }
            Tool::Select | Tool::Ellipse => {
                cursor = Some(self.select_input(view, tool_pointer, start, down, shift, alt));
            }
            Tool::FreeLasso | Tool::PolyLasso => {
                cursor = Some(self.free_lasso_input(view, tool_pointer, start, down, double));
            }
            Tool::MagicWand => {
                cursor = Some(CursorIcon::Crosshair);
                self.wand_input(view, pointer, start);
            }
            Tool::ObjectSelect => {
                cursor = Some(self.object_select_input(view, tool_pointer, hovered, start, down));
            }
            Tool::Lasso => {
                cursor = Some(self.lasso_input(view, tool_pointer, start, double));
            }
            Tool::Bucket => {
                cursor = Some(CursorIcon::Crosshair);
                if start && let Some(p) = pointer {
                    let ip = view.to_image(p);
                    self.bucket_fill(ip);
                }
            }
            Tool::Text => {
                cursor = Some(self.type_input(view, tool_pointer, start, down));
            }
            Tool::Pen(_) | Tool::PathSelect | Tool::DirectSelect | Tool::Shape(_) => {
                cursor = Some(self.vector_input(view, tool_pointer, start, down));
            }
            Tool::Canvas | Tool::Transform => {
                // In Quick Mask Mode, the Move tool moves the mask.
                let quick = (self.tool == Tool::Transform)
                    .then(|| self.quick_mask_tool_input(view, tool_pointer, start, down))
                    .flatten();
                // The Move tool drags an artboard by its name.
                let label = quick.or_else(|| {
                    (self.tool == Tool::Transform)
                        .then(|| self.artboard_label_input(view, tool_pointer, start, down))
                        .flatten()
                });
                // With a selection, the Move tool moves its pixels.
                let label = label.or_else(|| {
                    (self.tool == Tool::Transform)
                        .then(|| self.move_tool_selection(view, tool_pointer, start, down, shift))
                        .flatten()
                });
                cursor = Some(
                    label
                        .or_else(|| {
                            self.handles_input(view, full, tool_pointer, start, down, shift, double)
                        })
                        .unwrap_or(CursorIcon::Default),
                );
                if self.tool == Tool::Transform && over.is_none() {
                    self.commit_artboard_move(drag_end);
                }
            }
        }
        // A selection still being computed: the next click waits for it.
        if self.select_busy() && cursor.is_some() {
            cursor = Some(CursorIcon::Progress);
        }
        if let Some(start) = transforming {
            cursor = Some(self.selection_transform_input(view, tool_pointer, start, down, double));
        }
        match over {
            Some(Tool::RotateView) => {
                cursor = Some(self.rotate_view_input(screen_pointer, over_start, down, shift));
            }
            Some(Tool::Zoom) => {
                cursor = Some(if alt {
                    CursorIcon::ZoomOut
                } else {
                    CursorIcon::ZoomIn
                });
                if over_start && let Some(p) = pointer {
                    self.zoom_step(!alt, p, area.center());
                }
            }
            _ => {}
        }

        if temp_move_hover && self.stroke.is_none() {
            cursor = Some(CursorIcon::Move);
        }
        if guide_cursor.is_some() {
            cursor = guide_cursor;
        }
        // Alt + right drag: the brush's size and hardness.
        if self.brush_size_drag(hovered, screen_pointer, view.zoom) {
            cursor = None;
        } else if self.stroke.is_none() && self.paint_blocked() {
            // A locked or hidden layer: painting is refused before the click.
            cursor = Some(CursorIcon::NotAllowed);
        }

        // Right click: the menu, for the active layer (it doesn't change the
        // layer, like Photoshop). With the Move tool, it lists the layers
        // under the mouse, to pick one (not during a transform or crop:
        // that would apply it).
        if hovered
            && ctx.input(|i| i.pointer.secondary_pressed())
            && let Some(p) = pointer
        {
            let ip = view.to_image(p);
            let pickable = self.tool == Tool::Transform
                && self.layer_drag.is_none()
                && self.drag.is_none()
                && self.transform_rect.is_none()
                && self.canvas_rect.is_none();
            self.menu_layers = self
                .doc
                .as_ref()
                .filter(|_| pickable)
                .map(|d| {
                    d.layers_at(ip.x.floor() as i64, ip.y.floor() as i64)
                        .collect()
                })
                .unwrap_or_default();
        }
        let mut menu_action = None;
        let mut menu_pick = None;
        // Not after Alt+right-drag resized the brush (egui sees a short one
        // as a click).
        let mut menu_response = response.clone();
        if std::mem::take(&mut self.paint.size_drag_ended) {
            use egui::response::Flags;
            menu_response
                .flags
                .remove(Flags::CLICKED | Flags::LONG_TOUCHED);
        }
        menu_response.context_menu(|ui| {
            if self.transform_context_menu(ui, &mut menu_action) {
                return;
            }
            self.path_edit_context_menu(ui, &mut menu_action);
            let Some(doc) = &self.doc else { return };
            if self.menu_layers.is_empty() {
                ui.weak(doc.active_layer().name.as_str());
            }
            for &i in self.menu_layers.iter().filter(|&&i| i < doc.layers.len()) {
                if ui
                    .selectable_label(i == doc.active, doc.layers[i].name.as_str())
                    .clicked()
                {
                    menu_pick = Some(i);
                    ui.close();
                }
            }
            ui.separator();
            if self.selection.is_some() {
                for (label, act) in [
                    (
                        format!("{} {}", icon::COPY_SIMPLE, t!("menu-layer-via-copy")),
                        Action::LayerFromSelection,
                    ),
                    (
                        format!("{} {}", icon::SCISSORS, t!("input6-menu-layer-via-cut")),
                        Action::LayerViaCut,
                    ),
                    (
                        format!("{} {}", icon::SELECTION_SLASH, t!("menu-select-deselect")),
                        Action::Deselect,
                    ),
                    (
                        format!("{} {}", icon::SELECTION_INVERSE, t!("menu-select-inverse")),
                        Action::InvertSelection,
                    ),
                ] {
                    if ui.button(label).clicked() {
                        menu_action = Some(act);
                    }
                }
                ui.separator();
            }
            if self.selection.as_ref().is_some_and(|s| !s.inverted)
                && ui
                    .button(format!(
                        "{} {}",
                        icon::CROP,
                        t!("canvas-menu-crop-to-selection")
                    ))
                    .clicked()
            {
                menu_action = Some(Action::CropToSelection);
            }
            for (label, act) in [
                (
                    format!("{} {}", icon::SCISSORS, t!("canvas-menu-crop-to-element")),
                    Action::CropToElement,
                ),
                (
                    format!(
                        "{} {}",
                        icon::FRAME_CORNERS,
                        t!("canvas-menu-crop-to-content")
                    ),
                    Action::CropToContent,
                ),
            ] {
                if ui.button(label).clicked() {
                    menu_action = Some(act);
                }
            }
            ui.separator();
            for (label, act) in [
                (
                    format!("{} {}", icon::CROSSHAIR, t!("canvas-menu-center")),
                    Action::CenterElement,
                ),
                (
                    format!(
                        "{} {}",
                        icon::ARROW_LINE_UP,
                        t!("canvas-menu-bring-to-front")
                    ),
                    Action::BringToFront,
                ),
                (
                    format!(
                        "{} {}",
                        icon::ARROW_LINE_DOWN,
                        t!("canvas-menu-send-to-back")
                    ),
                    Action::SendToBack,
                ),
                (
                    format!("{} {}", icon::COPY, t!("canvas-menu-duplicate")),
                    Action::Duplicate,
                ),
                (
                    format!("{} {}", icon::TRASH, t!("canvas-menu-delete-layer")),
                    Action::Delete,
                ),
                (
                    if self.doc.as_ref().is_some_and(|d| {
                        let l = d.active_layer();
                        l.locked || l.locks.any()
                    }) {
                        format!("{} {}", icon::LOCK_SIMPLE_OPEN, t!("canvas-menu-unlock"))
                    } else {
                        format!("{} {}", icon::LOCK_SIMPLE, t!("canvas-menu-lock"))
                    },
                    Action::ToggleLock,
                ),
            ] {
                if ui.button(label).clicked() {
                    menu_action = Some(act);
                }
            }
            if ui
                .button(format!(
                    "{} {}",
                    icon::DROP_HALF,
                    t!("canvas-menu-make-transparent")
                ))
                .clicked()
            {
                menu_action = Some(Action::MakeTransparent);
            }
            if ui
                .button(format!(
                    "{} {}",
                    icon::USER_FOCUS,
                    t!("canvas-menu-remove-background")
                ))
                .clicked()
            {
                menu_action = Some(Action::RemoveBackground);
            }
            if ui
                .button(format!(
                    "{} {}",
                    icon::SELECTION_FOREGROUND,
                    t!("canvas-menu-select-subject")
                ))
                .clicked()
            {
                menu_action = Some(Action::SelectSubject);
            }
            ui.menu_button(
                format!(
                    "{} {}",
                    icon::SLIDERS_HORIZONTAL,
                    t!("canvas-menu-adjustments")
                ),
                |ui| {
                    for a in &ADJUSTMENTS {
                        if ui.button(format!("{} {}", a.icon, a.label())).clicked() {
                            menu_action = Some(Action::Adjust(a.kind));
                        }
                    }
                },
            );
        });
        if let Some(i) = menu_pick {
            if let Some(id) = self.doc.as_ref().map(|d| d.layers[i].id) {
                self.layer_set = vec![id];
            }
            self.select_layer(i);
        }
        if let Some(act) = menu_action {
            self.run(act);
        }

        self.sync_layer_preview();
        self.draw_canvas(&ctx, &painter, upright, view, full);
        if self.split_open
            && let Some(boxes) = self.split_boxes()
        {
            draw_split_preview(&painter, view, boxes);
        }
        self.draw_select_overlay(&painter, view, area);
        if self.selection_outline_shown() {
            self.draw_selection(&painter, view);
        }
        self.draw_selection_transform(&painter, view);
        self.draw_object_preview(&painter, view);
        self.draw_marquee_preview(&painter, view);
        self.draw_lasso(&painter, view);
        self.draw_gradient_line(&painter, view);
        self.draw_artboard_overlay(&painter, view);
        self.draw_vector_overlay(&painter, view, pointer.filter(|_| hovered));
        self.draw_retouch_overlay(&painter, view, pointer.filter(|_| hovered));
        self.draw_guides(&painter, view, full);
        let guide = UiStroke::new(1.0, ui_kit::color::GUIDE);
        if let Some(x) = self.guides.guide_x {
            painter.vline(view.to_screen(pos2(x, 0.0)).x, upright.y_range(), guide);
        }
        if let Some(y) = self.guides.guide_y {
            painter.hline(upright.x_range(), view.to_screen(pos2(0.0, y)).y, guide);
        }
        self.draw_type_overlay(&painter, view);
        self.draw_measures(&painter, view);
        turn.apply(&ctx, ui.layer_id(), first_shape, screen_clip, upright);
        self.draw_view_compass(&ui.painter_at(area));

        if bar_shown {
            self.zoom_bar(ui, area);
        }
        self.draw_full_screen_notice(&ctx, &ui.painter_at(area), area);
        self.draw_rulers(ui.painter(), view);

        // Cursor.
        // A tool's drag in progress keeps its cursor while Space is held.
        let space = space && (self.space_pan || !down);
        if hovered && let Some(pos) = pointer {
            if space && space_key && (zoom_keys.0 || zoom_keys.1) {
                ctx.set_cursor_icon(if zoom_keys.1 {
                    CursorIcon::ZoomOut
                } else {
                    CursorIcon::ZoomIn
                });
            } else if space || panning {
                ctx.set_cursor_icon(if panning {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                });
            } else if self.paints_on_locked_layer() {
                // Said before the click, like the refusal after it.
                ctx.set_cursor_icon(CursorIcon::NotAllowed);
            } else if let Some(icon) = cursor {
                ctx.set_cursor_icon(turn.cursor(icon));
            } else {
                let first = ctx.graphics_mut(|g| g.entry(ui.layer_id()).next_idx());
                ctx.set_cursor_icon(if self.draw_brush_cursor(&painter, pos, view) {
                    CursorIcon::None
                } else {
                    CursorIcon::Crosshair
                });
                turn.apply(&ctx, ui.layer_id(), first, screen_clip, upright);
            }
        }

        self.rotate_spring_release(&ctx);
        if self.stroke.is_some()
            || self.drag.is_some()
            || self.layer_drag.is_some()
            || self.rotate_drag.is_some()
            || self.artboards.dragging()
        {
            ctx.request_repaint();
        }
    }

    pub(super) fn draw_canvas(
        &mut self,
        ctx: &egui::Context,
        painter: &Painter,
        area: Rect,
        view: View,
        full: Rect,
    ) {
        let full_uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));

        // Element being transformed: its source region and its planned place.
        let transform = if self.tool == Tool::Transform && !self.transform_locked() {
            self.transform_source()
                .map(|src| (src, self.transform_rect.unwrap_or(src)))
        } else {
            None
        };
        let angle = self.transform_angle;

        // Frame of the final image as it will be after applying.
        let frame = match (self.tool, transform) {
            (Tool::Canvas, _) => self.crop_view_frame(full),
            (Tool::Transform, Some((_, t))) if self.fit_canvas && !self.in_quick_mask() => {
                self.transform_reach().unwrap_or_else(|| {
                    let (w, h) = rotated_size(t.width(), t.height(), angle);
                    Rect::from_center_size(t.center(), vec2(w, h))
                })
            }
            _ => full,
        };
        // With artboards, the view is a pasteboard: what lies around the
        // boards shows too (except while a crop is prepared).
        let boards = if self.tool == Tool::Canvas {
            Vec::new()
        } else {
            self.board_backdrops()
        };
        let frame = if boards.is_empty() {
            frame
        } else {
            Rect::from_min_max(view.to_image(area.min), view.to_image(area.max))
        };
        let frame_screen = view.rect_to_screen(frame);
        let inside = painter.with_clip_rect(frame_screen.intersect(area));
        // Drop shadow and faint outline of the document (of each artboard),
        // and the checkerboard where it is transparent.
        let sheets = if boards.is_empty() {
            vec![(frame, true)]
        } else {
            boards
        };
        for (sheet, transparent) in sheets {
            let sheet = view.rect_to_screen(sheet);
            painter.add(
                egui::epaint::Shadow {
                    offset: [0, 18],
                    blur: 50,
                    spread: 0,
                    color: Color32::from_black_alpha(140),
                }
                .as_shape(sheet, 0.0),
            );
            painter.rect_stroke(
                sheet,
                0.0,
                UiStroke::new(1.0, Color32::from_white_alpha(15)),
                StrokeKind::Outside,
            );
            if transparent {
                draw_checker(painter, sheet);
            }
        }

        let Some(doc) = &self.doc else { return };
        let active = doc.active;
        // The transformed element is drawn separately, at its planned place.
        let previewing = transform.is_some()
            && (self.transform_rect.is_some() || self.drag.is_some() || self.rotate_drag.is_some());
        // In its place in the stack, as the transform will put it.
        let visible = Rect::from_min_max(view.to_image(area.min), view.to_image(area.max))
            .intersect(frame)
            .expand(2.0);
        let previewed = transform.filter(|_| previewing).map(|(src, _)| src);
        let placed = self.transform_preview(ctx, previewed, visible);
        self.draw_document(ctx, &inside, view, to_pixel_rect(frame), placed);

        // What overflows the frame is hidden, except for the element being
        // manipulated: it is shown semi-transparent so it isn't lost.
        let dragged = self.layer_drag.as_ref().map(|d| d.layers[0].0);
        let grabbed = dragged.or_else(|| {
            let lifted =
                !self.in_quick_mask() && !self.doc.as_ref().is_some_and(Document::transforms_mask);
            (transform.is_some() && lifted && (self.drag.is_some() || self.rotate_drag.is_some()))
                .then_some(active)
        });
        let Some(i) = grabbed else {
            return self.draw_frames(painter, view, transform, frame, full);
        };
        // Out of its artboard, or of the frame.
        let hole = self.ghost_hole(i, view).unwrap_or(frame_screen);
        let Some((gpu, rect)) = self.lifted(ctx, i) else {
            return self.draw_frames(painter, view, transform, frame, full);
        };
        // Moved, scaled and turned with the element being transformed.
        let (place, pivot, layer_angle) = match transform {
            Some((src, t)) if previewing => {
                let scale = t.size() / src.size();
                let map = |p: Pos2| t.min + (p - src.min) * scale;
                let place = Rect::from_min_max(map(rect.min), map(rect.max));
                (place, view.to_screen(t.center()), angle)
            }
            _ => (rect, view.to_screen(rect.center()), 0.0),
        };
        let dest = view.rect_to_screen(place);
        let ghost = Color32::from_white_alpha((255.0 * GHOST_ALPHA) as u8);
        for clip in outside(area, hole) {
            if clip.is_positive() {
                let clipped = painter.with_clip_rect(clip);
                gpu.paint(&clipped, dest, full_uv, ghost, layer_angle, pivot);
            }
        }
        self.draw_frames(painter, view, transform, frame, full);
    }

    /// Frame of the crop or of the transform being prepared.
    fn draw_frames(
        &self,
        painter: &Painter,
        view: View,
        transform: Option<(Rect, Rect)>,
        frame: Rect,
        full: Rect,
    ) {
        let angle = self.transform_angle;
        match (self.tool, transform) {
            (Tool::Canvas, _) => {
                self.draw_crop(painter, view, frame, full);
            }
            (Tool::Transform, Some((_, t))) if self.move_controls() => {
                if let Some(frame) = self.selection_frame() {
                    // The selected pixels' box: a handle lifts them.
                    let dims = (frame.width() as u32, frame.height() as u32);
                    draw_frame(painter, view.rect_to_screen(frame), 0.0, false, dims);
                } else if !self.draw_transform_frame(painter, view) {
                    // As applied: the frame's edges rounded to pixels.
                    let shown = round_rect(t);
                    let dims = (shown.width() as u32, shown.height() as u32);
                    let turns = self.transform_turns();
                    draw_frame(painter, view.rect_to_screen(t), angle, turns, dims);
                }
                self.draw_reference_point(painter, view);
            }
            _ => {}
        }
    }

    /// Handles the handles of the canvas and move/resize tools.
    /// Returns the cursor to show. `double`: a double click for the tool.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handles_input(
        &mut self,
        mut view: View,
        full: Rect,
        pointer: Option<Pos2>,
        start: bool,
        down: bool,
        shift: bool,
        double: bool,
    ) -> Option<CursorIcon> {
        let is_canvas = self.tool == Tool::Canvas;
        if self.layer_drag.is_some() {
            return self.drag_layer_input(view, pointer, start, down, false);
        }
        // Distorted frames, warps, modifier drags, modes, reference point.
        if !is_canvas
            && let Some(cursor) = self.transform_input(view, pointer, start, down, shift, double)
        {
            return Some(cursor);
        }
        let alt = self.ctx.input(|i| i.modifiers.alt);
        let mut rect = if is_canvas {
            self.canvas_rect.unwrap_or(full)
        } else {
            self.transform_rect
                .or(self.transform_source())
                .unwrap_or(full)
        };
        // Handles are hit-tested in the element's unrotated frame.
        let angle = if is_canvas {
            self.crop.angle
        } else {
            self.transform_angle
        };
        let rect_screen = view.rect_to_screen(rect);
        let local = |p: Pos2| rotate_around(p, rect_screen.center(), -angle);
        let locked = !is_canvas && self.transform_locked();
        let mut hover = pointer
            .filter(|_| !locked)
            .and_then(|p| hit_test(rect_screen, local(p)));
        let pending = self.transform_rect.is_some() || self.transform_angle != 0.0;
        // Without Show Transform Controls, the Move tool has no handles
        // until Free Transform (Ctrl+T): a drag anywhere moves.
        let controls = self.move_controls();
        if !is_canvas && !controls {
            hover = hover.map(|_| Handle::Move);
        }
        let on_rotate_handle = !is_canvas
            && controls
            && !locked
            && self.drag.is_none()
            && pointer.is_some_and(|p| {
                local(p).distance(rotate_handle_pos(rect_screen)) <= handles::GRAB_RADIUS
            });
        // Free Transform: outside its frame, a drag turns it, like Photoshop
        // (never picks another layer, which would apply it).
        let outside = !is_canvas
            && !locked
            && pending
            && (self.free_transform || self.transform_angle != 0.0)
            && hover.is_none()
            && self.drag.is_none();
        // The Crop tool: outside the box (or the canvas, before one is
        // drawn), a drag turns it.
        let crop_turn = is_canvas
            && hover.is_none()
            && self.drag.is_none()
            && self.crop_draw.is_none()
            && (self.rotate_drag.is_some()
                || self.crop_box_drawn(full)
                || pointer.is_some_and(|p| !full.contains(view.to_image(p))));
        let on_rotate_handle = on_rotate_handle || outside || crop_turn;
        if on_rotate_handle {
            hover = None;
        }
        // The Crop tool: its frame's edges and corners are dragged, the
        // frame itself from inside once drawn; a drag elsewhere draws a new
        // one (never moves a layer).
        if is_canvas {
            let drawn = self.crop_box_drawn(full);
            if self.crop.straighten && self.drag.is_none() && self.rotate_drag.is_none() {
                return Some(self.crop_straighten_input(view, full, pointer, start, down));
            }
            if hover == Some(Handle::Move) && !drawn {
                hover = None;
            }
            // A double click inside the box applies it, like Enter.
            if double && drawn && hover == Some(Handle::Move) {
                self.drag = None;
                self.apply_crop_box();
                return Some(CursorIcon::Default);
            }
            if self.crop_draw.is_some()
                || (hover.is_none()
                    && self.drag.is_none()
                    && !on_rotate_handle
                    && self.rotate_drag.is_none())
            {
                return Some(self.crop_box_input(view, pointer, start, down, shift));
            }
        }

        // Move tool with Auto-Select (Ctrl inverts it): a click on another
        // element selects its layer, except inside the frame of a pending
        // transform (its pixels aren't there yet). Without, a drag anywhere
        // moves the selected layers.
        let auto_select = self.auto_select != self.ctx.input(|i| i.modifiers.command);
        let mut picked = None;
        if !is_canvas
            && auto_select
            && !on_rotate_handle
            && hover.is_none_or(|h| h == Handle::Move && !pending)
            && self.drag.is_none()
            && self.rotate_drag.is_none()
            && let Some(p) = pointer
        {
            let ip = view.to_image(p);
            let doc = self.doc.as_ref();
            picked = doc
                .and_then(|d| d.pick_layer(ip.x.floor() as i64, ip.y.floor() as i64))
                .filter(|&i| doc.is_some_and(|d| d.active != i));
            if picked.is_some() {
                hover = Some(Handle::Move);
            }
        }
        if !is_canvas && !auto_select && !locked && !on_rotate_handle && hover.is_none() {
            hover = Some(Handle::Move);
        }
        // A locked or hidden layer doesn't move: said at the press, like
        // the arrows.
        let hidden = !is_canvas
            && !pending
            && !self.in_quick_mask()
            && self.doc.as_ref().is_some_and(|d| !d.shown(d.active));
        if (locked || hidden) && picked.is_none() && self.drag.is_none() && pointer.is_some() {
            if start && !self.refuse_position_locked() {
                self.refuse_hidden_layer();
            }
            return Some(CursorIcon::NotAllowed);
        }

        if start && let Some(p) = pointer {
            if on_rotate_handle {
                self.rotate_drag = Some((pointer_angle(p, rect_screen.center()), angle));
                if is_canvas {
                    self.crop_turn_starts(rect);
                } else {
                    self.free_transform = true;
                }
            } else if let Some(doc) = &self.doc {
                let mut angle = angle;
                let target = picked.unwrap_or(doc.active);
                let before = doc.layers[target].offset;
                if let Some(i) = picked {
                    self.select_layer(i);
                    angle = self.transform_angle;
                    if let Some(src) = self.transform_source() {
                        rect = src;
                    }
                }
                // Alt: the move drags a copy (made when it starts to move),
                // like Photoshop; a move still pending is applied first.
                let copy = !is_canvas && alt && !self.free_transform && hover == Some(Handle::Move);
                if copy && pending {
                    self.commit_pending();
                    angle = self.transform_angle;
                    if let Some(src) = self.transform_source() {
                        rect = src;
                    }
                }
                // A plain move (not in Free Transform) is applied on release,
                // as a step; several layers selected move together.
                let still_pending = self.transform_rect.is_some() || self.transform_angle != 0.0;
                let group = !is_canvas
                    && hover == Some(Handle::Move)
                    && !self.free_transform
                    && (!still_pending || self.selected_indices().len() > 1);
                if group {
                    self.commit_pending();
                }
                // Applying a transform with "Fit canvas" moves the canvas
                // origin (the content stays put on screen): the view follows.
                if let Some(doc) = &self.doc {
                    let after = doc.layers[target].offset;
                    let shift = vec2((before.0 - after.0) as f32, (before.1 - after.1) as f32);
                    view.origin += shift * view.zoom;
                }
                if group {
                    let target = self.doc.as_ref().map_or(target, |d| d.active);
                    self.start_layer_drag(target, view.to_image(p), true);
                    if let Some(d) = &mut self.layer_drag {
                        d.copy = copy;
                    }
                    return Some(CursorIcon::Grabbing);
                }
                if is_canvas {
                    rect = self.crop_start_rect(rect);
                }
                let ip = rotate_around(view.to_image(p), rect.center(), -angle);
                self.drag = hover.map(|h| RectDrag::new(h, rect, ip));
                if !is_canvas && hover.is_some_and(|h| h != Handle::Move) {
                    self.free_transform = true;
                }
                if !is_canvas && hover == Some(Handle::Move) {
                    self.snap_targets = self
                        .doc
                        .as_ref()
                        .map(|d| snap_targets(d, &[d.active], &self.rulers.settings));
                }
                // The crop box snaps moved or resized, as when drawn.
                if is_canvas && hover.is_some() {
                    self.snap_targets = self
                        .doc
                        .as_ref()
                        .map(|d| snap_targets(d, &[], &self.rulers.settings));
                }
            }
        }

        if !down {
            self.drag = None;
            self.rotate_drag = None;
            self.snap_targets = None;
        } else if let (Some((pointer_start, angle_start)), Some(p)) = (self.rotate_drag, pointer) {
            let mut a = angle_start + pointer_angle(p, rect_screen.center()) - pointer_start;
            if shift {
                a = (a / ROTATE_SNAP).round() * ROTATE_SNAP;
            }
            let a = normalize_angle(a);
            // Turned, the element must still fit in a layer.
            if is_canvas {
                self.crop_turn_to(a, full);
            } else if fits_max_dimension(rect.size(), a) {
                self.transform_angle = a;
                self.transform_rect = Some(rect);
            }
        } else if let (Some(drag), Some(p)) = (self.drag, pointer) {
            // Pointer brought back into the starting element's unrotated frame.
            let mut ip = rotate_around(view.to_image(p), drag.start_center(), -angle);
            // Move: proportions kept by default, Shift inverts. Canvas: free, Shift constrains.
            let keep_ratio = if is_canvas {
                shift || self.crop_ratio().is_some()
            } else {
                self.keep_ratio != shift
            };
            // Shift during a move: horizontally or vertically (snapping too).
            let mut axes = Vec2::splat(1.0);
            if drag.handle == Handle::Move && shift {
                axes = drag.free_axes(ip);
                ip = drag.constrain_axis(ip);
            }
            let local_rect = if alt {
                drag.update_from_center(ip, keep_ratio)
            } else {
                drag.update(ip, keep_ratio)
            };
            // The center moves in the rotated frame: bring it back to the screen so
            // the opposite edge or corner stays fixed.
            let center = rotate_around(local_rect.center(), drag.start_center(), angle);
            rect = Rect::from_center_size(center, local_rect.size());
            if drag.handle == Handle::Move {
                // Snap the bounding box (the element may be rotated).
                let (w, h) = rotated_size(rect.width(), rect.height(), angle);
                let bbox = Rect::from_center_size(rect.center(), vec2(w, h));
                rect = rect.translate(self.snap_offset(bbox, axes));
            } else if is_canvas && !keep_ratio && !alt && angle == 0.0 {
                // The edges dragged snap.
                let h = drag.handle;
                let x = match h {
                    Handle::E | Handle::NE | Handle::SE => Some(rect.max.x),
                    Handle::W | Handle::NW | Handle::SW => Some(rect.min.x),
                    _ => None,
                };
                let y = match h {
                    Handle::S | Handle::SE | Handle::SW => Some(rect.max.y),
                    Handle::N | Handle::NE | Handle::NW => Some(rect.min.y),
                    _ => None,
                };
                let at = pos2(x.unwrap_or(rect.center().x), y.unwrap_or(rect.center().y));
                let axes = vec2(f32::from(x.is_some() as u8), f32::from(y.is_some() as u8));
                let d = self.snap_offset(Rect::from_min_max(at, at), axes);
                match h {
                    Handle::E | Handle::NE | Handle::SE => rect.max.x += d.x,
                    Handle::W | Handle::NW | Handle::SW => rect.min.x += d.x,
                    _ => {}
                }
                match h {
                    Handle::S | Handle::SE | Handle::SW => rect.max.y += d.y,
                    Handle::N | Handle::NE | Handle::NW => rect.min.y += d.y,
                    _ => {}
                }
            }
            // The canvas, or the element, must fit in a layer.
            if is_canvas {
                rect = round_rect(rect);
                if rect.width() >= 1.0
                    && rect.height() >= 1.0
                    && fits_max_dimension(rect.size(), 0.0)
                {
                    self.canvas_rect = Some(rect);
                }
            } else if fits_max_dimension(rect.size(), angle) {
                self.transform_rect = Some(rect);
            }
        }

        if self.rotate_drag.is_some() {
            return Some(CursorIcon::Grabbing);
        }
        if on_rotate_handle {
            return Some(CursorIcon::Grab);
        }
        self.drag
            .map(|d| d.handle)
            .or(hover)
            .map(|h| h.cursor(angle))
    }

    /// Crop tool, a drag outside its frame's handles: a new crop box from
    /// the press (Shift: a square).
    fn crop_box_input(
        &mut self,
        view: View,
        pointer: Option<Pos2>,
        start: bool,
        down: bool,
        shift: bool,
    ) -> CursorIcon {
        if start && let Some(p) = pointer {
            self.crop_draw = Some(view.to_image(p));
            // The corner drawn snaps to the canvas edges, guides, layers.
            self.snap_targets = self
                .doc
                .as_ref()
                .map(|d| snap_targets(d, &[], &self.rulers.settings));
        }
        if let (Some(from), Some(p), true) = (self.crop_draw, pointer, down) {
            let mut d = view.to_image(p) - from;
            if let Some(ratio) = self.crop_ratio() {
                let w = d.x.abs().max(d.y.abs() * ratio);
                d = vec2(w.copysign(d.x), (w / ratio).copysign(d.y));
            } else if shift {
                let side = d.x.abs().max(d.y.abs());
                d = vec2(side.copysign(d.x), side.copysign(d.y));
            } else {
                let corner = from + d;
                d += self.snap_offset(Rect::from_min_max(corner, corner), Vec2::splat(1.0));
            }
            // Alt: from the center, like Photoshop.
            let alt = self.ctx.input(|i| i.modifiers.alt);
            let r = if alt {
                Rect::from_two_pos(from - d, from + d)
            } else {
                Rect::from_two_pos(from, from + d)
            };
            let r = round_rect(r);
            // A click, or a slip of the hand, draws nothing.
            if d.length() * view.zoom >= CROP_SLIP
                && r.width() >= 1.0
                && r.height() >= 1.0
                && fits_max_dimension(r.size(), 0.0)
            {
                self.canvas_rect = Some(r);
            }
        }
        if !down {
            self.crop_draw = None;
            self.snap_targets = None;
        }
        CursorIcon::Crosshair
    }

    /// Before `then` (another tool, tab, a save…) with a crop box drawn:
    /// "Crop the image?" is asked, like Photoshop, and `then` waits for
    /// the answer. Returns whether it asks.
    pub(super) fn crop_asks(&mut self, then: CropThen) -> bool {
        if !self.crop_box_pending() {
            return false;
        }
        // Asked already (several files dropped at once): this one follows.
        self.crop_confirm = Some(match self.crop_confirm.take() {
            Some(first) => CropThen::Later(Box::new(move |app| {
                first.resume(app);
                then.resume(app);
            })),
            None => then,
        });
        true
    }

    /// [`Self::crop_asks`] for anything else than a tool, tab or action:
    /// `then` runs once answered. Returns whether it asks.
    pub(super) fn crop_first(&mut self, then: impl FnOnce(&mut Self) + 'static) -> bool {
        self.crop_box_pending() && self.crop_asks(CropThen::Later(Box::new(then)))
    }

    /// "Crop the image?": Crop, Don't Crop (the box goes), or Cancel (it
    /// stays, and so does the tool).
    pub(super) fn crop_confirm_window(&mut self, ctx: &egui::Context) {
        if self.crop_confirm.is_none() {
            return;
        }
        if !self.crop_box_pending() {
            self.crop_confirm = None;
            return;
        }
        let center = ctx.content_rect().center();
        let out = super::dialogs::floating_dialog(
            ctx,
            super::dialogs::DialogSpec {
                pivot: egui::Align2::CENTER_CENTER,
                width: 360.0,
                ok: t!("tools5-crop-confirm-crop"),
                other: Some(t!("tools5-crop-confirm-dont")),
                first_field: false,
                ..super::dialogs::DialogSpec::new(
                    "crop_confirm",
                    t!("tools5-crop-confirm-title"),
                    center,
                )
            },
            |ui| {
                ui.label(t!("tools5-crop-confirm-text"));
            },
        );
        if out.ok || out.other {
            self.crop_answered(out.ok);
        } else if out.cancel {
            self.crop_confirm = None;
        }
    }

    /// "Crop the image?" answered Crop (`crop`) or Don't Crop: what was
    /// asked for goes on.
    pub(super) fn crop_answered(&mut self, crop: bool) {
        let Some(then) = self.crop_confirm.take() else {
            return;
        };
        if crop {
            self.apply_crop_box();
        }
        self.reset_pending();
        // Computed aside: once it lands.
        self.after_transform(move |app| then.resume(app));
    }

    /// Whether the Move tool shows the frame and handles of what it moves:
    /// with Show Transform Controls, or once transforming.
    pub(super) fn move_controls(&self) -> bool {
        !self.transform_frozen()
            && (self.show_transform_controls
                || self.free_transform
                || self.transform_rect.is_some()
                || self.transform_angle != 0.0
                || self.drag.is_some()
                || self.rotate_drag.is_some())
    }

    /// Offset that aligns `bbox` with the nearest target (and remembers
    /// the guides to draw), on the free `axes` (1: free, 0: locked by
    /// Shift). Zero if Ctrl is held or nothing is close enough.
    pub(super) fn snap_offset(&mut self, bbox: Rect, axes: Vec2) -> Vec2 {
        let Some(targets) = self.snap_targets.as_ref().filter(|_| !self.snap_off) else {
            return Vec2::ZERO;
        };
        let mut guides = snap(bbox, targets, SNAP_DISTANCE / self.screen_zoom());
        if axes.x == 0.0 {
            guides.guide_x = None;
        }
        if axes.y == 0.0 {
            guides.guide_y = None;
        }
        guides.offset = guides.offset * axes;
        self.guides = guides;
        guides.offset
    }

    /// Drag an element to move it as is (without resampling).
    /// Returns the cursor to show.
    pub(super) fn drag_layer_input(
        &mut self,
        view: View,
        pointer: Option<Pos2>,
        start: bool,
        down: bool,
        text_only: bool,
    ) -> Option<CursorIcon> {
        if self.layer_drag.is_some() {
            return Some(self.move_layers(view, pointer, down));
        }
        // In Quick Mask Mode, the mask moves (Ctrl with the Type tool).
        if self.in_quick_mask() {
            return Some(self.quick_mask_move_input(view, pointer, start, down));
        }
        let ip = view.to_image(pointer?);
        let (px, py) = (ip.x.floor() as i64, ip.y.floor() as i64);
        let target = if text_only {
            // Topmost text layer whose box contains the point.
            let doc = self.doc.as_ref()?;
            (0..doc.layers.len()).rev().find(|&i| {
                let l = &doc.layers[i];
                l.visible && !doc.content_locked(i) && l.text.is_some() && to_rect(l.rect()).contains(ip)
            })?
        } else {
            // Visible pixel of an element, or else the active element's
            // box (to grab a text between its letters).
            let in_active =
                !self.active_locked() && self.transform_source().is_some_and(|r| r.contains(ip));
            let doc = self.doc.as_ref()?;
            doc.pick_layer(px, py).or(in_active.then_some(doc.active))?
        };
        if start {
            if !self.doc.as_ref()?.can_move(target) {
                self.layer_set.clear();
                self.select_layer(target);
                self.refuse_position_locked();
                return Some(CursorIcon::NotAllowed);
            }
            self.start_layer_drag(target, ip, !text_only);
        }
        Some(CursorIcon::Move)
    }

    /// Ctrl held with a painting tool: the Move tool's drag of the selected
    /// layers, or with Auto-Select of the one under the pointer. Returns the
    /// cursor.
    pub(super) fn temporary_move(
        &mut self,
        view: View,
        pointer: Option<Pos2>,
        start: bool,
        down: bool,
        shift: bool,
    ) -> Option<CursorIcon> {
        if self.layer_drag.is_some() {
            return Some(self.move_layers(view, pointer, down));
        }
        // In Quick Mask Mode, the mask (as with the Move tool).
        if self.in_quick_mask() {
            return Some(self.quick_mask_move_input(view, pointer, start, down));
        }
        // With a selection, its pixels, as with the Move tool.
        if (self.select_move.is_some() || (start && self.selection.is_some()))
            && let Some(cursor) = self.move_tool_selection(view, pointer, start, down, shift)
        {
            return Some(cursor);
        }
        let ip = view.to_image(pointer?);
        let doc = self.doc.as_ref()?;
        let target = if self.auto_select {
            doc.pick_layer(ip.x.floor() as i64, ip.y.floor() as i64)?
        } else {
            doc.active
        };
        if start {
            if target != doc.active {
                self.layer_set.clear();
                self.select_layer(target);
            }
            if self.refuse_position_locked() {
                return Some(CursorIcon::NotAllowed);
            }
            self.start_layer_drag(target, ip, true);
            // Ctrl+Alt: a copy is dragged, as Alt with the Move tool.
            let alt = self.ctx.input(|i| i.modifiers.alt);
            if let Some(d) = &mut self.layer_drag {
                d.copy = alt;
            }
        }
        Some(CursorIcon::Move)
    }

    /// Starts moving layer `target` from the point `ip`; with `group`, the
    /// other selected layers follow if it is one of them.
    fn start_layer_drag(&mut self, target: usize, ip: Pos2, group: bool) {
        let Some(doc) = &mut self.doc else { return };
        doc.active = target;
        let mut moved = vec![target];
        if group {
            let others = self.selected_indices().into_iter().filter(|&i| i != target);
            let doc = self.doc.as_ref().expect("checked above");
            // Selected but locked or hidden: left where it is.
            moved.extend(others.filter(|&i| doc.can_move(i) && doc.shown(i)));
        }
        let Some(doc) = &self.doc else { return };
        // A group moves with its layers, a layer with those linked to it
        // (the grabbed one stays first).
        let mut all: Vec<usize> = moved.iter().flat_map(|&i| doc.moving_with(i)).collect();
        all.retain(|&i| i != target && doc.can_move(i));
        all.sort_unstable();
        all.dedup();
        let moved: Vec<usize> = [target].into_iter().chain(all).collect();
        let bounds = |i: usize| {
            let l = &doc.layers[i];
            to_rect(l.content_bounds().unwrap_or(l.rect()))
        };
        let start_bounds = moved.iter().map(|&i| bounds(i)).reduce(Rect::union);
        self.layer_drag = Some(LayerDrag {
            layers: moved.iter().map(|&i| (i, doc.layers[i].offset)).collect(),
            start: ip,
            start_bounds: start_bounds.unwrap_or(Rect::NOTHING),
            moved: false,
            copy: false,
            selected_before: None,
        });
        self.snap_targets = Some(snap_targets(doc, &moved, &self.rulers.settings));
    }

    /// Alt+drag with the Move tool, at the first move: the dragged layers
    /// (the selected ones) are duplicated, and the copies are dragged
    /// instead, selected.
    fn copy_dragged(&mut self, drag: LayerDrag) -> LayerDrag {
        let (target, start) = (drag.layers[0].0, drag.start);
        let before = self.layer_set.clone();
        let Some(target) = self.duplicate_selected(target) else {
            return drag;
        };
        self.start_layer_drag(target, start, true);
        let mut new = self.layer_drag.take().unwrap_or(drag);
        new.copy = true;
        new.selected_before = Some(before);
        new
    }

    /// Duplicates the selected layers (`target` and those selected with
    /// it), each copy above its original, a step each; the copies become
    /// the selected layers. Returns the index of `target`'s copy.
    pub(super) fn duplicate_selected(&mut self, target: usize) -> Option<usize> {
        let mut selected = self.selected_indices();
        if !selected.contains(&target) {
            selected = vec![target];
        }
        let doc = self.doc.as_mut()?;
        // Not those inside another one copied (a group's layers).
        let inside = |i: usize| {
            selected
                .iter()
                .any(|&g| g != i && doc.block(g).contains(&i))
        };
        // Nor the locked ones, which don't move: their copy would sit on
        // them unseen.
        let mut copied: Vec<usize> = selected
            .iter()
            .copied()
            .filter(|&i| !inside(i) && (i == target || doc.can_move(i)))
            .collect();
        // From the top: a copy goes above its original, the indices below
        // stay.
        copied.sort_unstable_by(|a, b| b.cmp(a));
        let target_id = doc.layers.get(target)?.id;
        let mut copies = Vec::new();
        let mut target_copy = None;
        for i in copied {
            let id = doc.layers[i].id;
            doc.active = i;
            doc.duplicate_active();
            let copy = doc.active_layer().id;
            if id == target_id {
                target_copy = Some(copy);
            }
            copies.push(copy);
        }
        let target = target_copy.or(copies.first().copied())?;
        let index = doc.layer_index(target)?;
        doc.active = index;
        self.layer_set = if copies.len() > 1 { copies } else { Vec::new() };
        Some(index)
    }

    /// History name of the copies just made by an Alt+drag or Alt+arrow
    /// (the selected layers are the copies when there are several).
    pub(super) fn copies_step_name(&self) -> String {
        if self.layer_set.len() > 1 {
            t!("tools5-hist-duplicate-layers")
        } else {
            t!("menu-layer-duplicate")
        }
    }

    /// Layers being dragged: they follow the pointer (Shift: horizontally
    /// or vertically), until the button is released, wherever that is.
    fn move_layers(&mut self, view: View, pointer: Option<Pos2>, down: bool) -> CursorIcon {
        let Some(mut drag) = self.layer_drag.take() else {
            return CursorIcon::Default;
        };
        if !down {
            self.snap_targets = None;
            // Back where it started: no step (nor copies), like Photoshop.
            let back = self.doc.as_ref().is_some_and(|d| {
                drag.layers
                    .iter()
                    .all(|&(i, at)| d.layers.get(i).is_some_and(|l| l.offset == at))
            });
            if drag.moved && back {
                if let Some(doc) = &mut self.doc {
                    doc.discard_step();
                }
                if let Some(set) = drag.selected_before.take() {
                    self.layer_set = set;
                }
                self.reset_pending();
                return CursorIcon::Grabbing;
            }
            if drag.moved
                && let Some(layer) = self.doc.as_ref().map(|d| &d.layers[drag.layers[0].0])
            {
                let (x, y) = layer.offset;
                self.status.set(t!(
                    "canvas-status-layer-moved",
                    name = layer.name.as_str(),
                    x = x,
                    y = y
                ));
            }
            if drag.moved && self.fit_canvas && drag.layers.len() == 1 {
                // Fit Canvas: the canvas takes the moved element's box, in
                // the move's step.
                if let Some(doc) = &mut self.doc {
                    let layer = &doc.layers[drag.layers[0].0];
                    let r = layer.content_bounds().unwrap_or(layer.rect());
                    let old_center = pos2(doc.width() as f32, doc.height() as f32) / 2.0;
                    doc.fit_canvas_to(r);
                    self.forget_selection();
                    self.status.set(t!(
                        "status-canvas-fit-element",
                        width = r.w,
                        height = r.h,
                        rotated = String::new()
                    ));
                    self.after_geometry_change(to_rect(r).center() - old_center);
                }
            } else if drag.moved {
                let ids: Option<Vec<u64>> = self
                    .doc
                    .as_ref()
                    .map(|d| drag.layers.iter().map(|&(i, _)| d.layers[i].id).collect());
                self.artboards_after_move(&ids.unwrap_or_default());
            }
            return CursorIcon::Grabbing;
        }
        if let Some(p) = pointer {
            let mut d = view.to_image(p) - drag.start;
            let axes = if self.ctx.input(|i| i.modifiers.shift) {
                handles::free_axes(d)
            } else {
                Vec2::splat(1.0)
            };
            d = d * axes;
            // Snapping computed before borrowing the document.
            if drag.moved {
                d += self.snap_offset(drag.start_bounds.translate(d), axes);
            }
            let (dx, dy) = ((d.x + 0.5).floor() as i64, (d.y + 0.5).floor() as i64);
            let mark = self.doc.as_ref().map(Document::history_mark);
            if (dx, dy) != (0, 0) && !drag.moved && drag.copy {
                drag = self.copy_dragged(drag);
            }
            let copies_name = self.copies_step_name();
            if let Some(doc) = &mut self.doc {
                if (dx, dy) != (0, 0) && !drag.moved {
                    doc.checkpoint(t!("xchg-hist-move"));
                    drag.moved = true;
                    // The copies and their move: one step.
                    if let (true, Some(mark)) = (drag.copy, mark) {
                        doc.join_since(mark);
                        doc.rename_last_step(copies_name);
                    }
                }
                if drag.moved {
                    for &(i, (ox, oy)) in &drag.layers {
                        doc.layers[i].offset = (ox + dx, oy + dy);
                    }
                }
            }
        }
        self.layer_drag = Some(drag);
        CursorIcon::Grabbing
    }
}

/// The 4 strips of `area` around `hole`.
pub(super) fn outside(area: Rect, hole: Rect) -> [Rect; 4] {
    let h = hole.intersect(area);
    [
        Rect::from_min_max(area.min, pos2(area.max.x, h.min.y)),
        Rect::from_min_max(pos2(area.min.x, h.max.y), area.max),
        Rect::from_min_max(pos2(area.min.x, h.min.y), pos2(h.min.x, h.max.y)),
        Rect::from_min_max(pos2(h.max.x, h.min.y), pos2(area.max.x, h.max.y)),
    ]
}

/// Numbered colored frames around the found elements.
pub(super) fn draw_split_preview(painter: &Painter, view: View, boxes: &[Rect]) {
    let mut order: Vec<&Rect> = boxes.iter().collect();
    order.sort_by(|a, b| {
        (a.min.y, a.min.x)
            .partial_cmp(&(b.min.y, b.min.x))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (n, r) in order.into_iter().enumerate() {
        let color: Color32 =
            egui::ecolor::Hsva::new((n as f32 * 0.618).fract(), 0.85, 1.0, 1.0).into();
        let sr = view.rect_to_screen(*r).expand(2.0);
        painter.rect_stroke(sr, 2.0, UiStroke::new(2.0, color), StrokeKind::Outside);
        let label = format!("{}", n + 1);
        let font = egui::FontId::proportional(12.0);
        let galley = painter.layout_no_wrap(label, font, Color32::BLACK);
        let tag = Rect::from_min_size(
            sr.left_top() - vec2(0.0, galley.size().y + 2.0),
            galley.size() + vec2(6.0, 2.0),
        );
        painter.rect_filled(tag, 2.0, color);
        painter.galley(tag.min + vec2(3.0, 1.0), galley, Color32::BLACK);
    }
}

/// Rotates `p` by `degrees` (clockwise on screen) around `center`.
pub(super) fn rotate_around(p: Pos2, center: Pos2, degrees: f32) -> Pos2 {
    if degrees == 0.0 {
        return p;
    }
    center + egui::emath::Rot2::from_angle(degrees.to_radians()) * (p - center)
}

/// Angle (degrees) of the pointer seen from `center`.
pub(super) fn pointer_angle(p: Pos2, center: Pos2) -> f32 {
    let d = p - center;
    d.y.atan2(d.x).to_degrees()
}

/// Position of the rotation handle, in the unrotated frame (screen).
pub(super) fn rotate_handle_pos(r: Rect) -> Pos2 {
    pos2(r.center().x, r.top() - ROTATE_HANDLE_DISTANCE)
}

/// Accent frame with its 8 handles, rotated by `angle` around its center,
/// optionally the round rotation handle on its stem, and the "W × H" pill
/// under it.
pub(super) fn draw_frame(
    painter: &Painter,
    r: Rect,
    angle: f32,
    rotate_handle: bool,
    (w, h): (u32, u32),
) {
    let accent = ui_kit::color::ACCENT;
    let stroke = UiStroke::new(1.5, accent);
    let turn = |p: Pos2| rotate_around(p, r.center(), angle);
    let corners: Vec<Pos2> = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
    ]
    .into_iter()
    .map(turn)
    .collect();
    let bottom = corners.iter().map(|p| p.y).fold(f32::MIN, f32::max);
    painter.add(egui::Shape::closed_line(corners, stroke));

    let knob = turn(rotate_handle_pos(r));
    if rotate_handle {
        let top = turn(pos2(r.center().x, r.top() - 4.5));
        painter.line_segment([top, knob], stroke);
    }
    for (_, p) in handle_positions(r) {
        let h = Rect::from_center_size(turn(p), Vec2::splat(9.0));
        painter.rect(h, 2.0, Color32::WHITE, stroke, StrokeKind::Inside);
    }
    if rotate_handle {
        painter.circle(knob, 5.5, Color32::WHITE, stroke);
    }

    // Under the frame; above it when the zoom bar or the canvas's bottom
    // would hide it, inside it when neither fits.
    let area = painter.clip_rect();
    let floor = area.bottom() - ZOOM_BAR_ROOM;
    let top = turn(r.left_top())
        .y
        .min(turn(r.right_top()).y)
        .min(turn(r.left_bottom()).y)
        .min(turn(r.right_bottom()).y);
    let top = if rotate_handle {
        top.min(knob.y - 6.0)
    } else {
        top
    };
    let (at, anchor) = if bottom + 12.0 + PILL_HEIGHT <= floor {
        (pos2(r.center().x, bottom + 12.0), egui::Align2::CENTER_TOP)
    } else if top - 12.0 - PILL_HEIGHT >= area.top() {
        (pos2(r.center().x, top - 12.0), egui::Align2::CENTER_BOTTOM)
    } else {
        let y = (bottom - 8.0).min(floor).max(area.top() + PILL_HEIGHT);
        (pos2(r.center().x, y), egui::Align2::CENTER_BOTTOM)
    };
    ui_kit::pill(painter, at, anchor, &format!("{w} × {h}"));
}

/// Height of the "W × H" pill, and the room the zoom bar takes at the
/// bottom of the canvas (with a gap).
const PILL_HEIGHT: f32 = 18.0;
const ZOOM_BAR_ROOM: f32 = 8.0 + 24.0 + 6.0;

/// Height of the document tab strip above the canvas.
const TAB_STRIP_HEIGHT: f32 = 28.0;
/// Longest tab name, and how short names get when tabs don't fit.
const TAB_NAME_MAX: f32 = 180.0;
const TAB_NAME_MIN: f32 = 48.0;
/// Room before a tab's name (its dot when active).
const TAB_LEAD: f32 = 20.0;
/// Room for the "+" button after the tabs.
const TAB_PLUS_WIDTH: f32 = 32.0;

impl AtelierApp {
    /// Tab strip: one tab per open document (name, zoom, unsaved dot /
    /// close; middle click closes too) and a "+" button that opens an image
    /// in a new tab.
    fn document_tabs(&mut self, ui: &mut egui::Ui, strip: Rect) {
        use ui_kit::color;
        let painter = ui.painter_at(strip);
        painter.rect_filled(strip, 0.0, color::TAB_STRIP);
        let font = egui::FontId::proportional(ui_kit::TEXT_SIZE);
        let name_width = |name: &str| {
            painter
                .layout_no_wrap(name.to_owned(), font.clone(), color::TEXT)
                .size()
                .x
        };
        // Each tab: name, zoom, close button.
        let tabs: Vec<(String, f32, String, f32)> = (0..self.tab_count())
            .map_while(|i| self.tab(i))
            .map(|(doc, zoom)| {
                let name = doc.display_name();
                let zoom = zoom_label(zoom);
                // Proof Colors on: says that the colors shown are simulated.
                let zoom = if doc.proof.colors {
                    t!("fx3-tab-proof", zoom = zoom)
                } else {
                    zoom
                };
                // Quick Mask Mode: what the tools edit is not the layer.
                let zoom = if doc.quick_mask().is_some() {
                    t!("sel4-tab-quick-mask", zoom = zoom)
                } else {
                    zoom
                };
                let zoom_w = painter
                    .layout_no_wrap(zoom.clone(), ui_kit::mono(11.0), color::LABEL)
                    .size()
                    .x;
                let natural = name_width(&name).min(TAB_NAME_MAX);
                (name, natural, zoom, TAB_LEAD + 6.0 + zoom_w + 4.0 + 16.0 + 5.0)
            })
            .collect();
        // Too many to fit: the names get shorter (all the same maximum),
        // then the strip scrolls, keeping the active tab in view; "+" stays
        // at the right end.
        let room = strip.width() - TAB_PLUS_WIDTH;
        let total = |cap: f32| -> f32 { tabs.iter().map(|t| t.1.min(cap) + t.3).sum() };
        let mut cap = TAB_NAME_MAX;
        if total(cap) > room {
            let (mut lo, mut hi) = (TAB_NAME_MIN, TAB_NAME_MAX);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.0;
                if total(mid) > room {
                    hi = mid
                } else {
                    lo = mid
                }
            }
            cap = lo;
        }
        let widths: Vec<f32> = tabs.iter().map(|t| t.1.min(cap) + t.3).collect();
        let overflow = (total(cap) - room).max(0.0);
        let scroll_id = ui.id().with("doc-tabs-scroll");
        let mut scroll: f32 = ui.data(|d| d.get_temp(scroll_id)).unwrap_or_default();
        if ui.rect_contains_pointer(strip) {
            let delta = ui.input(|i| i.smooth_scroll_delta);
            scroll -= delta.x + delta.y;
        }
        // A tab that becomes active scrolls into view.
        let last_active = ui.data(|d| d.get_temp::<usize>(scroll_id.with("active")));
        if last_active != Some(self.active_tab)
            && let Some(w) = widths.get(self.active_tab)
        {
            let left: f32 = widths[..self.active_tab].iter().sum();
            scroll = scroll.clamp(left + w - room, left);
        }
        let scroll = scroll.clamp(0.0, overflow);
        ui.data_mut(|d| {
            d.insert_temp(scroll_id, scroll);
            d.insert_temp(scroll_id.with("active"), self.active_tab);
        });

        let clip = Rect::from_min_max(strip.min, pos2(strip.left() + room, strip.bottom()));
        let painter = ui.painter_at(clip);
        let mut x = strip.left() + 4.0 - scroll;
        let (mut switch, mut close) = (None, None);
        for (i, ((name, _, zoom, _), width)) in tabs.into_iter().zip(widths).enumerate() {
            let tab = Rect::from_min_size(pos2(x, strip.top()), vec2(width, strip.height()));
            x = tab.right();
            if !tab.intersects(clip) {
                continue;
            }
            let Some((doc, _)) = self.tab(i) else { break };
            let active = i == self.active_tab;
            let name =
                painter.layout_no_wrap(shorten(&painter, &name, cap), font.clone(), color::TEXT);
            let name_w = name.size().x;
            let zoom = painter.layout_no_wrap(zoom, ui_kit::mono(11.0), Color32::PLACEHOLDER);
            let response = ui.interact(
                tab.intersect(clip),
                ui.id().with(("doc-tab", i)),
                Sense::click(),
            );
            // The active one: a pill with the accent's dot.
            let pill = Rect::from_center_size(tab.center(), vec2(tab.width() - 2.0, 22.0));
            if active {
                painter.rect_filled(pill, 6.0, color::RAISED);
                painter.circle_filled(pos2(pill.left() + 11.5, pill.center().y), 2.5, color::ACCENT);
            } else if response.hovered() {
                painter.rect_filled(pill, 6.0, color::BG3);
            }
            let text = if active { color::TEXT } else { color::MUTED };
            let mid = tab.center().y;
            let mut at = tab.left() + TAB_LEAD;
            painter.galley(pos2(at, mid - name.size().y / 2.0), name, text);
            at += name_w + 6.0;
            painter.galley(pos2(at, mid - zoom.size().y / 2.0), zoom, color::LABEL);
            if response.clicked() {
                switch = Some(i);
            }
            if response.middle_clicked() {
                close = Some(i);
            }
            if let Some(path) = &doc.path {
                response.on_hover_text(path.display().to_string());
            }

            // Close button; while unsaved, a dot until hovered.
            let button = Rect::from_center_size(pos2(tab.right() - 14.0, mid), Vec2::splat(16.0));
            if !clip.contains_rect(button) {
                continue;
            }
            let response = ui.interact(button, ui.id().with(("doc-tab-close", i)), Sense::click());
            if response.hovered() {
                painter.rect_filled(button, 4.0, color::BUTTON_HOVER);
            }
            if doc.modified && !response.hovered() {
                painter.circle_filled(button.center(), 3.5, color::MUTED);
            } else {
                let fg = if response.hovered() {
                    color::TEXT
                } else {
                    color::LABEL
                };
                painter.text(
                    button.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::X,
                    egui::FontId::proportional(11.0),
                    fg,
                );
            }
            let key = keys::shortcut(ui.ctx(), &SHORTCUT_CLOSE);
            let response = ui_kit::tip_with_key(response, &t!("doc-tab-close"), &key);
            if response.clicked() {
                close = Some(i);
            }
        }
        ui.painter_at(strip).hline(
            strip.x_range(),
            strip.bottom() - 0.5,
            UiStroke::new(1.0, color::PANEL_LINE),
        );

        let plus_x = x.min(clip.right()) + 2.0;
        let side = ui_kit::ICON_BUTTON;
        let plus = Rect::from_min_size(pos2(plus_x, strip.center().y - side / 2.0), Vec2::splat(side));
        let response = ui.put(plus, |ui: &mut egui::Ui| {
            ui_kit::icon_button(ui, icon::PLUS, "", true)
        });
        let key = keys::shortcut(ui.ctx(), &SHORTCUT_OPEN);
        if ui_kit::tip_with_key(response, &t!("menu-file-open"), &key).clicked() {
            self.run(Action::Open);
        }
        // A crop box drawn: asked first, then the tab closes.
        if let Some(i) = close {
            self.close_tab(i);
        } else if let Some(i) = switch {
            self.switch_tab_aside(i);
        }
    }

    /// Floating zoom pill at the bottom right: −, zoom, +, Fit, 1:1.
    fn zoom_bar(&mut self, ui: &mut egui::Ui, area: Rect) {
        use ui_kit::color;
        let (bar, actual_w) = zoom_bar_geometry(ui, area);
        let painter = ui.painter_at(area);
        painter.add(
            egui::epaint::Shadow {
                offset: [0, 4],
                blur: 12,
                spread: 0,
                color: Color32::from_black_alpha(90),
            }
            .as_shape(bar, 7.0),
        );
        painter.rect(
            bar,
            7.0,
            color::BG2,
            UiStroke::new(1.0, color::WINDOW_LINE),
            StrokeKind::Inside,
        );

        let builder = egui::UiBuilder::new()
            .max_rect(bar.shrink(2.0))
            .layout(egui::Layout::left_to_right(egui::Align::Center));
        let mut zoom_to = None;
        ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing.x = ZOOM_BAR_GAP;
            let ctx = ui.ctx().clone();
            let key = |s: &KeyboardShortcut| keys::shortcut(&ctx, s);
            let out = plain_button(ui, icon::MINUS, ZOOM_BUTTON);
            if ui_kit::tip_with_key(out, &t!("menu-view-zoom-out"), &key(&SHORTCUT_ZOOM_OUT))
                .clicked()
            {
                zoom_to = Some(Action::ZoomOut);
            }
            let (label, _) = ui.allocate_exact_size(vec2(ZOOM_LABEL, 20.0), Sense::hover());
            ui.painter().text(
                label.center(),
                egui::Align2::CENTER_CENTER,
                zoom_label(self.zoom),
                ui_kit::mono(11.0),
                color::TEXT,
            );
            let zoom_in = plain_button(ui, icon::PLUS, ZOOM_BUTTON);
            if ui_kit::tip_with_key(zoom_in, &t!("menu-view-zoom-in"), &key(&SHORTCUT_ZOOM_IN))
                .clicked()
            {
                zoom_to = Some(Action::ZoomIn);
            }
            let (sep, _) = ui.allocate_exact_size(vec2(5.0, 14.0), Sense::hover());
            ui.painter().rect_filled(
                Rect::from_center_size(sep.center(), vec2(1.0, 14.0)),
                0.0,
                color::LINE,
            );
            let fit = plain_button(ui, icon::CORNERS_OUT, ZOOM_BUTTON);
            if ui_kit::tip_with_key(fit, &t!("menu-view-fit-on-screen"), &key(&SHORTCUT_FIT))
                .clicked()
            {
                zoom_to = Some(Action::Fit);
            }
            let actual = plain_button(ui, "1:1", actual_w);
            if ui_kit::tip_with_key(actual, &t!("zoombar-actual-pixels"), &key(&SHORTCUT_ACTUAL))
                .clicked()
            {
                zoom_to = Some(Action::ActualSize);
            }
        });
        if let Some(action) = zoom_to {
            self.run(action);
        }
    }

    /// Closes the document (after "Save changes?" if needed, see `run`).
    pub(super) fn close_document(&mut self) {
        self.reset_pending();
        self.leave_select_modes();
        self.forget_document_jobs();
        self.retouch.forget_composites();
        if let Some(doc) = &self.doc {
            crate::document::forget_shared_composite(doc.uid());
        }
        self.doc = None;
        self.stroke = None;
        self.selection = None;
        self.last_selection = None;
        self.marquee = None;
        self.marquee_preview = None;
        self.select_move = None;
        self.lasso = None;
        self.layer_set.clear();
        self.transparency = None;
        self.split_open = false;
        self.hover_pixel = None;
        self.prop_session = None;
        self.edges = Default::default();
        self.canvas_view = None;
        self.lifted = None;
        self.thumbs.clear();
        self.fit_pending = Some(1.0);
        self.activate_neighbor_tab();
        crate::memory::release_later();
    }
}

const ZOOM_BAR_GAP: f32 = 1.0;
/// A button of the zoom pill, and its zoom value.
const ZOOM_BUTTON: f32 = 22.0;
const ZOOM_LABEL: f32 = 44.0;

/// Zoom pill: its rectangle (bottom right of `area`) and the width of its
/// "1:1" button.
fn zoom_bar_geometry(ui: &egui::Ui, area: Rect) -> (Rect, f32) {
    let font = ui_kit::medium(11.0);
    let actual_w = ui
        .painter()
        .layout_no_wrap("1:1".to_owned(), font, ui_kit::color::TEXT)
        .size()
        .x
        + 12.0;
    let width = 2.0 + 3.0 * ZOOM_BUTTON + ZOOM_LABEL + 5.0 + actual_w + 5.0 * ZOOM_BAR_GAP + 2.0;
    let height = 24.0;
    let bar = Rect::from_min_size(
        pos2(area.right() - 8.0 - width, area.bottom() - 8.0 - height),
        vec2(width, height),
    );
    (bar, actual_w)
}

/// Frameless button of the zoom pill: a glyph or a short label.
fn plain_button(ui: &mut egui::Ui, label: &str, width: f32) -> egui::Response {
    use ui_kit::color;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
    let fg = if response.hovered() {
        ui.painter().rect_filled(rect, 5.0, color::BG3);
        color::TEXT
    } else {
        color::MUTED
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        ui_kit::medium(11.0),
        fg,
    );
    response
}

/// Canvas area background: darkest color with a dot grid fixed to the screen.
fn paint_backdrop(painter: &Painter, area: Rect) {
    painter.rect_filled(area, 0.0, ui_kit::color::BG0);
    const SPACING: f32 = 16.0;
    let mut dots = egui::epaint::Mesh::default();
    let mut y = area.top() + SPACING / 2.0;
    while y < area.bottom() {
        let mut x = area.left() + SPACING / 2.0;
        while x < area.right() {
            let dot = Rect::from_center_size(pos2(x.round(), y.round()), Vec2::splat(1.5));
            dots.add_colored_rect(dot, ui_kit::color::DOT);
            x += SPACING;
        }
        y += SPACING;
    }
    painter.add(dots);
}

/// Zoom as a percentage ("100%", "33%"; one decimal below 10%), in the
/// language's format.
pub(super) fn zoom_label(zoom: f32) -> String {
    let percent = f64::from(zoom) * 100.0;
    i18n::percent(i18n::decimal(percent, if percent < 10.0 { 1 } else { 0 }))
}

/// `name` shortened with "…" to fit in `max` points (tab names).
fn shorten(painter: &egui::Painter, name: &str, max: f32) -> String {
    let fits = |text: &str| {
        let font = egui::FontId::proportional(ui_kit::TEXT_SIZE);
        painter
            .layout_no_wrap(text.to_owned(), font, ui_kit::color::TEXT)
            .size()
            .x
            <= max
    };
    if fits(name) {
        return name.to_owned();
    }
    let mut chars: Vec<char> = name.chars().collect();
    while chars.len() > 1 && !fits(&format!("{}…", String::from_iter(&chars))) {
        chars.pop();
    }
    format!("{}…", String::from_iter(&chars))
}
