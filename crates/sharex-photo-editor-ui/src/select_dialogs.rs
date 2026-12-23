//! The Select and View menus' dialogs (#122 part 7b2, `EditorCommands.Select.cs` and `.View.cs`): Select and Mask
//! (a live preview over the Quick Mask), Modify > Border, Smooth, Expand, Contract and Feather, Transform Selection,
//! Color Range, New Guide and New Guide Layout.

use gpui::{div, px, Context, IntoElement, ParentElement, Styled, Window};
use sharex_l10n::{photo_editor as s, tr, Key};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::geometry::{Matrix, RectI};
use sharex_photo_editor::imaging::{flood_fill, mask_ops};
use sharex_photo_editor::items::Guide;
use sharex_photo_editor::surface::Mask;
use sharex_photo_editor::{compositor, transforms};

use crate::dialogs;
use crate::form::{FormView, cell};
use crate::window::PhotoEditorWindow;
use sharex_photo_editor::string_format as format;

/// Select and Mask's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Refine {
    pub smooth: f32,
    pub feather: f32,
    pub contrast: f32,
    /// Shift Edge's value over 5.
    pub shift: f32,
}

/// `SelectAndMask`'s `Update`: the original selection shifted, smoothed, feathered and given contrast, in that order.
pub(crate) fn refine(original: &Mask, r: Refine) -> Mask {
    let mut result = original.clone();
    if r.shift != 0.0 {
        result = mask_ops::morph(&result, r.shift);
    }
    if r.smooth > 0.0 {
        result = mask_ops::smooth(&result, r.smooth);
    }
    if r.feather > 0.0 {
        mask_ops::blur(result.make_mut(), r.feather);
    }
    if r.contrast > 0.0 {
        apply_contrast(&mut result, r.contrast / 100.0);
    }
    result
}

/// `ApplyContrast`: each coverage pushed away from 50% by `1 + amount * 8`, cut off at 0 and 255.
fn apply_contrast(mask: &mut Mask, amount: f32) {
    let k = 1.0 + amount * 8.0;
    for p in mask.make_mut().data_mut() {
        let v = (*p as f32 / 255.0 - 0.5) * k + 0.5;
        *p = (v.clamp(0.0, 1.0) * 255.0) as u8;
    }
}

/// A Modify command: its name, its amount's label and default, and what it does to the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Modify {
    Border,
    Smooth,
    Expand,
    Contract,
    Feather,
}

impl Modify {
    pub(crate) fn from_id(id: &str) -> Option<Modify> {
        Some(match id {
            "select.modify.border" => Modify::Border,
            "select.modify.smooth" => Modify::Smooth,
            "select.modify.expand" => Modify::Expand,
            "select.modify.contract" => Modify::Contract,
            "select.modify.feather" => Modify::Feather,
            _ => return None,
        })
    }

    /// The history name, the amount's label and its starting value.
    fn spec(self) -> (Key, Key, f64) {
        match self {
            Modify::Border => (s::EditorCommands_Border, s::EditorCommands_WidthPxColon, 10.0),
            Modify::Smooth => (s::EditorCommands_Smooth, s::EditorCommands_SampleRadiusPxColon, 2.0),
            Modify::Expand => (s::EditorCommands_Expand, s::EditorCommands_ExpandByPxColon, 5.0),
            Modify::Contract => (s::EditorCommands_Contract, s::EditorCommands_ContractByPxColon, 5.0),
            Modify::Feather => (s::EditorCommands_Feather, s::EditorCommands_FeatherRadiusPxColon, 5.0),
        }
    }

    pub(crate) fn apply(self, mask: &Mask, value: f32) -> Mask {
        match self {
            Modify::Border => mask_ops::border(mask, value),
            Modify::Smooth => mask_ops::smooth(mask, value),
            Modify::Expand => mask_ops::morph(mask, value),
            Modify::Contract => mask_ops::morph(mask, -value),
            Modify::Feather => {
                let mut c = mask.deep_clone();
                mask_ops::blur(c.make_mut(), value);
                c
            }
        }
    }
}

/// `SKRectI.MidX` and `MidY`: the left or top plus half the size, in whole pixels.
fn mid(b: RectI) -> (f32, f32) {
    ((b.left + b.width() / 2) as f32, (b.top + b.height() / 2) as f32)
}

/// Transform Selection's matrix: scaled and turned about the selection's middle, then moved.
pub(crate) fn selection_matrix(bounds: RectI, scale_x: f64, scale_y: f64, angle: f64, dx: f64, dy: f64) -> Matrix {
    let (px, py) = mid(bounds);
    let (sx, sy) = ((scale_x as f32) / 100.0, (scale_y as f32) / 100.0);
    // `SKMatrix.CreateScale(sx, sy, px, py)`.
    let scale = Matrix::new([sx, 0.0, px - sx * px, 0.0, sy, py - sy * py, 0.0, 0.0, 1.0]);
    scale.post_concat(&Matrix::rotation_degrees_about(angle as f32, px, py)).post_concat(&Matrix::translation(dx as f32, dy as f32))
}

/// Color Range's choice as the colours it matches and the fuzziness it uses (the tonal ranges take 60% of it).
pub(crate) fn color_range_samples(choice: usize, foreground: Color, fuzziness: f32) -> (Vec<Color>, f32) {
    let colors = match choice {
        1 => vec![Color::rgb(235, 235, 235)],
        2 => vec![Color::rgb(128, 128, 128)],
        3 => vec![Color::rgb(20, 20, 20)],
        4 => vec![Color::rgb(255, 0, 0), Color::rgb(200, 30, 30)],
        5 => vec![Color::rgb(0, 255, 0), Color::rgb(30, 160, 30)],
        6 => vec![Color::rgb(0, 0, 255), Color::rgb(30, 60, 200)],
        7 => vec![Color::rgb(224, 172, 140), Color::rgb(198, 134, 98), Color::rgb(141, 85, 54)],
        _ => vec![foreground],
    };
    (colors, if (1..=3).contains(&choice) { fuzziness * 0.6 } else { fuzziness })
}

/// `GuideLayoutAsync`'s guides along one axis: `count` cells between the margins, `gutter` apart, a guide at each
/// cell's edges (one between cells without a gutter).
pub(crate) fn layout_guides(count: i32, size: i32, gutter: f64, margin: f64, horizontal: bool) -> Vec<Guide> {
    let mut guides = Vec::new();
    if count <= 0 {
        return guides;
    }
    let (start, end) = (margin, size as f64 - margin);
    let cell = (end - start - gutter * (count - 1) as f64) / count as f64;
    guides.push(Guide { horizontal, position: start as f32 });
    for i in 0..count {
        let a = start + i as f64 * (cell + gutter);
        if i > 0 {
            guides.push(Guide { horizontal, position: a as f32 });
        }
        if gutter > 0.0 || i == count - 1 {
            guides.push(Guide { horizontal, position: (a + cell) as f32 });
        }
    }
    guides
}

impl PhotoEditorWindow {
    pub(crate) fn active_doc_id(&self) -> Option<u64> {
        self.active.map(|i| self.docs[i].id)
    }

    /// The document `id` while it's open, active or not: a selection dialog goes on with the document it was
    /// opened on, as the reference keeps its `doc` (and records the step there too: D088).
    fn doc_if(&mut self, id: u64) -> Option<&mut sharex_photo_editor::PhotoDocument> {
        let i = self.doc_index(id)?;
        Some(&mut self.docs[i].doc)
    }

    /// The active document (`w.Document`), which the guide dialogs read when they close.
    pub(crate) fn active_doc_mut(&mut self) -> Option<&mut sharex_photo_editor::PhotoDocument> {
        let i = self.active?;
        Some(&mut self.docs[i].doc)
    }

    /// `SelectAndMask`: the selection refined live (Smooth, Feather, Contrast, Shift Edge) over the Quick Mask while
    /// the dialog is open; OK keeps it as "Select and Mask", Cancel puts the original back.
    pub(crate) fn select_and_mask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        // `doc?.Selection == null`: also with no document open (the tools' button shows on the start screen).
        let Some((id, original)) = self.active_doc_id().and_then(|id| Some((id, self.doc_if(id)?.selection().cloned()?))) else {
            return self.show_message(tr(s::EditorCommands_MakeSelectionFirst).to_string(), window, cx);
        };
        let doc = self.doc_if(id).expect("open");
        let quick_mask = doc.quick_mask;
        doc.quick_mask = true;
        doc.invalidate(None);
        cx.notify();
        let (smooth, feather, contrast, shift) = (cell(0.0), cell(0.0), cell(0.0), cell(0.0));
        let values = (smooth, feather, contrast, shift);
        let preview = original.clone();
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_SelectAndMask).to_string(),
            move |window, cx| {
                let (smooth, feather, contrast, shift) = values;
                FormView::build(window, cx, move |form, window, cx| {
                    form.slider_decimal(tr(s::EditorCommands_SmoothColon), 0.0, 100.0, smooth.clone(), 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_FeatherColon), 0.0, 250.0, feather.clone(), 0.5, "0.0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_ContrastColon), 0.0, 100.0, contrast.clone(), 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_ShiftEdgeColon), -100.0, 100.0, shift.clone(), 1.0, "0", window, cx);
                    // `Update` on every change: the refined selection shown at once.
                    form.on_any_change(move |_, _, cx| {
                        let r = Refine { smooth: smooth.get() as f32, feather: feather.get() as f32, contrast: contrast.get() as f32, shift: shift.get() as f32 / 5.0 };
                        let preview = preview.clone();
                        let _ = handle.update(cx, |v, _, cx| {
                            if let Some(doc) = v.doc_if(id) {
                                doc.set_selection_live(Some(refine(&preview, r)));
                                doc.invalidate(None);
                                cx.notify();
                            }
                        });
                    });
                })
                .into()
            },
            440.0,
            None,
            move |ok, cx| {
                let _ = handle.update(cx, |v, _, cx| {
                    // The document the dialog was opened on, active or not (another may have been opened meanwhile).
                    let Some(doc) = v.doc_if(id) else { return };
                    doc.quick_mask = quick_mask;
                    if ok {
                        let refined = doc.selection().cloned();
                        doc.set_selection(refined);
                        doc.commit(tr(s::EditorCommands_SelectAndMask));
                    } else {
                        doc.set_selection_live(Some(original));
                    }
                    doc.invalidate(None);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `ModifyAsync`: an amount (0.5 to 1000 in halves, its box taking the keyboard), then the selection changed off
    /// this thread while the window takes no input, recorded under the command's name.
    pub(crate) fn modify_selection(&mut self, modify: Modify, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let (name, label, initial) = modify.spec();
        let amount = cell(initial);
        let for_form = amount.clone();
        dialogs::show(
            handle.into(),
            format(tr(s::EditorCommands_ModifySelectionTitle), &[tr(name)]),
            move |window, cx| {
                FormView::build(window, cx, move |form, window, cx| {
                    let row = form.decimal(tr(label), 0.5, 1000.0, for_form, 0.5, "0.#", window, cx);
                    form.focus_on_open(row);
                })
                .into()
            },
            380.0,
            None,
            move |ok, cx| {
                let value = amount.get() as f32;
                if !ok || value <= 0.0 {
                    return;
                }
                let _ = handle.update(cx, |v, window, cx| {
                    let Some(selection) = v.doc_if(id).and_then(|d| d.selection().cloned()) else { return };
                    // `RunBusyAsync(name + "...")`, without progress.
                    v.begin_busy(&format!("{}...", tr(name)), window, cx);
                    let task = sharex_ui::large_stack::spawn("photo-editor-modify-selection", move || modify.apply(&selection, value));
                    cx.spawn_in(window, async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update_in(cx, |v, window, cx| {
                            v.end_busy(cx);
                            match outcome {
                                Ok(result) => {
                                    if let Some(doc) = v.doc_if(id) {
                                        finish_selection(doc, result, tr(name));
                                    }
                                }
                                Err(e) => {
                                    let text = tr(s::PhotoEditorWindow_OperationFailed).replacen("{0}", tr(name), 1).replacen("{1}", &e.to_string(), 1);
                                    v.show_message(text, window, cx);
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                });
            },
            cx,
        );
    }

    /// `TransformSelectionAsync`: width and height in percent, an angle and an offset, then the selection drawn
    /// through them, recorded as "Transform Selection".
    pub(crate) fn transform_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        if self.doc_if(id).is_some_and(|d| d.selection().is_none()) {
            return;
        }
        let (sx, sy, angle, dx, dy) = (cell(100.0), cell(100.0), cell(0.0), cell(0.0), cell(0.0));
        let values = (sx.clone(), sy.clone(), angle.clone(), dx.clone(), dy.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_TransformSelection).to_string(),
            move |window, cx| {
                let (sx, sy, angle, dx, dy) = values;
                FormView::build(window, cx, move |form, window, cx| {
                    form.slider_decimal(tr(s::EditorCommands_WidthPercentColon), 1.0, 500.0, sx, 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_HeightPercentColon), 1.0, 500.0, sy, 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_AngleDegreesColon), -180.0, 180.0, angle, 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_OffsetXColon), -5000.0, 5000.0, dx, 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_OffsetYColon), -5000.0, 5000.0, dy, 1.0, "0", window, cx);
                })
                .into()
            },
            460.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, _, cx| {
                    let Some(doc) = v.doc_if(id) else { return };
                    let Some(selection) = doc.selection().cloned() else { return };
                    let m = selection_matrix(doc.selection_bounds(), sx.get(), sy.get(), angle.get(), dx.get(), dy.get());
                    let moved = transforms::transform_mask(&selection, &m, doc.width(), doc.height(), true);
                    doc.set_selection(Some(moved));
                    doc.commit(tr(s::EditorCommands_TransformSelection));
                    doc.invalidate(None);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `ColorRangeAsync`: what to select (the foreground or a range) and the fuzziness, then the matching pixels of
    /// the image as the selection, recorded as "Color Range".
    pub(crate) fn color_range(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let foreground = self.foreground;
        let (choice, fuzziness) = (cell(0usize), cell(40.0));
        let values = (choice.clone(), fuzziness.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_ColorRange).to_string(),
            move |window, cx| {
                let (choice, fuzziness) = values;
                FormView::build(window, cx, move |form, window, cx| {
                    let choices = [
                        s::EditorCommands_SampledColorsForeground,
                        s::EditorCommands_Highlights,
                        s::EditorCommands_Midtones,
                        s::EditorCommands_Shadows,
                        s::EditorCommands_Reds,
                        s::EditorCommands_Greens,
                        s::EditorCommands_Blues,
                        s::EditorCommands_SkinTones,
                    ];
                    form.combo(tr(s::EditorCommands_SelectColon), choices.iter().map(|k| tr(*k).into()).collect(), choice);
                    form.slider_decimal(tr(s::EditorCommands_FuzzinessColon), 1.0, 200.0, fuzziness, 1.0, "0", window, cx);
                    // `TextBlock { FontSize = 11, TextWrapping = Wrap }` across the form.
                    let tip = tr(s::EditorCommands_ColorRangeTip);
                    // A `TextBlock`: at least its line, rounded up to device pixels (19 at 125%, where GPUI's line rounds to 18).
    form.full(move |_, _, cx| {
        let line = crate::controls::up(11.0 * sharex_ui::Theme::get(cx).line_height);
        div().w_full().text_size(px(11.0)).min_h(line).child(sharex_ui::line_text::wrapping(tip)).into_any_element()
    });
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
                    let Some(doc) = v.doc_if(id) else { return };
                    let sample = compositor::flatten(doc);
                    let (colors, fuzz) = color_range_samples(choice.get(), foreground, fuzziness.get() as f32);
                    doc.set_selection(Some(flood_fill::color_range(&sample, &colors, fuzz)));
                    doc.commit(tr(s::EditorCommands_ColorRange));
                    doc.invalidate(None);
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `NewGuideAsync`: an orientation and a position, then the guide, with guides shown, recorded as "New Guide".
    pub(crate) fn new_guide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(doc)) = (PhotoEditorWindow::handle(window), self.active_doc()) else { return };
        let far = crate::image_dialogs::largest_side(doc.width().max(doc.height()));
        let (orientation, position) = (cell(0usize), cell(0.0));
        let values = (orientation.clone(), position.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_NewGuide).to_string(),
            move |window, cx| {
                let (orientation, position) = values;
                FormView::build(window, cx, move |form, window, cx| {
                    form.combo(tr(s::EditorCommands_OrientationColon), vec![tr(s::EditorCommands_Horizontal).into(), tr(s::EditorCommands_Vertical).into()], orientation);
                    form.decimal(tr(s::EditorCommands_PositionPxColon), -far, far, position, 1.0, "0", window, cx);
                })
                .into()
            },
            340.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, _, cx| {
                    // `w.Document!`: the document active when the dialog closes.
                    let Some(doc) = v.active_doc_mut() else { return };
                    doc.guides.push(Guide { horizontal: orientation.get() == 0, position: position.get() as f32 });
                    doc.commit(tr(s::EditorCommands_NewGuide));
                    v.settings.show_guides = true;
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// `GuideLayoutAsync`: columns and rows with a gutter and a margin, then their guides, with guides shown,
    /// recorded as "New Guide Layout".
    pub(crate) fn new_guide_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(_)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let (columns, rows, gutter, margin) = (cell(3), cell(0), cell(0.0), cell(0.0));
        let values = (columns.clone(), rows.clone(), gutter.clone(), margin.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_NewGuideLayout).to_string(),
            move |window, cx| {
                let (columns, rows, gutter, margin) = values;
                FormView::build(window, cx, move |form, window, cx| {
                    // `v => columns = (int)v`.
                    form.slider_truncating(tr(s::EditorCommands_ColumnsColon), 0, 50, columns, window, cx);
                    form.slider_truncating(tr(s::EditorCommands_RowsColon), 0, 50, rows, window, cx);
                    form.slider_decimal(tr(s::EditorCommands_GutterPxColon), 0.0, 500.0, gutter, 1.0, "0", window, cx);
                    form.slider_decimal(tr(s::EditorCommands_MarginPxColon), 0.0, 1000.0, margin, 1.0, "0", window, cx);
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
                    // `w.Document!`: the document active when the dialog closes, at its size.
                    let Some(doc) = v.active_doc_mut() else { return };
                    let (w, h) = (doc.width(), doc.height());
                    doc.guides.extend(layout_guides(columns.get(), w, gutter.get(), margin.get(), false));
                    doc.guides.extend(layout_guides(rows.get(), h, gutter.get(), margin.get(), true));
                    doc.commit(tr(s::EditorCommands_NewGuideLayout));
                    v.settings.show_guides = true;
                    cx.notify();
                });
            },
            cx,
        );
    }
}

/// The end of a selection command that worked out `result` (`SetSelectionLive`, then `SetSelection(doc.Selection)`,
/// then `Commit`): an empty result clears it, the last selection is the result itself, and the step is `name`.
pub(crate) fn finish_selection(doc: &mut sharex_photo_editor::PhotoDocument, result: sharex_photo_editor::surface::Mask, name: &str) {
    doc.set_selection_live(Some(result));
    let current = doc.selection().cloned();
    doc.set_selection(current);
    doc.commit(name);
    doc.invalidate(None);
}

/// Where document `id` is among the open ones, active or not.
pub(crate) fn document_index(ids: impl Iterator<Item = u64>, id: u64) -> Option<usize> {
    ids.into_iter().position(|d| d == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_dialog_finishes_on_the_document_it_was_opened_on() {
        // Document 7 was active when the dialog opened; 9 became active since. The step goes to 7 (D088).
        assert_eq!(document_index([3, 7, 9].into_iter(), 7), Some(1));
        assert_eq!(document_index([3, 9].into_iter(), 7), None);
        // Finished there: 7 gets the selection and the step, and 9, now active, neither.
        let mut docs = [(7u64, sharex_photo_editor::PhotoDocument::new(20, 10)), (9, sharex_photo_editor::PhotoDocument::new(20, 10))];
        let before = docs.iter().map(|(_, d)| d.history().entries().len()).collect::<Vec<_>>();
        let i = document_index(docs.iter().map(|(id, _)| *id), 7).expect("7 is open");
        let result = sharex_photo_editor::imaging::mask_ops::from_rect(sharex_photo_editor::geometry::RectI::new(2, 2, 8, 6), 20, 10);
        finish_selection(&mut docs[i].1, result, "Expand");
        assert_eq!(docs[0].1.history().entries().len(), before[0] + 1);
        assert_eq!(docs[0].1.history().entries().last().map(|e| e.name.as_str()), Some("Expand"));
        assert!(docs[0].1.selection().is_some());
        assert_eq!(docs[1].1.history().entries().len(), before[1]);
        assert!(docs[1].1.selection().is_none());
    }

    #[test]
    fn guide_layouts() {
        // Three columns over 300 without a gutter: 0, 100, 200, 300.
        let g: Vec<f32> = layout_guides(3, 300, 0.0, 0.0, false).iter().map(|g| g.position).collect();
        assert_eq!(g, vec![0.0, 100.0, 200.0, 300.0]);
        // Two with a 10 gutter and a 20 margin over 230: cells of 90 at 20 and 120.
        let g: Vec<f32> = layout_guides(2, 230, 10.0, 20.0, true).iter().map(|g| g.position).collect();
        assert_eq!(g, vec![20.0, 110.0, 120.0, 210.0]);
        assert!(layout_guides(0, 300, 0.0, 0.0, true).is_empty());
    }

    #[test]
    fn color_ranges() {
        let fg = Color::rgb(1, 2, 3);
        assert_eq!(color_range_samples(0, fg, 40.0), (vec![fg], 40.0));
        assert_eq!(color_range_samples(2, fg, 40.0).1, 24.0);
        assert_eq!(color_range_samples(7, fg, 40.0).0.len(), 3);
    }

    #[test]
    fn contrast_pushes_coverage_apart() {
        let mut m = Mask::new(3, 1, 0);
        m.make_mut().data_mut().copy_from_slice(&[64, 128, 200]);
        apply_contrast(&mut m, 0.5);
        // k = 5: 64 -> below 0; 128 -> 0.5098 of 255, cut to 130; 200 -> above 1.
        assert_eq!(m.as_data().data(), &[0, 130, 255]);
    }

    #[test]
    fn transform_selection_turns_about_the_whole_pixel_middle() {
        // Bounds 0..5: the middle is 2 (`SKRectI.MidX`), not 2.5.
        let m = selection_matrix(RectI::new(0, 0, 5, 5), 200.0, 100.0, 0.0, 3.0, 0.0);
        assert_eq!(m.values, [2.0, 0.0, -2.0 + 3.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(Modify::from_id("select.modify.feather"), Some(Modify::Feather));
    }
}
