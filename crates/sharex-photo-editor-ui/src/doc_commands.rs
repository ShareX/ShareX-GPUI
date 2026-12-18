//! The Image, Layer and Select menus' commands that need no dialog (`EditorCommands.Image.cs`, `.Layer.cs`,
//! `.Select.cs`): each edits the active document through the core and records a history state, or says why it can't
//! (`ShowMessage`). The document's changes reach the canvas on the next frame (`take_changes`).

use crate::window::PhotoEditorWindow;
use gpui::{Context, Window};
use sharex_l10n::{photo_editor as s, tr, Key};
use sharex_photo_editor::adjustment::{AdjustmentKind, AdjustmentSettings};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::commands::{CommandOutcome, LayerAlignment, MaskMode};
use sharex_photo_editor::geometry::{Matrix, RectI};
use sharex_photo_editor::imaging::{adjustments, mask_ops, smart_filters};
use sharex_photo_editor::layer::{LayerContent, LayerId};
use sharex_photo_editor::style::LayerStyle;
use sharex_photo_editor::surface::Mask;
use sharex_photo_editor::{transforms, PhotoDocument};

/// The commands this module runs.
pub const PORTED: &[&str] = &[
    "image.mode.grayscale",
    "image.adjust.Invert",
    "image.adjust.Desaturate",
    "image.adjust.equalize",
    "image.autoTone",
    "image.autoContrast",
    "image.autoColor",
    "image.rotate180",
    "image.rotate90cw",
    "image.rotate90ccw",
    "image.flipH",
    "image.flipV",
    "image.crop",
    "image.revealAll",
    "image.duplicate",
    "layer.new",
    "layer.newViaCopy",
    "layer.newViaCut",
    "layer.newGroup",
    "layer.group",
    "layer.ungroup",
    "layer.duplicate",
    "layer.delete",
    "layer.style.copy",
    "layer.style.paste",
    "layer.style.clear",
    "layer.rasterizeStyle",
    "layer.mask.revealAll",
    "layer.mask.hideAll",
    "layer.mask.revealSelection",
    "layer.mask.hideSelection",
    "layer.mask.fromTransparency",
    "layer.mask.delete",
    "layer.mask.apply",
    "layer.mask.toggle",
    "layer.mask.edit",
    "layer.clip",
    "layer.smart.convert",
    "layer.rasterize",
    "layer.arrange.front",
    "layer.arrange.forward",
    "layer.arrange.backward",
    "layer.arrange.back",
    "layer.align.left",
    "layer.align.hcenter",
    "layer.align.right",
    "layer.align.top",
    "layer.align.vcenter",
    "layer.align.bottom",
    "layer.mergeDown",
    "layer.mergeVisible",
    "layer.stampVisible",
    "layer.flatten",
    "layer.lock",
    "layer.link",
    "layer.hide",
    "layer.fromBackground",
    "layer.toBackground",
    "layer.selectNext",
    "layer.selectPrevious",
    "select.all",
    "select.deselect",
    "select.reselect",
    "select.inverse",
    "select.allLayers",
    "select.quickMask",
    "select.load",
    "select.save",
    "type.horizontal",
    "type.vertical",
    "type.sizeUp",
    "type.sizeDown",
    "type.rasterize",
    "type.convertToShape",
    "type.createWorkPath",
    "paths.fromSelection",
];

/// `layer.adjust.<Kind>`: New Adjustment Layer, a command per kind of its menu (`AdjustmentLayerGroups`).
fn adjustment_layer_kind(id: &str) -> Option<AdjustmentKind> {
    let name = id.strip_prefix("layer.adjust.")?;
    crate::commands::ADJUSTMENT_LAYER_GROUPS.iter().flat_map(|g| g.iter()).copied().find(|k| format!("{k:?}") == name)
}

/// The style Copy Layer Style keeps for Paste Layer Style, for every editor window this run (`_copiedStyle`, a
/// static in the reference).
static COPIED_STYLE: std::sync::Mutex<Option<LayerStyle>> = std::sync::Mutex::new(None);

fn copied_style() -> Option<LayerStyle> {
    COPIED_STYLE.lock().map(|s| s.clone()).unwrap_or_default()
}

fn set_copied_style(style: Option<LayerStyle>) {
    if let Ok(mut s) = COPIED_STYLE.lock() {
        *s = style;
    }
}

/// Whether the module runs `id`.
pub fn ports(id: &str) -> bool {
    PORTED.contains(&id) || adjustment_layer_kind(id).is_some() || crate::commands::anti_alias_of(id).is_some()
}

fn alignment(id: &str) -> Option<LayerAlignment> {
    Some(match id {
        "layer.align.left" => LayerAlignment::Left,
        "layer.align.hcenter" => LayerAlignment::HorizontalCenter,
        "layer.align.right" => LayerAlignment::Right,
        "layer.align.top" => LayerAlignment::Top,
        "layer.align.vcenter" => LayerAlignment::VerticalCenter,
        "layer.align.bottom" => LayerAlignment::Bottom,
        _ => return None,
    })
}

/// Whether command `id` ends with C#'s `RefreshPanels` but records no history step, so the Layers panel's header must
/// be told it is set again (it may change nothing the panel tracks, #1297): Select Next/Previous Layer
/// (`SelectAdjacent`, also at the top or bottom of the list), All Layers (also when they're all selected already), and
/// Reveal All or Hide All on a layer that already has a mask (`AddMask` then only edits the mask, also when it is being
/// edited already).
fn refreshes_panels(id: &str, doc: &PhotoDocument) -> bool {
    match id {
        "layer.selectNext" | "layer.selectPrevious" | "select.allLayers" => true,
        "layer.mask.revealAll" | "layer.mask.hideAll" => doc.active().is_some_and(|l| !l.is_background && l.mask.is_some()),
        _ => false,
    }
}

fn mask_mode(id: &str) -> Option<MaskMode> {
    Some(match id {
        "layer.mask.revealAll" => MaskMode::RevealAll,
        "layer.mask.hideAll" => MaskMode::HideAll,
        "layer.mask.revealSelection" => MaskMode::RevealSelection,
        "layer.mask.hideSelection" => MaskMode::HideSelection,
        "layer.mask.fromTransparency" => MaskMode::FromTransparency,
        _ => return None,
    })
}

fn arrange_delta(id: &str) -> Option<i32> {
    Some(match id {
        "layer.arrange.front" => i32::MAX,
        "layer.arrange.forward" => 1,
        "layer.arrange.backward" => -1,
        "layer.arrange.back" => i32::MIN,
        _ => return None,
    })
}

/// `CanReselect`: a last selection of the document's size.
fn can_reselect(doc: &PhotoDocument) -> bool {
    doc.last_selection().is_some_and(|m| m.width() == doc.width() && m.height() == doc.height())
}

/// `CanExecute` of the module's commands, on the active document.
pub fn can_execute(id: &str, doc: Option<&PhotoDocument>) -> bool {
    let Some(doc) = doc else { return false };
    let active = doc.active();
    let has_layer = active.is_some();
    let has_selection = doc.has_selection();
    if adjustment_layer_kind(id).is_some() {
        return true;
    }
    if alignment(id).is_some() {
        return has_layer;
    }
    match id {
        "image.crop" => has_selection,
        "layer.newViaCopy" | "layer.group" | "layer.duplicate" | "layer.delete" | "layer.style.copy" | "layer.style.clear" | "layer.rasterizeStyle" | "layer.clip"
        | "layer.smart.convert" | "layer.mergeDown" | "layer.lock" | "layer.link" | "layer.hide" | "layer.selectNext" | "layer.selectPrevious" => has_layer,
        "layer.newViaCut" | "select.deselect" => has_selection,
        "layer.ungroup" => active.is_some_and(|l| l.is_group()),
        "layer.style.paste" => has_layer && COPIED_STYLE.lock().is_ok_and(|s| s.is_some()),
        "layer.mask.revealAll" | "layer.mask.hideAll" => has_layer,
        "layer.mask.revealSelection" | "layer.mask.hideSelection" => has_selection && has_layer,
        "layer.mask.fromTransparency" => active.is_some_and(|l| l.is_raster()),
        "layer.mask.delete" | "layer.mask.toggle" | "layer.mask.edit" => active.is_some_and(|l| l.mask.is_some()),
        "layer.mask.apply" => active.is_some_and(|l| l.is_raster() && l.mask.is_some()),
        "layer.rasterize" => active.is_some_and(|l| matches!(l.content, LayerContent::Text(_) | LayerContent::Shape(_) | LayerContent::SmartObject(_) | LayerContent::Fill(_) | LayerContent::Frame(_))),
        "layer.arrange.front" | "layer.arrange.forward" | "layer.arrange.backward" | "layer.arrange.back" => has_layer,
        "layer.fromBackground" => active.is_some_and(|l| l.is_raster() && l.is_background),
        "layer.toBackground" => active.is_some_and(|l| l.is_raster() && !l.is_background),
        "select.reselect" => can_reselect(doc),
        "select.load" => !doc.channels.is_empty(),
        "select.save" | "paths.fromSelection" => has_selection,
        _ if id.starts_with("type.") => crate::type_commands::on_text(doc),
        _ => true,
    }
}

/// `IsChecked` of the module's commands that show a check mark.
pub fn is_checked(id: &str, doc: Option<&PhotoDocument>) -> Option<bool> {
    match id {
        "layer.mask.edit" => Some(doc.is_some_and(|d| d.editing_mask)),
        "layer.clip" => Some(doc.and_then(|d| d.active()).is_some_and(|l| l.is_clipped)),
        "layer.lock" => Some(doc.and_then(|d| d.active()).is_some_and(|l| l.lock_all)),
        // Disable is checked while the mask is off (`MaskEnabled == false`, which a deleted mask leaves as it was).
        "layer.mask.toggle" => Some(doc.and_then(|d| d.active()).is_some_and(|l| !l.mask_enabled)),
        "select.quickMask" => Some(doc.is_some_and(|d| d.quick_mask)),
        "type.horizontal" | "type.vertical" => Some(doc.and_then(crate::type_commands::is_vertical) == Some(id == "type.vertical")),
        _ => crate::commands::anti_alias_of(id).map(|mode| doc.and_then(crate::type_commands::anti_alias) == Some(mode)),
    }
}

/// The reason the reference gives when a bitmap can't be made (SkiaSharp's `SKBitmap` constructor).
pub(crate) fn alloc_failed() -> &'static str {
    tr(s::PhotoEditorWindow_BitmapAllocationFailed)
}

/// Whether a bitmap of `width` x `height` can be made (tiny-skia's limits: a row and the whole image within
/// `i32::MAX` bytes); past them the reference's allocation fails and the command says so.
pub fn fits_bitmap(width: i32, height: i32) -> bool {
    width > 0 && height > 0 && (width as u64) * 4 <= i32::MAX as u64 && (width as u64) * (height as u64) * 4 <= i32::MAX as u64
}

/// `EditorCommands_CouldNotActionReason` for a bitmap that can't be made, as a whole-document edit reports it.
pub(crate) fn could_not(action: &str) -> String {
    tr(s::EditorCommands_CouldNotActionReason).replacen("{0}", action, 1).replacen("{1}", alloc_failed(), 1)
}

/// `PhotoEditorWindow_CouldNotComplete` for a bitmap that can't be made, as `Execute` reports a command that throws.
pub(crate) fn could_not_complete(id: &str) -> String {
    let text = crate::commands::get(id).map(|c| c.text.replace("...", "")).unwrap_or_default();
    tr(s::PhotoEditorWindow_CouldNotComplete).replacen("{0}", &text, 1).replacen("{1}", alloc_failed(), 1)
}

/// Whether a bitmap covering both rectangles (left, top, width, height, in wide arithmetic: a layer's offset can be
/// anywhere an `i32` goes) can be made.
fn union_fits(a: (i64, i64, i64, i64), b: (i64, i64, i64, i64)) -> bool {
    let (left, top) = (a.0.min(b.0), a.1.min(b.1));
    let (right, bottom) = ((a.0 + a.2).max(b.0 + b.2), (a.1 + a.3).max(b.1 + b.3));
    let (width, height) = (right - left, bottom - top);
    width > 0 && height > 0 && width * 4 <= i32::MAX as i64 && width * height * 4 <= i32::MAX as i64
}

/// Whether the raster `layer` can grow to cover the document (`EnsureCovers`).
pub(crate) fn can_cover(doc: &PhotoDocument, layer: LayerId) -> bool {
    match doc.find_layer(layer).map(|l| &l.content) {
        Some(LayerContent::Raster(r)) => {
            let surface = (r.offset.x as i64, r.offset.y as i64, r.surface.width() as i64, r.surface.height() as i64);
            union_fits(surface, (0, 0, doc.width() as i64, doc.height() as i64))
        }
        _ => true,
    }
}

/// `string.Format` with one argument.
fn format1(template: &str, arg: &str) -> String {
    template.replacen("{0}", arg, 1)
}

/// `EditableRaster`: the active pixel layer that can be edited, or the message saying why not.
pub(crate) fn editable_raster(doc: &PhotoDocument, action: &str) -> Result<LayerId, String> {
    match doc.active() {
        Some(l) if l.is_raster() && l.can_edit_pixels() => Ok(l.id()),
        Some(l) if l.is_raster() => Err(format1(tr(s::EditorCommands_CannotActionLayerLocked), action)),
        Some(_) => Err(format1(tr(s::EditorCommands_CannotActionNotPixelLayer), action)),
        None => Err(format1(tr(s::EditorCommands_CannotActionNoActiveLayer), action)),
    }
}

/// `BeginSelectionEdit` and the edit: the layer covering the document, the selected area in surface pixels and the
/// selection's weight, given to `edit`.
fn edit_in_selection(doc: &mut PhotoDocument, layer: LayerId, edit: impl FnOnce(&mut tiny_skia::Pixmap, RectI, Option<adjustments::Weight>)) {
    let bounds = doc.bounds();
    let mut area = doc.selection_bounds();
    let selection = doc.selection().cloned();
    let Some(l) = doc.find_layer_mut(layer) else { return };
    let LayerContent::Raster(raster) = &mut l.content else { return };
    raster.ensure_covers(bounds);
    let offset = raster.offset;
    let pixmap = raster.surface.make_mut();
    area.offset(-offset.x, -offset.y);
    let area = RectI::intersection(area, RectI::from_xywh(0, 0, pixmap.width() as i32, pixmap.height() as i32));
    match &selection {
        Some(mask) => {
            let weight = move |x: i32, y: i32| mask.get(x + offset.x, y + offset.y) as f32 / 255.0;
            edit(pixmap, area, Some(&weight));
        }
        None => edit(pixmap, area, None),
    }
    doc.invalidate(None);
}

impl PhotoEditorWindow {
    /// `w.Foreground` / `w.Background`: the colours in the settings.
    pub(crate) fn foreground_color(&self) -> Color {
        self.foreground
    }

    pub(crate) fn background_color(&self) -> Color {
        self.background
    }

    /// `Foreground = value`: the colour with its alpha, and `"#" + ColorMath.ToHex(value)` in the settings.
    pub(crate) fn set_foreground(&mut self, color: Color) {
        self.foreground = color;
        self.settings.foreground = crate::color_panels::setting_hex(color);
    }

    /// `Background = value`.
    pub(crate) fn set_background(&mut self, color: Color) {
        self.background = color;
        self.settings.background = crate::color_panels::setting_hex(color);
    }

    /// What a command of the core did: a message shown, or the canvas redrawn after the recorded history state, as
    /// `Commit` redraws (`InvalidateCanvas`).
    fn outcome(&mut self, outcome: CommandOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            CommandOutcome::Message(key) => self.show_message(tr(key).to_string(), window, cx),
            CommandOutcome::Committed(_) => {
                if let Some(entry) = self.active_entry() {
                    redraw_after(&mut entry.doc, outcome);
                }
            }
            CommandOutcome::Nothing => {}
        }
        cx.notify();
    }

    /// The active document's entry, mutably.
    pub(crate) fn active_entry(&mut self) -> Option<&mut crate::documents::DocumentEntry> {
        self.active.map(|i| &mut self.docs[i])
    }

    /// Runs one of the module's commands.
    pub(crate) fn execute_document_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (foreground, background) = (self.foreground_color(), self.background_color());
        if let Some(kind) = adjustment_layer_kind(id) {
            if let Some(entry) = self.active_entry() {
                // `NewAdjustmentLayer`, then `ShowPanel("properties")`.
                entry.doc.new_adjustment_layer(kind, foreground, background);
                entry.doc.invalidate(None);
                crate::dock::show(&mut self.dock.layout, "properties");
            }
            cx.notify();
            return;
        }
        if self.active_doc().is_some_and(|d| refreshes_panels(id, d)) {
            self.panels_refreshed(crate::text_editing::Refresh::All);
        }
        let Some(entry) = self.active_entry() else { return };
        let doc = &mut entry.doc;
        let outcome = if let Some(mode) = mask_mode(id) {
            doc.add_mask(mode)
        } else if let Some(a) = alignment(id) {
            doc.align_layers(a)
        } else if let Some(delta) = arrange_delta(id) {
            doc.arrange(delta)
        } else {
            match id {
                "layer.new" => doc.new_layer(),
                "layer.newViaCopy" | "layer.newViaCut" => {
                    // Cutting grows an editable pixel layer to the document before it erases (`EraseMasked`): a
                    // growth no bitmap can hold is reported before anything is taken or changed.
                    let cut = id == "layer.newViaCut";
                    if cut && doc.active().is_some_and(|l| l.is_raster() && l.can_edit_pixels() && !can_cover(doc, l.id())) {
                        return self.show_message(could_not_complete(id), window, cx);
                    }
                    doc.layer_via(cut, background)
                }
                "layer.newGroup" => doc.new_group(),
                "layer.group" => doc.group_layers(),
                "layer.ungroup" => doc.ungroup(),
                "layer.duplicate" => doc.duplicate_layers(),
                "layer.delete" => doc.delete_layers(),
                "layer.style.copy" => {
                    set_copied_style(doc.copy_layer_style());
                    return;
                }
                "layer.style.paste" => match copied_style() {
                    Some(style) => doc.paste_layer_style(&style),
                    None => CommandOutcome::Nothing,
                },
                "layer.style.clear" => doc.clear_layer_style(),
                "layer.rasterizeStyle" => doc.rasterize(true),
                "layer.rasterize" => doc.rasterize(false),
                "layer.mask.delete" => doc.delete_mask(),
                "layer.mask.apply" => {
                    if doc.active().is_some_and(|l| !can_cover(doc, l.id())) {
                        return self.show_message(could_not_complete(id), window, cx);
                    }
                    doc.apply_mask()
                }
                "layer.mask.toggle" => doc.toggle_mask_enabled(),
                "layer.mask.edit" => {
                    doc.toggle_edit_mask();
                    CommandOutcome::Nothing
                }
                "layer.clip" => doc.toggle_clipping(),
                "layer.smart.convert" => doc.convert_to_smart_object(),
                "layer.mergeDown" => doc.merge_down(),
                "layer.mergeVisible" => doc.merge_visible(),
                "layer.stampVisible" => doc.stamp_visible(),
                "layer.flatten" => doc.flatten_image(),
                "layer.lock" => doc.toggle_lock_all(),
                "layer.link" => doc.toggle_link_layers(),
                "layer.hide" => doc.toggle_hide_layers(),
                "layer.fromBackground" => doc.layer_from_background(),
                "layer.toBackground" => doc.background_from_layer(background),
                "layer.selectNext" => {
                    doc.select_adjacent(-1);
                    CommandOutcome::Nothing
                }
                "layer.selectPrevious" => {
                    doc.select_adjacent(1);
                    CommandOutcome::Nothing
                }
                "select.all" => {
                    let (w, h) = (doc.width(), doc.height());
                    doc.set_selection(Some(mask_ops::from_rect(doc.bounds(), w, h)));
                    commit(doc, s::EditorCommands_SelectAll)
                }
                "select.deselect" => {
                    doc.set_selection(None);
                    commit(doc, s::EditorCommands_Deselect)
                }
                "select.reselect" => {
                    if !can_reselect(doc) {
                        return;
                    }
                    let last = doc.last_selection().map(Mask::deep_clone);
                    doc.set_selection(last);
                    commit(doc, s::EditorCommands_Reselect)
                }
                "select.inverse" => {
                    // `Inverse`: the selection's opposite, everything when nothing is selected.
                    let mut mask = doc.selection().map_or_else(|| Mask::new(doc.width(), doc.height(), 0), Mask::deep_clone);
                    mask.make_mut().invert();
                    doc.set_selection(Some(mask));
                    commit(doc, s::EditorCommands_Inverse)
                }
                "select.quickMask" => {
                    // `ToggleQuickMask`: leaving it takes the painted mask as the selection.
                    doc.quick_mask = !doc.quick_mask;
                    if !doc.quick_mask {
                        let selection = doc.selection().cloned();
                        doc.set_selection(selection);
                    }
                    doc.invalidate(None);
                    commit(doc, if doc.quick_mask { s::EditorCommands_EnterQuickMask } else { s::EditorCommands_ExitQuickMask })
                }
                "select.load" => {
                    // `LoadChannelSelection`: the active channel, else the last one.
                    let channel = doc.active_channel.and_then(|i| doc.channels.get(i)).or(doc.channels.last()).map(|c| c.mask.deep_clone());
                    match channel {
                        Some(mask) => {
                            doc.set_selection(Some(mask));
                            commit(doc, s::EditorCommands_LoadSelection)
                        }
                        None => CommandOutcome::Message(s::EditorCommands_NoSavedSelections),
                    }
                }
                "select.save" => match doc.selection().map(Mask::deep_clone) {
                    // `SaveSelectionToChannel`: "Alpha {n}".
                    Some(mask) => {
                        let name = format1(tr(s::EditorCommands_AlphaNumber), &(doc.channels.len() + 1).to_string());
                        doc.channels.push(sharex_photo_editor::items::AlphaChannel { name, mask, visible: false });
                        commit(doc, s::EditorCommands_SaveSelection)
                    }
                    None => CommandOutcome::Message(s::EditorCommands_MakeSelectionFirst),
                },
                "select.allLayers" => {
                    // Not a history step: the Layers panel shows the selection.
                    let ids: Vec<LayerId> = doc.all_layers().into_iter().filter(|l| !l.is_background).map(|l| l.id()).collect();
                    doc.selected_layer_ids.extend(ids);
                    doc.notify_structure_changed();
                    CommandOutcome::Nothing
                }
                "image.mode.grayscale" => return self.adjust_directly(id, AdjustmentSettings::new(AdjustmentKind::Desaturate), tr(s::EditorCommands_Grayscale), window, cx),
                "image.adjust.Invert" | "image.adjust.Desaturate" => {
                    let kind = if id == "image.adjust.Invert" { AdjustmentKind::Invert } else { AdjustmentKind::Desaturate };
                    return self.adjust_directly(id, AdjustmentSettings::new(kind), kind.name(), window, cx);
                }
                "image.adjust.equalize" => return self.equalize(id, window, cx),
                "image.autoTone" => return self.auto_levels(id, true, tr(s::EditorCommands_AutoTone), window, cx),
                "image.autoContrast" => return self.auto_levels(id, false, tr(s::EditorCommands_AutoContrast), window, cx),
                "image.autoColor" => return self.auto_levels(id, true, tr(s::EditorCommands_AutoColor), window, cx),
                "image.rotate180" | "image.rotate90cw" | "image.rotate90ccw" => {
                    let degrees: f32 = match id {
                        "image.rotate180" => 180.0,
                        "image.rotate90cw" => 90.0,
                        _ => -90.0,
                    };
                    return self.rotate_canvas(degrees, window, cx);
                }
                "image.flipH" | "image.flipV" => {
                    let horizontal = id == "image.flipH";
                    let history = tr(if horizontal { s::EditorCommands_FlipCanvasHorizontal } else { s::EditorCommands_FlipCanvasVertical });
                    return self.edit_document(tr(s::EditorCommands_ActionFlipCanvas), history, move |d| {
                        transforms::flip(d, horizontal);
                        Ok(true)
                    }, window, cx);
                }
                "image.crop" => {
                    let bounds = doc.selection_bounds();
                    return self.edit_document(tr(s::EditorCommands_ActionCropImage), tr(s::EditorCommands_Crop), move |d| {
                        d.set_selection_live(None);
                        transforms::crop(d, bounds, true, background);
                        Ok(true)
                    }, window, cx);
                }
                "image.revealAll" => {
                    return self.edit_document(tr(s::EditorCommands_ActionRevealAll), tr(s::EditorCommands_RevealAll), move |d| {
                        let bounds = transforms::content_bounds(d);
                        if bounds == d.bounds() {
                            return Ok(false);
                        }
                        // The canvas it would make has to be one a bitmap can hold: checked before anything moves.
                        let (l, t) = (bounds.left as i64, bounds.top as i64);
                        if !union_fits((l, t, bounds.right as i64 - l, bounds.bottom as i64 - t), (l, t, 1, 1)) {
                            return Err(alloc_failed().to_string());
                        }
                        let matrix = Matrix::translation(-bounds.left as f32, -bounds.top as f32);
                        transforms::apply_matrix(d, &matrix, bounds.width(), bounds.height(), sharex_photo_editor::ResampleMethod::NearestNeighbor, Some(background), true);
                        Ok(true)
                    }, window, cx);
                }
                "image.duplicate" => return self.duplicate_document(cx),
                "type.horizontal" | "type.vertical" => crate::type_commands::set_orientation(doc, id == "type.vertical"),
                "type.sizeUp" => crate::type_commands::change_font_size(doc, 2.0),
                "type.sizeDown" => crate::type_commands::change_font_size(doc, -2.0),
                "type.rasterize" => doc.rasterize(false),
                "type.convertToShape" => crate::type_commands::convert_to_shape(doc),
                "type.createWorkPath" => crate::type_commands::create_work_path(doc),
                "paths.fromSelection" => crate::panel_commands::selection_to_path(doc),
                _ => match crate::commands::anti_alias_of(id) {
                    Some(mode) => crate::type_commands::set_anti_alias(doc, mode),
                    None => CommandOutcome::Nothing,
                },
            }
        };
        self.outcome(outcome, window, cx);
    }

    /// `ApplyAdjustmentDirect`: an adjustment on the active layer within the selection, without a dialog; on a smart
    /// object it becomes a smart filter.
    fn adjust_directly(&mut self, id: &str, settings: AdjustmentSettings, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.active_entry() else { return };
        let doc = &mut entry.doc;
        if let Some(layer) = doc.active_mut() {
            if let LayerContent::SmartObject(smart) = &mut layer.content {
                // `AddSmartFilter`.
                let filter = smart_filters::create_adjustment(name, &settings, smart.filters.len());
                let history = format1(tr(s::EditorCommands_SmartFilterHistory), &filter.name);
                smart.filters.push(filter);
                doc.notify_structure_changed();
                doc.invalidate(None);
                doc.commit(history);
                cx.notify();
                return;
            }
        }
        match editable_raster(doc, &name.to_lowercase()) {
            Ok(layer) if !can_cover(doc, layer) => self.show_message(could_not_complete(id), window, cx),
            Ok(layer) => {
                edit_in_selection(doc, layer, |pixmap, area, weight| adjustments::apply(&settings, pixmap, area, weight));
                doc.commit(name);
                cx.notify();
            }
            Err(message) => self.show_message(message, window, cx),
        }
    }

    /// `Equalize`.
    fn equalize(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.active_entry() else { return };
        let doc = &mut entry.doc;
        match editable_raster(doc, tr(s::EditorCommands_ActionEqualize)) {
            Ok(layer) if !can_cover(doc, layer) => self.show_message(could_not_complete(id), window, cx),
            Ok(layer) => {
                edit_in_selection(doc, layer, |pixmap, area, weight| adjustments::equalize(pixmap, area, weight));
                doc.commit(tr(s::EditorCommands_Equalize));
                cx.notify();
            }
            Err(message) => self.show_message(message, window, cx),
        }
    }

    /// `AutoLevels`: Auto Tone and Auto Color clip 0.1% per channel, Auto Contrast 0.5% of the luminosity.
    fn auto_levels(&mut self, id: &str, per_channel: bool, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.active_entry() else { return };
        let doc = &entry.doc;
        let layer = match editable_raster(doc, &name.to_lowercase()) {
            Ok(layer) => layer,
            Err(message) => return self.show_message(message, window, cx),
        };
        let Some(LayerContent::Raster(raster)) = doc.find_layer(layer).map(|l| &l.content) else { return };
        let settings = adjustments::auto_levels(raster.surface.pixmap(), per_channel, if per_channel { 0.001 } else { 0.005 });
        self.adjust_directly(id, settings, name, window, cx);
    }

    /// `EditDocumentAsync`: a whole-document edit on a copy, swapped in only when it did something, the view fitted to
    /// the result. `edit` returns false when it found nothing to do. Documents whose layers hold
    /// [`BACKGROUND_EDIT_PIXELS`] pixels or more are edited on a background thread behind the busy overlay, with
    /// "{history}..." as its message; the result is taken only if the document is still the active one.
    pub(crate) fn edit_document(&mut self, action: &str, history: &str, edit: impl FnOnce(&mut PhotoDocument) -> Result<bool, String> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.active_entry() else { return };
        let doc_id = entry.id;
        let doc = &entry.doc;
        let before = doc.capture_state();
        let mut work = PhotoDocument::with_options(doc.width(), doc.height(), doc.resolution, false, None);
        work.restore_state(&before);
        let pixels = work.root().surface_pixels();
        // The reference catches what the edit throws (out of memory, a size too big for a bitmap) and says so, the
        // document untouched; the edit runs on the copy, so nothing is half done.
        // The state is captured inside the catch too: a panic on the background thread must still end the busy layer.
        let run = move || match sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            if !edit(&mut work)? {
                return Ok(None);
            }
            // A canvas no bitmap can hold isn't taken: the reference's edit fails making it.
            if !fits_bitmap(work.width(), work.height()) {
                return Err(alloc_failed().to_string());
            }
            Ok(Some(work.capture_state()))
        })) {
            Ok(Ok(Some(after))) => EditResult::Done(Box::new(after)),
            Ok(Ok(None)) => EditResult::Nothing,
            Ok(Err(reason)) => EditResult::Failed(reason),
            Err(panic) => EditResult::Failed(panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()),
        };
        if pixels < BACKGROUND_EDIT_PIXELS {
            let result = run();
            return self.finish_edit_document(doc_id, action, history, result, window, cx);
        }
        let (action, history) = (action.to_string(), history.to_string());
        let _ = self.begin_busy(&format!("{history}..."), window, cx);
        let task = sharex_ui::large_stack::spawn("photo-editor-edit-doc", run);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.unwrap_or_else(|e| EditResult::Failed(e.to_string()));
            let _ = this.update_in(cx, |v, window, cx| {
                v.end_busy(cx);
                v.finish_edit_document(doc_id, &action, &history, result, window, cx);
            });
        })
        .detach();
    }

    /// `EditDocumentAsync`'s end: the failure said, or the edited state swapped in (the selected layers kept where
    /// they still exist), the view fitted and the step recorded. A document closed or no longer active meanwhile takes
    /// nothing, as the reference checks `w.Document` is still the one it edited.
    fn finish_edit_document(&mut self, doc_id: u64, action: &str, history: &str, result: EditResult, window: &mut Window, cx: &mut Context<Self>) {
        let after = match result {
            EditResult::Done(after) => *after,
            EditResult::Nothing => return,
            EditResult::Failed(reason) => {
                let message = tr(s::EditorCommands_CouldNotActionReason).replacen("{0}", action, 1).replacen("{1}", &reason, 1);
                return self.show_message(message, window, cx);
            }
        };
        let Some(entry) = self.active_entry().filter(|e| e.id == doc_id) else { return };
        let doc = &mut entry.doc;
        let selected: Vec<LayerId> = doc.selected_layer_ids.iter().copied().collect();
        doc.restore_state(&after);
        for id in selected {
            if doc.find_layer(id).is_some() {
                doc.selected_layer_ids.insert(id);
            }
        }
        let bounds = doc.bounds();
        entry.view.doc_width = bounds.width() as f64;
        entry.view.doc_height = bounds.height() as f64;
        entry.view.fit_on_screen();
        entry.doc.commit(history);
        cx.notify();
    }

    /// `RotateCanvasAsync`: the whole canvas turned by `degrees` (clockwise), the corners it uncovers in the
    /// background colour, recorded as "Rotate Canvas {degrees}°".
    pub(crate) fn rotate_canvas(&mut self, degrees: f32, window: &mut Window, cx: &mut Context<Self>) {
        let background = self.background;
        let history = format1(tr(s::EditorCommands_RotateCanvasDegrees), &degrees.to_string());
        self.edit_document(tr(s::EditorCommands_ActionRotateCanvas), &history, move |d| {
            transforms::rotate(d, degrees, background);
            Ok(true)
        }, window, cx);
    }

    /// `DuplicateDocument`: a new document with copies of the layers, the selection and the channels, titled "{name}
    /// copy", its history starting at Duplicate Image.
    fn duplicate_document(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.active_entry() else { return };
        let source = &entry.doc;
        let mut copy = PhotoDocument::with_options(source.width(), source.height(), source.resolution, false, None);
        copy.restore_state(&source.capture_state());
        if let LayerContent::Group(root) = &mut copy.root_mut().content {
            root.children = root.children.iter().map(|l| l.duplicate()).collect();
        }
        copy.set_selection_live(source.selection().map(Mask::deep_clone));
        for channel in &mut copy.channels {
            channel.mask = channel.mask.deep_clone();
        }
        copy.active_layer = copy.root().children().last().map(|l| l.id());
        copy.title = format1(tr(s::LayerNames_Copy), source.display_name().trim_end_matches('*'));
        self.open_document(copy, Some(tr(s::EditorCommands_DuplicateImage)), cx);
    }
}

/// `BackgroundEditPixels`: from this many layer pixels (`Surfaces.Sum(s => s.Width * s.Height)`) a whole-document edit
/// runs on a background thread behind the busy overlay.
pub(crate) const BACKGROUND_EDIT_PIXELS: u64 = 3_000_000;

/// What a whole-document edit came to (`EditDocumentAsync`'s `after` and `error`).
pub(crate) enum EditResult {
    Done(Box<sharex_photo_editor::DocumentState>),
    /// The edit found nothing to do.
    Nothing,
    /// Why it failed (the exception's message).
    Failed(String),
}

/// `Commit`'s `InvalidateCanvas`: a recorded change redraws the whole canvas (the core's commit records the state
/// only).
fn redraw_after(doc: &mut PhotoDocument, outcome: CommandOutcome) {
    if matches!(outcome, CommandOutcome::Committed(_)) {
        doc.invalidate(None);
    }
}

/// `w.Commit(name)` for a command that edits the document here (the canvas is redrawn by [`PhotoEditorWindow`]'s
/// `outcome`).
fn commit(doc: &mut PhotoDocument, name: Key) -> CommandOutcome {
    doc.commit(tr(name));
    CommandOutcome::Committed(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ported_commands_are_registered() {
        for id in PORTED {
            assert!(crate::commands::get(id).is_some(), "{id}");
        }
        for kind in AdjustmentKind::ALL {
            let id = format!("layer.adjust.{kind:?}");
            if crate::commands::get(&id).is_some() {
                assert!(ports(&id), "{id}");
            }
        }
    }

    #[test]
    fn a_recorded_layer_change_redraws_the_canvas() {
        let mut doc = PhotoDocument::new(4, 3);
        doc.new_layer();
        let _ = doc.take_changes();
        let outcome = doc.toggle_hide_layers();
        redraw_after(&mut doc, outcome);
        assert!(doc.take_changes().pixels.is_some());
    }

    #[test]
    fn saving_and_loading_a_selection_round_trips() {
        let mut doc = PhotoDocument::new(4, 3);
        assert!(!can_execute("select.load", Some(&doc)));
        doc.set_selection(Some(mask_ops::from_rect(RectI::from_xywh(1, 1, 2, 1), 4, 3)));
        assert!(can_execute("select.save", Some(&doc)));
        let mask = doc.selection().map(Mask::deep_clone).expect("selected");
        doc.channels.push(sharex_photo_editor::items::AlphaChannel { name: "Alpha 1".into(), mask, visible: false });
        assert!(can_execute("select.load", Some(&doc)));
    }

    #[test]
    fn growth_checks_do_not_overflow() {
        assert!(!union_fits((i32::MIN as i64, 0, 16, 16), (0, 0, 128, 128)));
        assert!(union_fits((-10, -10, 16, 16), (0, 0, 128, 128)));
    }

    #[test]
    fn bitmaps_past_the_limits_do_not_fit() {
        assert!(fits_bitmap(8192, 8192));
        assert!(!fits_bitmap(600_000_256, 10));
        assert!(!fits_bitmap(0, 10));
    }

    #[test]
    fn adjustment_layers_are_the_menus_kinds() {
        assert!(ports("layer.adjust.Levels"));
        assert!(!ports("layer.adjust.HdrToning"));
    }

    #[test]
    fn commands_that_refresh_the_panels_without_a_step_are_known() {
        let mut doc = PhotoDocument::new(4, 3);
        // Only the Background: it can't have a mask, so Reveal All shows a message and refreshes nothing.
        assert!(!refreshes_panels("layer.mask.revealAll", &doc));
        for id in ["layer.selectNext", "layer.selectPrevious", "select.allLayers"] {
            assert!(refreshes_panels(id, &doc), "{id}");
        }
        doc.new_layer();
        // No mask yet: adding one is a history step, which refreshes anyway.
        assert!(!refreshes_panels("layer.mask.hideAll", &doc));
        doc.add_mask(MaskMode::RevealAll);
        assert!(refreshes_panels("layer.mask.revealAll", &doc));
        assert!(refreshes_panels("layer.mask.hideAll", &doc));
        assert!(!refreshes_panels("layer.mask.revealSelection", &doc));
        assert!(!refreshes_panels("layer.new", &doc));
    }

    #[test]
    fn mask_disable_is_checked_while_the_mask_is_off() {
        let mut doc = PhotoDocument::new(4, 3);
        doc.new_layer();
        doc.add_mask(MaskMode::RevealAll);
        assert_eq!(is_checked("layer.mask.toggle", Some(&doc)), Some(false));
        doc.toggle_mask_enabled();
        assert_eq!(is_checked("layer.mask.toggle", Some(&doc)), Some(true));
    }
}
