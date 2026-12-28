use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use sharex_video_editor::model::{Id, Media, MediaKind};
use sharex_video_editor::time::FrameRate;

fn seconds(s: f64) -> Time {
    Time::from_seconds(s)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn media(length: f64) -> Media {
    Media { id: Id(0), path: "a.mp4".into(), kind: MediaKind::Video, width: 1280, height: 720, duration: seconds(length), rate: Some(FrameRate::FPS_30), has_audio: true, pointer: None }
}

/// A trimmer with a video of 8 s, which doesn't exist, at 100 pixels a second.
fn trimmer(cx: &mut TestAppContext) -> (Entity<VideoTrimmerWindow>, &mut VisualTestContext) {
    // The player and the previews are threads of their own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui::component::init(cx);
        Theme::init(cx, sharex_theme::ThemeKind::Dark);
    });
    let services = VideoTrimmerServices { export: Default::default(), title_icon: None, screen: None };
    let (view, cx) = cx.add_window_view(|window, cx| VideoTrimmerWindow::new(services, window, cx));
    cx.simulate_resize(size(px(1100.0), px(760.0)));
    draw(cx);
    view.update(cx, |v, cx| v.set_video(media(8.0), Time::ZERO, cx));
    draw(cx);
    view.update(cx, |v, cx| {
        v.timeline.fit_next = false;
        v.timeline.view = View { zoom: 100.0, ..View::default() };
        cx.notify();
    });
    draw(cx);
    (view, cx)
}

fn at(view: &Entity<VideoTrimmerWindow>, time: f64, cx: &mut VisualTestContext) -> Point<Pixels> {
    view.update(cx, |v, _| v.timeline.bounds.get().origin + point(px(v.timeline.view.x(seconds(time))), px(30.0)))
}

fn hold(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    draw(cx);
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    draw(cx);
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    hold(cx, from, to);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    draw(cx);
}

fn kept(view: &Entity<VideoTrimmerWindow>, cx: &mut VisualTestContext) -> (f64, f64) {
    let round = |t: Time| (t.seconds() * 100.0).round() / 100.0;
    view.update(cx, |v, _| (round(v.span().start()), round(v.span().end())))
}

fn position(view: &Entity<VideoTrimmerWindow>, cx: &mut VisualTestContext) -> Time {
    view.update(cx, |v, _| v.viewer.player.position())
}

#[test]
fn an_end_is_grabbed_from_both_sides() {
    let view = View { zoom: 100.0, ..View::default() };
    let mut span = Span::whole(seconds(8.0));
    span.trim(Edge::Start, seconds(2.0), FrameRate::FPS_30);
    span.trim(Edge::End, seconds(4.0), FrameRate::FPS_30);
    for (x, edge) in [(195.0, Some(Edge::Start)), (205.0, Some(Edge::Start)), (220.0, None), (395.0, Some(Edge::End)), (405.0, Some(Edge::End)), (420.0, None), (180.0, None)] {
        assert_eq!(edge_at(&span, &view, x), edge, "{x}");
    }
    // Both ends in a few pixels, each still from its side.
    span.trim(Edge::End, seconds(2.0), FrameRate::FPS_30);
    assert_eq!((edge_at(&span, &view, 196.0), edge_at(&span, &view, 206.0)), (Some(Edge::Start), Some(Edge::End)));
}

#[gpui::test]
fn the_ends_are_dragged_and_undone(cx: &mut TestAppContext) {
    let (view, cx) = trimmer(cx);
    view.update(cx, |v, cx| {
        assert!(!v.can_export(), "nothing is cut off yet");
        v.seek(seconds(5.0), cx);
    });
    // From the margin before the video. While it is held, the stage shows the picture there; the playhead stays.
    let (from, to) = (at(&view, 0.0, cx) - point(px(5.0), px(0.0)), at(&view, 2.0, cx));
    hold(cx, from, to);
    assert_eq!(view.update(cx, |v, _| (v.peeked(), v.being_cut())), (Some(seconds(2.0)), Some((Time::ZERO, seconds(2.0)))));
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    draw(cx);
    assert_eq!((kept(&view, cx), position(&view, cx)), ((2.0, 8.0), seconds(5.0)));
    // Near the playhead the end catches on it.
    let (from, to) = (at(&view, 7.97, cx), at(&view, 5.06, cx));
    drag(cx, from, to);
    assert_eq!(kept(&view, cx), (2.0, 5.0));
    assert!(view.update(cx, |v, _| v.can_export()));
    // Each drag is one step, and one that comes back is none.
    let from = at(&view, 2.0, cx);
    hold(cx, from, from + point(px(100.0), px(0.0)));
    cx.simulate_mouse_move(from, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(from, MouseButton::Left, Modifiers::none());
    draw(cx);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(kept(&view, cx), (2.0, 8.0));
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(kept(&view, cx), (0.0, 8.0));
    cx.simulate_keystrokes("secondary-y secondary-y");
    assert_eq!(kept(&view, cx), (2.0, 5.0));
}

#[gpui::test]
fn the_keys_trim_and_move(cx: &mut TestAppContext) {
    let (view, cx) = trimmer(cx);
    let ruler = at(&view, 2.0, cx) - point(px(0.0), px(45.0));
    cx.simulate_click(ruler, Modifiers::none());
    assert_eq!(position(&view, cx), seconds(2.0));
    cx.simulate_keystrokes("i shift-right shift-right o");
    assert_eq!(kept(&view, cx), (2.0, 4.0));
    cx.simulate_keystrokes("home");
    assert_eq!(position(&view, cx), seconds(2.0));
    cx.simulate_keystrokes("end");
    assert_eq!(position(&view, cx), seconds(4.0));
    cx.simulate_keystrokes(", , .");
    assert!((position(&view, cx) - seconds(4.0 - 1.0 / 30.0)).seconds().abs() < 1e-6);
    // The Video editor's keys do the same.
    cx.simulate_keystrokes("shift-left q");
    assert_eq!(kept(&view, cx), (2.97, 4.0));
    // A click on an end only moves the playhead.
    let end = at(&view, 4.0, cx);
    cx.simulate_click(end, Modifiers::none());
    assert_eq!((kept(&view, cx), position(&view, cx)), ((2.97, 4.0), seconds(4.0)));
}

#[gpui::test]
fn a_typed_time_is_taken_on_enter(cx: &mut TestAppContext) {
    let (view, cx) = trimmer(cx);
    let write = |edge: Edge, text: &str, cx: &mut VisualTestContext| {
        let state = view.update(cx, |v, _| v.time_box(edge).clone());
        cx.update(|window, cx| {
            window.focus(&state.focus_handle(cx), cx);
            state.set_text_if_changed(text.to_owned(), window, cx);
        });
        draw(cx);
        // The window's keys are for the box here.
        cx.simulate_keystrokes("space enter");
        draw(cx);
        state.read_with(cx, |s, _| s.value().to_string())
    };
    assert_eq!(write(Edge::Start, "00:00:01.500", cx), "00:00:01.500");
    assert_eq!((kept(&view, cx), position(&view, cx)), ((1.5, 8.0), seconds(1.5)), "it goes there");
    assert!(view.update(cx, |v, _| !v.viewer.player.is_playing()));
    assert_eq!(write(Edge::End, "00:00:06.000", cx), "00:00:06.000");
    // What is no time, or too late a one.
    assert_eq!(write(Edge::End, "soon", cx), "00:00:06.000");
    assert_eq!(write(Edge::End, "99:00:00.000", cx), "00:00:08.000");
    assert_eq!(kept(&view, cx), (1.5, 8.0));
    // The box follows an undo, and the keys are the window's again.
    cx.simulate_keystrokes("secondary-z");
    draw(cx);
    assert_eq!(view.update(cx, |v, cx| v.end_text.read(cx).value().to_string()), "00:00:06.000");
}

#[gpui::test]
fn the_export_asks_how_first(cx: &mut TestAppContext) {
    let (view, cx) = trimmer(cx);
    let is_open = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.export.is_some());
    cx.simulate_keystrokes("secondary-e");
    assert!(!is_open(cx), "nothing is cut off");
    view.update(cx, |v, cx| v.trim(Edge::Start, seconds(1.0), cx));
    cx.simulate_keystrokes("secondary-e");
    draw(cx);
    assert!(is_open(cx));
    let precise = cx.debug_bounds("vt-precise").expect("the ways to export");
    cx.simulate_click(precise.center(), Modifiers::none());
    draw(cx);
    assert!(view.update(cx, |v, _| v.precise));
    // The window's keys do nothing under it.
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(kept(&view, cx), (1.0, 8.0));
    cx.simulate_keystrokes("escape");
    assert!(!is_open(cx));
}

#[gpui::test]
fn an_export_counts_from_where_the_file_begins(cx: &mut TestAppContext) {
    let (view, cx) = trimmer(cx);
    view.update(cx, |v, cx| {
        v.set_video(media(8.0), seconds(0.5), cx);
        v.trim(Edge::End, seconds(6.0), cx);
        assert_eq!(v.file_times(), (0.0, 6.5, 8.5), "sound before the pictures stays");
        v.trim(Edge::Start, seconds(2.0), cx);
        v.trim(Edge::End, seconds(8.0), cx);
        assert_eq!(v.file_times(), (2.5, 8.5, 8.5));
    });
}

#[gpui::test]
fn another_video_starts_over(cx: &mut TestAppContext) {
    let (view, cx) = trimmer(cx);
    view.update(cx, |v, cx| {
        v.trim(Edge::Start, seconds(3.0), cx);
        v.set_video(media(20.0), Time::ZERO, cx);
    });
    draw(cx);
    draw(cx);
    assert_eq!(kept(&view, cx), (0.0, 20.0));
    view.update(cx, |v, _| {
        assert!(!v.history.can_undo());
        let (width, end) = (f32::from(v.timeline.bounds.get().size.width), v.timeline.view.x(seconds(20.0)));
        assert!(end > width * 0.9 && end < width, "all of it shows: {end} of {width}");
    });
}

#[gpui::test]
fn every_control_has_a_name(cx: &mut TestAppContext) {
    let (_, cx) = trimmer(cx);
    cx.simulate_accessibility_activation();
    draw(cx);
    let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
    assert_eq!(sharex_test_support::unnamed_controls(&tree), [""; 0]);
}
