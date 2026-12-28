use super::*;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use sharex_video_editor::model::{Id, Media, MediaKind};
use sharex_video_editor::time::FrameRate;

fn seconds(s: f64) -> Time {
    Time::from_seconds(s)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// A player with a video of 20 s, which doesn't exist, paused at its start.
fn player(cx: &mut TestAppContext) -> (Entity<VideoPlayerWindow>, &mut VisualTestContext) {
    // The player has threads of its own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui::component::init(cx);
        Theme::init(cx, sharex_theme::ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(|window, cx| VideoPlayerWindow::new(Default::default(), window, cx));
    cx.simulate_resize(size(px(1000.0), px(700.0)));
    draw(cx);
    view.update(cx, |v, cx| {
        assert!(!v.viewer.player.is_playing());
        let media = Media { id: Id(0), path: "a.mp4".into(), kind: MediaKind::Video, width: 1280, height: 720, duration: seconds(20.0), rate: Some(FrameRate::FPS_30), has_audio: true, pointer: None };
        v.set_video(media, Time::ZERO, cx);
        assert!(v.viewer.player.is_playing(), "a video plays once it is open");
        v.viewer.player.pause();
        v.seek(Time::ZERO, cx);
    });
    draw(cx);
    (view, cx)
}

fn state(view: &Entity<VideoPlayerWindow>, cx: &mut VisualTestContext) -> (Time, bool) {
    view.update(cx, |v, _| (v.viewer.player.position(), v.viewer.player.is_playing()))
}

#[gpui::test]
fn the_keys_go_through_the_video(cx: &mut TestAppContext) {
    let (view, cx) = player(cx);
    cx.simulate_keystrokes("right right left");
    assert_eq!(state(&view, cx).0, seconds(5.0));
    cx.simulate_keystrokes(". . ,");
    assert!((state(&view, cx).0 - seconds(5.0 + 1.0 / 30.0)).seconds().abs() < 1e-6);
    cx.simulate_keystrokes("end right");
    assert_eq!(state(&view, cx).0, seconds(20.0));
    cx.simulate_keystrokes("home left");
    assert_eq!(state(&view, cx), (Time::ZERO, false));
    cx.simulate_keystrokes("space");
    assert!(state(&view, cx).1);
    cx.simulate_keystrokes("space");
    assert!(!state(&view, cx).1);
}

#[gpui::test]
fn the_keys_change_the_volume(cx: &mut TestAppContext) {
    let (view, cx) = player(cx);
    let volume = |cx: &mut VisualTestContext| view.update(cx, |v, _| (v.viewer.volume() * 100.0).round());
    cx.simulate_keystrokes("up down down");
    assert_eq!(volume(cx), 90.0, "it goes no higher than all of it");
    cx.simulate_keystrokes("m down");
    assert_eq!(volume(cx), 0.0, "quieter stays muted");
    cx.simulate_keystrokes("up");
    assert_eq!(volume(cx), 90.0);
    cx.simulate_keystrokes("m m");
    assert_eq!(volume(cx), 90.0);
}

#[gpui::test]
fn playback_waits_while_the_bar_is_held(cx: &mut TestAppContext) {
    let (view, cx) = player(cx);
    view.update(cx, |v, _| v.viewer.player.play());
    let bar = cx.debug_bounds("vp-seek").expect("the bar");
    cx.simulate_mouse_down(bar.center(), MouseButton::Left, Modifiers::none());
    draw(cx);
    let (time, playing) = state(&view, cx);
    assert!((time.seconds() - 10.0).abs() < 0.5 && !playing, "{time:?}");
    cx.simulate_mouse_up(bar.center(), MouseButton::Left, Modifiers::none());
    draw(cx);
    assert!(state(&view, cx).1, "it goes on when the bar is let go");
    // One that was paused stays so.
    view.update(cx, |v, _| v.viewer.player.pause());
    cx.simulate_click(bar.center(), Modifiers::none());
    draw(cx);
    assert!(!state(&view, cx).1);
}

#[gpui::test]
fn a_press_on_the_picture_plays(cx: &mut TestAppContext) {
    let (view, cx) = player(cx);
    let picture = gpui::point(px(500.0), px(300.0));
    cx.simulate_click(picture, Modifiers::none());
    assert!(state(&view, cx).1);
    cx.simulate_click(picture, Modifiers::none());
    assert!(!state(&view, cx).1);
}

#[gpui::test]
fn the_controls_hide_over_a_video_that_plays(cx: &mut TestAppContext) {
    let (view, cx) = player(cx);
    view.update(cx, |v, _| {
        let Some(long_ago) = Instant::now().checked_sub(CONTROLS_TIMEOUT) else { return };
        v.last_used = long_ago;
        assert!(v.shows_controls(), "a paused video keeps them");
        v.viewer.player.play();
        assert!(!v.shows_controls());
        v.over_controls = true;
        assert!(v.shows_controls());
        v.over_controls = false;
        v.seeking = Some(true);
        assert!(v.shows_controls());
        v.end_seek();
        v.last_used = Instant::now();
        assert!(v.shows_controls());
    });
}

#[gpui::test]
fn a_double_click_fills_the_screen(cx: &mut TestAppContext) {
    let (view, cx) = player(cx);
    let double = |cx: &mut VisualTestContext| {
        let position = gpui::point(px(500.0), px(300.0));
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent { position, button: MouseButton::Left, click_count, ..Default::default() });
            cx.simulate_event(gpui::MouseUpEvent { position, button: MouseButton::Left, click_count, ..Default::default() });
        }
        draw(cx);
        cx.update(|window, _| window.is_fullscreen())
    };
    // One that rests at its end stays there, which a click plays from the start.
    cx.simulate_keystrokes("end");
    assert!(double(cx));
    assert_eq!(state(&view, cx), (seconds(20.0), false));
    // One that plays goes on.
    view.update(cx, |v, _| v.viewer.player.play());
    assert!(!double(cx));
    assert!(state(&view, cx).1);
}

#[gpui::test]
fn every_control_has_a_name(cx: &mut TestAppContext) {
    let (_, cx) = player(cx);
    cx.simulate_accessibility_activation();
    draw(cx);
    let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
    assert_eq!(sharex_test_support::unnamed_controls(&tree), [""; 0]);
}
