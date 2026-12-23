//! The File and Image menus' dialogs (#122 part 7a): New Document (`NewDocumentDialog.cs`), Image Size
//! (`ImageSizeDialog.cs`), Canvas Size (`CanvasSizeDialog.cs`), Export As (`ExportDialog.cs`) and `EditorCommands`'
//! Rotate Canvas and Trim forms, with the commands that open them, and the File commands that pick a folder or a file
//! (Layers to Files, Save Slices, Place Embedded, Place into Frame).
//!
//! Each dialog is a [`FormView`] in [`dialogs::show`]; the values come back through the cells the form was given, and
//! the command goes on when the dialog closes with OK.

use sharex_core::files::{file_name, file_stem};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{div, px, AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_l10n::{Key, photo_editor as s, tr};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::geometry::Matrix;
use sharex_photo_editor::kinds::SmartObjectContent;
use sharex_photo_editor::layer::{Layer, LayerContent, LayerKind};
use sharex_photo_editor::transforms::{self, CanvasAnchor};
use sharex_photo_editor::{compositor, image_io, PhotoDocument, ResampleMethod};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::hsla;
use sharex_ui::save_dialog::FileType;

use crate::dialogs;
use crate::doc_commands::{alloc_failed, could_not, fits_bitmap};
use crate::form::{FormView, cell};
use crate::window::PhotoEditorWindow;
use sharex_photo_editor::string_format as format;

/// The types of `PickOpenFilesAsync` (Open, Place Embedded, Place into Frame): All supported images, then each format
/// the editor opens (`ImageIO.Formats`), then every file. An extension loses the format's dot.
pub(crate) fn open_file_types() -> Vec<FileType> {
    let formats = image_io::formats();
    let extensions = |f: &image_io::FileFormatInfo| f.extensions.iter().map(|e| e.trim_start_matches('.')).collect::<Vec<_>>();
    let all: Vec<&str> = formats.iter().flat_map(|f| f.extensions.iter().map(|e| e.trim_start_matches('.'))).collect();
    let mut types = vec![FileType::new(tr(s::ImageIO_AllSupportedImages), &all)];
    types.extend(formats.iter().map(|f| FileType::new(f.name.clone(), &extensions(f))));
    types.push(sharex_ui::open_dialog::all_files());
    types
}

/// `NewDocumentDialog`'s presets with a size (the clipboard's only when it holds an image): the name and the size.
pub(crate) fn new_document_presets(clipboard: (i32, i32)) -> Vec<(String, (i32, i32))> {
    let presets = [
        (tr(s::EditorCommands_Clipboard).to_string(), clipboard),
        (tr(s::NewDocumentDialog_PresetDefault).to_string(), (1920, 1080)),
        ("HD 1280 × 720".to_string(), (1280, 720)),
        ("4K UHD 3840 × 2160".to_string(), (3840, 2160)),
        (tr(s::NewDocumentDialog_PresetSquare).to_string(), (1080, 1080)),
        (tr(s::NewDocumentDialog_PresetWeb).to_string(), (1366, 768)),
        (tr(s::NewDocumentDialog_PresetLetter).to_string(), (2550, 3300)),
        (tr(s::NewDocumentDialog_PresetA4).to_string(), (2480, 3508)),
        (tr(s::NewDocumentDialog_PresetIcon).to_string(), (512, 512)),
    ];
    presets.into_iter().filter(|(_, (w, _))| *w > 0).collect()
}

/// A preset's resolution: print sizes (2480 wide or more) 300, the rest 72.
pub(crate) fn preset_resolution(width: i32) -> f64 {
    if width >= 2480 { 300.0 } else { 72.0 }
}

/// The New Document background choice's fill: White, Black, the background colour (opaque) or Transparent.
pub(crate) fn new_document_fill(choice: usize, background: Color) -> Color {
    match choice {
        1 => Color::BLACK,
        2 => Color { a: 255, ..background },
        3 => Color::TRANSPARENT,
        _ => Color::WHITE,
    }
}

/// A box's value as the `decimal` it stands for: `n / d`, from its shortest text (a typed "2.7" is the f64 nearest
/// 2.7, whose shortest text is "2.7" again). `None` for a value with more digits than that holds.
fn exact(value: f64) -> Option<(i128, i128)> {
    let text = format!("{value}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    if fraction.len() > 18 || whole.trim_start_matches('-').len() > 18 {
        return None;
    }
    let negative = whole.starts_with('-');
    let digits: i128 = format!("{}{fraction}", whole.trim_start_matches('-')).parse().ok()?;
    Some((if negative { -digits } else { digits }, 10i128.pow(fraction.len() as u32)))
}

/// `n / d` (`d` > 0) rounded half to even (`Math.Round` of a `decimal`).
fn round_half_even(n: i128, d: i128) -> i128 {
    let (q, r) = (n.div_euclid(d), n.rem_euclid(d));
    match (2 * r).cmp(&d) {
        std::cmp::Ordering::Greater => q + 1,
        std::cmp::Ordering::Equal => q + (q & 1),
        std::cmp::Ordering::Less => q,
    }
}

/// `value * scale / divisor` rounded half to even, worked out on the `decimal` the value stands for (in f64, a typed
/// 2.7 of 1500 is 40.50000000000001, which rounds up where the `decimal` 40.5 rounds to 40).
fn decimal_round(value: f64, scale: i128, divisor: i128) -> f64 {
    match exact(value) {
        Some((n, d)) => round_half_even(n * scale, d * divisor) as f64,
        None => (value * scale as f64 / divisor as f64).round_ties_even(),
    }
}

/// `Math.Max(1, Math.Round(value * to / from))`: a side kept in proportion, rounded half to even as `decimal` does.
pub(crate) fn proportional(value: f64, to: i32, from: i32) -> f64 {
    decimal_round(value, to as i128, from as i128).max(1.0)
}

/// `Math.Round(value * 100 / width, 2)`: the percentage of `width`, to two decimals, half to even.
pub(crate) fn percent_of(value: f64, width: i32) -> f64 {
    decimal_round(value, 10000, width as i128) / 100.0
}

/// What a Canvas Size anchor button shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AnchorCell {
    /// The anchor itself: "●".
    Dot,
    /// An arrow turned by these degrees from pointing right: the way the canvas grows (or, shrinking, inward).
    Arrow(f64),
    /// Two cells from the anchor: nothing.
    Empty,
}

/// `UpdateAnchors`: the nine buttons' content around `anchor` (0 to 8, left to right, top to bottom), the arrows
/// pointing away from it where the canvas grows (`grow_x`, `grow_y` 1) and towards it where it shrinks (-1).
pub(crate) fn anchor_cells(anchor: usize, grow_x: i32, grow_y: i32) -> [AnchorCell; 9] {
    let (ax, ay) = ((anchor % 3) as i32, (anchor / 3) as i32);
    std::array::from_fn(|i| {
        let (dx, dy) = (i as i32 % 3 - ax, i as i32 / 3 - ay);
        if dx == 0 && dy == 0 {
            AnchorCell::Dot
        } else if dx.abs() > 1 || dy.abs() > 1 {
            AnchorCell::Empty
        } else {
            AnchorCell::Arrow(((dy * grow_y) as f64).atan2((dx * grow_x) as f64) * 180.0 / std::f64::consts::PI)
        }
    })
}

/// Which way one side goes: -1 when it shrinks (a negative change when relative, else smaller than now), else 1.
pub(crate) fn growth(relative: bool, value: f64, size: i32) -> i32 {
    if if relative { value < 0.0 } else { value < size as f64 } { -1 } else { 1 }
}

/// The most a size box takes for a side that is `size` pixels now: 30000, or the side itself when it is longer (a long
/// scrolling capture), which C#'s boxes cut to 30000 as the dialog opens.
pub(crate) fn largest_side(size: i32) -> f64 {
    (size as f64).max(30000.0)
}

/// The new canvas size from the boxes: their whole parts, added to the current size when relative, at least 1.
pub(crate) fn canvas_result(w: f64, h: f64, relative: bool, width: i32, height: i32) -> (i32, i32) {
    let (mut nw, mut nh) = (w as i32, h as i32);
    if relative {
        nw += width;
        nh += height;
    }
    (nw.max(1), nh.max(1))
}

/// The Canvas Size extension colour choice: the background, the foreground, White, Black, Gray or Transparent.
pub(crate) fn extension_color(choice: usize, background: Color, foreground: Color) -> Color {
    match choice {
        1 => foreground,
        2 => Color::WHITE,
        3 => Color::BLACK,
        4 => Color::rgb(128, 128, 128),
        5 => Color::TRANSPARENT,
        _ => background,
    }
}

const ANCHORS: [CanvasAnchor; 9] = [
    CanvasAnchor::TopLeft,
    CanvasAnchor::Top,
    CanvasAnchor::TopRight,
    CanvasAnchor::Left,
    CanvasAnchor::Center,
    CanvasAnchor::Right,
    CanvasAnchor::BottomLeft,
    CanvasAnchor::Bottom,
    CanvasAnchor::BottomRight,
];

/// `ExportDialog.Formats`: the name and the extension.
pub(crate) const EXPORT_FORMATS: [(&str, &str); 6] = [("PNG", ".png"), ("JPEG", ".jpg"), ("WebP", ".webp"), ("GIF", ".gif"), ("BMP", ".bmp"), ("TIFF", ".tif")];

/// The Export As choices, remembered in the settings: the format's index, the lossy qualities and WebP's lossless.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ExportChoice {
    pub format: usize,
    pub jpeg_quality: i32,
    pub webp_quality: i32,
    pub lossless: bool,
}

impl ExportChoice {
    /// From the settings: an unknown format is PNG, the qualities kept within 1 to 100.
    pub(crate) fn from_settings(s: &crate::settings::EditorSettings) -> Self {
        ExportChoice {
            format: EXPORT_FORMATS.iter().position(|f| f.1 == s.export_format).unwrap_or(0),
            jpeg_quality: s.export_jpeg_quality.clamp(1, 100),
            webp_quality: s.export_web_p_quality.clamp(1, 100),
            lossless: s.export_web_p_lossless,
        }
    }

    pub(crate) fn extension(&self) -> &'static str {
        EXPORT_FORMATS[self.format].1
    }

    /// The quality the file is written with: WebP's for WebP, else JPEG's.
    pub(crate) fn quality(&self) -> i32 {
        if self.extension() == ".webp" { self.webp_quality } else { self.jpeg_quality }
    }

    /// Lossless only applies to WebP.
    pub(crate) fn writes_lossless(&self) -> bool {
        self.extension() == ".webp" && self.lossless
    }

    /// Which optional rows show: Lossless, JPEG's quality, WebP's quality (`UpdateOptions`).
    pub(crate) fn visible_rows(&self) -> (bool, bool, bool) {
        let ext = self.extension();
        (ext == ".webp", ext == ".jpg", ext == ".webp" && !self.lossless)
    }
}

/// `string.Concat(name.Split(Path.GetInvalidFileNameChars()))`: the system's invalid file name characters taken
/// out (on Windows control characters and `"<>|:*?\/`, elsewhere NUL and `/`).
pub(crate) fn strip_invalid_file_name_chars(name: &str) -> String {
    let windows = std::path::MAIN_SEPARATOR == '\\';
    name.chars()
        .filter(|&c| if windows { (c as u32) >= 32 && !matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/') } else { c != '\0' && c != '/' })
        .collect()
}

/// A slice's file name without its extension: its name cleaned, or `slice_01` and on when that leaves nothing. A name
/// another slice of this export has (ignoring case, as file systems do) takes a number after it, where C# writes the
/// one file over the other. `used` holds the names given so far.
pub(crate) fn slice_file_name(name: &str, index: usize, used: &mut std::collections::HashSet<String>) -> String {
    let clean = strip_invalid_file_name_chars(name);
    let base = if clean.trim().is_empty() { format!("slice_{index:02}") } else { clean };
    let mut unique = base.clone();
    let mut n = 2;
    while !used.insert(unique.to_lowercase()) {
        unique = format!("{base}_{n}");
        n += 1;
    }
    unique
}

/// A row across the form with dimmed text (`TextBlock { Opacity = 0.8 }`).
fn current_size(form: &mut FormView, width: i32, height: i32) {
    let text: SharedString = format(tr(s::CanvasSizeDialog_CurrentSize), &[&width.to_string(), &height.to_string()]).into();
    form.full(move |_, _, _| div().opacity(0.8).child(text.clone()).into_any_element());
}

/// `CreateArrow`: "M1 5 H7 V2 L11 6 L7 10 V7 H1 Z" on a 12px grid, turned about its centre, in the text colour.
fn arrow(degrees: f64) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let (sin, cos) = (degrees.to_radians().sin() as f32, degrees.to_radians().cos() as f32);
            let points = [(1.0f32, 5.0f32), (7.0, 5.0), (7.0, 2.0), (11.0, 6.0), (7.0, 10.0), (7.0, 7.0), (1.0, 7.0)].map(|(x, y)| {
                let (dx, dy) = (x - 6.0, y - 6.0);
                gpui::point(b.origin.x + px(6.0 + dx * cos - dy * sin), b.origin.y + px(6.0 + dx * sin + dy * cos))
            });
            let mut path = gpui::PathBuilder::fill();
            path.add_polygon(&points, true);
            if let Ok(path) = path.build() {
                window.paint_path(path, hsla(c::TEXT));
            }
        },
    )
    .w(px(12.0))
    .h(px(12.0))
}

/// The Canvas Size anchor: a 96px square of nine buttons (`UniformGrid`, each 1 in from its cell), the anchor's
/// showing a dot and its neighbours arrows.
fn anchor_grid(anchor: Rc<Cell<usize>>, cells: [AnchorCell; 9], cx: &mut Context<FormView>) -> AnyElement {
    let buttons = cells.into_iter().enumerate().map(|(i, content)| {
        let anchor = anchor.clone();
        let name = sharex_photo_editor::transforms::CanvasAnchor::name(ANCHORS[i]);
        // `Margin = 1` round each button, rounded on its own: 2 device pixels at 150%.
        div().p(px(sharex_ui::layout_round::round(1.0, sharex_ui::border::scale()))).w(px(32.0)).h(px(32.0)).child(
            crate::controls::button_frame(SharedString::from(format!("pe-anchor-{i}")), name, None)
                .p_0()
                .size_full()
                .when(content == AnchorCell::Dot, |d| d.child("●"))
                .when_some(if let AnchorCell::Arrow(a) = content { Some(a) } else { None }, |d, a| d.child(arrow(a)))
                .on_click(cx.listener(move |_, _, _, cx| {
                    anchor.set(i);
                    cx.notify();
                })),
        )
    });
    div().flex_none().w(px(96.0)).h(px(96.0)).flex().flex_wrap().children(buttons).into_any_element()
}

impl PhotoEditorWindow {
    /// `NewDocumentAsync`: the New Document dialog (its presets, the clipboard image's size first when there is one),
    /// then the document, opened with "New" as its first history state.
    pub(crate) fn new_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The clipboard's image gives a preset. It is read off the UI thread, as its owner may be slow to hand it over;
        // a newer command or another dialog meanwhile drops this one.
        self.clipboard_request += 1;
        let request = self.clipboard_request;
        cx.spawn_in(window, async move |this, cx| {
            let size = sharex_core::clipboard_read::read_image().await.map_or((0, 0), |i| (i.width() as i32, i.height() as i32));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.clipboard_request == request && !Self::dialog_open(window, cx) {
                    this.new_document_dialog(size, window, cx);
                }
            });
        })
        .detach();
    }

    fn new_document_dialog(&mut self, clipboard: (i32, i32), window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let presets = new_document_presets(clipboard);
        let first = presets[0].1;
        let name = Rc::new(RefCell::new(tr(s::NewDocumentDialog_Untitled).to_string()));
        let (width, height, resolution) = (cell(first.0 as f64), cell(first.1 as f64), cell(72.0));
        let (preset, fill) = (cell(0usize), cell(0usize));
        let form = (name.clone(), width.clone(), height.clone(), resolution.clone(), preset, fill.clone());
        dialogs::show(
            handle.into(),
            tr(s::NewDocumentDialog_Title).to_string(),
            move |window, cx| {
                let (name, width, height, resolution, preset, fill) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    form.text_field(tr(s::EditorCommands_NameColon), name, window, cx);
                    let sizes: Vec<(i32, i32)> = presets.iter().map(|p| p.1).collect();
                    let preset_row = form.combo(tr(s::HdrToningEditor_PresetColon), presets.into_iter().map(|p| p.0.into()).collect(), preset.clone());
                    let w = form.decimal(tr(s::EditorCommands_WidthPxColon), 1.0, 30000.0, width, 1.0, "0", window, cx);
                    let h = form.decimal(tr(s::ExportDialog_HeightPxColon), 1.0, 30000.0, height, 1.0, "0", window, cx);
                    let r = form.decimal(tr(s::NewDocumentDialog_ResolutionColon), 1.0, 10000.0, resolution, 1.0, "0", window, cx);
                    let fills = [s::NewDocumentDialog_White, s::NewDocumentDialog_Black, s::ColorPanel_BackgroundColor, s::NewDocumentDialog_Transparent];
                    form.combo(tr(s::PropertiesPanel_BackgroundColon), fills.iter().map(|k| tr(*k).into()).collect(), fill);
                    form.on_change(preset_row, move |form, window, cx| {
                        let Some(&(pw, ph)) = sizes.get(preset.get()) else { return };
                        form.set_decimal(w, pw as f64, window, cx);
                        form.set_decimal(h, ph as f64, window, cx);
                        form.set_decimal(r, preset_resolution(pw), window, cx);
                    });
                })
                .into()
            },
            420.0,
            Some(tr(s::NewDocumentDialog_Create).to_string()),
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, window, cx| {
                    let name = name.borrow().clone();
                    let name = if name.trim().is_empty() { tr(s::NewDocumentDialog_Untitled).to_string() } else { name };
                    let (w, h) = (width.get() as i32, height.get() as i32);
                    // The reference's bitmap fails past the limits, and it says so.
                    if !fits_bitmap(w, h) {
                        return v.show_message(format(tr(s::EditorCommands_CouldNotCreateDocument), &[alloc_failed()]), window, cx);
                    }
                    let mut doc = PhotoDocument::with_options(w, h, resolution.get() as f32, true, Some(new_document_fill(fill.get(), v.background)));
                    doc.title = name;
                    v.open_document(doc, Some(tr(s::EditorCommands_New)), cx);
                });
            },
            cx,
        );
    }

    /// `ImageSizeAsync`: the Image Size dialog, then the document resampled to the new size, or only its resolution
    /// changed when the size stays.
    pub(crate) fn image_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let doc = &self.docs[self.active.unwrap_or(0)].doc;
        let (width, height, dpi) = (doc.width(), doc.height(), doc.resolution as f64);
        let method = crate::settings::Resample::ALL.iter().position(|m| *m == self.settings.default_resample).unwrap_or(2);
        let (w_value, h_value, percent, resolution) = (cell(width as f64), cell(height as f64), cell(100.0), cell(dpi));
        let (constrain, resample) = (cell(true), cell(method));
        let form = (w_value.clone(), h_value.clone(), percent, resolution.clone(), constrain, resample.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_ImageSize).to_string(),
            move |window, cx| {
                let (w_value, h_value, percent, resolution, constrain, resample) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    current_size(form, width, height);
                    let w = form.decimal(tr(s::EditorCommands_WidthPxColon), 1.0, largest_side(width), w_value, 1.0, "0", window, cx);
                    let h = form.decimal(tr(s::ExportDialog_HeightPxColon), 1.0, largest_side(height), h_value, 1.0, "0", window, cx);
                    let p = form.decimal(tr(s::ImageSizeDialog_PercentColon), 1.0, 10000.0, percent, 1.0, "0.##", window, cx);
                    form.check(tr(s::ImageSizeDialog_ConstrainProportions), constrain.clone());
                    form.decimal(tr(s::NewDocumentDialog_ResolutionColon), 1.0, 10000.0, resolution, 1.0, "0", window, cx);
                    let methods = ResampleMethod::ALL.iter().map(|m| m.name().into()).collect();
                    form.combo(tr(s::ImageSizeDialog_ResampleColon), methods, resample);
                    // `Sync`: a change the boxes make to each other doesn't set off theirs (the guard is up
                    // meanwhile).
                    let updating = cell(false);
                    {
                        let (updating, constrain) = (updating.clone(), constrain.clone());
                        form.on_change(w, move |form, window, cx| {
                            if updating.replace(true) {
                                return;
                            }
                            let value = form.decimal_value(w);
                            if constrain.get() {
                                form.set_decimal(h, proportional(value, height, width), window, cx);
                            }
                            form.set_decimal(p, percent_of(value, width), window, cx);
                            updating.set(false);
                        });
                    }
                    {
                        let updating = updating.clone();
                        form.on_change(h, move |form, window, cx| {
                            if updating.replace(true) {
                                return;
                            }
                            if constrain.get() {
                                let value = form.decimal_value(h);
                                form.set_decimal(w, proportional(value, width, height), window, cx);
                            }
                            updating.set(false);
                        });
                    }
                    form.on_change(p, move |form, window, cx| {
                        if updating.replace(true) {
                            return;
                        }
                        let value = form.decimal_value(p);
                        form.set_decimal(w, proportional(value, width, 100), window, cx);
                        form.set_decimal(h, proportional(value, height, 100), window, cx);
                        updating.set(false);
                    });
                })
                .into()
            },
            420.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, window, cx| {
                    if v.active_doc_id() != Some(id) {
                        return;
                    }
                    let (w, h, dpi) = (w_value.get() as i32, h_value.get() as i32, resolution.get() as f32);
                    let method = ResampleMethod::ALL[resample.get().min(ResampleMethod::ALL.len() - 1)];
                    v.apply_image_size(w, h, dpi, method, window, cx);
                });
            },
            cx,
        );
    }

    fn apply_image_size(&mut self, w: i32, h: i32, dpi: f32, method: ResampleMethod, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc = &mut self.docs[i].doc;
        if (w, h) == (doc.width(), doc.height()) {
            doc.resolution = dpi;
            doc.commit(tr(s::EditorCommands_ImageSize));
            doc.invalidate(None);
            cx.notify();
            return;
        }
        let action = tr(s::EditorCommands_ActionResizeImage);
        if !fits_bitmap(w, h) {
            return self.show_message(could_not(action), window, cx);
        }
        self.edit_document(action, tr(s::EditorCommands_ImageSize), move |d| {
            transforms::resize_image(d, w, h, method, Some(dpi));
            Ok(true)
        }, window, cx);
    }

    /// `CanvasSizeAsync`: the Canvas Size dialog, then the canvas grown or cropped about the anchor, new area in the
    /// extension colour.
    pub(crate) fn canvas_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let doc = &self.docs[self.active.unwrap_or(0)].doc;
        let (width, height) = (doc.width(), doc.height());
        let (w_value, h_value, relative, anchor, extension) = (cell(width as f64), cell(height as f64), cell(false), cell(4usize), cell(0usize));
        let form = (w_value.clone(), h_value.clone(), relative.clone(), anchor.clone(), extension.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_CanvasSize).to_string(),
            move |window, cx| {
                let (w_value, h_value, relative, anchor, extension) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    current_size(form, width, height);
                    let w = form.decimal(tr(s::EditorCommands_WidthPxColon), 1.0, largest_side(width), w_value.clone(), 1.0, "0", window, cx);
                    let h = form.decimal(tr(s::ExportDialog_HeightPxColon), 1.0, largest_side(height), h_value.clone(), 1.0, "0", window, cx);
                    let r = form.check(tr(s::CanvasSizeDialog_Relative), relative.clone());
                    {
                        let relative = relative.clone();
                        form.row(tr(s::CanvasSizeDialog_AnchorColon), move |form, _, cx| {
                            let rel = relative.get();
                            let cells = anchor_cells(anchor.get(), growth(rel, form.decimal_value(w), width), growth(rel, form.decimal_value(h), height));
                            anchor_grid(anchor.clone(), cells, cx)
                        });
                    }
                    let extensions = [s::LayerNames_Background, s::CanvasSizeDialog_Foreground, s::NewDocumentDialog_White, s::NewDocumentDialog_Black, s::CanvasSizeDialog_Gray, s::NewDocumentDialog_Transparent];
                    form.combo(tr(s::CanvasSizeDialog_ExtensionColorColon), extensions.iter().map(|k| tr(*k).into()).collect(), extension);
                    // Relative: the boxes take changes from -30000, starting at 0; else sizes from 1, starting at the
                    // current one.
                    form.on_change(r, move |form, window, cx| {
                        let rel = relative.get();
                        let min = if rel { -30000.0 } else { 1.0 };
                        form.set_range(w, min, largest_side(width), window, cx);
                        form.set_range(h, min, largest_side(height), window, cx);
                        form.set_decimal(w, if rel { 0.0 } else { width as f64 }, window, cx);
                        form.set_decimal(h, if rel { 0.0 } else { height as f64 }, window, cx);
                    });
                })
                .into()
            },
            440.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let _ = handle.update(cx, |v, window, cx| {
                    if v.active_doc_id() != Some(id) {
                        return;
                    }
                    let (w, h) = canvas_result(w_value.get(), h_value.get(), relative.get(), width, height);
                    let color = extension_color(extension.get(), v.background, v.foreground);
                    let anchor = ANCHORS[anchor.get().min(8)];
                    let action = tr(s::EditorCommands_ActionChangeCanvasSize);
                    if !fits_bitmap(w, h) {
                        return v.show_message(could_not(action), window, cx);
                    }
                    v.edit_document(action, tr(s::EditorCommands_CanvasSize), move |d| {
                        transforms::canvas_size(d, w, h, anchor, color);
                        Ok(true)
                    }, window, cx);
                });
            },
            cx,
        );
    }

    /// `RotateArbitraryAsync`: an angle (-359.99 to 359.99, in tenths) and a direction, then the canvas rotated;
    /// nothing for 0.
    pub(crate) fn rotate_arbitrary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let (angle, direction) = (cell(0.0), cell(0usize));
        let form = (angle.clone(), direction.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_RotateCanvas).to_string(),
            move |window, cx| {
                let (angle, direction) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    form.decimal(tr(s::EditorCommands_AngleDegreesColon), -359.99, 359.99, angle, 0.1, "0.00", window, cx);
                    form.combo(tr(s::EditorCommands_DirectionColon), vec![tr(s::EditorCommands_Clockwise).into(), tr(s::EditorCommands_CounterClockwise).into()], direction);
                })
                .into()
            },
            360.0,
            None,
            move |ok, cx| {
                let angle = angle.get();
                if !ok || angle == 0.0 {
                    return;
                }
                let degrees = if direction.get() == 0 { angle } else { -angle } as f32;
                let _ = handle.update(cx, |v, window, cx| {
                    if v.active_doc_id() == Some(id) {
                        v.rotate_canvas(degrees, window, cx);
                    }
                });
            },
            cx,
        );
    }

    /// `TrimAsync`: what to trim (transparent pixels, or the top left or bottom right pixel's colour), then the
    /// canvas cropped to the rest of the flattened image; nothing when that's empty or everything.
    pub(crate) fn trim(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let mode = cell(0usize);
        let for_form = mode.clone();
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_Trim).to_string(),
            move |window, cx| {
                FormView::build(window, cx, move |form, _, _| {
                    let modes = [s::EditorCommands_TransparentPixels, s::EditorCommands_TopLeftPixelColor, s::EditorCommands_BottomRightPixelColor];
                    form.combo(tr(s::EditorCommands_BasedOnColon), modes.iter().map(|k| tr(*k).into()).collect(), for_form);
                })
                .into()
            },
            380.0,
            None,
            move |ok, cx| {
                if !ok {
                    return;
                }
                let mode = mode.get();
                let _ = handle.update(cx, |v, window, cx| {
                    if v.active_doc_id() != Some(id) {
                        return;
                    }
                    let background = v.background;
                    v.edit_document(tr(s::EditorCommands_ActionTrimImage), tr(s::EditorCommands_Trim), move |d| {
                        let flat = compositor::flatten(d);
                        let bounds = transforms::trim_bounds(&flat, mode == 0, mode == 1);
                        if bounds.width() <= 0 || bounds.height() <= 0 || bounds == d.bounds() {
                            return Ok(false);
                        }
                        transforms::crop(d, bounds, true, background);
                        Ok(true)
                    }, window, cx);
                });
            },
            cx,
        );
    }

    /// `ExportAsAsync`: the export options (remembered), a file, then the flattened document written there, resized
    /// (bicubic) when the size changed.
    pub(crate) fn export_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(handle), Some(id)) = (PhotoEditorWindow::handle(window), self.active_doc_id()) else { return };
        let doc = &self.docs[self.active.unwrap_or(0)].doc;
        let (width, height) = (doc.width(), doc.height());
        let choice = ExportChoice::from_settings(&self.settings);
        let (format_index, lossless, jpeg, webp) = (cell(choice.format), cell(choice.lossless), cell(choice.jpeg_quality), cell(choice.webp_quality));
        let (w_value, h_value) = (cell(width as f64), cell(height as f64));
        let form = (format_index.clone(), lossless.clone(), jpeg.clone(), webp.clone(), w_value.clone(), h_value.clone());
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_ExportAs).to_string(),
            move |window, cx| {
                let (format_index, lossless, jpeg, webp, w_value, h_value) = form;
                FormView::build(window, cx, move |form, window, cx| {
                    let formats = EXPORT_FORMATS.iter().map(|f| f.0.into()).collect();
                    let f = form.combo(tr(s::ExportDialog_FormatColon), formats, format_index.clone());
                    let l = form.check(tr(s::ExportDialog_Lossless), lossless.clone());
                    // `v => jpegQuality = (int)v`: a typed fraction is cut off.
                    let jq = form.slider_truncating(tr(s::EditorCommands_QualityColon), 1, 100, jpeg.clone(), window, cx);
                    let wq = form.slider_truncating(tr(s::EditorCommands_QualityColon), 1, 100, webp.clone(), window, cx);
                    let w = form.decimal(tr(s::EditorCommands_WidthPxColon), 1.0, largest_side(width), w_value, 1.0, "0", window, cx);
                    let h = form.decimal(tr(s::ExportDialog_HeightPxColon), 1.0, largest_side(height), h_value, 1.0, "0", window, cx);
                    // `UpdateOptions`: Lossless for WebP, a quality for the lossy encodings only.
                    let update = Rc::new(move |form: &mut FormView, cx: &mut Context<FormView>| {
                        let choice = ExportChoice { format: format_index.get(), jpeg_quality: 0, webp_quality: 0, lossless: lossless.get() };
                        let (show_lossless, show_jpeg, show_webp) = choice.visible_rows();
                        form.set_visible(l, show_lossless, cx);
                        form.set_visible(jq, show_jpeg, cx);
                        form.set_visible(wq, show_webp, cx);
                    });
                    update(form, cx);
                    for row in [f, l] {
                        let update = update.clone();
                        form.on_change(row, move |form, _, cx| update(form, cx));
                    }
                    // The size keeps the document's proportions, each box setting the other.
                    let updating = cell(false);
                    let linked = updating.clone();
                    form.on_change(w, move |form, window, cx| {
                        if !linked.replace(true) {
                            let value = form.decimal_value(w);
                            form.set_decimal(h, proportional(value, height, width), window, cx);
                            linked.set(false);
                        }
                    });
                    form.on_change(h, move |form, window, cx| {
                        if !updating.replace(true) {
                            let value = form.decimal_value(h);
                            form.set_decimal(w, proportional(value, width, height), window, cx);
                            updating.set(false);
                        }
                    });
                })
                .into()
            },
            420.0,
            Some(tr(s::ExportDialog_ExportEllipsis).to_string()),
            move |ok, cx| {
                if !ok {
                    return;
                }
                let choice = ExportChoice { format: format_index.get(), jpeg_quality: jpeg.get(), webp_quality: webp.get(), lossless: lossless.get() };
                let size = (w_value.get() as i32, h_value.get() as i32);
                let _ = handle.update(cx, |v, window, cx| v.export_to_file(id, choice, size, window, cx));
            },
            cx,
        );
    }

    /// After the Export As dialog: the choices remembered, then a file picked and written.
    fn export_to_file(&mut self, id: u64, choice: ExportChoice, (w, h): (i32, i32), window: &mut Window, cx: &mut Context<Self>) {
        self.settings.export_format = choice.extension().to_string();
        self.settings.export_jpeg_quality = choice.jpeg_quality;
        self.settings.export_web_p_quality = choice.webp_quality;
        self.settings.export_web_p_lossless = choice.lossless;
        let Some(i) = self.doc_index(id) else { return };
        let stem = file_stem(&self.docs[i].doc.title);
        let name = format!("{stem}{}", choice.extension());
        self.pick_save_path(Some(id), tr(s::EditorCommands_ExportAs), name, false, window, cx, move |v, path, window, cx| {
            let (Some(path), Some(i)) = (path, v.doc_index(id)) else { return };
            let doc = &v.docs[i].doc;
            let flat = compositor::flatten(doc);
            let output = if (w, h) != (doc.width(), doc.height()) { transforms::resize_image_pixels(&flat, w, h, ResampleMethod::Bicubic) } else { flat };
            match image_io::save_bitmap(&output, &path, choice.quality().clamp(1, 100) as u8, choice.writes_lossless()) {
                Ok(()) => v.set_status(Some(format(tr(s::EditorCommands_ExportedPath), &[&path.to_string_lossy()])), cx),
                Err(e) => v.show_message(format(tr(s::EditorCommands_CouldNotExport), &[&e.to_string()]), window, cx),
            }
        });
    }

    /// A folder picked in the system's dialog titled `title`, then `done` with it.
    fn pick_folder(&mut self, title: Key, window: &mut Window, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, PathBuf, &mut Window, &mut Context<Self>) + 'static) {
        crate::dialogs::system_dialog_opened();
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().title(tr(title)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = receiver.await
                && !paths.is_empty()
            {
                let folder = paths.swap_remove(0);
                let _ = this.update_in(cx, move |v, window, cx| done(v, folder, window, cx));
            }
        })
        .detach();
    }

    /// `ExportSlicesAsync`: each slice of the flattened document (within the canvas) as a PNG in a picked folder,
    /// named by the slice or `slice_01` and on.
    pub(crate) fn export_slices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_doc_id() else { return };
        self.pick_folder(s::EditorCommands_SaveSlices, window, cx, move |v, folder, window, cx| {
            let Some(i) = v.doc_index(id) else { return };
            let doc = &v.docs[i].doc;
            let flat = compositor::flatten(doc);
            let mut index = 1;
            let mut names = std::collections::HashSet::new();
            let mut result = Ok(());
            for slice in &doc.slices {
                let bounds = sharex_photo_editor::geometry::RectI::intersection(slice.bounds, doc.bounds());
                if bounds.width() <= 0 || bounds.height() <= 0 {
                    continue;
                }
                let part = sharex_photo_editor::surface::crop(&flat, bounds);
                let path = folder.join(format!("{}.png", slice_file_name(&slice.name, index, &mut names)));
                if let Err(e) = image_io::save_bitmap(&part, &path, 90, false) {
                    result = Err(e.to_string());
                    break;
                }
                index += 1;
            }
            match result {
                Ok(()) => v.set_status(Some(format(tr(s::EditorCommands_SavedSlicesTo), &[&(index - 1).to_string(), &folder.to_string_lossy()])), cx),
                Err(e) => v.show_message(format(tr(s::EditorCommands_CouldNotSaveSlices), &[&e]), window, cx),
            }
        });
    }

    /// `ExportLayersAsync`: every layer that has pixels of its own (not groups or adjustments) rendered alone as a
    /// PNG in a picked folder, numbered from `000_`.
    pub(crate) fn export_layers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_doc_id() else { return };
        self.pick_folder(s::EditorCommands_LayersToFiles, window, cx, move |v, folder, window, cx| {
            let Some(i) = v.doc_index(id) else { return };
            let doc = &v.docs[i].doc;
            let mut index = 0;
            let mut result = Ok(());
            for layer in doc.all_layers().into_iter().filter(|l| !matches!(l.kind(), LayerKind::Group | LayerKind::Adjustment)) {
                let image = compositor::render_layer(doc, layer, true);
                let path = folder.join(format!("{index:03}_{}.png", strip_invalid_file_name_chars(&layer.name)));
                index += 1;
                if let Err(e) = image_io::save_bitmap(&image, &path, 90, false) {
                    result = Err(e.to_string());
                    break;
                }
            }
            match result {
                Ok(()) => v.set_status(Some(format(tr(s::EditorCommands_ExportedLayersTo), &[&index.to_string(), &folder.to_string_lossy()])), cx),
                Err(e) => v.show_message(format(tr(s::EditorCommands_CouldNotExportLayers), &[&e]), window, cx),
            }
        });
    }

    /// One image file picked in the system's dialog titled `title`, then placed (`PlaceFile`).
    fn pick_place(&mut self, title: Key, window: &mut Window, cx: &mut Context<Self>) {
        crate::dialogs::system_dialog_opened();
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(open_file_types()).start_folder_opt(self.services.default_folder.clone()).title(tr(title)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, move |v, window, cx| v.place_file(&path, window, cx));
            }
        })
        .detach();
    }

    /// `PlaceAsync` (File > Place Embedded).
    pub(crate) fn place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_place(s::EditorCommands_PlaceEmbedded, window, cx);
    }

    /// `PlaceIntoFrame` (the Frame tool's Place Image): only with a frame layer active.
    pub(crate) fn place_into_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_frame = self.active.and_then(|i| self.docs[i].doc.active()).is_some_and(|l| l.kind() == LayerKind::Frame);
        if !is_frame {
            return self.show_message(tr(s::EditorCommands_SelectFrameLayerFirst).to_string(), window, cx);
        }
        self.pick_place(s::EditorCommands_PlaceImageIntoFrame, window, cx);
    }

    /// `PlaceFile`: the image into the active frame layer, or as a smart object scaled down to fit the canvas and
    /// centred on it; a file that isn't an image says so.
    pub(crate) fn place_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.is_none() {
            return;
        }
        let Some(pixmap) = image_io::decode_image(path) else {
            let name = file_name(path);
            return self.show_message(format(tr(s::EditorCommands_CouldNotPlaceUnsupported), &[&name]), window, cx);
        };
        let stem = file_stem(path);
        self.place_pixmap(pixmap, stem, cx);
    }

    /// `PlaceBitmap`: an image into the active frame layer, or as a smart object named `name`, scaled down to fit the
    /// canvas and centred on it.
    pub(crate) fn place_pixmap(&mut self, pixmap: sharex_photo_editor::tiny_skia::Pixmap, name: String, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc = &mut self.docs[i].doc;
        let surface = sharex_photo_editor::surface::Surface::from_pixmap(pixmap);
        if let Some(Layer { content: LayerContent::Frame(frame), .. }) = doc.active_mut() {
            frame.place_content(surface);
            doc.commit(tr(s::EditorCommands_PlaceIntoFrame));
        } else {
            let (bw, bh) = (surface.width() as f32, surface.height() as f32);
            let (dw, dh) = (doc.width() as f32, doc.height() as f32);
            let scale = 1f32.min((dw / bw).min(dh / bh));
            let mut content = SmartObjectContent::new(surface);
            content.transform = Matrix::scale(scale, scale).post_concat(&Matrix::translation((dw - bw * scale) / 2.0, (dh - bh * scale) / 2.0));
            doc.add_layer(Layer::smart_object(name, content), None);
            doc.commit(tr(s::EditorCommands_PlaceEmbedded));
        }
        doc.invalidate(None);
        cx.notify();
    }

    /// `RotateCanvasOrLayer` (the Ruler's Straighten): the canvas, or the active layer about its bounds' centre
    /// through Free Transform, recorded as "Straighten Layer".
    pub(crate) fn rotate_canvas_or_layer(&mut self, degrees: f32, canvas: bool, window: &mut Window, cx: &mut Context<Self>) {
        if canvas {
            return self.rotate_canvas(degrees, window, cx);
        }
        let history = tr(s::EditorCommands_StraightenLayer);
        self.with_tools(window, cx, |m, h| m.apply_transform(h, &|b| Matrix::rotation_degrees_about(degrees, b.mid_x(), b.mid_y()), history));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_dialog_lists_all_supported_each_format_and_all() {
        let types = open_file_types();
        let formats = image_io::formats();
        assert_eq!(types.len(), formats.len() + 2);
        assert_eq!(types[0].name, tr(s::ImageIO_AllSupportedImages));
        assert_eq!(
            types[0].pattern(),
            "*.sxpe;*.png;*.jpg;*.jpeg;*.jpe;*.jfif;*.webp;*.bmp;*.gif;*.tif;*.tiff;*.ico;*.heic;*.heif;*.avif"
        );
        assert_eq!(types[1].name, formats[0].name);
        assert_eq!(types[1].pattern(), "*.sxpe");
        assert_eq!((types[3].name.as_str(), types[3].pattern().as_str()), ("JPEG", "*.jpg;*.jpeg;*.jpe;*.jfif"));
        assert_eq!(types[types.len() - 1], sharex_ui::open_dialog::all_files());
    }

    #[test]
    fn presets_leave_out_an_empty_clipboard() {
        let without = new_document_presets((0, 0));
        assert_eq!(without.len(), 8);
        assert_eq!(without[0].1, (1920, 1080));
        let with = new_document_presets((640, 480));
        assert_eq!(with.len(), 9);
        assert_eq!(with[0].1, (640, 480));
        assert_eq!(preset_resolution(2480), 300.0);
        assert_eq!(preset_resolution(1920), 72.0);
    }

    #[test]
    fn new_document_fills() {
        let bg = Color::rgba(10, 20, 30, 40);
        assert_eq!(new_document_fill(0, bg), Color::WHITE);
        assert_eq!(new_document_fill(1, bg), Color::BLACK);
        assert_eq!(new_document_fill(2, bg), Color::rgba(10, 20, 30, 255));
        assert_eq!(new_document_fill(3, bg), Color::TRANSPARENT);
    }

    #[test]
    fn image_size_rounds_half_to_even() {
        // 1001 x 1080 / 1920 = 563.0625; 1000 x 3 / 8 = 375; 5 x 3 / 2 = 7.5 to 8, 7 x 3 / 2 = 10.5 to 10.
        assert_eq!(proportional(1001.0, 1080, 1920), 563.0);
        assert_eq!(proportional(5.0, 3, 2), 8.0);
        assert_eq!(proportional(7.0, 3, 2), 10.0);
        assert_eq!(proportional(1.0, 1, 30000), 1.0);
        // A side past the boxes' usual limit stays as it is.
        assert_eq!((largest_side(1080), largest_side(45000)), (30000.0, 45000.0));
        // 1 of 4000 is 0.025%, which `decimal` rounds to 0.02; 1 of 32 is 3.125%, to 3.12.
        assert_eq!(percent_of(1.0, 4000), 0.02);
        assert_eq!(percent_of(1.0, 32), 3.12);
        assert_eq!(percent_of(960.0, 1920), 50.0);
        // Typed decimals round as the `decimal` they stand for: 2.7% of 1500 is 40.5, to 40 (40.50000000000001 in
        // f64); 16.1% of 500 is 80.5, to 80.
        assert_eq!(proportional(2.7, 1500, 100), 40.0);
        assert_eq!(proportional(16.1, 500, 100), 80.0);
        assert_eq!(proportional(-2.5, 1, 1), 1.0);
        assert_eq!(percent_of(100.5, 32), 314.06);
        assert_eq!(round_half_even(-5, 2), -2);
        assert_eq!(exact(0.1), Some((1, 10)));
    }

    #[test]
    fn anchor_arrows_point_the_way_the_canvas_goes() {
        let cells = anchor_cells(4, 1, 1);
        assert_eq!(cells[4], AnchorCell::Dot);
        assert_eq!(cells[5], AnchorCell::Arrow(0.0));
        assert_eq!(cells[7], AnchorCell::Arrow(90.0));
        assert_eq!(cells[3], AnchorCell::Arrow(180.0));
        assert_eq!(cells[1], AnchorCell::Arrow(-90.0));
        // Shrinking, they point in.
        assert_eq!(anchor_cells(4, -1, -1)[5], AnchorCell::Arrow(180.0));
        // From a corner, the far cells are empty.
        let corner = anchor_cells(0, 1, 1);
        assert_eq!(corner[0], AnchorCell::Dot);
        assert_eq!(corner[2], AnchorCell::Empty);
        assert_eq!(corner[8], AnchorCell::Empty);
        assert_eq!(corner[4], AnchorCell::Arrow(45.0));
    }

    #[test]
    fn canvas_size_results() {
        assert_eq!(growth(false, 90.0, 100), -1);
        assert_eq!(growth(false, 100.0, 100), 1);
        assert_eq!(growth(true, -1.0, 100), -1);
        assert_eq!(growth(true, 0.0, 100), 1);
        assert_eq!(canvas_result(120.7, 80.0, false, 100, 100), (120, 80));
        assert_eq!(canvas_result(-150.0, 20.0, true, 100, 100), (1, 120));
        let (bg, fg) = (Color::rgb(1, 2, 3), Color::rgb(4, 5, 6));
        assert_eq!(extension_color(0, bg, fg), bg);
        assert_eq!(extension_color(1, bg, fg), fg);
        assert_eq!(extension_color(4, bg, fg), Color::rgb(128, 128, 128));
        assert_eq!(extension_color(5, bg, fg), Color::TRANSPARENT);
    }

    #[test]
    fn export_choices() {
        let settings = crate::settings::EditorSettings { export_format: ".bogus".into(), export_jpeg_quality: 500, ..Default::default() };
        let choice = ExportChoice::from_settings(&settings);
        assert_eq!(choice.extension(), ".png");
        assert_eq!(choice.jpeg_quality, 100);
        assert_eq!(choice.visible_rows(), (false, false, false));
        let webp = ExportChoice { format: 2, jpeg_quality: 80, webp_quality: 70, lossless: false };
        assert_eq!(webp.visible_rows(), (true, false, true));
        assert_eq!(webp.quality(), 70);
        assert!(!webp.writes_lossless());
        let lossless = ExportChoice { lossless: true, ..webp };
        assert_eq!(lossless.visible_rows(), (true, false, false));
        assert!(lossless.writes_lossless());
        let jpeg = ExportChoice { format: 1, lossless: true, ..webp };
        assert_eq!(jpeg.visible_rows(), (false, true, false));
        assert_eq!(jpeg.quality(), 80);
        assert!(!jpeg.writes_lossless());
    }

    #[test]
    fn file_names_lose_what_the_system_forbids() {
        let windows = std::path::MAIN_SEPARATOR == '\\';
        assert_eq!(strip_invalid_file_name_chars("a/b"), "ab");
        assert_eq!(strip_invalid_file_name_chars("a:b*c"), if windows { "abc" } else { "a:b*c" });
        let mut used = std::collections::HashSet::new();
        let names = ["  ", "Header", "header", "Header_2", "Header", "/", "slice_03"].map(|name| slice_file_name(name, 3, &mut used));
        assert_eq!(names, ["slice_03", "Header", "header_2", "Header_2_2", "Header_3", "slice_03_2", "slice_03_3"]);
    }

}
