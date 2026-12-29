//! Opens the history windows on GPUI's test platform with a filled history, draws them at several sizes and goes
//! through them with the keyboard, to catch a window that panics.

use crate::{open_history_window, open_image_history_window, open_stats_window, HistoryServices, HistoryView};
use gpui::{point, px, size, App, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use sharex_history::{now, History, HistoryItem};
use std::path::PathBuf;

/// A history of 60 items: pictures that are there and that are gone, links, texts and items with hardly anything in them.
fn history() -> (PathBuf, usize) {
    let dir = sharex_test_support::temp_path("history-window-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let picture = dir.join("picture.png");
    image::RgbaImage::from_fn(300, 200, |x, y| image::Rgba([x as u8, y as u8, 80, 255])).save(&picture).unwrap();
    let mut items: Vec<HistoryItem> = (0..60)
        .map(|n| {
            let kind = ["Image", "Text", "File", "URL", ""][n % 5];
            let mut item = HistoryItem {
                file_name: ["picture.png", "ملف.txt", "a very long file name that does not fit its column at all.zip", ""][n % 4].into(),
                file_path: if n % 3 == 0 { picture.to_string_lossy().into_owned() } else { dir.join("gone.png").to_string_lossy().into_owned() },
                date_time: (n % 7 != 0).then(|| now() - chrono::Duration::hours(n as i64 * 31)),
                kind: kind.into(),
                host: if n % 2 == 0 { "Imgur".into() } else { String::new() },
                url: if n % 4 == 1 { "https://example.com/a.txt".into() } else { String::new() },
                ..HistoryItem::default()
            };
            item.set_favorite(n % 6 == 0);
            if n % 5 == 0 {
                item.set_tag("tag");
                item.tags.insert("WindowTitle".into(), Some("Title".into()));
                item.tags.insert("ProcessName".into(), Some("app".into()));
            }
            item
        })
        .collect();
    let db = dir.join("History.db");
    History::open(&db).unwrap().append(&mut items).unwrap();
    // Every path is a picture's, so the image history shows them all too.
    (db, items.len())
}

fn check(show: impl FnOnce(PathBuf, &mut App), (db, items): (PathBuf, usize), cx: &mut TestAppContext) {
    // The history and the pictures are read on threads of their own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui::init(cx);
        sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        show(db, cx);
    });
    cx.run_until_parked();
    let windows = cx.windows();
    assert_eq!(windows.len(), 1);
    let mut window = VisualTestContext::from_window(windows[0], cx);
    // As with a screen reader running.
    window.simulate_accessibility_activation();
    let settle = |window: &mut VisualTestContext| {
        for _ in 0..20 {
            window.run_until_parked();
            window.update(|window, cx| window.draw(cx).clear(cx));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    for (w, h) in [(1300.0, 700.0), (200.0, 120.0), (2600.0, 1500.0)] {
        window.simulate_resize(size(px(w), px(h)));
        settle(&mut window);
        if let Some(history) = windows[0].downcast::<HistoryView>() {
            // The history is read in real time, which takes a busy computer longer than the window takes to settle.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !history.update(&mut window, |v, _, _| v.loaded && v.filtered.len() == items).unwrap() && std::time::Instant::now() < deadline {
                settle(&mut window);
            }
            history.update(&mut window, |v, _, _| assert!(v.loaded && v.filtered.len() == items, "{} of {items} items", v.filtered.len())).unwrap();
        }
        for (x, y) in (0..12).flat_map(|x| (0..8).map(move |y| (x, y))) {
            let at = point(px(w * (x as f32 + 0.5) / 12.0), px(h * (y as f32 + 0.5) / 8.0));
            window.simulate_mouse_move(at, None, Modifiers::none());
            let delta = ScrollDelta::Lines(point(0.0, if x % 2 == 0 { -3.0 } else { 3.0 }));
            window.simulate_event(ScrollEvent { position: at, delta, ..Default::default() });
        }
        let tree = window.update(|window, _| window.debug_a11y_tree_json().unwrap());
        assert_eq!(sharex_test_support::unnamed_controls(&tree), [""; 0], "{w} by {h}");
        // The menu opens in the window, at the item with the keyboard, also when that isn't in view.
        for keys in ["home", "end"] {
            if let Some(history) = windows[0].downcast::<HistoryView>() {
                history.update(&mut window, |v, window, cx| window.focus(&v.list_focus, cx)).unwrap();
            }
            window.simulate_keystrokes(keys);
            window.simulate_keystrokes("shift-f10");
            settle(&mut window);
            if let Some(history) = windows[0].downcast::<HistoryView>() {
                let at = history.update(&mut window, |v, _, _| v.menu.as_ref().map(|(at, _)| *at)).unwrap();
                assert_eq!(at.is_some(), items > 0, "{keys}");
                assert!(at.is_none_or(|at| at.x >= px(0.0) && at.x <= px(w) && at.y > px(0.0) && at.y <= px(h.max(200.0))), "{at:?} in {w} by {h}");
                if at.is_none() {
                    continue;
                }
                window.simulate_keystrokes("escape");
                settle(&mut window);
                assert!(history.update(&mut window, |v, _, _| v.menu.is_none()).unwrap());
            }
        }
        // The keys that move and select; the others open, copy or delete.
        for keys in ["down down shift-down", "end", "pageup", "home up", "right left", "secondary-a", "tab tab tab tab", "shift-tab"] {
            window.simulate_keystrokes(keys);
            settle(&mut window);
        }
    }
    window.simulate_close();
    window.simulate_keystrokes("escape");
    if let Some(open) = cx.windows().first() {
        open.update(cx, |_, window, _| window.remove_window()).unwrap();
    }
    cx.run_until_parked();
}

fn empty() -> (PathBuf, usize) {
    let dir = sharex_test_support::temp_path("history-window-tests-empty");
    std::fs::create_dir_all(&dir).unwrap();
    (dir.join("History.db"), 0)
}

macro_rules! windows {
    ($($name:ident: $db:expr, $show:expr;)*) => {
        $(#[gpui::test]
        fn $name(cx: &mut TestAppContext) {
            check($show, $db, cx);
        })*
    };
}

windows! {
    the_history_is_drawn: history(), |db, cx| open_history_window(db, Default::default(), HistoryServices::default(), |_, _| {}, cx).detach();
    the_image_history_is_drawn: history(), |db, cx| open_image_history_window(db, Default::default(), HistoryServices::default(), |_, _| {}, cx).detach();
    the_stats_are_drawn: history(), |db, cx| open_stats_window(db, None, cx);
    an_empty_history_is_drawn: empty(), |db, cx| open_history_window(db, Default::default(), HistoryServices::default(), |_, _| {}, cx).detach();
    an_empty_image_history_is_drawn: empty(), |db, cx| open_image_history_window(db, Default::default(), HistoryServices::default(), |_, _| {}, cx).detach();
    empty_stats_are_drawn: empty(), |db, cx| open_stats_window(db, None, cx);
}

/// ShareX saves its settings before its windows go.
#[gpui::test]
fn an_open_history_hands_its_settings_over(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
    let kept = saved.clone();
    let (db, _) = empty();
    cx.update(|cx| {
        gpui::init(cx);
        sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        open_history_window(db, Default::default(), HistoryServices::default(), move |s, _| *kept.borrow_mut() = Some(s), cx).detach();
    });
    cx.run_until_parked();
    saved.borrow_mut().take();
    cx.update(crate::save_open_settings);
    let settings = saved.borrow_mut().take().expect("the settings are handed over");
    assert!(settings.window_state.size.width > 0);
}
