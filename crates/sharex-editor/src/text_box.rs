//! Typing the text of a text annotation or speech balloon, shared by the Image Editor and Region Capture
//! (`CreateCreationTextEditor`, `CreateTextEditor`, `SpeechBalloonAnnotation.CreateTextEditor`,
//! `AnnotationTextEditorHelper`). Enter ends the edit; Shift+Enter and Ctrl+Enter start a new line.
//!
//! ShareX types into a text box over the annotation and draws the annotation's text only when the edit ends. Here the
//! annotation itself is drawn as it is typed, outline, shadow and all, so what is typed is what is committed. A hidden
//! text area takes the keys (typing, IME, the clipboard, undo, moving the caret), and the caret and the selection are
//! painted over the drawn text from the layout the renderer draws it with. Clicks and drags over the text place the
//! caret and select.

use crate::toolbar::ToolbarHost;
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    canvas, div, px, AnyElement, AppContext, Bounds, Context, CursorStyle, DispatchPhase, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, SharedString, Styled, Subscription, Task, Window,
};
use sharex_annotate::{Annotation, Kind, Rgba8, TextStyle};
use sharex_render::TextCaret;
use sharex_ui::hsla;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The text area's own padding at its smallest size, which the hidden text area is moved by.
const TEXTAREA_PADDING: f32 = 4.0;

/// How long the caret shows, then hides, when it blinks.
const BLINK: Duration = Duration::from_millis(500);

/// The selection over the drawn text: Windows' selection blue, see-through so the text shows.
const SELECTION: Rgba8 = Rgba8::argb(0x660078D7);

/// An open text edit.
pub struct TextBox {
    pub id: Uuid,
    /// The hidden text area that takes the keys.
    pub state: Entity<TextareaState>,
    /// A new text annotation (white frame) rather than an edit of an existing one (gray frame).
    pub creating: bool,
    caret: Rc<CaretState>,
    _subscriptions: [Subscription; 2],
    _blink: Task<()>,
}

/// What the painted caret and the mouse share.
struct CaretState {
    /// The caret layout of the annotation as it was laid out last.
    layout: RefCell<Option<(Annotation, Rc<TextCaret>)>>,
    /// When the caret last moved: it shows from then and blinks after.
    moved: Cell<Instant>,
    /// The selection's fixed end while the mouse selects.
    anchor: Cell<Option<usize>>,
    /// The selection as last seen, to tell when the caret moves.
    selection: RefCell<Range<usize>>,
}

impl CaretState {
    /// The caret layout of `a`, laid out again only when it changed.
    fn layout(&self, a: &Annotation) -> Option<Rc<TextCaret>> {
        let mut cache = self.layout.borrow_mut();
        if let Some((key, layout)) = cache.as_ref()
            && key == a
        {
            return Some(layout.clone());
        }
        let layout = Rc::new(sharex_render::text_caret(a)?);
        *cache = Some((a.clone(), layout.clone()));
        Some(layout)
    }

    /// Whether the caret shows now, as it blinks.
    fn visible(&self) -> bool {
        (self.moved.get().elapsed().as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }
}

/// A view that shows the text box: it keeps it and reacts after a commit.
pub trait TextBoxHost: ToolbarHost {
    fn text_box(&self) -> Option<&TextBox>;
    fn text_box_mut(&mut self) -> &mut Option<TextBox>;
    /// After the text was committed (the editor grows the canvas and takes the focus back).
    fn text_committed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}
    /// After the text being typed changed (the editor grows the canvas for a new text).
    fn text_changed(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}
}

/// The size a text annotation being typed takes for its text, as its commit sizes it: the text's natural size, and
/// for no text yet, one empty line, so the caret is where the first letter goes.
fn natural_size(a: &Annotation) -> Option<(f32, f32)> {
    let Kind::Text { text, style } = &a.kind else { return None };
    if text.is_empty() {
        let pad = 2.0 * (sharex_render::TEXT_PADDING + a.stroke_width);
        return Some((pad, style.font_size * sharex_render::text::LINE_HEIGHT + pad));
    }
    Some(sharex_render::text_natural_size(text, style, a.stroke_width))
}

/// Puts the typed text in the annotation; a text grows with it.
fn typed<H: TextBoxHost>(host: &mut H, value: &str, window: &mut Window, cx: &mut Context<H>) {
    let mut changes = host.editor_mut().set_editing_text(value);
    if let Some(size) = host.editor().editing_text().and_then(|id| host.editor().document.find(id)).and_then(natural_size) {
        changes |= host.editor_mut().size_editing_text(size);
    }
    if let Some(tb) = host.text_box() {
        tb.caret.moved.set(Instant::now());
    }
    host.apply(changes, window, cx);
    host.text_changed(window, cx);
}

/// Opens or closes the text box to match the editor's text editing state.
pub fn sync_text_box<H: TextBoxHost>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    let editing = host.editor().editing_text();
    if host.text_box().map(|t| t.id) == editing {
        return;
    }
    *host.text_box_mut() = None;
    let Some(id) = editing else { return };
    let (text, balloon) = match host.editor().document.find(id).map(|a| &a.kind) {
        Some(Kind::SpeechBalloon { text, .. }) => (text.clone(), true),
        Some(Kind::Text { text, .. }) => (text.clone(), false),
        _ => (String::new(), false),
    };
    let creating = !balloon && host.editor().creating_text() == Some(id);
    // A text grows with its text instead of wrapping, as it will when committed; a speech balloon wraps in its body.
    if let Some(size) = host.editor().document.find(id).and_then(natural_size) {
        let changes = host.editor_mut().size_editing_text(size);
        host.apply(changes, window, cx);
    }
    let state = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(balloon).submit_on_enter(true).auto_grow(1, 1000).default_value(text));
    state.update(cx, |s, _| s.set_scrollbar_renderer(Some(Rc::new(|_, _, _| gpui::Empty.into_any_element()))));
    let events = cx.subscribe_in(&state, window, |host: &mut H, state, event: &InputEvent, window, cx| match event {
        InputEvent::Change => {
            let value = state.read(cx).value().to_string();
            typed(host, &value, window, cx);
        }
        // Ctrl+Enter submits in the text area; here it adds a line like Shift+Enter.
        InputEvent::PressEnter { secondary: true, .. } => {
            state.update(cx, |s, cx| s.replace("\n", window, cx));
            let value = state.read(cx).value().to_string();
            typed(host, &value, window, cx);
        }
        InputEvent::PressEnter { shift: false, .. } | InputEvent::Blur => commit_text_box(host, window, cx),
        _ => {}
    });
    // The caret moved (keys, the mouse): it is painted by this view, so this view draws again. Text an IME is still
    // composing is in the text area without a change event; it is drawn too, so the caret's offsets fit the drawn text.
    let moves = cx.observe_in(&state, window, |host: &mut H, state, window, cx| {
        let value = state.read(cx).value();
        let drawn = host.text_box().and_then(|tb| host.editor().document.find(tb.id)).map(|a| match &a.kind {
            Kind::Text { text, .. } | Kind::SpeechBalloon { text, .. } => text.as_str() == value.as_ref(),
            _ => true,
        });
        if drawn == Some(false) {
            typed(host, &value, window, cx);
        }
        let Some(tb) = host.text_box() else { return };
        let range = state.read(cx).selected_range();
        if *tb.caret.selection.borrow() != range {
            *tb.caret.selection.borrow_mut() = range;
            tb.caret.moved.set(Instant::now());
            cx.notify();
        }
    });
    // The caret starts after the text, so typing adds to it (`CreateTextEditor`).
    state.update(cx, |s, cx| {
        let end = s.value().len();
        s.set_selected_range(end..end, cx);
        s.focus(window, cx);
    });
    let caret = Rc::new(CaretState {
        layout: RefCell::new(None),
        moved: Cell::new(Instant::now()),
        anchor: Cell::new(None),
        selection: RefCell::new(state.read(cx).selected_range()),
    });
    // Draws again when the caret shows or hides.
    let blink = {
        let caret = caret.clone();
        cx.spawn(async move |this, cx| loop {
            let elapsed = caret.moved.get().elapsed().as_millis() as u64;
            let period = BLINK.as_millis() as u64;
            cx.background_executor().timer(Duration::from_millis(period - elapsed % period)).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
    };
    *host.text_box_mut() = Some(TextBox { id, state, creating, caret, _subscriptions: [events, moves], _blink: blink });
}

/// Ends text editing with the text box's text (`TextAnnotation.SetCreatedText`).
pub fn commit_text_box<H: TextBoxHost>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    let Some(tb) = host.text_box_mut().take() else { return };
    let value = tb.state.read(cx).value().to_string();
    let changes = host.editor_mut().finish_text_edit(&value, |a| match &a.kind {
        Kind::Text { text, style } => sharex_render::text_natural_size(text, style, a.stroke_width),
        _ => (0.0, 0.0),
    });
    host.apply(changes, window, cx);
    host.text_committed(window, cx);
}

/// The caret, selection and frame over the annotation being typed, the hidden text area that takes the keys, and the
/// area that takes clicks over the text. `to_window` maps image pixels to window coordinates and `zoom` is window
/// pixels per image pixel.
pub fn text_box_element<H: TextBoxHost>(host: &H, to_window: impl Fn(sharex_annotate::Point) -> Point<Pixels>, zoom: f32) -> Option<AnyElement> {
    let tb = host.text_box()?;
    let a = host.editor().document.find(tb.id)?;
    let (style, balloon) = match &a.kind {
        Kind::Text { style, .. } => (style, false),
        Kind::SpeechBalloon { style, .. } => (style, true),
        _ => return None,
    };
    let layout = tb.caret.layout(a)?;
    let zoom = zoom.max(f32::EPSILON);
    // Window points back to image pixels: `to_window` scales by `zoom` and moves.
    let zero = to_window(sharex_annotate::Point::new(0.0, 0.0));
    let to_image = move |p: Point<Pixels>| sharex_annotate::Point::new(f32::from(p.x - zero.x) / zoom, f32::from(p.y - zero.y) / zoom);
    let layout_to_window = {
        let layout = layout.clone();
        move |x: f32, y: f32| {
            let p = layout.to_image(x, y);
            gpui::point(zero.x + px(p.x * zoom), zero.y + px(p.y * zoom))
        }
    };

    // The hidden text area, at the drawn text's top-left, wrapping where it wraps.
    let font_size = style.font_size * zoom;
    let line = font_size * sharex_render::text::LINE_HEIGHT;
    let origin = layout_to_window(0.0, 0.0);
    let text_width = match layout.wrap_width.filter(|_| balloon) {
        Some(w) => w * zoom,
        // Room for the text system measuring the text a little wider than the renderer.
        None => layout.layout.lines.iter().flat_map(|l| l.stops.iter().map(|s| s.1)).fold(0.0f32, f32::max) * zoom + font_size * 0.25,
    }
    .max(line);
    let hidden_width = text_width + 2.0 * TEXTAREA_PADDING + 10.0;
    let hidden_height = layout.layout.lines.len() as f32 * line + 2.0 * TEXTAREA_PADDING;
    let hidden = div().absolute().left(origin.x - px(TEXTAREA_PADDING)).top(origin.y).w(px(hidden_width)).opacity(0.0).child(text_font(
        Textarea::new(&tb.state).appearance(false).aria_label(sharex_l10n::tr(sharex_l10n::image_editor::ToolbarCustomizationItemViewModel_Text)).with_size(gpui::component::Size::XSmall).w(px(hidden_width)).flex_none().line_height(px(line)),
        style,
        font_size,
    ));

    // The area that takes clicks: the text's frame, turned with it, and the hidden text area under it.
    let corners = frame_corners(&layout).map(|p| gpui::point(zero.x + px(p.x * zoom), zero.y + px(p.y * zoom)));
    let mut hit = Bounds::from_corners(origin - gpui::point(px(TEXTAREA_PADDING), px(0.0)), origin + gpui::point(px(hidden_width), px(hidden_height)));
    for c in corners {
        hit = hit.union(&Bounds::new(c, gpui::size(px(0.0), px(0.0))));
    }
    let offset_at = {
        let layout = layout.clone();
        move |p: Point<Pixels>| {
            let (x, y) = layout.to_layout(to_image(p));
            layout.layout.hit(x, y)
        }
    };
    let click = {
        let (state, caret, offset_at) = (tb.state.clone(), tb.caret.clone(), offset_at.clone());
        move |e: &MouseDownEvent, window: &mut Window, cx: &mut gpui::App| {
            cx.stop_propagation();
            let offset = offset_at(e.position);
            state.update(cx, |s, cx| {
                let text = s.value().to_string();
                match e.click_count {
                    2 => s.set_selected_range(word_at(&text, offset), cx),
                    n if n >= 3 => s.set_selected_range(0..text.len(), cx),
                    _ => {
                        let range = s.selected_range();
                        let anchor = if !e.modifiers.shift {
                            offset
                        } else if s.is_selection_reversed() {
                            range.end
                        } else {
                            range.start
                        };
                        s.set_selected_range_with_direction(anchor.min(offset)..anchor.max(offset), offset < anchor, cx);
                        caret.anchor.set(Some(anchor));
                    }
                }
                s.focus(window, cx);
            });
            caret.moved.set(Instant::now());
        }
    };
    let clicks = div()
        .id("text-box")
        .occlude()
        .absolute()
        .left(hit.origin.x)
        .top(hit.origin.y)
        .w(hit.size.width)
        .h(hit.size.height)
        .cursor(CursorStyle::IBeam)
        .on_mouse_down(MouseButton::Left, click);

    // The caret, the selection and, for a text, its frame: white for a new text, gray for an edit
    // (`CreateCreationTextEditor`, `CreateTextEditor`).
    let frame = (!balloon).then_some(if tb.creating { Rgba8::WHITE } else { Rgba8::argb(0xFF808080) });
    let caret_color = Rgba8 { a: 255, ..style.color };
    let paint = {
        let (state, caret, layout) = (tb.state.clone(), tb.caret.clone(), layout);
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                let quad = |window: &mut Window, (l, t, r, b): (f32, f32, f32, f32), color: Rgba8| {
                    fill_quad(window, [layout_to_window(l, t), layout_to_window(r, t), layout_to_window(r, b), layout_to_window(l, b)], color);
                };
                let s = state.read(cx);
                let range = s.selected_range();
                for r in layout.layout.selection(range.clone()) {
                    quad(window, r, SELECTION);
                }
                if let Some(color) = frame {
                    let mut path = gpui::PathBuilder::stroke(px(1.0));
                    path.add_polygon(&corners, true);
                    if let Ok(path) = path.build() {
                        window.paint_path(path, hsla(color));
                    }
                }
                let focused = gpui::Focusable::focus_handle(s, cx).is_focused(window);
                if focused && range.is_empty() && caret.visible() {
                    let (x, top, height) = layout.layout.caret(s.cursor());
                    // One window pixel wide, wider for large text.
                    let w = (font_size / 24.0).round().max(1.0) / zoom;
                    quad(window, (x - w / 2.0, top, x + w / 2.0, top + height), caret_color);
                }
                // Dragging selects, also past the text.
                window.on_mouse_event({
                    let (state, caret, offset_at) = (state.clone(), caret.clone(), offset_at.clone());
                    move |e: &MouseMoveEvent, phase, _, cx| {
                        let Some(anchor) = caret.anchor.get().filter(|_| phase == DispatchPhase::Bubble) else { return };
                        if e.pressed_button != Some(MouseButton::Left) {
                            caret.anchor.set(None);
                            return;
                        }
                        let offset = offset_at(e.position);
                        state.update(cx, |s, cx| s.set_selected_range_with_direction(anchor.min(offset)..anchor.max(offset), offset < anchor, cx));
                    }
                });
                window.on_mouse_event({
                    let caret = caret.clone();
                    move |e: &MouseUpEvent, phase, _, _| {
                        if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                            caret.anchor.set(None);
                        }
                    }
                });
            },
        )
        .absolute()
        .size_full()
    };
    Some(div().absolute().top_0().left_0().size_full().child(hidden).child(paint).child(clicks).into_any_element())
}

/// The corners of the box the text is typed in (a text's bounds, a speech balloon's body), turned with the annotation,
/// in image pixels.
fn frame_corners(layout: &TextCaret) -> [sharex_annotate::Point; 4] {
    let f = layout.frame;
    let corner = |x: f32, y: f32| layout.to_image(x - layout.origin.x, y - layout.origin.y);
    [corner(f.left, f.top), corner(f.right, f.top), corner(f.right, f.bottom), corner(f.left, f.bottom)]
}

/// Fills the quadrilateral `corners` (window points, clockwise). An upright rectangle is snapped to whole device pixels
/// so a thin caret stays sharp.
fn fill_quad(window: &mut Window, corners: [Point<Pixels>; 4], color: Rgba8) {
    let [a, b, c, d] = corners;
    if a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x {
        let scale = window.scale_factor();
        let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
        let (l, t, r, bt) = (snap(a.x.min(c.x)), snap(a.y.min(c.y)), snap(a.x.max(c.x)), snap(a.y.max(c.y)));
        let r = if r <= l { l + px(1.0 / scale) } else { r };
        window.paint_quad(gpui::fill(Bounds::from_corners(gpui::point(l, t), gpui::point(r, bt)), hsla(color)));
        return;
    }
    sharex_ui::hairline::fill_polygon(window, &corners, hsla(color));
}

/// The word around byte `offset` of `text`, for a double click: letters and digits, a run of spaces, or a run of other
/// characters, never past a line.
fn word_at(text: &str, offset: usize) -> Range<usize> {
    #[derive(PartialEq)]
    enum Class {
        Word,
        Space,
        Other,
        Break,
    }
    let class = |c: char| match c {
        '\n' | '\r' => Class::Break,
        c if c.is_alphanumeric() || c == '_' => Class::Word,
        c if c.is_whitespace() => Class::Space,
        _ => Class::Other,
    };
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let after = text[offset..].chars().next().filter(|c| class(*c) != Class::Break);
    let Some(c) = after.or_else(|| text[..offset].chars().next_back()) else { return offset..offset };
    let k = class(c);
    if k == Class::Break {
        return offset..offset;
    }
    let start = offset - text[..offset].chars().rev().take_while(|c| class(*c) == k).map(char::len_utf8).sum::<usize>();
    let end = offset + text[offset..].chars().take_while(|c| class(*c) == k).map(char::len_utf8).sum::<usize>();
    start..end
}

/// The hidden text area's font.
fn text_font<E: Styled>(e: E, style: &TextStyle, font_size: f32) -> E {
    let installed = sharex_render::text::font_families().iter().any(|f| f.eq_ignore_ascii_case(&style.font_family));
    let mut e = if installed {
        e.font_family(SharedString::from(style.font_family.clone()))
    } else {
        e
    }
    .text_size(px(font_size));
    if style.bold {
        e = e.font_weight(gpui::FontWeight::BOLD);
    }
    if style.italic {
        e = e.italic();
    }
    e
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn a_double_click_selects_the_word_under_it() {
        let text = "Hello, big world\nnext";
        assert_eq!(word_at(text, 1), 0..5);
        // At a word's end, the word before.
        assert_eq!(word_at(text, 16), 11..16);
        assert_eq!(word_at(text, 5), 5..6);
        assert_eq!(word_at(text, 6), 6..7);
        assert_eq!(word_at(text, 17), 17..21);
        assert_eq!(word_at("", 0), 0..0);
        assert_eq!(word_at("a\n\nb", 2), 2..2);
        // An offset inside a character is taken from its start.
        assert_eq!(word_at("にほん abc", 1), 0..9);
    }
}
