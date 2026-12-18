//! The links in a text box, as ShareX's `TextBoxLinkHighlighter` finds and draws them: every URL in the text is
//! underlined with a 1px line in `ShareX.Brush.Link` (the text keeps its own colour), and Ctrl+click on one opens
//! it, with the hand cursor while Ctrl is held over it. A box takes part through [`underline`] and [`ctrl_click`]; the underlines
//! go in with the selection colour [`crate::text_selection`] keeps, as GPUI Kit's text area has one layer of text
//! decorations.

use gpui::component::input::{TextDecoration, TextareaState};
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, App, ElementId, Entity, EntityId, EntityInputHandler as _, Global, HighlightStyle, Hsla, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, UnderlineStyle, Window,
};
use std::collections::HashSet;
use std::ops::Range;

/// A link found by [`find_links`]: where it sits in the text (UTF-8 bytes) and the URL it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLink {
    pub range: Range<usize>,
    pub url: String,
}

/// `TextBoxLinkHighlighter.FindLinks`: matches of `\b(?:(?:https?|ftp)://|www\.)[^\s<>"]+` (any case), each without
/// the sentence punctuation after it and kept only if it has a `.`; a `www.` link opens as `https://`.
pub fn find_links(text: &str) -> Vec<TextLink> {
    let mut links = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let Some((start, prefix)) = next_start(text, at) else { break };
        let end = text[start + prefix..].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"')).map_or(text.len(), |i| start + prefix + i);
        let value = trim_trailing_punctuation(&text[start..end]);
        if !value.is_empty() && value.contains('.') {
            let url = if value.len() >= 4 && value[..4].eq_ignore_ascii_case("www.") { format!("https://{value}") } else { value.to_string() };
            links.push(TextLink { range: start..start + value.len(), url });
        }
        at = end;
    }
    links
}

/// Where the next match starts at or after `from`, and the length of its scheme or `www.`. The `\b` before it: the
/// character before isn't a word character (a letter, a digit or `_`).
fn next_start(text: &str, from: usize) -> Option<(usize, usize)> {
    const PREFIXES: [&str; 4] = ["https://", "http://", "ftp://", "www."];
    for (i, _) in text[from..].char_indices() {
        let start = from + i;
        let rest = &text[start..];
        let Some(prefix) = PREFIXES.iter().find(|p| rest.len() >= p.len() && rest.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes())) else { continue };
        let boundary = text[..start].chars().next_back().is_none_or(|c| !is_word(c));
        // `[^\s<>"]+` needs a character after the prefix.
        let more = rest[prefix.len()..].chars().next().is_some_and(|c| !c.is_whitespace() && !matches!(c, '<' | '>' | '"'));
        if boundary && more {
            return Some((start, prefix.len()));
        }
    }
    None
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `TrimTrailingPunctuation`: sentence punctuation after a URL isn't part of it, and a closing bracket only is when
/// the URL opened one.
fn trim_trailing_punctuation(value: &str) -> &str {
    let mut end = value.len();
    while let Some(c) = value[..end].chars().next_back() {
        let count = |ch: char| value[..end].matches(ch).count();
        let trim = ".,;:!?'\"".contains(c)
            || (c == ')' && count('(') < count(')'))
            || (c == ']' && count('[') < count(']'))
            || (c == '}' && count('{') < count('}'));
        if !trim {
            break;
        }
        end -= c.len_utf8();
    }
    &value[..end]
}

/// The boxes whose links [`underline`] marked.
#[derive(Default)]
struct Marked(HashSet<EntityId>);
impl Global for Marked {}

/// Underlines the links in `state`'s text from now on, in `ShareX.Brush.Link` ([`sharex_theme::Palette::link`]), as long as the box
/// lives. The underlines go in with the selection colour [`crate::text_selection`] keeps on the box, so they follow
/// every edit, and the theme and accent.
pub fn underline(state: &Entity<TextareaState>, cx: &mut App) {
    let id = state.entity_id();
    if !cx.default_global::<Marked>().0.insert(id) {
        return;
    }
    state.update(cx, |_, cx| {
        cx.on_release(move |_, cx| {
            if cx.has_global::<Marked>() {
                cx.global_mut::<Marked>().0.remove(&id);
            }
        })
        .detach();
        // `text_selection` redraws the box's decorations on its next notification.
        cx.notify();
    });
}

/// Whether [`underline`] marked the box `id`.
pub(crate) fn marked(id: EntityId, cx: &App) -> bool {
    cx.try_global::<Marked>().is_some_and(|m| m.0.contains(&id))
}

/// The decorations of `text`'s links: a 1px underline in `colour`, the text keeping its own.
pub(crate) fn underlines(text: &str, colour: Hsla) -> Vec<TextDecoration> {
    let style = HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.0), color: Some(colour), wavy: false }), ..Default::default() };
    find_links(text).into_iter().map(|l| TextDecoration::new(l.range, style)).collect()
}

/// The link under `point` (window coordinates) in `state`'s text, as the box laid it out last.
fn link_at(state: &Entity<TextareaState>, point: Point<Pixels>, window: &mut Window, cx: &mut App) -> Option<TextLink> {
    state.update(cx, |s, cx| {
        let utf16 = s.character_index_for_point(point, window, cx)?;
        let text = s.text().to_string();
        let byte = utf16_to_byte(&text, utf16);
        find_links(&text).into_iter().find(|l| l.range.contains(&byte))
    })
}

/// The UTF-8 offset of the UTF-16 offset `utf16` in `text`.
fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (i, c) in text.char_indices() {
        if units >= utf16 {
            return i;
        }
        units += c.len_utf16();
    }
    text.len()
}

/// Where the pointer is over a box [`ctrl_click`] wraps, and whether the hand shows.
#[derive(Default)]
struct Pointer {
    at: Option<Point<Pixels>>,
    over_link: bool,
}

/// `TextBoxLinkHighlighter`'s pointer side around a text area's element `content`: while Ctrl is held with the pointer
/// over a link in `state`, the pointer is the hand, and a left press opens the link (`open` with its URL) instead of
/// placing the caret. Elsewhere, and without Ctrl, the box takes the pointer as usual.
///
/// Whether the hand shows is worked out again on every frame, from the pointer's last place, Ctrl as the window has it
/// and the text as the box laid it out last, so it follows a scroll and the text changing under a still pointer. A
/// change of Ctrl alone reaches only the elements on the focus path: have the window's root refresh on
/// `on_modifiers_changed`, as Avalonia's highlighter sees the key wherever the focus is. The press doesn't depend on
/// the hand: a Ctrl+press on a link opens it even before a frame showed the hand.
pub fn ctrl_click(
    id: impl Into<ElementId>,
    state: &Entity<TextareaState>,
    content: impl IntoElement,
    open: impl Fn(&str, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let pointer = window.use_keyed_state(id.clone(), cx, |_, _| Pointer::default());
    let over_link = pointer.read(cx).over_link;
    div()
        .id(id)
        .relative()
        .size_full()
        .child(content)
        .on_mouse_move({
            let pointer = pointer.clone();
            move |e: &MouseMoveEvent, window, cx| {
                let showing = pointer.update(cx, |p, _| {
                    p.at = Some(e.position);
                    p.over_link
                });
                // Only a frame with Ctrl down, or one that takes the hand away, can change it.
                if crate::keys::ctrl_held(&e.modifiers) || showing {
                    window.refresh();
                }
            }
        })
        // Typing must not count as the pointer leaving: by default a key press drops hover until the pointer moves.
        .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
        .on_hover({
            let pointer = pointer.clone();
            move |hovered: &bool, window, cx| {
                if !*hovered {
                    let showing = pointer.update(cx, |p, _| {
                        p.at = None;
                        p.over_link
                    });
                    if showing {
                        window.refresh();
                    }
                }
            }
        })
        // `OnTargetPointerPressed` (tunnelling, so the text box doesn't place its caret).
        .capture_any_mouse_down({
            let state = state.clone();
            move |e: &MouseDownEvent, window, cx| {
                if e.button == MouseButton::Left
                    && crate::keys::ctrl_held(&e.modifiers)
                    && let Some(link) = link_at(&state, e.position, window, cx)
                {
                    cx.stop_propagation();
                    open(&link.url, window, cx);
                }
            }
        })
        // After the box has painted, so its layout is this frame's: whether the hand should show.
        .child({
            let (pointer, state) = (pointer, state.clone());
            gpui::canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    let at = pointer.read(cx).at;
                    let over = crate::keys::ctrl_held(&window.modifiers()) && at.is_some_and(|at| link_at(&state, at, window, cx).is_some());
                    if over != over_link {
                        pointer.update(cx, |p, _| p.over_link = over);
                        // Not during this draw: on the next frame.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
            )
            .absolute()
            .size_0()
        })
        .when(over_link, |d| d.child(div().absolute().inset_0().cursor_pointer()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<(&str, String)> {
        find_links(text).into_iter().map(|l| (&text[l.range.clone()], l.url)).collect()
    }

    #[test]
    fn finds_urls_as_the_reference_does() {
        assert_eq!(found("Visit https://getsharex.com."), vec![("https://getsharex.com", "https://getsharex.com".into())]);
        assert_eq!(found("see www.example.com, then"), vec![("www.example.com", "https://www.example.com".into())]);
        assert_eq!(found("HTTP://A.B ftp://files.example.org/x"), vec![("HTTP://A.B", "HTTP://A.B".into()), ("ftp://files.example.org/x", "ftp://files.example.org/x".into())]);
        // A closing bracket stays only when the URL opened one.
        assert_eq!(found("(https://en.wikipedia.org/wiki/Foo_(bar))"), vec![("https://en.wikipedia.org/wiki/Foo_(bar)", "https://en.wikipedia.org/wiki/Foo_(bar)".into())]);
        // Stops at whitespace, `<`, `>` and `"`.
        assert_eq!(found("<https://a.example/b>\"x"), vec![("https://a.example/b", "https://a.example/b".into())]);
    }

    #[test]
    fn skips_what_the_reference_skips() {
        // No dot, inside a word, or a bare prefix.
        assert!(found("http://localhost and https://").is_empty());
        assert!(found("xhttp://a.b awww.b.c").is_empty());
        assert!(found("").is_empty());
        // Byte ranges stay on character boundaries around non-ASCII text.
        assert_eq!(found("é https://ü.example ö"), vec![("https://ü.example", "https://ü.example".into())]);
    }

    #[test]
    fn hit_offsets_and_underlines_line_up_with_the_links() {
        // The kit hit tests in UTF-16; `é` and `😀` take one and two units but two and four bytes.
        let text = "é😀 https://a.example";
        assert_eq!(utf16_to_byte(text, 0), 0);
        assert_eq!(utf16_to_byte(text, 1), 2);
        assert_eq!(utf16_to_byte(text, 3), 6);
        assert_eq!(utf16_to_byte(text, 4), 7);
        assert_eq!(utf16_to_byte(text, 99), text.len());
        let colour = gpui::blue();
        let lines = underlines(text, colour);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].range, 7..text.len());
        assert_eq!(lines[0].style.color, None, "the text keeps its own colour");
        assert_eq!(lines[0].style.underline, Some(UnderlineStyle { thickness: px(1.0), color: Some(colour), wavy: false }));
    }
}
