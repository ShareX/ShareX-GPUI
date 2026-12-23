//! The image viewer's logic without a window (`ImageViewerViewModel` and the zoom of `ImageViewerWindow`): which images
//! it goes through and which one shows, the status text, where the image sits on the screen and how the zoom moves it.

use sharex_core::files::is_image_file;
use std::path::{Path, PathBuf};

/// `MinZoom`, `MaxZoom` and `ZoomFactor`: one wheel notch with Ctrl scales by 1.2, between 10% and 1000% of the size
/// the image is laid out at.
pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 10.0;
pub const ZOOM_FACTOR: f32 = 1.2;

/// `UpdateStatus` shortens a file name longer than this to its first 125 characters and "...".
const MAX_NAME_CHARS: usize = 128;

/// The images the viewer goes through and the one it is on (`_images`, `_currentImageIndex`). Empty for an image from
/// memory, which has nothing to go to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub images: Vec<PathBuf>,
    /// The ends stop: `SupportWrap` is never set.
    pub index: usize,
}

impl Playlist {
    /// `LoadFile`: every image file in the file's folder, in the order the folder lists them
    /// (`Directory.GetFiles`), on the file; just the file when the folder cannot be read or does not list it. `None`
    /// when the file is missing or not an image file.
    pub fn from_file(path: &Path) -> Option<Self> {
        if !path.is_file() || !is_image_file(path) {
            return None;
        }
        let listed = path.parent().filter(|d| !d.as_os_str().is_empty()).and_then(|d| folder_images(d).ok());
        Some(Self::on_file(listed.unwrap_or_default(), path))
    }

    /// The listed images (all in `path`'s folder), on `path`, found by its name without case as
    /// `StringComparison.OrdinalIgnoreCase` does, or just `path` when the list does not have it.
    pub fn on_file(listed: Vec<PathBuf>, path: &Path) -> Self {
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let target = name(path);
        match listed.iter().position(|p| target.is_some() && name(p) == target) {
            Some(index) => Self { images: listed, index },
            None => Self { images: vec![path.to_path_buf()], index: 0 },
        }
    }

    /// `LoadFiles`: the files that exist and are image files, on the selected one; when it is left out, on the
    /// selected index, within the list. `None` when no file is left.
    pub fn from_files(paths: &[PathBuf], selected: usize, exists: impl Fn(&Path) -> bool) -> Option<Self> {
        let mut images = Vec::new();
        let mut kept_selected = None;
        for (i, path) in paths.iter().enumerate() {
            if !exists(path) || !is_image_file(path) {
                continue;
            }
            if i == selected {
                kept_selected = Some(images.len());
            }
            images.push(path.clone());
        }
        if images.is_empty() {
            return None;
        }
        let index = kept_selected.unwrap_or_else(|| selected.min(images.len() - 1));
        Some(Self { images, index })
    }

    pub fn current(&self) -> Option<&Path> {
        self.images.get(self.index).map(PathBuf::as_path)
    }

    /// `CanNavigate`: more than one image.
    pub fn can_navigate(&self) -> bool {
        self.images.len() > 1
    }

    /// `CanNavigateLeft`.
    pub fn can_go_left(&self) -> bool {
        self.can_navigate() && self.index > 0
    }

    /// `CanNavigateRight`.
    pub fn can_go_right(&self) -> bool {
        self.can_navigate() && self.index + 1 < self.images.len()
    }

    /// The index `Navigate(offset)` goes to, stopping at the ends; `None` when it stays.
    pub fn target(&self, offset: isize) -> Option<usize> {
        if !self.can_navigate() {
            return None;
        }
        let len = self.images.len() as isize;
        let next = self.index as isize + offset;
        let next = next.clamp(0, len - 1) as usize;
        (next != self.index).then_some(next)
    }

    /// The "3 / 10" part of the status (`CanNavigate`).
    pub fn position(&self) -> Option<(usize, usize)> {
        self.can_navigate().then_some((self.index + 1, self.images.len()))
    }
}

/// The image files of a folder, in the order it lists them (`Directory.GetFiles(folder).Where(IsImageFile)`).
pub fn folder_images(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut images = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if is_image_file(&path) && path.is_file() {
            images.push(path);
        }
    }
    Ok(images)
}

/// `UpdateStatus`: "3 / 10  |  name.png  |  1920 × 1080", each part only when there is one. The name is the last part
/// of the path or the display name, shortened past 128 characters.
pub fn status_text(position: Option<(usize, usize)>, name: Option<&str>, size: Option<(u32, u32)>) -> String {
    let mut parts = Vec::new();
    if let Some((n, total)) = position {
        parts.push(format!("{n} / {total}"));
    }
    if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
        let file_name = file_name(name);
        parts.push(if file_name.chars().count() > MAX_NAME_CHARS {
            format!("{}...", file_name.chars().take(MAX_NAME_CHARS - 3).collect::<String>())
        } else {
            file_name.to_string()
        });
    }
    if let Some((w, h)) = size {
        parts.push(format!("{w} × {h}"));
    }
    parts.join("  |  ")
}

/// `Path.GetFileName`: the last part of the path.
fn file_name(path: &str) -> std::borrow::Cow<'_, str> {
    Path::new(path).file_name().map_or(path.into(), |n| n.to_string_lossy())
}

/// The image's `MatrixTransform`, around its top left corner (`RenderTransformOrigin="0,0"`): the scale, and the
/// offset in DIPs from where the layout puts it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub scale: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for Zoom {
    /// `Matrix.Identity`.
    fn default() -> Self {
        Self { scale: 1.0, x: 0.0, y: 0.0 }
    }
}

impl Zoom {
    /// `OnPreviewPointerWheelChanged` with Ctrl: scales by 1.2 per notch (`Math.Pow(ZoomFactor, e.Delta.Y)`), within
    /// 10% and 1000%, keeping the image's point under the pointer where it is. `pointer` is relative to the image's
    /// laid out top left corner, in DIPs.
    pub fn zoomed(self, notches: f32, pointer: (f32, f32)) -> Self {
        let scale = (self.scale * ZOOM_FACTOR.powf(notches)).clamp(MIN_ZOOM, MAX_ZOOM);
        // `e.GetPosition(previewImage)`: the pointer in the image's own coordinates, before the transform.
        let local = ((pointer.0 - self.x) / self.scale, (pointer.1 - self.y) / self.scale);
        Self { scale, x: self.x + local.0 * (self.scale - scale), y: self.y + local.1 * (self.scale - scale) }
    }
}

/// The size an image is laid out at on the screen (`Stretch="Uniform" StretchDirection="DownOnly"`): as large as fits,
/// never larger than the image, one pixel to a 96 DPI unit as Avalonia sizes a bitmap.
pub fn fit_down_only(image: (u32, u32), area: (f32, f32)) -> (f32, f32) {
    let (w, h) = image;
    if w == 0 || h == 0 {
        return (0.0, 0.0);
    }
    let scale = (area.0 / w as f32).min(area.1 / h as f32).clamp(0.0, 1.0);
    (w as f32 * scale, h as f32 * scale)
}

/// Where an image `size` long is laid out in a `space` long area (`HorizontalAlignment="Center"`): centred, starting
/// on the device pixel Avalonia's layout rounding puts it on (rounded half to even), and ending on the nearest whole
/// one, where the reference keeps the fractional size and blends the far edge. Returns the start and the length, in DIPs.
pub fn centred(space: f32, size: f32, scale_factor: f32) -> (f32, f32) {
    centred_from(0.0, space, size, scale_factor)
}

/// [`centred`] in an area that starts at `origin` in the window, whose rounding is of the place in the window. Returns
/// the start relative to the area.
pub fn centred_from(origin: f32, space: f32, size: f32, scale_factor: f32) -> (f32, f32) {
    let s = if scale_factor > 0.0 { scale_factor } else { 1.0 };
    let first = ((origin + (space - size) / 2.0) * s).round_ties_even();
    let last = (first + size * s).round_ties_even();
    (first / s - origin, (last - first) / s)
}

/// The device pixels a still image is drawn from for `shown` device pixels on screen: as many as it covers, so the GPU
/// does not shrink it, but never more than the image, so a zoom past 100% stretches it, and never more than a GPU
/// texture holds (16384 a side) or than [`MAX_TEXTURE_PIXELS`].
pub fn texture_size(image: (u32, u32), shown: (f32, f32)) -> (u32, u32) {
    let (iw, ih) = (image.0.max(1), image.1.max(1));
    let (mut w, mut h) = ((shown.0.round().max(1.0) as u32).min(iw), (shown.1.round().max(1.0) as u32).min(ih));
    // Shrink whichever is larger to the limits, keeping the image's aspect ratio.
    let side = (MAX_TEXTURE_SIDE as f64 / w.max(h) as f64).min(1.0);
    let area = ((MAX_TEXTURE_PIXELS as f64) / (w as f64 * h as f64)).sqrt().min(1.0);
    let k = side.min(area);
    if k < 1.0 {
        w = ((w as f64 * k).floor() as u32).max(1);
        h = ((h as f64 * k).floor() as u32).max(1);
    }
    (w, h)
}

/// The largest side of a GPU texture (`D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION`, which GPUI's atlas keeps to).
pub const MAX_TEXTURE_SIDE: u32 = 16384;
/// At most 64 million pixels (256 MB) in one texture, so a huge image zoomed in does not take all the GPU's memory.
pub const MAX_TEXTURE_PIXELS: u64 = 64 * 1024 * 1024;

/// What one press of a mouse button on the image area does (`OnPreviewPointerReleased`, by the button that started
/// the press).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressAction {
    Close,
    ResetZoom,
}

pub fn press_action(button: gpui::MouseButton) -> Option<PressAction> {
    match button {
        gpui::MouseButton::Left | gpui::MouseButton::Right => Some(PressAction::Close),
        gpui::MouseButton::Middle => Some(PressAction::ResetZoom),
        _ => None,
    }
}

/// What a key does (`OnKeyDown`, whatever modifiers are held).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Previous,
    Next,
    Close,
}

pub fn key_action(key: &str) -> Option<KeyAction> {
    match key {
        "left" => Some(KeyAction::Previous),
        "right" => Some(KeyAction::Next),
        "escape" | "enter" | "space" => Some(KeyAction::Close),
        _ => None,
    }
}

/// What a wheel turn without Ctrl does: up goes to the previous image and down to the next, when there is one.
pub fn wheel_navigation(notches: f32, playlist: &Playlist) -> Option<isize> {
    if notches > 0.0 && playlist.can_go_left() {
        Some(-1)
    } else if notches < 0.0 && playlist.can_go_right() {
        Some(1)
    } else {
        None
    }
}

/// Avalonia's `PointerWheelEventArgs.Delta.Y` from GPUI's wheel delta: a notch is 1. GPUI gives lines (a notch times
/// the system's lines per notch, `lines_per_notch`) for a wheel and pixels for a touchpad, where `line_height` pixels
/// count as a line.
pub fn wheel_notches(delta: gpui::ScrollDelta, lines_per_notch: f32, line_height: f32) -> f32 {
    let per_notch = if lines_per_notch > 0.0 { lines_per_notch } else { 1.0 };
    match delta {
        gpui::ScrollDelta::Lines(l) => l.y / per_notch,
        gpui::ScrollDelta::Pages(p) => p.y,
        gpui::ScrollDelta::Pixels(p) => f32::from(p.y) / line_height.max(1.0) / per_notch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, MouseButton, ScrollDelta};

    fn list(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn from_files_keeps_existing_images_on_the_selected_one() {
        let paths = list(&["a.png", "b.txt", "c.jpg", "gone.png", "d.gif"]);
        let exists = |p: &Path| p != Path::new("gone.png");
        let p = Playlist::from_files(&paths, 2, exists).unwrap();
        assert_eq!(p.images, list(&["a.png", "c.jpg", "d.gif"]));
        assert_eq!(p.index, 1);
        // The selected file is left out: the selected index, within the list.
        assert_eq!(Playlist::from_files(&paths, 3, exists).unwrap().index, 2);
        assert_eq!(Playlist::from_files(&paths, 1, exists).unwrap().index, 1);
        assert_eq!(Playlist::from_files(&paths, 0, exists).unwrap().index, 0);
        assert!(Playlist::from_files(&list(&["a.txt", "gone.png"]), 0, exists).is_none());
        assert!(Playlist::from_files(&[], 0, exists).is_none());
    }

    #[test]
    fn on_file_finds_the_file_without_case() {
        let listed = list(&["/f/A.png", "/f/b.png", "/f/c.png"]);
        let p = Playlist::on_file(listed.clone(), Path::new("/f/B.PNG"));
        assert_eq!((p.images.len(), p.index), (3, 1));
        let p = Playlist::on_file(listed, Path::new("/f/x.png"));
        assert_eq!(p.images, list(&["/f/x.png"]));
        assert_eq!(p.index, 0);
    }

    #[test]
    fn from_file_lists_the_folder() {
        let dir = sharex_test_support::temp_path("viewer");
        std::fs::create_dir_all(dir.join("sub.png")).unwrap();
        for name in ["one.png", "two.jpg", "notes.txt"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let p = Playlist::from_file(&dir.join("two.jpg")).unwrap();
        let mut names: Vec<_> = p.images.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(p.current(), Some(dir.join("two.jpg").as_path()));
        names.sort();
        // Not the text file, nor the folder named like an image.
        assert_eq!(names, ["one.png", "two.jpg"]);
        assert!(Playlist::from_file(&dir.join("notes.txt")).is_none());
        assert!(Playlist::from_file(&dir.join("missing.png")).is_none());
    }

    #[test]
    fn navigation_stops_at_the_ends() {
        let mut p = Playlist { images: list(&["a", "b", "c"]), index: 0 };
        assert!(!p.can_go_left() && p.can_go_right());
        assert_eq!(p.target(-1), None);
        assert_eq!(p.target(1), Some(1));
        p.index = 2;
        assert!(p.can_go_left() && !p.can_go_right());
        assert_eq!(p.target(1), None);
        assert_eq!(p.target(-1), Some(1));
        assert_eq!(p.position(), Some((3, 3)));
        let one = Playlist { images: list(&["a"]), index: 0 };
        assert!(!one.can_navigate() && !one.can_go_left() && !one.can_go_right());
        assert_eq!(one.target(1), None);
        assert_eq!(one.position(), None);
        assert_eq!(Playlist::default().target(1), None);
    }

    #[test]
    fn status_text_joins_the_parts() {
        assert_eq!(status_text(Some((3, 10)), Some("C:/shots/a.png"), Some((1920, 1080))), "3 / 10  |  a.png  |  1920 × 1080");
        assert_eq!(status_text(None, Some("a.png"), Some((5, 6))), "a.png  |  5 × 6");
        assert_eq!(status_text(None, None, Some((5, 6))), "5 × 6");
        assert_eq!(status_text(None, Some("  "), None), "");
        let long = "x".repeat(130);
        let shortened = status_text(None, Some(&long), None);
        assert_eq!(shortened.chars().count(), 128);
        assert!(shortened.ends_with("..."));
        assert_eq!(status_text(None, Some(&"y".repeat(128)), None).len(), 128);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let z = Zoom::default().zoomed(1.0, (100.0, 50.0));
        assert!((z.scale - 1.2).abs() < 1e-6);
        // The image point under the pointer stays: (100 - x) / scale == 100.
        assert!(((100.0 - z.x) / z.scale - 100.0).abs() < 1e-3);
        assert!(((50.0 - z.y) / z.scale - 50.0).abs() < 1e-3);
        let back = z.zoomed(-1.0, (100.0, 50.0));
        assert!((back.scale - 1.0).abs() < 1e-5 && back.x.abs() < 1e-3 && back.y.abs() < 1e-3);
        // Pointer elsewhere on a zoomed image.
        let z2 = z.zoomed(2.0, (300.0, 10.0));
        let before = ((300.0 - z.x) / z.scale, (10.0 - z.y) / z.scale);
        let after = ((300.0 - z2.x) / z2.scale, (10.0 - z2.y) / z2.scale);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
    }

    #[test]
    fn zoom_stays_within_its_limits() {
        assert_eq!(Zoom::default().zoomed(100.0, (0.0, 0.0)).scale, MAX_ZOOM);
        assert_eq!(Zoom::default().zoomed(-100.0, (0.0, 0.0)).scale, MIN_ZOOM);
        // At the limit, the image does not move.
        let max = Zoom { scale: MAX_ZOOM, x: 5.0, y: 6.0 };
        assert_eq!(max.zoomed(1.0, (40.0, 40.0)), max);
        // A fraction of a notch (a touchpad) zooms by a fraction.
        let z = Zoom::default().zoomed(0.5, (0.0, 0.0));
        assert!((z.scale - 1.2f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn layout_fits_without_growing_and_centres() {
        assert_eq!(fit_down_only((100, 50), (1920.0, 1080.0)), (100.0, 50.0));
        assert_eq!(fit_down_only((3840, 1080), (1920.0, 1080.0)), (1920.0, 540.0));
        assert_eq!(fit_down_only((1000, 4000), (1920.0, 1000.0)), (250.0, 1000.0));
        assert_eq!(fit_down_only((0, 10), (100.0, 100.0)), (0.0, 0.0));
        assert_eq!(centred(1920.0, 100.0, 1.0), (910.0, 100.0));
        // 1536 x 864 DIPs at 125%: (1536 - 101) / 2 = 717.5 DIPs, 896.875 px, rounds to 897.
        let (start, len) = centred(1536.0, 101.0, 1.25);
        assert_eq!(start * 1.25, 897.0);
        assert_eq!(((start + len) * 1.25).round(), 1023.0);
    }

    #[test]
    fn texture_covers_what_shows_within_the_limits() {
        assert_eq!(texture_size((4000, 3000), (1440.0, 1080.0)), (1440, 1080));
        // Past 100% the image itself stretches.
        assert_eq!(texture_size((100, 50), (1000.0, 500.0)), (100, 50));
        assert_eq!(texture_size((100, 50), (0.2, 0.1)), (1, 1));
        // A side over 16384 shrinks to it.
        assert_eq!(texture_size((30000, 1000), (30000.0, 1000.0)), (16384, 546));
        // Over 64 million pixels shrinks to them.
        let (w, h) = texture_size((10000, 10000), (10000.0, 10000.0));
        assert!((w as u64 * h as u64) <= MAX_TEXTURE_PIXELS && w == h && w > 8000);
    }

    #[test]
    fn mouse_and_keys() {
        assert_eq!(press_action(MouseButton::Left), Some(PressAction::Close));
        assert_eq!(press_action(MouseButton::Right), Some(PressAction::Close));
        assert_eq!(press_action(MouseButton::Middle), Some(PressAction::ResetZoom));
        assert_eq!(press_action(MouseButton::Navigate(gpui::NavigationDirection::Back)), None);
        assert_eq!(key_action("left"), Some(KeyAction::Previous));
        assert_eq!(key_action("right"), Some(KeyAction::Next));
        for key in ["escape", "enter", "space"] {
            assert_eq!(key_action(key), Some(KeyAction::Close));
        }
        assert_eq!(key_action("up"), None);
        assert_eq!(key_action("c"), None);
    }

    #[test]
    fn wheel_goes_through_the_images() {
        let p = Playlist { images: list(&["a", "b", "c"]), index: 1 };
        assert_eq!(wheel_navigation(1.0, &p), Some(-1));
        assert_eq!(wheel_navigation(-1.0, &p), Some(1));
        assert_eq!(wheel_navigation(0.0, &p), None);
        let first = Playlist { index: 0, ..p.clone() };
        assert_eq!(wheel_navigation(1.0, &first), None);
        assert_eq!(wheel_navigation(-1.0, &Playlist::default()), None);
    }

    #[test]
    fn wheel_notches_from_gpui_deltas() {
        assert_eq!(wheel_notches(ScrollDelta::Lines(point(0.0, 3.0)), 3.0, 20.0), 1.0);
        assert_eq!(wheel_notches(ScrollDelta::Lines(point(0.0, -1.0)), 1.0, 20.0), -1.0);
        assert_eq!(wheel_notches(ScrollDelta::Lines(point(0.0, 3.0)), 0.0, 20.0), 3.0);
        assert_eq!(wheel_notches(ScrollDelta::Pixels(point(px(0.0), px(60.0))), 3.0, 20.0), 1.0);
    }
}
