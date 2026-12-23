//! The Edit menu's dialogs and fills (#122 part 7b1): Fill (`FillDialog.cs`), Fill with Foreground and Background,
//! Stroke, Content-Aware Fill, Fade and the Define Brush Preset and Define Pattern prompts (`EditorCommands.Edit.cs`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{div, px, AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::imaging::{image_ops, inpainting, mask_ops};
use sharex_photo_editor::layer::{LayerContent, LayerId, RasterContent};
use sharex_photo_editor::resources::{BrushPreset, BrushTipShape, PatternDefinition};
use sharex_photo_editor::shape::StrokePosition;
use sharex_photo_editor::tiny_skia::Pixmap;
use sharex_photo_editor::{blend, compositor, layer_ops, LayerBlendMode, PhotoDocument};
use sharex_ui::hsla;

use crate::dialogs;
use crate::doc_commands::{can_cover, could_not_complete, editable_raster};
use crate::form::{FormView, cell};
use crate::window::PhotoEditorWindow;
use sharex_photo_editor::string_format as format;

/// A raster layer's content.
fn raster_of(doc: &mut PhotoDocument, id: LayerId) -> Option<&mut RasterContent> {
    match doc.find_layer_mut(id).map(|l| &mut l.content) {
        Some(LayerContent::Raster(r)) => Some(r),
        _ => None,
    }
}

/// What Fill's Contents choice fills with, once the dialog closed with OK.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FillContents {
    Color(Color),
    /// "Color...": the colour picker first.
    PickColor,
    ContentAware,
    Pattern,
    History,
}

/// `FillDialog`'s Contents choice (Foreground, Background, Color..., Content-Aware, Pattern, History, Black, 50%
/// Gray, White) as what it fills with.
pub(crate) fn fill_contents(choice: usize, foreground: Color, background: Color) -> FillContents {
    match choice {
        1 => FillContents::Color(background),
        2 => FillContents::PickColor,
        3 => FillContents::ContentAware,
        4 => FillContents::Pattern,
        5 => FillContents::History,
        6 => FillContents::Color(Color::BLACK),
        7 => FillContents::Color(Color::rgb(128, 128, 128)),
        8 => FillContents::Color(Color::WHITE),
        _ => FillContents::Color(foreground),
    }
}

/// Why the document can't be filled from its history source: none is set (it can go with an old state), or it is from
/// before the canvas changed size, so its pixels lie elsewhere. C# does nothing for the first and fills with the shifted
/// pixels for the second.
fn history_fill_problem(doc: &PhotoDocument) -> Option<&'static str> {
    let Some(source) = doc.history().source() else { return Some(tr(s::HistoryBrushTools_SetSourceFirst)) };
    let same_size = (source.state().width(), source.state().height()) == (doc.width(), doc.height());
    (!same_size).then(|| tr(s::FillDialog_HistorySizeMismatch))
}

/// Stroke's Location choices in the dialog's order (Inside, Center, Outside).
pub(crate) const STROKE_POSITIONS: [StrokePosition; 3] = [StrokePosition::Inside, StrokePosition::Center, StrokePosition::Outside];

/// The layer's pixels drawn onto a transparent document-sized bitmap at its offset (Fade's "after").
fn layer_on_canvas(raster: &RasterContent, width: i32, height: i32) -> Pixmap {
    let mut out = Pixmap::new(width.max(1) as u32, height.max(1) as u32).expect("document bitmap");
    let src = raster.surface.pixmap();
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let (ox, oy) = (raster.offset.x, raster.offset.y);
    let (x0, x1) = (ox.max(0), (ox + sw).min(width));
    if x1 <= x0 {
        return out;
    }
    for y in oy.max(0)..(oy + sh).min(height) {
        let from = ((y - oy) as usize * sw as usize + (x0 - ox) as usize) * 4;
        let to = (y as usize * width as usize + x0 as usize) * 4;
        let len = ((x1 - x0) * 4) as usize;
        out.data_mut()[to..to + len].copy_from_slice(&src.data()[from..from + len]);
    }
    out
}

/// A colour button (`Button` holding a 40 by 16 `Border` of the colour). Its picker is the editor's, with Add to
/// Swatches adding to the editor's swatches (`editor`, C#'s `host`).
/// `changed` runs after a colour is picked (Layer Style's `Changed`).
pub(crate) fn color_button(
    id: &'static str,
    color: Rc<Cell<Color>>,
    title: SharedString,
    editor: gpui::WindowHandle<PhotoEditorWindow>,
    changed: Option<Rc<dyn Fn(&mut gpui::App)>>,
    cx: &mut Context<FormView>,
) -> AnyElement {
    let c = color.get();
    crate::controls::button_frame(id, title.clone(), None)
        .child(div().w(px(40.0)).h(px(16.0)).bg(hsla(crate::controls::color8(c))))
        .on_click(cx.listener(move |_, _, window, cx| {
            let (owner, view, color, changed) = (window.window_handle(), cx.entity().downgrade(), color.clone(), changed.clone());
            let add = crate::color_panels::add_to_swatches(editor);
            crate::color_picker::pick_color_with_swatches(owner, color.get(), &title, Some(add), move |picked, cx| {
                if let Some(c) = picked {
                    color.set(c);
                    let _ = view.update(cx, |_, cx| cx.notify());
                    if let Some(changed) = &changed {
                        changed(cx);
                    }
                }
            }, cx);
        }))
        .into_any_element()
}

impl PhotoEditorWindow {
    /// `FillWith`: the selection (or the whole layer) filled with a colour, recorded as "Fill". `id` is the command
    /// that runs it, which a failure names.
    pub(crate) fn fill_with(&mut self, id: &str, color: Color, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc = &mut self.docs[i].doc;
        let layer = match editable_raster(doc, tr(s::EditorCommands_ActionFill)) {
            Ok(layer) if !can_cover(doc, layer) => return self.show_message(could_not_complete(id), window, cx),
            Ok(layer) => layer,
            Err(message) => return self.show_message(message, window, cx),
        };
        let c = sharex_photo_editor::color::from_color(color);
        layer_ops::composite_masked(doc, layer, |_, _| c, None, 1.0, LayerBlendMode::Normal, None);
        doc.commit(tr(s::EditorCommands_Fill));
        doc.invalidate(None);
        cx.notify();
    }

    /// `FillAsync`: the Fill dialog, then the fill (a colour, a pattern, the history source or Content-Aware Fill)
    /// in the mode and opacity chosen, transparency kept when asked.
    pub(crate) fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(i)) = (PhotoEditorWindow::handle(window), self.active) else { return };
        let id = self.docs[i].id;
        let patterns = self.patterns().to_vec();
        let current = self.pattern().or_else(|| patterns.first().cloned());
        let pattern_index = current.as_ref().and_then(|p| patterns.iter().position(|q| std::sync::Arc::ptr_eq(&q.tile, &p.tile))).unwrap_or(0);
        let modes = blend::paint_modes();
        let (contents, pattern, mode, opacity, preserve) = (cell(0usize), cell(pattern_index), cell(0usize), cell(100.0), cell(false));
        let form = (contents.clone(), pattern.clone(), mode.clone(), opacity.clone(), preserve.clone(), patterns.clone(), modes.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_Fill).to_string(),
            move |window, cx| {
                let (contents, pattern, mode, opacity, preserve, patterns, modes) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    let choices = [
                        s::ColorPanel_ForegroundColor,
                        s::ColorPanel_BackgroundColor,
                        s::FillDialog_ColorEllipsis,
                        s::Enum_HealType_ContentAware,
                        s::EditorCommands_Pattern,
                        s::EditorCommands_History,
                        s::NewDocumentDialog_Black,
                        s::FillDialog_HalfGray,
                        s::NewDocumentDialog_White,
                    ];
                    form.combo(tr(s::FillDialog_ContentsColon), choices.iter().map(|k| tr(*k).into()).collect(), contents);
                    form.combo(tr(s::FillDialog_PatternColon), patterns.iter().map(|p| p.name.clone().into()).collect(), pattern);
                    form.combo(tr(s::EditorCommands_ModeColon), modes.iter().map(|m| m.name().into()).collect(), mode);
                    // `v => result.Opacity = (float)v / 100`: a typed fraction counts.
                    form.slider_decimal(tr(s::FillDialog_OpacityPercentColon), 0.0, 100.0, opacity, 1.0, "0", window, cx);
                    form.check(tr(s::FillDialog_PreserveTransparency), preserve);
                })
                .into()
            },
            420.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, window, cx| {
                    if v.active.map(|i| v.docs[i].id) != Some(id) {
                        return;
                    }
                    let what = fill_contents(contents.get(), v.foreground, v.background);
                    let chosen = patterns.get(pattern.get()).cloned();
                    let options = FillOptions { mode: modes[mode.get().min(modes.len() - 1)], opacity: opacity.get() as f32 / 100.0, preserve: preserve.get() };
                    if what == FillContents::PickColor {
                        let foreground = v.foreground;
                        v.pick_color(foreground, tr(s::FillDialog_FillColor), move |v, c, window, cx| v.apply_fill(FillContents::Color(c), None, options, window, cx), window, cx);
                        return;
                    }
                    v.apply_fill(what, chosen, options, window, cx);
                });
            },
            cx,
        );
    }

    fn apply_fill(&mut self, what: FillContents, pattern: Option<PatternDefinition>, options: FillOptions, window: &mut Window, cx: &mut Context<Self>) {
        if what == FillContents::ContentAware {
            return self.content_aware_fill(window, cx);
        }
        let Some(i) = self.active else { return };
        let doc = &mut self.docs[i].doc;
        let layer = match editable_raster(doc, tr(s::EditorCommands_ActionFill)) {
            Ok(layer) if !can_cover(doc, layer) => return self.show_message(could_not_complete("edit.fill"), window, cx),
            Ok(layer) => layer,
            Err(message) => return self.show_message(message, window, cx),
        };
        if what == FillContents::History
            && let Some(message) = history_fill_problem(doc)
        {
            return self.show_message(message.to_string(), window, cx);
        }
        let source: Box<dyn Fn(i32, i32) -> u32> = match what {
            FillContents::Pattern => {
                let Some(pattern) = pattern else { return };
                Box::new(move |x, y| pattern.sample(x, y))
            }
            FillContents::History => match sharex_photo_editor::tools::history_sampler(doc, Some(layer)) {
                Some(sampler) => sampler,
                None => return,
            },
            FillContents::Color(color) => {
                let c = sharex_photo_editor::color::from_color(color);
                Box::new(move |_, _| c)
            }
            FillContents::PickColor | FillContents::ContentAware => return,
        };
        let saved = doc.find_layer(layer).map(|l| l.lock_transparency).unwrap_or(false);
        if let Some(l) = doc.find_layer_mut(layer) {
            l.lock_transparency = saved || options.preserve;
        }
        layer_ops::composite_masked(doc, layer, source, None, options.opacity, options.mode, None);
        if let Some(l) = doc.find_layer_mut(layer) {
            l.lock_transparency = saved;
        }
        doc.commit(tr(s::EditorCommands_Fill));
        doc.invalidate(None);
        cx.notify();
    }

    /// `ContentAwareFillAsync`: the selected pixels of the active layer filled from the rest of it (PatchMatch), off
    /// this thread while the window takes no input, recorded as "Content-Aware Fill".
    pub(crate) fn content_aware_fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let id = self.docs[i].id;
        let doc = &mut self.docs[i].doc;
        let Some(selection) = doc.selection().cloned() else { return };
        let layer = match editable_raster(doc, tr(s::EditorCommands_ActionFill)) {
            Ok(layer) if !can_cover(doc, layer) => return self.show_message(could_not_complete("edit.contentAwareFill"), window, cx),
            Ok(layer) => layer,
            Err(message) => return self.show_message(message, window, cx),
        };
        let bounds = doc.bounds();
        let Some(raster) = raster_of(doc, layer) else { return };
        raster.ensure_covers(bounds);
        let (width, height, offset) = (raster.surface.width(), raster.surface.height(), raster.offset);
        let mut hole = mask_ops::reframe(&selection, width, height, -offset.x, -offset.y, 0);
        mask_ops::threshold(hole.make_mut(), 1);
        let mut pixels = raster.surface.pixmap().clone();
        let progress = self.begin_busy(tr(s::EditorCommands_ContentAwareFillEllipsis), window, cx);
        let task = sharex_ui::large_stack::spawn("photo-editor-inpaint", move || {
            let mut report = |p: f32| progress.store(p.to_bits(), std::sync::atomic::Ordering::Relaxed);
            let result = inpainting::fill(&mut pixels, &hole, 3, None, Some(&mut report)).map_err(|e| e.message().to_string());
            (pixels, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.end_busy(cx);
                // The window took no input meanwhile (the busy layer over it); a document that went has nowhere to
                // take the result.
                let Some(i) = v.doc_index(id) else { return };
                let pixels = match outcome.map_err(|e| e.to_string()).and_then(|(pixels, filled)| filled.map(|()| pixels)) {
                    Ok(pixels) => pixels,
                    // `RunBusyAsync` reports it. Nothing was filled, so there is no step to undo, though C# records one.
                    Err(reason) => {
                        let busy = tr(s::EditorCommands_ContentAwareFillEllipsis);
                        return v.show_message(format(tr(s::PhotoEditorWindow_OperationFailed), &[busy.trim_end_matches('.'), &reason]), window, cx);
                    }
                };
                let doc = &mut v.docs[i].doc;
                if let Some(raster) = raster_of(doc, layer) {
                    raster.surface = sharex_photo_editor::surface::Surface::from_pixmap(pixels);
                }
                doc.invalidate(None);
                doc.commit(tr(s::EditorCommands_ContentAwareFill));
            });
        })
        .detach();
    }

    /// `StrokeAsync`: width, colour, location and opacity, then a ring along the selection's outline on the active
    /// layer, recorded as "Stroke".
    pub(crate) fn stroke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(i)) = (PhotoEditorWindow::handle(window), self.active) else { return };
        let id = self.docs[i].id;
        if self.docs[i].doc.selection().is_none() {
            return;
        }
        let (width, color, position, opacity) = (cell(3.0), cell(self.foreground), cell(1usize), cell(100.0));
        let form = (width.clone(), color.clone(), position.clone(), opacity.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_Stroke).to_string(),
            move |window, cx| {
                let (width, color, position, opacity) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    form.slider_decimal(tr(s::EditorCommands_WidthColon), 1.0, 250.0, width, 1.0, "0", window, cx);
                    let title: SharedString = tr(s::EditorCommands_StrokeColor).into();
                    form.row(tr(s::EditorCommands_ColorColon), move |_, _, cx| div().flex().child(color_button("pe-stroke-color", color.clone(), title.clone(), handle, None, cx)).into_any_element());
                    let locations = [s::EditorCommands_Inside, s::EditorCommands_Center, s::EditorCommands_Outside];
                    form.combo(tr(s::EditorCommands_LocationColon), locations.iter().map(|k| tr(*k).into()).collect(), position);
                    form.slider_decimal(tr(s::EditorCommands_OpacityColon), 1.0, 100.0, opacity, 1.0, "0", window, cx);
                })
                .into()
            },
            420.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, window, cx| {
                    let Some(i) = v.active.filter(|&i| v.docs[i].id == id) else { return };
                    let doc = &mut v.docs[i].doc;
                    let layer = match editable_raster(doc, tr(s::EditorCommands_ActionStroke)) {
                        Ok(layer) if !can_cover(doc, layer) => return v.show_message(could_not_complete("edit.stroke"), window, cx),
                        Ok(layer) => layer,
                        Err(message) => return v.show_message(message, window, cx),
                    };
                    let where_ = STROKE_POSITIONS[position.get().min(2)];
                    layer_ops::stroke_selection(doc, layer, width.get() as f32, color.get(), where_, opacity.get() as f32 / 100.0, LayerBlendMode::Normal);
                    doc.commit(tr(s::EditorCommands_Stroke));
                    doc.invalidate(None);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `FadeAsync`: the last step's result on the active layer blended back over the layer as it was before it, at
    /// an opacity and in a mode, recorded as "Fade".
    pub(crate) fn fade(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(i)) = (PhotoEditorWindow::handle(window), self.active) else { return };
        let id = self.docs[i].id;
        let doc = &self.docs[i].doc;
        let Some(previous) = doc.history().previous().map(|e| e.state().clone()) else { return };
        let Some(current) = doc.active().filter(|l| l.is_raster()) else { return };
        let layer = current.id();
        let Some(before) = previous.find_raster_layer(layer).cloned() else {
            return self.show_message(tr(s::EditorCommands_CannotFade).to_string(), window, cx);
        };
        let Some(LayerContent::Raster(now)) = doc.find_layer(layer).map(|l| &l.content) else { return };
        let after = layer_on_canvas(now, doc.width(), doc.height());
        let name = doc.history().current().map(|e| e.name.clone()).unwrap_or_default();
        let modes = blend::layer_modes();
        let (opacity, mode) = (cell(100.0), cell(0usize));
        let form = (opacity.clone(), mode.clone(), modes.clone());
        dialogs::show(
            handle.into(),
            format(tr(s::EditorCommands_FadeName), &[&name]),
            move |window, cx| {
                let (opacity, mode, modes) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    form.slider_decimal(tr(s::EditorCommands_OpacityColon), 0.0, 100.0, opacity, 1.0, "0", window, cx);
                    form.combo(tr(s::EditorCommands_ModeColon), modes.iter().map(|m| m.name().into()).collect(), mode);
                })
                .into()
            },
            420.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, _, cx| {
                    let Some(i) = v.active.filter(|&i| v.docs[i].id == id) else { return };
                    let doc = &mut v.docs[i].doc;
                    let bounds = doc.bounds();
                    let Some(raster) = raster_of(doc, layer) else { return };
                    // The layer as it was, then the step's result blended back on top.
                    raster.surface = before.surface.clone();
                    raster.offset = before.offset;
                    raster.ensure_covers(bounds);
                    let selection = doc.selection().cloned();
                    doc.set_selection_live(None);
                    let blend_mode = modes[mode.get().min(modes.len() - 1)];
                    layer_ops::composite_masked(doc, layer, |x, y| image_ops::get_pixel(&after, x, y), None, opacity.get() as f32 / 100.0, blend_mode, None);
                    doc.set_selection_live(selection);
                    doc.commit(tr(s::EditorCommands_Fade));
                    doc.invalidate(None);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `DefineBrushAsync`: the selected part of the flattened image (or all of it) as a sampled brush preset, named in
    /// a prompt ("Sampled Brush {n}").
    pub(crate) fn define_brush(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(i)) = (PhotoEditorWindow::handle(window), self.active) else { return };
        let doc = &self.docs[i].doc;
        // Only the brush tip is kept while the prompt is open, not the whole flattened image.
        let bounds = doc.selection_bounds();
        let tip = sharex_photo_editor::surface::crop(&compositor::flatten(doc), bounds);
        let initial = format(tr(s::EditorCommands_SampledBrushNumber), &[&(self.brush_presets.len() + 1).to_string()]);
        dialogs::prompt(handle.into(), tr(s::EditorCommands_BrushName).to_string(), tr(s::EditorCommands_NameColon).to_string(), initial, move |name, cx| {
            let Some(name) = name.filter(|n| !n.trim().is_empty()) else { return };
            let _ = handle.update(cx, |v, _, cx| {
                v.brush_presets.push(BrushPreset {
                    name,
                    shape: BrushTipShape::Sampled,
                    sampled_tip: Some(std::sync::Arc::new(tip)),
                    size: bounds.width().max(bounds.height()) as f32,
                    hardness: 1.0,
                    spacing: 0.25,
                    ..BrushPreset::default()
                });
                v.panels_refreshed(crate::text_editing::Refresh::All);
                cx.notify();
            });
        }, cx);
    }

    /// `DefinePatternAsync`: the selected part of the flattened image (or all of it, up to 1024 square) as a pattern,
    /// named in a prompt ("Pattern {n}"), which becomes the current one.
    pub(crate) fn define_pattern(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(i)) = (PhotoEditorWindow::handle(window), self.active) else { return };
        let id = self.docs[i].id;
        let doc = &self.docs[i].doc;
        if doc.selection().is_none() && (doc.width() > 1024 || doc.height() > 1024) {
            return self.show_message(tr(s::EditorCommands_SelectPatternTileFirst).to_string(), window, cx);
        }
        let initial = format(tr(s::EditorCommands_PatternNumber), &[&(self.patterns().len() + 1).to_string()]);
        dialogs::prompt(handle.into(), tr(s::EditorCommands_PatternName).to_string(), tr(s::EditorCommands_NameColon).to_string(), initial, move |name, cx| {
            let Some(name) = name.filter(|n| !n.trim().is_empty()) else { return };
            let _ = handle.update(cx, |v, _, cx| {
                let Some(i) = v.doc_index(id) else { return };
                let doc = &v.docs[i].doc;
                let tile = sharex_photo_editor::surface::crop(&compositor::flatten(doc), doc.selection_bounds());
                v.add_pattern(PatternDefinition { name, tile: std::sync::Arc::new(tile) });
                cx.notify();
            });
        }, cx);
    }
}

impl PhotoEditorWindow {
    /// Edit > Define Custom Shape (`DefineShapeAsync`): the active shape layer's path, else the active path, named
    /// in a prompt ("Shape {n}" after the custom shapes there are) and added after the custom shapes for the Custom
    /// Shape tool. The path is the one there when the prompt opened.
    pub(crate) fn define_shape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let Some(doc) = self.active_doc() else { return };
        let path = match doc.active().map(|l| &l.content) {
            Some(sharex_photo_editor::layer::LayerContent::Shape(shape)) => Some(shape.path.clone()),
            _ => crate::panel_commands::active_path(doc).cloned(),
        };
        let Some(path) = path.filter(|p| !p.is_empty()) else { return };
        let initial = format(tr(s::EditorCommands_ShapeNumber), &[&(sharex_photo_editor::tools::custom_shape_count() + 1).to_string()]);
        dialogs::prompt(handle.into(), tr(s::EditorCommands_ShapeName).to_string(), tr(s::EditorCommands_NameColon).to_string(), initial, move |name, cx| {
            let Some(name) = name.filter(|n| !n.trim().is_empty()) else { return };
            sharex_photo_editor::tools::define_custom_shape(name, &path);
            // `RefreshOptions`: the Custom Shape tool's list shows it.
            let _ = handle.update(cx, |_, _, cx| cx.notify());
        }, cx);
    }
}

/// Fill's mode, opacity and Preserve Transparency.
#[derive(Clone, Copy)]
struct FillOptions {
    mode: LayerBlendMode,
    opacity: f32,
    preserve: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_contents_follow_the_dialogs_order() {
        let (fg, bg) = (Color::rgb(1, 2, 3), Color::rgb(4, 5, 6));
        assert_eq!(fill_contents(0, fg, bg), FillContents::Color(fg));
        assert_eq!(fill_contents(1, fg, bg), FillContents::Color(bg));
        assert_eq!(fill_contents(2, fg, bg), FillContents::PickColor);
        assert_eq!(fill_contents(3, fg, bg), FillContents::ContentAware);
        assert_eq!(fill_contents(4, fg, bg), FillContents::Pattern);
        assert_eq!(fill_contents(5, fg, bg), FillContents::History);
        assert_eq!(fill_contents(7, fg, bg), FillContents::Color(Color::rgb(128, 128, 128)));
        assert_eq!(fill_contents(8, fg, bg), FillContents::Color(Color::WHITE));
        assert_eq!(STROKE_POSITIONS[1], StrokePosition::Center);
    }

    #[test]
    fn a_fill_from_history_needs_a_source_of_the_canvas_size() {
        let mut doc = PhotoDocument::with_options(8, 6, 72.0, true, None);
        doc.init_history("Open");
        let first = doc.history().current().unwrap().id();
        doc.history_mut().set_source(None);
        assert_eq!(history_fill_problem(&doc), Some(tr(s::HistoryBrushTools_SetSourceFirst)));
        doc.history_mut().set_source(Some(first));
        assert_eq!(history_fill_problem(&doc), None);
        sharex_photo_editor::transforms::crop(&mut doc, sharex_photo_editor::geometry::RectI::new(2, 2, 6, 6), true, Color::WHITE);
        assert_eq!(history_fill_problem(&doc), Some(tr(s::FillDialog_HistorySizeMismatch)));
    }

    #[test]
    fn a_layer_lands_on_the_canvas_at_its_offset() {
        // A 2 x 2 red layer at (1, -1) on a 3 x 2 canvas: its bottom row lands on the canvas's top row.
        let mut pixels = Pixmap::new(2, 2).unwrap();
        pixels.fill(sharex_photo_editor::tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let raster = RasterContent { surface: sharex_photo_editor::surface::Surface::from_pixmap(pixels), offset: sharex_photo_editor::PointI::new(1, -1) };
        let out = layer_on_canvas(&raster, 3, 2);
        assert_eq!(image_ops::get_pixel(&out, 0, 0), 0);
        assert_eq!(image_ops::get_pixel(&out, 1, 0), 0xFFFF0000);
        assert_eq!(image_ops::get_pixel(&out, 2, 0), 0xFFFF0000);
        assert_eq!(image_ops::get_pixel(&out, 1, 1), 0);
    }
}
