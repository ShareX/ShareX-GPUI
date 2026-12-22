//! Combining two images by dragging one thumbnail onto another (`IsCombineTarget` and the `combine-drop-zone` handlers
//! of `MainWindow.axaml.cs`): while a task's file is dragged out of a thumbnail ([`sharex_ui::file_drag`]), the thumbnail
//! under the pointer shows "Combine images" with a Horizontal and a Vertical drop zone, when both files are images that
//! exist and are not the same task. Dropping on a zone combines the dragged image and that thumbnail's image in that
//! orientation (`TaskHelpers.CombineImages`), with the default task settings.
//!
//! The window hears of its own drag from its drop target on Windows ([`sharex_ui::drop_target::DropEvent::OwnOver`]),
//! and as a GPUI file drag that it started itself on macOS, X11 and Wayland (`MainWindow::render`).

use sharex_ui::border::ScaledBorder;
use super::MainWindow;
use crate::state::AppState;
use gpui::{canvas, div, px, AnyElement, Bounds, Context, IntoElement, ParentElement, Pixels, Point, Styled};
use sharex_core::settings::ImageCombinerOrientation;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::{hsla, icon};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The overlay over the target thumbnail (`Background="#E61B1B1B"`).
const OVERLAY_BACKGROUND: u32 = 0xE61B1B1B;
/// A drop zone at rest (`Border.combine-drop-zone`, `#CC2B2B2B`).
const ZONE_BACKGROUND: u32 = 0xCC2B2B2B;

/// The drop zones drawn last, with their orientation.
type Zones = Rc<RefCell<Vec<(ImageCombinerOrientation, Bounds<Pixels>)>>>;

/// Where the combine drag is, and where the cards and zones were drawn last, for hit testing the drag's pointer.
#[derive(Default)]
pub(super) struct CombineDrag {
    /// The thumbnail that shows the drop zones (`_thumbnailCombineTarget`).
    pub(super) target: Option<u64>,
    /// The zone under the pointer (`drag-over`).
    pub(super) zone: Option<ImageCombinerOrientation>,
    /// Each card on screen, by task.
    pub(super) cards: Rc<RefCell<HashMap<u64, Bounds<Pixels>>>>,
    /// The target's two zones.
    pub(super) zones: Zones,
}

/// `IsExistingImage`: a path to an image file that exists.
fn is_existing_image(path: &Path) -> bool {
    path.is_file() && sharex_core::files::is_image_file(path)
}

/// `CanCombineThumbnails`: two different tasks whose files are images that exist.
pub(super) fn can_combine(source: Option<&Path>, source_id: Option<u64>, target: Option<&Path>, target_id: u64) -> bool {
    match (source, target) {
        (Some(s), Some(t)) => source_id != Some(target_id) && is_existing_image(s) && is_existing_image(t),
        _ => false,
    }
}

/// The card or zone whose bounds hold `position`.
fn hit<K: Copy>(items: impl IntoIterator<Item = (K, Bounds<Pixels>)>, position: Point<Pixels>) -> Option<K> {
    items.into_iter().find(|(_, b)| b.contains(&position)).map(|(k, _)| k)
}

impl MainWindow {
    fn task_file(id: u64, cx: &gpui::App) -> Option<PathBuf> {
        AppState::get(cx).tasks.iter().find(|t| t.id == id)?.file_path.clone()
    }

    /// `UpdateDropOverlay` and `UpdateCombineImagesDragZone` for the window's own drag at `position`.
    pub(super) fn own_drag_over(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        // Only thumbnail cards have combine drop zones.
        let card = if super::is_list_view(cx) { None } else { hit(self.combine.cards.borrow().iter().map(|(k, b)| (*k, *b)), position) };
        let source = self.selection.drag_file.clone();
        let target = card.filter(|id| can_combine(source.as_deref(), self.selection.drag_task, Self::task_file(*id, cx).as_deref(), *id));
        // The zones drawn last belong to the target they were drawn for.
        let zone = if target.is_some() && target == self.combine.target { hit(self.combine.zones.borrow().iter().copied(), position) } else { None };
        sharex_ui::drop_target::accept_own_drag(target.is_some());
        if (target, zone) != (self.combine.target, self.combine.zone) {
            self.combine.target = target;
            self.combine.zone = zone;
            if target.is_none() {
                self.combine.zones.borrow_mut().clear();
            }
            cx.notify();
        }
    }

    /// `OnCombineImagesDrop`: a drop on a zone combines the two images; any other drop of the window's own drag does
    /// nothing.
    pub(super) fn own_drag_drop(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.own_drag_over(position, cx);
        let target = self.combine.target;
        let zone = self.combine.zone;
        let source = self.selection.drag_file.clone();
        self.clear_combine(cx);
        let (Some(target), Some(orientation), Some(source)) = (target, zone, source) else { return };
        let Some(target_file) = Self::task_file(target, cx) else { return };
        // After the drop event: the combiner's task saves and uploads as the default task settings say.
        cx.defer(move |cx| {
            let task = AppState::get(cx).default_task_settings();
            crate::image_combiner_window::combine_files(vec![source, target_file], orientation, task, cx);
        });
    }

    /// `ClearThumbnailCombineTarget`.
    pub(super) fn clear_combine(&mut self, cx: &mut Context<Self>) {
        sharex_ui::drop_target::accept_own_drag(false);
        self.combine.zones.borrow_mut().clear();
        if self.combine.target.take().is_some() | self.combine.zone.take().is_some() {
            cx.notify();
        }
    }

    /// Records where card `id` is drawn, for the drag's hit test.
    pub(super) fn card_bounds_recorder(&self, id: u64) -> impl IntoElement {
        let cards = self.combine.cards.clone();
        canvas(move |bounds, _, _| cards.borrow_mut().insert(id, bounds), |_, _, _, _| {}).absolute().inset_0()
    }

    /// The overlay of the target thumbnail (`IsCombineTarget`): "Combine images" over the two drop zones, padding 6.
    pub(super) fn combine_overlay(&self, id: u64, p: &Palette) -> Option<AnyElement> {
        if self.combine.target != Some(id) {
            return None;
        }
        self.combine.zones.borrow_mut().clear();
        let zone = |orientation: ImageCombinerOrientation, glyph: &'static str, label: &'static str| {
            // `Border.combine-drop-zone`, `.drag-over` while the pointer is on it.
            let over = self.combine.zone == Some(orientation);
            let (background, foreground) = if over { (p.accent_start, p.accent_foreground) } else { (Rgba8::argb(ZONE_BACKGROUND), Rgba8::WHITE) };
            let zones = self.combine.zones.clone();
            div()
                .relative()
                .flex_1()
                .h_full()
                .scaled_border(1.0)
                .border_color(hsla(p.accent_border))
                .rounded(px(4.0))
                .bg(hsla(background))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .child(icon(glyph, 20.0, foreground))
                .child(div().text_size(px(11.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(hsla(foreground)).child(label))
                .child(canvas(move |bounds, _, _| zones.borrow_mut().push((orientation, bounds)), |_, _, _, _| {}).absolute().inset_0())
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(hsla(Rgba8::argb(OVERLAY_BACKGROUND)))
                .rounded(px(4.0))
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().line_height(px(18.0)).text_center().text_color(hsla(Rgba8::WHITE)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(m::MainWindow_CombineImages)))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap(px(6.0))
                        .child(zone(ImageCombinerOrientation::Horizontal, i::COLUMNS, tr(m::MainWindow_Horizontal)))
                        .child(zone(ImageCombinerOrientation::Vertical, i::ROWS, tr(m::MainWindow_Vertical))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    #[test]
    fn only_two_different_existing_images_combine() {
        let dir = sharex_test_support::temp_dir("combine-drag");
        let (a, b, text) = (dir.join("a.png"), dir.join("b.png"), dir.join("c.txt"));
        for f in [&a, &b, &text] {
            std::fs::write(f, b"x").unwrap();
        }
        assert!(can_combine(Some(&a), Some(1), Some(&b), 2));
        // The same task, a file that is no image, a missing file, or no file: no zones.
        assert!(!can_combine(Some(&a), Some(1), Some(&a), 1));
        assert!(!can_combine(Some(&a), Some(1), Some(&text), 2));
        assert!(!can_combine(Some(&a), Some(1), Some(&dir.join("gone.png")), 2));
        assert!(!can_combine(None, None, Some(&b), 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_pointer_picks_the_card_and_zone_under_it() {
        let left = Bounds::new(point(px(0.0), px(0.0)), size(px(50.0), px(40.0)));
        let right = Bounds::new(point(px(56.0), px(0.0)), size(px(50.0), px(40.0)));
        let zones = [(ImageCombinerOrientation::Horizontal, left), (ImageCombinerOrientation::Vertical, right)];
        assert_eq!(hit(zones, point(px(10.0), px(10.0))), Some(ImageCombinerOrientation::Horizontal));
        assert_eq!(hit(zones, point(px(60.0), px(10.0))), Some(ImageCombinerOrientation::Vertical));
        // The gap between the zones is neither.
        assert_eq!(hit(zones, point(px(53.0), px(10.0))), None);
    }
}
