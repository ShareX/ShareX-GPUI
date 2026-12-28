//! What the mouse and the keys do in the window.

use super::*;
use crate::timeline::Drag;
use sharex_audio_editor::effects::Kind;
use gpui::{point, Bounds, Modifiers, TestAppContext, VisualTestContext};

fn s(seconds: f64) -> Time {
    Time::from_seconds(seconds)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

type View = Entity<AudioEditorWindow>;

/// An editor with two 4 s files on tracks of their own, at 100 pixels a second. The files don't exist: the window works
/// without their waveforms.
fn editor(cx: &mut TestAppContext) -> (View, [Id; 2], &mut VisualTestContext) {
    // The player and the decoder are threads of their own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui::component::init(cx);
        Theme::init(cx, sharex_theme::ThemeKind::Dark);
    });
    let (view, cx) = cx.add_window_view(|window, cx| AudioEditorWindow::new(AudioEditorServices::default(), Player::silent, window, cx));
    cx.simulate_resize(size(px(1360.0), px(820.0)));
    let clips = view.update(cx, |v, cx| {
        let files = ["a.wav", "b.wav"].map(|name| (Source { id: Id(0), path: name.into(), duration: s(4.0), channels: 2 }, 48_000));
        v.edit(cx, |p| add_sources(p, files.to_vec(), None))
    });
    draw(cx);
    view.update(cx, |v, cx| {
        v.timeline.fit_next = false;
        v.timeline.view.zoom = 100.0;
        cx.notify();
    });
    draw(cx);
    (view, [clips[0], clips[1]], cx)
}

/// The point of the window at `time` on track `track`, this far down on it.
fn at(view: &View, track: usize, time: f64, down: f32, cx: &mut VisualTestContext) -> Point<Pixels> {
    view.update(cx, |v, _| {
        let top = layout::top(track, v.timeline.height) - v.timeline.view.scroll_y;
        v.timeline.bounds.get().origin + point(px(v.timeline.view.x(s(time))), px(top + down))
    })
}

const NAME: f32 = 8.0;
const BODY: f32 = 80.0;

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>, modifiers: Modifiers) {
    cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    draw(cx);
    for i in 1..=4 {
        let part = i as f32 / 4.0;
        cx.simulate_mouse_move(point(from.x + (to.x - from.x) * part, from.y + (to.y - from.y) * part), Some(MouseButton::Left), modifiers);
        draw(cx);
    }
    cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
    draw(cx);
}

/// The start and length of every track's clips, in seconds.
fn spans(view: &View, cx: &mut VisualTestContext) -> Vec<Vec<(f64, f64)>> {
    let round = |t: Time| (t.seconds() * 100.0).round() / 100.0;
    view.update(cx, |v, _| v.project().tracks.iter().map(|t| t.clips.iter().map(|c| (round(c.start), round(c.length))).collect()).collect())
}

fn selected(view: &View, cx: &mut VisualTestContext) -> Selection {
    view.update(cx, |v, _| v.selection.clone())
}

fn position(view: &View, cx: &mut VisualTestContext) -> Time {
    view.update(cx, |v, _| v.player.position())
}

#[gpui::test]
fn a_part_is_selected_and_taken_out(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let track = view.update(cx, |v, _| v.project().tracks[0].id);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 2.5, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    assert_eq!(selected(&view, cx), Selection::Range { from: s(1.0), to: s(2.5), tracks: vec![track] });
    assert_eq!(position(&view, cx), s(1.0), "it plays from there");
    cx.simulate_keystrokes("delete");
    assert_eq!(spans(&view, cx), [vec![(0.0, 1.0), (1.0, 1.5)], vec![(0.0, 4.0)]]);
    assert!(selected(&view, cx).is_none());
    cx.simulate_keystrokes("secondary-z");
    // Backwards, and over both tracks.
    let (from, to) = (at(&view, 1, 2.5, BODY, cx), at(&view, 0, 1.0, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    assert!(matches!(selected(&view, cx), Selection::Range { from, to, tracks } if from == s(1.0) && to == s(2.5) && tracks.len() == 2));
    cx.simulate_keystrokes("secondary-l");
    assert_eq!(spans(&view, cx), [[(0.0, 1.0), (2.5, 1.5)]; 2], "silence leaves the time");
    cx.simulate_keystrokes("secondary-z secondary-t");
    assert_eq!(spans(&view, cx), [[(0.0, 1.5)]; 2], "what was silenced is still selected, and all that is kept");
}

#[gpui::test]
fn a_track_may_go_while_a_part_of_it_is_selected(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let (from, to) = (at(&view, 1, 1.0, BODY, cx), at(&view, 1, 2.0, BODY, cx));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    // As an undo does, by the keys while the button is held.
    for left in [1, 0] {
        view.update(cx, |v, cx| v.edit(cx, |p| p.remove_track(p.tracks[left].id)));
        cx.simulate_mouse_move(from, Some(MouseButton::Left), Modifiers::default());
        draw(cx);
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    assert_eq!(selected(&view, cx), Selection::None);
}

#[gpui::test]
fn the_selected_part_can_be_changed(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 2.0, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    // Its end, and then with Shift from anywhere.
    let farther = at(&view, 0, 3.0, BODY, cx);
    drag(cx, to, farther, Modifiers::none());
    assert_eq!(view.update(cx, |v, _| v.selection.range()), Some((s(1.0), s(3.0))));
    let place = at(&view, 0, 1.5, BODY, cx);
    cx.simulate_click(place, Modifiers::shift());
    assert_eq!(view.update(cx, |v, _| v.selection.range()), Some((s(1.5), s(3.0))));
    cx.simulate_keystrokes("secondary-t");
    assert_eq!(spans(&view, cx), [vec![(1.5, 1.5)], vec![(0.0, 4.0)]]);
    cx.simulate_keystrokes("secondary-z");
    // Twice on a waveform is all of its clip.
    let place = at(&view, 1, 2.2, BODY, cx);
    cx.simulate_event(gpui::MouseDownEvent { button: MouseButton::Left, position: place, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
    assert_eq!(view.update(cx, |v, _| v.selection.range()), Some((Time::ZERO, s(4.0))));
}

#[gpui::test]
fn a_click_selects_a_clip_and_moves_the_playhead(cx: &mut TestAppContext) {
    let (view, [a, b], cx) = editor(cx);
    let place = at(&view, 1, 2.2, BODY, cx);
    cx.simulate_click(place, Modifiers::none());
    assert_eq!((selected(&view, cx), position(&view, cx)), (Selection::Clips(vec![b]), s(2.2)));
    let place = at(&view, 0, 1.0, BODY, cx);
    let add = if cfg!(target_os = "macos") { Modifiers::command() } else { Modifiers::control() };
    cx.simulate_click(place, add);
    assert_eq!((selected(&view, cx), position(&view, cx)), (Selection::Clips(vec![b, a]), s(2.2)));
    let place = at(&view, 0, 6.0, BODY, cx);
    cx.simulate_click(place, Modifiers::none());
    assert!(selected(&view, cx).is_none());
    // The ruler only moves the playhead.
    cx.simulate_keystrokes("secondary-a");
    let ruler = at(&view, 0, 3.0, -20.0, cx);
    cx.simulate_click(ruler, Modifiers::none());
    assert_eq!((selected(&view, cx), position(&view, cx)), (Selection::Clips(vec![a, b]), s(3.0)));
    cx.simulate_keystrokes("s");
    assert_eq!(spans(&view, cx), [[(0.0, 3.0), (3.0, 1.0)]; 2]);
    cx.simulate_keystrokes("left home");
    assert_eq!(position(&view, cx), Time::ZERO);
}

#[gpui::test]
fn clips_are_moved_trimmed_and_faded(cx: &mut TestAppContext) {
    let (view, [a, _], cx) = editor(cx);
    // By its name, near the end of the other clip, which it catches on.
    let from = at(&view, 0, 2.0, NAME, cx);
    drag(cx, from, from + point(px(397.0), px(0.0)), Modifiers::none());
    assert_eq!(spans(&view, cx), [[(4.0, 4.0)], [(0.0, 4.0)]]);
    // To the other track, after the clip there, and below both to a new one.
    let from = at(&view, 0, 6.0, NAME, cx);
    let to = at(&view, 1, 6.0, NAME, cx);
    drag(cx, from, to, Modifiers::none());
    assert_eq!(spans(&view, cx), [vec![], vec![(0.0, 4.0), (4.0, 4.0)]]);
    let to = at(&view, 2, 2.0, NAME, cx);
    let from = at(&view, 1, 6.0, NAME, cx);
    drag(cx, from, to, Modifiers::none());
    assert_eq!(spans(&view, cx), [vec![], vec![(0.0, 4.0)], vec![(0.0, 4.0)]]);
    // Each drag is one step.
    cx.simulate_keystrokes("secondary-z secondary-z secondary-z");
    assert_eq!(spans(&view, cx), [[(0.0, 4.0)]; 2]);

    let from = at(&view, 0, 3.98, BODY, cx);
    drag(cx, from, from - point(px(148.0), px(0.0)), Modifiers::none());
    assert_eq!(spans(&view, cx)[0], [(0.0, 2.5)]);
    // The handle of the fade in, under the name at the start.
    let handle = at(&view, 0, 0.14, layout::NAME_HEIGHT + layout::HANDLE_TOP, cx);
    let to = at(&view, 0, 1.0, layout::NAME_HEIGHT + layout::HANDLE_TOP, cx);
    drag(cx, handle, to, Modifiers::none());
    assert_eq!(view.update(cx, |v, _| v.project().clip(a).unwrap().fade_in), s(1.0));
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(view.update(cx, |v, _| v.project().clip(a).unwrap().fade_in), Time::ZERO);
}

#[gpui::test]
fn a_clip_stays_under_the_pointer_as_the_view_scrolls(cx: &mut TestAppContext) {
    let (view, [a, _], cx) = editor(cx);
    view.update(cx, |v, _| v.timeline.snapping = false);
    let from = at(&view, 0, 2.0, NAME, cx);
    let right = view.update(cx, |v, _| v.timeline.bounds.get().right());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for _ in 0..6 {
        // Past the side of the tracks, which scrolls them.
        let to = point(right + px(60.0), from.y);
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
        draw(cx);
    }
    let to = point(right - px(100.0), from.y);
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    let (scroll, held) = view.update(cx, |v, _| {
        let view = v.timeline.view;
        (view.scroll, view.time(f32::from(to.x - v.timeline.bounds.get().left())) - v.project().clip(a).unwrap().start)
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert!(scroll > 100.0, "{scroll}");
    assert!((held.seconds() - 2.0).abs() < 1e-3, "it is held at {} s", held.seconds());
}

#[gpui::test]
fn what_is_cut_is_pasted_at_the_playhead(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 2.0, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    cx.simulate_keystrokes("secondary-x");
    assert_eq!(spans(&view, cx)[0], [(0.0, 1.0), (1.0, 2.0)]);
    let place = at(&view, 1, 3.0, BODY, cx);
    cx.simulate_click(place, Modifiers::none());
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(spans(&view, cx)[1], [(0.0, 3.0), (3.0, 1.0), (4.0, 1.0)]);
    assert_eq!(selected(&view, cx).clips().len(), 1);
    cx.simulate_keystrokes("shift-delete");
    assert_eq!(spans(&view, cx)[1], [(0.0, 3.0), (3.0, 1.0)]);
    // In place of a range.
    let (from, to) = (at(&view, 1, 0.0, BODY, cx), at(&view, 1, 2.0, BODY, cx));
    drag(cx, from + point(px(20.0), px(0.0)), to, Modifiers::none());
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(spans(&view, cx)[1].iter().map(|s| s.1).sum::<f64>(), 4.0 - 1.8 + 1.0);
}

#[gpui::test]
fn a_range_becomes_a_clip_and_fades(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 2.0, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    view.update(cx, |v, cx| v.fade(Edge::Start, cx));
    assert_eq!(view.update(cx, |v, _| v.project().tracks[0].clips[1].fade_in), s(1.0));
    cx.simulate_keystrokes("secondary-z escape");
    drag(cx, from, to, Modifiers::none());
    cx.simulate_keystrokes("s");
    assert_eq!(spans(&view, cx)[0], [(0.0, 1.0), (1.0, 1.0), (2.0, 2.0)]);
    let middle = view.update(cx, |v, _| v.project().tracks[0].clips[1].id);
    assert_eq!(selected(&view, cx), Selection::Clips(vec![middle]));
    cx.simulate_keystrokes("secondary-a secondary-j");
    assert_eq!(spans(&view, cx)[0], [(0.0, 4.0)]);
}

#[gpui::test]
fn tracks_are_named_muted_and_scaled(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let track = view.update(cx, |v, _| v.project().tracks[0].id);
    assert_eq!(view.update(cx, |v, _| v.track_name(&v.project().tracks[0])), "a");
    view.update_in(cx, |v, window, cx| v.rename_track(track, window, cx));
    draw(cx);
    // The editor's keys are letters here.
    cx.simulate_input("sm");
    assert_eq!(spans(&view, cx)[0].len(), 1);
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(view.update(cx, |v, _| (v.project().track(track).unwrap().name.clone(), v.renaming.is_none())), ("sm".into(), true));
    cx.simulate_keystrokes("m");
    assert_eq!(view.update(cx, |v, _| v.project().markers.len()), 1, "the editor has the keys again");
    let before = view.update(cx, |v, _| v.timeline.height);
    cx.simulate_keystrokes("alt-down");
    assert!(view.update(cx, |v, _| v.timeline.height) < before);
    // The title bar's close button leaves the keyboard in the box: the name is kept, and asked about.
    view.update_in(cx, |v, window, cx| {
        v.history.mark_saved();
        v.rename_track(track, window, cx);
        sharex_ui::text_undo::SetText::set_text(&v.renaming.as_ref().unwrap().state.clone(), "closing", window, cx);
        assert!(!v.may_close(window, cx));
        assert_eq!(v.project().track(track).unwrap().name, "closing");
    });
}

#[gpui::test]
fn markers_are_dragged_on_the_ruler(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    view.update(cx, |v, cx| v.seek(s(1.0), cx));
    cx.simulate_keystrokes("m");
    view.update(cx, |v, cx| v.seek(s(3.0), cx));
    draw(cx);
    let from = at(&view, 0, 1.03, -14.0, cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    assert!(matches!(view.update(cx, |v, _| v.timeline.drag.clone()), Some(Drag::Marker { .. })));
    let to = at(&view, 0, 2.03, -14.0, cx);
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    let marker = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.project().markers[0].time);
    assert!((marker(cx) - s(2.0)).seconds().abs() < 1e-3, "it is held where it was pressed: {:?}", marker(cx));
    assert_eq!(position(&view, cx), s(3.0));
    // A click on it moves the playhead there, and not the marker.
    draw(cx);
    let before = marker(cx);
    let flag = at(&view, 0, 2.1, -14.0, cx);
    cx.simulate_click(flag, Modifiers::none());
    assert_eq!((marker(cx), position(&view, cx)), (before, before));
}

#[gpui::test]
fn the_view_zooms_and_scrolls(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let zoom = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.timeline.view.zoom);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 2.0, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    cx.simulate_keystrokes("z");
    draw(cx);
    let (start, end, width) = view.update(cx, |v, _| (v.timeline.view.x(s(1.0)), v.timeline.view.x(s(2.0)), f32::from(v.timeline.bounds.get().size.width)));
    assert!((start - 20.0).abs() < 1.0 && (end - width + 20.0).abs() < 1.0, "{start} {end} {width}");
    cx.simulate_keystrokes("secondary-0");
    draw(cx);
    let whole = zoom(cx);
    assert!(view.update(cx, |v, _| v.timeline.view.x(s(4.0))) <= width);
    cx.simulate_keystrokes("secondary-=");
    assert!(zoom(cx) > whole);
    let over = at(&view, 0, 1.0, BODY, cx);
    cx.simulate_event(gpui::ScrollEvent { position: over, delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-240.0))), modifiers: Modifiers::none(), ..Default::default() });
    draw(cx);
    assert!(view.update(cx, |v, _| v.timeline.view.scroll) > 0.0);
}

#[gpui::test]
fn space_plays_the_selected_part(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 1.2, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    cx.simulate_keystrokes("space");
    assert!(view.update(cx, |v, _| v.player.is_playing()));
    let start = std::time::Instant::now();
    while view.update(cx, |v, _| v.player.is_playing()) {
        assert!(position(&view, cx) <= s(1.2) && start.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    assert_eq!(position(&view, cx), s(1.0));
    cx.simulate_keystrokes("l space");
    assert!(view.update(cx, |v, _| v.player.is_playing() && v.player.is_looping()));
    cx.simulate_keystrokes("space escape");
    assert!(!view.update(cx, |v, _| v.player.is_playing()));
}

#[gpui::test]
fn the_export_and_the_menus_open(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    cx.simulate_keystrokes("secondary-e");
    draw(cx);
    assert!(view.update(cx, |v, _| v.export.is_some()));
    // The editor's keys do nothing under it.
    cx.simulate_keystrokes("secondary-z s");
    assert_eq!(spans(&view, cx), [[(0.0, 4.0)]; 2]);
    cx.simulate_keystrokes("escape");
    assert!(view.update(cx, |v, _| v.export.is_none()));
    for (keys, menu) in [("alt-e", 1), ("alt-t", 3), ("alt-v", 4)] {
        cx.simulate_keystrokes(keys);
        draw(cx);
        assert_eq!(view.update(cx, |v, _| v.main_menu.open.as_ref().map(|(n, _)| *n)), Some(menu));
        cx.simulate_keystrokes("escape");
        draw(cx);
    }
    let place = at(&view, 0, 1.0, BODY, cx);
    cx.simulate_mouse_down(place, MouseButton::Right, Modifiers::none());
    draw(cx);
    assert!(view.update(cx, |v, _| v.lists.menu.is_some()));
}

#[gpui::test]
fn it_starts_with_a_way_to_begin(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    view.update(cx, |v, cx| {
        let tracks: Vec<Id> = v.project().tracks.iter().map(|t| t.id).collect();
        v.edit(cx, |p| tracks.iter().for_each(|&t| p.remove_track(t)));
    });
    draw(cx);
    // Nothing breaks without tracks.
    let middle = view.update(cx, |v, _| v.timeline.bounds.get().center());
    drag(cx, middle, middle + point(px(50.0), px(5.0)), Modifiers::none());
    cx.simulate_keystrokes("s delete secondary-v secondary-a space secondary-e m secondary-0 z");
    draw(cx);
    assert!(view.update(cx, |v, _| v.project().is_empty() && v.export.is_none()));
}

#[gpui::test]
fn a_recording_comes_onto_a_track_of_its_own(cx: &mut TestAppContext) {
    if sharex_ffmpeg_missing() {
        return;
    }
    let (view, _, cx) = editor(cx);
    let path = sharex_test_support::temp_dir("audio-window-record").join("Recording 1.flac");
    let recorder = sharex_audio_editor::recorder::Recorder::test_tone(path, 2);
    view.update(cx, |v, cx| {
        v.play_along = false;
        v.begin(recorder, s(1.0), cx);
    });
    let start = std::time::Instant::now();
    while view.update(cx, |v, _| v.recording.is_some()) {
        view.update(cx, |_, cx| cx.notify());
        draw(cx);
        assert!(start.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    draw(cx);
    let (tracks, name, start) = view.update(cx, |v, _| (v.project().tracks.len(), v.track_name(&v.project().tracks[2]), v.project().tracks[2].clips[0].start));
    assert_eq!((tracks, name.as_str(), start), (3, "Recording 1", s(1.0)));
    assert_eq!(position(&view, cx), s(1.0));
}

#[gpui::test]
fn what_plays_along_stays_in_time_with_a_recording(cx: &mut TestAppContext) {
    if sharex_ffmpeg_missing() {
        return;
    }
    let (view, _, cx) = editor(cx);
    let track = view.update(cx, |v, _| v.project().tracks[0].id);
    let path = sharex_test_support::temp_dir("audio-window-along").join("Recording 1.flac");
    let recorder = sharex_audio_editor::recorder::Recorder::test_tone(path, 20);
    view.update(cx, |v, cx| {
        v.toggle_loop(cx);
        // The others end while it goes on.
        v.begin(recorder, s(3.8), cx);
    });
    let start = std::time::Instant::now();
    let mut played = false;
    while view.update(cx, |v, _| v.recording.is_some()) {
        // Neither a part of the time nor a click starts them somewhere else.
        view.update(cx, |v, cx| {
            v.select(Selection::Range { from: s(1.0), to: s(2.0), tracks: vec![track] }, cx);
            v.seek(s(1.0), cx);
            v.toggle_loop(cx);
        });
        draw(cx);
        played |= view.update(cx, |v, _| v.player.is_playing());
        if played && view.update(cx, |v, _| v.recording.is_some()) {
            assert!(position(&view, cx) >= s(3.8), "{:?}", position(&view, cx));
        }
        assert!(start.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
    }
    assert!(played);
    assert!(view.update(cx, |v, _| v.player.is_looping() && !v.player.is_playing()));
    assert_eq!(position(&view, cx), s(3.8));
}

#[gpui::test]
fn an_effect_on_a_range_makes_it_a_clip(cx: &mut TestAppContext) {
    let (view, [a, _], cx) = editor(cx);
    let (from, to) = (at(&view, 0, 1.0, BODY, cx), at(&view, 0, 2.0, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    view.update(cx, |v, cx| v.add_effect(Kind::Echo, None, cx));
    draw(cx);
    let middle = view.update(cx, |v, _| {
        let clips = &v.project().tracks[0].clips;
        assert_eq!(clips.iter().map(|c| c.effects.len()).collect::<Vec<_>>(), [0, 1, 0]);
        assert_eq!(v.open_effect, Some(clips[1].effects[0].id), "its settings are shown");
        clips[1].id
    });
    assert_eq!(selected(&view, cx), Selection::Clips(vec![middle]));
    // It is one step to undo, with the cuts.
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(spans(&view, cx)[0], [(0.0, 4.0)]);
    // On a clip nothing is cut, and with nothing selected it goes on the track.
    view.update(cx, |v, cx| {
        v.select(Selection::Clips(vec![a]), cx);
        v.add_effect(Kind::Reverb, None, cx);
        v.select(Selection::None, cx);
        v.add_effect(Kind::Compressor, None, cx);
    });
    draw(cx);
    view.update(cx, |v, _| {
        let track = &v.project().tracks[0];
        assert_eq!((track.clips.len(), track.clips[0].effects.len(), track.effects[0].kind), (1, 1, Kind::Compressor));
    });
}

#[gpui::test]
fn the_equalizer_is_set_by_its_curve(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    view.update(cx, |v, cx| v.add_effect(Kind::Equalizer, None, cx));
    draw(cx);
    let bounds = view.update(cx, |v, _| v.curve.place());
    assert!(bounds.size.width > px(150.0), "{bounds:?}");
    let gain = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.project().tracks[0].effects[0].values[2]);
    let handle = point(bounds.left() + bounds.size.width * 0.25, bounds.top() + px(52.0));
    drag(cx, handle, handle - point(px(0.0), px(26.0)), Modifiers::none());
    assert_eq!(gain(cx), 7.0);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(gain(cx), 0.0, "a drag is one step");
    cx.simulate_keystrokes("secondary-y");
    draw(cx);
    cx.simulate_event(gpui::MouseDownEvent { button: MouseButton::Left, position: handle, modifiers: Modifiers::none(), click_count: 2, first_mouse: false });
    assert_eq!(gain(cx), 0.0);
}

#[gpui::test]
fn pauses_are_removed_and_noise_is_learned(cx: &mut TestAppContext) {
    let (view, [a, _], cx) = editor(cx);
    // A word of a second, two seconds of quiet, and another word.
    let sound = sharex_audio_editor::library::Sound::new(2);
    let part = |loud: f32, seconds: usize| (0..seconds * 48_000).flat_map(move |i| [(i as f32 * 0.1).sin() * loud; 2]);
    sound.push(&part(0.5, 1).chain(part(0.001, 2)).chain(part(0.5, 1)).collect::<Vec<_>>()).unwrap();
    sound.finish(Ok(()));
    view.update(cx, |v, cx| {
        v.library.insert(Path::new("a.wav"), 48_000, Arc::new(sound));
        v.select(Selection::Clips(vec![a]), cx);
    });
    cx.simulate_keystrokes("escape");
    let (from, to) = (at(&view, 0, 1.5, BODY, cx), at(&view, 0, 2.5, BODY, cx));
    drag(cx, from, to, Modifiers::none());
    let noise = view.update(cx, |v, _| v.selected_noise()).unwrap();
    assert_eq!((noise.from, noise.to), (s(1.5), s(2.5)));
    cx.simulate_keystrokes("escape");
    view.update(cx, |v, cx| {
        v.select(Selection::Clips(vec![a]), cx);
        v.remove_silences(cx);
    });
    let spans = spans(&view, cx);
    assert_eq!((spans[0].len(), spans[1].len()), (2, 1));
    let left: f64 = spans[0].iter().map(|s| s.1).sum();
    assert!((2.25..2.4).contains(&left), "{left}");
}

#[gpui::test]
fn a_clip_is_played_faster_and_backwards(cx: &mut TestAppContext) {
    let (view, [a, _], cx) = editor(cx);
    for speed in [1.5, 3.7, 2.0] {
        view.update(cx, |v, cx| v.speed_to(a, speed, cx));
    }
    view.update(cx, |v, cx| v.finish_edit(cx));
    assert_eq!(spans(&view, cx)[0], [(0.0, 2.0)]);
    view.update(cx, |v, cx| {
        v.select(Selection::Clips(vec![a]), cx);
        v.reverse(cx);
    });
    assert!(view.update(cx, |v, _| v.project().clip(a).unwrap().reversed));
    cx.simulate_keystrokes("secondary-z secondary-z");
    assert_eq!(spans(&view, cx)[0], [(0.0, 4.0)]);
}

#[gpui::test]
fn the_buttons_open_menus_that_stay(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    for button in ["ae-effects", "ae-record-what"] {
        let place = cx.debug_bounds(button).unwrap_or_else(|| panic!("{button} is not drawn"));
        cx.simulate_click(place.center(), Modifiers::none());
        draw(cx);
        assert!(view.update(cx, |v, _| v.lists.menu.is_some()), "{button}");
        view.update(cx, |v, cx| {
            v.lists.menu = None;
            cx.notify();
        });
        draw(cx);
    }
}

/// Whether FFmpeg's libraries are not there, as on macOS without them.
fn sharex_ffmpeg_missing() -> bool {
    probe(Path::new("no such file")).is_err_and(|e| describe_failure(Path::new("a"), &e).contains("FFmpeg"))
}

/// The places of everything are where they are drawn.
#[gpui::test]
fn the_tracks_fill_the_space_between(cx: &mut TestAppContext) {
    let (view, _, cx) = editor(cx);
    let bounds: Bounds<Pixels> = view.update(cx, |v, _| v.timeline.bounds.get());
    assert!(bounds.left() >= px(layout::HEAD_WIDTH) && bounds.size.width > px(800.0) && bounds.size.height > px(500.0), "{bounds:?}");
}

#[gpui::test]
fn every_control_has_a_name(cx: &mut TestAppContext) {
    let (view, [a, _], cx) = editor(cx);
    cx.simulate_accessibility_activation();
    for selection in [Selection::None, Selection::Clips(vec![a])] {
        view.update(cx, |v, cx| v.select(selection.clone(), cx));
        draw(cx);
        let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
        assert_eq!(sharex_test_support::unnamed_controls(&tree), [""; 0], "{selection:?}");
    }
}
