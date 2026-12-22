//! The Filter menu (`EditorCommands.Filter.cs`): a filter run on the active pixel layer with its parameter dialog and
//! live preview, or added to a smart object as a smart filter; Last Filter; Convert for Smart Filters; the Effects
//! Library (the Image Editor's effects, with a dialog made from their parameters) and Image > Adjustments >
//! Shadows/Highlights, which is one of them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Context, SharedString, Window, div, px};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::imaging::filters::{self, FilterContext, FilterDefinition, FilterValues};
use sharex_photo_editor::imaging::library_effects::{self, EffectDefinition, LibraryType, ParamKind, Value, Values};
use sharex_photo_editor::imaging::smart_filters;
use sharex_photo_editor::layer::LayerContent;

use crate::form::FormView;
use crate::window::PhotoEditorWindow;

/// The filter a Filter menu command runs (`filter.{Category}.{Name}`).
pub(crate) fn filter_for_id(id: &str) -> Option<&'static FilterDefinition> {
    let rest = id.strip_prefix("filter.")?;
    filters::all().iter().find(|f| rest.len() == f.category.len() + 1 + f.name.len() && rest.starts_with(f.category) && rest[f.category.len()..].strip_prefix('.') == Some(f.name))
}

/// What Last Filter runs again (`RepeatLastFilter`): the filter and the values it ran with.
#[derive(Clone)]
pub(crate) enum LastFilter {
    Filter(&'static FilterDefinition, FilterValues),
    /// `RememberLibrary`: an Effects Library effect.
    Library(&'static LibraryType, Values),
}

/// `LibraryEffects`: every effect of the Image Editor, ordered by category (Manipulations, Adjustments, Filters,
/// Drawings) then by name, ignoring case (`StringComparer.OrdinalIgnoreCase`).
pub(crate) fn library_effects() -> Vec<(&'static LibraryType, &'static EffectDefinition)> {
    let mut all: Vec<_> = LibraryType::all().iter().filter_map(|t| t.definition().map(|d| (t, d))).collect();
    all.sort_by(|(_, a), (_, b)| a.category.cmp(&b.category).then_with(|| ordinal_ignore_case(a.name, b.name)));
    all
}

/// `StringComparer.OrdinalIgnoreCase`: the UTF-16 units compared after upper-casing each.
fn ordinal_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    let upper = |s: &str| s.encode_utf16().map(|u| char::from_u32(u as u32).map_or(u, |c| c.to_uppercase().next().map_or(u, |c| c as u32 as u16))).collect::<Vec<u16>>();
    upper(a).cmp(&upper(b))
}

/// `BrowserLabel`: the name, with "..." when the effect opens its panel first (not `Immediate`).
pub(crate) fn browser_label(definition: &EffectDefinition) -> String {
    if definition.immediate { definition.name.to_string() } else { format!("{}...", definition.name) }
}

/// `LibraryEffectAsync(w, "ShadowsHighlights")`: the first effect whose type name contains it, ignoring case.
pub(crate) fn library_effect_named(part: &str) -> Option<&'static LibraryType> {
    let part = part.to_lowercase();
    library_effects().into_iter().map(|(t, _)| t).find(|t| t.name.to_lowercase().contains(&part))
}

/// `SmartFilterFactory.LibraryFunc`: the effect run with a copy of the values, as its smart filter runs it.
fn make_library(ty: &'static LibraryType, values: &Values) -> crate::preview_session::Filter {
    let recipe = library_effects::create_library(ty, "", values, 0).recipe.unwrap_or_default();
    Arc::new(move |input: &tiny_skia::Pixmap| library_effects::apply(&recipe, input))
}

/// A slider's step and number format (`CreateParameterEditor`): a snapping slider moves by its tick (at least 0.01)
/// and shows whole numbers for ticks of 1 or more; others move by 0.01 with two decimals.
fn slider_step_format(tick: f64, snap: bool) -> (f64, &'static str) {
    (if snap { tick.max(0.01) } else { 0.01 }, if tick >= 1.0 && snap { "0" } else { "0.00" })
}

/// The ids of a dialog's colour buttons, by their place among its colour parameters.
const COLOR_IDS: [&str; 8] = ["pe-lib-color-0", "pe-lib-color-1", "pe-lib-color-2", "pe-lib-color-3", "pe-lib-color-4", "pe-lib-color-5", "pe-lib-color-6", "pe-lib-color-7"];

/// A value of `values` by key (`values[key]`), 0 when it has none.
pub(crate) fn value(values: &FilterValues, key: &str) -> f32 {
    values.iter().find(|(k, _)| k == key).map_or(0.0, |(_, v)| *v)
}

/// Sets `values[key]`, keeping the key's place, or adding it at the end.
pub(crate) fn set_value(values: &mut FilterValues, key: &str, v: f32) {
    match values.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = v,
        None => values.push((key.to_string(), v)),
    }
}

/// `Environment.TickCount`: the filter's random seed, milliseconds wrapped into an `i32`.
fn tick_count() -> i32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64 as i32)
}

/// The preview's filter: the definition run with a copy of the values (`Make()`).
fn make(filter: &'static FilterDefinition, values: &FilterValues, context: FilterContext) -> crate::preview_session::Filter {
    let snapshot = values.clone();
    Arc::new(move |input: &tiny_skia::Pixmap| filter.apply(input, &snapshot, &context))
}

/// The number format of a parameter's box: one decimal for steps under 1 (`p.Step < 1 ? "0.0" : "0"`).
fn number_format(step: f32) -> &'static str {
    if step < 1.0 { "0.0" } else { "0" }
}

/// `CreateParameterEditor` for each parameter of `values`' effect: a slider, a number box, a check box, a combo, a
/// colour button or a text box, each `"{Label}:"`; a file path has none. Every change runs `changed`.
fn parameter_rows(form: &mut FormView, values: Rc<RefCell<Values>>, changed: Rc<dyn Fn(&mut App)>, editor: gpui::WindowHandle<PhotoEditorWindow>, window: &mut Window, cx: &mut Context<FormView>) {
    let params = values.borrow().params();
    let mut colors = 0;
    for (index, p) in params.iter().enumerate() {
        let label = format!("{}:", p.label);
        let number = |values: &Rc<RefCell<Values>>| match values.borrow().get(index) {
            Value::Number(n) => *n,
            _ => 0.0,
        };
        match p.kind {
            ParamKind::Slider { min, max, .. } | ParamKind::Number { min, max, .. } => {
                let (step, format) = match p.kind {
                    ParamKind::Slider { tick, snap, .. } => slider_step_format(tick, snap),
                    ParamKind::Number { increment, .. } => (increment, if increment >= 1.0 { "0" } else { "0.00" }),
                    _ => (1.0, "0"),
                };
                let cell = Rc::new(Cell::new(number(&values)));
                let row = form.slider_decimal(label, min, max, cell.clone(), step, format, window, cx);
                let (values, changed) = (values.clone(), changed.clone());
                form.on_change(row, move |_, _, cx| {
                    values.borrow_mut().set(index, Value::Number(cell.get()));
                    changed(cx);
                });
            }
            ParamKind::Toggle { .. } => {
                // `new CheckBox()` with no content, in the row of its label.
                let (values, changed) = (values.clone(), changed.clone());
                form.row(label, move |_, _, cx| {
                    let on = matches!(values.borrow().get(index), Value::Bool(true));
                    let (values, changed, view) = (values.clone(), changed.clone(), cx.entity().downgrade());
                    let check = crate::controls::check_box(SharedString::from(format!("pe-lib-check-{index}")), "", on, move |now, _, cx| {
                        values.borrow_mut().set(index, Value::Bool(now));
                        let _ = view.update(cx, |_, cx| cx.notify());
                        changed(cx);
                    });
                    div().min_h(px(32.0)).flex().items_center().child(check).into_any_element()
                });
            }
            ParamKind::Choice { options, .. } => {
                let chosen = Rc::new(Cell::new(match values.borrow().get(index) {
                    Value::Choice(i) => *i,
                    _ => 0,
                }));
                let row = form.combo(label, options.iter().map(|o| SharedString::from(*o)).collect(), chosen.clone());
                let (values, changed) = (values.clone(), changed.clone());
                form.on_change(row, move |_, _, cx| {
                    values.borrow_mut().set(index, Value::Choice(chosen.get()));
                    changed(cx);
                });
            }
            ParamKind::Color { .. } => {
                // A button with the colour 40 by 16; the picker is titled with the label and can add to the swatches.
                let Some(id) = COLOR_IDS.get(colors).copied() else { continue };
                colors += 1;
                let [r, g, b, a] = match values.borrow().get(index) {
                    Value::Color(c) => *c,
                    _ => [0, 0, 0, 255],
                };
                let color = Rc::new(Cell::new(sharex_photo_editor::color::Color::rgba(r, g, b, a)));
                let (values, changed, title) = (values.clone(), changed.clone(), SharedString::from(p.label));
                let on_pick: Rc<dyn Fn(&mut App)> = {
                    let color = color.clone();
                    Rc::new(move |cx| {
                        let c = color.get();
                        values.borrow_mut().set(index, Value::Color([c.r, c.g, c.b, c.a]));
                        changed(cx);
                    })
                };
                form.row(label, move |_, _, cx| div().flex().child(crate::edit_dialogs::color_button(id, color.clone(), title.clone(), editor, Some(on_pick.clone()), cx)).into_any_element());
            }
            ParamKind::Text { .. } => {
                let text = Rc::new(RefCell::new(match values.borrow().get(index) {
                    Value::Text(t) => t.clone(),
                    _ => String::new(),
                }));
                let row = form.text_field(label, text.clone(), window, cx);
                let (values, changed) = (values.clone(), changed.clone());
                form.on_change(row, move |_, _, cx| {
                    values.borrow_mut().set(index, Value::Text(text.borrow().clone()));
                    changed(cx);
                });
            }
            _ => {}
        }
    }
}

impl PhotoEditorWindow {
    /// `FilterTarget`: the active smart object, else the active layer if its pixels can be edited (else C#'s message).
    fn filter_target(&self) -> Result<(u64, Option<sharex_photo_editor::layer::LayerId>, Option<sharex_photo_editor::layer::LayerId>), String> {
        // `EditableRaster` with no document: no active layer.
        let Some(i) = self.active else { return Err(tr(s::EditorCommands_CannotActionNoActiveLayer).replacen("{0}", tr(s::EditorCommands_ActionRunFilter), 1)) };
        let doc = &self.docs[i].doc;
        if let Some(layer) = doc.active().filter(|l| matches!(l.content, LayerContent::SmartObject(_))) {
            return Ok((self.docs[i].id, Some(layer.id()), None));
        }
        crate::doc_commands::editable_raster(doc, tr(s::EditorCommands_ActionRunFilter)).map(|layer| (self.docs[i].id, None, Some(layer)))
    }

    /// `RunLibraryEffectAsync`: the effect's dialog made from its parameters (in a scroll viewer at most 560 high, 520
    /// wide, no Preview check) with the live preview; on a smart object a smart filter. `preset` runs it again with
    /// those values and no dialog (Last Filter).
    pub(crate) fn run_library_effect(&mut self, ty: &'static LibraryType, preset: Option<Values>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let Some(definition) = ty.definition() else { return };
        let (doc_id, smart, raster) = match self.filter_target() {
            Ok(target) => target,
            Err(message) if message.is_empty() => return,
            Err(message) => return self.show_message(message, window, cx),
        };
        let has_preset = preset.is_some();
        let values = Rc::new(RefCell::new(preset.unwrap_or_else(|| definition.defaults())));
        let name = definition.name.to_string();
        if !has_preset && !definition.params.is_empty() {
            if let Some(layer) = raster
                && !self.begin_preview(layer, 96, window, cx)
            {
                return;
            }
            let session = raster.is_some();
            let preview: Rc<dyn Fn(&mut App)> = {
                let values = values.clone();
                Rc::new(move |cx| {
                    if !session {
                        return;
                    }
                    let filter = make_library(ty, &values.borrow());
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, move |v, window, cx| v.preview(filter, window, cx));
                    });
                })
            };
            let (for_form, for_preview, for_close) = (values.clone(), preview.clone(), values);
            crate::dialogs::show(
                handle.into(),
                name.clone(),
                move |window, cx| {
                    FormView::build(window, cx, move |form, window, cx| {
                        let (values, changed) = (for_form.clone(), for_preview.clone());
                        let inner = FormView::build(window, cx, move |inner, window, cx| parameter_rows(inner, values, changed, handle, window, cx));
                        let scroll = gpui::ScrollHandle::new();
                        form.full(move |_, _, cx| {
                            let content = div().id("pe-lib-scroll").flex_1().max_h(px(560.0)).overflow_y_scroll().track_scroll(&scroll).child(inner.clone());
                            sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().flex().child(content), &scroll, cx).into_any_element()
                        });
                    })
                    .into()
                },
                520.0,
                None,
                move |ok, cx| {
                    let _ = handle.update(cx, |v, window, cx| {
                        if !ok {
                            if session {
                                v.cancel_preview(cx);
                            }
                            return;
                        }
                        let values = for_close.borrow().clone();
                        if session {
                            v.commit_preview(make_library(ty, &values), name.clone(), window, cx);
                        } else if let Some(layer) = smart {
                            v.add_library_smart_filter(doc_id, layer, ty, &name, &values, cx);
                        }
                        v.last_filter = Some(LastFilter::Library(ty, values));
                    });
                },
                cx,
            );
            preview(cx);
            return;
        }
        let values = values.borrow().clone();
        if let Some(layer) = smart {
            self.add_library_smart_filter(doc_id, layer, ty, &name, &values, cx);
        } else if let Some(layer) = raster {
            if !self.begin_preview(layer, 96, window, cx) {
                return;
            }
            self.commit_preview(make_library(ty, &values), name, window, cx);
        }
        self.last_filter = Some(LastFilter::Library(ty, values));
    }

    /// `AddSmartFilter(w, smart, SmartFilterFactory.CreateLibrary(...))`.
    fn add_library_smart_filter(&mut self, doc_id: u64, layer: sharex_photo_editor::layer::LayerId, ty: &'static LibraryType, name: &str, values: &Values, cx: &mut Context<Self>) {
        let Some(entry) = self.docs.iter_mut().find(|e| e.id == doc_id) else { return };
        let doc = &mut entry.doc;
        let Some(LayerContent::SmartObject(smart)) = doc.find_layer_mut(layer).map(|l| &mut l.content) else { return };
        let smart_filter = library_effects::create_library(ty, name, values, smart.filters.len());
        let history = tr(s::EditorCommands_SmartFilterHistory).replacen("{0}", &smart_filter.name, 1);
        smart.filters.push(smart_filter);
        doc.notify_structure_changed();
        doc.invalidate(None);
        doc.commit(&history);
        cx.notify();
    }

    /// Image > Adjustments > Shadows/Highlights... (`LibraryEffectAsync(w, "ShadowsHighlights")`).
    pub(crate) fn shadows_highlights(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match library_effect_named("ShadowsHighlights") {
            Some(ty) => self.run_library_effect(ty, None, window, cx),
            None => self.show_message(tr(s::EditorCommands_EffectNotAvailable).to_string(), window, cx),
        }
    }

    /// `RunFilterAsync`: `preset` runs it again with those values and no dialog (Last Filter).
    pub(crate) fn run_filter(&mut self, filter: &'static FilterDefinition, preset: Option<FilterValues>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let (doc_id, smart, raster) = match self.filter_target() {
            Ok(target) => target,
            Err(message) if message.is_empty() => return,
            Err(message) => return self.show_message(message, window, cx),
        };
        let has_preset = preset.is_some();
        let values = Rc::new(RefCell::new(preset.unwrap_or_else(|| filter.defaults())));
        let context = FilterContext { foreground: self.foreground, background: self.background, seed: tick_count() };
        let name = filter.display_name().to_string();
        if !has_preset && !filter.parameters.is_empty() {
            // `new PreviewSession(w, raster, 96)` on a pixel layer; a smart object's dialog has no preview.
            if let Some(layer) = raster
                && !self.begin_preview(layer, 96, window, cx)
            {
                return;
            }
            let session = raster.is_some();
            let preview_on = Rc::new(Cell::new(true));
            // `session?.Preview(Make())`, after the event: the dialog's form may be the one handling it.
            let preview: Rc<dyn Fn(&mut App)> = {
                let values = values.clone();
                Rc::new(move |cx| {
                    if !session {
                        return;
                    }
                    let filter = make(filter, &values.borrow(), context);
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, move |v, window, cx| v.preview(filter, window, cx));
                    });
                })
            };
            let (for_form, for_preview, for_on) = (values.clone(), preview.clone(), preview_on);
            let for_close = values;
            crate::dialogs::show(
                handle.into(),
                name.clone(),
                move |window, cx| {
                    FormView::build(window, cx, move |form, window, cx| {
                        for p in filter.parameters {
                            let label = format!("{}:", p.label());
                            let row = match p.options {
                                Some(options) => {
                                    let items = options.iter().map(|k| tr(*k).into()).collect();
                                    let chosen = Rc::new(Cell::new(value(&for_form.borrow(), p.key).max(0.0) as usize));
                                    let row = form.combo(label, items, chosen.clone());
                                    let (values, preview) = (for_form.clone(), for_preview.clone());
                                    form.on_change(row, move |_, _, cx| {
                                        set_value(&mut values.borrow_mut(), p.key, chosen.get() as f32);
                                        preview(cx);
                                    });
                                    row
                                }
                                None => {
                                    let cell = Rc::new(Cell::new(value(&for_form.borrow(), p.key) as f64));
                                    let row = form.slider_decimal(label, p.minimum as f64, p.maximum as f64, cell.clone(), p.step as f64, number_format(p.step), window, cx);
                                    let (values, preview) = (for_form.clone(), for_preview.clone());
                                    form.on_change(row, move |_, _, cx| {
                                        set_value(&mut values.borrow_mut(), p.key, cell.get() as f32);
                                        preview(cx);
                                    });
                                    row
                                }
                            };
                            let _ = row;
                        }
                        // `AddFull(form, preview)`: the Preview check in the form.
                        let row = form.check(tr(s::EditorCommands_Preview), for_on.clone());
                        let (on, preview) = (for_on.clone(), for_preview.clone());
                        form.on_change(row, move |_, _, cx| {
                            let enabled = on.get();
                            let _ = handle.update(cx, |v, _, _| {
                                if let Some(session) = v.preview_session.as_mut() {
                                    session.preview_enabled = enabled;
                                }
                            });
                            preview(cx);
                        });
                    })
                    .into()
                },
                480.0,
                None,
                move |ok, cx| {
                    let _ = handle.update(cx, |v, window, cx| {
                        if !ok {
                            if session {
                                v.cancel_preview(cx);
                            }
                            return;
                        }
                        let values = for_close.borrow().clone();
                        if session {
                            v.commit_preview(make(filter, &values, context), name, window, cx);
                        } else if let Some(layer) = smart {
                            v.add_smart_filter(doc_id, layer, filter, &values, context, cx);
                        }
                        v.last_filter = Some(LastFilter::Filter(filter, values));
                    });
                },
                cx,
            );
            // `session?.Preview(Make())`.
            preview(cx);
            return;
        }
        let values = values.borrow().clone();
        if let Some(layer) = smart {
            self.add_smart_filter(doc_id, layer, filter, &values, context, cx);
        } else if let Some(layer) = raster {
            // `new PreviewSession(w, raster, 96).CommitAsync(Make(), name)`.
            if !self.begin_preview(layer, 96, window, cx) {
                return;
            }
            self.commit_preview(make(filter, &values, context), name, window, cx);
        }
        self.last_filter = Some(LastFilter::Filter(filter, values));
    }

    /// `AddSmartFilter`: the filter on smart object `layer` of document `doc_id`, recorded there.
    fn add_smart_filter(&mut self, doc_id: u64, layer: sharex_photo_editor::layer::LayerId, filter: &'static FilterDefinition, values: &FilterValues, context: FilterContext, cx: &mut Context<Self>) {
        let Some(entry) = self.docs.iter_mut().find(|e| e.id == doc_id) else { return };
        let doc = &mut entry.doc;
        let Some(LayerContent::SmartObject(smart)) = doc.find_layer_mut(layer).map(|l| &mut l.content) else { return };
        let smart_filter = smart_filters::create_filter(filter, values, &context, smart.filters.len());
        let history = tr(s::EditorCommands_SmartFilterHistory).replacen("{0}", &smart_filter.name, 1);
        smart.filters.push(smart_filter);
        doc.notify_structure_changed();
        doc.invalidate(None);
        doc.commit(&history);
        cx.notify();
    }

    /// Filter > Last Filter (`RepeatLastFilter`).
    pub(crate) fn repeat_last_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.last_filter.clone() {
            Some(LastFilter::Filter(filter, values)) => self.run_filter(filter, Some(values), window, cx),
            Some(LastFilter::Library(ty, values)) => self.run_library_effect(ty, Some(values), window, cx),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_filter_has_a_command_and_values_keep_their_place() {
        for f in filters::all() {
            let id = format!("filter.{}.{}", f.category, f.name);
            assert_eq!(filter_for_id(&id).map(|d| d.id()), Some(f.id()), "{id}");
        }
        assert!(filter_for_id("filter.last").is_none());
        assert!(filter_for_id("filter.convertSmart").is_none());
        let mut values: FilterValues = vec![("radius".into(), 2.0), ("amount".into(), 50.0)];
        set_value(&mut values, "radius", 4.5);
        set_value(&mut values, "seed", 1.0);
        assert_eq!(values, vec![("radius".to_string(), 4.5), ("amount".to_string(), 50.0), ("seed".to_string(), 1.0)]);
        assert_eq!(value(&values, "amount"), 50.0);
        assert_eq!(value(&values, "missing"), 0.0);
        assert_eq!((number_format(0.1), number_format(1.0)), ("0.0", "0"));
    }

    #[test]
    fn the_effects_library_is_ordered_by_category_then_name() {
        let all = library_effects();
        assert_eq!(all.len(), LibraryType::all().len());
        for pair in all.windows(2) {
            let ((_, a), (_, b)) = (pair[0], pair[1]);
            assert!(a.category < b.category || (a.category == b.category && ordinal_ignore_case(a.name, b.name) != std::cmp::Ordering::Greater), "{} then {}", a.name, b.name);
        }
        assert_eq!(ordinal_ignore_case("auto contrast", "Auto Crop"), std::cmp::Ordering::Less);
        assert_eq!(library_effect_named("ShadowsHighlights").map(|t| t.name), Some("ShadowsHighlightsImageEffect"));
        assert!(library_effect_named("NoSuchEffect").is_none());
        let immediate = all.iter().find(|(_, d)| d.immediate).map(|(_, d)| *d).unwrap();
        assert_eq!(browser_label(immediate), immediate.name);
        let dialog = all.iter().find(|(_, d)| !d.immediate).map(|(_, d)| *d).unwrap();
        assert_eq!(browser_label(dialog), format!("{}...", dialog.name));
        assert_eq!(slider_step_format(1.0, true), (1.0, "0"));
        assert_eq!(slider_step_format(0.001, true), (0.01, "0.00"));
        assert_eq!(slider_step_format(5.0, false), (0.01, "0.00"));
    }
}
