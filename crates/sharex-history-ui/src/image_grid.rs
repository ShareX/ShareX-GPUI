//! The Image history window's thumbnail grid (`ImageHistoryWindow`): cards with the file name and a thumbnail,
//! loaded in batches as the list scrolls, with thumbnails loaded in the background. On Windows every file shows the
//! shell's thumbnail of it, as `ImageHistoryThumbnailLoader` asks for one first; a video file has a play icon over it.

use sharex_ui::border::ScaledBorder;
use crate::history_window::{HistoryView, WindowSettings};
use crate::widgets::empty_state;
use crate::{file_exists, is_image, is_text, is_video, StopOnDrop};
use gpui::{
    div, prelude::FluentBuilder, px, uniform_list, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, ParentElement, Pixels, RenderImage, ScrollStrategy, StatefulInteractiveElement, Styled, StyledImage, Window,
};
use sharex_core::settings::history::ImageHistoryThumbnailHeaderPosition as HeaderPosition;
use sharex_core::settings::ImageHistorySettings;
use sharex_history::{HistoryItem, Wildcard};
use sharex_icons::app as i;
use sharex_l10n::{history as s, tr};
use sharex_theme::Rgba8;
use sharex_ui::layout_round::{round, round_up};
use sharex_ui::{hsla, icon, Theme};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Thumbnails decoded at the same time.
const MAX_LOADS: usize = 4;
/// Thumbnails kept in memory; the ones out of view are dropped beyond this.
const MAX_THUMBNAILS: usize = 300;
/// The card around a thumbnail: 4px margins, 1px borders and 4px padding on both sides.
const CARD_CHROME: f32 = 18.0;
/// `ShowPlayIcon`'s circle: 50 x 50, `#B8181818`, corner radius 25, with an 18px `#A9A9A9` play icon in it.
const PLAY_ICON_SIZE: f32 = 50.0;
const PLAY_ICON_BACKGROUND: u32 = 0xB8181818;
const PLAY_GLYPH_SIZE: f32 = 18.0;
const PLAY_GLYPH_COLOR: u32 = 0xFFA9A9A9;

enum Thumb {
    /// Waiting for the load with this request number.
    Loading(u64),
    Ready(Arc<RenderImage>, f32, f32),
    Failed,
}

#[derive(Default)]
pub(crate) struct Grid {
    /// How many of the filtered items are shown (`LoadNextBatch`).
    pub loaded_count: usize,
    /// The filter is looking for missing files in the background.
    filtering: Option<StopOnDrop>,
    pub columns: usize,
    thumbs: HashMap<i64, Thumb>,
    queue: VecDeque<(i64, u64, PathBuf, Source, u32, u32)>,
    in_flight: usize,
    /// The number of the last thumbnail request, so a load only fills the entry that asked for it.
    last_request: u64,
    /// The items laid out in the last frame: the row GPUI measures and the rows in view.
    visible: HashSet<i64>,
    /// Ctrl or Shift was held when the card was pressed, so releasing it does not open the item.
    suppress_open: bool,
    /// The size of a card and its margin, as the last frame laid them out, for the marquee's hit tests.
    cards: CardGeometry,
    /// The marquee being dragged over the grid (`_marquee`).
    marquee: Option<Marquee>,
    /// A card took the left press the grid is handling, so it starts no marquee.
    card_press: bool,
}

/// A rectangle in the grid's viewport, in layout units: Avalonia's `Rect`, for the marquee.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Area {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Area {
    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// `Rect.Intersects`: the two overlap by more than an edge.
    fn intersects(&self, other: &Area) -> bool {
        other.x < self.right() && self.x < other.right() && other.y < self.bottom() && self.y < other.bottom()
    }

    /// `Rect.Intersect`: the overlap of the two, or none (Avalonia's empty `Rect`) when they share no area.
    fn intersect(&self, other: &Area) -> Option<Area> {
        let (left, top) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        (right > left && bottom > top).then_some(Area { x: left, y: top, w: right - left, h: bottom - top })
    }
}

/// The marquee's threshold: the outline shows once the pointer has moved 5px or more across or down
/// (`OnMarqueePointerMoved`).
const MARQUEE_THRESHOLD: f32 = 5.0;

/// A left press on empty space in the grid, until its release (`_marquee`): where it went down, in the viewport, and
/// the outline once it shows (`MarqueeOutline.IsVisible`). `area` is `None` while it shows with no area, when the drag
/// is a straight line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Marquee {
    start: (f32, f32),
    shown: bool,
    area: Option<Area>,
}

impl Marquee {
    fn new(start: (f32, f32)) -> Self {
        Marquee { start, shown: false, area: None }
    }

    /// A move to `current` with the left button down: nothing until it passes the threshold, then the outline follows
    /// the pointer, clipped to the viewport. Returns whether the outline changed.
    fn moved(&mut self, current: (f32, f32), viewport: (f32, f32)) -> bool {
        if !self.shown && !marquee_passed(self.start, current) {
            return false;
        }
        let area = marquee_area(self.start, current, viewport);
        let changed = !self.shown || area != self.area;
        self.shown = true;
        self.area = area;
        changed
    }
}

/// The list's scroll offset as GPUI lays its rows out: on whole device pixels, halves toward zero.
fn snap_offset(offset: f32, scale: f32) -> f32 {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let v = offset * scale;
    let snapped = if (v - v.trunc()).abs() == 0.5 { v.trunc() } else { v.round() };
    snapped / scale
}

/// Whether the pointer at `current` has moved 5px or more across or down from `start`.
fn marquee_passed(start: (f32, f32), current: (f32, f32)) -> bool {
    (current.0 - start.0).abs() >= MARQUEE_THRESHOLD || (current.1 - start.1).abs() >= MARQUEE_THRESHOLD
}

/// `GetMarqueeArea`: the box from `start` to `end`, clipped to the `viewport`'s size; none when nothing of it is left.
fn marquee_area(start: (f32, f32), end: (f32, f32), viewport: (f32, f32)) -> Option<Area> {
    let area = Area { x: start.0.min(end.0), y: start.1.min(end.1), w: (start.0 - end.0).abs(), h: (start.1 - end.1).abs() };
    area.intersect(&Area { x: 0.0, y: 0.0, w: viewport.0, h: viewport.1 })
}

/// A card's size and the margin around it, in layout units. A row is the cards side by side, each with its margin, so
/// the cards are where the row's geometry puts them whether or not GPUI built the row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CardGeometry {
    width: f32,
    height: f32,
    margin: f32,
}

/// Where the grid's cards are in its viewport: `loaded` cards, `columns` to a row, the first row at `top` (the list's
/// scroll offset, 0 or less).
#[derive(Clone, Copy, Debug, PartialEq)]
struct GridGeometry {
    card: CardGeometry,
    columns: usize,
    loaded: usize,
    top: f32,
}

impl GridGeometry {
    fn row_height(&self) -> f32 {
        self.card.height + 2.0 * self.card.margin
    }

    /// The card `index`'s border box (`thumbnail-card`), without its margin.
    fn card(&self, index: usize) -> Area {
        let columns = self.columns.max(1);
        let (row, column) = (index / columns, index % columns);
        let c = self.card;
        Area {
            x: column as f32 * (c.width + 2.0 * c.margin) + c.margin,
            y: self.top + row as f32 * self.row_height() + c.margin,
            w: c.width,
            h: c.height,
        }
    }

    /// The cards of the rows `area` reaches, by index: only those can touch it.
    fn candidates(&self, area: Area) -> std::ops::Range<usize> {
        let row_height = self.row_height();
        if self.loaded == 0 || !row_height.is_finite() || row_height <= 0.0 {
            return 0..0;
        }
        let columns = self.columns.max(1);
        let rows = self.loaded.div_ceil(columns);
        let first = ((area.y - self.top) / row_height).floor().max(0.0) as usize;
        let last = (((area.bottom() - self.top) / row_height).floor().max(0.0) as usize).min(rows - 1);
        if first > last {
            return 0..0;
        }
        first * columns..((last + 1) * columns).min(self.loaded)
    }

    /// The cards `area` touches (`OnMarqueePointerReleased`), in order.
    fn cards_in(&self, area: Area) -> Vec<usize> {
        self.candidates(area).filter(|&i| self.card(i).intersects(&area)).collect()
    }
}

/// The card an arrow key moves from: the first selected one, as `OnWindowKeyDown` takes it, but with Shift the one the
/// last key or press was on (`cursor`). From the first selected card, a selection growing to the right or down would
/// start over at its anchor each time and never reach past the next card, as in C#.
fn key_start(first_selected: Option<usize>, cursor: Option<usize>, shift: bool) -> usize {
    cursor.filter(|_| shift).or(first_selected).unwrap_or(0)
}

/// `ApplyFilterAsync` of the Image history window. It ends early when `stop` is set.
fn image_filter(items: &[HistoryItem], search: &str, settings: &ImageHistorySettings, favorites: bool, stop: &AtomicBool) -> Vec<usize> {
    let search = search.trim();
    let pattern = (!search.is_empty()).then(|| Wildcard::new(search));
    items
        .iter()
        .enumerate()
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .filter(|(_, item)| {
            if item.file_path.trim().is_empty() || (favorites && !item.favorite()) {
                return false;
            }
            if settings.image_only && !is_image(&item.file_path) && !is_video(&item.file_path) {
                return false;
            }
            let found = match &pattern {
                Some(p) => p.is_match(&item.file_name) || item.tags.values().flatten().any(|v| !v.is_empty() && p.is_match(v)),
                None => true,
            };
            // Last, as it asks the disk.
            found && (!settings.filter_missing_files || file_exists(&item.file_path))
        })
        .map(|(i, _)| i)
        .collect()
}

/// How an entry's thumbnail is loaded, in `ImageHistoryThumbnailLoader.LoadCore`'s order.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Source {
    /// Ask the system for its thumbnail first (`NativeMethods.GetFileThumbnail`): for every file, where there is one.
    shell: bool,
    /// Decode the file when the system gives none. `LoadCore` never decodes a video file, and a file the decoder
    /// cannot read keeps the placeholder, so only image files are decoded.
    decode: bool,
}

/// How an entry's thumbnail is loaded, by its file path, when `shell` says the system makes thumbnails
/// ([`sharex_ui::FILE_THUMBNAILS`]): on Windows every file on disk asks the shell first, so an image shows the shell's
/// picture and any other file its file type's icon; elsewhere only an image file is decoded. `LoadAsync` loads
/// nothing for a missing file, so it keeps the placeholder.
fn thumbnail_source(path: &str, shell: bool, exists: impl Fn(&str) -> bool) -> Option<Source> {
    let source = Source { shell, decode: is_image(path) };
    (!path.trim().is_empty() && (source.shell || source.decode) && exists(path)).then_some(source)
}

/// `LoadCore`'s order: the system's thumbnail when it gives one, else the decoded file when the entry may be
/// decoded, else nothing (the placeholder).
fn load_in_order<T>(source: Source, shell: impl FnOnce() -> Option<T>, decode: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    if let Some(thumbnail) = source.shell.then(shell).flatten() {
        return Ok(thumbnail);
    }
    if source.decode {
        return decode();
    }
    Err(anyhow::anyhow!("no thumbnail"))
}

/// `ImageHistoryEntry.ShowPlayIcon`: a video file's thumbnail has a play icon over it (`HasThumbnail && IsVideo`).
fn show_play_icon(path: &str, has_thumbnail: bool) -> bool {
    has_thumbnail && is_video(path)
}

/// The size in device pixels a thumbnail is loaded at (`LoadAsync`): the layout size times the window's scaling
/// when it is above 1, rounded up.
fn load_size(width: f32, height: f32, scale: f32) -> (u32, u32) {
    let scale = if scale.is_finite() && scale > 1.0 { scale } else { 1.0 };
    ((width * scale).ceil() as u32, (height * scale).ceil() as u32)
}

/// The size `BitmapConversionHelpers.CreatePreview` makes of the shell's thumbnail: within `max_w` x `max_h` with
/// its aspect ratio, never larger, rounded half to even as .NET's `Math.Round`.
fn preview_size(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let scale = (max_w as f64 / width as f64).min(max_h as f64 / height as f64).min(1.0);
    (((width as f64 * scale).round_ties_even() as u32).max(1), ((height as f64 * scale).round_ties_even() as u32).max(1))
}

/// Where a `size` box goes in `space`: centred, on whole device pixels as Avalonia's layout rounding places it. Avalonia
/// centres the box's desired size, which it rounds up to device pixels, so at 125% a 111px high thumbnail (138.75 device
/// pixels) centres as 139 in a 188 pixel box: 24, not 25 (#1087). The box itself is drawn at its exact size.
fn centered_offset(space: f32, size: f32, scale: f32) -> f32 {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let desired = (sharex_ui::layout_round::round_up(size, scale) * scale).round();
    // A whole device length stays whole through the f32 round trip, so a half pixel stays a half.
    let space = space * scale;
    let space = if (space - space.round()).abs() < 1e-3 { space.round() } else { space };
    ((space - desired) / 2.0).round_ties_even() / scale
}

/// An RGBA image as a GPUI image (GPUI takes BGRA), with its size.
fn to_render_image(rgba: image::RgbaImage) -> (Arc<RenderImage>, u32, u32) {
    let (w, h) = rgba.dimensions();
    (sharex_ui::to_render_image(rgba), w, h)
}

/// Decodes a thumbnail that fits `width` x `height` pixels, as a GPUI image.
fn load_thumbnail(path: &std::path::Path, width: u32, height: u32) -> anyhow::Result<(Arc<RenderImage>, u32, u32)> {
    let img = crate::history_window::open_image(path)?;
    let img = if img.width() > width || img.height() > height { img.thumbnail(width, height) } else { img };
    Ok(to_render_image(img.to_rgba8()))
}

/// The system's thumbnail of a file at `width` x `height` pixels, made opaque and fitted as `CreatePreview` fits it.
/// On macOS, X11 and Wayland there is none, as the C# call fails there.
fn load_shell_thumbnail(path: &std::path::Path, width: u32, height: u32) -> Option<(Arc<RenderImage>, u32, u32)> {
    let thumbnail = sharex_ui::file_thumbnail(path, width, height)?;
    let (w, h) = preview_size(thumbnail.width(), thumbnail.height(), width, height);
    // The shell fits the width only (a 4:3 picture comes back 250 x 188 for 250 x 150) and gives a file type's icon
    // square, so most thumbnails are shrunk here, with `CreatePreview`'s Mitchell cubic.
    let thumbnail = if (w, h) == thumbnail.dimensions() { thumbnail } else { crate::preview::resize_mitchell(&thumbnail, w, h) };
    Some(to_render_image(thumbnail))
}

impl HistoryView {
    pub(crate) fn image_settings(&self) -> ImageHistorySettings {
        match &self.kind {
            WindowSettings::Images(s) => s.clone(),
            WindowSettings::History(_) => ImageHistorySettings::default(),
        }
    }

    /// Filters the items and starts the grid over with them. Hiding missing files asks the disk about every item, which
    /// takes long on a share that is gone, so that is done in the background and the grid keeps its cards until then.
    pub(crate) fn apply_image_filter(&mut self, cx: &mut Context<Self>) {
        let settings = self.image_settings();
        let search = self.search.read(cx).value().to_string();
        let favorites = self.settings.favorites;
        let Some(grid) = self.grid.as_mut() else { return };
        let (guard, stop) = StopOnDrop::new();
        if !settings.filter_missing_files {
            let filtered = image_filter(&self.items, &search, &settings, favorites, &stop);
            return self.show_filtered(filtered, cx);
        }
        grid.filtering = Some(guard);
        let items = self.items.clone();
        let task = sharex_ui::large_stack::spawn("history-image-filter", move || image_filter(&items, &search, &settings, favorites, &stop));
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            let filtered = task.await.unwrap_or_else(|e| {
                log::error!("{e}");
                Vec::new()
            });
            let _ = this.update(cx, |this, cx| this.show_filtered(filtered, cx));
        }));
        cx.notify();
    }

    /// Starts the grid over with the items that passed the filter (`ResetLoadedEntries`).
    fn show_filtered(&mut self, filtered: Vec<usize>, cx: &mut Context<Self>) {
        self.cancel_marquee(cx);
        self.selection.clear();
        self.cursor = None;
        self.anchor = None;
        self.filtered = filtered;
        if let Some(grid) = self.grid.as_mut() {
            grid.filtering = None;
            for (_, thumb) in grid.thumbs.drain() {
                if let Thumb::Ready(img, _, _) = thumb {
                    self.stale_images.push(img);
                }
            }
            grid.queue.clear();
            grid.loaded_count = 0;
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.load_next_batch(cx);
        cx.notify();
    }

    /// Shows the next batch of items (`LoadNextBatch`).
    fn load_next_batch(&mut self, cx: &mut Context<Self>) {
        let batch = self.image_settings().max_item_count;
        let total = self.filtered.len();
        if let Some(grid) = self.grid.as_mut() {
            if grid.loaded_count < total {
                grid.loaded_count = if batch <= 0 { total } else { (grid.loaded_count + batch as usize).min(total) };
                cx.notify();
            }
        }
    }

    /// Queues the thumbnail of an item; `cards` starts the loads once it knows which items are in view.
    fn request_thumbnail(&mut self, item: &HistoryItem, source: Source, width: u32, height: u32) {
        let Some(grid) = self.grid.as_mut() else { return };
        if grid.thumbs.contains_key(&item.id) {
            return;
        }
        grid.last_request += 1;
        grid.thumbs.insert(item.id, Thumb::Loading(grid.last_request));
        grid.queue.push_back((item.id, grid.last_request, PathBuf::from(&item.file_path), source, width, height));
    }

    fn pump_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(grid) = self.grid.as_mut() else { return };
        while grid.in_flight < MAX_LOADS {
            let Some((id, request, path, source, w, h)) = grid.queue.pop_front() else { break };
            if !matches!(grid.thumbs.get(&id), Some(Thumb::Loading(r)) if *r == request) {
                continue;
            }
            // Items scrolled out of view before their turn are loaded when they come back.
            if !grid.visible.contains(&id) {
                grid.thumbs.remove(&id);
                continue;
            }
            grid.in_flight += 1;
            // Off the UI thread: the shell reads a file it has not seen before to make its thumbnail.
            let task = sharex_ui::large_stack::spawn_fallible("history-grid-thumb", move || {
                load_in_order(source, || load_shell_thumbnail(&path, w, h), || load_thumbnail(&path, w, h))
            });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(grid) = this.grid.as_mut() {
                        grid.in_flight -= 1;
                        // Only the load the item is still waiting for; a stale one releases its image.
                        let wanted = matches!(grid.thumbs.get(&id), Some(Thumb::Loading(r)) if *r == request);
                        match result {
                            Ok((img, w, h)) if wanted => {
                                grid.thumbs.insert(id, Thumb::Ready(img, w as f32, h as f32));
                            }
                            Ok((img, _, _)) => this.stale_images.push(img),
                            Err(_) if wanted => {
                                grid.thumbs.insert(id, Thumb::Failed);
                            }
                            Err(_) => {}
                        }
                    }
                    this.pump_thumbnails(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Drops the thumbnails out of view when there are too many.
    fn trim_thumbnails(&mut self) {
        let Some(grid) = self.grid.as_mut() else { return };
        if grid.thumbs.len() <= MAX_THUMBNAILS {
            return;
        }
        let visible = grid.visible.clone();
        let ids: Vec<i64> = grid.thumbs.keys().filter(|id| !visible.contains(id)).copied().collect();
        for id in ids {
            if let Some(Thumb::Ready(img, _, _)) = grid.thumbs.remove(&id) {
                self.stale_images.push(img);
            }
        }
    }

    /// Selects a card by its position among the shown items.
    fn select_card(&mut self, index: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(&item) = self.filtered.get(index) else { return };
        let id = self.items[item].id;
        if modifiers.shift && self.anchor.is_some() {
            let anchor = self.anchor.unwrap_or(index);
            let (a, b) = if anchor <= index { (anchor, index) } else { (index, anchor) };
            self.selection = (a..=b).map(|r| self.items[self.filtered[r]].id).collect();
        } else if sharex_ui::keys::ctrl_held(&modifiers) {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            self.anchor = Some(index);
        } else {
            self.selection.clear();
            self.selection.insert(id);
            self.anchor = Some(index);
        }
        self.cursor = Some(index);
        cx.notify();
    }

    /// The grid's viewport (the list without an always-expanded scroll bar's space) in the window, and where its cards
    /// are in it, as the last frame laid them out.
    fn grid_geometry(&self) -> Option<(gpui::Point<Pixels>, (f32, f32), GridGeometry)> {
        let grid = self.grid.as_ref()?;
        let state = self.scroll.0.borrow();
        let bounds = state.base_handle.bounds();
        let size = state.last_item_size.map_or(bounds.size, |s| s.item);
        let top = snap_offset(f32::from(state.base_handle.offset().y), self.scale_factor);
        let geometry = GridGeometry { card: grid.cards, columns: grid.columns, loaded: grid.loaded_count, top };
        Some((bounds.origin, (f32::from(size.width), f32::from(size.height)), geometry))
    }

    /// A left press on the grid (`OnMarqueePointerPressed`): one with no modifiers on empty space in the viewport, not on
    /// a card, while no dialog is over the window and there are cards, starts a marquee.
    fn marquee_press(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let busy = self.grid.as_ref().is_none_or(|g| g.marquee.is_some() || g.loaded_count == 0 || g.card_press);
        if busy || self.modal.is_some() || e.modifiers.modified() {
            return;
        }
        let Some((origin, viewport, _)) = self.grid_geometry() else { return };
        let point = (f32::from(e.position.x - origin.x), f32::from(e.position.y - origin.y));
        if !(point.0 >= 0.0 && point.1 >= 0.0 && point.0 < viewport.0 && point.1 < viewport.1) {
            return;
        }
        if let Some(grid) = self.grid.as_mut() {
            grid.marquee = Some(Marquee::new(point));
        }
        cx.notify();
    }

    /// A pointer move anywhere, inside the window or out of it while the button is held (`OnMarqueePointerMoved`). A move
    /// without the left button down means the window lost the pointer's capture before the release (`OnMarqueePointerCaptureLost`).
    pub(crate) fn marquee_moved(&mut self, position: gpui::Point<Pixels>, left_down: bool, cx: &mut Context<Self>) {
        if self.grid.as_ref().is_none_or(|g| g.marquee.is_none()) {
            return;
        }
        if !left_down {
            self.cancel_marquee(cx);
            return;
        }
        let Some((origin, viewport, _)) = self.grid_geometry() else { return };
        let point = (f32::from(position.x - origin.x), f32::from(position.y - origin.y));
        if let Some(marquee) = self.grid.as_mut().and_then(|g| g.marquee.as_mut())
            && marquee.moved(point, viewport)
        {
            cx.notify();
        }
    }

    /// The left button's release (`OnMarqueePointerReleased`): once the outline shows, every card it touches is selected
    /// and every other item deselected, and the selection's anchor is the first selected card.
    pub(crate) fn marquee_released(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(marquee) = self.grid.as_ref().and_then(|g| g.marquee) else { return };
        if marquee.shown
            && let Some((origin, viewport, geometry)) = self.grid_geometry()
        {
            let point = (f32::from(position.x - origin.x), f32::from(position.y - origin.y));
            let hits = marquee_area(marquee.start, point, viewport).map_or_else(Vec::new, |area| geometry.cards_in(area));
            self.selection = hits.iter().filter_map(|&i| self.filtered.get(i)).map(|&item| self.items[item].id).collect();
            self.anchor = hits.first().copied();
            // The first selected card is the primary item (`GetPrimaryItem`), as C# takes the first selected one.
            self.cursor = self.anchor;
        }
        self.cancel_marquee(cx);
    }

    /// Ends the marquee without changing the selection (`CancelMarquee`).
    pub(crate) fn cancel_marquee(&mut self, cx: &mut Context<Self>) {
        if self.grid.as_mut().and_then(|g| g.marquee.take()).is_some() {
            cx.notify();
        }
    }

    /// Whether the marquee's outline shows, so it has the pointer (`Pointer.Capture(ThumbnailRows)`) and no card is under it.
    fn marquee_shown(&self) -> bool {
        self.grid.as_ref().and_then(|g| g.marquee).is_some_and(|m| m.shown)
    }

    /// Arrow keys, Home and End in the grid (`OnWindowKeyDown`).
    pub(crate) fn move_card(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) -> bool {
        let Some(grid) = self.grid.as_ref() else { return false };
        let count = grid.loaded_count;
        if count == 0 {
            return false;
        }
        let columns = grid.columns.max(1) as isize;
        let first = self.filtered[..count].iter().position(|&i| self.selection.contains(&self.items[i].id));
        let current = key_start(first, self.cursor.filter(|&c| c < count), shift) as isize;
        let next = match key {
            "left" => current - 1,
            "right" => current + 1,
            "up" => current - columns,
            "down" => current + columns,
            "home" => 0,
            "end" => count as isize - 1,
            _ => return false,
        };
        let next = next.clamp(0, count as isize - 1) as usize;
        self.select_card(next, Modifiers { shift, ..Default::default() }, cx);
        self.scroll.scroll_to_item(next / columns as usize, ScrollStrategy::Nearest);
        true
    }

    /// Opens the primary item: images in the image viewer, text and video files with their application, other
    /// files after a confirmation (`OpenSelectedItem`).
    pub(crate) fn open_selected_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.primary_item() else { return };
        if !file_exists(&item.file_path) {
            return;
        }
        let path = item.file_path.clone();
        if is_image(&path) {
            if self.services.show_images.is_some() {
                self.show_selected_image(cx);
            } else {
                sharex_core::shell::open_path(std::path::Path::new(&path));
            }
        } else if is_text(&path) || is_video(&path) {
            sharex_core::shell::open_path(std::path::Path::new(&path));
        } else {
            self.confirm_open_file(path, window, cx);
        }
    }

    fn cards(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ring = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let p = Theme::get(cx).palette.clone();
        let settings = self.image_settings();
        let (tw, th) = (settings.thumbnail_size.width.max(32) as f32, settings.thumbnail_size.height.max(32) as f32);
        let header = settings.thumbnail_header_position;
        // Avalonia rounds each element on its own: the thumbnail's box (a `Width`/`Height`) and the name's line up to
        // device pixels, the card's margin and padding to the nearest (halves to even), so at 125% the 250x150 box is
        // 313x188 device pixels and the 4px margin 5 (#1087).
        let layout_scale = if self.scale_factor > 0.0 { self.scale_factor } else { 1.0 };
        let (box_w, box_h) = (round_up(tw, layout_scale), round_up(th, layout_scale));
        // The name's line: 18 at 100%, as it always was (Segoe UI's 17.3 rounded up), and the theme font's line rounded
        // up at other scales.
        let name_line = if layout_scale == 1.0 { 18.0 } else { let t = Theme::get(cx); round_up(t.font_size * t.line_height, layout_scale) };
        let card_edge = round(4.0, layout_scale);
        // The name and the thumbnail are a `StackPanel Spacing="3"`, whose offsets and height round as a whole.
        let shown = match header {
            HeaderPosition::Top => vec![name_line, box_h],
            HeaderPosition::Bottom => vec![box_h, name_line],
            HeaderPosition::None => vec![box_h],
        };
        let (gaps, stack_height) = sharex_ui::layout_round::stack(&shown, 3.0, layout_scale);
        let stack_gap = gaps.first().copied().unwrap_or(0.0);
        let scale = 1.0_f32.max(self.scale_factor);
        let card_border = sharex_ui::border::width_at(1.0, layout_scale);
        let card_height = stack_height + 2.0 * card_edge + 2.0 * card_border;
        // The pointer is the marquee's while its outline shows, so no card is under it.
        let marquee_shown = self.marquee_shown();
        if let Some(grid) = self.grid.as_mut() {
            grid.cards = CardGeometry { width: box_w + 2.0 * card_edge + 2.0 * card_border, height: card_height, margin: card_edge };
        }
        let (columns, loaded) = self.grid.as_ref().map(|g| (g.columns.max(1), g.loaded_count)).unwrap_or((1, 0));
        let rows = loaded.div_ceil(columns);
        // Load the next batch when the last row comes into view (`OnScrollChanged`, `CheckLoadMoreIfViewportNotFilled`).
        if settings.auto_load_more_items && range.end >= rows && loaded < self.filtered.len() {
            self.load_next_batch(cx);
        }
        let mut visible = HashSet::new();
        let mut out = Vec::new();
        for row in range {
            // Each row is a `ListBoxItem` (`ThumbnailRows`) as wide as the list, so a press anywhere on it, between the
            // cards or beside the last one, focuses the list.
            let mut line = sharex_ui::focus::list_item(div().w_full().flex());
            for index in row * columns..((row + 1) * columns).min(loaded) {
                let item = self.items[self.filtered[index]].clone();
                visible.insert(item.id);
                // The file is checked on disk only until the item has a thumbnail entry: one with no thumbnail to load
                // gets a failed entry, so a missing file (perhaps on a share that is gone) is not checked every frame.
                let requested = self.grid.as_ref().is_some_and(|g| g.thumbs.contains_key(&item.id));
                if !requested {
                    match thumbnail_source(&item.file_path, sharex_ui::FILE_THUMBNAILS, file_exists) {
                        Some(source) => {
                            let (w, h) = load_size(tw, th, scale);
                            self.request_thumbnail(&item, source, w, h);
                        }
                        None => {
                            if let Some(grid) = self.grid.as_mut() {
                                grid.thumbs.insert(item.id, Thumb::Failed);
                            }
                        }
                    }
                }
                let selected = self.selection.contains(&item.id);
                let thumb = self.grid.as_ref().and_then(|g| g.thumbs.get(&item.id));
                let video = is_video(&item.file_path);
                let play_icon = show_play_icon(&item.file_path, matches!(thumb, Some(Thumb::Ready(..))));
                let mut frame = div().w(px(box_w)).h(px(box_h)).relative().overflow_hidden().rounded(px(4.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center();
                frame = match thumb {
                    // `Stretch="Uniform" StretchDirection="DownOnly"`, centred on whole device pixels: a 199px wide
                    // thumbnail in a 250px box starts at 26, not 25. The reference's bitmaps are 96 DPI, so a pixel
                    // of the thumbnail is a layout unit before it is fitted, at any scaling.
                    Some(Thumb::Ready(img, w, h)) => {
                        let fit = (tw / w).min(th / h).min(1.0);
                        let (w, h) = (w * fit, h * fit);
                        frame.child(
                            gpui::img(gpui::ImageSource::Render(img.clone()))
                                .absolute()
                                .left(px(centered_offset(box_w, w, self.scale_factor)))
                                .top(px(centered_offset(box_h, h, self.scale_factor)))
                                .w(px(w))
                                .h(px(h))
                                .object_fit(gpui::ObjectFit::Fill),
                        )
                    }
                    other => {
                        let loading = matches!(other, Some(Thumb::Loading(_)));
                        frame.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(6.0))
                                .child(icon(if video { i::FILE_VIDEO } else { i::IMAGE }, 30.0, p.text_secondary))
                                .when(loading, |d| d.child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(s::HistoryWindows_Loading)))),
                        )
                    }
                };
                if play_icon {
                    frame = frame.child(
                        div()
                            .absolute()
                            .left(px(centered_offset(box_w, PLAY_ICON_SIZE, self.scale_factor)))
                            .top(px(centered_offset(box_h, PLAY_ICON_SIZE, self.scale_factor)))
                            .size(px(PLAY_ICON_SIZE))
                            .rounded(px(PLAY_ICON_SIZE / 2.0))
                            .bg(hsla(Rgba8::argb(PLAY_ICON_BACKGROUND)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(i::PLAY, PLAY_GLYPH_SIZE, Rgba8::argb(PLAY_GLYPH_COLOR))),
                    );
                }
                if item.favorite() {
                    frame = frame.child(div().absolute().top(px(6.0)).right(px(6.0)).child(icon(i::STAR, 14.0, p.accent_icon)));
                }
                let name = || {
                    div()
                        .w(px(box_w))
                        .h(px(name_line))
                        .text_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(p.text))
                        .child(item.file_name.clone())
                };
                let hover_bg = hsla(p.control_background_hover);
                let accent_border = hsla(p.accent_border);
                // Keyed by card index, as the card elements are; the window's pointer state ([`HistoryView::pointer`]).
                let key: gpui::SharedString = index.to_string().into();
                let pointer_over = !marquee_shown && self.pointer.as_ref().is_some_and(|pointer| sharex_ui::list_item::is_pointer_over(&key, pointer, window, cx));
                let a11y = crate::history_window::item_a11y(&item, index, selected, self.cursor == Some(index));
                let card = sharex_ui::a11y::on_focus_request(a11y.apply(div().id(("card", index))), {
                    let view = cx.entity().downgrade();
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.focus_item(index, window, cx));
                    }
                })
                    .m(px(card_edge))
                    .p(px(card_edge))
                    .rounded(px(6.0))
                    .scaled_border(1.0)
                    .border_color(hsla(if selected { p.accent_border } else { p.border }))
                    .bg(hsla(if selected { p.control_background_hover } else { p.control_background }))
                    // `Border.thumbnail-card:pointerover`, which a key press doesn't drop and a press held on another card
                    // holds off.
                    .when(pointer_over, |d| d.bg(hover_bg).border_color(accent_border))
                    .relative()
                    .children(self.pointer.as_ref().map(|pointer| sharex_ui::list_item::pointer_area(key, pointer)))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .h(px(card_height))
                    .when(header == HeaderPosition::Top, |d| d.child(name()))
                    .child(frame.when(header == HeaderPosition::Top, |d| d.mt(px(stack_gap))))
                    .when(header == HeaderPosition::Bottom, |d| d.child(name().mt(px(stack_gap))))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            sharex_ui::focus::list_clicked(&this.list_focus, index, this.cursor, window, cx);
                            this.popup = None;
                            if let Some(g) = this.grid.as_mut() {
                                g.suppress_open = sharex_ui::keys::ctrl_held(&e.modifiers) || e.modifiers.shift;
                                g.card_press = true;
                            }
                            this.select_card(index, e.modifiers, cx);
                            this.file_drag.press(e.position);
                        }),
                    )
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                        // A press that became a drag is not a click (`wasDragging`).
                        let suppress = this.grid.as_ref().is_some_and(|g| g.suppress_open) || this.file_drag.passed();
                        if !suppress && e.click_count() == 1 {
                            this.open_selected_item(window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            sharex_ui::focus::list_clicked(&this.list_focus, index, this.cursor, window, cx);
                            // The list can have become shorter since this card was drawn.
                            let id = this.filtered.get(index).map(|&i| this.items[i].id);
                            if id.is_some_and(|id| !this.selection.contains(&id)) {
                                this.select_card(index, Modifiers::default(), cx);
                            }
                            this.open_context_menu(e.position, cx);
                        }),
                    );
                line = line.child(card);
            }
            // `ThumbnailRows` is a `ListBox` of rows: Tab into it shows the adorner on the row with the keyboard's card.
            let cursor_row = sharex_ui::focus::keyboard_item(self.cursor, loaded).map(|c| c / columns);
            out.push(line.when(ring && cursor_row == Some(row), |d| d.relative().child(sharex_ui::combo::focus_ring(&p))).into_any_element());
        }
        // GPUI lays out the first row alone to measure it before the rows in view, so this frame's items add up.
        if let Some(grid) = self.grid.as_mut() {
            grid.visible.extend(visible);
        }
        self.pump_thumbnails(cx);
        out
    }

    /// The Image history window's content: the toolbar and the thumbnail grid.
    pub(crate) fn image_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        self.scale_factor = window.scale_factor();
        // Trimmed by every item the last frame laid out, then counted again for this one.
        self.trim_thumbnails();
        if let Some(grid) = self.grid.as_mut() {
            grid.visible.clear();
            // GPUI tells nothing when the window loses the pointer's capture; another window taking the foreground
            // during the drag takes it (`OnMarqueePointerCaptureLost`).
            if !window.is_window_active() {
                grid.marquee = None;
            }
        }
        let settings = self.image_settings();
        let tw = settings.thumbnail_size.width.max(32) as f32;
        // The grid is inside the window's 6px margin; a card is the thumbnail plus its chrome.
        let width = f32::from(window.viewport_size().width) - 12.0 - sharex_ui::scroll_bar::reserved_width(&self.scroll, cx);
        let columns = ((width / (tw + CARD_CHROME)).floor() as usize).max(1);
        let loaded = match self.grid.as_mut() {
            Some(g) => {
                g.columns = columns;
                g.loaded_count
            }
            None => 0,
        };
        let rows = loaded.div_ceil(columns);
        // The docked toolbar: padding 8 above and below a 40px search box, and its 1px bottom border.
        let scale = window.scale_factor();
        let toolbar_height = 2.0 * round(8.0, scale) + round_up(40.0, scale) + sharex_ui::border::width_at(1.0, scale);
        let list = uniform_list("image-history", rows, cx.processor(|this, range, window, cx| this.cards(range, window, cx))).track_scroll(&self.scroll).size_full();
        let list = sharex_ui::scroll_bar::reserve(list, &self.scroll, cx);
        let empty_text = if self.items.is_empty() { tr(s::HistoryWindows_No_image_history_items) } else { tr(s::ImageHistoryWindow_NoItemsMatchCurrentFilter) };
        let loading = !self.loaded || (self.filtered.is_empty() && self.grid.as_ref().is_some_and(|g| g.filtering.is_some()));
        let empty = !loading && self.filtered.is_empty();
        // `MarqueeOutline`: a 1px accent border with no fill or rounding, over the viewport's area it covers.
        let outline = self.grid.as_ref().and_then(|g| g.marquee).filter(|m| m.shown).and_then(|m| m.area).map(|area| {
            div().absolute().left(px(area.x)).top(px(area.y)).w(px(area.w)).h(px(area.h)).scaled_border(1.0).border_color(hsla(p.accent_border))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().px(px(round(10.0, scale))).child(self.toolbar(cx)))
            .child(
                // One list of cards for screen readers; the rows are layout only.
                sharex_ui::a11y::list_box(div().id("image-grid"), loaded)
                    .map(|d| sharex_ui::focus::list_area(d, &self.list_focus))
                    .flex_1()
                    .min_h_0()
                    // `Margin="6"` in the row under the toolbar: the top edge rounds from where the row starts.
                    .m(px(round(6.0, scale)))
                    .mt(px(sharex_ui::layout_round::margin_at(toolbar_height, 6.0, scale)))
                    .relative()
                    // A card marks the press on the way back up; the grid then reads it (`thumbnail-card` ancestors).
                    .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, _| {
                        if let Some(g) = this.grid.as_mut() {
                            g.card_press = false;
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.marquee_press(e, cx)))
                    .child(list)
                    .child(sharex_ui::scroll_bar::vertical(&self.scroll))
                    .children(outline)
                    .children(self.pointer.as_ref().map(sharex_ui::list_item::exit_tracker))
                    .when(loading, |d| d.child(empty_state(i::LOADING, 44.0, p.accent_icon, tr(s::HistoryWindows_Loading), &p)))
                    .when(empty, |d| d.child(empty_state(i::IMAGES, 44.0, p.text_secondary, empty_text, &p))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shift_arrow_goes_on_from_the_last_card() {
        // Cards 3 to 5 selected from 3 with Shift+Right: the next one reaches 6.
        assert_eq!(key_start(Some(3), Some(5), true), 5);
        assert_eq!(key_start(Some(3), Some(5), false), 3);
        assert_eq!(key_start(None, None, true), 0);
        assert_eq!(key_start(Some(2), None, true), 2);
    }

    #[test]
    fn filter() {
        let items = vec![
            HistoryItem { file_name: "a.png".into(), file_path: "C:\\a.png".into(), ..Default::default() },
            HistoryItem { file_name: "b.txt".into(), file_path: "C:\\b.txt".into(), ..Default::default() },
            HistoryItem { file_name: "c.png".into(), ..Default::default() },
        ];
        let mut s = ImageHistorySettings::default();
        let stop = AtomicBool::new(false);
        assert_eq!(image_filter(&items, "", &s, false, &stop), vec![0]);
        s.image_only = false;
        assert_eq!(image_filter(&items, "", &s, false, &stop), vec![0, 1]);
        assert_eq!(image_filter(&items, " b ", &s, false, &stop), vec![1]);
        stop.store(true, Ordering::Relaxed);
        assert_eq!(image_filter(&items, "", &s, false, &stop), Vec::<usize>::new());
    }

    const SHELL_THEN_DECODE: Source = Source { shell: true, decode: true };
    const SHELL_ONLY: Source = Source { shell: true, decode: false };
    const DECODE_ONLY: Source = Source { shell: false, decode: true };

    #[test]
    fn with_shell_thumbnails_every_file_on_disk_asks_the_shell_first() {
        let on_disk = |_: &str| true;
        assert_eq!(thumbnail_source("C:\\a.png", true, on_disk), Some(SHELL_THEN_DECODE));
        assert_eq!(thumbnail_source("C:\\photo.JPG", true, on_disk), Some(SHELL_THEN_DECODE));
        // A video file is never decoded; a text file or a zip shows the shell's icon, else the placeholder.
        assert_eq!(thumbnail_source("C:\\clip.mp4", true, on_disk), Some(SHELL_ONLY));
        assert_eq!(thumbnail_source("C:\\notes.txt", true, on_disk), Some(SHELL_ONLY));
        assert_eq!(thumbnail_source("C:\\files.zip", true, on_disk), Some(SHELL_ONLY));
        assert_eq!(thumbnail_source("", true, on_disk), None);
        assert_eq!(thumbnail_source("  ", true, on_disk), None);
        // `LoadAsync` loads nothing for a missing file.
        assert_eq!(thumbnail_source("C:\\a.png", true, |_| false), None);
        assert_eq!(thumbnail_source("C:\\notes.txt", true, |_| false), None);
    }

    #[test]
    fn without_shell_thumbnails_only_images_are_decoded() {
        let on_disk = |_: &str| true;
        assert_eq!(thumbnail_source("/home/me/a.png", false, on_disk), Some(DECODE_ONLY));
        assert_eq!(thumbnail_source("/home/me/clip.WEBM", false, on_disk), None);
        assert_eq!(thumbnail_source("/home/me/notes.txt", false, on_disk), None);
        assert_eq!(thumbnail_source("/home/me/a.png", false, |_| false), None);
    }

    #[test]
    fn the_shell_comes_first_and_decoding_only_when_it_gives_nothing() {
        let decode_called = std::cell::Cell::new(false);
        let decode = || {
            decode_called.set(true);
            Ok("decoded")
        };
        assert_eq!(load_in_order(SHELL_THEN_DECODE, || Some("shell"), decode).unwrap(), "shell");
        assert!(!decode_called.get());
        assert_eq!(load_in_order(SHELL_THEN_DECODE, || None, decode).unwrap(), "decoded");
        assert!(decode_called.get());
        // A video or another file with no shell thumbnail keeps the placeholder.
        assert!(load_in_order(SHELL_ONLY, || None::<&str>, || Ok("decoded")).is_err());
        // Without shell thumbnails the shell is not asked.
        let not_asked = || -> Option<&str> { panic!("asked the shell") };
        assert_eq!(load_in_order(DECODE_ONLY, not_asked, || Ok("decoded")).unwrap(), "decoded");
        assert!(load_in_order(SHELL_THEN_DECODE, || None::<&str>, || anyhow::bail!("not an image")).is_err());
    }

    /// Times the two ways a thumbnail loads, on each file in `SHAREX_THUMBNAIL_FILE` (separated by `;`) at the
    /// default 250 x 150, and prints the size the shell returned before it is fitted (`cargo test -p
    /// sharex-history-ui -- --ignored --nocapture thumbnail_load_timing`).
    #[test]
    #[ignore]
    fn thumbnail_load_timing() {
        let files = std::env::var("SHAREX_THUMBNAIL_FILE").expect("SHAREX_THUMBNAIL_FILE");
        for path in files.split(';').map(std::path::PathBuf::from) {
            for run in 0..3 {
                let start = std::time::Instant::now();
                let raw = sharex_ui::file_thumbnail(&path, 250, 150).map(|i| i.dimensions());
                let raw_time = start.elapsed();
                let start = std::time::Instant::now();
                let shell = load_shell_thumbnail(&path, 250, 150).map(|(_, w, h)| (w, h));
                let shell_time = start.elapsed();
                let start = std::time::Instant::now();
                let decoded = load_thumbnail(&path, 250, 150).ok().map(|(_, w, h)| (w, h));
                println!(
                    "{} run {run}: shell raw {raw:?} in {raw_time:?}, fitted {shell:?} in {shell_time:?}, decoded {decoded:?} in {:?}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    start.elapsed()
                );
            }
        }
    }

    #[test]
    fn the_marquee_shows_after_five_pixels_on_either_axis() {
        assert!(!marquee_passed((10.0, 10.0), (14.9, 14.9)));
        assert!(marquee_passed((10.0, 10.0), (15.0, 10.0)));
        assert!(marquee_passed((10.0, 10.0), (10.0, 5.0)));
        let mut m = Marquee::new((10.0, 10.0));
        assert!(!m.moved((13.0, 12.0), (500.0, 400.0)));
        assert!(!m.shown);
        assert!(m.moved((40.0, 30.0), (500.0, 400.0)));
        assert_eq!(m.area, Some(Area { x: 10.0, y: 10.0, w: 30.0, h: 20.0 }));
        // Once shown it follows every move, back inside the threshold too.
        assert!(m.moved((12.0, 11.0), (500.0, 400.0)));
        assert_eq!(m.area, Some(Area { x: 10.0, y: 10.0, w: 2.0, h: 1.0 }));
        assert!(!m.moved((12.0, 11.0), (500.0, 400.0)), "the same move changes nothing");
    }

    #[test]
    fn the_marquee_area_is_clipped_to_the_viewport() {
        let viewport = (300.0, 200.0);
        // Dragged up and left past the viewport's top left corner.
        assert_eq!(marquee_area((50.0, 60.0), (-20.0, -30.0), viewport), Some(Area { x: 0.0, y: 0.0, w: 50.0, h: 60.0 }));
        // Down and right past the bottom right corner, out of the window.
        assert_eq!(marquee_area((250.0, 150.0), (900.0, 700.0), viewport), Some(Area { x: 250.0, y: 150.0, w: 50.0, h: 50.0 }));
        // A straight line has no area: Avalonia's `Intersect` gives the empty rectangle.
        assert_eq!(marquee_area((50.0, 60.0), (50.0, 120.0), viewport), None);
    }

    #[test]
    fn rects_intersect_by_more_than_an_edge() {
        let a = Area { x: 0.0, y: 0.0, w: 10.0, h: 10.0 };
        assert!(a.intersects(&Area { x: 9.0, y: 9.0, w: 5.0, h: 5.0 }));
        assert!(!a.intersects(&Area { x: 10.0, y: 0.0, w: 5.0, h: 5.0 }), "touching edges");
        assert_eq!(a.intersect(&Area { x: 10.0, y: 0.0, w: 5.0, h: 5.0 }), None);
    }

    /// Cards 268 x 192 with a 4px margin, three to a row: the default 250 x 150 thumbnail at 100%.
    fn geometry(loaded: usize, top: f32) -> GridGeometry {
        GridGeometry { card: CardGeometry { width: 268.0, height: 192.0, margin: 4.0 }, columns: 3, loaded, top }
    }

    #[test]
    fn cards_follow_the_row_geometry() {
        let g = geometry(10, 0.0);
        assert_eq!(g.card(0), Area { x: 4.0, y: 4.0, w: 268.0, h: 192.0 });
        assert_eq!(g.card(4), Area { x: 280.0, y: 204.0, w: 268.0, h: 192.0 });
        // Scrolled down by 150: the second row starts 50 below the viewport's top.
        assert_eq!(geometry(10, -150.0).card(3).y, 54.0);
    }

    #[test]
    fn the_scroll_offset_snaps_as_the_list_lays_out_its_rows() {
        assert_eq!(snap_offset(-150.4, 1.0), -150.0);
        assert_eq!(snap_offset(-150.6, 1.0), -151.0);
        // Halves go toward zero.
        assert_eq!(snap_offset(-150.5, 1.0), -150.0);
        assert_eq!(snap_offset(-8.0, 1.25), -8.0);
        // -12.5 device pixels at 125%: -12.
        assert_eq!(snap_offset(-10.0, 1.25), -9.6);
        assert_eq!(snap_offset(-10.3, 1.25), -10.4);
        assert_eq!(snap_offset(-3.0, 0.0), -3.0);
    }

    #[test]
    fn the_marquee_selects_every_card_it_touches() {
        let g = geometry(10, 0.0);
        // From the gap between the first two rows across into the second row's first two cards.
        assert_eq!(g.cards_in(Area { x: 100.0, y: 198.0, w: 200.0, h: 20.0 }), vec![3, 4]);
        // Touching a card's edge only selects nothing.
        assert_eq!(g.cards_in(Area { x: 272.0, y: 0.0, w: 8.0, h: 400.0 }), Vec::<usize>::new());
        // Over the last row's empty end.
        assert_eq!(g.cards_in(Area { x: 300.0, y: 610.0, w: 400.0, h: 100.0 }), Vec::<usize>::new());
        // Scrolled: rows above the viewport aren't in reach.
        let scrolled = geometry(10, -400.0);
        assert_eq!(scrolled.cards_in(Area { x: 0.0, y: 0.0, w: 10.0, h: 10.0 }), vec![6]);
        assert_eq!(scrolled.cards_in(Area { x: 0.0, y: 0.0, w: 900.0, h: 300.0 }), vec![6, 7, 8, 9]);
    }

    #[test]
    fn play_icon_shows_over_a_video_thumbnail_only() {
        assert!(show_play_icon("C:\\clip.mp4", true));
        // No thumbnail yet, or none on this system: the video placeholder shows without the play icon.
        assert!(!show_play_icon("C:\\clip.mp4", false));
        assert!(!show_play_icon("C:\\a.png", true));
        assert!(!show_play_icon("", true));
    }

    #[test]
    fn load_size_is_rounded_up_at_the_scaling_above_one() {
        assert_eq!(load_size(200.0, 150.0, 1.0), (200, 150));
        assert_eq!(load_size(200.0, 150.0, 0.5), (200, 150));
        assert_eq!(load_size(200.0, 150.0, f32::NAN), (200, 150));
        assert_eq!(load_size(200.0, 150.0, 1.25), (250, 188));
        assert_eq!(load_size(201.0, 151.0, 1.5), (302, 227));
    }

    #[test]
    fn preview_size_fits_without_enlarging() {
        // A landscape video at 16:9 in a 200 x 150 box.
        assert_eq!(preview_size(256, 144, 200, 150), (200, 112));
        // The shell can return a portrait thumbnail larger than asked.
        assert_eq!(preview_size(113, 200, 200, 150), (85, 150));
        assert_eq!(preview_size(100, 50, 200, 150), (100, 50));
        // Half to even: 2.5 -> 2.
        assert_eq!(preview_size(10, 5, 5, 5), (5, 2));
        assert_eq!(preview_size(0, 10, 200, 150), (1, 1));
    }

    #[test]
    fn thumbnails_and_the_play_icon_are_centred_on_whole_pixels() {
        assert_eq!(centered_offset(200.0, PLAY_ICON_SIZE, 1.0), 75.0);
        assert_eq!(centered_offset(150.0, PLAY_ICON_SIZE, 1.0), 50.0);
        // 23.5 rounds half to even.
        assert_eq!(centered_offset(97.0, PLAY_ICON_SIZE, 1.0), 24.0);
        assert!((centered_offset(97.0, PLAY_ICON_SIZE, 1.5) - 35.0 / 1.5).abs() < 1e-4);
        // A 4:3 video's shell thumbnail (250 x 188, fitted to 199 x 150) in the 250 x 150 box, as the reference
        // places it.
        assert_eq!(centered_offset(250.0, 199.0, 1.0), 26.0);
        assert_eq!(centered_offset(250.0, 85.0, 1.0), 82.0);
        // At 125% (#1087): a 111px high thumbnail is 138.75 device pixels, centred as 139 in the 188 pixel box (150
        // rounded up): 24.5, to even 24, as measured on the reference.
        assert!((centered_offset(188.0 / 1.25, 111.0, 1.25) * 1.25 - 24.0).abs() < 1e-4);
        // A half pixel that the f32 round trip would nudge below .5 at 175%: (188 - 121) / 2 = 33.5, to even 34.
        assert!((centered_offset(188.0 / 1.75, 121.0 / 1.75, 1.75) * 1.75 - 34.0).abs() < 1e-3);
    }
}
