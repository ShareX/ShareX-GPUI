//! The annotation canvas input and overlays (`AnnotationCanvas`, `EditorInputController`), shared by the Image Editor
//! and Region Capture so shapes behave and look the same in both: the handle hit test and press, double click
//! editing, the hover outline, the cursor, the selection handles and the Clone / Cut out drag rectangle. Each view
//! only maps between its window pixels and image pixels.

use gpui::{point, px, size, BorderStyle, Bounds, Corners, CursorStyle, Edges, Pixels, Point, Window};
use sharex_annotate::{Annotation, Editor, EditorTool, Handle, Kind, Modifiers, PressResult, Rect, Rgba8};
use crate::surface::{self, PixelRect};
use crate::toolbar::ToolbarHost;
use sharex_render::{Renderer, View};
use std::sync::Arc;
use gpui::Context;
use sharex_l10n::{image_editor as s, tr};
use sharex_ui::hsla;
pub use uuid::Uuid;

/// The drawn size of a selection handle, in window pixels.
pub const HANDLE_SIZE: f32 = 15.0;

/// The handle under the window point `p`, topmost first; `to_window` maps image pixels to window pixels.
pub fn handle_at(editor: &Editor, p: Point<Pixels>, to_window: impl Fn(sharex_annotate::Point) -> Point<Pixels>) -> Option<Handle> {
    editor.handles().into_iter().rev().find_map(|(h, ip)| {
        let wp = to_window(ip);
        let d = ((f32::from(wp.x - p.x)).powi(2) + (f32::from(wp.y - p.y)).powi(2)).sqrt();
        (d <= HANDLE_SIZE / 2.0 + 2.0).then_some(h)
    })
}

/// A left press at window point `window_pos` (image point `p`): a handle of the selected annotation resizes, rotates
/// or bends it, else the editor draws, selects or moves. `None` when a handle was pressed.
pub fn press(editor: &mut Editor, window_pos: Point<Pixels>, p: sharex_annotate::Point, mods: Modifiers, to_window: impl Fn(sharex_annotate::Point) -> Point<Pixels>) -> Option<PressResult> {
    match handle_at(editor, window_pos, to_window) {
        Some(h) => {
            editor.press_handle(h, p);
            None
        }
        None => Some(editor.press(p, mods)),
    }
}

/// What a double click on an annotation does (`TryHandleDoubleClickEdit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleClick {
    /// Edit the text of a text annotation or speech balloon.
    EditText(Uuid),
    /// Pick another emoji for an emoji annotation.
    PickEmoji(Uuid),
    /// Pick another image file for an image annotation (not the captured cursor).
    ReplaceImage(Uuid),
}

/// The double click action for the annotation under image point `p`.
pub fn double_click_target(editor: &Editor, p: sharex_annotate::Point) -> Option<DoubleClick> {
    let id = editor.hit_test(p, None)?;
    let a = editor.document.find(id)?;
    match &a.kind {
        Kind::Text { .. } | Kind::SpeechBalloon { .. } => Some(DoubleClick::EditText(id)),
        Kind::Emoji { .. } => Some(DoubleClick::PickEmoji(id)),
        Kind::Image { .. } if a.tool != EditorTool::Cursor => Some(DoubleClick::ReplaceImage(id)),
        _ => None,
    }
}

/// Selects the annotation `id` a double click picked another emoji or image for, ending any interaction first.
pub fn select_for_double_click<H: ToolbarHost>(host: &mut H, id: Uuid, window: &mut Window, cx: &mut Context<H>) {
    host.editor_mut().cancel_interaction();
    let changes = host.editor_mut().select(Some(id));
    host.apply(changes, window, cx);
}

/// GPUI's modifier keys as the editor's, with Command counting as Control.
pub fn modifiers(m: &gpui::Modifiers) -> Modifiers {
    Modifiers { shift: m.shift, control: m.control || m.platform, alt: m.alt }
}

/// A box around `r` turned by `rotation` around its center: `r` itself unturned, else the square that holds it at any
/// angle.
pub(crate) fn turned_bounds(r: Rect, rotation: f32) -> Rect {
    if rotation == 0.0 {
        return r;
    }
    let (c, d) = (r.center(), (r.width().powi(2) + r.height().powi(2)).sqrt() / 2.0);
    Rect::new(c.x - d, c.y - d, c.x + d, c.y + d)
}

/// The image area the annotations can paint: each shape with its step or balloon tail, room for strokes and
/// shadows, and the circle around a rotated shape. A spotlight darkens the whole image outside it, so with one the
/// area is the whole image.
pub fn layer_area(editor: &Editor, annotations: &[&Annotation]) -> Option<Rect> {
    let image_rect = editor.document.image_rect();
    annotations
        .iter()
        .map(|a| {
            if matches!(a.kind, Kind::Spotlight { .. }) {
                return image_rect;
            }
            let b = editor.bounds_of(a);
            let stroke = match &a.kind {
                // The head reaches out from the end by half its width, and its miters past that.
                Kind::Arrow { style, .. } => a.stroke_width * (style.head_width_multiplier() * 1.06 + 1.5),
                // The tip of a long tail is a narrow corner: its miter reaches out by up to half the miter limit of 10.
                Kind::SpeechBalloon { tail_enabled: true, .. } => a.stroke_width * 5.0,
                _ => a.stroke_width * 3.0,
            };
            let pad = stroke + a.shadow.map_or(0.0, |s| s.blur_radius * 3.0 + s.offset_x.abs().max(s.offset_y.abs())) + 4.0;
            let mut r = turned_bounds(b.inflate(pad, pad), a.rotation);
            // Tails reach outside the shape.
            let tail = match &a.kind {
                Kind::Step { tail: Some(t), tail_enabled: true, .. } => Some(*t),
                Kind::SpeechBalloon { tail_enabled: true, .. } => Some(a.balloon_world_tail()),
                _ => None,
            };
            if let Some(t) = tail {
                r = r.union(&Rect::from_points(t, t).inflate(pad, pad));
            }
            r
        })
        .reduce(|a, b| a.union(&b))
}

/// The whole-pixel target rectangle `[left, top, right, bottom]` that `annotations` can paint through `view`
/// ([`layer_area`]), before it is cut to the target.
pub fn layer_device_area(editor: &Editor, annotations: &[&Annotation], view: View) -> Option<[f32; 4]> {
    let area = layer_area(editor, annotations)?;
    let t = view.transform;
    Some([(area.left * t.sx + t.tx).floor(), (area.top * t.sy + t.ty).floor(), (area.right * t.sx + t.tx).ceil(), (area.bottom * t.sy + t.ty).ceil()])
}

/// Draws `annotations` (in order) for a `width` x `height` device pixel target, where `view` maps image pixels to
/// target pixels, and returns the part with something drawn as an image, with its rectangle in target pixels. Only
/// the part of the target the annotations can paint (`layer_area`) is drawn, and only what was drawn is uploaded. A
/// text being typed is drawn as it will be, with its caret over it ([`crate::text_box`]).
pub fn render_annotations(renderer: &mut Renderer, editor: &Editor, annotations: &[&Annotation], width: u32, height: u32, view: View) -> Option<(Arc<gpui::RenderImage>, PixelRect)> {
    render_annotations_in(renderer, editor, annotations, width, height, view, layer_device_area(editor, annotations, view)?)
}

/// [`render_annotations`] for only the whole-pixel target rectangle `[left, top, right, bottom]` of `area`.
pub fn render_annotations_in(renderer: &mut Renderer, editor: &Editor, annotations: &[&Annotation], width: u32, height: u32, view: View, area: [f32; 4]) -> Option<(Arc<gpui::RenderImage>, PixelRect)> {
    let [x0, y0, x1, y1] = area;
    let (x0, y0, x1, y1) = (x0.max(0.0), y0.max(0.0), x1.min(width as f32), y1.min(height as f32));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let t = view.transform;
    let mut pixmap = tiny_skia::Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)?;
    let view = View { transform: t.post_translate(-x0, -y0), scale: view.scale };
    renderer.draw(&mut pixmap, &editor.document, annotations.iter().copied(), view, &|a| editor.step_radius(a));
    let r = surface::content_rect(&pixmap)?;
    Some((surface::pixmap_region_image(&pixmap, r), PixelRect { x: r.x + x0 as u32, y: r.y + y0 as u32, ..r }))
}

/// Asks for an image file (`PickImageBitmapAsync`) and hands the loaded image and its path to `picked`. Nothing happens
/// when the dialog is cancelled; a file that cannot be read goes to [`ToolbarHost::image_unreadable`].
pub fn pick_image_file<H: ToolbarHost>(
    window: &mut Window,
    cx: &mut Context<H>,
    picked: impl FnOnce(&mut H, image::RgbaImage, String, &mut Window, &mut Context<H>) + 'static,
) {
    let receiver = pick_image(tr(s::EditorView_SelectImage), cx);
    cx.spawn_in(window, async move |this, cx| {
        let Some(path) = receiver.await else { return };
        // Decoded off the UI thread.
        let decoded = {
            let path = path.clone();
            sharex_ui::large_stack::spawn_fallible("editor-insert-image", move || sharex_imaging::load_image(&path)).await
        };
        match decoded {
            Ok(image) => {
                let _ = this.update_in(cx, |host, window, cx| picked(host, image, path.to_string_lossy().into_owned(), window, cx));
            }
            Err(e) => {
                log::warn!("cannot open {}: {e:#}", path.display());
                let _ = this.update(cx, |host, cx| host.image_unreadable(&path, cx));
            }
        }
    })
    .detach();
}

/// The system's file picker for one image (`FilePickerFileTypes.ImageAll`), titled `title`.
pub(crate) fn pick_image(title: &'static str, cx: &gpui::App) -> impl Future<Output = Option<std::path::PathBuf>> + use<> {
    use sharex_ui::open_dialog::{image_all_types, prompt_for_path, OpenOptions};
    prompt_for_path(OpenOptions::file().file_types(image_all_types()).title(title), cx)
}

/// Picks an image file for the image annotation `id` and puts it in place of its image
/// (`ShowImagePickerForReplacement`).
pub fn replace_image_from_file<H: ToolbarHost>(id: Uuid, window: &mut Window, cx: &mut Context<H>) {
    pick_image_file(window, cx, move |host: &mut H, image, path, window, cx| {
        let changes = host.editor_mut().replace_annotation_image(id, image, Some(path));
        host.apply(changes, window, cx);
    });
}

/// Whether an annotation is being moved, resized or rotated, or the pending crop dragged: the closed hand cursor
/// (`BeginInteractionCursorCapture(ClosedHand)`). Drawing a shape or a Crop, Clone or Cut out rectangle keeps the
/// tool's crosshair.
pub fn dragging_shape(editor: &Editor) -> bool {
    editor.is_dragging_crop() || (editor.interacting_id().is_some() && editor.drawing_id().is_none())
}

/// The canvas cursor for the active tool (`GetDefaultCanvasCursor`): an arrow for Select, else ShareX's crosshair.
pub fn tool_cursor(tool: EditorTool) -> CursorStyle {
    if tool == EditorTool::Select {
        CursorStyle::Arrow
    } else {
        CursorStyle::Crosshair
    }
}

/// The canvas cursor, shared by the Image editor and Region capture: the closed hand while dragging, the tool's cursor
/// while drawing, the open hand over a selection handle (`GetSelectionHandleCursor`), the arrow over a shape the
/// pointer would pick up (`ApplyHoveredShapeCursor`), else the tool's cursor.
pub fn canvas_cursor(editor: &Editor, over_handle: bool, over_shape: bool) -> CursorStyle {
    if dragging_shape(editor) {
        CursorStyle::ClosedHand
    } else if editor.is_interacting() {
        tool_cursor(editor.tool)
    } else if over_handle {
        CursorStyle::OpenHand
    } else if over_shape {
        CursorStyle::Arrow
    } else {
        tool_cursor(editor.tool)
    }
}

/// A selection handle centred on window point `c`: a white 15px circle with a soft shadow (`SelectionResizeNode`:
/// `BoxShadow` blur 8, #64000000), converted as Avalonia blurs it by `sharex_ui::shadow` (#1751); blur 8 passed as it
/// is blurred about three times as wide, and on the tip of a Line arrow it read as a filled head in the arrow's shadow
/// (#1590).
pub fn paint_handle(c: Point<Pixels>, window: &mut Window) {
    let b = Bounds::new(point(c.x - px(HANDLE_SIZE / 2.0), c.y - px(HANDLE_SIZE / 2.0)), size(px(HANDLE_SIZE), px(HANDLE_SIZE)));
    let radius = Corners::all(px(HANDLE_SIZE / 2.0));
    let shadow = sharex_ui::shadow::from_avalonia(window.scale_factor(), 0.0, 0.0, 8.0, 0.0, Rgba8::argb(0x64000000));
    window.paint_drop_shadows(b, radius, &[shadow]);
    window.paint_quad(gpui::quad(b, radius, hsla(Rgba8::WHITE), Edges::default(), gpui::transparent_black(), BorderStyle::Solid));
}

/// The index of the annotation that gets the hover outline at image point `p`: the shape of the active tool under
/// the pointer (any shape with the Select tool); none for Crop, Cut out and Freehand, or while drawing or dragging.
pub fn hovered_index(editor: &Editor, p: sharex_annotate::Point) -> Option<usize> {
    let tool = editor.tool;
    if matches!(tool, EditorTool::Crop | EditorTool::CutOut | EditorTool::Freehand) || editor.is_interacting() {
        return None;
    }
    let id = editor.hit_test(p, (tool != EditorTool::Select).then_some(tool))?;
    editor.document.annotations.iter().position(|a| a.id == id)
}

/// The rectangle being dragged for the Clone or Cut out tool, in window pixels: Clone is #280078D7 with a dashed
/// DodgerBlue border, Cut out #96000000 with a dashed white border (`EditorInputController`). `border` is the border
/// width in window pixels.
pub fn paint_tool_region(tool: EditorTool, bounds: Bounds<Pixels>, border: f32, window: &mut Window) {
    let (bg, edge) = match tool {
        EditorTool::Clone => (Rgba8::argb(0x280078D7), Rgba8::rgb(0x1E90FF)),
        _ => (Rgba8::argb(0x96000000), Rgba8::WHITE),
    };
    window.paint_quad(gpui::quad(bounds, Corners::default(), hsla(bg), Edges::all(px(border)), hsla(edge), BorderStyle::Dashed));
}

/// The hover outline's shape, in window pixels.
pub enum HoverOutline {
    Polyline(Vec<Point<Pixels>>),
    Polygon(Vec<Point<Pixels>>),
    /// An ellipse filling the bounds, turned by the degrees around its centre.
    Ellipse(Bounds<Pixels>, f32),
}

impl HoverOutline {
    /// The outline of annotation `index` in window pixels: along the path of lines, arrows and freehand shapes, an
    /// ellipse for ellipses, round effects and steps without a tail, else the bounds, turned with the annotation and 2px
    /// out. `zoom` is window pixels per image pixel.
    pub fn of(editor: &Editor, index: usize, zoom: f32, to: impl Fn(sharex_annotate::Point) -> Point<Pixels>) -> Option<Self> {
        let a = editor.document.annotations.get(index)?;
        match &a.kind {
            Kind::Line { .. } | Kind::Arrow { .. } => return Some(HoverOutline::Polyline(a.segment_points().into_iter().map(&to).collect())),
            Kind::Freehand { points, .. } => return Some(HoverOutline::Polyline(points.iter().copied().map(&to).collect())),
            _ => {}
        }
        let b = editor.bounds_of(a);
        if b.width() <= 0.0 || b.height() <= 0.0 {
            return None;
        }
        let r = b.inflate(2.0 / zoom, 2.0 / zoom);
        let ellipse = match &a.kind {
            Kind::Ellipse { .. } => true,
            Kind::Magnify { ellipse, .. } | Kind::Spotlight { ellipse, .. } => *ellipse,
            Kind::Step { tail, tail_enabled, .. } => !(*tail_enabled && tail.is_some()),
            _ => false,
        };
        if ellipse {
            return Some(HoverOutline::Ellipse(Bounds::from_corners(to(r.top_left()), to(r.bottom_right())), a.rotation));
        }
        let c = r.center();
        let corners = [r.top_left(), sharex_annotate::Point::new(r.right, r.top), r.bottom_right(), sharex_annotate::Point::new(r.left, r.bottom)];
        Some(HoverOutline::Polygon(corners.into_iter().map(|p| to(p.rotate_around(c, a.rotation))).collect()))
    }

    /// A 1px line in 3px black and white dashes (a white line under black 3/3 dashes).
    pub fn paint(&self, window: &mut Window) {
        let build = |mut pb: gpui::PathBuilder| {
            match self {
                HoverOutline::Polyline(points) => pb.add_polygon(points, false),
                HoverOutline::Polygon(points) => pb.add_polygon(points, true),
                HoverOutline::Ellipse(b, degrees) => add_turned_ellipse(&mut pb, *b, *degrees),
            }
            pb.build().ok()
        };
        if let Some(path) = build(gpui::PathBuilder::stroke(px(1.0))) {
            window.paint_path(path, hsla(Rgba8::WHITE));
        }
        if let Some(path) = build(gpui::PathBuilder::stroke(px(1.0)).dash_array(&[px(3.0), px(3.0)])) {
            window.paint_path(path, hsla(Rgba8::BLACK));
        }
    }
}

/// Adds the ellipse that fills `b` to a path.
pub fn add_ellipse(pb: &mut gpui::PathBuilder, b: Bounds<Pixels>) {
    add_turned_ellipse(pb, b, 0.0);
}

/// Adds the ellipse that fills `b`, turned clockwise by `degrees` around its centre, to a path.
fn add_turned_ellipse(pb: &mut gpui::PathBuilder, b: Bounds<Pixels>, degrees: f32) {
    let radii = point(b.size.width / 2.0, b.size.height / 2.0);
    let [left, right] = ellipse_ends(b, degrees);
    pb.move_to(left);
    pb.arc_to(radii, px(degrees), false, true, right);
    pb.arc_to(radii, px(degrees), false, true, left);
    pb.close();
}

/// The two ends of the horizontal axis of the ellipse that fills `b`, turned clockwise by `degrees` around its centre.
fn ellipse_ends(b: Bounds<Pixels>, degrees: f32) -> [Point<Pixels>; 2] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (c, rx) = (b.center(), b.size.width / 2.0);
    [point(c.x - rx * cos, c.y - rx * sin), point(c.x + rx * cos, c.y + rx * sin)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_annotate::{EditorOptions, Modifiers, Point as P};

    fn render_layer(renderer: &mut Renderer, e: &Editor, width: u32, height: u32, view: View) -> Option<(Arc<gpui::RenderImage>, PixelRect)> {
        render_annotations(renderer, e, &e.document.annotations.iter().collect::<Vec<_>>(), width, height, view)
    }

    fn area_of(e: &Editor) -> Option<Rect> {
        layer_area(e, &e.document.annotations.iter().collect::<Vec<_>>())
    }

    #[test]
    fn a_thick_arrow_is_drawn_whole() {
        for style in [sharex_annotate::ArrowStyle::Modern, sharex_annotate::ArrowStyle::Basic] {
            let mut e = Editor::new(image::RgbaImage::new(400, 300), EditorOptions { arrow_style: style, arrow_rounded_corners: false, ..Default::default() });
            e.options.set_thickness_for(EditorTool::Arrow, 20);
            e.set_tool(EditorTool::Arrow);
            e.press(P::new(80.0, 150.0), Modifiers::default());
            e.drag(P::new(320.0, 150.0), Modifiers::default());
            e.release(P::new(320.0, 150.0), Modifiers::default());
            let mut r = Renderer::new();
            let whole = render_annotations_in(&mut r, &e, &e.document.annotations.iter().collect::<Vec<_>>(), 400, 300, View::identity(), [0.0, 0.0, 400.0, 300.0]).unwrap();
            let layer = render_layer(&mut r, &e, 400, 300, View::identity()).unwrap();
            assert_eq!(layer.1, whole.1, "{style:?}");
        }
    }

    #[test]
    fn a_thick_balloon_tail_is_drawn_whole() {
        // Tails from about as long as the body to several times as long: narrower and narrower tips.
        for tip in [260.0, 330.0, 400.0, 470.0] {
            let mut e = Editor::new(image::RgbaImage::new(400, 700), EditorOptions::default());
            let style = e.options.text_style_for(EditorTool::SpeechBalloon);
            let kind = Kind::SpeechBalloon { text: String::new(), style, corner_radius: 0.0, tail: Some(P::new(200.0, tip)), tail_placed: true, tail_enabled: true };
            let mut a = Annotation::new(EditorTool::SpeechBalloon, kind, P::new(100.0, 40.0));
            a.end = P::new(300.0, 140.0);
            a.stroke_width = 20.0;
            a.stroke_color = Rgba8::rgb(0xFF0000);
            a.shadow = None;
            e.document.annotations.push(a);
            let mut r = Renderer::new();
            let whole = render_annotations_in(&mut r, &e, &e.document.annotations.iter().collect::<Vec<_>>(), 400, 700, View::identity(), [0.0, 0.0, 400.0, 700.0]).unwrap();
            let layer = render_layer(&mut r, &e, 400, 700, View::identity()).unwrap();
            assert_eq!(layer.1, whole.1, "tail to {tip}");
        }
    }

    fn editor_with_rectangle() -> Editor {
        let mut e = Editor::new(image::RgbaImage::new(200, 100), EditorOptions::default());
        e.set_tool(EditorTool::Rectangle);
        e.press(P::new(10.0, 10.0), Modifiers::default());
        e.drag(P::new(110.0, 90.0), Modifiers::default());
        e.release(P::new(110.0, 90.0), Modifiers::default());
        e
    }

    /// A window at scale 2 over the image: window pixels are half the image pixels.
    fn to_window(p: P) -> Point<Pixels> {
        point(px(p.x / 2.0), px(p.y / 2.0))
    }

    #[test]
    fn handle_at_finds_the_selected_shapes_handle_in_window_pixels() {
        let e = editor_with_rectangle();
        assert_eq!(handle_at(&e, point(px(5.0), px(5.0)), to_window), Some(Handle::TopLeft));
        assert_eq!(handle_at(&e, point(px(55.0), px(45.0)), to_window), Some(Handle::BottomRight));
        assert_eq!(handle_at(&e, point(px(30.0), px(25.0)), to_window), None);
    }

    #[test]
    fn canvas_cursor_follows_the_avalonia_editor() {
        let mut e = editor_with_rectangle();
        // At rest: the tool's crosshair, the open hand over a handle, the arrow over a shape it would pick up.
        assert_eq!(canvas_cursor(&e, false, false), CursorStyle::Crosshair);
        assert_eq!(canvas_cursor(&e, true, false), CursorStyle::OpenHand);
        assert_eq!(canvas_cursor(&e, true, true), CursorStyle::OpenHand);
        assert_eq!(canvas_cursor(&e, false, true), CursorStyle::Arrow);
        // Resizing by a handle: the closed hand.
        press(&mut e, point(px(55.0), px(45.0)), P::new(110.0, 90.0), Modifiers::default(), to_window);
        assert_eq!(canvas_cursor(&e, true, false), CursorStyle::ClosedHand);
        e.release(P::new(110.0, 90.0), Modifiers::default());
        // Drawing keeps the crosshair, even where a handle was.
        e.press(P::new(150.0, 10.0), Modifiers::default());
        e.drag(P::new(190.0, 40.0), Modifiers::default());
        assert!(e.drawing_id().is_some());
        assert_eq!(canvas_cursor(&e, true, false), CursorStyle::Crosshair);
        e.release(P::new(190.0, 40.0), Modifiers::default());
        // The Select tool shows the arrow.
        e.set_tool(EditorTool::Select);
        assert_eq!(canvas_cursor(&e, false, false), CursorStyle::Arrow);
        // Dragging a Cut out rectangle is drawing, not moving: the crosshair.
        e.set_tool(EditorTool::CutOut);
        e.press(P::new(20.0, 20.0), Modifiers::default());
        e.drag(P::new(60.0, 60.0), Modifiers::default());
        assert!(!dragging_shape(&e));
        assert_eq!(canvas_cursor(&e, false, false), CursorStyle::Crosshair);
    }

    #[test]
    fn press_on_a_handle_resizes_the_selected_shape() {
        let mut e = editor_with_rectangle();
        assert_eq!(press(&mut e, point(px(55.0), px(45.0)), P::new(110.0, 90.0), Modifiers::default(), to_window), None);
        e.drag(P::new(150.0, 95.0), Modifiers::default());
        e.release(P::new(150.0, 95.0), Modifiers::default());
        let b = e.bounds_of(&e.document.annotations[0]);
        assert_eq!((b.right, b.bottom), (150.0, 95.0));
    }

    #[test]
    fn double_click_has_no_action_on_a_rectangle() {
        let e = editor_with_rectangle();
        assert_eq!(double_click_target(&e, P::new(10.0, 50.0)), None);
    }

    #[test]
    fn layer_keeps_a_step_tail_outside_the_step() {
        let mut e = Editor::new(image::RgbaImage::new(400, 300), EditorOptions::default());
        e.set_tool(EditorTool::Step);
        e.press(P::new(50.0, 50.0), Modifiers::default());
        e.release(P::new(50.0, 50.0), Modifiers::default());
        if let Kind::Step { tail, tail_enabled, .. } = &mut e.document.annotations[0].kind {
            *tail_enabled = true;
            *tail = Some(P::new(300.0, 250.0));
        }
        let step = e.bounds_of(&e.document.annotations[0]);
        let (_, r) = render_layer(&mut Renderer::new(), &e, 400, 300, View::identity()).unwrap();
        assert!(r.x as f32 <= step.left);
        assert!((r.x + r.width) as f32 > step.right + 100.0 && (r.y + r.height) as f32 > step.bottom + 100.0);
    }

    #[test]
    fn layer_area_is_the_whole_image_with_a_spotlight() {
        let mut e = editor_with_rectangle();
        let area = area_of(&e).unwrap();
        assert_ne!(Some(area), Some(e.document.image_rect()));
        e.set_tool(EditorTool::Spotlight);
        e.press(P::new(150.0, 20.0), Modifiers::default());
        e.drag(P::new(190.0, 40.0), Modifiers::default());
        e.release(P::new(190.0, 40.0), Modifiers::default());
        let (area, image) = (area_of(&e).unwrap(), e.document.image_rect());
        assert_eq!(area.union(&image), area);
    }

    #[test]
    fn layer_is_placed_in_target_pixels() {
        let e = editor_with_rectangle();
        // The rectangle from (10, 10) to (110, 90) at half size, 5 target pixels in.
        let view = View { transform: tiny_skia::Transform::from_row(0.5, 0.0, 0.0, 0.5, 5.0, 5.0), scale: 0.5 };
        let (_, r) = render_layer(&mut Renderer::new(), &e, 200, 200, view).unwrap();
        assert!((8..=10).contains(&r.x) && (8..=10).contains(&r.y), "{r:?}");
        assert!((58..=62).contains(&(r.x + r.width)) && (48..=52).contains(&(r.y + r.height)), "{r:?}");
    }

    #[test]
    fn hover_finds_the_active_tools_shape_and_not_while_cropping() {
        let mut e = editor_with_rectangle();
        assert_eq!(hovered_index(&e, P::new(10.0, 50.0)), Some(0));
        assert_eq!(hovered_index(&e, P::new(150.0, 80.0)), None);
        e.set_tool(EditorTool::Crop);
        assert_eq!(hovered_index(&e, P::new(10.0, 50.0)), None);
        e.set_tool(EditorTool::Select);
        let outline = HoverOutline::of(&e, 0, 0.5, to_window);
        assert!(matches!(outline, Some(HoverOutline::Polygon(ref p)) if p.len() == 4));
    }

    #[test]
    fn the_hover_outline_of_an_ellipse_turns_with_it() {
        let mut e = editor_with_rectangle();
        e.document.annotations[0].kind = Kind::Ellipse { border_style: Default::default() };
        e.document.annotations[0].rotation = 90.0;
        let Some(HoverOutline::Ellipse(b, degrees)) = HoverOutline::of(&e, 0, 0.5, to_window) else { panic!("an ellipse") };
        assert_eq!(degrees, 90.0);
        // 100 x 80 image pixels at half size and 2px out, its long axis upright now.
        let [start, end] = ellipse_ends(b, degrees);
        assert!(f32::from(start.x - end.x).abs() < 0.01, "{start:?} {end:?}");
        assert!((f32::from(end.y - start.y) - 54.0).abs() < 0.01, "{start:?} {end:?}");
    }
}
