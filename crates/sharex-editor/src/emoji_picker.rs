//! The emoji picker dialog (`EmojiPickerDialogView`): a search box and a group list over a grid of emoji tiles.
//! Previews are drawn in the background and appear as they are ready. Escape or Cancel closes it.

use crate::emoji::{self, catalog};
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, img, prelude::FluentBuilder, px, uniform_list, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ObjectFit, ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, Subscription, Task, UniformListScrollHandle, Window,
};
use sharex_l10n::{image_editor as s, tr};
use sharex_ui::{hsla, Theme};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Dialog size (`Width="760" Height="640"`), shrunk to fit the editor.
const WIDTH: f32 = 760.0;
const HEIGHT: f32 = 640.0;
/// A tile is 52px with a 2px margin, holding a 48px preview.
const TILE: f32 = 52.0;
const CELL: f32 = TILE + 4.0;
const PREVIEW: f32 = 48.0;
/// Previews drawn before the grid shows them, and the threads that draw them.
const PREVIEW_BATCH: usize = 24;
const PREVIEW_THREADS: usize = 4;
/// The group list width (`ColumnDefinitions="*,220"`).
const GROUP_WIDTH: f32 = 220.0;

#[derive(Clone, Debug, PartialEq)]
pub enum EmojiPickerEvent {
    Selected { unicode: String, name: String },
    Cancel,
}

/// Drawn previews by catalog index and size in device pixels, kept while the app runs; `None` when the emoji
/// has nothing to draw.
type PreviewCache = HashMap<(usize, u32), Option<Arc<RenderImage>>>;

fn previews() -> &'static Mutex<PreviewCache> {
    static PREVIEWS: OnceLock<Mutex<PreviewCache>> = OnceLock::new();
    PREVIEWS.get_or_init(Default::default)
}

fn cached_preview(index: usize, size: u32) -> Option<Option<Arc<RenderImage>>> {
    previews().lock().ok()?.get(&(index, size)).cloned()
}

pub struct EmojiPicker {
    search: Entity<InputState>,
    group: usize,
    group_open: bool,
    /// Catalog indexes shown, best matches first.
    results: Vec<usize>,
    /// How many emoji the group has, for the search box's placeholder (`SearchWatermark`).
    group_count: usize,
    scroll: UniformListScrollHandle,
    /// Preview size in device pixels.
    preview_px: u32,
    _loader: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<EmojiPickerEvent> for EmojiPicker {}

impl EmojiPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&search, window, |this: &mut Self, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Change) {
                this.refresh(window, cx);
            }
        });
        let focus = search.focus_handle(cx);
        window.focus(&focus, cx);
        let preview_px = (PREVIEW * window.scale_factor()).round().max(1.0) as u32;
        let mut picker = Self {
            search,
            group: 0,
            group_open: false,
            results: Vec::new(),
            group_count: 0,
            scroll: UniformListScrollHandle::new(),
            preview_px,
            _loader: None,
            _subscription: sub,
        };
        picker.refresh(window, cx);
        picker
    }

    /// Runs the search in the selected group and starts drawing the previews that are missing (`RefreshResultsAsync`).
    fn refresh(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let group = emoji::groups().get(self.group).map(String::as_str).unwrap_or("");
        let (results, count) = emoji::query(group, &query);
        self.results = results;
        self.group_count = count;
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        self.load_previews(cx);
        cx.notify();
    }

    /// Draws the missing previews of the results in order on a background thread, showing them in batches.
    fn load_previews(&mut self, cx: &mut Context<Self>) {
        let size = self.preview_px;
        let missing: Vec<usize> = self.results.iter().copied().filter(|&i| cached_preview(i, size).is_none()).collect();
        if missing.is_empty() {
            self._loader = None;
            return;
        }
        let padding = sharex_render::emoji::PREVIEW_PADDING * size as f32 / PREVIEW;
        self._loader = Some(cx.spawn(async move |this, cx| {
            for chunk in missing.chunks(PREVIEW_BATCH) {
                // Split over a few background threads (`PreviewRenderThrottle`): a Windows Fluent emoji takes a few
                // milliseconds to draw.
                let parts: Vec<_> = chunk
                    .chunks(PREVIEW_BATCH.div_ceil(PREVIEW_THREADS))
                    .map(|part| {
                        let part = part.to_vec();
                        sharex_ui::large_stack::spawn("editor-emoji-preview", move || {
                            part.into_iter()
                                .map(|i| (i, sharex_render::emoji::render(&catalog()[i].unicode, size, padding).map(|p| crate::surface::pixmap_image(&p))))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                let mut drawn = Vec::with_capacity(chunk.len());
                for part in parts {
                    if let Ok(items) = part.await {
                        drawn.extend(items);
                    }
                }
                if let Ok(mut cache) = previews().lock() {
                    for (i, image) in drawn {
                        cache.insert((i, size), image);
                    }
                }
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    fn select_group(&mut self, group: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.group_open = false;
        if group != self.group {
            self.group = group;
            self.refresh(window, cx);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
            if self.group_open {
                self.group_open = false;
                cx.notify();
            } else {
                cx.emit(EmojiPickerEvent::Cancel);
            }
            cx.stop_propagation();
        }
    }
}

/// One emoji button (`Button.effect-item.emoji-tile`) with its preview and name tooltip. Screen readers read the
/// name, as ShareX names a button after its tooltip (`ControlStyles.axaml`).
fn tile(index: usize, size: u32, p: &sharex_theme::Palette, entity: &Entity<EmojiPicker>) -> impl IntoElement {
    let entry = &catalog()[index];
    let name: SharedString = entry.name.clone().into();
    let preview = cached_preview(index, size).flatten();
    let e = entity.clone();
    sharex_ui::a11y::button(sharex_ui::controls::button_frame(("emoji", index), p, false, false), name.clone())
        .w(px(TILE))
        .h(px(TILE))
        .m(px(2.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tooltip(move |window, cx| sharex_ui::tooltip::Tooltip::view(name.clone(), window, cx))
        .when_some(preview, |d, image| d.child(img(image).w(px(PREVIEW)).h(px(PREVIEW)).object_fit(ObjectFit::Contain)))
        .on_click(move |_, _, cx| {
            let entry = &catalog()[index];
            e.update(cx, |_, cx| cx.emit(EmojiPickerEvent::Selected { unicode: entry.unicode.clone(), name: entry.name.clone() }))
        })
}

impl Render for EmojiPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let p = Theme::get(cx).palette.clone();
        let entity = cx.entity();
        let viewport = window.viewport_size();
        let width = WIDTH.min(f32::from(viewport.width) - 16.0).max(200.0);
        let height = HEIGHT.min(f32::from(viewport.height) - 16.0).max(160.0);
        // Border and the 12px margins on both sides.
        let columns = (((width - 2.0 - 24.0) / CELL).floor() as usize).max(1);
        let rows = self.results.len().div_ceil(columns);
        let results = self.results.clone();
        let size = self.preview_px;
        let lp = p.clone();
        let le = entity.clone();
        let grid = uniform_list("emoji-rows", rows, move |range, _window, _cx| {
            range
                .map(|row| {
                    let start = row * columns;
                    let end = (start + columns).min(results.len());
                    div().flex().children(results[start..end].iter().map(|&i| tile(i, size, &lp, &le)))
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .size_full();

        let groups: Vec<SharedString> = emoji::groups().iter().map(|g| SharedString::from(g.clone())).collect();
        let group_name = groups.get(self.group).cloned().unwrap_or_default();
        let select = {
            let ge = entity.clone();
            std::rc::Rc::new(move |i: usize, window: &mut Window, cx: &mut gpui::App| ge.update(cx, |this, cx| this.select_group(i, window, cx)))
        };
        let set_open = sharex_ui::fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.group_open = open;
            cx.notify();
        });
        let nav = sharex_ui::combo::state("emoji-group", window, cx);
        let keys = sharex_ui::combo::ComboKeys::new(self.group_open, groups.clone(), Some(self.group), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::form::combo_box("emoji-group", group_name, GROUP_WIDTH, true, self.group_open, &p)
            .w_full()
            .on_click(cx.listener(|this, _, _, cx| {
                this.group_open = !this.group_open;
                cx.notify();
            }));
        let mut group_combo = div().relative().w(px(GROUP_WIDTH)).child(sharex_ui::combo::keyboard(trigger, &nav, keys, &p, window, cx));
        if self.group_open {
            let list = sharex_ui::form::combo_list("emoji-group-list", groups, self.group, GROUP_WIDTH, nav.read(cx).list(), &p, move |i, w, cx| select(i, w, cx));
            group_combo = sharex_ui::combo::with_drop_down(group_combo, list, 3);
        }

        let placeholder = tr(s::EmojiPickerDialogView_SearchEmojisCount).replace("{0}", &self.group_count.to_string());
        let search = sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(&self.search, cx), true, &p)
            .relative()
            .flex_1()
            .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&self.search).appearance(false).px_0(), placeholder.clone()), &self.search))
            .children(sharex_ui::fields::watermark(&self.search, placeholder, 8.0, cx));

        let empty = self.results.is_empty();
        let ce = entity;
        div()
            .id("emoji-picker")
            .w(px(width))
            .h(px(height))
            .bg(hsla(p.background_panel))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            // No shadow: `EmojiPickerDialogView` declares `BoxShadow="0 6 18 0 #40000000"`, but none shows around it in
            // the modal host (measured on Windows, #1751).
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(div().mx(px(12.0)).mt(px(12.0)).flex().gap(px(12.0)).child(search).child(group_combo))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(px(12.0))
                    .mt(px(8.0))
                    .mb(px(12.0))
                    // The tiles' `ItemsControl` is a `List` for screen readers.
                    // The grid's `ScrollViewer`: vertical bar `Auto`, a wheel notch 50px.
                    .when(!empty, |d| {
                        d.child(sharex_ui::a11y::list(div().id("emoji-grid")).size_full().pb(px(8.0)).relative().child(grid).child(sharex_ui::scroll_bar::vertical(&self.scroll)))
                    })
                    .when(empty, |d| {
                        d.flex().flex_col().items_center().justify_center().gap(px(8.0))
                            .child(div().text_color(hsla(p.text)).child(tr(s::EmojiPickerDialogView_NoMatches)))
                            .child(div().text_size(px(11.0)).text_color(hsla(p.text_secondary)).child(tr(s::EmojiPickerDialogView_TryDifferentKeyword)))
                            .child(
                                sharex_ui::form::compact_button("emoji-cancel", tr(s::EmojiPickerDialogView_Cancel), true, &p, move |_, cx| {
                                    ce.update(cx, |_, cx| cx.emit(EmojiPickerEvent::Cancel))
                                })
                                .px(px(20.0)),
                            )
                    }),
            )
    }
}
