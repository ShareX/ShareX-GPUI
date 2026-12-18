//! The selection in text boxes and text areas, drawn as ShareX's `TextBox` style draws it (`ControlStyles.axaml`):
//! `SelectionBrush` `ShareX.Brush.Accent.Start` behind the selected text and `SelectionForegroundBrush`
//! `ShareX.Brush.Accent.Foreground` for it, so dark text on the solid accent with the default accent. It follows the
//! theme, the accent and "Follow system accent color", also when they change while the app runs.
//!
//! GPUI Kit 0.12 draws every `Input` and `Textarea` selection in its theme's `selection` colour, which `gpui::init`
//! leaves at the kit's own light theme value, capped to 30% alpha when a theme file is applied
//! (`ThemeColor::apply_config`). The cap applies to theme files only, so [`init`] writes the accent into the field
//! through `Theme::update` whenever ShareX's [`Theme`] changes, and the kit paints it as it is.
//!
//! The kit has no colour for the selected text: its `InputEditorStyle` holds one text colour. Inputs and text areas
//! take text decorations, though, so every `InputState` and `TextareaState` keeps one on its selection, in the accent
//! foreground, exactly while the kit paints the fill under it: the box or its selection popup (the text menu) has
//! the focus, the window is active, the selection isn't empty and no IME composition replaces it. What that leaves
//! different from the reference: a masked box (a password) draws no decorations, so
//! its dots keep the text colour on the accent.
//!
//! This owns the boxes' text decorations: the only others ShareX sets, the link underlines of a box
//! [`crate::text_links::underline`] marks, are merged in here.

use crate::{hsla, Theme};
use gpui::component::input::{InputState, TextDecoration, TextareaState};
use gpui::{App, Context, EntityInputHandler as _, FocusHandle, Focusable as _, Global, HighlightStyle, Hsla, Subscription, Window};
use sharex_theme::Palette;
use std::{cell::RefCell, ops::Range, rc::Rc};

struct Installed;
impl Global for Installed {}

/// Makes every text box and text area draw its selection in the accent, once. Call it after `gpui::init` and after
/// ShareX's [`Theme`] is set.
pub(crate) fn init(cx: &mut App) {
    if cx.has_global::<Installed>() {
        return;
    }
    cx.set_global(Installed);
    sync_kit_selection(cx);
    cx.observe_global::<Theme>(sync_kit_selection).detach();
    // The observer starts only after this update's effects, which already include the palette a caller sets right
    // after `Theme::init` (the configured or system accent): sync once more after them.
    cx.defer(sync_kit_selection);
    cx.observe_new(|s: &mut InputState, window, cx| follow(s, window, cx)).detach();
    cx.observe_new(|s: &mut TextareaState, window, cx| follow(s, window, cx)).detach();
}

/// The colour GPUI Kit's theme `selection` takes: `ShareX.Brush.Accent.Start`, solid.
pub fn kit_selection(p: &Palette) -> Hsla {
    Hsla { a: 1.0, ..hsla(p.accent_start) }
}

/// The colour GPUI Kit's theme `caret` takes: the text's, as Avalonia's `TextBox` draws its caret in its foreground
/// when `CaretBrush` isn't set (ShareX sets none). The kit's own caret stays dark in the dark theme, where it can't
/// be seen on a dark box.
pub fn kit_caret(p: &Palette) -> Hsla {
    hsla(p.text)
}

/// The colour of selected text: `ShareX.Brush.Accent.Foreground`.
pub fn selected_text(p: &Palette) -> Hsla {
    hsla(p.accent_foreground)
}

/// The text decorations of a box whose selection is `range`: the selected text in `colour` while the selection
/// `shows`, none otherwise. `range` may run backwards.
fn decorations(range: Range<usize>, shows: bool, colour: Hsla) -> Vec<TextDecoration> {
    let range = range.start.min(range.end)..range.start.max(range.end);
    if !shows || range.is_empty() {
        return Vec::new();
    }
    vec![TextDecoration::new(range, HighlightStyle { color: Some(colour), ..Default::default() })]
}

/// Writes the accent ([`kit_selection`]) and the caret colour ([`kit_caret`]) into GPUI Kit's theme when they differ,
/// which redraws every window.
fn sync_kit_selection(cx: &mut App) {
    let (Some(theme), true) = (cx.try_global::<Theme>(), cx.has_global::<gpui::component::Theme>()) else {
        return;
    };
    let (selection, caret) = (kit_selection(&theme.palette), kit_caret(&theme.palette));
    let kit = gpui::component::Theme::global(cx);
    if kit.selection != selection || kit.caret != caret {
        gpui::component::Theme::update(cx, |kit| {
            kit.selection = selection;
            kit.caret = caret;
        });
    }
}

/// What a text box's state gives the selection decoration, for both kinds of box.
trait Selectable: Sized + 'static {
    fn focus(&self, cx: &App) -> FocusHandle;
    fn shows_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>>;
    fn decorate(&mut self, decorations: Vec<TextDecoration>, cx: &mut Context<Self>);
    fn text(&self) -> String;
}

macro_rules! selectable {
    ($state:ty) => {
        impl Selectable for $state {
            fn focus(&self, cx: &App) -> FocusHandle {
                self.focus_handle(cx)
            }

            /// The selection while the kit paints it (`InputElement::layout_selections` and its paint pass).
            fn shows_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Range<usize>> {
                let composing = self.marked_text_range(window, cx).is_some_and(|r| !r.is_empty());
                let shows = !self.context_menu_capabilities().is_masked() && !composing && window.is_window_active() && self.has_selection_focus(window, cx);
                shows.then(|| self.selected_range())
            }

            fn decorate(&mut self, decorations: Vec<TextDecoration>, cx: &mut Context<Self>) {
                // It compares, and redraws only on a change.
                self.set_decorations(decorations, cx);
            }

            fn text(&self) -> String {
                // The box's own `text` (inherent, so not this method): one copy, where `value()` makes one already.
                <$state>::text(self).to_string()
            }
        }
    };
}
selectable!(InputState);
selectable!(TextareaState);

/// Keeps a new box's selected text in the accent foreground: on every change of its state (an edit, a selection, the
/// text menu taking or giving back its selection), its focus, the window's activation and the theme.
fn follow<S: Selectable>(s: &mut S, window: Option<&mut Window>, cx: &mut Context<S>) {
    let Some(window) = window else { return };
    // The focus outside the box that keeps its selection showing (the text menu's): when it goes, so does the fill.
    let popup: Rc<RefCell<Option<Subscription>>> = Rc::default();
    // The focus-out listener lives in the window's focus listeners, which also hold `popup`: drop it with the box.
    cx.on_release({
        let popup = popup.clone();
        move |_, _| drop(popup.borrow_mut().take())
    })
    .detach();
    let this = cx.entity();
    let focus = s.focus(cx);
    cx.observe_in(&this, window, {
        let popup = popup.clone();
        move |s, _, window, cx| refresh(s, &popup, window, cx)
    })
    .detach();
    cx.observe_window_activation(window, {
        let popup = popup.clone();
        move |s, window, cx| refresh(s, &popup, window, cx)
    })
    .detach();
    cx.on_focus(&focus, window, {
        let popup = popup.clone();
        move |s, window, cx| refresh(s, &popup, window, cx)
    })
    .detach();
    cx.on_blur(&focus, window, {
        let popup = popup.clone();
        move |s, window, cx| refresh(s, &popup, window, cx)
    })
    .detach();
    cx.observe_global_in::<Theme>(window, {
        let popup = popup.clone();
        move |s, window, cx| refresh(s, &popup, window, cx)
    })
    .detach();
    refresh(s, &popup, window, cx);
}

fn refresh<S: Selectable>(s: &mut S, popup: &Rc<RefCell<Option<Subscription>>>, window: &mut Window, cx: &mut Context<S>) {
    let Some(theme) = cx.try_global::<Theme>() else { return };
    let colour = selected_text(&theme.palette);
    let link = hsla(theme.palette.link);
    let range = s.shows_selection(window, cx);
    // Shown through a popup's focus: look again when that focus leaves.
    let through_popup = range.as_ref().is_some_and(|r| !r.is_empty()) && !s.focus(cx).is_focused(window);
    *popup.borrow_mut() = through_popup.then(|| window.focused(cx)).flatten().map(|f| {
        let popup = popup.clone();
        cx.on_focus_out(&f, window, move |s, _, window, cx| refresh(s, &popup, window, cx))
    });
    let mut list = decorations(range.clone().unwrap_or_default(), range.is_some(), colour);
    if crate::text_links::marked(cx.entity_id(), cx) {
        list.extend(crate::text_links::underlines(&s.text(), link));
    }
    s.decorate(list, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Rgba;
    use sharex_theme::{Rgba8, ThemeKind};

    fn bytes(c: Hsla) -> [u8; 4] {
        let c = Rgba::from(c);
        [c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8)
    }

    #[test]
    fn the_fill_is_the_solid_accent_start_and_the_text_its_foreground() {
        // `ShareXTheme.axaml`: Accent.Start #09AAFF and Accent.Foreground #111111 in both themes.
        for kind in [ThemeKind::Dark, ThemeKind::Light] {
            let p = Palette::get(kind);
            assert_eq!(bytes(kit_selection(&p)), [0x09, 0xAA, 0xFF, 0xFF], "{kind:?}");
            assert_eq!(bytes(selected_text(&p)), [0x11, 0x11, 0x11, 0xFF], "{kind:?}");
        }
    }

    #[test]
    fn the_caret_is_the_text_colour() {
        // Light on the dark theme's boxes, dark on the light theme's: #D8DADB and #4E4E4E.
        assert_eq!(bytes(kit_caret(&Palette::get(ThemeKind::Dark))), [0xD8, 0xDA, 0xDB, 0xFF]);
        assert_eq!(bytes(kit_caret(&Palette::get(ThemeKind::Light))), [0x4E, 0x4E, 0x4E, 0xFF]);
    }

    #[test]
    fn colours_survive_the_round_trip_through_gpui() {
        // GPUI keeps colours as HSLA and paints RGBA: every accent comes back as the bytes it went in as.
        for accent in [0x09AAFF, 0x0078D4, 0xE81123, 0xFFB900, 0x107C10, 0x000000, 0xFFFFFF, 0x7F7F80] {
            for kind in [ThemeKind::Dark, ThemeKind::Light] {
                let p = Palette::get(kind).with_accent(Rgba8::rgb(accent));
                let start = p.accent_start;
                assert_eq!(bytes(kit_selection(&p)), [start.r, start.g, start.b, 0xFF], "{accent:06X} {kind:?}");
                let fg = p.accent_foreground;
                assert_eq!(bytes(selected_text(&p)), [fg.r, fg.g, fg.b, fg.a], "{accent:06X} {kind:?}");
            }
        }
    }

    #[test]
    fn decorations_cover_the_selection_only_while_it_shows() {
        let red = gpui::red();
        let one = |r: Range<usize>| vec![TextDecoration::new(r, HighlightStyle { color: Some(red), ..Default::default() })];
        assert_eq!(decorations(2..5, true, red), one(2..5));
        assert_eq!(decorations(Range { start: 5, end: 2 }, true, red), one(2..5));
        assert!(decorations(2..5, false, red).is_empty());
        assert!(decorations(3..3, true, red).is_empty());
    }
}
