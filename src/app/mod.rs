mod actions_panel;
#[cfg(test)]
mod artboard_tests;
mod artboard_tool;
mod batch;
mod camera_raw_ui;
mod canvas;
mod clipboard;
mod crop_tool;
mod channels_panel;
mod color_picker;
mod color_range;
#[cfg(test)]
mod color_tests;
mod color_ui;
mod diagnostics;
mod dialogs;
mod fade_stroke;
#[cfg(test)]
mod fade_stroke_tests;
#[cfg(test)]
mod adjust11_tests;
mod downloads;
#[cfg(test)]
mod events14_tests;
#[cfg(test)]
mod safety14_tests;
#[cfg(test)]
mod exchange_tests;
mod export_as;
mod file_dialog;
mod files;
mod filters_ui;
mod jobs;
mod gradient_editor;
mod histogram_panel;
mod history_panel;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod input_tests;
mod info_panel;
mod keys;
mod layer_locks;
#[cfg(test)]
mod layer_locks_tests;
mod layer_style;
#[cfg(test)]
mod layers_tests;
mod liquify_ui;
mod measure_tools;
#[cfg(test)]
mod measure_tests;
#[cfg(test)]
mod panels11_tests;
#[cfg(test)]
mod status12_tests;
mod menus;
mod models_window;
mod navigator;
mod new_document;
mod object_select;
mod options_bar;
mod patterns_ui;
mod pdf_import;
mod svg_export;
mod svg_import;
mod vector_import;
#[cfg(test)]
mod paint_tests;
#[cfg(test)]
mod perf14_tests;
mod paint_tools;
mod palette;
mod paths_panel;
#[cfg(test)]
mod picker_tests;
mod quick_mask;
mod recovery_ui;
#[cfg(test)]
mod quick_mask_tests;
#[cfg(test)]
mod memory14_tests;
#[cfg(test)]
mod memory16_tests;
#[cfg(test)]
mod paint18_tests;
mod render;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod retouch_tests;
mod retouch_tools;
mod right_panel;
mod dock;
#[cfg(test)]
mod dock_tests;
mod dock_ui;
mod rulers;
mod view_turn;
#[cfg(test)]
mod rulers_tests;
mod select_mask;
mod select_menu;
#[cfg(test)]
mod select_menu_tests;
#[cfg(test)]
mod select_tests;
mod select_tools;
mod session;
#[cfg(test)]
mod history14_tests;
#[cfg(test)]
mod readers14_tests;
#[cfg(test)]
mod smart_tests;
mod smart_ui;
mod status_bar;
mod tabs;
mod titlebar;
mod updates;
mod toolbar;
#[cfg(test)]
mod tools4_tests;
#[cfg(test)]
mod tools5_tests;
#[cfg(test)]
mod crop_tests;
#[cfg(test)]
mod cross_tests;
#[cfg(test)]
mod tools6_tests;
#[cfg(test)]
mod tools_tests;
mod transform;
#[cfg(test)]
mod transform_tests;
#[cfg(test)]
mod type_tests;
mod type_tool;
#[cfg(test)]
mod ui_look_tests;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
mod ui9_tests;
#[cfg(test)]
mod ui11_tests;
#[cfg(test)]
mod vector_tests;
#[cfg(test)]
mod vector_ops_tests;
#[cfg(test)]
mod view_tests;
mod vector_tools;
mod vector_ops;
mod welcome;
mod vector_figures;
mod vector_edit;
#[cfg(test)]
mod vector_extra_tests;
mod workspace;
mod image_trace_ui;
mod type_path;
#[cfg(test)]
mod stroke_gradient_tests;
#[cfg(test)]
mod cover18_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Key, KeyboardShortcut, Modifiers, Painter,
    PointerButton, Pos2, Rect, Sense, Stroke as UiStroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2, pos2, vec2,
};
use image::imageops::FilterType;

use crate::compose::styles::{Effects, Style};
use crate::document::{
    AlignOp, BlendMode, Document, Fill, Layer, LayerKind, MergeError, NewMask, PixelRect,
    Placement, Selection, intersect,
};
use crate::elements::group_shown;
use crate::filters::FilterKind;
use crate::handles::{self, Handle, RectDrag, handle_positions, hit_test, round_rect};
use crate::i18n::{self, Lang, t, tm};
use crate::paint::{BrushSettings, DirtyRect, Stroke};
use crate::pixel_ops::{
    AdjustKind, Adjustment, BrightnessContrast, Curve, Histograms, HueSaturation, Levels,
    LevelsChannel,
};
use crate::rotate::rotated_size;
use crate::scissors::{self, EdgeMap};
use crate::selection::SelectMode;
use crate::snap::{Snap, SnapTargets, snap};
use crate::text::TextEngine;
use crate::ui_kit::{self, Kind, icon};
use dock::Panel;
use render::ShownPreview;

const MIN_ZOOM: f32 = 0.02;
const MAX_ZOOM: f32 = 64.0;
use crate::document::MAX_DIMENSION;

/// Distance (screen px) below which a moved element snaps to a guide.
const SNAP_DISTANCE: f32 = 6.0;

/// Distance (screen px) between the top of the frame and the rotation handle.
const ROTATE_HANDLE_DISTANCE: f32 = 24.0;
/// Rotation snapping step with Shift.
const ROTATE_SNAP: f32 = 15.0;

/// Opacity of what overflows the canvas, for the element being manipulated.
const GHOST_ALPHA: f32 = 0.25;

/// Sharp pixels when enlarged, smoothed when reduced.
const IMAGE_TEX_OPTIONS: TextureOptions = TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: None,
};

const SHORTCUT_OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SHORTCUT_IMPORT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::O);
const SHORTCUT_SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const SHORTCUT_SAVE_AS: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::S);
// Export As: Alt+Shift+Ctrl+W, like Photoshop.
const SHORTCUT_EXPORT_AS: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::W,
);
const SHORTCUT_UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const SHORTCUT_REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const SHORTCUT_QUIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Q);
const SHORTCUT_CLOSE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::W);
/// Next / previous document: the Control key on every system.
const SHORTCUT_NEXT_DOCUMENT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Tab);
const SHORTCUT_PREVIOUS_DOCUMENT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::CTRL.plus(Modifiers::SHIFT), Key::Tab);
// Free Transform: Ctrl+T, like Photoshop.
const SHORTCUT_FREE_TRANSFORM: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::T);
// Display only: egui-winit passes it on as a copy (see `clipboard_action`).
const SHORTCUT_CANVAS_SIZE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::ALT), Key::C);
// Fill: Alt+Delete (foreground) and Ctrl+Delete (background), like Photoshop
// on Windows; Backspace works too, for all the fills.
const SHORTCUT_FILL_PRIMARY: KeyboardShortcut = KeyboardShortcut::new(Modifiers::ALT, Key::Delete);
// With Shift: preserving transparency (Photoshop: Shift+Alt / Ctrl+Shift+Backspace).
const SHORTCUT_FILL_PRIMARY_KEEP: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::ALT.plus(Modifiers::SHIFT), Key::Backspace);
const SHORTCUT_FILL_SECONDARY_KEEP: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Backspace);
const SHORTCUT_FILL_DIALOG: KeyboardShortcut = KeyboardShortcut::new(Modifiers::SHIFT, Key::F5);
const SHORTCUT_FILL_DIALOG_ALT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::SHIFT, Key::Backspace);
const SHORTCUT_INVERT_SELECTION: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::I);
const SHORTCUT_IMAGE_SIZE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::ALT), Key::I);
const SHORTCUT_FILL_SECONDARY: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Delete);
const SHORTCUT_COPY: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::C);
const SHORTCUT_PASTE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::V);
// Display only, like Copy and Paste (see `clipboard_action`).
const SHORTCUT_COPY_MERGED: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::C);
const SHORTCUT_PASTE_IN_PLACE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::V);
const SHORTCUT_PASTE_INTO: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::V,
);
const SHORTCUT_CUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::X);
const SHORTCUT_SELECT_ALL: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::A);
const SHORTCUT_DESELECT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);
const SHORTCUT_RESELECT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::D);
const SHORTCUT_COLOR_BALANCE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::B);
const SHORTCUT_LEVELS: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::L);
const SHORTCUT_CURVES: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::M);
const SHORTCUT_HUE_SATURATION: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::U);
const SHORTCUT_DUPLICATE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::J);
const SHORTCUT_NEW_LAYER: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::N);
/// Photoshop's "new layer without its dialog" (Atelier never shows one).
const SHORTCUT_NEW_LAYER_ALT: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::N,
);
const SHORTCUT_MERGE_DOWN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::E);
/// Layer › Hide Layers / Show Layers.
const SHORTCUT_HIDE_LAYERS: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma);
const SHORTCUT_MERGE_VISIBLE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::E);
const SHORTCUT_STAMP_VISIBLE: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::E,
);
const SHORTCUT_LAYER_VIA_CUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::J);
const SHORTCUT_TOGGLE_LOCK: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Slash);
/// Ctrl+/ where "/" is typed with Shift (AZERTY: Shift and the ":" key).
const SHORTCUT_TOGGLE_LOCK_SHIFTED: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Slash);
const SHORTCUT_DESATURATE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::U);
// Layer order: Ctrl+[ ] one step, with Shift all the way down / up.
// (Display only: the brackets are read by `bracket_press`.)
const SHORTCUT_RAISE: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::CloseBracket);
const SHORTCUT_LOWER: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::OpenBracket);
const SHORTCUT_TO_FRONT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::CloseBracket);
const SHORTCUT_TO_BACK: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::OpenBracket);
const SHORTCUT_ZOOM_IN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus);
// Ctrl+=: the + key without Shift on a QWERTY keyboard.
const SHORTCUT_ZOOM_IN_ALT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Equals);
const SHORTCUT_ZOOM_OUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Minus);
const SHORTCUT_FIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0);
const SHORTCUT_ACTUAL: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Num1);
// Layers, like Photoshop.
const SHORTCUT_GROUP: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::G);
const SHORTCUT_UNGROUP: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::G);
const SHORTCUT_CLIPPING: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::ALT), Key::G);
const SHORTCUT_INVERT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::I);
const SHORTCUT_BLACK_WHITE: KeyboardShortcut = KeyboardShortcut::new(
    Modifiers::COMMAND
        .plus(Modifiers::SHIFT)
        .plus(Modifiers::ALT),
    Key::B,
);

/// The fills, with Delete or Backspace.
const FILL_SHORTCUTS: [(KeyboardShortcut, Action); 5] = [
    (SHORTCUT_FILL_PRIMARY, Action::FillPrimary),
    (SHORTCUT_FILL_SECONDARY, Action::FillSecondary),
    (SHORTCUT_FILL_PRIMARY_KEEP, Action::FillPrimaryKeep),
    (SHORTCUT_FILL_SECONDARY_KEEP, Action::FillSecondaryKeep),
    (SHORTCUT_FILL_DIALOG_ALT, Action::FillDialog),
];

/// Shortcuts that also work while typing in a text field.
const FILE_SHORTCUTS: [(KeyboardShortcut, Action); 7] = [
    (SHORTCUT_EXPORT_AS, Action::ExportAs),
    (SHORTCUT_SAVE_AS, Action::SaveAs),
    (SHORTCUT_SAVE, Action::Save),
    (SHORTCUT_IMPORT, Action::Import),
    (new_document::SHORTCUT_NEW, Action::NewDocument),
    (SHORTCUT_OPEN, Action::Open),
    (SHORTCUT_QUIT, Action::Quit),
];

/// Zoom shortcuts (they also work while a lasso is drawn). "+" is typed
/// with Shift on many keyboards.
const ZOOM_SHORTCUTS: [(KeyboardShortcut, Action); 6] = [
    (SHORTCUT_ZOOM_IN, Action::ZoomIn),
    (
        KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Plus),
        Action::ZoomIn,
    ),
    (SHORTCUT_ZOOM_IN_ALT, Action::ZoomIn),
    (SHORTCUT_ZOOM_OUT, Action::ZoomOut),
    (SHORTCUT_FIT, Action::Fit),
    (SHORTCUT_ACTUAL, Action::ActualSize),
];

/// Keyboard zoom levels, Photoshop's.
const ZOOM_LEVELS: [f32; 22] = [
    0.0313, 0.0417, 0.0625, 0.0833, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 1.0, 2.0, 3.0, 4.0,
    5.0, 6.0, 7.0, 8.0, 12.0, 16.0, 32.0, 64.0,
];
/// Zoom with Alt+wheel, per point scrolled: egui's for Ctrl+wheel, about
/// ×1.22 per notch.
const WHEEL_ZOOM_RATE: f32 = 1.0 / 200.0;
/// Delay (s) to type two opacity digits in a row (4 then 5: 45%).
const DIGIT_DELAY: f64 = 0.6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tool {
    /// Artboard tool (with the Move tool: V).
    Artboard,
    Brush,
    Eraser,
    Gradient,
    Dodge,
    Burn,
    Sponge,
    Blur,
    Sharpen,
    Smudge,
    CloneStamp,
    SpotHealing,
    HealingBrush,
    Patch,
    RedEye,
    Canvas,
    Transform,
    Text,
    Bucket,
    Eyedropper,
    /// With the Eyedropper (I): points whose values the Info panel shows.
    ColorSampler,
    /// With the Eyedropper (I): distance and angle.
    Ruler,
    Select,
    Ellipse,
    FreeLasso,
    PolyLasso,
    Lasso,
    ObjectSelect,
    MagicWand,
    Hand,
    /// Turns the view (R), never the image.
    RotateView,
    Zoom,
    /// Pen, Freeform Pen, Add / Delete Anchor Point, Convert Point (P).
    Pen(vector_tools::PenTool),
    /// Path Selection and Direct Selection (A).
    PathSelect,
    DirectSelect,
    /// Rectangle, Ellipse, Triangle, Polygon, Line, Custom Shape (U).
    Shape(vector_tools::ShapeTool),
}

impl Tool {
    /// Moves or turns the view, never the document.
    fn only_views(self) -> bool {
        matches!(self, Tool::Hand | Tool::RotateView | Tool::Zoom)
    }

    const ALL: [Tool; 52] = [
        Tool::Transform,
        Tool::Artboard,
        Tool::Select,
        Tool::Ellipse,
        Tool::FreeLasso,
        Tool::PolyLasso,
        Tool::Lasso,
        Tool::ObjectSelect,
        Tool::MagicWand,
        Tool::SpotHealing,
        Tool::HealingBrush,
        Tool::Patch,
        Tool::RedEye,
        Tool::Brush,
        Tool::CloneStamp,
        Tool::Eraser,
        Tool::Gradient,
        Tool::Bucket,
        Tool::Blur,
        Tool::Sharpen,
        Tool::Smudge,
        Tool::Dodge,
        Tool::Burn,
        Tool::Sponge,
        Tool::Eyedropper,
        Tool::ColorSampler,
        Tool::Ruler,
        Tool::Pen(vector_tools::PenTool::Pen),
        Tool::Pen(vector_tools::PenTool::Freeform),
        Tool::Pen(vector_tools::PenTool::AddAnchor),
        Tool::Pen(vector_tools::PenTool::DeleteAnchor),
        Tool::Pen(vector_tools::PenTool::Convert),
        Tool::Text,
        Tool::PathSelect,
        Tool::DirectSelect,
        Tool::Shape(vector_tools::ShapeTool::Rectangle),
        Tool::Shape(vector_tools::ShapeTool::Ellipse),
        Tool::Shape(vector_tools::ShapeTool::Triangle),
        Tool::Shape(vector_tools::ShapeTool::Polygon),
        Tool::Shape(vector_tools::ShapeTool::Line),
        Tool::Shape(vector_tools::ShapeTool::Custom),
        Tool::Canvas,
        Tool::Hand,
        Tool::RotateView,
        Tool::Zoom,
        Tool::Shape(vector_tools::ShapeTool::Star),
        Tool::Shape(vector_tools::ShapeTool::Spiral),
        Tool::Shape(vector_tools::ShapeTool::Arc),
        Tool::Shape(vector_tools::ShapeTool::RectGrid),
        Tool::Shape(vector_tools::ShapeTool::PolarGrid),
        Tool::Pen(vector_tools::PenTool::Scissors),
        Tool::Pen(vector_tools::PenTool::Knife),
    ];

    /// The tool bar's slots, like Photoshop's: one per group, showing the
    /// group's last used tool; the others are in the slot's menu and
    /// cycle with Shift + the group's key.
    const GROUPS: [&'static [Tool]; 20] = [
        &[Tool::Transform, Tool::Artboard],
        &[Tool::Select, Tool::Ellipse],
        &[Tool::FreeLasso, Tool::PolyLasso, Tool::Lasso],
        &[Tool::ObjectSelect, Tool::MagicWand],
        &[Tool::Canvas],
        &[Tool::Eyedropper, Tool::ColorSampler, Tool::Ruler],
        &[
            Tool::SpotHealing,
            Tool::HealingBrush,
            Tool::Patch,
            Tool::RedEye,
        ],
        &[Tool::Brush],
        &[Tool::CloneStamp],
        &[
            Tool::Eraser,
            Tool::Pen(vector_tools::PenTool::Scissors),
            Tool::Pen(vector_tools::PenTool::Knife),
        ],
        &[Tool::Gradient, Tool::Bucket],
        &[Tool::Blur, Tool::Sharpen, Tool::Smudge],
        &[Tool::Dodge, Tool::Burn, Tool::Sponge],
        &[
            Tool::Pen(vector_tools::PenTool::Pen),
            Tool::Pen(vector_tools::PenTool::Freeform),
            Tool::Pen(vector_tools::PenTool::AddAnchor),
            Tool::Pen(vector_tools::PenTool::DeleteAnchor),
            Tool::Pen(vector_tools::PenTool::Convert),
        ],
        &[Tool::Text],
        &[Tool::PathSelect, Tool::DirectSelect],
        &[
            Tool::Shape(vector_tools::ShapeTool::Rectangle),
            Tool::Shape(vector_tools::ShapeTool::Ellipse),
            Tool::Shape(vector_tools::ShapeTool::Triangle),
            Tool::Shape(vector_tools::ShapeTool::Polygon),
            Tool::Shape(vector_tools::ShapeTool::Line),
            Tool::Shape(vector_tools::ShapeTool::Custom),
        ],
        // The figures, without a key: Shift+U keeps the six shapes.
        &[
            Tool::Shape(vector_tools::ShapeTool::Star),
            Tool::Shape(vector_tools::ShapeTool::Spiral),
            Tool::Shape(vector_tools::ShapeTool::Arc),
            Tool::Shape(vector_tools::ShapeTool::RectGrid),
            Tool::Shape(vector_tools::ShapeTool::PolarGrid),
        ],
        &[Tool::Hand, Tool::RotateView],
        &[Tool::Zoom],
    ];

    /// Index of the tool's group in [`Tool::GROUPS`].
    fn group(self) -> usize {
        Tool::GROUPS
            .iter()
            .position(|g| g.contains(&self))
            .expect("every tool is in a group")
    }

    fn glyph(self) -> &'static str {
        match self {
            Tool::Transform => icon::ARROWS_OUT_CARDINAL,
            Tool::Artboard => icon::FRAME_CORNERS,
            Tool::Brush => icon::PAINT_BRUSH,
            Tool::Eraser => icon::ERASER,
            Tool::Gradient => icon::GRADIENT,
            Tool::Dodge => icon::SUN_DIM,
            Tool::Burn => icon::FIRE,
            Tool::Sponge => icon::DOTS_NINE,
            Tool::Blur => icon::DROP,
            Tool::Sharpen => icon::TRIANGLE,
            Tool::Smudge => icon::HAND_POINTING,
            Tool::CloneStamp => icon::STAMP,
            Tool::SpotHealing => icon::BANDAIDS,
            Tool::HealingBrush => icon::FIRST_AID,
            Tool::Patch => icon::PUZZLE_PIECE,
            Tool::RedEye => icon::EYE,
            Tool::Text => icon::TEXT_T,
            Tool::Canvas => icon::CROP,
            Tool::Bucket => icon::PAINT_BUCKET,
            Tool::Eyedropper => icon::EYEDROPPER,
            Tool::ColorSampler => icon::CROSSHAIR,
            Tool::Ruler => icon::RULER,
            Tool::Select => icon::SELECTION,
            Tool::Ellipse => icon::CIRCLE_DASHED,
            Tool::FreeLasso => icon::LASSO,
            Tool::PolyLasso => icon::POLYGON,
            Tool::Lasso => icon::MAGNET,
            Tool::ObjectSelect => icon::CUBE_FOCUS,
            Tool::MagicWand => icon::MAGIC_WAND,
            Tool::Hand => icon::HAND,
            Tool::RotateView => icon::ARROW_CLOCKWISE,
            Tool::Zoom => icon::MAGNIFYING_GLASS,
            Tool::Pen(p) => p.glyph(),
            Tool::PathSelect => icon::NAVIGATION_ARROW,
            Tool::DirectSelect => icon::CURSOR,
            Tool::Shape(s) => s.glyph(),
        }
    }

    fn name(self) -> String {
        match self {
            Tool::Transform => t!("tool-transform"),
            Tool::Artboard => t!("artboard-tool"),
            Tool::Brush => t!("tool-brush"),
            Tool::Eraser => t!("tool-eraser"),
            Tool::Gradient => t!("paint-tool-gradient"),
            Tool::Dodge => t!("paint-tool-dodge"),
            Tool::Burn => t!("paint-tool-burn"),
            Tool::Sponge => t!("paint-tool-sponge"),
            Tool::Blur => t!("paint-tool-blur"),
            Tool::Sharpen => t!("paint-tool-sharpen"),
            Tool::Smudge => t!("paint-tool-smudge"),
            Tool::CloneStamp => t!("retouch-tool-clone-stamp"),
            Tool::SpotHealing => t!("retouch-tool-spot-healing"),
            Tool::HealingBrush => t!("retouch-tool-healing"),
            Tool::Patch => t!("retouch-tool-patch"),
            Tool::RedEye => t!("retouch-tool-red-eye"),
            Tool::Text => t!("tool-text"),
            Tool::Canvas => t!("tool-canvas"),
            Tool::Bucket => t!("tool-bucket"),
            Tool::Eyedropper => t!("tool-eyedropper"),
            Tool::ColorSampler => t!("panels8-tool-color-sampler"),
            Tool::Ruler => t!("panels8-tool-ruler"),
            Tool::Select => t!("tool-select"),
            Tool::Ellipse => t!("sel-tool-ellipse"),
            Tool::FreeLasso => t!("sel-tool-lasso"),
            Tool::PolyLasso => t!("sel-tool-polygonal-lasso"),
            Tool::Lasso => t!("tool-lasso"),
            Tool::ObjectSelect => t!("objsel-tool"),
            Tool::MagicWand => t!("tool-magic-wand"),
            Tool::Hand => t!("tool-hand"),
            Tool::RotateView => t!("view8-tool-rotate-view"),
            Tool::Zoom => t!("tool-zoom"),
            Tool::Pen(p) => p.name(),
            Tool::PathSelect => t!("vector-tool-path-selection"),
            Tool::DirectSelect => t!("vector-tool-direct-selection"),
            Tool::Shape(s) => s.name(),
        }
    }

    /// Keyboard shortcut of the tool (like Photoshop): tools sharing a key
    /// form a group (see `tool_for_key`). Blur, Sharpen and Smudge have none.
    fn shortcut(self) -> Option<Key> {
        Some(match self {
            Tool::Transform | Tool::Artboard => Key::V,
            Tool::Brush => Key::B,
            Tool::CloneStamp => Key::S,
            Tool::SpotHealing | Tool::HealingBrush | Tool::Patch | Tool::RedEye => Key::J,
            Tool::Eraser => Key::E,
            Tool::Text => Key::T,
            Tool::Canvas => Key::C,
            Tool::Gradient | Tool::Bucket => Key::G,
            Tool::Dodge | Tool::Burn | Tool::Sponge => Key::O,
            Tool::Blur | Tool::Sharpen | Tool::Smudge => return None,
            Tool::Eyedropper | Tool::ColorSampler | Tool::Ruler => Key::I,
            Tool::Select | Tool::Ellipse => Key::M,
            Tool::FreeLasso | Tool::PolyLasso | Tool::Lasso => Key::L,
            Tool::ObjectSelect | Tool::MagicWand => Key::W,
            Tool::Hand => Key::H,
            Tool::RotateView => Key::R,
            Tool::Zoom => Key::Z,
            Tool::Pen(vector_tools::PenTool::Pen | vector_tools::PenTool::Freeform) => Key::P,
            Tool::Pen(_) => return None,
            Tool::PathSelect | Tool::DirectSelect => Key::A,
            Tool::Shape(
                vector_tools::ShapeTool::Star
                | vector_tools::ShapeTool::Spiral
                | vector_tools::ShapeTool::Arc
                | vector_tools::ShapeTool::RectGrid
                | vector_tools::ShapeTool::PolarGrid,
            ) => return None,
            Tool::Shape(_) => Key::U,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeFilter {
    Nearest,
    Bilinear,
    Bicubic,
    Lanczos,
}

impl ResizeFilter {
    const ALL: [ResizeFilter; 4] = [
        ResizeFilter::Nearest,
        ResizeFilter::Bilinear,
        ResizeFilter::Bicubic,
        ResizeFilter::Lanczos,
    ];

    fn label(self) -> String {
        match self {
            ResizeFilter::Nearest => t!("app-resample-nearest"),
            ResizeFilter::Bilinear => t!("app-resample-bilinear"),
            ResizeFilter::Bicubic => t!("app-resample-bicubic"),
            ResizeFilter::Lanczos => t!("app-resample-lanczos"),
        }
    }

    fn filter(self) -> FilterType {
        match self {
            ResizeFilter::Nearest => FilterType::Nearest,
            ResizeFilter::Bilinear => FilterType::Triangle,
            ResizeFilter::Bicubic => FilterType::CatmullRom,
            ResizeFilter::Lanczos => FilterType::Lanczos3,
        }
    }
}

/// Direct move of layers with the mouse.
#[derive(Clone)]
struct LayerDrag {
    /// Layers moved (the grabbed one first) and their offsets at the start.
    layers: Vec<(usize, (i64, i64))>,
    start: Pos2,
    /// Box of the visible pixels at the start (for snapping).
    start_bounds: Rect,
    /// History is recorded only on the first real move.
    moved: bool,
    /// Alt: the first real move drags copies of the layers (in the same
    /// step).
    copy: bool,
    /// The layers selected before the copies were (a drag back to its
    /// start gives them up).
    selected_before: Option<Vec<u64>>,
}

/// Conversion between screen coordinates and canvas coordinates.
#[derive(Clone, Copy)]
struct View {
    origin: Pos2,
    zoom: f32,
}

impl View {
    fn to_image(self, p: Pos2) -> Pos2 {
        ((p - self.origin) / self.zoom).to_pos2()
    }

    fn to_screen(self, p: Pos2) -> Pos2 {
        self.origin + p.to_vec2() * self.zoom
    }

    fn rect_to_screen(self, r: Rect) -> Rect {
        Rect::from_min_max(self.to_screen(r.min), self.to_screen(r.max))
    }
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Open,
    Import,
    /// Close the document (asking to save it first if modified).
    CloseDocument,
    Quit,
    Save,
    SaveAs,
    ExportAs,
    Undo,
    Redo,
    Tool(Tool),
    NewLayer,
    Duplicate,
    MergeDown,
    MergeVisible,
    Delete,
    Raise,
    Lower,
    Split,
    SelectSubject,
    RemoveBackground,
    CropToElement,
    CropToContent,
    CenterElement,
    BringToFront,
    SendToBack,
    /// Ctrl+/: the last lock used on or off.
    ToggleLock,
    /// One of the Layers panel's locks on or off.
    Lock(layer_locks::LockKind),
    /// Layer › Hide Layers / Show Layers: the selected layers.
    ToggleVisibility,
    MakeTransparent,
    Adjust(AdjustKind),
    Copy,
    /// Edit › Copy Merged: the visible layers together.
    CopyMerged,
    Cut,
    Paste,
    /// Edit › Paste Special › Paste in Place: where the copy came from.
    PasteInPlace,
    /// Edit › Paste Special › Paste Into: masked by the selection.
    PasteInto,
    SelectAll,
    Deselect,
    Reselect,
    InvertSelection,
    FillDialog,
    /// Edit › Content-Aware Fill…
    ContentAwareFill,
    /// Fill preserving transparency.
    FillPrimaryKeep,
    FillSecondaryKeep,
    ImageSize,
    ClearSelection,
    LayerFromSelection,
    /// Layer › New › Layer via Cut (Shift+Ctrl+J).
    LayerViaCut,
    /// Stamp Visible (Alt+Shift+Ctrl+E): the visible layers merged into a
    /// new one.
    StampVisible,
    /// Image › Adjustments › Desaturate (Shift+Ctrl+U).
    Desaturate,
    /// Image › Auto Tone, Auto Contrast, Auto Color.
    AutoAdjust(crate::pixel_ops::AutoMode),
    /// Edit › Fade (Shift+Ctrl+F).
    Fade,
    /// Edit › Stroke.
    Stroke,
    CropToSelection,
    Align(AlignOp),
    FillPrimary,
    FillSecondary,
    Fit,
    ActualSize,
    ZoomIn,
    ZoomOut,
    SetLanguage(Lang),
    /// AI Models window.
    AiModels,
    FlattenImage,
    CanvasSize,
    /// Image Rotation by a quarter or half turn (degrees, clockwise).
    RotateCanvas(u16),
    RotateArbitrary,
    /// Flip Canvas: horizontal (`true`) or vertical.
    FlipCanvas(bool),
    /// A filter of the Filter menu (its dialog, if it has settings).
    Filter(FilterKind),
    /// Last Filter (Alt+Ctrl+F).
    LastFilter,
    /// Filter › Camera Raw Filter…
    CameraRawFilter,
    /// Filter › Liquify… (Shift+Ctrl+X).
    Liquify,
    /// Rulers, guides, grid and snapping (View menu).
    View(rulers::Command),
    /// Window › Swatches.
    Swatches,
    /// Window › History.
    History,
    /// Window › Channels.
    Channels,
    /// Select menu: Color Range, Select and Mask, Modify…
    Select(select_menu::Command),
    /// Layer › New › Group (empty), Group Layers (Ctrl+G), Ungroup Layers.
    NewGroup,
    GroupLayers,
    Ungroup,
    /// Create / Release Clipping Mask (Alt+Ctrl+G).
    ToggleClipping,
    /// Layer › New Adjustment Layer.
    NewAdjustmentLayer(AdjustKind),
    /// Layer › New Fill Layer: solid color (`false`) or gradient.
    NewFillLayer(bool),
    /// Layer › New Fill Layer › Pattern.
    NewPatternFill,
    /// Edit › Define Pattern…
    DefinePattern,
    /// Layer › Layer Mask.
    AddMask(NewMask),
    DeleteMask,
    ApplyMask,
    ToggleMaskEnabled,
    ToggleMaskLink,
    InvertMask,
    /// Load the mask as the selection.
    MaskSelection,
    /// Layer Style window, at a style (Blending Options without).
    LayerStyle(Option<Style>),
    ClearLayerStyle,
    /// Link or unlink the selected layers.
    LinkLayers,
    /// Next or previous blend mode (Shift++ / Shift+-), or one by its letter
    /// (Alt+Shift+letter).
    BlendStep(bool),
    SetBlend(BlendMode),
    /// Edit › Free Transform and Edit › Transform.
    Transform(transform::Command),
    /// Window › Paths.
    Paths,
    /// A command of the Paths panel; `true`: its dialog first (Alt).
    Path(paths_panel::PathCommand, bool),
    /// Layer › Rasterize: the active text or shape becomes pixels.
    Rasterize,
    /// File › Automate and Scripts, Window › Actions, Quick Export.
    Automate(actions_panel::Command),
    /// Layer › Smart Objects, Place Linked, the smart filters.
    Smart(smart_ui::Command),
    /// File › New…
    NewDocument,
    /// Artboards: Layer › New › Artboard…, Ungroup Artboards, Artboards to
    /// Files, zoom to one.
    Artboard(artboard_tool::Command),
    /// Color Settings, profiles, Proof Setup, Proof Colors, Image › Mode.
    Color(color_ui::Command),
    /// File › Open Recent, the Window menu's workspace, the Help menu.
    Workspace(workspace::Command),
    /// Reverse Path Direction, Join, Average, Corners on the selected
    /// anchors or paths.
    PathEdit(vector_edit::Command),
    /// File › Export › Export As SVG…
    ExportSvg,
    /// Offset Path, Outline Stroke, Transform Each, Repeat, Blend.
    VectorOps(vector_ops::Command),
    /// Layer › Image Trace…
    ImageTrace,
    /// Layer › Type on a Path.
    TypePath(type_path::Command),
}

/// Work to run on the app once something it waits for is done.
pub(super) type Then = Box<dyn FnOnce(&mut AtelierApp)>;

pub struct AtelierApp {
    /// egui context (for window commands outside of drawing).
    ctx: egui::Context,
    /// Active document; the other tabs are set aside in `parked`.
    doc: Option<Document>,
    parked: Vec<tabs::ParkedDoc>,
    /// Position of the active document among the tabs.
    active_tab: usize,
    /// Thumbnails of the Layers panel: (layer id, mask) → fingerprint of
    /// what they show, texture.
    thumbs: HashMap<(u64, bool), (u64, f64, TextureHandle)>,
    /// Part of the Layers panel's list in view at the last frame (list
    /// coordinates, top and bottom): its rows only are laid out.
    layer_list_view: (f32, f32),
    /// Area of the canvas changed by the brush, to composite again.
    stroke_dirty: Option<PixelRect>,

    tool: Tool,
    /// Foreground color (brush, text, fill).
    primary: Color32,
    /// Background color (Ctrl+Delete).
    secondary: Color32,
    /// Color Picker, swatches and recent colors.
    colors: color_picker::Colors,
    /// Rulers, guides and grid.
    rulers: rulers::Rulers,
    /// Selection options, windows and modes of the Select menu.
    sel: select_menu::SelState,
    brush_size: f32,
    /// Layers selected in the list (ids). Ignored if it does not contain
    /// the active layer: the selection is then just that layer.
    layer_set: Vec<u64>,
    /// Rectangular selection (canvas coordinates).
    selection: Option<Selection>,
    /// Starting point of the selection being drawn.
    marquee: Option<select_tools::Marquee>,
    /// Rectangle being drawn when it adds to the selection (or subtracts from it).
    marquee_preview: Option<PixelRect>,
    /// Mode of the selection tools (Shift, Alt and Shift+Alt override it).
    select_mode: SelectMode,
    /// Magic wand: tolerance (0..1), contiguous, sample all layers.
    wand_tolerance: f32,
    wand_contiguous: bool,
    wand_all_layers: bool,
    /// Canvas view at the last frame.
    last_view: Option<View>,
    /// Rotation and mirror of the active document's view.
    view_turn: view_turn::ViewTurn,
    rotate_view: view_turn::RotateView,
    /// Magnetic lasso in progress, detection width (px), frequency (0..100).
    lasso: Option<select_tools::Lasso>,
    lasso_width: f32,
    lasso_frequency: f32,
    /// Image edges for the lasso, per state of the layers.
    edges: select_tools::LassoEdges,
    /// Model downloads in progress.
    downloads: downloads::Downloads,
    /// Subject search in progress.
    subject_job: Option<select_tools::SubjectJob>,
    /// What Select Subject or Remove Background waiting for its model was
    /// asked on: it runs only if that is still what is there.
    subject_waiting: Option<select_tools::SubjectContext>,
    /// Question before the first download of the AI model.
    model_prompt: Option<models_window::ModelPrompt>,
    /// What waits for a model being downloaded.
    after_download: Vec<models_window::AfterDownload>,
    /// AI Models window open.
    models_window: Option<models_window::ModelsWindow>,
    /// Object Selection tool: analysis, preview, selections in progress.
    object_select: object_select::ObjectSelect,
    /// Last tool used of each group of tools sharing a shortcut key.
    group_tool: HashMap<usize, Tool>,
    /// Brush size and hardness of each tool used, like Photoshop (a tool
    /// first used takes those of the one before).
    tool_brushes: Vec<(Tool, f32, f32)>,
    /// Fill… window open (Shift+F5).
    fill_dialog: Option<FillDialog>,
    /// The pattern library, Define Pattern…
    patterns: patterns_ui::PatternState,
    /// Image Size window open (Ctrl+Alt+I).
    image_size: Option<ImageSizeDialog>,
    /// Canvas Size window open (Ctrl+Alt+C).
    canvas_size: Option<CanvasSizeDialog>,
    /// Image Rotation > Arbitrary window open.
    rotate_dialog: Option<RotateDialog>,
    /// Outline of the displayed selection (selection, canvas, segments).
    selection_outline: Option<render::Outline>,
    /// Selection move in progress (outline, or pixels with Ctrl).
    select_move: Option<SelectMove>,
    /// Last dropped selection (Reselect, Ctrl+Shift+D).
    last_selection: Option<Selection>,
    /// End of the last brush stroke (canvas coordinates): Shift + click draws
    /// a straight line from this point.
    last_paint: Option<Pos2>,
    /// What Ctrl+/ locks.
    last_lock: layer_locks::LastLock,
    /// Opacity digit just typed, and when (for 4 then 5: 45%).
    last_digit: Option<(u32, f64)>,
    /// Give focus to the layer Name field (double-click in the list).
    focus_name: bool,
    /// A text field had the keyboard at the end of the last frame (an Esc
    /// that has just taken its focus away is still its own).
    typing: bool,
    /// Ctrl+V and its variants, told on the release of V (see
    /// `PasteChord`).
    paste_chord: PasteChord,
    /// The press that closed a menu was dropped: its release is too.
    swallowed_press: bool,
    /// The tools' settings as last written (see `session`).
    session_saved: Option<serde_json::Value>,
    /// The keyboard focus at the end of the last frame.
    focus_at_end: Option<egui::Id>,
    /// Where the last copy came from (Paste in Place).
    last_copy: Option<files::CopiedFrom>,
    /// The layers last copied without a selection, for any tab.
    layer_clip: Option<crate::document::LayerClip>,
    /// A Shift+Ctrl cut came without its key (see `shift_ctrl_cut`).
    cut_key: bool,
    /// Paint bucket tolerance (0..1).
    bucket_tolerance: f32,
    /// Paint bucket: only the area in one piece ("Contiguous").
    bucket_contiguous: bool,
    hardness: f32,
    opacity: f32,
    stroke: Option<Stroke>,
    /// Brush engine settings, the other painting tools, the Gradient tool.
    paint: paint_tools::PaintTools,
    /// Clone Stamp, healing tools, Red Eye, Content-Aware Fill.
    retouch: retouch_tools::RetouchTools,
    /// Pen, path selection and shape tools, the Paths panel.
    vector: vector_tools::VectorTools,

    /// New canvas being prepared (canvas coordinates, integers).
    canvas_rect: Option<Rect>,
    /// Position and size of the element being prepared.
    transform_rect: Option<Rect>,
    /// Rotation being prepared, in degrees (clockwise), around the element's center.
    transform_angle: f32,
    /// Rotation in progress with the mouse: (pointer angle at the start, start angle).
    rotate_drag: Option<(f32, f32)>,
    /// The pending transform is a Free Transform (Ctrl+T, a handle or a
    /// turn), not just a move: a drag outside its frame turns it.
    free_transform: bool,
    keep_ratio: bool,
    fit_canvas: bool,
    resize_filter: ResizeFilter,
    /// Handle being dragged (tools with handles).
    drag: Option<RectDrag>,
    /// Element moved directly with the mouse in the canvas tool.
    layer_drag: Option<LayerDrag>,
    /// Layer dragged in the list of the Layers panel.
    list_drag: Option<usize>,
    /// Snap guides of the move in progress (computed at its start).
    snap_targets: Option<SnapTargets>,
    /// Guides reached in this frame, to draw.
    guides: Snap,
    /// Ctrl held: free move, without snapping (like Photoshop).
    snap_off: bool,
    /// The left button's drag in progress pans the view (Space or the Hand
    /// tool at its press).
    space_pan: bool,
    /// The left button's press in progress started on the canvas with a
    /// tool that may change the layers: the panels' jobs give the layers
    /// back (a stroke would copy each one it touches) and wait.
    canvas_edit_held: bool,
    /// The press in progress closed a menu or a drop-down: the canvas
    /// ignores it, up to its release.
    popup_press: bool,
    /// Move tool: a click picks the layer under the pointer (Ctrl inverts).
    auto_select: bool,
    /// Move tool: the selected element's frame and handles are shown (a
    /// handle dragged starts Free Transform); otherwise a drag only moves.
    show_transform_controls: bool,
    /// Crop tool: where the new crop box being drawn started.
    crop_draw: Option<Pos2>,
    /// "Crop the image?" asked, and what was going to happen.
    crop_confirm: Option<canvas::CropThen>,
    /// Crop tool: its options, and the box's turn.
    crop: crop_tool::CropTool,
    /// Alt+arrows: the layer was duplicated for this series (Alt held).
    alt_nudge_copied: bool,
    /// Layers under the pointer at the right click (Move tool's menu).
    menu_layers: Vec<usize>,

    /// Last series of property edits: (layer, property) and length of the
    /// history right after it was recorded.
    prop_session: Option<((u64, &'static str), u64)>,
    /// "Make a color transparent" window open, and its settings.
    transparency: Option<Transparency>,
    /// Image adjustment window open.
    adjust: Option<AdjustDialog>,
    /// Filter menu: settings, dialog, filter being applied.
    filters: filters_ui::Filters,
    /// Camera Raw: its window, RAW files being read, developments.
    camera_raw: camera_raw_ui::CameraRaw,
    /// Import PDF: a PDF or Illustrator file being read, its window, a
    /// page being rendered.
    pdf_import: pdf_import::PdfImports,
    /// Rasterize SVG: an SVG file being read, its window, a drawing being
    /// rendered.
    svg_import: svg_import::SvgImports,
    /// File › Export › Export As SVG: its SVG Options window, the last
    /// options.
    svg_export: svg_export::SvgExport,
    /// Layer › Image Trace: its window, a tracing being applied.
    image_trace: image_trace_ui::ImageTrace,
    /// Type on a Path: the path under the Type tool, a bracket dragged,
    /// the options window.
    type_path: type_path::TypePath,
    /// Filter › Liquify: its workspace, the result being computed.
    liquify: liquify_ui::LiquifyState,
    /// Histograms of the active layer, for levels and curves: (layer, revision).
    histogram: Option<((u64, u64), Histograms)>,
    /// Those being counted on a worker thread, and for what.
    histogram_job: Option<((u64, u64), std::thread::JoinHandle<Histograms>)>,
    /// Histograms of what the active adjustment layer adjusts (Levels,
    /// Curves in Properties).
    below_histogram: right_panel::BelowHistogram,
    /// Preview shown on a layer's texture.
    preview_shown: Option<ShownPreview>,
    /// Confirmation asked before losing changes.
    confirm: Option<Confirm>,
    /// A save as a Photoshop document that would lose something, asked.
    psd_ask: Option<files::PsdAsk>,
    /// A file needing more memory than is free: "Open anyway?".
    open_anyway: Option<files::OpenAnyway>,
    /// A document being read off the UI thread (past a moment).
    opening: Option<files::Opening>,
    /// The document being saved.
    saving: Option<files::Saving>,
    /// Files to open or place once the one being read is (each read in
    /// turn).
    reads_queued: std::collections::VecDeque<Then>,
    /// "Discard hidden layers?" before Flatten Image.
    flatten_confirm: bool,
    /// Command palette (Ctrl+K).
    palette: palette::Palette,
    /// Recently opened or saved files (start screen).
    recent: crate::recent::Recent,
    /// Export As window open, and its settings for the session.
    export: Option<export_as::ExportDialog>,
    export_settings: crate::export::ExportOptions,
    /// Dropped files waiting for a modal window to close.
    dropped: Vec<PathBuf>,

    /// System fonts, loaded the first time text is used.
    text_engine: Option<TextEngine>,
    /// Type tool: settings of the next texts, text being typed.
    type_tool: type_tool::TypeTool,
    font_filter: String,

    /// "Split into elements" window open.
    split_open: bool,
    split_gap: u32,
    /// Computed preview: fingerprint (layer, pixels, position, gap) → boxes of
    /// the elements in canvas coordinates.
    split_preview: Option<(u64, Vec<Rect>)>,
    /// Offset Path, Transform Each, Repeat, Blend: dialog and settings.
    vop: vector_ops::VectorOps,

    zoom: f32,
    pan: Vec2,
    /// Fit the canvas in the view at the next frame, up to this zoom.
    fit_pending: Option<f32>,
    hover_pixel: Option<(i64, i64)>,
    status: status_bar::Status,
    /// The last `Status::said` seen by the status bar, and since when
    /// (to fade the message out).
    status_seen: u64,
    status_since: f64,
    title: String,

    /// The composited document on the GPU.
    canvas_view: Option<render::CanvasView>,
    /// The layer being transformed, composited on its own.
    lifted: Option<render::Lifted>,
    /// Blend mode the pointer rests on in the list (shown on the canvas).
    blend_preview: Option<(u64, BlendMode)>,
    /// The active layer's mask shown alone, in gray (Alt + click on it).
    mask_view: bool,
    /// Adjustment layer edited in the Properties panel: its id, the tonal
    /// range or channel shown, the selected curve point.
    panel_editor: (u64, usize, Option<usize>),
    /// Layer Style window open.
    layer_style: Option<layer_style::StyleDialog>,
    /// History panel.
    history: history_panel::HistoryPanel,
    /// Color Sampler and Ruler tools.
    measure: measure_tools::MeasureTools,
    /// Window › Info, Histogram, Navigator.
    info: info_panel::InfoPanel,
    hist_panel: histogram_panel::HistogramPanel,
    navigator: navigator::Navigator,
    /// Channels panel, and what the canvas shows of the channels.
    channels: channels_panel::ChannelsPanel,
    /// Free Transform distorted or warped, its mode, Transform Again.
    xform: transform::Transforming,
    /// Actions panel: the actions, the one recorded, those played.
    actions: actions_panel::ActionsState,
    /// Batch, Image Processor and Fit Image, and the batch running.
    automate: batch::Automate,
    /// Color settings and profiles, their dialogs, the canvas's colors.
    color: color_ui::ColorUi,
    /// Smart objects and smart filters.
    smart: smart_ui::SmartUi,
    /// Artboard tool, artboard dialogs, Artboards to Files.
    artboards: artboard_tool::Artboards,
    /// File › New window.
    new_doc: new_document::NewDocument,
    /// Panels shown and their sizes, Help windows, alerts.
    workspace: workspace::Workspace,
    /// Help › Diagnostics.
    diagnostics: diagnostics::Diagnostics,
    /// Crash recovery files, and the close waiting for work under way.
    recovery: recovery_ui::Recovery,
    /// Help › Check for Updates…, the automatic check, the update.
    updates: updates::Updates,
}

/// Processing previewed on a layer while a window is open.
#[allow(clippy::large_enum_variant)] // Only one, like `Adjustment`.
#[derive(Clone, PartialEq)]
enum LayerPreview {
    Transparency(Transparency),
    Adjust(Adjustment),
    /// Edit › Fade.
    Fade(crate::pixel_ops::Fade),
    /// A filter, computed in the background (see `filters_ui`): the
    /// fingerprint of the layer and settings.
    Filter(u64),
}

impl LayerPreview {
    fn apply(&self, image: &mut image::RgbaImage) {
        match self {
            LayerPreview::Transparency(t) => {
                let [r, g, b, _] = t.color.to_srgba_unmultiplied();
                crate::pixel_ops::color_to_alpha(image, [r, g, b], t.tolerance, t.softness);
            }
            LayerPreview::Adjust(adjustment) => adjustment.apply(image),
            LayerPreview::Fade(fade) => fade.apply(image),
            // Shown once computed, never applied here.
            LayerPreview::Filter(_) => {}
        }
    }
}

/// Outline segment (canvas coordinates).
type Edge = [(i64, i64); 2];

/// Contents of the Fill… window, like Photoshop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FillContent {
    Foreground,
    Background,
    Color,
    ContentAware,
    Pattern,
    Black,
    Gray,
    White,
}

impl FillContent {
    const ALL: [FillContent; 8] = [
        FillContent::Foreground,
        FillContent::Background,
        FillContent::Color,
        FillContent::ContentAware,
        FillContent::Pattern,
        FillContent::Black,
        FillContent::Gray,
        FillContent::White,
    ];

    fn label(self) -> String {
        match self {
            FillContent::Foreground => t!("app-fill-foreground"),
            FillContent::Background => t!("app-fill-background"),
            FillContent::Color => t!("app-fill-color"),
            FillContent::ContentAware => t!("retouch-content-aware"),
            FillContent::Pattern => t!("pattern8-pattern"),
            FillContent::Black => t!("app-fill-black"),
            FillContent::Gray => t!("app-fill-gray"),
            FillContent::White => t!("app-fill-white"),
        }
    }
}

/// Settings of the Fill… window.
#[derive(Clone, Copy)]
struct FillDialog {
    content: FillContent,
    /// Color chosen for "Color…".
    color: Color32,
    opacity: f32,
    preserve_transparency: bool,
    /// Content-Aware: Color Adaptation.
    adapt: bool,
    /// Pattern: which one of the library.
    pattern: u64,
}

/// Settings of the Image Size window.
#[derive(Clone, Copy)]
struct ImageSizeDialog {
    width: u32,
    height: u32,
    keep_ratio: bool,
    filter: ResizeFilter,
}

/// Settings of the Canvas Size window. With `relative`, `width` and
/// `height` are what is added (or removed).
#[derive(Clone, Copy)]
struct CanvasSizeDialog {
    width: i64,
    height: i64,
    relative: bool,
    /// Where the current image stays: column and row, 0 to 2.
    anchor: (u8, u8),
    /// Color of the added area: `None` = transparent.
    extension: Option<FillContent>,
}

/// Settings of Image Rotation > Arbitrary.
#[derive(Clone, Copy)]
struct RotateDialog {
    angle: f32,
    clockwise: bool,
}

/// Windows that leave the keyboard to the app, except Esc (Cancel) and
/// Enter (OK).
#[derive(Clone, Copy)]
enum ToolWindow {
    Split,
    Transparency,
    Models,
    ColorRange,
    SelectMask,
    /// Help windows: Esc closes them, Enter isn't theirs.
    Shortcuts,
    Diagnostics,
}

impl ToolWindow {
    /// Id of its dialog (`DialogSpec`).
    fn id(self) -> &'static str {
        match self {
            ToolWindow::Split => "split",
            ToolWindow::Transparency => "transparency",
            ToolWindow::Models => "ai_models",
            ToolWindow::ColorRange => "color_range",
            ToolWindow::SelectMask => "select_mask",
            ToolWindow::Shortcuts => "shortcuts",
            ToolWindow::Diagnostics => "diagnostics",
        }
    }
}

/// Drag of a selection: starting point (canvas coordinates) and selection.
#[derive(Clone)]
struct SelectMove {
    from: Pos2,
    selection: Selection,
    /// Ctrl: the pixels move too (Alt: a copy of them). They are lifted at
    /// the first real move, into a floating layer: its id and starting offset.
    pixels: Option<bool>,
    floating: Option<(u64, (i64, i64))>,
    /// The pointer went further than for a click.
    moved: bool,
    /// Offset of the selection shown.
    by: (i64, i64),
}

/// Settings of "Make a color transparent".
#[derive(Clone, Copy, PartialEq)]
struct Transparency {
    color: Color32,
    tolerance: f32,
    softness: f32,
    /// A click on the image picks the color.
    picking: bool,
    /// Result shown on the layer while the window is open.
    preview: bool,
}

impl Action {
    /// Actions that change the active layer's pixels with no result to see
    /// if it is hidden: refused then (filters say it themselves).
    fn paints_active(self) -> bool {
        matches!(
            self,
            Action::FillPrimary
                | Action::FillPrimaryKeep
                | Action::FillSecondary
                | Action::FillSecondaryKeep
                | Action::FillDialog
                | Action::ContentAwareFill
                | Action::MakeTransparent
                | Action::Adjust(_)
                | Action::AutoAdjust(_)
                | Action::Desaturate
                | Action::ClearSelection
                | Action::Cut
                | Action::LayerViaCut
                | Action::Stroke
        )
    }

    /// Actions that change a text or shape layer's pixels: it is
    /// rasterized first, which is asked.
    fn rasterizes_active(self) -> bool {
        matches!(
            self,
            Action::Cut
                | Action::ClearSelection
                | Action::LayerViaCut
                | Action::FillPrimary
                | Action::FillPrimaryKeep
                | Action::FillSecondary
                | Action::FillSecondaryKeep
                | Action::AutoAdjust(_)
        )
    }

    /// Actions that modify the active layer: refused if it is locked.
    /// (Delete Layer isn't: a lock keeps the pixels and the position, not
    /// the layer.)
    fn modifies_active(self) -> bool {
        matches!(
            self,
            Action::Cut
                | Action::LayerViaCut
                | Action::Desaturate
                | Action::ClearSelection
                | Action::FillPrimary
                | Action::FillPrimaryKeep
                | Action::ContentAwareFill
                | Action::FillSecondaryKeep
                | Action::FillSecondary
                | Action::MakeTransparent
                | Action::Adjust(_)
                | Action::AutoAdjust(_)
                | Action::Fade
                | Action::Stroke
                | Action::Filter(_)
                | Action::LastFilter
                | Action::CameraRawFilter
                | Action::Liquify
                | Action::Split
                | Action::CenterElement
                | Action::MergeDown
                | Action::Ungroup
                | Action::ToggleClipping
                | Action::AddMask(_)
                | Action::DeleteMask
                | Action::ApplyMask
                | Action::ToggleMaskEnabled
                | Action::ToggleMaskLink
                | Action::InvertMask
                | Action::LayerStyle(_)
                | Action::ClearLayerStyle
                | Action::Transform(_)
                | Action::Rasterize
        )
    }

    /// Of those, the actions that edit the target (see
    /// `Document::target_layer`): the Quick Mask in Quick Mask Mode.
    fn edits_target(self) -> bool {
        matches!(
            self,
            Action::Cut
                | Action::Desaturate
                | Action::ClearSelection
                | Action::FillPrimary
                | Action::FillPrimaryKeep
                | Action::ContentAwareFill
                | Action::FillSecondaryKeep
                | Action::FillSecondary
                | Action::MakeTransparent
                | Action::Adjust(_)
                | Action::AutoAdjust(_)
                | Action::Fade
                | Action::Stroke
                | Action::Filter(_)
                | Action::LastFilter
                | Action::CameraRawFilter
                | Action::Liquify
                | Action::Transform(_)
        )
    }

    /// Actions that first apply what is being prepared (transform frame,
    /// canvas…). The others leave it in place or handle it themselves.
    fn commits_pending(self) -> bool {
        !matches!(
            self,
            Action::Copy
                | Action::CopyMerged
                | Action::SelectAll
                | Action::Deselect
                | Action::Reselect
                | Action::InvertSelection
                | Action::SelectSubject
                | Action::Fit
                | Action::ActualSize
                | Action::ZoomIn
                | Action::ZoomOut
                | Action::Undo
                | Action::Redo
                | Action::Tool(_)
                | Action::Open
                | Action::NewDocument
                | Action::Quit
                | Action::Save
                | Action::SaveAs
                | Action::ExportAs
                | Action::SetLanguage(_)
                | Action::AiModels
                | Action::View(_)
                | Action::Swatches
                | Action::History
                | Action::Channels
                | Action::Transform(_)
                | Action::Paths
                | Action::Automate(actions_panel::Command::Panel)
                | Action::Color(
                    color_ui::Command::ProofColors
                        | color_ui::Command::GamutWarning
                        | color_ui::Command::Settings
                )
                | Action::Workspace(_)
        )
    }
}

/// Image adjustment in the menus: kind, context menu icon, shortcut.
struct AdjustEntry {
    kind: AdjustKind,
    icon: &'static str,
    shortcut: Option<&'static KeyboardShortcut>,
}

impl AdjustEntry {
    /// Menu label: the window title followed by "…".
    fn label(&self) -> String {
        match self.kind {
            AdjustKind::Invert => self.kind.title(),
            _ => format!("{}…", self.kind.title()),
        }
    }
}

/// The adjustments, in the order of Photoshop's Adjustments menu.
const ADJUSTMENTS: [AdjustEntry; 15] = [
    AdjustEntry {
        kind: AdjustKind::BrightnessContrast,
        icon: icon::SUN,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::Levels,
        icon: icon::CHART_BAR,
        shortcut: Some(&SHORTCUT_LEVELS),
    },
    AdjustEntry {
        kind: AdjustKind::Curves,
        icon: icon::WAVE_SINE,
        shortcut: Some(&SHORTCUT_CURVES),
    },
    AdjustEntry {
        kind: AdjustKind::Exposure,
        icon: icon::APERTURE,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::Vibrance,
        icon: icon::DROP,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::HueSaturation,
        icon: icon::PALETTE,
        shortcut: Some(&SHORTCUT_HUE_SATURATION),
    },
    AdjustEntry {
        kind: AdjustKind::ColorBalance,
        icon: icon::SLIDERS_HORIZONTAL,
        shortcut: Some(&SHORTCUT_COLOR_BALANCE),
    },
    AdjustEntry {
        kind: AdjustKind::BlackWhite,
        icon: icon::CIRCLE_HALF_TILT,
        shortcut: Some(&SHORTCUT_BLACK_WHITE),
    },
    AdjustEntry {
        kind: AdjustKind::PhotoFilter,
        icon: icon::APERTURE,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::ChannelMixer,
        icon: icon::FADERS,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::Invert,
        icon: icon::SWAP,
        shortcut: Some(&SHORTCUT_INVERT),
    },
    AdjustEntry {
        kind: AdjustKind::Posterize,
        icon: icon::STAIRS,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::Threshold,
        icon: icon::CIRCLE_HALF,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::GradientMap,
        icon: icon::GRADIENT,
        shortcut: None,
    },
    AdjustEntry {
        kind: AdjustKind::SelectiveColor,
        icon: icon::PALETTE,
        shortcut: None,
    },
];

/// Menu entry: label, enabled, displayed shortcut, action.
enum MenuEntry {
    Item(String, bool, Option<&'static KeyboardShortcut>, Action),
    Separator,
    /// Submenu.
    Submenu(String, Vec<MenuEntry>),
    /// One of several exclusive options, checked if selected.
    Choice(String, bool, Action),
    /// On / off option: label, enabled, checked, displayed shortcut, action.
    Check(
        String,
        bool,
        bool,
        Option<&'static KeyboardShortcut>,
        Action,
    ),
    /// An option shown but never available: label, why (its tooltip).
    Unavailable(String, String),
}

/// Image adjustment window: the current adjustment and, for color balance,
/// the tonal range shown (0 shadows, 1 midtones, 2 highlights); for levels
/// and curves, the channel (0 RGB, 1 red, 2 green, 3 blue).
#[derive(Clone)]
struct AdjustDialog {
    adjustment: Adjustment,
    range: usize,
    /// Selected curve point.
    point: Option<usize>,
    /// Result shown on the layer while the window is open.
    preview: bool,
}

/// What waits for the answer to "Save changes?".
#[derive(Clone, Copy)]
enum Confirm {
    Close,
    CloseDocument,
}

impl AtelierApp {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>) -> Self {
        ui_kit::install(&cc.egui_ctx);
        file_dialog::set_parent(cc);
        crate::system::set_context(&cc.egui_ctx);
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            doc: None,
            parked: Vec::new(),
            downloads: downloads::Downloads::default(),
            active_tab: 0,
            thumbs: HashMap::new(),
            layer_list_view: (0.0, 0.0),
            stroke_dirty: None,
            tool: Tool::Transform,
            primary: Color32::BLACK,
            secondary: Color32::WHITE,
            colors: color_picker::Colors::load(),
            rulers: rulers::Rulers::load(),
            sel: Default::default(),
            brush_size: 12.0,
            // 32 out of 255, Photoshop's default.
            bucket_tolerance: 32.0 / 255.0,
            bucket_contiguous: true,
            layer_set: Vec::new(),
            selection: None,
            marquee: None,
            marquee_preview: None,
            select_mode: SelectMode::Replace,
            wand_tolerance: 32.0 / 255.0,
            wand_contiguous: true,
            wand_all_layers: false,
            lasso: None,
            last_view: None,
            view_turn: Default::default(),
            rotate_view: Default::default(),
            lasso_width: 10.0,
            lasso_frequency: 57.0,
            edges: Default::default(),
            subject_job: None,
            subject_waiting: None,
            model_prompt: None,
            after_download: Vec::new(),
            models_window: None,
            object_select: Default::default(),
            group_tool: HashMap::new(),
            tool_brushes: Vec::new(),
            select_move: None,
            selection_outline: None,
            fill_dialog: None,
            patterns: Default::default(),
            image_size: None,
            canvas_size: None,
            rotate_dialog: None,
            last_selection: None,
            last_paint: None,
            last_lock: Default::default(),
            last_digit: None,
            focus_name: false,
            typing: false,
            paste_chord: PasteChord::default(),
            swallowed_press: false,
            session_saved: None,
            focus_at_end: None,
            last_copy: None,
            layer_clip: None,
            cut_key: false,
            hardness: 0.8,
            opacity: 1.0,
            stroke: None,
            paint: Default::default(),
            retouch: Default::default(),
            vector: Default::default(),
            canvas_rect: None,
            transform_rect: None,
            transform_angle: 0.0,
            rotate_drag: None,
            free_transform: false,
            keep_ratio: true,
            fit_canvas: false,
            resize_filter: ResizeFilter::Lanczos,
            drag: None,
            layer_drag: None,
            list_drag: None,
            snap_targets: None,
            guides: Snap::default(),
            snap_off: false,
            space_pan: false,
            canvas_edit_held: false,
            popup_press: false,
            auto_select: false,
            show_transform_controls: false,
            crop_draw: None,
            crop_confirm: None,
            crop: Default::default(),
            alt_nudge_copied: false,
            menu_layers: Vec::new(),
            prop_session: None,
            confirm: None,
            psd_ask: None,
            open_anyway: None,
            opening: None,
            saving: None,
            reads_queued: Default::default(),
            flatten_confirm: false,
            palette: Default::default(),
            recent: crate::recent::Recent::load(),
            export: None,
            export_settings: Default::default(),
            dropped: Vec::new(),
            transparency: None,
            adjust: None,
            filters: Default::default(),
            camera_raw: Default::default(),
            pdf_import: Default::default(),
            svg_import: Default::default(),
            svg_export: Default::default(),
            image_trace: Default::default(),
            type_path: Default::default(),
            liquify: Default::default(),
            preview_shown: None,
            histogram: None,
            histogram_job: None,
            below_histogram: Default::default(),
            text_engine: None,
            type_tool: Default::default(),
            font_filter: String::new(),
            split_open: false,
            split_gap: 12,
            split_preview: None,
            vop: Default::default(),
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit_pending: Some(1.0),
            hover_pixel: None,
            status: Default::default(),
            status_seen: 0,
            status_since: 0.0,
            title: String::new(),
            canvas_view: None,
            lifted: None,
            blend_preview: None,
            mask_view: false,
            panel_editor: (0, 0, None),
            layer_style: None,
            xform: Default::default(),
            actions: Default::default(),
            automate: Default::default(),
            color: color_ui::ColorUi::load(),
            smart: Default::default(),
            artboards: Default::default(),
            new_doc: Default::default(),
            workspace: Default::default(),
            diagnostics: Default::default(),
            // Tests never write recovery files (unless one asks).
            recovery: match cfg!(test) {
                true => Default::default(),
                false => recovery_ui::Recovery::start(&crate::document::recovery::root()),
            },
            history: Default::default(),
            measure: Default::default(),
            info: Default::default(),
            hist_panel: Default::default(),
            navigator: Default::default(),
            channels: Default::default(),
            updates: Default::default(),
        };
        app.load_session();
        if let Some(notice) = app.colors.swatches.notice.take() {
            app.report_warning(notice);
        }
        app.color.watch_monitor(file_dialog::hwnd(), &cc.egui_ctx);
        if let Some(path) = path {
            app.open_path(&path);
        }
        app
    }

    fn set_tool(&mut self, tool: Tool) {
        // A view tool changes nothing: what is being prepared stays.
        if tool != self.tool && tool.only_views() && self.view_tool_keeps_pending() {
            self.rotate_view.over = Some(tool);
            self.group_tool.insert(tool.group(), tool);
            return;
        }
        self.rotate_view.over = None;
        if tool != self.tool && self.crop_asks(canvas::CropThen::Tool(tool)) {
            return;
        }
        if tool != self.tool {
            // A large transform goes on aside: the tool changes at once.
            if !self.commit_pending_aside() {
                self.commit_pending();
            }
            self.switch_tool(tool);
        }
        self.group_tool.insert(tool.group(), tool);
    }

    /// Makes `tool` the current one, with nothing left to apply.
    fn switch_tool(&mut self, tool: Tool) {
        let (size, hardness) = (self.brush_size, self.hardness);
        match self.tool_brushes.iter_mut().find(|b| b.0 == self.tool) {
            Some(b) => (b.1, b.2) = (size, hardness),
            None => self.tool_brushes.push((self.tool, size, hardness)),
        }
        if let Some(&(_, size, hardness)) = self.tool_brushes.iter().find(|b| b.0 == tool) {
            (self.brush_size, self.hardness) = (size, hardness);
        }
        self.tool = tool;
        self.retouch.forget_composites();
        // Gestures of the previous tool don't resume when it comes back.
        self.lasso = None;
        self.edges.cancel_click();
        self.marquee = None;
        self.marquee_preview = None;
        self.sel.free_lasso = None;
        self.object_select.cancel_press();
    }

    /// The tool a group's slot shows: the current one if it belongs to the
    /// group, otherwise the group's last used tool.
    fn group_shown(&self, group: usize) -> Tool {
        let tools = Tool::GROUPS[group];
        if tools.contains(&self.shown_tool()) {
            return self.shown_tool();
        }
        self.group_tool.get(&group).copied().unwrap_or(tools[0])
    }

    /// Tool for a press of `pressed`'s key, like Photoshop: the key gives
    /// the last used tool of its group, Shift + the key the next one.
    fn tool_for_key(&self, pressed: Tool, shift: bool) -> Tool {
        let index = pressed.group();
        // The tools of the group with that key (not the anchor point
        // tools); with the tools without a key when it is the only one
        // with it (Eraser, then Scissors and Knife).
        let tools = Tool::GROUPS[index];
        let keyed = tools
            .iter()
            .filter(|t| t.shortcut() == pressed.shortcut())
            .count();
        let group: Vec<Tool> = tools
            .iter()
            .copied()
            .filter(|t| {
                t.shortcut() == pressed.shortcut() || (keyed == 1 && t.shortcut().is_none())
            })
            .collect();
        let last = self
            .group_tool
            .get(&index)
            .copied()
            .filter(|t| group.contains(t))
            .unwrap_or(group[0]);
        if !shift || group.len() < 2 {
            return last;
        }
        let i = group.iter().position(|&t| t == last).unwrap_or(0);
        group[(i + 1) % group.len()]
    }

    fn select_layer(&mut self, index: usize) {
        if self
            .doc
            .as_ref()
            .is_some_and(|d| d.active != index && index < d.layers.len())
        {
            self.commit_pending_but_crop();
            self.mask_view = false;
            if let Some(doc) = &mut self.doc {
                doc.active = index;
            }
        }
    }

    /// Applies what is being prepared (canvas, move…), done when it
    /// returns: whatever comes next works with the result.
    /// Esc, on the contrary, gives it up.
    fn commit_pending(&mut self) {
        self.apply_pending(true);
    }

    /// [`Self::commit_pending`] before a change of the active layer or of
    /// the layers' order: a crop box stays drawn (it is about the whole
    /// image), and nothing else can be pending with it.
    fn commit_pending_but_crop(&mut self) {
        if !self.crop_box_pending() {
            self.commit_pending();
        }
    }

    /// [`Self::reset_pending`], a crop box kept.
    fn reset_pending_but_crop(&mut self) {
        let crop = self.canvas_rect.filter(|_| self.crop_box_pending());
        let angle = self.crop.angle;
        self.reset_pending();
        self.canvas_rect = crop;
        self.crop.angle = crop.map_or(0.0, |_| angle);
    }

    /// Enter: applies what is being prepared; a large transform may still
    /// be computed on another thread when it returns (see
    /// `transform_window`).
    fn apply_pending(&mut self, wait: bool) {
        self.commit_text();
        self.finish_stroke();
        self.apply_crop_box();
        if self.transform_rect.is_some() {
            self.apply_transform();
        }
        if wait {
            self.wait_transform();
        }
        self.finish_select_move();
        self.apply_selection_transform();
        self.reset_pending();
    }

    /// Drops what is being prepared.
    fn reset_pending(&mut self) {
        self.canvas_rect = None;
        self.crop.reset_box();
        self.sel.transform = None;
        self.reset_transform();
        self.layer_drag = None;
        self.xform.quick.clear(true);
    }

    /// Drops the transform being prepared by the Move tool.
    fn reset_transform(&mut self) {
        self.transform_rect = None;
        self.transform_angle = 0.0;
        self.rotate_drag = None;
        self.free_transform = false;
        self.drag = None;
        self.cancel_transform_extras();
    }

    /// Ends the selection move in progress where it is: lifted pixels are
    /// dropped back onto their layer.
    fn finish_select_move(&mut self) {
        let Some(m) = self.select_move.take() else {
            return;
        };
        let floating = m.floating.is_some();
        if let (Some((id, _)), Some(doc)) = (m.floating, &mut self.doc) {
            doc.drop_floating(id);
        }
        if let Some(canvas) = self.doc.as_ref().map(Document::full_rect) {
            self.selection = self.selection.take().and_then(|s| s.within(canvas));
        }
        if floating || !m.moved {
            // Moved with its pixels: in their step.
            self.sync_selection();
        } else {
            self.commit_selection(Some(t!("hist3-move-selection")));
        }
    }

    /// Ctrl+Z during a selection move: everything goes back to how it was
    /// before it. Returns `false` if no move was in progress.
    fn cancel_select_move(&mut self) -> bool {
        let Some(m) = self.select_move.take() else {
            return false;
        };
        if let (Some((id, _)), Some(doc)) = (m.floating, &mut self.doc)
            && doc.drop_floating(id)
        {
            // The lift's step.
            doc.undo();
        }
        self.selection = Some(m.selection);
        self.sync_selection();
        true
    }

    /// Records the state before a property edit. With a key (layer,
    /// property), a series of edits of the same property counts as a single
    /// undo step, as long as nothing else has been recorded in between;
    /// without a key, every edit counts.
    fn record_change(&mut self, name: String, key: Option<(u64, &'static str)>) {
        // Anything but the text itself (a Layers panel change) ends a text
        // being typed first: Esc can then only give up the typing.
        if key.is_none_or(|(_, prop)| prop != "text") {
            self.commit_text();
        }
        // A file being placed is placed first (its transform applied, one
        // step): a step recorded in between would leave the place and its
        // transform apart, and Esc unable to take it back.
        if self.placing_file().is_some() && self.transform_pending() {
            self.apply_transform();
            self.wait_transform();
        }
        // A selection still being computed lands first: the steps stay in
        // the order they were made.
        self.wait_select_job();
        let Some(doc) = &mut self.doc else { return };
        let same_series = key.is_some()
            && self
                .prop_session
                .is_some_and(|(k, step)| Some(k) == key && step == doc.history_step());
        if same_series {
            doc.mark_modified();
        } else {
            doc.checkpoint(name);
            self.prop_session = key.map(|k| (k, doc.history_step()));
        }
    }

    /// Arrow keys, like Photoshop: with a selection tool, they nudge the
    /// selection outline (Ctrl: the selected pixels); with the Move and Crop
    /// tools, the selected elements (or the frame being prepared by the Move
    /// tool); with the other tools, only with Ctrl (the Move tool's key).
    fn nudge(&mut self, (dx, dy): (i64, i64)) {
        // A selection still being computed (a big marquee just drawn, a
        // Modify) is the one moved, and the layers it may change are the
        // ones moved.
        self.wait_select_job();
        if self.vector_nudge((dx, dy)) {
            return;
        }
        let ctrl = self.ctx.input(|i| i.modifiers.command);
        let selecting = self.tool.selects();
        if selecting && let Some(selection) = self.selection.clone() {
            self.nudge_selection(selection, (dx, dy), ctrl);
            return;
        }
        if !ctrl && !matches!(self.tool, Tool::Transform | Tool::Canvas) {
            return;
        }
        // The Move tool with a selection moves its pixels, as its drag does
        // (Alt: the first arrow of the series moves a copy).
        if self.tool == Tool::Transform
            && self.transform_rect.is_none()
            && let Some(selection) = self.selection.clone()
            && self
                .doc
                .as_ref()
                .is_some_and(|d| d.active_layer().paintable() && !d.mask_targeted())
        {
            let alt = self.ctx.input(|i| i.modifiers.alt);
            if alt && !self.alt_nudge_copied {
                self.alt_nudge_copied = true;
                self.nudge_selection_copy(selection, (dx, dy));
            } else {
                self.nudge_selection(selection, (dx, dy), true);
            }
            return;
        }
        if self.tool == Tool::Transform
            && let Some(r) = self.transform_rect
        {
            let before = self.snapshot();
            self.transform_rect = Some(r.translate(vec2(dx as f32, dy as f32)));
            self.nudge_transform(vec2(dx as f32, dy as f32));
            self.transform_edited(before, Some("nudge"));
            return;
        }
        // The quick mask moves, whatever the layer's lock.
        if self.in_quick_mask() {
            return self.nudge_quick_mask((dx, dy));
        }
        if self.doc.is_none() || self.refuse_position_locked() {
            return;
        }
        // Nothing seen moves (several layers selected: the others do).
        if self.selected_indices().len() < 2 && self.refuse_hidden_layer() {
            return;
        }
        // Move tool, Alt: the first arrow of the series moves a copy.
        let alt = self.ctx.input(|i| i.modifiers.alt);
        let mut copied = None;
        if alt && self.tool == Tool::Transform && !self.alt_nudge_copied {
            self.alt_nudge_copied = true;
            // Every selected layer, like the Alt+drag.
            let active = self.doc.as_ref().map_or(0, |d| d.active);
            copied = self.doc.as_ref().map(Document::history_mark);
            self.duplicate_selected(active);
        }
        let id = self
            .doc
            .as_ref()
            .map(|d| d.active_layer().id)
            .unwrap_or_default();
        let indices = self.selected_indices();
        self.record_change(t!("xchg-hist-move"), Some((id, "position")));
        let copies_name = self.copies_step_name();
        let Some(doc) = &mut self.doc else { return };
        // The copies and their move: one step, like the Alt+drag (the
        // arrows of the series go on in it).
        if let Some(mark) = copied {
            doc.join_since(mark);
            doc.rename_last_step(copies_name);
            self.prop_session = Some(((id, "position"), doc.history_step()));
        }
        // With their groups' layers and the layers linked to them.
        let mut moved: Vec<usize> = indices.iter().flat_map(|&i| doc.moving_with(i)).collect();
        moved.sort_unstable();
        moved.dedup();
        let ids: Vec<u64> = moved.iter().map(|&i| doc.layers[i].id).collect();
        for i in moved {
            let free = doc.can_move(i);
            let layer = &mut doc.layers[i];
            if free {
                layer.offset.0 += dx;
                layer.offset.1 += dy;
            }
        }
        self.artboards_after_move(&ids);
        let Some(doc) = &self.doc else { return };
        let layer = doc.active_layer();
        let (x, y) = layer.offset;
        self.status.set(t!(
            "canvas-status-layer-moved",
            name = layer.name.as_str(),
            x = signed(x as f32),
            y = signed(y as f32)
        ));
    }

    /// Alt+arrow with the Move tool and a selection: a copy of the selected
    /// pixels moves by `d`, in one step.
    fn nudge_selection_copy(&mut self, selection: Selection, d: (i64, i64)) {
        let Some(canvas) = self.doc.as_ref().map(Document::full_rect) else {
            return;
        };
        let Some(moved) = selection.moved(d.0, d.1, canvas) else {
            return;
        };
        if !self.can_lift() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Some(id) = doc.lift_region(&selection, true) else {
            self.status_cannot(t!("status-selection-empty"));
            return;
        };
        let layer = doc.active_layer_mut();
        layer.offset = (layer.offset.0 + d.0, layer.offset.1 + d.1);
        doc.drop_floating(id);
        self.selection = Some(moved);
        self.sync_selection();
    }

    /// Eyedropper: color shown under the pointer → foreground (or background).
    fn pick_color(&mut self, at: Pos2, to_background: bool) {
        let Some(doc) = &self.doc else { return };
        let Some([r, g, b, _]) = doc.color_at(at.x.floor() as i64, at.y.floor() as i64) else {
            self.status_cannot(t!("status-no-color"));
            return;
        };
        // Like Photoshop: the picked color is always opaque.
        let color = Color32::from_rgb(r, g, b);
        let hex = hex_color([r, g, b]);
        if to_background {
            self.secondary = color;
            self.status.set(t!("status-background-color", hex = hex));
        } else {
            self.primary = color;
            self.status.set(t!("status-foreground-color", hex = hex));
        }
    }

    /// Image size: everything is scaled, then the texts are rendered again
    /// at their new font size, to stay sharp.
    fn apply_image_size(&mut self, d: ImageSizeDialog) {
        self.commit_pending();
        self.record_image_size(d);
        let Some(doc) = &mut self.doc else { return };
        if !doc.resize_image(d.width, d.height, d.filter.filter()) {
            return;
        }
        self.rerender_texts();
        self.resize_filter = d.filter;
        // The selection's coordinates no longer make sense.
        self.forget_selection();
        self.status.set(t!("status-image-size", width = d.width, height = d.height));
        self.fit_pending = Some(1.0);
        self.reset_pending();
    }

    /// Fills the active layer (inside the selection if there is one).
    fn fill(&mut self, color: Color32, which: &str, opacity: f32, preserve: bool) {
        let Some(doc) = &mut self.doc else { return };
        let selection = self.selection.as_ref();
        if doc.fill_active(color.to_srgba_unmultiplied(), selection, opacity, preserve) {
            doc.mark_fade();
            self.status.set(t!(
                "status-filled",
                name = doc.active_layer().name.as_str(),
                content = which
            ));
            self.reset_pending();
        } else {
            // Nothing changed: a Fade after it has nothing to fade.
            doc.mark_fade_nothing();
        }
    }

    /// Drops the selection, keeping it for Reselect.
    /// (Its step is recorded by the caller, see `commit_selection`.)
    fn deselect(&mut self) {
        if let Some(sel) = self.selection.take() {
            self.last_selection = Some(sel);
        }
    }

    /// The canvas coordinates changed: the selection, and the one kept for
    /// Reselect, no longer apply (part of the change's step: undoing it
    /// brings the selection back).
    fn forget_selection(&mut self) {
        self.selection = None;
        self.last_selection = None;
        self.sync_selection();
    }

    /// Selects the visible pixels of a layer (Ctrl + click on its thumbnail).
    /// Shift: add to the selection, Alt: subtract, both: intersect.
    fn select_layer_pixels(&mut self, i: usize, modifiers: Modifiers) {
        let Some(doc) = &self.doc else { return };
        let layer = &doc.layers[i];
        let image = layer.flat_image();
        let alpha = image::GrayImage::from_fn(image.width(), image.height(), |x, y| {
            image::Luma([image.get_pixel(x, y).0[3]])
        });
        let found =
            Selection::from_mask(&alpha, layer.offset).and_then(|s| s.within(doc.full_rect()));
        if found.is_none() {
            self.status_cannot(t!("status-no-visible-pixel"));
            return;
        }
        let mode = self.load_mode(modifiers.shift, modifiers.alt);
        self.sel.step_name = Some(select_menu::step_label(t!("sel-menu-load")));
        self.apply_selection(found, mode);
    }

    /// Indices of the selected layers (at least the active layer).
    fn selected_indices(&self) -> Vec<usize> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let active_id = doc.active_layer().id;
        if !self.layer_set.contains(&active_id) {
            return vec![doc.active];
        }
        (0..doc.layers.len())
            .filter(|&i| self.layer_set.contains(&doc.layers[i].id))
            .collect()
    }

    /// Click in the list: alone (single selection), Ctrl (add/remove),
    /// Shift (range from the active layer).
    fn click_layer(&mut self, i: usize, modifiers: egui::Modifiers) {
        // A large transform being applied: the click once it lands.
        if self.commit_pending_aside() {
            return self.after_transform(move |app| app.click_layer(i, modifiers));
        }
        let current = self.selected_indices();
        let Some(doc) = &self.doc else { return };
        let id = doc.layers[i].id;
        if modifiers.command {
            let mut ids: Vec<u64> = current.iter().map(|&j| doc.layers[j].id).collect();
            if let Some(pos) = ids.iter().position(|&x| x == id) {
                if ids.len() > 1 {
                    ids.remove(pos);
                    if i == doc.active {
                        let next = (0..doc.layers.len())
                            .rev()
                            .find(|&j| ids.contains(&doc.layers[j].id));
                        self.layer_set = ids;
                        if let Some(next) = next {
                            self.select_layer(next);
                        }
                        return;
                    }
                }
            } else {
                ids.push(id);
            }
            self.layer_set = ids;
            self.select_layer(i);
        } else if modifiers.shift {
            let (a, b) = (doc.active.min(i), doc.active.max(i));
            self.layer_set = (a..=b).map(|j| doc.layers[j].id).collect();
        } else {
            self.layer_set = vec![id];
            self.select_layer(i);
        }
    }

    fn active_locked(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.is_locked(d.active))
    }

    /// The Move tool and Free Transform can't move the active layer, which
    /// is locked; in Quick Mask Mode they move the mask, which the lock
    /// doesn't protect.
    fn transform_locked(&self) -> bool {
        !self.in_quick_mask() && self.doc.as_ref().is_some_and(|d| !d.can_move(d.active))
    }

    /// Before an edit of the target (see `Document::target_layer`): in
    /// Quick Mask Mode it is the mask, which the layer's lock doesn't
    /// protect; otherwise as `refuse_if_locked`.
    fn refuse_if_target_locked(&mut self) -> bool {
        if self.doc.as_ref().is_some_and(|d| d.quick_mask().is_some()) {
            return false;
        }
        self.refuse_if_locked() || self.refuse_pixels_locked()
    }

    /// If the active layer is locked, says so and returns `true`, Quick
    /// Mask Mode included (for what acts on the layer itself).
    fn refuse_if_locked(&mut self) -> bool {
        let Some(doc) = &self.doc else {
            return false;
        };
        let layer = doc.active_layer();
        let locked = doc.is_locked(doc.active);
        if locked {
            // Shown like the other refusals (see `status_failed`); a
            // locked group locks its layers.
            let m = match doc.locking_group(doc.active).filter(|_| !layer.locked) {
                Some(g) => tm!(
                    "tools6-status-group-locked",
                    name = layer.name.as_str(),
                    group = doc.layers[g].name.as_str()
                ),
                None => tm!("status-layer-is-locked", name = layer.name.as_str()),
            };
            self.status_refused(m);
        }
        locked
    }

    /// Bounds of what the selection selects of the canvas, if any.
    fn selection_bounds(&self) -> Option<crate::document::PixelRect> {
        let doc = self.doc.as_ref()?;
        self.selection.as_ref()?.bounds(doc.full_rect())
    }

    fn full_rect(&self) -> Option<Rect> {
        Some(to_rect(self.doc.as_ref()?.full_rect()))
    }

    /// Element handled by the Move tool: visible pixels of the active layer.
    /// (The layer caches its box as long as its pixels don't change.)
    fn transform_source(&self) -> Option<Rect> {
        if let Some(source) = self.transform_source_override() {
            return source;
        }
        let doc = self.doc.as_ref()?;
        let layer = doc.active_layer();
        // A Pattern Fill covers the canvas: its tile takes the transform.
        if matches!(layer.kind, LayerKind::Fill(Fill::Pattern(_))) {
            return Some(to_rect(doc.full_rect()));
        }
        if !layer.has_pixels() && !layer.is_group() {
            return None;
        }
        let bounds = doc.element_bounds(doc.active);
        Some(to_rect(bounds.unwrap_or(layer.rect())))
    }

    fn undo(&mut self) {
        self.finish_stroke();
        if self.cancel_select_move() {
            return;
        }
        // A transform or crop being prepared: only it is undone, like
        // Photoshop (it isn't in the history yet): Free Transform goes back
        // to before its last drag, and is cancelled once there is none.
        if self.transform_rect.is_some() || self.canvas_rect.is_some() {
            if self.transform_pending() && self.undo_transform_edit() {
                return;
            }
            self.reset_pending();
            return;
        }
        self.reset_pending();
        self.settle_selection();
        if self.doc.as_mut().is_some_and(Document::undo) {
            self.reset_pending();
            self.pull_selection();
        }
    }

    fn redo(&mut self) {
        self.finish_stroke();
        self.finish_select_move();
        // A transform or crop being prepared: only its own edits are
        // redone; the document's history waits until it is applied.
        if self.transform_rect.is_some() || self.canvas_rect.is_some() {
            if self.transform_pending() {
                self.redo_transform_edit();
            }
            return;
        }
        self.reset_pending();
        self.settle_selection();
        if self.doc.as_mut().is_some_and(Document::redo) {
            self.reset_pending();
            self.pull_selection();
        }
    }

    /// Merge Down, Merge Visible or Flatten Image.
    fn merge_layers(&mut self, action: Action) {
        let Some(doc) = &mut self.doc else { return };
        let merged = match action {
            Action::MergeDown => doc.merge_down(),
            Action::MergeVisible => doc.merge_visible(),
            _ => {
                doc.flatten_image();
                Ok(())
            }
        };
        let why = match merged {
            Ok(()) => {
                let name = doc.active_layer().name.clone();
                self.reset_pending();
                self.status.set(t!("status-layers-merged", name = name.as_str()));
                return;
            }
            Err(MergeError::Locked(i)) => return self.refuse_any_lock_of(i),
            Err(MergeError::TooLarge) => t!("doc-merge-too-large"),
            Err(MergeError::Nothing) if matches!(action, Action::MergeDown) => {
                t!("status-merge-down-failed")
            }
            Err(MergeError::Nothing) => t!("status-merge-visible-failed"),
        };
        self.status_cannot(why);
    }

    /// Ends the stroke in progress (the previous state was recorded at its
    /// start; a stroke that painted nothing gives that step up).
    fn finish_stroke(&mut self) {
        self.forget_stroke_copy();
        let Some(stroke) = self.stroke.take() else {
            return;
        };
        let _measured = crate::diag::timer(format!("Stroke end: {:?}", self.tool));
        // The healing tools finish their work (the Spot Healing Brush its own way).
        let Some(stroke) = self.finish_retouch(stroke) else {
            return;
        };
        if let Some(doc) = &mut self.doc {
            doc.hold_effects(false);
            // Covered pixels may come out the same (a transparent or
            // off-image clone source): no step then. The healing may reach
            // a little beyond the dabs.
            let margin = self.brush_size.ceil() as u32;
            let changed = stroke.painted() && stroke.changes(doc.active_layer().image(), margin);
            let origin = doc.target_layer().map(|l| l.offset);
            // A targeted mask gets its place back.
            doc.end_paint();
            if changed {
                // Fade blends where the dabs went (the healing reaches
                // beyond them: where it changed pixels).
                let heals = matches!(self.tool, Tool::HealingBrush | Tool::SpotHealing);
                match (stroke.covered().filter(|_| !heals), origin) {
                    (Some((mask, (x, y))), Some((ox, oy))) => {
                        doc.mark_fade_painted(mask, (ox + i64::from(x), oy + i64::from(y)));
                    }
                    _ => doc.mark_fade_changed(),
                }
            } else {
                doc.discard_step();
                self.stroke_dirty = None;
                if stroke.painted() && self.tool.clones() {
                    let sample = match self.tool {
                        Tool::CloneStamp => self.retouch.clone_sample,
                        _ => self.retouch.heal_sample,
                    };
                    self.status_cannot(t!("tools3-status-source-empty", sample = sample.label()));
                }
            }
        }
    }

    fn run(&mut self, action: Action) {
        let _measured = crate::diag::timer(format!("{action:?}"));
        // A transform still being computed lands first (and what was
        // asked for after it): the command works with its result.
        self.wait_transform();
        // A selection still being computed applies first: the command
        // works with it, as if it had been computed at once.
        self.wait_select_job();
        // A crop box drawn: whatever would apply it (or leave it, or export
        // without it) asks what becomes of it first, then goes on.
        if (action.commits_pending()
            || matches!(
                action,
                Action::Save
                    | Action::SaveAs
                    | Action::ExportAs
                    | Action::Transform(_)
                    | Action::Quit
            ))
            && self.crop_asks(canvas::CropThen::Run(action))
        {
            return;
        }
        // In Quick Mask Mode, only what edits the target edits the mask:
        // the rest acts on the layer, lock included.
        let refused = |app: &mut Self| match action.edits_target() {
            true => app.refuse_if_target_locked(),
            false => app.refuse_if_locked(),
        };
        // Cut without a selection takes the layers away, as Delete does.
        let pixels = !(matches!(action, Action::Cut) && self.copies_layers());
        if pixels && action.modifies_active() && refused(self) {
            return;
        }
        if pixels && action.modifies_active() && self.locks_refuse(action) {
            return;
        }
        if pixels && action.paints_active() && self.refuse_hidden_layer() {
            return;
        }
        if pixels && action.rasterizes_active() && self.rasterize_first(action) {
            return;
        }
        if action.commits_pending() {
            // A large transform applied on another thread: the command
            // once it lands, its indicator showing meanwhile.
            if self.commit_pending_aside() {
                return self.after_transform(move |app| app.run(action));
            }
            self.commit_pending();
        }
        let recorded = self.recorded_action(action);
        let before = self.doc.as_ref().map(|d| (d.uid(), d.history_step()));
        let recording = self.actions.recording_len();
        self.run_action(action);
        // Copied files pasted are placed: recorded as a Place once applied.
        let pasted_files = matches!(
            action,
            Action::Paste | Action::PasteInPlace | Action::PasteInto
        ) && self.placing_file().is_some();
        let recorded = recorded.filter(|_| !pasted_files);
        // Recorded once it did something, like Photoshop.
        match recorded {
            Some(command) => self.record_done(command, before),
            None => self.tell_unrecorded(action, recording, before),
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::Transform(cmd) => self.transform_command(cmd),
            // In Quick Mask Mode, the mask (as the Move tool moves it).
            Action::Align(op) if self.in_quick_mask() => self.align_quick_mask(op),
            Action::Align(op) => {
                let indices = self.selected_indices();
                // To the selection when there is one, like Photoshop.
                let to = self.selection_bounds();
                if let Some(doc) = &mut self.doc
                    && doc.align(&indices, op, to)
                {
                    self.reset_pending();
                }
            }
            Action::Copy if self.copies_layers() => {
                self.copy_layers();
            }
            Action::Copy => {
                self.copy_to_clipboard();
            }
            Action::Cut if self.copies_layers() => self.cut_layers(),
            Action::Cut => {
                // Part of the Cut: not recorded on its own.
                if self.selection.is_some() && self.copy_to_clipboard() {
                    // Under Lock Transparent Pixels, the background color
                    // takes their place.
                    let alpha = self.doc.as_ref().is_some_and(Document::alpha_locked);
                    let clear = if alpha {
                        Action::FillSecondaryKeep
                    } else {
                        Action::ClearSelection
                    };
                    let mark = self.doc.as_ref().map(Document::history_mark);
                    self.muted(|app| app.run(clear));
                    // It stays a Cut in the history, whatever took the place.
                    if let Some(doc) = &mut self.doc
                        && let Some(mark) = mark
                        && doc.steps_since(mark) > 0
                    {
                        doc.rename_last_step(t!("menu-edit-cut"));
                    }
                }
            }
            Action::SelectAll => {
                self.selection = self.doc.as_ref().map(|d| d.full_rect().into());
                self.commit_selection(Some(t!("hist3-select-all")));
            }
            Action::Deselect => {
                self.deselect();
                self.commit_selection(Some(t!("hist3-deselect")));
            }
            Action::Reselect => {
                if let (Some(sel), Some(doc)) = (self.last_selection.clone(), &self.doc) {
                    self.selection = sel.within(doc.full_rect());
                    self.commit_selection(Some(t!("hist3-reselect")));
                }
            }
            Action::ClearSelection => {
                if let (Some(sel), Some(doc)) = (&self.selection, &mut self.doc)
                    && doc.clear_region(sel)
                {
                    doc.mark_fade();
                    self.reset_pending();
                }
            }
            Action::LayerViaCut => {
                if let (Some(sel), Some(doc)) = (&self.selection, &mut self.doc) {
                    if doc.layer_via_cut(sel) {
                        self.reset_pending();
                    } else {
                        self.status_cannot(t!("status-selection-empty"));
                    }
                }
            }
            Action::StampVisible => {
                if let Some(doc) = &mut self.doc {
                    if doc.stamp_visible() {
                        self.reset_pending();
                    } else {
                        self.status_cannot(t!("input6-status-nothing-visible"));
                    }
                }
            }
            Action::Desaturate if self.smart_filters_apply() => self.refuse_on_smart(),
            Action::Desaturate | Action::Adjust(_) if self.refuse_empty_layer() => {}
            Action::Desaturate => {
                let selection = self.selection.as_ref();
                let gray = Adjustment::HueSaturation(HueSaturation {
                    hue: 0.0,
                    saturation: -1.0,
                    lightness: 0.0,
                    colorize: false,
                    ranges: Default::default(),
                });
                if let Some(doc) = &mut self.doc
                    && doc.adjust_active(&gray, selection)
                {
                    doc.rename_last_step(t!("input6-hist-desaturate"));
                    self.reset_pending();
                }
            }
            Action::AutoAdjust(mode) => self.start_auto(mode),
            Action::Fade => self.open_fade(),
            Action::Stroke => self.open_stroke(),
            Action::LayerFromSelection if self.selection.is_none() => self.run(Action::Duplicate),
            Action::LayerFromSelection => {
                if let (Some(sel), Some(doc)) = (&self.selection, &mut self.doc) {
                    if doc.layer_from_region(sel) {
                        self.reset_pending();
                    } else {
                        self.status_cannot(t!("status-selection-empty"));
                    }
                }
            }
            Action::CropToSelection => {
                if let Some(sel) = self.selection.clone().filter(|s| !s.inverted) {
                    self.apply_crop(crop_tool::CropPlan::plain(sel.rect));
                }
            }
            Action::Paste => self.paste_from_clipboard(files::PasteMode::Centered),
            Action::CopyMerged => {
                self.copy_merged();
            }
            Action::PasteInPlace => self.paste_from_clipboard(files::PasteMode::InPlace),
            Action::PasteInto => self.paste_from_clipboard(files::PasteMode::Into),
            // No settings: applied at once, like Photoshop.
            // Not on a smart object, like Photoshop.
            Action::Adjust(_) if self.smart_filters_apply() => {
                self.refuse_on_smart();
            }
            Action::Adjust(AdjustKind::Invert) => {
                let selection = self.selection.as_ref();
                if let Some(doc) = &mut self.doc
                    && doc.adjust_active(&Adjustment::Invert, selection)
                {
                    self.reset_pending();
                }
            }
            Action::Adjust(kind) => {
                if self.doc.is_some() {
                    self.adjust = Some(AdjustDialog {
                        adjustment: kind.initial(),
                        // Balance: open on the midtones.
                        range: usize::from(kind == AdjustKind::ColorBalance),
                        point: None,
                        preview: true,
                    });
                }
            }
            Action::MakeTransparent => {
                if self.doc.is_some() {
                    self.transparency = Some(dialogs::TRANSPARENCY_DEFAULT);
                }
            }
            Action::ToggleVisibility => self.toggle_visibility(),
            Action::ToggleLock => self.toggle_last_lock(),
            Action::Lock(kind) => self.toggle_lock_kind(kind),
            Action::Open => {
                if let Some(path) = self.pick_image(&t!("app-dialog-open-image")) {
                    self.open_path(&path);
                }
            }
            Action::CloseDocument => {
                if self.unsaved() {
                    self.confirm = Some(Confirm::CloseDocument);
                } else {
                    self.close_document();
                }
            }
            Action::Import => {
                if let Some(path) = self.pick_image(&t!("smart-menu-place-embedded")) {
                    self.place_path(&path, false);
                }
            }
            Action::SetLanguage(lang) => i18n::choose(lang),
            Action::AiModels => {
                self.models_window.get_or_insert_default();
                // Partial downloads left by a run stopped while downloading.
                std::thread::spawn(|| {
                    for model in crate::ai::models::Model::ALL {
                        model.remove_orphans();
                    }
                });
            }
            Action::Quit => {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Action::Save => self.save(),
            Action::SaveAs => self.save_as_dialog(),
            Action::ExportAs => self.open_export(self.export_settings.clone()),
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::Tool(tool) => self.set_tool(tool),
            Action::NewLayer
            | Action::Duplicate
            | Action::Delete
            | Action::Raise
            | Action::Lower => {
                // Every selected layer goes.
                let selected = self.selected_indices();
                let Some(doc) = &mut self.doc else { return };
                match action {
                    Action::NewLayer => doc.add_empty_layer(),
                    Action::Duplicate => doc.duplicate_active(),
                    Action::Delete => {
                        if doc.delete_layers(&selected) {
                            self.layer_set.clear();
                        } else {
                            self.status_cannot(t!("tools4-status-last-layer"));
                        }
                    }
                    Action::Raise => {
                        doc.move_active(true);
                    }
                    _ => {
                        doc.move_active(false);
                    }
                }
                self.reset_pending();
                // A deleted artboard no longer counts in the canvas.
                self.refit_artboards();
            }
            Action::FillPrimary
            | Action::FillSecondary
            | Action::FillPrimaryKeep
            | Action::FillSecondaryKeep => {
                let primary = matches!(action, Action::FillPrimary | Action::FillPrimaryKeep);
                let (color, which) = if primary {
                    (self.primary, t!("dialog-fill-with-foreground"))
                } else {
                    (self.secondary, t!("dialog-fill-with-background"))
                };
                let keep = matches!(action, Action::FillPrimaryKeep | Action::FillSecondaryKeep);
                self.fill(color, &which, 1.0, keep);
            }
            Action::FillDialog => {
                if self.doc.is_some() {
                    self.fill_dialog = Some(FillDialog {
                        content: FillContent::Foreground,
                        color: self.primary,
                        opacity: 1.0,
                        preserve_transparency: false,
                        adapt: true,
                        pattern: self.last_pattern().id,
                    });
                }
            }
            Action::ContentAwareFill => self.open_content_aware(),
            Action::DefinePattern => self.open_define_pattern(),
            Action::InvertSelection => {
                if let (Some(sel), Some(doc)) = (self.selection.take(), &self.doc) {
                    self.selection = Selection {
                        inverted: !sel.inverted,
                        ..sel
                    }
                    .within(doc.full_rect());
                    self.commit_selection(Some(t!("hist3-inverse")));
                }
            }
            Action::ImageSize => {
                if let Some(doc) = &self.doc {
                    self.image_size = Some(ImageSizeDialog {
                        width: doc.width(),
                        height: doc.height(),
                        keep_ratio: true,
                        filter: self.resize_filter,
                    });
                }
            }
            Action::CanvasSize => {
                if let Some(doc) = &self.doc {
                    self.canvas_size = Some(CanvasSizeDialog {
                        width: doc.width() as i64,
                        height: doc.height() as i64,
                        relative: false,
                        anchor: (1, 1),
                        extension: None,
                    });
                }
            }
            Action::RotateArbitrary => {
                if self.doc.is_some() {
                    // The Ruler's line says by how much.
                    let turn = self
                        .doc
                        .as_ref()
                        .and_then(|d| d.ruler)
                        .map_or(0.0, |m| m.straighten_angle());
                    self.rotate_dialog = Some(RotateDialog {
                        angle: turn.abs(),
                        clockwise: turn >= 0.0,
                    });
                }
            }
            Action::RotateCanvas(degrees) => self.rotate_canvas(degrees as f32),
            Action::Filter(kind) => self.open_filter(kind),
            Action::LastFilter => self.last_filter(),
            Action::CameraRawFilter => self.camera_raw_filter(None),
            Action::Liquify => self.open_liquify(),
            Action::FlipCanvas(horizontal) => self.start_flip(horizontal),
            Action::CropToElement | Action::CropToContent => {
                let Some(doc) = &self.doc else { return };
                let bounds = if matches!(action, Action::CropToElement) {
                    doc.element_bounds(doc.active)
                } else {
                    doc.content_bounds()
                };
                match bounds {
                    Some(b) if b == doc.full_rect() => {
                        self.status.set(if matches!(action, Action::CropToElement) {
                            t!(
                                "status-element-fills-canvas",
                                name = doc.active_layer().name.as_str()
                            )
                        } else {
                            t!("status-content-fills-canvas")
                        });
                    }
                    Some(b) => self.apply_crop(crop_tool::CropPlan::plain(b)),
                    None => self.status_cannot(t!("status-nothing-to-crop")),
                }
            }
            Action::CenterElement | Action::BringToFront | Action::SendToBack => {
                let Some(doc) = &mut self.doc else { return };
                let changed = match action {
                    Action::CenterElement => doc.center_active(),
                    Action::BringToFront => doc.move_active_to_end(true),
                    _ => doc.move_active_to_end(false),
                };
                if changed {
                    self.reset_pending();
                }
            }
            Action::NewGroup
            | Action::GroupLayers
            | Action::Ungroup
            | Action::ToggleClipping
            | Action::NewAdjustmentLayer(_)
            | Action::NewFillLayer(_)
            | Action::NewPatternFill
            | Action::AddMask(_)
            | Action::DeleteMask
            | Action::ApplyMask
            | Action::ToggleMaskEnabled
            | Action::ToggleMaskLink
            | Action::InvertMask
            | Action::MaskSelection
            | Action::LayerStyle(_)
            | Action::ClearLayerStyle
            | Action::LinkLayers
            | Action::BlendStep(_)
            | Action::SetBlend(_) => self.layer_action(action),
            Action::SelectSubject => self.find_subject(false),
            Action::RemoveBackground => self.find_subject(true),
            Action::Split => {
                self.split_open = self.doc.is_some();
            }
            // Like Photoshop, flattening asks before discarding hidden layers
            // (played, the step already says so: it flattens).
            Action::FlattenImage
                if !self.actions.playing()
                    && self.doc.as_ref().is_some_and(Document::has_hidden_layers) =>
            {
                self.flatten_confirm = true;
            }
            Action::MergeDown | Action::MergeVisible | Action::FlattenImage => {
                self.merge_layers(action);
            }
            // Around the center of the view.
            Action::ZoomIn => self.zoom_step(true, Pos2::ZERO, Pos2::ZERO),
            Action::ZoomOut => self.zoom_step(false, Pos2::ZERO, Pos2::ZERO),
            // Fit on Screen: small images are enlarged too, like Photoshop.
            Action::Fit => self.fit_pending = Some(MAX_ZOOM),
            Action::ActualSize => {
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
            }
            Action::View(command) => self.view_command(command),
            Action::Swatches => {
                self.colors.panel_open = workspace::toggle_panel(&mut self.workspace, Panel::Swatches);
            }
            Action::History => {
                self.history.open = workspace::toggle_panel(&mut self.workspace, Panel::History);
            }
            Action::Channels => {
                self.channels.open = workspace::toggle_panel(&mut self.workspace, Panel::Channels);
            }
            Action::Paths => {
                self.vector.panel.open = workspace::toggle_panel(&mut self.workspace, Panel::Paths);
            }
            Action::Path(command, dialog) => self.path_command(command, dialog),
            Action::Smart(command) => self.smart_command(command),
            Action::Rasterize => {
                if let Some(doc) = &mut self.doc
                    && doc.rasterize_active()
                {
                    self.status.set(t!(
                        "vector-status-rasterized",
                        name = doc.active_layer().name.as_str()
                    ));
                }
            }
            Action::Select(command) => self.select_command(command),
            Action::Automate(command) => self.automate_command(command),
            Action::NewDocument => self.new_document(),
            Action::Artboard(command) => self.artboard_command(command),
            Action::ExportSvg => self.export_svg(),
            Action::Color(command) => self.color_command(command),
            Action::Workspace(command) => self.workspace_command(command),
            Action::PathEdit(command) => self.path_edit_command(command),
            Action::VectorOps(command) => self.vector_ops_command(command),
            Action::ImageTrace => self.open_image_trace(),
            Action::TypePath(command) => self.type_path_command(command),
        }
    }

    fn apply_transform(&mut self) {
        let _measured = crate::diag::timer("Transform commit");
        self.record_transform();
        self.commit_placing();
        if self.apply_transform_extras() {
            return;
        }
        let Some(src) = self.transform_source() else {
            return;
        };
        let r = self.transform_rect.take().unwrap_or(src);
        self.free_transform = false;
        let angle = self.transform_angle;
        // Placed as previewed: the frame's edges rounded to pixels.
        let frame = round_rect(r);
        let (w, h) = (frame.width() as u32, frame.height() as u32);
        let (w, h) = (w.max(1), h.max(1));
        if !fits_max_dimension(vec2(w as f32, h as f32), angle) {
            self.status_cannot(t!("select-element-too-large", max = MAX_DIMENSION));
            self.reset_transform();
            return;
        }
        let Some(doc) = &self.doc else { return };
        let old_center = pos2(doc.width() as f32, doc.height() as f32) / 2.0;
        let moved = doc.active_layer().id;
        // A text stays editable: scaled, stretched or rotated, it is
        // rendered again with its new transformation.
        let text = doc.active_layer().text.is_some();
        let at = (frame.min.x as i64, frame.min.y as i64);
        if text {
            let (index, map) = (doc.active, type_tool::text_frame_map(src, frame, angle));
            if let Some(doc) = &mut self.doc {
                doc.checkpoint(t!("menu-edit-free-transform"));
            }
            self.transform_text(index, map);
        }
        let Some(doc) = &mut self.doc else { return };
        if text {
            if self.fit_canvas {
                let corners = [
                    frame.left_top(),
                    frame.right_top(),
                    frame.left_bottom(),
                    frame.right_bottom(),
                ];
                let turned = corners.map(|p| canvas::rotate_around(p, frame.center(), angle));
                doc.fit_canvas_to(to_pixel_rect(round_rect(Rect::from_points(&turned))));
            }
        } else {
            let place = Placement {
                at,
                size: (w, h),
                angle,
            };
            doc.transform_active(
                to_pixel_rect(src),
                place,
                self.resize_filter.filter(),
                self.fit_canvas,
            );
        }
        if frame != src || angle != 0.0 {
            self.remember_transform(src, frame, angle);
        }
        if !self.fit_canvas {
            self.artboards_after_move(&[moved]);
        }
        let turned = if angle != 0.0 {
            t!(
                "status-rotated",
                angle = i18n::short_decimal(f64::from(angle))
            )
        } else {
            String::new()
        };
        if self.fit_canvas {
            self.forget_selection();
            self.status.set(t!(
                "status-canvas-fit-element",
                width = w,
                height = h,
                rotated = turned
            ));
            self.after_geometry_change(frame.center() - old_center);
        } else {
            // Where the element is: the corner of its turned box.
            let corners = [
                frame.left_top(),
                frame.right_top(),
                frame.left_bottom(),
                frame.right_bottom(),
            ]
            .map(|p| canvas::rotate_around(p, frame.center(), angle));
            let corner = round_rect(Rect::from_points(&corners)).min;
            self.status.set(t!(
                "status-element-placed",
                width = w,
                height = h,
                x = corner.x as i64,
                y = corner.y as i64,
                rotated = turned
            ));
            // The canvas doesn't change: a crop frame being prepared stays.
            self.reset_transform();
        }
    }

    /// After a geometry change: keeps the content on screen where it was.
    /// `shift` is the move of the canvas center, in pixels.
    fn after_geometry_change(&mut self, shift: Vec2) {
        self.pan += shift * self.screen_zoom();
        self.reset_pending();
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match &self.doc {
            None => "Atelier".to_string(),
            Some(doc) => {
                let name = doc.display_name();
                let star = if doc.modified { "• " } else { "" };
                format!("{star}{name} — Atelier")
            }
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Next (or previous) zoom level, around the point `anchor`.
    fn zoom_step(&mut self, zoom_in: bool, anchor: Pos2, canvas_center: Pos2) {
        let zoom = if zoom_in {
            ZOOM_LEVELS.into_iter().find(|&z| z > self.zoom * 1.001)
        } else {
            ZOOM_LEVELS
                .into_iter()
                .rev()
                .find(|&z| z < self.zoom / 1.001)
        };
        if let Some(zoom) = zoom {
            self.set_zoom_around(zoom, anchor, canvas_center);
        }
    }

    /// Screen points per image pixel (the zoom counts physical pixels).
    fn screen_zoom(&self) -> f32 {
        self.zoom / self.ctx.pixels_per_point()
    }

    fn set_zoom_around(&mut self, new_zoom: f32, anchor: Pos2, canvas_center: Pos2) {
        let new_zoom = new_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let rel = anchor - canvas_center - self.pan;
        self.pan += rel - rel * (new_zoom / self.zoom);
        self.zoom = new_zoom;
    }

    /// A modal window is open: it keeps the keyboard to itself (Enter, Esc,
    /// curve arrows…), and nothing must change the image behind it.
    fn modal_open(&self) -> bool {
        self.adjust.is_some()
            || self.layer_style.is_some()
            || self.filters.busy()
            || self.camera_raw.busy()
            || self.pdf_import.busy()
            || self.svg_import.busy()
            || self.svg_export.busy()
            || self.image_trace.busy()
            || self.type_path.options.is_some()
            || self.liquify.busy()
            || self.smart.busy()
            || self.smart.link_save.is_some()
            || self.transform_busy()
            || self.confirm.is_some()
            || self.open_anyway.is_some()
            || self.opening.is_some()
            || self.saving.is_some()
            || self.recovery.asking()
            || self.psd_ask.is_some()
            || self.flatten_confirm
            || self.paint.rasterize_confirm.is_some()
            || self.crop_confirm.is_some()
            || self.fill_dialog.is_some()
            || self.patterns.define.is_some()
            || self.patterns.rename.is_some()
            || self.patterns.delete.is_some()
            || self.retouch.busy()
            || self.retouch.dialog.is_some()
            || self.image_size.is_some()
            || self.canvas_size.is_some()
            || self.rotate_dialog.is_some()
            || self.export.is_some()
            || self.model_prompt.is_some()
            || self.models_modal()
            || self.palette.is_open()
            || self.paint.editor.is_some()
            || self.vector.panel.dialog.is_some()
            || self.colors.picker.is_some()
            || self.rulers.modal_open()
            || self.color.modal_open()
            || self.select_modal()
            || self.artboards.modal()
            || self.new_doc.is_open()
            || self.actions_modal()
            || self.automate.modal()
            || self.workspace.modal()
            || self.updates.modal()
            || self.vector.figures.dialog.is_some()
            || self.vector.edit.dialog.is_some()
            || self.vop.busy()
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.modifiers.alt) {
            self.alt_nudge_copied = false;
        }
        let paste = self.paste_released(ctx);
        let cut = self.shift_ctrl_cut(ctx);
        if self.modal_open() || self.automate.running() {
            return;
        }
        // An open menu or drop-down keeps the keyboard too (Esc closes it,
        // and only it), and nothing changes during a mouse gesture (stroke,
        // drag of a selection, of an element, of a layer in the list…).
        if egui::Popup::is_any_open(ctx) || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        // A text field keeps the other keys, Ctrl ones included (its own
        // undo, Ctrl+W…), and the Esc that has just left it: egui drops the
        // focus before this runs.
        if self.typing || ctx.egui_wants_keyboard_input() {
            if let Some(action) = ctx.input_mut(|i| take_shortcut(i, FILE_SHORTCUTS)) {
                self.run(action);
            }
            return;
        }
        // A text typed on the canvas takes the keys.
        if self.typing_on_canvas() {
            self.type_keys(ctx);
            return;
        }
        // A lasso in progress takes Enter, Esc and Backspace; files and zoom
        // still work.
        if self.gesture_keys(ctx) {
            let shortcuts = FILE_SHORTCUTS.into_iter().chain(ZOOM_SHORTCUTS);
            if let Some(action) = ctx.input_mut(|i| take_shortcut(i, shortcuts)) {
                self.run(action);
            }
            return;
        }
        // The Pen's path being drawn, the selected anchors or paths.
        if self.vector_keys(ctx) {
            return;
        }
        if ctx.input_mut(|i| consume_exact(i, palette::SHORTCUT_PALETTE)) {
            self.palette.open();
            return;
        }
        // Tab / Shift+Tab: the panels hide or show (not the keyboard focus).
        for (shortcut, command) in [
            (workspace::SHORTCUT_PANELS, workspace::Command::TogglePanels),
            (
                workspace::SHORTCUT_SIDE_PANEL,
                workspace::Command::ToggleSidePanel,
            ),
        ] {
            // Held down, the key repeats: only its first press toggles.
            if let Some(fresh) = ctx.input_mut(|i| consume_presses(i, shortcut)) {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                if fresh {
                    self.run(Action::Workspace(command));
                }
                return;
            }
        }
        let rows = self.doc.as_ref().map_or(0, |d| 4 + d.channels.len());
        if let Some(n) = ctx.input_mut(|i| channels_panel::channel_shortcut(i, rows)) {
            self.show_channel(n);
            return;
        }
        // Ctrl+Tab / Ctrl+Shift+Tab: next / previous document, like Photoshop.
        // The Control key on macOS too (Cmd+Tab is the system's).
        let n = self.tab_count();
        if n > 1 {
            let step = ctx.input_mut(|i| {
                if consume_exact(i, SHORTCUT_PREVIOUS_DOCUMENT) {
                    Some(n - 1)
                } else if consume_exact(i, SHORTCUT_NEXT_DOCUMENT) {
                    Some(1)
                } else {
                    None
                }
            });
            if let Some(step) = step {
                self.switch_tab_aside((self.active_tab + step) % n);
                return;
            }
        }
        let action = ctx.input_mut(|i| {
            let document = document_shortcuts();
            let adjustments = ADJUSTMENTS
                .iter()
                .filter_map(|a| Some((*a.shortcut?, Action::Adjust(a.kind))));
            let view = rulers::SHORTCUTS.map(|(s, c)| (s, Action::View(c)));
            let shortcuts = FILE_SHORTCUTS
                .into_iter()
                .chain(ZOOM_SHORTCUTS)
                .chain(document)
                .chain(adjustments)
                .chain(view)
                .chain(select_menu::SHORTCUTS.map(|(s, c)| (s, Action::Select(c))))
                .chain(color_ui::SHORTCUTS.map(|(s, c)| (s, Action::Color(c))));
            take_shortcut(i, shortcuts)
                .or(cut)
                .or_else(|| clipboard_action(i, paste))
        });
        if let Some(action) = action {
            // An action given F7 or F8 keeps it over the panel.
            let panel_key = match action {
                Action::Workspace(workspace::Command::LayersPanel) => Some(7),
                Action::Workspace(workspace::Command::Info) => Some(8),
                _ => None,
            };
            match panel_key.filter(|&n| self.fn_key_has_action(n)) {
                Some(number) => self.play_key(crate::actions::FnKey {
                    number,
                    shift: false,
                    ctrl: false,
                }),
                None => self.run(action),
            }
        }
        self.blend_shortcut(ctx);
        if let Some(key) = ctx.input(actions_panel::fn_key_press) {
            self.play_key(key);
        }

        // Arrows: move the element by 1 px (10 with Shift).
        let nudge = ctx.input(|i| {
            let step = if i.modifiers.shift { 10 } else { 1 };
            let mut d = (0, 0);
            for (key, dx, dy) in [
                (Key::ArrowLeft, -1, 0),
                (Key::ArrowRight, 1, 0),
                (Key::ArrowUp, 0, -1),
                (Key::ArrowDown, 0, 1),
            ] {
                if i.key_pressed(key) {
                    d.0 += dx * step;
                    d.1 += dy * step;
                }
            }
            d
        });
        if nudge != (0, 0) && self.confirm.is_none() && !self.split_open {
            self.nudge(nudge);
        }
        let delete = ctx.input(|i| {
            key_typed(i, Modifiers::NONE, Key::Delete)
                || key_typed(i, Modifiers::NONE, Key::Backspace)
        });
        // Without a selection, the layer goes, like Photoshop (not the one
        // being transformed or cropped). In Quick Mask, the keys are for the
        // mask: they never delete the layer under it.
        let quick_mask = self.doc.as_ref().is_some_and(|d| d.quick_mask().is_some());
        if delete && self.selection.is_some() {
            self.run(Action::ClearSelection);
        } else if delete
            && !quick_mask
            && self.transform_rect.is_none()
            && self.canvas_rect.is_none()
        {
            self.run(Action::Delete);
        } else if delete && quick_mask && self.transform_rect.is_none() {
            self.status.set(t!("input4-quick-mask-delete", delete = keys::key(Key::Delete)));
        }
        // Fills, like Photoshop, with Backspace or Delete. (On Windows,
        // egui-winit turns Shift+Delete into a cut: see `clipboard_action`.)
        let fill = ctx.input_mut(|i| {
            take_shortcut(
                i,
                FILL_SHORTCUTS.into_iter().flat_map(|(s, action)| {
                    [Key::Delete, Key::Backspace]
                        .map(|key| (KeyboardShortcut::new(s.modifiers, key), action))
                }),
            )
        });
        if let Some(fill) = fill {
            self.run(fill);
        }
        let (swap, reset, quick_mask) = ctx.input(|i| {
            (
                key_typed(i, Modifiers::NONE, Key::X),
                key_typed(i, Modifiers::NONE, Key::D),
                key_typed(i, Modifiers::NONE, Key::Q),
            )
        });
        if quick_mask {
            self.run(Action::Select(select_menu::Command::QuickMask));
        }
        if swap && !self.crop_key(Key::X, false) {
            std::mem::swap(&mut self.primary, &mut self.secondary);
        }
        if reset {
            (self.primary, self.secondary) = (Color32::BLACK, Color32::WHITE);
        }
        let (tool, bracket, digit, enter, escape) = ctx.input(|i| {
            let tool = Tool::ALL.into_iter().find_map(|t| {
                [Modifiers::NONE, Modifiers::SHIFT]
                    .into_iter()
                    .find(|&m| t.shortcut().is_some_and(|k| key_typed(i, m, k)))
                    .map(|m| (t, m.shift))
            });
            (
                tool,
                bracket_press(i),
                digit_press(i, Modifiers::NONE),
                // Not a key repeat: holding the key that has just closed a
                // dialog mustn't go on to the canvas.
                fresh_press(i, Key::Enter),
                fresh_press(i, Key::Escape),
            )
        });
        if let Some((tool, shift)) = tool
            && !tool.shortcut().is_some_and(|k| self.crop_key(k, shift))
        {
            let from = self.shown_tool();
            self.set_tool(self.tool_for_key(tool, shift));
            if self.shown_tool() == Tool::RotateView {
                self.arm_rotate_spring(from);
            }
        }
        if let Some(back) = ctx.input(workspace::screen_mode_key) {
            self.run(Action::Workspace(workspace::Command::CycleScreenMode(back)));
        }
        if let Some((up, modifiers)) = bracket {
            self.bracket(up, modifiers);
        }
        // Alt+. / Alt+,: the top / bottom layer.
        let edge = ctx.input(|i| {
            [(Key::Period, true), (Key::Comma, false)]
                .into_iter()
                .find_map(|(k, top)| key_typed(i, Modifiers::ALT, k).then_some(top))
        });
        if let Some(top) = edge {
            self.select_edge_layer(top);
        }
        if let Some(digit) = digit {
            let now = ctx.input(|i| i.time);
            self.opacity_digit(digit, now);
        }
        if let Some(digit) = ctx.input(|i| digit_press(i, Modifiers::SHIFT)) {
            let now = ctx.input(|i| i.time);
            self.flow_digit(digit, now);
        }
        if !enter && !escape {
            return;
        }
        // Esc / Enter: Cancel / OK of the topmost tool window, else they
        // give up / apply what is being prepared.
        let top = self
            .top_tool_window(ctx)
            .filter(|w| !(enter && matches!(w, ToolWindow::Shortcuts | ToolWindow::Diagnostics)));
        match top {
            Some(ToolWindow::Shortcuts) => self.workspace.shortcuts = None,
            Some(ToolWindow::Diagnostics) => self.diagnostics.open = false,
            Some(ToolWindow::Split) if enter => self.apply_split(),
            Some(ToolWindow::Split) => self.split_open = false,
            Some(ToolWindow::Transparency) => self.close_transparency(enter),
            Some(ToolWindow::Models) => self.models_window = None,
            Some(ToolWindow::ColorRange) => self.close_color_range(enter),
            Some(ToolWindow::SelectMask) => self.close_select_mask(enter),
            None if enter => self.apply_pending(false),
            // The subject search of this document stops first.
            None if self.subject_searching() => self.cancel_subject(),
            // Nothing being prepared: Esc leaves Full Screen.
            None if self.esc_leaves_full_screen() => {
                self.run(Action::Workspace(workspace::Command::ScreenMode(
                    workspace::ScreenMode::Standard,
                )));
            }
            // Never a deselect (Ctrl+D): a reflex Esc mustn't lose a
            // selection built with care.
            None => {
                self.reset_pending();
                // The Rotate View tool: Esc straightens the view.
                if self.tool == Tool::RotateView {
                    self.set_view_angle(0.0);
                }
            }
        }
    }

    /// Keyboard focus is for text fields only: Tab or the arrows must not
    /// leave it on a button (the shortcuts would stop, Space would press
    /// it). A clicked number field gets it a frame before its text field
    /// shows. Tab (Shift+Tab) goes on to the next (previous) text field,
    /// past the checkboxes and drop-downs, one widget a frame. Then
    /// remembers whether a text field has the keyboard.
    fn keep_focus_on_text(&mut self, ctx: &egui::Context) {
        let tab = ctx.input(|i| {
            i.events.iter().rev().find_map(|e| match e {
                egui::Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command && !modifiers.alt => Some(modifiers.shift),
                _ => None,
            })
        });
        let mut hunt = focus_hunt(ctx);
        // From a text field, or in a dialog (elsewhere Tab hides the panels,
        // and a text typed on the canvas keeps it).
        // From a field of the kit: straight to the next of its window.
        let stop = tab
            .filter(|_| self.typing || self.modal_open())
            .and_then(|back| ui_kit::next_tab_stop(ctx, self.focus_at_end?, back));
        if let Some(stop) = stop {
            ctx.memory_mut(|m| m.request_focus(stop));
            set_focus_hunt(ctx, None);
            self.focus_at_end = Some(stop);
            self.typing = true;
            return;
        }
        if let Some(back) = tab.filter(|_| self.typing || self.modal_open()) {
            hunt = Some(FocusHunt {
                back,
                tries: 0,
                from: self.focus_at_end,
                last: self.focus_at_end,
                first: None,
                dialog: self.modal_open(),
            });
        }
        // Its dialog closed (OK at once): no further.
        if hunt.is_some_and(|h| h.dialog && !self.modal_open()) {
            hunt = None;
        }
        let text = ctx.text_edit_focused();
        let focused = ctx.memory(|m| m.focused());
        if let Some(h) = &mut hunt {
            h.tries += 1;
            // Shift+Tab moves the focus a frame late: the field it leaves
            // is still focused at first. Back round to it: no other field.
            let arrived = text && (focused != h.from || h.tries > 2);
            let round = !text && focused.is_some() && h.first == focused && h.tries > 2;
            if arrived || round || h.tries > FOCUS_HUNT_TRIES {
                hunt = None;
            } else {
                h.last = focused;
                if h.first.is_none() {
                    h.first = focused;
                }
                ctx.request_repaint();
            }
        }
        self.focus_at_end = focused;
        // A number field given the keyboard as its dialog opened: its text
        // field shows next frame.
        let claimed = focused.is_some() && ui_kit::claimed_first_field(ctx) == focused;
        if hunt.is_none()
            && !claimed
            && let Some(id) = ctx.memory(|m| m.focused())
            && !text
            && !ctx.input(|i| i.pointer.any_click())
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        set_focus_hunt(ctx, hunt);
        // Not while passing over a checkbox.
        self.typing = ctx.egui_wants_keyboard_input() && (text || hunt.is_none());
    }

    /// The topmost of the open tool windows: they leave the keyboard to the
    /// app, except Esc and Enter.
    fn top_tool_window(&self, ctx: &egui::Context) -> Option<ToolWindow> {
        let open: Vec<ToolWindow> = [
            (ToolWindow::Split, self.split_open),
            (ToolWindow::Transparency, self.transparency.is_some()),
            (ToolWindow::Models, self.models_window.is_some()),
            (ToolWindow::ColorRange, self.sel.color_range.is_some()),
            (ToolWindow::SelectMask, self.sel.select_mask.is_some()),
            (ToolWindow::Shortcuts, self.workspace.shortcuts.is_some()),
            (ToolWindow::Diagnostics, self.diagnostics.open),
        ]
        .into_iter()
        .filter_map(|(w, open)| open.then_some(w))
        .collect();
        let shown = ctx.memory(|m| {
            m.layer_ids()
                .filter_map(|l| open.iter().find(|w| l.id == egui::Id::new(w.id())))
                .last()
                .copied()
        });
        // A window opened in this frame isn't shown yet.
        shown.or(open.first().copied())
    }

    /// Shift+Ctrl+X (Liquify) and, on Windows, Shift+Ctrl+Delete (fill with
    /// the background color, preserving transparency) both come from
    /// egui-winit as a cut, without their key: its release tells them apart.
    fn shift_ctrl_cut(&mut self, ctx: &egui::Context) -> Option<Action> {
        let mut action = None;
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Cut => {
                        let m = i.modifiers;
                        self.cut_key = m.shift && m.command && !m.alt;
                    }
                    egui::Event::Key {
                        key,
                        pressed: false,
                        ..
                    } if self.cut_key => {
                        action = match key {
                            Key::X => Some(Action::Liquify),
                            Key::Delete => Some(Action::FillSecondaryKeep),
                            _ => continue,
                        };
                        self.cut_key = false;
                    }
                    _ => {}
                }
            }
        });
        action
    }

    /// Paste on the release of V (see `PasteChord`): the modifiers of its
    /// chord.
    fn paste_released(&mut self, ctx: &egui::Context) -> Option<Modifiers> {
        ctx.input(|i| self.paste_chord.update(i))
    }

    /// Brackets, like Photoshop: [ ] tool size, Shift hardness, Ctrl layer
    /// order (Shift: all the way down / up), Alt layer below / above.
    fn bracket(&mut self, up: bool, m: Modifiers) {
        if m.command {
            self.run(match (up, m.shift) {
                (true, false) => Action::Raise,
                (false, false) => Action::Lower,
                (true, true) => Action::BringToFront,
                (false, true) => Action::SendToBack,
            });
        } else if m.alt {
            let Some(doc) = &self.doc else { return };
            let target = if up {
                doc.active + 1
            } else {
                doc.active.wrapping_sub(1)
            };
            self.select_only_layer(target);
        } else if m.shift {
            let step = if up { 0.25 } else { -0.25 };
            self.hardness = (self.hardness + step).clamp(0.0, 1.0);
            self.status.set(t!(
                "status-hardness",
                value = format!("{:.0}", self.hardness * 100.0)
            ));
        } else {
            self.brush_size = brush_size_step(self.brush_size, up);
            self.status.set(t!(
                "status-brush-size",
                value = format!("{:.0}", self.brush_size)
            ));
        }
    }

    /// Alt+. / Alt+,: the top (`true`) or bottom layer, alone selected.
    fn select_edge_layer(&mut self, top: bool) {
        let Some(doc) = &self.doc else { return };
        let target = if top { doc.layers.len().wrapping_sub(1) } else { 0 };
        self.select_only_layer(target);
    }

    /// Layer `index` (if any) active and alone selected.
    fn select_only_layer(&mut self, index: usize) {
        let Some(doc) = &self.doc else { return };
        if let Some(layer) = doc.layers.get(index) {
            self.layer_set = vec![layer.id];
            self.select_layer(index);
        }
    }

    /// Digits, like Photoshop: opacity of the tool (brush, eraser) or of the
    /// active layer (other tools). 1 = 10%, 0 = 100%; two digits typed
    /// quickly give the exact value (4 then 5: 45%, 0 then 5: 5%).
    fn opacity_digit(&mut self, digit: u32, now: f64) {
        let percent = self.typed_percent(digit, now);
        if self.tool_percent(percent, false) {
            return;
        }
        let Some((layers, locked)) = self.set_layers_look(Some(percent as f32 / 100.0), None)
        else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let status = match layers.as_slice() {
            [one] => t!(
                "status-layer-opacity",
                name = doc.layers[*one].name.as_str(),
                percent = percent
            ),
            _ => t!(
                "input6-status-layers-opacity",
                count = layers.len(),
                percent = percent
            ),
        };
        self.status.set(match locked {
            0 => status,
            n => format!("{status} · {}", t!("input6-status-locked-left", count = n)),
        });
    }

    /// Opacity and blend mode changes go to every selected layer, as in
    /// Photoshop, except the locked ones (left as they are). One step; a
    /// series of changes of the same property is one. `None` (the active
    /// layer's lock said) when all are locked; otherwise the layers changed
    /// and the number of locked ones left out.
    pub(super) fn set_layers_look(
        &mut self,
        opacity: Option<f32>,
        blend: Option<BlendMode>,
    ) -> Option<(Vec<usize>, usize)> {
        let doc = self.doc.as_ref()?;
        let (free, locked): (Vec<usize>, Vec<usize>) = self
            .selected_indices()
            .into_iter()
            .partition(|&i| !doc.is_locked(i));
        // Pass Through is for groups only.
        let free: Vec<usize> = free
            .into_iter()
            .filter(|&i| blend != Some(BlendMode::PassThrough) || doc.layers[i].is_group())
            .collect();
        if free.is_empty() {
            self.refuse_if_locked();
            return None;
        }
        let ids: Vec<u64> = free.iter().map(|&i| doc.layers[i].id).collect();
        let key = match ids.as_slice() {
            [one] => *one,
            _ => hash_of(&ids),
        };
        if let Some(o) = opacity
            && free.iter().any(|&i| doc.layers[i].opacity != o)
        {
            self.record_change(t!("xchg-hist-opacity"), Some((key, "opacity")));
        }
        let doc = self.doc.as_ref()?;
        if let Some(b) = blend
            && free.iter().any(|&i| doc.layers[i].blend != b)
        {
            self.record_change(t!("xchg-hist-blending"), Some((key, "blend")));
        }
        // Ids again: recording may have ended a text being typed (an empty
        // new one goes away).
        let doc = self.doc.as_mut()?;
        let free: Vec<usize> = ids
            .iter()
            .filter_map(|id| doc.layers.iter().position(|l| l.id == *id))
            .collect();
        for &i in &free {
            let layer = &mut doc.layers[i];
            if let Some(o) = opacity {
                layer.opacity = o;
            }
            if let Some(b) = blend {
                layer.blend = b;
            }
        }
        self.record_layer_look(opacity, blend);
        Some((free, locked.len()))
    }

    /// Shift + digits: the flow of the painting tools, like Photoshop.
    fn flow_digit(&mut self, digit: u32, now: f64) {
        let percent = self.typed_percent(digit, now);
        self.tool_percent(percent, true);
    }

    /// Percentage typed with a digit, given the one before (see `opacity_digit`).
    fn typed_percent(&mut self, digit: u32, now: f64) -> u32 {
        match self.last_digit.take() {
            Some((first, at)) if now - at < DIGIT_DELAY => first * 10 + digit,
            _ => {
                self.last_digit = Some((digit, now));
                if digit == 0 { 100 } else { digit * 10 }
            }
        }
    }
}

/// Bracket pressed in this frame: `true` for ], and the modifiers.
/// Shift+[ gives "{" on a QWERTY keyboard: both are accepted.
fn bracket_press(input: &egui::InputState) -> Option<(bool, Modifiers)> {
    input.events.iter().find_map(|e| match e {
        // Ctrl+Alt is AltGr on Windows: typing a bracket, not a shortcut
        // (AZERTY: Ctrl+Alt+5 types "[").
        egui::Event::Key { modifiers, .. } if modifiers.command && modifiers.alt => None,
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => match key {
            Key::OpenBracket | Key::OpenCurlyBracket => Some((false, *modifiers)),
            Key::CloseBracket | Key::CloseCurlyBracket => Some((true, *modifiers)),
            _ => None,
        },
        _ => None,
    })
}

/// The digit row, 0 to 9.
const DIGIT_KEYS: [Key; 10] = [
    Key::Num0,
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

/// Digit typed with exactly `modifiers`. The physical key is read: on an
/// AZERTY keyboard, the digit row gives & é " ' … without Shift.
fn digit_press(input: &egui::InputState, modifiers: Modifiers) -> Option<u32> {
    input.events.iter().find_map(|e| match e {
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            modifiers: m,
        } if m.matches_exact(modifiers) => {
            let key = physical_key.unwrap_or(*key);
            DIGIT_KEYS.iter().position(|&d| d == key).map(|n| n as u32)
        }
        _ => None,
    })
}

/// Next tool size with [ or ], in steps like Photoshop.
fn brush_size_step(size: f32, up: bool) -> f32 {
    let step = |s: f32| match s {
        s if s < 10.0 => 1.0,
        s if s < 100.0 => 10.0,
        s if s < 200.0 => 25.0,
        s if s < 300.0 => 50.0,
        _ => 100.0,
    };
    let next = if up {
        // Rounded to the step: 12 → 20, not 22.
        let st = step(size);
        (size / st).floor() * st + st
    } else {
        let st = step(size - 0.5);
        (size / st).ceil() * st - st
    };
    next.clamp(1.0, MAX_BRUSH_SIZE)
}

/// Largest brush, in pixels.
const MAX_BRUSH_SIZE: f32 = 5000.0;

/// Snap guides, as View › Snap To says: edges and center of the canvas and
/// of the other visible elements (not the ones being moved), ruler guides
/// and grid.
fn snap_targets(doc: &Document, moving: &[usize], view: &rulers::ViewSettings) -> SnapTargets {
    let mut targets = SnapTargets::default();
    if !view.snap {
        return targets;
    }
    if view.snap_bounds {
        targets.add_rect(to_rect(doc.full_rect()));
    }
    for (i, layer) in doc.layers.iter().enumerate() {
        if view.snap_layers
            && !moving.contains(&i)
            && layer.visible
            && let Some(b) = layer.content_bounds()
        {
            targets.add_rect(to_rect(b));
        }
    }
    view.add_targets(&mut targets, doc);
    targets
}

/// Paste on the release of V (or of Insert, Windows' Shift+Insert):
/// egui-winit swallows the press of Ctrl+V when the clipboard holds an
/// image (it only reports text). A release without its plain press is a
/// paste, even if Ctrl was let go first. Its variant comes from the
/// modifiers held for the chord, not only those still held at the release:
/// those held while V was down, and in the moment just before (Shift let go
/// just before V is still Paste in Place, one let go well before isn't).
#[derive(Default)]
struct PasteChord {
    /// V is held as a plain key, not as Ctrl+V.
    plain_v: bool,
    /// When V (Insert) went down for a paste, if that was seen.
    down_at: Option<f64>,
    /// The modifiers held since the chord began (the first modifier down
    /// after they were all up, another key, a copy or a cut): each state
    /// with the time it began, oldest first.
    states: Vec<(f64, Modifiers)>,
    /// All modifiers were up at some point since: the next one down starts
    /// another chord.
    idle: bool,
    /// The time of the last frame seen.
    last_time: Option<f64>,
}

/// Seconds before V during which a modifier let go still counts.
const PASTE_CHORD_SLACK: f64 = 0.15;

impl PasteChord {
    /// This frame's input: a paste's modifiers, if V (Insert) was released.
    fn update(&mut self, i: &egui::InputState) -> Option<Modifiers> {
        let (time, now) = (i.time, i.modifiers);
        // After a slow frame (Copy Merged, Undo of a big image) the changes
        // batched into this one all get its time: they can't tell a Shift
        // let go long before V from one let go just before. Unless V went
        // down in an earlier frame, only the V events' own modifiers count.
        let slow = self
            .last_time
            .is_some_and(|t| time - t > PASTE_CHORD_SLACK);
        self.last_time = Some(time);
        let down_before = self.down_at.is_some();
        let mut v_modifiers = Modifiers::NONE;
        if now.is_none() {
            self.idle = true;
        } else if self.idle {
            self.start(time, now);
            self.idle = false;
        } else {
            self.note(time, now);
        }
        let mut paste = None;
        for e in &i.events {
            let (key, pressed, modifiers) = match e {
                // Ctrl+C, Ctrl+X: keys of their own, which egui-winit
                // reports without a key press.
                egui::Event::Copy | egui::Event::Cut => {
                    self.start(time, now);
                    continue;
                }
                // Ctrl+V reported as a text paste: V is down.
                egui::Event::Paste(_) => {
                    self.down_at.get_or_insert(time);
                    v_modifiers = v_modifiers.plus(Modifiers::COMMAND);
                    continue;
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } => (*key, *pressed, *modifiers),
                _ => continue,
            };
            if !matches!(key, Key::V | Key::Insert) {
                // Another key starts another chord.
                if pressed {
                    self.start(time, modifiers);
                    self.idle = modifiers.is_none();
                }
                continue;
            }
            if key == Key::Insert && !cfg!(windows) {
                continue;
            }
            self.note(time, modifiers);
            v_modifiers = v_modifiers.plus(modifiers);
            if pressed {
                self.plain_v = if key == Key::V {
                    !modifiers.command
                } else {
                    !modifiers.shift
                };
                if !self.plain_v {
                    self.down_at.get_or_insert(time);
                }
            } else {
                if !self.plain_v {
                    paste = Some(if slow && !down_before {
                        v_modifiers
                    } else {
                        self.held(time)
                    });
                }
                v_modifiers = Modifiers::NONE;
                self.plain_v = false;
                self.down_at = None;
                self.start(time, now);
                self.idle = now.is_none();
            }
        }
        paste
    }

    fn start(&mut self, time: f64, modifiers: Modifiers) {
        self.states.clear();
        self.states.push((time, modifiers));
    }

    fn note(&mut self, time: f64, modifiers: Modifiers) {
        if self.states.last().is_none_or(|s| s.1 != modifiers) {
            self.states.push((time, modifiers));
        }
        // Only the last moments count: a long chord keeps its recent states.
        if self.states.len() > 64 {
            self.states.remove(0);
        }
    }

    /// Every modifier held from just before V went down (or, unseen, was
    /// released) until `time`.
    fn held(&self, time: f64) -> Modifiers {
        let from = self.down_at.unwrap_or(time).min(time) - PASTE_CHORD_SLACK;
        let ends = self.states.iter().skip(1).map(|s| s.0).chain([f64::INFINITY]);
        self.states
            .iter()
            .zip(ends)
            .filter(|&(_, end)| end > from)
            .fold(Modifiers::NONE, |m, (s, _)| m.plus(s.1))
    }
}

/// The keyboard focus on its way to a text field (Tab, or a dialog just
/// opened): egui moves it one widget a frame (see `keep_focus_on_text`).
#[derive(Clone, Copy)]
struct FocusHunt {
    /// Shift+Tab: to the previous one.
    back: bool,
    tries: u8,
    /// The field it started from, and the focus at the end of the last
    /// frame.
    from: Option<egui::Id>,
    last: Option<egui::Id>,
    /// The first widget it passed: back round to it, there is no text
    /// field.
    first: Option<egui::Id>,
    /// Within a dialog: over when it closes.
    dialog: bool,
}

/// Widgets passed over at most, looking for a text field.
const FOCUS_HUNT_TRIES: u8 = 40;

fn focus_hunt_id() -> egui::Id {
    egui::Id::new("focus-hunt")
}

fn focus_hunt(ctx: &egui::Context) -> Option<FocusHunt> {
    ctx.data(|d| d.get_temp::<FocusHunt>(focus_hunt_id()))
}

fn set_focus_hunt(ctx: &egui::Context, hunt: Option<FocusHunt>) {
    ctx.data_mut(|d| match hunt {
        Some(h) => {
            d.insert_temp(focus_hunt_id(), h);
        }
        None => {
            d.remove::<FocusHunt>(focus_hunt_id());
        }
    });
}

/// A dialog opened: its first text field gets the keyboard, as soon as
/// nothing else has it.
fn focus_first_field(ctx: &egui::Context) {
    if focus_hunt(ctx).is_none() && ctx.memory(|m| m.focused()).is_none() {
        let hunt = FocusHunt {
            back: false,
            tries: 0,
            from: None,
            last: None,
            first: None,
            dialog: true,
        };
        set_focus_hunt(ctx, Some(hunt));
    }
}

/// Clipboard shortcut of this frame: Ctrl+C, Ctrl+X, or Ctrl+V (`paste`:
/// the modifiers of its chord, see `paste_released`). egui-winit passes on
/// other keys as a copy or a cut, with their modifiers still held.
fn clipboard_action(input: &egui::InputState, paste: Option<Modifiers>) -> Option<Action> {
    let m = input.modifiers;
    let clipboard = input.events.iter().find_map(|e| match e {
        // Exactly Ctrl+Alt+C.
        egui::Event::Copy if m.alt && !m.shift => Some(Action::CanvasSize),
        egui::Event::Copy if m.shift && !m.alt => Some(Action::CopyMerged),
        // Other shortcuts (Alt+Shift+Ctrl+C), not a copy.
        egui::Event::Copy if m.alt || m.shift => None,
        egui::Event::Copy => Some(Action::Copy),
        // Shift+Ctrl+X, or Shift+Ctrl+Delete on Windows: told apart when the
        // key is released (see `shift_ctrl_cut`).
        egui::Event::Cut if m.shift && m.command => None,
        // On Windows, Shift+Delete (Photoshop: Fill) and Alt+Shift+Delete
        // (fill, preserving transparency).
        egui::Event::Cut if m.shift => cfg!(windows).then_some(if m.alt {
            Action::FillPrimaryKeep
        } else {
            Action::FillDialog
        }),
        egui::Event::Cut => Some(Action::Cut),
        _ => None,
    });
    // Shift+Ctrl+V, Alt+Shift+Ctrl+V (Shift+Insert: a plain paste).
    let paste = paste.map(|m| match (m.command && m.shift, m.alt) {
        (true, true) => Action::PasteInto,
        (true, false) => Action::PasteInPlace,
        _ => Action::Paste,
    });
    clipboard.or(paste)
}

/// The first of `shortcuts` pressed in this frame (consumed). Modifiers must
/// match exactly: Ctrl+Shift+U (Photoshop: Desaturate) is not Ctrl+U. A key
/// held down repeats only the actions made for it (`repeats`): a toggle
/// held a little long mustn't flicker.
/// The document's shortcuts (the menus' and their twins), matched with
/// exactly their modifiers.
fn document_shortcuts() -> Vec<(KeyboardShortcut, Action)> {
    vec![
        (SHORTCUT_CLOSE, Action::CloseDocument),
        (SHORTCUT_REDO, Action::Redo),
        (SHORTCUT_UNDO, Action::Undo),
        (
            transform::SHORTCUT_AGAIN,
            Action::Transform(transform::Command::Again),
        ),
        (
            SHORTCUT_FREE_TRANSFORM,
            Action::Transform(transform::Command::Free),
        ),
        (SHORTCUT_DUPLICATE, Action::LayerFromSelection),
        (SHORTCUT_LAYER_VIA_CUT, Action::LayerViaCut),
        (SHORTCUT_STAMP_VISIBLE, Action::StampVisible),
        (SHORTCUT_TOGGLE_LOCK, Action::ToggleLock),
        (SHORTCUT_DESATURATE, Action::Desaturate),
        (fade_stroke::SHORTCUT_FADE, Action::Fade),
        (
            fade_stroke::SHORTCUT_AUTO_CONTRAST,
            Action::AutoAdjust(crate::pixel_ops::AutoMode::Contrast),
        ),
        (
            fade_stroke::SHORTCUT_AUTO_TONE,
            Action::AutoAdjust(crate::pixel_ops::AutoMode::Tone),
        ),
        (
            fade_stroke::SHORTCUT_AUTO_COLOR,
            Action::AutoAdjust(crate::pixel_ops::AutoMode::Color),
        ),
        (SHORTCUT_NEW_LAYER, Action::NewLayer),
        (SHORTCUT_MERGE_VISIBLE, Action::MergeVisible),
        (SHORTCUT_MERGE_DOWN, Action::MergeDown),
        (SHORTCUT_HIDE_LAYERS, Action::ToggleVisibility),
        (SHORTCUT_RESELECT, Action::Reselect),
        (SHORTCUT_INVERT_SELECTION, Action::InvertSelection),
        (SHORTCUT_IMAGE_SIZE, Action::ImageSize),
        (SHORTCUT_FILL_DIALOG, Action::FillDialog),
        (SHORTCUT_DESELECT, Action::Deselect),
        (SHORTCUT_SELECT_ALL, Action::SelectAll),
        (filters_ui::SHORTCUT_LAST_FILTER, Action::LastFilter),
        (camera_raw_ui::SHORTCUT_CAMERA_RAW, Action::CameraRawFilter),
        (liquify_ui::SHORTCUT_LIQUIFY, Action::Liquify),
        (SHORTCUT_GROUP, Action::GroupLayers),
        (SHORTCUT_UNGROUP, Action::Ungroup),
        (SHORTCUT_CLIPPING, Action::ToggleClipping),
        (
            actions_panel::SHORTCUT_ACTIONS,
            Action::Automate(actions_panel::Command::Panel),
        ),
        (
            workspace::SHORTCUT_INFO,
            Action::Workspace(workspace::Command::Info),
        ),
        (
            export_as::SHORTCUT_QUICK_EXPORT,
            Action::Automate(actions_panel::Command::QuickExport),
        ),
        // AZERTY: "/" is typed with Shift.
        (SHORTCUT_TOGGLE_LOCK_SHIFTED, Action::ToggleLock),
        (SHORTCUT_NEW_LAYER_ALT, Action::NewLayer),
        // Layer via Copy with its dialog (none here), unless Average
        // takes it (Path or Direct Selection).
        (vector_edit::SHORTCUT_AVERAGE, Action::LayerFromSelection),
        (
            workspace::SHORTCUT_LAYERS,
            Action::Workspace(workspace::Command::LayersPanel),
        ),
        (
            workspace::SHORTCUT_SHORTCUTS,
            Action::Workspace(workspace::Command::Shortcuts),
        ),
        (
            vector_ops::SHORTCUT_TRANSFORM_EACH,
            Action::VectorOps(vector_ops::Command::TransformEach),
        ),
        (
            vector_ops::SHORTCUT_MAKE_BLEND,
            Action::VectorOps(vector_ops::Command::MakeBlend),
        ),
    ]
}

impl AtelierApp {
    /// The other keys that do what menu shortcut `s` does (Help › Shortcuts
    /// lists them with it).
    pub(super) fn shortcut_twins(&self, s: &KeyboardShortcut) -> Vec<KeyboardShortcut> {
        let mut twins = Vec::new();
        // Each fill: Delete or Backspace.
        if FILL_SHORTCUTS.iter().any(|(f, _)| f.modifiers == s.modifiers)
            && s.logical_key == Key::Delete
        {
            twins.push(KeyboardShortcut::new(s.modifiers, Key::Backspace));
        }
        if *s == SHORTCUT_FILL_DIALOG {
            twins.push(SHORTCUT_FILL_DIALOG_ALT);
        }
        if *s == SHORTCUT_ZOOM_IN {
            twins.push(SHORTCUT_ZOOM_IN_ALT);
        }
        if *s == SHORTCUT_NEW_LAYER {
            twins.push(SHORTCUT_NEW_LAYER_ALT);
        }
        twins
    }
}

fn take_shortcut(
    input: &mut egui::InputState,
    shortcuts: impl IntoIterator<Item = (KeyboardShortcut, Action)>,
) -> Option<Action> {
    for (shortcut, action) in shortcuts {
        match consume_presses(input, shortcut) {
            None => {}
            Some(fresh) => return (fresh || repeats(&action)).then_some(action),
        }
    }
    None
}

/// Actions that a held key repeats: steps through the history, the zoom,
/// new layers.
fn repeats(action: &Action) -> bool {
    matches!(
        action,
        Action::Undo
            | Action::Redo
            | Action::ZoomIn
            | Action::ZoomOut
            | Action::NewLayer
            | Action::LayerFromSelection
            | Action::MergeDown
            | Action::Transform(transform::Command::Again)
    )
}

/// Consumes the presses of `shortcut` with exactly its modifiers.
fn consume_exact(input: &mut egui::InputState, shortcut: KeyboardShortcut) -> bool {
    consume_presses(input, shortcut).is_some()
}

/// Consumes the presses of `shortcut` with exactly its modifiers: whether
/// one of them is a fresh press (not a key repeat), if any.
fn consume_presses(input: &mut egui::InputState, shortcut: KeyboardShortcut) -> Option<bool> {
    let mut found = None;
    input.events.retain(|e| {
        let egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            repeat,
        } = e
        else {
            return true;
        };
        let hit = shortcut_matches(shortcut.logical_key, *key, *physical_key)
            && modifiers.matches_exact(shortcut.modifiers);
        if hit {
            found = Some(found.unwrap_or(false) || !repeat);
        }
        !hit
    });
    found
}

/// The key a shortcut is matched with. The digit row by its place, like
/// Windows' key codes: on an AZERTY keyboard it types & é " ' ( - ….
fn shortcut_key(key: Key, physical: Option<Key>) -> Key {
    match physical {
        Some(p) if DIGIT_KEYS.contains(&p) => p,
        _ => key,
    }
}

/// Does a key event match a shortcut on `wanted`? Digit shortcuts by the
/// key's place (`shortcut_key`), the others by what the key types: on an
/// AZERTY keyboard the 6 key is Ctrl+− (Zoom Out, see `channel_shortcut`).
fn shortcut_matches(wanted: Key, key: Key, physical: Option<Key>) -> bool {
    if DIGIT_KEYS.contains(&wanted) {
        shortcut_key(key, physical) == wanted
    } else {
        key == wanted
    }
}

/// `key` pressed in this frame, whatever the modifiers, key repeat aside.
fn fresh_press(input: &egui::InputState, key: Key) -> bool {
    input.events.iter().any(
        |e| matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, .. } if *k == key),
    )
}

/// `key` pressed in this frame with exactly `modifiers`, key repeat aside
/// (holding a tool letter doesn't cycle through its group).
fn key_typed(input: &egui::InputState, modifiers: Modifiers, key: Key) -> bool {
    input.events.iter().any(|e| {
        matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers: m, .. }
            if *k == key && m.matches_exact(modifiers))
    })
}

/// Fingerprint of a value (cache keys).
fn hash_of(value: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Color in #RRGGBB format.
fn hex_color([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Integer with a real minus sign (−).
fn signed(v: f32) -> String {
    let v = v.round() as i64;
    if v < 0 {
        format!("−{}", -v)
    } else {
        v.to_string()
    }
}

fn to_rect(r: PixelRect) -> Rect {
    Rect::from_min_size(pos2(r.x as f32, r.y as f32), vec2(r.w as f32, r.h as f32))
}

fn to_pixel_rect(r: Rect) -> PixelRect {
    let r = round_rect(r);
    PixelRect {
        x: r.min.x as i64,
        y: r.min.y as i64,
        w: r.width() as u32,
        h: r.height() as u32,
    }
}

/// Transparency checkerboard (8 screen px tiles), limited to the visible part.
fn draw_checker(painter: &Painter, rect: Rect) {
    const TILE: f32 = 8.0;
    let visible = rect.intersect(painter.clip_rect());
    if !visible.is_positive() {
        return;
    }
    let mut mesh = egui::epaint::Mesh::default();
    mesh.add_colored_rect(visible, ui_kit::color::CHECKER_A);
    // Tiles aligned on the rectangle's corner, only the dark ones are added.
    let first = ((visible.min - rect.min) / TILE).floor();
    let last = ((visible.max - rect.min) / TILE).ceil();
    for j in first.y as i64..last.y as i64 {
        for i in first.x as i64..last.x as i64 {
            if (i + j) % 2 == 1 {
                let min = rect.min + vec2(i as f32, j as f32) * TILE;
                let cell = Rect::from_min_size(min, Vec2::splat(TILE)).intersect(visible);
                mesh.add_colored_rect(cell, ui_kit::color::CHECKER_B);
            }
        }
    }
    painter.add(mesh);
}

/// Brings an angle into ]-180°, 180°].
fn normalize_angle(a: f32) -> f32 {
    let a = (a + 180.0).rem_euclid(360.0) - 180.0;
    if a <= -180.0 { 180.0 } else { a }
}

/// Does an element of `size`, turned by `angle` degrees, fit in a layer?
fn fits_max_dimension(size: Vec2, angle: f32) -> bool {
    let (w, h) = rotated_size(size.x, size.y, angle);
    w.round() <= MAX_DIMENSION as f32 && h.round() <= MAX_DIMENSION as f32
}

impl eframe::App for AtelierApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let start = std::time::Instant::now();
        self.read_gpu(frame);
        self.patterns_frame(ui.ctx());
        self.frame_ui(ui);
        self.end_frame(start);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        swallow_popup_closing_press(ctx, raw_input, &mut self.swallowed_press);
        self.hold_input(ctx, raw_input);
    }
}

fn title_bar_id() -> egui::Id {
    egui::Id::new("title-bar-rect")
}

/// A press that closes a menu, a drop-down or a context menu over the bars,
/// the panels or the canvas is only that, as in other apps: it closes the
/// menu, and no widget sees it, nor its release (`swallowed`). Over a menu,
/// a dialog or the menu titles (another menu opens), it goes through.
fn swallow_popup_closing_press(
    ctx: &egui::Context,
    raw: &mut egui::RawInput,
    swallowed: &mut bool,
) {
    let title_bar = ctx.data(|d| d.get_temp::<Rect>(title_bar_id()));
    raw.events.retain(|e| {
        // Its release may never come (the window lost focus mid-press):
        // the next click keeps its own.
        if matches!(e, egui::Event::WindowFocused(false) | egui::Event::PointerGone) {
            *swallowed = false;
        }
        let &egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            ..
        } = e
        else {
            return true;
        };
        if !pressed {
            return !std::mem::take(swallowed);
        }
        let below = ctx
            .layer_id_at(pos)
            .is_none_or(|l| matches!(l.order, egui::Order::Background | egui::Order::Middle));
        if egui::Popup::is_any_open(ctx) && below && !title_bar.is_some_and(|r| r.contains(pos)) {
            egui::Popup::close_all(ctx);
            *swallowed = true;
            return false;
        }
        *swallowed = false;
        true
    });
}

impl AtelierApp {
    /// Everything a frame does and draws.
    fn frame_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        dialogs::note_popups_at_frame_start(&ctx);
        // A press that closes a menu, a drop-down or a context menu is only
        // that, as in other apps: the tools never see it. Read before the
        // menus close themselves in this frame.
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.popup_press = egui::Popup::is_any_open(&ctx);
        } else if !ctx.input(|i| i.pointer.any_down()) {
            self.popup_press = false;
        }
        // The keyboard focus on its way to a text field: one more step.
        // (Backwards, egui gives it a frame late: not again before it is seen.)
        // Enter or Space on the way is the dialog's (OK), not that of a
        // button passed over: the hunt stops and lets the focus go.
        if focus_hunt(&ctx).is_some()
            && ctx.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space))
        {
            set_focus_hunt(&ctx, None);
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
        } else if let Some(h) = focus_hunt(&ctx)
            && !(h.back && ctx.memory(|m| m.focused()) != h.last)
        {
            let direction = match h.back {
                true => egui::FocusDirection::Previous,
                false => egui::FocusDirection::Next,
            };
            ctx.memory_mut(|m| m.move_focus(direction));
        }
        // Input while a stroke or a transform is computed aside waits for
        // it, then applies to its result.
        self.wait_stroke_job(&ctx);
        self.wait_transform_for_input(&ctx);
        self.handle_dropped_files(&ctx);
        self.poll_clipboard();
        self.color.poll_monitor();
        self.handle_system_requests();
        self.poll_subject(&ctx);
        self.poll_select_job();
        self.wait_output_on_input(&ctx);
        self.poll_downloads(&ctx);
        self.poll_object_select();
        self.play_actions();
        self.watch_unrecorded();
        self.run_batch();
        self.poll_smart(&ctx);
        self.handle_shortcuts(&ctx);
        self.update_title(&ctx);

        use ui_kit::color;
        // The panels float on the ground, as rounded blocks with a gap
        // between them (see `ui_kit::chrome`).
        ui.painter()
            .rect_filled(ctx.content_rect(), 0.0, color::GROUND);
        let full_screen = self.workspace.screen == workspace::ScreenMode::Full;
        let title_bar = (!full_screen).then(|| egui::Panel::top("title_bar")
            .exact_size(ui_kit::chrome::TITLE_BAR)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(color::TITLE)
                    .inner_margin(egui::Margin {
                        left: 8,
                        right: 0,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| self.title_bar(ui))
            .response
            .rect);
        ctx.data_mut(|d| d.insert_temp(title_bar_id(), title_bar.unwrap_or(Rect::NOTHING)));
        // Tab hides the bars and panels around the canvas, floating ones too.
        let chrome = self.chrome_shown();
        dialogs::set_panels_hidden(&ctx, !chrome);
        self.dock_begin();
        if chrome {
            egui::Panel::top("options_bar")
                .show_separator_line(false)
                .frame(ui_kit::chrome::block(color::OPTIONS, 8).inner_margin(egui::Margin::symmetric(10, 2)).outer_margin(egui::Margin::symmetric(ui_kit::chrome::GAP as i8, 0)))
                .show(ui, |ui| self.options_bar_rows(ui));
        }
        if !full_screen {
            egui::Panel::bottom("status_bar")
                .exact_size(ui_kit::chrome::STATUS_BAR)
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(color::TITLE)
                        .inner_margin(egui::Margin::symmetric(10, 0)),
                )
                .show(ui, |ui| self.status_bar(ui));
        }
        // Two columns of tools when one doesn't fit.
        let tool_columns = toolbar::columns(ui.available_height() - 2.0 * ui_kit::chrome::GAP);
        if chrome {
            egui::Panel::left("toolbar")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(toolbar::width(tool_columns) + 2.0 * ui_kit::chrome::GAP)
                .frame(
                    ui_kit::chrome::block(color::BG1, color::PANEL_RADIUS)
                        .inner_margin(egui::Margin {
                            left: 3,
                            right: 3,
                            top: 5,
                            bottom: 6,
                        })
                        .outer_margin(ui_kit::chrome::GAP as i8),
                )
                .show(ui, |ui| self.toolbar(ui, tool_columns));
        }
        if self.side_shown() {
            // The saved width, less when the window leaves the canvas too
            // little room (kept for when it grows again).
            let canvas_min = 360.0;
            let room = ui.available_width() - canvas_min;
            let side_width = self
                .workspace
                .layout
                .side_width
                .min(room)
                .max(workspace::SIDE_MIN);
            let margin = egui::Margin {
                left: if chrome { 0 } else { ui_kit::chrome::GAP as i8 },
                right: ui_kit::chrome::GAP as i8,
                top: ui_kit::chrome::GAP as i8,
                bottom: ui_kit::chrome::GAP as i8,
            };
            let side = egui::Panel::right("side_panel")
                .resizable(false)
                .show_separator_line(false)
                .exact_size(side_width + margin.sum().x)
                .frame(egui::Frame::new().outer_margin(margin))
                .show(ui, |ui| self.dock_column(ui));
            let outer = side.response.rect;
            let block = Rect::from_x_y_ranges(
                outer.left() + f32::from(margin.left)..=outer.right() - f32::from(margin.right),
                outer.top() + f32::from(margin.top)..=outer.bottom() - f32::from(margin.bottom),
            );
            self.side_panel_grip(ui, block);
        }
        // Where dialogs and floating panels go: around the canvas area.
        dialogs::set_work_area(&ctx, ui.available_rect_before_wrap());
        // The canvas: a block too, but for the image alone on the screen.
        let floating = !full_screen || chrome;
        let canvas_margin = egui::Margin {
            left: if chrome { 0 } else { ui_kit::chrome::GAP as i8 },
            right: if self.side_shown() { 0 } else { ui_kit::chrome::GAP as i8 },
            top: ui_kit::chrome::GAP as i8,
            bottom: ui_kit::chrome::GAP as i8,
        };
        let canvas_frame = if floating {
            egui::Frame::new().outer_margin(canvas_margin)
        } else {
            egui::Frame::new()
        };
        let canvas_rect = egui::CentralPanel::no_frame()
            .frame(canvas_frame)
            .show(ui, |ui| {
                let rect = ui.max_rect();
                self.canvas(ui);
                rect
            })
            .inner;
        if floating {
            ui_kit::chrome::round_corners(ui.painter(), canvas_rect, color::PANEL_RADIUS);
        }

        // Closing the window with unsaved changes: asks for each document,
        // one after the other (see `confirm_window`). A change computed
        // aside lands first (the document isn't modified before), then the
        // close goes on as Quit does; cancelled, the window stays.
        // A workspace holding work found nowhere else refuses it; work
        // under way that hasn't landed yet is waited for.
        if ctx.input(|i| i.viewport().close_requested())
            && (self.close_refused() || self.close_waits())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if ctx.input(|i| i.viewport().close_requested()) && self.transform_busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_after_job();
        } else if ctx.input(|i| i.viewport().close_requested())
            && self.crop_asks(canvas::CropThen::Run(Action::Quit))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else if ctx.input(|i| i.viewport().close_requested())
            && let Some(i) = self.first_modified_tab()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.switch_tab(i);
            self.confirm = Some(Confirm::Close);
        } else if ctx.input(|i| i.viewport().close_requested()) {
            self.window_closes();
        }
        self.transparency_window(&ctx);
        self.processing_window(&ctx);
        self.fade_window(&ctx);
        self.stroke_window(&ctx);
        self.adjust_window(&ctx);
        self.layer_style_window(&ctx);
        self.filter_window(&ctx);
        self.camera_raw_window(&ctx);
        self.pdf_import_window(&ctx);
        self.svg_import_window(&ctx);
        self.svg_export_window(&ctx);
        self.image_trace_window(&ctx);
        self.type_path_window(&ctx);
        self.smart_windows(&ctx);
        self.liquify_window(&ctx);
        self.transform_window(&ctx);
        self.fill_window(&ctx);
        self.pattern_windows(&ctx);
        self.retouch_windows(&ctx);
        self.image_size_window(&ctx);
        self.canvas_size_window(&ctx);
        self.rotate_window(&ctx);
        self.models_window(&ctx);
        self.model_prompt_window(&ctx);
        self.export_window(&ctx);
        self.confirm_window(&ctx);
        self.recovery_window(&ctx);
        self.psd_ask_window(&ctx);
        self.open_anyway_window(&ctx);
        self.opening_window(&ctx);
        self.saving_window(&ctx);
        self.flatten_confirm_window(&ctx);
        self.rasterize_confirm_window(&ctx);
        self.crop_confirm_window(&ctx);
        self.split_window(&ctx);
        self.select_windows(&ctx);
        self.palette_window(&ctx);
        self.gradient_editor_window(&ctx);
        self.dock_floats(&ctx);
        self.actions_windows(&ctx);
        self.automate_windows(&ctx);
        self.vector_windows(&ctx);
        self.vector_ops_window(&ctx);
        self.new_guide_window(&ctx);
        self.grid_preferences_window(&ctx);
        self.color_windows(&ctx);
        self.artboard_windows(&ctx);
        self.new_document_window(&ctx);
        self.workspace_windows(&ctx);
        self.updates_frame(&ctx);
        // Last: it may open over another dialog.
        self.color_picker_window(&ctx);
        self.dock_end(&ctx);
        titlebar::resize_grips(&ctx);
        self.keep_focus_on_text(&ctx);
        self.settle_selection();
        self.trim_histories();
        self.recovery_frame(&ctx);
        self.save_session(&ctx);
    }
}

#[cfg(test)]
mod doc_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Capture of the interface (offscreen render): `cargo test capture -- --ignored`.
    /// The image is written to the file given by `ATELIER_CAPTURE`, in the
    /// language given by `ATELIER_LANG` (English by default).
    #[test]
    #[ignore = "needs a graphics renderer"]
    fn capture() {
        let out = std::env::var("ATELIER_CAPTURE").unwrap_or_else(|_| "capture.png".into());
        if let Some(lang) = Lang::ALL
            .into_iter()
            .find(|l| std::env::var("ATELIER_LANG").is_ok_and(|v| v == l.code()))
        {
            i18n::set_lang(lang);
        }
        let tool = match std::env::var("ATELIER_TOOL").as_deref() {
            Ok("transform") => Tool::Transform,
            Ok("brush") => Tool::Brush,
            Ok("text") => Tool::Text,
            Ok("select") => Tool::Select,
            Ok("ellipse") => Tool::Ellipse,
            Ok("free-lasso") => Tool::FreeLasso,
            Ok("poly-lasso") => Tool::PolyLasso,
            Ok("zoom") => Tool::Zoom,
            Ok("lasso") => Tool::Lasso,
            Ok("wand") => Tool::MagicWand,
            Ok("objsel") => Tool::ObjectSelect,
            Ok("eraser") => Tool::Eraser,
            Ok("gradient") => Tool::Gradient,
            Ok("dodge") => Tool::Dodge,
            Ok("sponge") => Tool::Sponge,
            Ok("blur") => Tool::Blur,
            Ok("smudge") => Tool::Smudge,
            Ok("bucket") => Tool::Bucket,
            Ok("eyedropper") => Tool::Eyedropper,
            Ok("sampler") => Tool::ColorSampler,
            Ok("ruler") => Tool::Ruler,
            Ok("hand") => Tool::Hand,
            Ok("rotate-view") => Tool::RotateView,
            _ => Tool::Canvas,
        };
        // Window size (`ATELIER_WIDTH` × `ATELIER_HEIGHT`, 1600 × 1250 by default).
        let size = |var, default| {
            std::env::var(var)
                .ok()
                .and_then(|w| w.parse().ok())
                .unwrap_or(default)
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_size([
                size("ATELIER_WIDTH", 1600.0),
                size("ATELIER_HEIGHT", 1250.0),
            ])
            .wgpu()
            .build_eframe(|cc| {
                let mut app = AtelierApp::new(cc, None);
                // A 90 × 95 logo in the middle of a 512 × 512 canvas.
                let mut logo =
                    image::RgbaImage::from_pixel(90, 95, image::Rgba([70, 110, 160, 255]));
                for (x, y, p) in logo.enumerate_pixels_mut() {
                    if (x / 10 + y / 10) % 3 == 0 {
                        *p = image::Rgba([230, 230, 230, 255]);
                    }
                }
                let mut doc = Document::new(logo, Some("logo.webp".into()));
                doc.resize_canvas(-211, -208, 512, 512);
                doc.modified = true;
                if std::env::var("ATELIER_FX").is_ok() {
                    let fx = &mut doc.active_layer_mut().effects;
                    fx.stroke.enabled = true;
                    fx.shadow.enabled = true;
                    fx.shadow.dx = 12.0;
                    fx.shadow.dy = 12.0;
                }
                app.doc = Some(doc);
                // Locked layer, then a text layer above it (active).
                if std::env::var("ATELIER_LOCKED").is_ok()
                    && let Some(doc) = &mut app.doc
                {
                    doc.active_layer_mut().locked = true;
                }
                // Being typed; `paragraph`: in a box, with styled words.
                match std::env::var("ATELIER_TEXT").as_deref() {
                    Ok("paragraph") => {
                        app.create_text(pos2(40.0, 40.0), Some(vec2(330.0, 150.0)));
                        app.restyle_selection(|s| s.size = 30.0);
                        app.type_text("Atelier edits images like a pro: type on the canvas.");
                        if let Some(e) = &mut app.type_tool.edit {
                            (e.anchor, e.caret) = (8, 13);
                        }
                        app.restyle_selection(|s| {
                            (s.color, s.underline, s.weight) = ([200, 40, 40, 255], true, 700)
                        });
                    }
                    Ok(_) => {
                        app.create_text(pos2(120.0, 360.0), None);
                        app.type_text("Atelier");
                    }
                    Err(_) => {}
                }
                // A photo-like image instead of the logo (Object Selection).
                if std::env::var("ATELIER_PHOTO").is_ok() {
                    let photo = object_select::demo_photo();
                    app.doc = Some(Document::new(photo, Some("C:/img/photo.jpg".into())));
                }
                if std::env::var("ATELIER_NODOC").is_ok() {
                    app.doc = None;
                }
                // Start screen: no document, demo recent files.
                if std::env::var("ATELIER_EMPTY").is_ok() {
                    app.doc = None;
                    app.recent = demo_recent_files();
                }
                app.tool = tool;
                // Two more documents in tabs, the second one active.
                if std::env::var("ATELIER_TABS").is_ok() {
                    for (name, color) in [
                        ("vacances-2024-plage.jpg", [200, 140, 80, 255]),
                        (
                            "affiche-concert-tres-long-nom-de-fichier.png",
                            [40, 160, 120, 255],
                        ),
                    ] {
                        let image = image::RgbaImage::from_pixel(300, 200, image::Rgba(color));
                        app.add_tab(Document::new(image, Some(format!("C:/img/{name}").into())));
                    }
                    app.switch_tab(1);
                }
                // Foreground the same grey as the bar: it must still stand out.
                if std::env::var("ATELIER_GREY_COLOR").is_ok() {
                    app.primary = ui_kit::color::BG1;
                }
                // Adjustment open, with demo values.
                let kind = match std::env::var("ATELIER_ADJ").as_deref() {
                    Ok("bc") => Some(AdjustKind::BrightnessContrast),
                    Ok("levels") => Some(AdjustKind::Levels),
                    Ok("curves") => Some(AdjustKind::Curves),
                    Ok("vibrance") => Some(AdjustKind::Vibrance),
                    Ok("hue") => Some(AdjustKind::HueSaturation),
                    Ok("balance") => Some(AdjustKind::ColorBalance),
                    _ => None,
                };
                // BiRefNet downloading, at that fraction (e.g. "0.42").
                if let Some(f) = std::env::var("ATELIER_DOWNLOADING")
                    .ok()
                    .and_then(|f| f.parse().ok())
                {
                    app.downloads.simulate(crate::ai::models::Model::Subject, f);
                }
                match std::env::var("ATELIER_DIALOG").as_deref() {
                    Ok("fill") => app.run(Action::FillDialog),
                    Ok("size") => app.run(Action::ImageSize),
                    Ok("transparent") => app.run(Action::MakeTransparent),
                    Ok("split") => app.run(Action::Split),
                    Ok("canvas") => app.run(Action::CanvasSize),
                    Ok("rotate") => app.run(Action::RotateArbitrary),
                    Ok("models") => app.run(Action::AiModels),
                    Ok("models-delete") => {
                        app.run(Action::AiModels);
                        app.models_window = Some(models_window::ModelsWindow::confirming(
                            crate::ai::models::Model::Objects,
                        ));
                    }
                    Ok("model-prompt") => {
                        app.model_prompt = Some(models_window::ModelPrompt {
                            then: models_window::AfterDownload::ObjectSelection,
                        });
                    }
                    Ok("model-prompt-subject") => {
                        app.model_prompt = Some(models_window::ModelPrompt {
                            then: models_window::AfterDownload::SelectSubject,
                        });
                    }
                    Ok("confirm") => app.confirm = Some(Confirm::CloseDocument),
                    Ok("gradient") => {
                        let mut g = crate::paint::gradient::Preset::Spectrum.gradient();
                        g.opacities[1].opacity = 0.3;
                        app.paint.editor = Some(gradient_editor::GradientEditor::new(g));
                    }
                    Ok("picker") => ui_kit::request_picker(
                        &cc.egui_ctx,
                        ui_kit::PickerRequest {
                            target: egui::Id::new("capture"),
                            color: Color32::from_rgb(70, 110, 160),
                            title: t!("uip-picker-foreground-title"),
                        },
                    ),
                    Ok("new-guide") => app.run(Action::View(rulers::Command::NewGuide)),
                    Ok("guides-grid") => app.run(Action::View(rulers::Command::Preferences)),
                    Ok("swatches") => app.run(Action::Swatches),
                    Ok("measure-panels") => {
                        app.run(Action::Workspace(workspace::Command::Info));
                        app.run(Action::Workspace(workspace::Command::Histogram));
                        app.run(Action::Workspace(workspace::Command::Navigator));
                        if let Some(doc) = &mut app.doc {
                            doc.samplers = vec![
                                crate::document::ColorSampler { x: 100.5, y: 80.5 },
                                crate::document::ColorSampler { x: 300.5, y: 200.5 },
                            ];
                            doc.ruler = Some(crate::document::Measure {
                                vertex: (60.0, 240.0),
                                first: (360.0, 150.0),
                                second: Some((300.0, 280.0)),
                            });
                        }
                    }
                    Ok("history-channels") => {
                        app.run(Action::NewLayer);
                        app.run(Action::Duplicate);
                        app.run(Action::History);
                        app.run(Action::Channels);
                        if let Some(doc) = &mut app.doc {
                            doc.new_channel();
                        }
                    }
                    Ok(
                        what @ ("color-range"
                        | "select-mask"
                        | "feather"
                        | "save-selection"
                        | "transform-selection"
                        | "quick-mask"),
                    ) => app.capture_select(what),
                    Ok(
                        what @ ("actions" | "actions-buttons" | "batch" | "image-processor"
                        | "export-as" | "fit-image"),
                    ) => app.capture_automate(what),
                    Ok(
                        what @ ("color-settings" | "assign-profile" | "convert-profile"
                        | "proof-setup" | "proof-colors"),
                    ) => app.capture_color(what),
                    // Help › Diagnostics, on a tab: `diagnostics`,
                    // `diagnostics-operations`, `-log`, `-documents`, `-system`.
                    Ok(what) if what.starts_with("diagnostics") => {
                        app.capture_diagnostics(what);
                    }
                    _ => {}
                }
                // Groups, masks, clipping, adjustment and fill layers
                // (`ATELIER_LAYERS`; `style`: the Layer Style window).
                if let Ok(what) = std::env::var("ATELIER_LAYERS") {
                    layer_style::capture_layers(&mut app, &what);
                }
                // A turned view, in degrees.
                if let Some(angle) = std::env::var("ATELIER_VIEW_ANGLE")
                    .ok()
                    .and_then(|a| a.parse().ok())
                {
                    app.view_turn.angle = angle;
                }
                // Rulers, two guides and the grid.
                if std::env::var("ATELIER_RULERS").is_ok()
                    && let Some(doc) = &mut app.doc
                {
                    use crate::guides::{Guide, Orientation};
                    doc.guides = vec![
                        Guide::new(Orientation::Vertical, 256.0),
                        Guide::new(Orientation::Horizontal, 160.0),
                    ];
                    let view = &mut app.rulers.settings;
                    (view.rulers, view.grid) = (true, true);
                }
                // Command palette open, with the query given (may be empty).
                if let Ok(query) = std::env::var("ATELIER_PALETTE") {
                    app.palette.open();
                    app.palette.query = query;
                }
                if std::env::var("ATELIER_INVERTED").is_ok() {
                    app.selection = Some(Selection {
                        rect: PixelRect {
                            x: 150,
                            y: 150,
                            w: 200,
                            h: 180,
                        },
                        mask: None,
                        inverted: true,
                    });
                }
                if let Some(kind) = kind {
                    app.run(Action::Adjust(kind));
                    let dialog = app.adjust.as_mut().expect("adjustment open");
                    match &mut dialog.adjustment {
                        Adjustment::BrightnessContrast(bc) => {
                            (bc.brightness, bc.contrast) = (0.4, 0.6);
                        }
                        Adjustment::Levels(lv) => {
                            (lv.rgb.in_black, lv.rgb.in_white) = (40, 220);
                            lv.rgb.gamma = 1.4;
                        }
                        Adjustment::Curves(cv) => {
                            cv.rgb.insert(64.0, 40.0);
                            dialog.point = cv.rgb.insert(192.0, 215.0);
                        }
                        Adjustment::Vibrance(v) => v.vibrance = 0.6,
                        Adjustment::HueSaturation(hs) => hs.hue = 120.0,
                        Adjustment::ColorBalance(cb) => cb.midtones = [0.6, 0.0, -0.4],
                        _ => {}
                    }
                }
                app
            });
        harness.run_steps(4);
        object_select::settle(&mut harness);
        // A menu of the title bar open ("Edit", in the capture's language).
        if let Ok(menu) = std::env::var("ATELIER_MENU") {
            use egui_kittest::kittest::Queryable as _;
            harness.get_by_label(&menu).click();
            harness.run_steps(4);
        }
        // A click at `ATELIER_CLICK` ("x,y"), e.g. to open a drop-down list.
        if let Some((x, y)) = std::env::var("ATELIER_CLICK").ok().and_then(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        }) {
            let pos = pos2(x, y);
            harness.hover_at(pos);
            harness.run_steps(1);
            harness.drag_at(pos);
            harness.run_steps(1);
            harness.event(egui::Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
            harness.run_steps(4);
        }
        // The pointer resting at `ATELIER_HOVER` ("x,y").
        if let Some((x, y)) = std::env::var("ATELIER_HOVER").ok().and_then(|p| {
            let (x, y) = p.split_once(',')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        }) {
            harness.hover_at(pos2(x, y));
            harness.run_steps(4);
        }
        // A drag from "x1,y1" to "x2,y2" (`ATELIER_DRAG`), e.g. to move a dialog.
        if let Some([x1, y1, x2, y2]) = std::env::var("ATELIER_DRAG").ok().and_then(|p| {
            let v: Vec<f32> = p.split(',').filter_map(|n| n.parse().ok()).collect();
            <[f32; 4]>::try_from(v).ok()
        }) {
            let (from, to) = (pos2(x1, y1), pos2(x2, y2));
            harness.hover_at(from);
            harness.run_steps(1);
            harness.drag_at(from);
            harness.run_steps(1);
            for i in 1..=8 {
                harness.hover_at(from.lerp(to, i as f32 / 8.0));
                harness.run_steps(1);
            }
            harness.event(egui::Event::PointerButton {
                pos: to,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            });
            harness.run_steps(4);
        }
        object_select::settle(&mut harness);
        let image = harness.render().expect("render");
        image.save(&out).expect("writing the capture");
    }

    /// Two small images written to the temporary folder, as recent files.
    fn demo_recent_files() -> crate::recent::Recent {
        let dir = crate::testing::test_dir("capture");
        let mut paths = Vec::new();
        for (name, (w, h), color) in [
            ("LOGO-VTL.png", (792, 261), [4, 49, 59]),
            ("vacances-2024-plage.jpg", (640, 480), [200, 140, 80]),
        ] {
            let path = dir.join(name);
            image::RgbImage::from_pixel(w, h, image::Rgb(color))
                .save(&path)
                .expect("demo image");
            paths.push(path);
        }
        crate::recent::Recent::with_paths(paths)
    }

    /// The adjustments menu lists each adjustment once, under its window title.
    #[test]
    fn adjustment_menu_matches_titles() {
        for (i, a) in ADJUSTMENTS.iter().enumerate() {
            assert_eq!(a.kind.initial().kind(), a.kind);
            // "…" when a window opens.
            let title = a.kind.initial().title();
            let label = a.label();
            assert!(label == title || label == format!("{title}…"));
            assert!(ADJUSTMENTS[..i].iter().all(|b| b.kind != a.kind));
        }
    }

    /// Every non-ASCII character of the interface must exist in egui's
    /// proportional fonts, otherwise it shows as an empty box.
    #[test]
    fn ui_symbols_exist_in_egui_fonts() {
        let fonts: Vec<ttf_parser::Face> = [
            epaint_default_fonts::UBUNTU_LIGHT,
            epaint_default_fonts::NOTO_EMOJI_REGULAR,
            epaint_default_fonts::EMOJI_ICON,
            egui_phosphor::Variant::Regular.font_bytes(),
        ]
        .into_iter()
        .map(|data| ttf_parser::Face::parse(data, 0).expect("valid embedded font"))
        .collect();
        let sources = [
            include_str!("mod.rs"),
            include_str!("menus.rs"),
            include_str!("options_bar.rs"),
            include_str!("right_panel.rs"),
            include_str!("status_bar.rs"),
            include_str!("titlebar.rs"),
            include_str!("palette.rs"),
            include_str!("toolbar.rs"),
            include_str!("canvas.rs"),
            include_str!("dialogs.rs"),
            include_str!("filters_ui.rs"),
            include_str!("camera_raw_ui.rs"),
            include_str!("select_tools.rs"),
            include_str!("welcome.rs"),
        ];
        // Test code is not displayed: only what precedes it is looked at.
        let code = sources.iter().flat_map(|source| {
            let end = source
                .find("#[cfg(test)]\nmod tests")
                .unwrap_or(source.len());
            source[..end]
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
        });
        // Interface text lives in the translation files (`#`: comments).
        let translations = [
            include_str!("../../locales/en.ftl"),
            include_str!("../../locales/fr.ftl"),
        ];
        let texts = translations
            .iter()
            .flat_map(|ftl| ftl.lines())
            .filter(|l| !l.trim_start().starts_with('#'));
        let missing: std::collections::BTreeSet<char> = code
            .chain(texts)
            .flat_map(str::chars)
            .filter(|c| !c.is_ascii() && fonts.iter().all(|f| f.glyph_index(*c).is_none()))
            .collect();
        assert!(
            missing.is_empty(),
            "characters missing from egui's fonts: {missing:?}"
        );
    }
}

#[cfg(test)]
mod clip18_tests;
