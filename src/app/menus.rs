//! Menu bar contents, shared by the title bar and the command palette.

use super::keys;
use super::*;
use crate::i18n::{self, Lang, t};

impl AtelierApp {
    /// Photoshop's menus and labels, reduced to what Atelier can do.
    pub(super) fn menus(&self) -> Vec<(String, Vec<MenuEntry>)> {
        use MenuEntry::{Check, Choice, Item, Separator, Submenu};
        let has_doc = self.doc.is_some();
        let has_sel = self.selection.is_some();
        let picked = if has_doc { self.selected_indices().len() } else { 0 };
        let align = |label: String, op: AlignOp| Item(label, has_doc, None, Action::Align(op));
        let can_undo = self.doc.as_ref().is_some_and(Document::can_undo);
        let can_redo = self.doc.as_ref().is_some_and(Document::can_redo);
        let can_merge = self
            .doc
            .as_ref()
            .is_some_and(|d| d.active > 0 || d.active_layer().is_group());
        let layer = self.doc.as_ref().map(Document::active_layer);
        let can_reselect = has_doc && self.last_selection.is_some();
        let has_artboards = self.doc.as_ref().is_some_and(Document::has_artboards);
        vec![
            (
                t!("menu-file"),
                vec![
                    Item(
                        t!("artboard-menu-new-document"),
                        true,
                        Some(&new_document::SHORTCUT_NEW),
                        Action::NewDocument,
                    ),
                    Item(
                        t!("menu-file-open"),
                        true,
                        Some(&SHORTCUT_OPEN),
                        Action::Open,
                    ),
                    Submenu(t!("ui3-menu-open-recent"), self.recent_menu()),
                    Item(
                        t!("smart-menu-place-embedded"),
                        true,
                        Some(&SHORTCUT_IMPORT),
                        Action::Import,
                    ),
                    Item(
                        t!("smart-menu-place-linked"),
                        has_doc,
                        None,
                        Action::Smart(smart_ui::Command::PlaceLinked),
                    ),
                    Separator,
                    Item(
                        t!("menu-file-close"),
                        has_doc,
                        Some(&SHORTCUT_CLOSE),
                        Action::CloseDocument,
                    ),
                    Item(
                        t!("menu-file-save"),
                        has_doc,
                        Some(&SHORTCUT_SAVE),
                        Action::Save,
                    ),
                    Item(
                        t!("menu-file-save-as"),
                        has_doc,
                        Some(&SHORTCUT_SAVE_AS),
                        Action::SaveAs,
                    ),
                    Submenu(
                        t!("actions-menu-export"),
                        vec![
                            Item(
                                t!("actions-quick-export"),
                                has_doc,
                                Some(&export_as::SHORTCUT_QUICK_EXPORT),
                                Action::Automate(actions_panel::Command::QuickExport),
                            ),
                            Item(
                                t!("file-menu-export-as"),
                                has_doc,
                                Some(&SHORTCUT_EXPORT_AS),
                                Action::ExportAs,
                            ),
                            Item(
                                t!("svg-export-menu"),
                                has_doc,
                                None,
                                Action::ExportSvg,
                            ),
                            Separator,
                            Item(
                                t!("artboard-menu-to-files"),
                                has_artboards,
                                None,
                                Action::Artboard(artboard_tool::Command::ToFiles),
                            ),
                        ],
                    ),
                    Separator,
                    Submenu(
                        t!("actions-menu-automate"),
                        vec![
                            Item(
                                t!("actions-batch-menu"),
                                true,
                                None,
                                Action::Automate(actions_panel::Command::Batch),
                            ),
                            Item(
                                t!("actions-fit-image-menu"),
                                has_doc,
                                None,
                                Action::Automate(actions_panel::Command::FitImage),
                            ),
                        ],
                    ),
                    Submenu(
                        t!("actions-menu-scripts"),
                        vec![Item(
                            t!("actions-processor-menu"),
                            true,
                            None,
                            Action::Automate(actions_panel::Command::ImageProcessor),
                        )],
                    ),
                    Separator,
                    Item(
                        t!("menu-file-quit"),
                        true,
                        Some(&SHORTCUT_QUIT),
                        Action::Quit,
                    ),
                ],
            ),
            (
                t!("menu-edit"),
                vec![
                    Item(
                        t!("menu-edit-undo"),
                        can_undo,
                        Some(&SHORTCUT_UNDO),
                        Action::Undo,
                    ),
                    Item(
                        t!("menu-edit-redo"),
                        can_redo,
                        Some(&SHORTCUT_REDO),
                        Action::Redo,
                    ),
                    Item(
                        match self.doc.as_ref().and_then(Document::fade_name) {
                            Some(name) => t!("adjust8-menu-fade", name = name),
                            None => t!("adjust8-menu-fade-none"),
                        },
                        self.doc.as_ref().is_some_and(|d| d.fade_name().is_some()),
                        Some(&fade_stroke::SHORTCUT_FADE),
                        Action::Fade,
                    ),
                    Separator,
                    Item(
                        t!("menu-edit-cut"),
                        has_doc && !self.transform_pending(),
                        Some(&SHORTCUT_CUT),
                        Action::Cut,
                    ),
                    Item(
                        t!("menu-edit-copy"),
                        has_doc && !self.transform_pending(),
                        Some(&SHORTCUT_COPY),
                        Action::Copy,
                    ),
                    Item(
                        t!("files3-menu-copy-merged"),
                        has_doc && !self.transform_pending(),
                        Some(&SHORTCUT_COPY_MERGED),
                        Action::CopyMerged,
                    ),
                    Item(
                        t!("menu-edit-paste"),
                        true,
                        Some(&SHORTCUT_PASTE),
                        Action::Paste,
                    ),
                    Submenu(
                        t!("files3-menu-paste-special"),
                        vec![
                            Item(
                                t!("files3-menu-paste-in-place"),
                                has_doc,
                                Some(&SHORTCUT_PASTE_IN_PLACE),
                                Action::PasteInPlace,
                            ),
                            Item(
                                t!("files3-menu-paste-into"),
                                has_doc && has_sel,
                                Some(&SHORTCUT_PASTE_INTO),
                                Action::PasteInto,
                            ),
                        ],
                    ),
                    Item(t!("menu-edit-clear"), has_sel, None, Action::ClearSelection),
                    Separator,
                    Item(
                        t!("menu-edit-fill-foreground"),
                        has_doc,
                        Some(&SHORTCUT_FILL_PRIMARY),
                        Action::FillPrimary,
                    ),
                    Item(
                        t!("menu-edit-fill-background"),
                        has_doc,
                        Some(&SHORTCUT_FILL_SECONDARY),
                        Action::FillSecondary,
                    ),
                    Item(
                        t!("menu-edit-fill"),
                        has_doc,
                        Some(&SHORTCUT_FILL_DIALOG),
                        Action::FillDialog,
                    ),
                    Item(
                        t!("adjust8-menu-stroke"),
                        !self.smart_filters_apply() && self.can_stroke(),
                        None,
                        Action::Stroke,
                    ),
                    Item(
                        t!("retouch-menu-content-aware-fill"),
                        has_doc && has_sel,
                        None,
                        Action::ContentAwareFill,
                    ),
                    Item(
                        t!("pattern8-menu-define"),
                        self.define_pattern_refusal().is_none(),
                        None,
                        Action::DefinePattern,
                    ),
                    Separator,
                    Item(
                        t!("menu-edit-free-transform"),
                        has_doc,
                        Some(&SHORTCUT_FREE_TRANSFORM),
                        Action::Transform(transform::Command::Free),
                    ),
                    Submenu(
                        t!("xform-menu"),
                        self.transform_menu(has_doc)
                            .into_iter()
                            .chain(self.vop_transform_entries())
                            .collect(),
                    ),
                ]
                .into_iter()
                .chain(self.color_edit_entries())
                .chain([
                    Separator,
                    Item(t!("models-menu"), true, None, Action::AiModels),
                    Submenu(
                        t!("uip-menu-preferences"),
                        vec![
                            Item(
                                t!("uip-menu-guides-grid"),
                                true,
                                None,
                                Action::View(rulers::Command::Preferences),
                            ),
                            Separator,
                            Check(
                                t!("update-menu-automatic"),
                                true,
                                self.updates.settings.automatic,
                                None,
                                Action::Workspace(workspace::Command::AutomaticUpdates),
                            ),
                        ],
                    ),
                    Submenu(
                        t!("menu-edit-language"),
                        Lang::ALL
                            .into_iter()
                            .map(|l| {
                                let name = l.native_name().to_owned();
                                Choice(name, l == i18n::lang(), Action::SetLanguage(l))
                            })
                            .collect(),
                    ),
                ])
                .collect(),
            ),
            (
                t!("menu-image"),
                vec![
                    Submenu(t!("color-menu-mode"), self.mode_menu()),
                    Separator,
                    Submenu(
                        t!("menu-image-adjustments"),
                        ADJUSTMENTS
                            .iter()
                            .flat_map(|a| {
                                // Separators where Photoshop has them.
                                let sep = matches!(a.kind, AdjustKind::Vibrance | AdjustKind::Invert)
                                    .then_some(Separator);
                                sep.into_iter().chain([Item(
                                    a.label(),
                                    has_doc && !self.smart_filters_apply(),
                                    a.shortcut,
                                    Action::Adjust(a.kind),
                                )])
                            })
                            .chain([
                                Separator,
                                Item(
                                    t!("input6-menu-desaturate"),
                                    has_doc && !self.smart_filters_apply(),
                                    Some(&SHORTCUT_DESATURATE),
                                    Action::Desaturate,
                                ),
                            ])
                            .collect(),
                    ),
                    Separator,
                    Item(
                        t!("adjust8-auto-tone"),
                        has_doc && !self.smart_filters_apply(),
                        Some(&fade_stroke::SHORTCUT_AUTO_TONE),
                        Action::AutoAdjust(crate::pixel_ops::AutoMode::Tone),
                    ),
                    Item(
                        t!("adjust8-auto-contrast"),
                        has_doc && !self.smart_filters_apply(),
                        Some(&fade_stroke::SHORTCUT_AUTO_CONTRAST),
                        Action::AutoAdjust(crate::pixel_ops::AutoMode::Contrast),
                    ),
                    Item(
                        t!("adjust8-auto-color"),
                        has_doc && !self.smart_filters_apply(),
                        Some(&fade_stroke::SHORTCUT_AUTO_COLOR),
                        Action::AutoAdjust(crate::pixel_ops::AutoMode::Color),
                    ),
                    Separator,
                    Item(
                        t!("menu-image-image-size"),
                        has_doc,
                        Some(&SHORTCUT_IMAGE_SIZE),
                        Action::ImageSize,
                    ),
                    Item(
                        t!("menu-image-canvas-size"),
                        has_doc,
                        Some(&SHORTCUT_CANVAS_SIZE),
                        Action::CanvasSize,
                    ),
                    Submenu(
                        t!("menu-image-rotation"),
                        vec![
                            Item(
                                t!("menu-image-rotate-180"),
                                has_doc,
                                None,
                                Action::RotateCanvas(180),
                            ),
                            Item(
                                t!("menu-image-rotate-cw"),
                                has_doc,
                                None,
                                Action::RotateCanvas(90),
                            ),
                            Item(
                                t!("menu-image-rotate-ccw"),
                                has_doc,
                                None,
                                Action::RotateCanvas(270),
                            ),
                            Item(
                                t!("menu-image-rotate-arbitrary"),
                                has_doc,
                                None,
                                Action::RotateArbitrary,
                            ),
                            Separator,
                            Item(
                                t!("menu-image-flip-horizontal"),
                                has_doc,
                                None,
                                Action::FlipCanvas(true),
                            ),
                            Item(
                                t!("menu-image-flip-vertical"),
                                has_doc,
                                None,
                                Action::FlipCanvas(false),
                            ),
                        ],
                    ),
                    Separator,
                    Item(
                        t!("menu-image-crop"),
                        self.selection.as_ref().is_some_and(|s| !s.inverted),
                        None,
                        Action::CropToSelection,
                    ),
                    Item(
                        t!("menu-image-crop-to-element"),
                        has_doc,
                        None,
                        Action::CropToElement,
                    ),
                    Item(t!("menu-image-trim"), has_doc, None, Action::CropToContent),
                ],
            ),
            (
                t!("menu-layer"),
                vec![
                    // New layers, groups and artboards: a submenu, so that
                    // the menu fits in a 720 px high window.
                    Submenu(
                        t!("menu-layer-new-submenu"),
                        vec![
                            Item(
                                t!("menu-layer-new-layer"),
                                has_doc,
                                Some(&SHORTCUT_NEW_LAYER),
                                Action::NewLayer,
                            ),
                            Item(
                                t!("menu-layer-via-copy"),
                                has_doc,
                                Some(&SHORTCUT_DUPLICATE),
                                Action::LayerFromSelection,
                            ),
                            Item(
                                t!("input6-menu-layer-via-cut"),
                                has_doc && self.selection.is_some(),
                                Some(&SHORTCUT_LAYER_VIA_CUT),
                                Action::LayerViaCut,
                            ),
                            Item(t!("menu-layer-new-group"), has_doc, None, Action::NewGroup),
                            Separator,
                            Item(
                                t!("menu-layer-new-artboard"),
                                has_doc,
                                None,
                                Action::Artboard(artboard_tool::Command::New),
                            ),
                            Item(
                                t!("artboard-menu-from-group"),
                                layer.is_some_and(|l| l.is_group() && l.artboard.is_none() && l.depth == 0),
                                None,
                                Action::Artboard(artboard_tool::Command::FromGroup),
                            ),
                            Item(
                                t!("artboard-menu-from-layers"),
                                layer.is_some_and(|l| l.artboard.is_none()),
                                None,
                                Action::Artboard(artboard_tool::Command::FromLayers),
                            ),
                        ],
                    ),
                    Item(t!("menu-layer-duplicate"), has_doc, None, Action::Duplicate),
                    Item(t!("menu-layer-delete"), has_doc, None, Action::Delete),
                    Submenu(t!("core-menu-layer-style"), self.style_menu()),
                    Submenu(t!("core-menu-new-fill-layer"), self.new_fill_menu()),
                    Submenu(
                        t!("core-menu-new-adjustment-layer"),
                        self.new_adjustment_menu(),
                    ),
                    Submenu(t!("core-menu-layer-mask"), self.mask_menu()),
                    Item(
                        if layer.is_some_and(|l| l.clipped) {
                            t!("core-menu-release-clipping")
                        } else {
                            t!("core-menu-create-clipping")
                        },
                        layer.is_some_and(|l| !l.is_group()),
                        Some(&SHORTCUT_CLIPPING),
                        Action::ToggleClipping,
                    ),
                    Submenu(t!("smart-menu"), self.smart_menu()),
                    Item(
                        t!("vector-menu-rasterize"),
                        layer.is_some_and(Layer::is_live),
                        None,
                        Action::Rasterize,
                    ),
                    Submenu(t!("shp-menu-path"), {
                        let mut path = self.path_edit_menu();
                        path.push(Separator);
                        path.extend(self.vop_path_menu());
                        path
                    }),
                    Submenu(t!("vop-menu-repeat"), self.vop_repeat_menu()),
                    Submenu(t!("vop-menu-blend"), self.vop_blend_menu()),
                    Item(
                        t!("trc-menu"),
                        layer.is_some_and(|l| matches!(l.kind, LayerKind::Pixels)),
                        None,
                        Action::ImageTrace,
                    ),
                    Submenu(t!("trc-path-menu"), self.type_path_menu()),
                    Separator,
                    Item(
                        t!("core-menu-group-layers"),
                        has_doc,
                        Some(&SHORTCUT_GROUP),
                        Action::GroupLayers,
                    ),
                    // An artboard: Ungroup Artboards in its place (one row
                    // less, for the menu to fit in 720 px).
                    if layer.is_some_and(|l| l.artboard.is_some()) {
                        Item(
                            t!("artboard-menu-ungroup"),
                            true,
                            None,
                            Action::Artboard(artboard_tool::Command::Ungroup),
                        )
                    } else {
                        Item(
                            t!("core-menu-ungroup-layers"),
                            layer.is_some_and(Layer::is_group),
                            Some(&SHORTCUT_UNGROUP),
                            Action::Ungroup,
                        )
                    },
                    Submenu(
                        t!("menu-layer-arrange"),
                        vec![
                            Item(
                                t!("menu-layer-bring-to-front"),
                                has_doc,
                                Some(&SHORTCUT_TO_FRONT),
                                Action::BringToFront,
                            ),
                            Item(
                                t!("menu-layer-bring-forward"),
                                has_doc,
                                Some(&SHORTCUT_RAISE),
                                Action::Raise,
                            ),
                            Item(
                                t!("menu-layer-send-backward"),
                                has_doc,
                                Some(&SHORTCUT_LOWER),
                                Action::Lower,
                            ),
                            Item(
                                t!("menu-layer-send-to-back"),
                                has_doc,
                                Some(&SHORTCUT_TO_BACK),
                                Action::SendToBack,
                            ),
                        ],
                    ),
                    Submenu(
                        if has_sel {
                            t!("tools6-menu-align-to-selection")
                        } else {
                            t!("tools6-menu-align")
                        },
                        vec![
                            align(t!("tools6-menu-align-top"), AlignOp::Top),
                            align(t!("tools6-menu-align-center-v"), AlignOp::CenterV),
                            align(t!("tools6-menu-align-bottom"), AlignOp::Bottom),
                            Separator,
                            align(t!("tools6-menu-align-left"), AlignOp::Left),
                            align(t!("tools6-menu-align-center-h"), AlignOp::CenterH),
                            align(t!("tools6-menu-align-right"), AlignOp::Right),
                            // Distribute, with them (a row less in the menu).
                            Separator,
                            Item(
                                t!("tools6-menu-distribute-h"),
                                picked >= 3,
                                None,
                                Action::Align(AlignOp::DistributeH),
                            ),
                            Item(
                                t!("tools6-menu-distribute-v"),
                                picked >= 3,
                                None,
                                Action::Align(AlignOp::DistributeV),
                            ),
                        ],
                    ),
                    Item(
                        if self.selection_hidden() {
                            t!("ui5-menu-show-layers")
                        } else {
                            t!("ui5-menu-hide-layers")
                        },
                        has_doc,
                        Some(&SHORTCUT_HIDE_LAYERS),
                        Action::ToggleVisibility,
                    ),
                    Submenu(t!("layers8-menu-lock"), {
                        // Lock All first (a row less in the menu).
                        let mut lock = vec![
                            Item(
                                t!("menu-layer-toggle-lock"),
                                has_doc,
                                Some(&SHORTCUT_TOGGLE_LOCK),
                                Action::ToggleLock,
                            ),
                            Separator,
                        ];
                        lock.extend(self.lock_menu());
                        lock
                    }),
                    Separator,
                    Item(
                        if layer.is_some_and(Layer::is_group) {
                            t!("core-menu-merge-group")
                        } else {
                            t!("menu-layer-merge-down")
                        },
                        can_merge,
                        Some(&SHORTCUT_MERGE_DOWN),
                        Action::MergeDown,
                    ),
                    Item(
                        t!("menu-layer-merge-visible"),
                        has_doc,
                        Some(&SHORTCUT_MERGE_VISIBLE),
                        Action::MergeVisible,
                    ),
                    // Stamp Visible: its shortcut only, as in other
                    // editors (the menu fits in 720 px).
                    Item(
                        t!("menu-layer-flatten"),
                        has_doc,
                        None,
                        Action::FlattenImage,
                    ),
                    Separator,
                    Item(
                        t!("menu-layer-remove-background"),
                        has_doc && self.subject_job.is_none(),
                        None,
                        Action::RemoveBackground,
                    ),
                    Item(
                        t!("menu-layer-make-transparent"),
                        has_doc,
                        None,
                        Action::MakeTransparent,
                    ),
                    Item(t!("menu-layer-split"), has_doc, None, Action::Split),
                ],
            ),
            (
                t!("menu-select"),
                vec![
                    Item(
                        t!("menu-select-all"),
                        has_doc,
                        Some(&SHORTCUT_SELECT_ALL),
                        Action::SelectAll,
                    ),
                    Item(
                        t!("menu-select-deselect"),
                        has_sel,
                        Some(&SHORTCUT_DESELECT),
                        Action::Deselect,
                    ),
                    Item(
                        t!("menu-select-reselect"),
                        can_reselect,
                        Some(&SHORTCUT_RESELECT),
                        Action::Reselect,
                    ),
                    Item(
                        t!("menu-select-inverse"),
                        has_sel,
                        Some(&SHORTCUT_INVERT_SELECTION),
                        Action::InvertSelection,
                    ),
                    Separator,
                    Item(
                        t!("sel-menu-color-range"),
                        has_doc,
                        None,
                        Action::Select(select_menu::Command::ColorRange),
                    ),
                    Item(
                        t!("menu-select-subject"),
                        has_doc && self.subject_job.is_none(),
                        None,
                        Action::SelectSubject,
                    ),
                ]
                .into_iter()
                .chain(self.select_menu_entries())
                .collect(),
            ),
            self.filter_menu(),
            (
                t!("menu-view"),
                self.color_view_entries()
                    .into_iter()
                    .chain([
                        Item(
                            t!("menu-view-zoom-in"),
                            has_doc,
                            Some(&SHORTCUT_ZOOM_IN),
                            Action::ZoomIn,
                        ),
                        Item(
                            t!("menu-view-zoom-out"),
                            has_doc,
                            Some(&SHORTCUT_ZOOM_OUT),
                            Action::ZoomOut,
                        ),
                        Item(
                            t!("menu-view-fit-on-screen"),
                            has_doc,
                            Some(&SHORTCUT_FIT),
                            Action::Fit,
                        ),
                        Item(
                            t!("zoombar-actual-pixels"),
                            has_doc,
                            Some(&SHORTCUT_ACTUAL),
                            Action::ActualSize,
                        ),
                    ])
                    .chain(self.view_menu_entries())
                    .chain(self.screen_mode_entries())
                    .collect(),
            ),
            (t!("uip-menu-window"), self.window_menu()),
            (t!("ui3-menu-help"), self.help_menu()),
        ]
    }

    /// Layer › Layer Mask.
    pub(super) fn mask_menu(&self) -> Vec<MenuEntry> {
        use MenuEntry::{Item, Separator};
        let layer = self.doc.as_ref().map(Document::active_layer);
        let mask = layer.and_then(|l| l.mask.as_ref());
        let (can_add, has) = (layer.is_some() && mask.is_none(), mask.is_some());
        let sel = self.selection.is_some();
        vec![
            Item(
                t!("core-mask-reveal-all"),
                can_add,
                None,
                Action::AddMask(NewMask::RevealAll),
            ),
            Item(
                t!("core-mask-hide-all"),
                can_add,
                None,
                Action::AddMask(NewMask::HideAll),
            ),
            Item(
                t!("core-mask-reveal-selection"),
                can_add && sel,
                None,
                Action::AddMask(NewMask::RevealSelection),
            ),
            Item(
                t!("core-mask-hide-selection"),
                can_add && sel,
                None,
                Action::AddMask(NewMask::HideSelection),
            ),
            Separator,
            Item(t!("core-mask-delete"), has, None, Action::DeleteMask),
            Item(
                t!("core-mask-apply"),
                has && layer.is_some_and(Layer::has_pixels),
                None,
                Action::ApplyMask,
            ),
            Separator,
            Item(
                if mask.is_some_and(|m| !m.enabled) {
                    t!("core-mask-enable")
                } else {
                    t!("core-mask-disable")
                },
                has,
                None,
                Action::ToggleMaskEnabled,
            ),
            Item(
                if mask.is_some_and(|m| !m.linked()) {
                    t!("core-mask-link")
                } else {
                    t!("core-mask-unlink")
                },
                has,
                None,
                Action::ToggleMaskLink,
            ),
        ]
    }

    /// Right-click menu of a layer in the Layers panel.
    pub(super) fn layer_menu(&self) -> Vec<MenuEntry> {
        use MenuEntry::{Item, Separator};
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let n = doc.layers.len();
        vec![
            Item(t!("menu-layer-duplicate"), true, None, Action::Duplicate),
            Item(t!("menu-layer-delete"), n > 1, None, Action::Delete),
            Item(
                t!("menu-layer-toggle-lock"),
                true,
                Some(&SHORTCUT_TOGGLE_LOCK),
                Action::ToggleLock,
            ),
            Separator,
            Item(
                format!("{}…", t!("core-blending-options")),
                doc.active_layer().styleable(),
                None,
                Action::LayerStyle(None),
            ),
            Item(
                t!("smart-menu-convert"),
                true,
                None,
                Action::Smart(smart_ui::Command::Convert),
            ),
            Item(
                t!("smart-menu-edit-contents"),
                doc.active_layer().is_smart(),
                None,
                Action::Smart(smart_ui::Command::EditContents),
            ),
            Item(
                t!("vector-menu-rasterize"),
                doc.active_layer().is_live(),
                None,
                Action::Rasterize,
            ),
            Item(
                if doc.active_layer().clipped {
                    t!("core-menu-release-clipping")
                } else {
                    t!("core-menu-create-clipping")
                },
                !doc.active_layer().is_group(),
                Some(&SHORTCUT_CLIPPING),
                Action::ToggleClipping,
            ),
            Separator,
            Item(
                t!("menu-layer-merge-down"),
                doc.active > 0,
                Some(&SHORTCUT_MERGE_DOWN),
                Action::MergeDown,
            ),
            Item(
                t!("menu-layer-merge-visible"),
                n > 1,
                Some(&SHORTCUT_MERGE_VISIBLE),
                Action::MergeVisible,
            ),
            Item(t!("menu-layer-flatten"), true, None, Action::FlattenImage),
        ]
    }
}

/// Entries of a menu (and of its submenus); the clicked action goes into `action`.
pub(super) fn menu_entries(ui: &mut egui::Ui, entries: &[MenuEntry], action: &mut Option<Action>) {
    explained_menu_entries(ui, entries, action, &|_| None);
}

/// Why a greyed command can't run, for its tooltip.
pub(super) type Why<'a> = &'a dyn Fn(Action) -> Option<String>;

/// Entries of a menu, a greyed one saying why (`why`) when hovered.
pub(super) fn explained_menu_entries(
    ui: &mut egui::Ui,
    entries: &[MenuEntry],
    action: &mut Option<Action>,
    why: Why<'_>,
) {
    // Next to options, plain items keep the room of their check mark too.
    let indent = entries.iter().any(|e| matches!(e, MenuEntry::Check(..)));
    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                // Tighter than egui's: the Layer menu fits in 720 px.
                ui.add(egui::Separator::default().spacing(2.0));
            }
            MenuEntry::Submenu(label, sub) => {
                // Aligned with the items next to options, like them.
                let text: egui::WidgetText = if indent {
                    let mut text = egui::text::LayoutJob::default();
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let format = |color| egui::TextFormat::simple(font.clone(), color);
                    text.append(icon::CHECK, 0.0, format(Color32::TRANSPARENT));
                    text.append(label, 6.0, format(Color32::PLACEHOLDER));
                    text.into()
                } else {
                    label.as_str().into()
                };
                // Nothing in it can run: greyed, saying why.
                let enabled = sub.iter().any(|e| match e {
                    MenuEntry::Item(_, enabled, ..) | MenuEntry::Check(_, enabled, ..) => *enabled,
                    MenuEntry::Choice(..) | MenuEntry::Submenu(..) => true,
                    MenuEntry::Separator | MenuEntry::Unavailable(..) => false,
                });
                if !enabled {
                    let reason = sub.iter().find_map(|e| match e {
                        MenuEntry::Item(_, _, _, act) => why(*act),
                        MenuEntry::Unavailable(_, why) => Some(why.clone()),
                        _ => None,
                    });
                    // The arrow no brighter than its greyed label.
                    let arrow = egui::RichText::new("⏵").color(ui_kit::color::DISABLED);
                    let text = greyed(label, indent);
                    let response = add_greyed(ui, egui::Button::new(text).right_text(arrow));
                    let name = format!("{label} ⏵");
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, false, &name)
                    });
                    if let Some(reason) = reason {
                        response.on_disabled_hover_text(reason);
                    }
                    continue;
                }
                let response = ui.menu_button(text, |ui| {
                    // Never taller than the window: it scrolls.
                    let most = ui.ctx().content_rect().height() - 16.0;
                    scrolling_menu(ui, label, most, |ui| {
                        explained_menu_entries(ui, sub, action, why);
                    });
                });
                if indent {
                    // As egui names a submenu.
                    let name = format!("{label} ⏵");
                    response.response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name)
                    });
                }
            }
            MenuEntry::Item(label, enabled, shortcut, act) => {
                let mut button = if !*enabled {
                    egui::Button::new(greyed(label, indent))
                } else if indent {
                    let mut text = egui::text::LayoutJob::default();
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let format = |color| egui::TextFormat::simple(font.clone(), color);
                    text.append(icon::CHECK, 0.0, format(Color32::TRANSPARENT));
                    text.append(label, 6.0, format(Color32::PLACEHOLDER));
                    egui::Button::new(text)
                } else {
                    egui::Button::new(label.as_str())
                };
                let key = shortcut.map(|s| keys::shortcut(ui.ctx(), s));
                if let Some(key) = &key {
                    button = button.shortcut_text(shortcut_text(key, *enabled));
                }
                let response = if *enabled {
                    ui.add(button)
                } else {
                    add_greyed(ui, button)
                };
                if indent {
                    // Named without the room left for the mark (and with
                    // its keys, as egui names a button).
                    let name = match &key {
                        Some(key) => format!("{label} {key}"),
                        None => label.clone(),
                    };
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, *enabled, &name)
                    });
                }
                if !*enabled && let Some(text) = why(*act) {
                    response.clone().on_disabled_hover_text(text);
                }
                if response.clicked() {
                    *action = Some(*act);
                }
            }
            MenuEntry::Choice(label, selected, act) => {
                if ui.radio(*selected, label.as_str()).clicked() {
                    *action = Some(*act);
                }
            }
            MenuEntry::Unavailable(label, why) => {
                // Aligned with the options around it.
                let response = add_greyed(ui, egui::Button::new(greyed(label, true)));
                // Named without the room left for the mark.
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, false, label)
                });
                response.on_disabled_hover_text(why.as_str());
            }
            MenuEntry::Check(label, enabled, checked, shortcut, act) => {
                // A check mark in front, room kept for it when off.
                let mut text = egui::text::LayoutJob::default();
                let font = egui::TextStyle::Button.resolve(ui.style());
                let mark = if *checked {
                    ui.visuals().text_color()
                } else {
                    Color32::TRANSPARENT
                };
                let format = |color| egui::TextFormat::simple(font.clone(), color);
                let color = if *enabled {
                    Color32::PLACEHOLDER
                } else {
                    ui_kit::color::DISABLED
                };
                let mark = if *checked && !*enabled {
                    ui_kit::color::DISABLED
                } else {
                    mark
                };
                text.append(icon::CHECK, 0.0, format(mark));
                text.append(label, 6.0, format(color));
                let mut button = egui::Button::new(text);
                let key = shortcut.map(|s| keys::shortcut(ui.ctx(), s));
                if let Some(key) = &key {
                    button = button.shortcut_text(shortcut_text(key, *enabled));
                }
                let response = if *enabled {
                    ui.add(button)
                } else {
                    add_greyed(ui, button)
                };
                // An option, on or off, named without its mark (and with its
                // keys, as egui names a button).
                let name = match &key {
                    Some(key) => format!("{label} {key}"),
                    None => label.clone(),
                };
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Checkbox, *enabled, *checked, &name)
                });
                if !*enabled && let Some(text) = why(*act) {
                    response.clone().on_disabled_hover_text(text);
                }
                if response.clicked() {
                    *action = Some(*act);
                }
            }
        }
    }
}

/// A greyed item's label, in [`ui_kit::color::DISABLED`] (`indent`: with
/// the room of a check mark).
fn greyed(label: &str, indent: bool) -> egui::text::LayoutJob {
    let mut text = egui::text::LayoutJob::default();
    let font = egui::FontId::proportional(ui_kit::TEXT_SIZE);
    let format = |color| egui::TextFormat::simple(font.clone(), color);
    if indent {
        text.append(icon::CHECK, 0.0, format(Color32::TRANSPARENT));
    }
    text.append(label, if indent { 6.0 } else { 0.0 }, format(ui_kit::color::DISABLED));
    text
}

/// A shortcut beside an item, greyed with it.
fn shortcut_text(key: &str, enabled: bool) -> egui::RichText {
    let text = egui::RichText::new(key);
    if enabled {
        text
    } else {
        text.color(ui_kit::color::DISABLED)
    }
}

/// A greyed item: its own colors (DISABLED, 5:1 on the menu) rather than
/// faded, which left it nearly as bright as the others.
fn add_greyed(ui: &mut egui::Ui, button: egui::Button<'_>) -> egui::Response {
    ui.scope(|ui| {
        ui.visuals_mut().disabled_alpha = 1.0;
        ui.add_enabled(false, button)
    })
    .inner
}

/// Height of the strips that say a clipped menu goes on.
const MENU_MORE: f32 = 18.0;
/// How fast a clipped menu scrolls under the pointer on such a strip.
const MENU_MORE_SPEED: f32 = 420.0;

/// A menu's contents, scrolling past `max_height`, with a scroll bar always
/// shown and, at each end that has more, a strip with an arrow that scrolls
/// while the pointer is on it.
pub(super) fn scrolling_menu(
    ui: &mut egui::Ui,
    salt: &str,
    max_height: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    // Only when it doesn't fit (its height known from the last frame).
    let id = egui::Id::new(("menu-height", salt));
    let height = ui.ctx().data(|d| d.get_temp::<f32>(id));
    let max_height = max_height.max(80.0);
    let used = if height.is_some_and(|h| h > max_height) {
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let output = egui::ScrollArea::vertical()
            .id_salt(("menu", salt))
            .max_height(max_height)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
                add_contents(ui);
                ui.min_rect().height()
            });
        let used = output.inner;
        let (view, offset) = (output.inner_rect, output.state.offset.y);
        let last = (output.content_size.y - view.height()).max(0.0);
        let strip = |top: f32| Rect::from_x_y_ranges(view.x_range(), top..=top + MENU_MORE);
        let ends = [
            (offset > 0.5, strip(view.top()), icon::CARET_UP, -1.0),
            (
                offset < last - 0.5,
                strip(view.bottom() - MENU_MORE),
                icon::CARET_DOWN,
                1.0,
            ),
        ];
        let mut scrolled = offset;
        for (more, rect, glyph, direction) in ends {
            if !more {
                continue;
            }
            // Above the rows: they aren't hovered or clicked through it.
            let response = ui.interact(
                rect,
                egui::Id::new(("menu-more", salt, glyph)),
                Sense::hover(),
            );
            // A pixel past it, toward the rows: no sliver of a row's text
            // or highlight shows against the strip (its edge falls between
            // pixels).
            let cover = rect.expand2(egui::vec2(0.0, 1.0)).intersect(view);
            ui.painter().rect_filled(cover, 0.0, ui.visuals().window_fill);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(13.0),
                ui_kit::color::TEXT,
            );
            if response.hovered() {
                let dt = ui.input(|i| i.stable_dt).min(0.1);
                scrolled = (offset + direction * MENU_MORE_SPEED * dt).clamp(0.0, last);
                ui.ctx().request_repaint();
            }
        }
        if scrolled != offset {
            let mut state = output.state;
            state.offset.y = scrolled;
            state.store(ui.ctx(), output.id);
        }
        used
    } else {
        let top = ui.cursor().top();
        add_contents(ui);
        ui.min_rect().bottom() - top
    };
    ui.ctx().data_mut(|d| d.insert_temp(id, used));
}
