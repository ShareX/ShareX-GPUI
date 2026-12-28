//! The editor's window driven with the mouse, the keyboard and dropped files.

use crate::window::PhotoEditorWindow;
use gpui::{point, px, ExternalPaths, FileDropEvent, Modifiers, MouseButton, Pixels, Point, VisualTestContext, WindowHandle};
use std::path::PathBuf;

/// The editor open on a white 400 by 300 image.
fn editor(cx: &mut gpui::TestAppContext) -> (WindowHandle<PhotoEditorWindow>, VisualTestContext) {
    cx.update(|cx| {
        gpui::init(cx);
        sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
    });
    let image = image::RgbaImage::from_pixel(400, 300, image::Rgba([255; 4]));
    let opening = cx.update(|cx| crate::window::open(Default::default(), None, cx));
    cx.run_until_parked();
    let window = cx.foreground_executor().block_test(opening).expect("the window opens");
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    window.update(&mut cx, |v, window, cx| {
        window.activate_window();
        v.open_image(image, None, cx);
    }).unwrap();
    cx.run_until_parked();
    (window, cx)
}

/// Reads the editor.
fn read<R>(window: WindowHandle<PhotoEditorWindow>, cx: &mut VisualTestContext, f: impl FnOnce(&PhotoEditorWindow) -> R) -> R {
    window.update(cx, |v, _, _| f(v)).unwrap()
}

/// Where a document point is in the window.
fn at(window: WindowHandle<PhotoEditorWindow>, cx: &mut VisualTestContext, doc: (f64, f64)) -> Point<Pixels> {
    read(window, cx, |v| {
        let (left, top) = v.canvas_geometry();
        let (x, y) = v.docs[v.active.unwrap()].view.doc_to_screen_point(doc);
        point(px(left + x as f32), px(top + y as f32))
    })
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
}

#[gpui::test]
fn a_guide_is_dragged_out_of_a_ruler(cx: &mut gpui::TestAppContext) {
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    let (left, top) = read(window, cx, |v| v.canvas_geometry());
    let (on_top, on_left) = (point(px(left + 200.0), px(top - 9.0)), point(px(left - 9.0), px(top + 200.0)));
    let guides = |cx: &mut VisualTestContext| read(window, cx, |v| v.active_doc().unwrap().guides.iter().map(|g| (g.horizontal, g.position)).collect::<Vec<_>>());

    let to = at(window, cx, (120.0, 80.0));
    drag(cx, on_top, to);
    assert_eq!(guides(cx), [(true, 80.0)]);
    drag(cx, on_left, to);
    assert_eq!(guides(cx), [(true, 80.0), (false, 120.0)]);

    // Dropped back on the ruler it isn't added; neither is one dragged while the guides are locked.
    drag(cx, on_top, point(px(left + 100.0), px(top - 5.0)));
    window.update(cx, |v, _, _| v.settings.lock_guides = true).unwrap();
    drag(cx, on_top, to);
    assert_eq!(guides(cx).len(), 2);
    assert!(read(window, cx, |v| v.pending_guide.is_none() && !v.tools.pointer_down));
}

#[gpui::test]
fn a_percentage_typed_in_the_status_bar_zooms(cx: &mut gpui::TestAppContext) {
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    let zoom = |cx: &mut VisualTestContext| read(window, cx, |v| v.docs[0].view.zoom);
    let height = cx.update(|window, _| window.viewport_size().height);
    let box_at = point(px(20.0), height - px(11.0));

    cx.simulate_click(box_at, Modifiers::none());
    assert!(window.update(cx, |v, window, cx| v.zoom_box.typing(window, cx)).unwrap(), "a click puts the keyboard in the box");
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("250");
    assert_eq!(zoom(cx), 1.0, "nothing until Enter");
    cx.simulate_keystrokes("enter");
    assert_eq!(zoom(cx), 2.5);
    assert!(!window.update(cx, |v, window, cx| v.zoom_box.typing(window, cx)).unwrap(), "Enter gives the keyboard back");

    // What isn't a zoom leaves it.
    cx.simulate_click(box_at, Modifiers::none());
    cx.simulate_keystrokes("secondary-a");
    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter");
    assert_eq!(zoom(cx), 2.5);
}

fn drop_files(cx: &mut VisualTestContext, position: Point<Pixels>, files: &[PathBuf]) {
    cx.simulate_event(FileDropEvent::Entered { position, paths: ExternalPaths(files.iter().cloned().collect()) });
    cx.simulate_event(FileDropEvent::Pending { position });
    cx.simulate_event(FileDropEvent::Submit { position });
}

#[gpui::test]
fn dropped_images_are_placed_in_the_open_document_or_opened(cx: &mut gpui::TestAppContext) {
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    let folder = sharex_test_support::temp_dir("photo-editor-drop");
    let files: Vec<PathBuf> = ["one.png", "two.png", "notes.txt"].iter().map(|n| folder.join(n)).collect();
    for file in &files[..2] {
        image::RgbaImage::from_pixel(20, 10, image::Rgba([0, 0, 255, 255])).save(file).unwrap();
    }
    std::fs::write(&files[2], "notes").unwrap();
    let state = |cx: &mut VisualTestContext| read(window, cx, |v| v.docs.iter().map(|e| e.doc.all_layers().len()).collect::<Vec<_>>());

    let to = at(window, cx, (100.0, 100.0));
    drop_files(cx, to, &files);
    assert_eq!(state(cx), [3], "both images are layers; the text file is left out");

    // After a key press nothing is hovered, and the drop still arrives.
    cx.simulate_keystrokes("m");
    drop_files(cx, to, &files[..1]);
    assert_eq!(state(cx), [4]);

    // With no document open the first one opens, and the next is placed in it.
    window.update(cx, |v, window, cx| v.close_view(0, window, cx)).unwrap();
    cx.run_until_parked();
    drop_files(cx, to, &files);
    assert_eq!(state(cx), [2]);
}

#[gpui::test]
fn a_filter_that_crashes_as_it_is_applied_changes_nothing(cx: &mut gpui::TestAppContext) {
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    let steps = |cx: &mut VisualTestContext| read(window, cx, |v| v.docs[0].doc.history().entries().len());
    // The filter runs on a thread of its own: wait for its result.
    let settle = |cx: &mut VisualTestContext| {
        let started = std::time::Instant::now();
        while read(window, cx, |v| v.tools.busy) && started.elapsed().as_secs() < 30 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            cx.run_until_parked();
        }
        assert!(!read(window, cx, |v| v.tools.busy || v.preview_session.is_some()));
    };
    let apply = |cx: &mut VisualTestContext, filter: crate::preview_session::Filter| {
        window.update(cx, |v, window, cx| {
            let layer = v.docs[0].doc.active_layer.unwrap();
            assert!(v.begin_preview(layer, 0, window, cx));
            v.commit_preview(filter, "Filter".into(), window, cx);
        }).unwrap();
    };

    apply(cx, std::sync::Arc::new(|p: &tiny_skia::Pixmap| p.clone()));
    settle(cx);
    assert_eq!(steps(cx), 2);
    apply(cx, std::sync::Arc::new(|_: &tiny_skia::Pixmap| panic!("a filter's bug")));
    settle(cx);
    assert_eq!(steps(cx), 2, "no step for it");
    assert!(cx.update(|window, cx| crate::dialogs::blocks(window.window_handle(), cx)), "a message says so");
}

#[gpui::test]
fn a_preview_turned_off_while_it_runs_leaves_the_original_pixels(cx: &mut gpui::TestAppContext) {
    // The preview's own thread wakes the window's task.
    cx.executor().allow_parking();
    use sharex_photo_editor::layer::LayerContent;
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    let pixel = |cx: &mut VisualTestContext| {
        read(window, cx, |v| match &v.docs[0].doc.active().unwrap().content {
            LayerContent::Raster(raster) => raster.surface.pixmap().pixels()[0].red(),
            _ => panic!("a pixel layer"),
        })
    };
    let (started, on_start) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (started, wait) = (std::sync::Mutex::new(started), std::sync::Mutex::new(wait));
    let filter: crate::preview_session::Filter = std::sync::Arc::new(move |p: &tiny_skia::Pixmap| {
        let _ = started.lock().unwrap().send(());
        let _ = wait.lock().unwrap().recv();
        tiny_skia::Pixmap::new(p.width(), p.height()).unwrap()
    });
    window.update(cx, |v, window, cx| {
        let layer = v.docs[0].doc.active_layer.unwrap();
        assert!(v.begin_preview(layer, 0, window, cx));
        v.preview(filter.clone(), window, cx);
    }).unwrap();
    cx.executor().advance_clock(std::time::Duration::from_millis(200));
    cx.run_until_parked();
    on_start.recv_timeout(std::time::Duration::from_secs(30)).expect("the preview runs");
    window.update(cx, |v, window, cx| {
        v.preview_session.as_mut().unwrap().preview_enabled = false;
        v.preview(filter.clone(), window, cx);
    }).unwrap();
    go.send(()).unwrap();
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        cx.run_until_parked();
        assert_eq!(pixel(cx), 255);
    }
}

#[gpui::test]
fn a_command_applies_the_open_transform_first(cx: &mut gpui::TestAppContext) {
    use sharex_photo_editor::tools::{OptionValue, ToolId, TransformMode};
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    let state = |cx: &mut VisualTestContext| read(window, cx, |v| (v.active_tool(), v.docs[0].doc.history().entries().len(), v.docs[0].doc.all_layers().len()));
    let (before, _, _) = state(cx);
    window.update(cx, |v, window, cx| {
        let doc = &mut v.docs[0].doc;
        let layer = doc.active_layer.unwrap();
        // The Background can't be transformed.
        let layer = doc.find_layer_mut(layer).unwrap();
        (layer.is_background, layer.lock_position) = (false, false);
        v.begin_transform(TransformMode::Free, None, window, cx);
        v.with_tools(window, cx, |m, h| m.active().options(h));
        v.with_tools(window, cx, |m, h| m.set_option(h, "angle", OptionValue::Number(30.0)));
        v.execute("view.zoomIn", window, cx);
    }).unwrap();
    assert_eq!(state(cx), (ToolId::FreeTransform, 1, 1), "a view command leaves it open");
    window.update(cx, |v, window, cx| v.execute("layer.duplicate", window, cx)).unwrap();
    assert_eq!(state(cx), (before, 3, 2), "the transform, then the command");
}

#[gpui::test]
fn alt_let_go_under_a_dialog_gives_the_painting_tool_back(cx: &mut gpui::TestAppContext) {
    use sharex_photo_editor::tools::ToolId;
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    window.update(cx, |v, window, cx| v.select_tool(ToolId::Brush, window, cx)).unwrap();
    cx.simulate_modifiers_change(Modifiers::alt());
    assert_eq!(read(window, cx, |v| v.active_tool()), ToolId::Eyedropper);
    window.update(cx, |v, window, cx| v.show_message("open".into(), window, cx)).unwrap();
    cx.run_until_parked();
    window.update(cx, |_, window, cx| assert!(PhotoEditorWindow::dialog_open(window, cx))).unwrap();
    cx.simulate_modifiers_change(Modifiers::none());
    // The window draws again when it is active again.
    window.update(cx, |_, window, _| window.refresh()).unwrap();
    cx.run_until_parked();
    assert_eq!(read(window, cx, |v| v.active_tool()), ToolId::Brush);
}

#[gpui::test]
fn a_right_click_on_a_snapshot_deletes_it(cx: &mut gpui::TestAppContext) {
    let (window, mut cx) = editor(cx);
    let cx = &mut cx;
    window.update(cx, |v, _, cx| {
        let group = v.dock.layout.iter_mut().find(|g| g.panels.iter().any(|p| p == "history")).unwrap();
        (group.selected, group.collapsed) = (Some("history".into()), false);
        v.dock.changed();
        v.docs[0].doc.create_snapshot(None);
        cx.notify();
    }).unwrap();
    cx.run_until_parked();
    let names = |cx: &mut VisualTestContext| read(window, cx, |v| v.docs[0].doc.history().snapshots().iter().map(|s| s.name.clone()).collect::<Vec<_>>());
    let menu = |cx: &mut VisualTestContext| read(window, cx, |v| v.dock.menu.is_some());
    let before = names(cx);
    assert_eq!(before.len(), 2);
    let list = read(window, cx, |v| v.dock.history_scroll.bounds());
    let row = |n: f32| point(list.origin.x + px(80.0), list.origin.y + px(15.0 + 30.0 * n));
    let right_click = |cx: &mut VisualTestContext, at| {
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    };

    right_click(cx, row(1.0));
    assert!(menu(cx));
    cx.simulate_keystrokes("down down enter");
    assert!(!menu(cx));
    assert_eq!(names(cx), before[..1]);

    // A state has no menu.
    window.update(cx, |v, _, _| v.dock.history_scroll.scroll_to_bottom()).unwrap();
    cx.run_until_parked();
    let bottom = point(row(0.0).x, list.bottom() - px(5.0));
    right_click(cx, bottom);
    assert!(!menu(cx));
}

#[gpui::test]
fn every_control_has_a_name(cx: &mut gpui::TestAppContext) {
    let (window, mut cx) = editor(cx);
    cx.simulate_resize(gpui::size(px(1600.0), px(1000.0)));
    cx.simulate_accessibility_activation();
    let tools: Vec<_> = sharex_photo_editor::tools::default_layout().into_iter().flat_map(|(_, tools)| tools).collect();
    assert!(tools.len() > 40);
    let mut unnamed = std::collections::BTreeMap::new();
    for tool in tools {
        window.update(&mut cx, |v, window, cx| v.select_tool(tool, window, cx)).unwrap();
        cx.run_until_parked();
        let tree = cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.debug_a11y_tree_json().unwrap()
        });
        for control in sharex_test_support::unnamed_controls(&tree) {
            unnamed.entry(control).or_insert(tool);
        }
    }
    assert!(unnamed.is_empty(), "each with the first tool that shows it: {unnamed:#?}");
}

/// What acts as the mouse button goes down can be pressed by a screen reader too.
#[gpui::test]
fn a_screen_reader_can_press_tabs_and_the_eye(cx: &mut gpui::TestAppContext) {
    let (_, mut cx) = editor(cx);
    cx.simulate_resize(gpui::size(px(1600.0), px(1000.0)));
    cx.simulate_accessibility_activation();
    let tree = cx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.debug_a11y_tree_json().unwrap()
    });
    let tree: serde_json::Value = serde_json::from_str(&tree).unwrap();
    for part in ["pe-tab\"", "pe-dock-tab", "pe-layer-eye", "pe-color-fg", "pe-history-source"] {
        let node = tree["nodes"].as_object().unwrap().values().find(|n| n["element_id"].as_str().is_some_and(|id| id.contains(part))).unwrap_or_else(|| panic!("no {part}"));
        assert!(node["aria"]["on_action"].as_array().unwrap().iter().any(|a| a == "Click"), "{node:#}");
    }
}
