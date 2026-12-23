//! The editor's own settings dialogs: Edit > Preferences (`PreferencesDialog`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Context, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::resample::ResampleMethod;

use crate::form::FormView;
use crate::settings::{EditorSettings, Resample};
use crate::window::PhotoEditorWindow;

/// The Transparency Grid Size choices (`(Small, 4), (Medium, 8), (Large, 16)`).
const CHECKER_SIZES: [i32; 3] = [4, 8, 16];

/// What Preferences edits, read from the settings and written back on OK.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preferences {
    pub history_states: i32,
    pub resample: usize,
    pub checker: usize,
    pub grid_spacing: f64,
    pub grid_subdivisions: i32,
    pub guide_color: String,
    pub remember_window: bool,
}

impl Preferences {
    pub(crate) fn read(s: &EditorSettings) -> Self {
        Preferences {
            history_states: s.history_states,
            resample: Resample::ALL.iter().position(|r| *r == s.default_resample).unwrap_or(2),
            // `Combo(items, selected)` selects the item whose value it is, or the first (`Math.Max(0, FindIndex)`); a
            // size it doesn't offer is kept until the combo changes (its handler is hooked after).
            checker: CHECKER_SIZES.iter().position(|c| *c == s.checker_size).unwrap_or(0),
            grid_spacing: s.grid_spacing as f64,
            grid_subdivisions: s.grid_subdivisions,
            guide_color: s.guide_color.clone(),
            remember_window: s.remember_window_state,
        }
    }

    /// OK: every value back, the guide colour only when it is a colour (`ColorMath.TryParseHex`).
    pub(crate) fn write(&self, s: &mut EditorSettings, checker_unchanged: Option<i32>) {
        s.history_states = self.history_states;
        s.checker_size = checker_unchanged.unwrap_or(CHECKER_SIZES[self.checker.min(2)]);
        s.grid_spacing = self.grid_spacing as f32;
        s.grid_subdivisions = self.grid_subdivisions;
        s.default_resample = Resample::ALL[self.resample.min(Resample::ALL.len() - 1)];
        s.remember_window_state = self.remember_window;
        if sharex_photo_editor::imaging::color_math::try_parse_hex(&self.guide_color).is_some() {
            s.guide_color = self.guide_color.clone();
        }
    }
}

impl PhotoEditorWindow {
    /// Edit > Preferences... (`PreferencesDialog.ShowAsync`): history states, image interpolation, the transparency
    /// grid, the gridlines, the guide colour and Remember Window State; OK saves them and applies them to the open
    /// documents.
    pub(crate) fn preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let p = Preferences::read(&self.settings);
        // A size that isn't one of the three keeps its value unless another is picked.
        let odd_checker = (!CHECKER_SIZES.contains(&self.settings.checker_size)).then_some(self.settings.checker_size);
        let history = Rc::new(Cell::new(p.history_states));
        let resample = Rc::new(Cell::new(p.resample));
        let checker = Rc::new(Cell::new(p.checker));
        let grid = Rc::new(Cell::new(p.grid_spacing));
        let subdivisions = Rc::new(Cell::new(p.grid_subdivisions));
        let guide = Rc::new(RefCell::new(p.guide_color.clone()));
        let remember = Rc::new(Cell::new(p.remember_window));
        let checker_changed = Rc::new(Cell::new(false));
        let form = (history.clone(), resample.clone(), checker.clone(), grid.clone(), subdivisions.clone(), guide.clone(), remember.clone(), checker_changed.clone());
        crate::dialogs::show(
            handle.into(),
            tr(s::PreferencesDialog_Title).to_string(),
            move |window, cx| {
                let (history, resample, checker, grid, subdivisions, guide, remember, checker_changed) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    // `history = (int)v`: a typed fraction is cut off.
                    form.slider_truncating(tr(s::PreferencesDialog_HistoryStatesColon), 5, 1000, history, window, cx);
                    let methods = ResampleMethod::ALL.iter().map(|m| tr(m.name_key()).into()).collect();
                    form.combo(tr(s::PreferencesDialog_ImageInterpolationColon), methods, resample);
                    let sizes = [s::Filters_OptionSmall, s::Filters_OptionMedium, s::Filters_OptionLarge].iter().map(|k| tr(*k).into()).collect();
                    let row = form.combo(tr(s::PreferencesDialog_TransparencyGridSizeColon), sizes, checker);
                    form.on_change(row, move |_, _, _| checker_changed.set(true));
                    form.slider_decimal(tr(s::PreferencesDialog_GridlineEveryColon), 1.0, 2000.0, grid, 1.0, "0", window, cx);
                    form.slider_truncating(tr(s::PreferencesDialog_GridSubdivisionsColon), 1, 100, subdivisions, window, cx);
                    form.text_field(tr(s::PreferencesDialog_GuideColorColon), guide, window, cx);
                    form.check(tr(s::PreferencesDialog_RememberWindow), remember);
                })
                .into()
            },
            460.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let chosen = Preferences {
                    history_states: history.get(),
                    resample: resample.get(),
                    checker: checker.get(),
                    grid_spacing: grid.get(),
                    grid_subdivisions: subdivisions.get(),
                    guide_color: guide.borrow().clone(),
                    remember_window: remember.get(),
                };
                let _ = handle.update(cx, |v, window, cx| {
                    let checker_unchanged = odd_checker.filter(|_| !checker_changed.get());
                    chosen.write(&mut v.settings, checker_unchanged);
                    // `History.MaxStates` of every open document.
                    for entry in &mut v.docs {
                        entry.doc.history_mut().max_states = chosen.history_states.clamp(5, 1000) as usize;
                    }
                    v.save_settings(window, cx);
                    // `InvalidateCanvas`: the grid, the checkerboard and the guides as set.
                    for entry in &mut v.docs {
                        entry.redraw();
                    }
                    cx.notify();
                });
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_read_and_write_the_settings() {
        let mut s = EditorSettings::default();
        let p = Preferences::read(&s);
        assert_eq!((p.history_states, p.checker, p.grid_spacing, p.grid_subdivisions, p.resample), (50, 1, 64.0, 4, 2));
        let mut changed = p;
        changed.history_states = 200;
        changed.checker = 2;
        changed.resample = 5;
        changed.guide_color = "not a colour".into();
        let guide = s.guide_color.clone();
        changed.write(&mut s, None);
        assert_eq!((s.history_states, s.checker_size, s.default_resample), (200, 16, Resample::Lanczos));
        // A guide colour that isn't one leaves the old one.
        assert_eq!(s.guide_color, guide);
        changed.guide_color = "#FF0000".into();
        changed.write(&mut s, None);
        assert_eq!(s.guide_color, "#FF0000");
        // A grid size the combo doesn't offer stays unless another is picked.
        s.checker_size = 10;
        Preferences::read(&s).write(&mut s, Some(10));
        assert_eq!(s.checker_size, 10);
    }
}
