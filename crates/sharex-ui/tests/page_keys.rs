//! Page Up and Page Down scroll the viewer that holds the focused control, as Avalonia's `ScrollViewer` does, and a held
//! track stops paging when the button is let go.

use gpui::{div, point, px, Context, FocusHandle, InteractiveElement as _, IntoElement, Modifiers, MouseButton, ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window};
use sharex_theme::ThemeKind;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::Theme;

/// A page 100 high over 250 of content, with a list in it 50 high over `list` of content that holds the focus.
struct Page {
    page: ScrollHandle,
    list: ScrollHandle,
    list_content: f32,
    focus: FocusHandle,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = div()
            .id("list")
            .h(px(50.0))
            .flex_none()
            .overflow_y_scroll()
            .track_scroll(&self.list)
            .child(div().h(px(self.list_content)).track_focus(&self.focus))
            .vertical_scroll_bar(&self.list, cx);
        div()
            .id("page")
            .h(px(100.0))
            .w(px(200.0))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.page)
            .child(list)
            .child(div().h(px(200.0)).flex_none())
            .vertical_scroll_bar(&self.page, cx)
    }
}

/// How far the page and the list are scrolled after each of `keys`.
fn scrolled(list_content: f32, keys: &[&str], cx: &mut gpui::TestAppContext) -> Vec<(f32, f32)> {
    cx.update(|cx| {
        gpui::init(cx);
        Theme::init(cx, ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(|_, cx| Page { page: ScrollHandle::new(), list: ScrollHandle::new(), list_content, focus: cx.focus_handle() });
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&view.read(cx).focus.clone(), cx);
    });
    cx.run_until_parked();
    let at = |handle: &ScrollHandle| -f32::from(handle.offset().y);
    keys.iter()
        .map(|key| {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            view.read_with(cx, |v, _| (at(&v.page), at(&v.list)))
        })
        .collect()
}

#[gpui::test]
fn the_page_scrolls_by_its_height_and_stops_at_the_ends(cx: &mut gpui::TestAppContext) {
    let keys = ["pagedown", "pagedown", "pageup", "shift-pageup", "pageup"];
    assert_eq!(scrolled(20.0, &keys, cx), [(100.0, 0.0), (150.0, 0.0), (50.0, 0.0), (50.0, 0.0), (0.0, 0.0)]);
}

#[gpui::test]
fn a_list_that_scrolls_keeps_the_keys(cx: &mut gpui::TestAppContext) {
    assert_eq!(scrolled(70.0, &["pagedown", "pagedown", "pageup"], cx), [(0.0, 20.0), (0.0, 20.0), (0.0, 0.0)]);
}

#[gpui::test]
fn a_track_let_go_out_of_sight_stops_paging(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        gpui::init(cx);
        Theme::init(cx, ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(|_, cx| Tall { page: ScrollHandle::new(), focus: cx.focus_handle() });
    cx.run_until_parked();
    let wait = |cx: &mut gpui::VisualTestContext| {
        for _ in 0..6 {
            cx.executor().advance_clock(std::time::Duration::from_millis(100));
            cx.run_until_parked();
        }
        -f32::from(view.read_with(cx, |v, _| v.page.offset().y))
    };
    let track = point(px(195.0), px(80.0));
    cx.simulate_mouse_down(track, MouseButton::Left, Modifiers::none());
    assert_eq!(wait(cx), 500.0, "a page for the press, then at 300, 400, 500 and 600ms");
    // Another program took the mouse meanwhile: the window hears of the release from the next move.
    cx.simulate_mouse_move(track, None, Modifiers::none());
    assert_eq!(wait(cx), 500.0);
}

/// A page 100 high over 10,000 of content.
struct Tall {
    page: ScrollHandle,
    focus: FocusHandle,
}

impl Render for Tall {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("tall")
            .h(px(100.0))
            .w(px(200.0))
            .overflow_y_scroll()
            .track_scroll(&self.page)
            .track_focus(&self.focus)
            .child(div().h(px(10_000.0)))
            .vertical_scroll_bar(&self.page, cx)
    }
}
