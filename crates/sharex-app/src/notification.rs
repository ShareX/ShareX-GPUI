//! The toast notification (`ShareX/Presentation/Notification/NotificationWindow`): the window that shows a task's
//! result or a short tip in a corner of the screen, fades out after its duration, stays while the pointer is over it,
//! and runs the configured action on a click or on one of its hover buttons.
//!
//! Windows and macOS get ShareX's own window. On Wayland the same card is a wlr-layer-shell surface, which the
//! compositor neither places nor tiles; a compositor that refuses layer-shell gets the desktop's notification service
//! (`org.freedesktop.Notifications`) instead. Other Linux sessions follow the session plan (`sharex-session`,
//! `Feature::Notifications`), and `SHAREX_BACKEND_NOTIFICATIONS` overrides both ([`toast_presentation`]).
//!
//! A left press on the card that moves 20 px drags the notification's file out to other apps, copy or move
//! (`OnCardPointerMoved`), on Windows only, where `sharex_ui::file_drag` has a drag source; elsewhere the press stays a
//! click. The hover buttons' tooltips are drawn inside the toast window, where ShareX opens a popup for them.
//! The desktop's notifications on Linux keep their own timeout and show no preview.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::platform::{pointer_over, Pointer};
use crate::state::AppState;
use gpui::{
    canvas, div, img, point, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Bounds, Context, DispatchPhase,
    FontWeight, Global, ImageSource, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, ParentElement, Pixels,
    Point, Render, RenderImage, SharedString, Size, StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance,
    WeakEntity, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use sharex_core::settings::task::{NotificationActionButton, TaskSettingsGeneral};
use sharex_core::{ContentAlignment, ToastClickAction, ToastWindowMonitor};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::{hsla, icon};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The transparent margin around the card that holds its shadow (`ShadowMargin`).
const SHADOW_MARGIN: f32 = 14.0;
const MIN_TEXT_WIDTH: f32 = 240.0;
const MAX_TEXT_WIDTH: f32 = 520.0;
const ICON_BOX: f32 = 34.0;
const ICON_GAP: f32 = 12.0;
const TEXT_MARGIN_X: f32 = 18.0;
const TEXT_MARGIN_TOP: f32 = 16.0;
const TITLE_LINE_HEIGHT: f32 = 19.0;
const BODY_LINE_HEIGHT: f32 = 19.0;
const TITLE_BODY_GAP: f32 = 3.0;
const BODY_MAX_LINES: usize = 6;
/// How often the hover state is checked (`_hoverTimer`) and the fade advances (`_fadeTimer`).
const HOVER_TICK: Duration = Duration::from_millis(40);
const FADE_TICK: Duration = Duration::from_millis(16);
/// How far a left press on the card moves, across or down, before it drags the file out (`< 20` stays a click).
pub const DRAG_THRESHOLD: Size<Pixels> = Size { width: px(20.0), height: px(20.0) };
/// The prefix of the tags of ShareX's system notifications.
const SYSTEM_TAG: &str = "sharex-notification";

/// What a notification shows and does (`NotificationWindowConfig`).
#[derive(Clone)]
pub struct NotificationConfig {
    /// Milliseconds before the fade starts.
    pub duration: u32,
    /// Milliseconds the fade takes.
    pub fade_duration: u32,
    pub placement: ContentAlignment,
    pub monitor: ToastWindowMonitor,
    pub monitor_device_name: String,
    /// Space between the card and the edge of the work area.
    pub offset: i32,
    /// `ToastWindowSize`: the most room the preview may take, and the width of a text notification.
    pub size: (i32, i32),
    pub image: Option<Arc<image::RgbaImage>>,
    pub title: String,
    pub text: String,
    pub file_path: Option<PathBuf>,
    pub url: Option<String>,
    pub left_click_action: ToastClickAction,
    pub right_click_action: ToastClickAction,
    pub middle_click_action: ToastClickAction,
    pub action_button_size: i32,
    pub action_buttons: Vec<NotificationActionButton>,
    pub background_color: Rgba8,
    pub text_color: Rgba8,
    pub title_color: Rgba8,
}

impl NotificationConfig {
    /// The display settings of a task (`TaskManager` and `ShowNotificationTip`). The click actions stay
    /// `CloseNotification` here, as in a tip; a task's notification sets them with [`Self::with_click_actions`].
    pub fn from_general(g: &TaskSettingsGeneral) -> Self {
        Self {
            duration: seconds_to_ms(g.toast_window_duration),
            fade_duration: seconds_to_ms(g.toast_window_fade_duration),
            placement: g.toast_window_placement,
            monitor: g.toast_window_monitor,
            monitor_device_name: g.toast_window_monitor_device_name.clone(),
            offset: 5,
            size: (g.toast_window_size.width, g.toast_window_size.height),
            image: None,
            title: String::new(),
            text: String::new(),
            file_path: None,
            url: None,
            left_click_action: ToastClickAction::CloseNotification,
            right_click_action: ToastClickAction::CloseNotification,
            middle_click_action: ToastClickAction::CloseNotification,
            action_button_size: g.toast_window_button_size,
            action_buttons: g.toast_window_buttons.clone(),
            background_color: Rgba8::rgb(0x323232),
            text_color: Rgba8::rgb(0xD2D2D2),
            title_color: Rgba8::rgb(0xF0F0F0),
        }
    }

    pub fn with_click_actions(mut self, g: &TaskSettingsGeneral) -> Self {
        self.left_click_action = g.toast_window_left_click_action;
        self.right_click_action = g.toast_window_right_click_action;
        self.middle_click_action = g.toast_window_middle_click_action;
        self
    }

    /// `IsValid`: something to show, for some time.
    pub fn is_valid(&self) -> bool {
        (self.duration > 0 || self.fade_duration > 0) && self.size.0 > 0 && self.size.1 > 0
    }

    fn has_file(&self) -> bool {
        self.file_path.as_ref().is_some_and(|p| !p.as_os_str().is_empty())
    }

    /// An image that exists only in memory, such as one only copied to the clipboard.
    fn has_image_in_memory(&self) -> bool {
        !self.has_file() && self.image.is_some()
    }

    /// The action a mouse button runs on the card.
    pub fn click_action(&self, button: MouseButton) -> ToastClickAction {
        match button {
            MouseButton::Left => self.left_click_action,
            MouseButton::Right => self.right_click_action,
            MouseButton::Middle => self.middle_click_action,
            _ => ToastClickAction::CloseNotification,
        }
    }

    /// The hover buttons that have something to act on, in their order.
    pub fn visible_buttons(&self) -> Vec<&NotificationActionButton> {
        self.action_buttons.iter().filter(|b| can_execute(b.action, self)).collect()
    }

    pub fn button_size(&self) -> f32 {
        self.action_button_size.clamp(16, 128) as f32
    }
}

fn seconds_to_ms(seconds: f32) -> u32 {
    (seconds.max(0.0) * 1000.0) as u32
}

/// `CanExecute`: whether an action has something to act on.
pub fn can_execute(action: ToastClickAction, config: &NotificationConfig) -> bool {
    let has_file = config.has_file();
    let has_image_file = has_file && config.file_path.as_deref().is_some_and(sharex_core::files::is_image_file);
    let has_target = has_file || config.url.as_ref().is_some_and(|u| !u.trim().is_empty());
    let in_memory = config.has_image_in_memory();
    match action {
        ToastClickAction::AnnotateImage | ToastClickAction::CopyImageToClipboard | ToastClickAction::PinToScreen => has_image_file || in_memory,
        ToastClickAction::Upload => has_file || in_memory,
        ToastClickAction::CopyFile
        | ToastClickAction::CopyFilePath
        | ToastClickAction::OpenFile
        | ToastClickAction::OpenFolder
        | ToastClickAction::DeleteFile => has_file,
        ToastClickAction::CopyUrl | ToastClickAction::OpenUrl => has_target,
        ToastClickAction::CloseNotification => true,
    }
}

/// `NotificationActionButton.GetDefaultIcon`.
pub fn default_icon(action: ToastClickAction) -> &'static str {
    match action {
        ToastClickAction::AnnotateImage => i::ANNOTATE,
        ToastClickAction::CopyImageToClipboard => i::COPY,
        ToastClickAction::CopyFile => i::FILES,
        ToastClickAction::CopyFilePath => i::CLIPBOARD,
        ToastClickAction::CopyUrl => i::LINK,
        ToastClickAction::OpenFile | ToastClickAction::OpenUrl => i::EXTERNAL_LINK,
        ToastClickAction::OpenFolder => i::FOLDER_OPEN,
        ToastClickAction::Upload => i::UPLOAD,
        ToastClickAction::PinToScreen => i::PIN,
        ToastClickAction::DeleteFile => i::TRASH,
        ToastClickAction::CloseNotification => i::CLOSE,
    }
}

/// A button's icon: a saved icon that is not an icon key, such as one from an older version, falls back to the default.
fn button_icon(b: &NotificationActionButton) -> &'static str {
    match b.icon.as_deref().filter(|key| sharex_icons::exists(key)) {
        Some(key) => intern_icon_key(key),
        None => default_icon(b.action),
    }
}

/// Icon keys are `'static`; a saved key is kept once for the life of the app (there are only so many icons).
fn intern_icon_key(key: &str) -> &'static str {
    static KEYS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = keys.iter().find(|k| **k == key) {
        return k;
    }
    let k: &'static str = Box::leak(key.to_string().into_boxed_str());
    keys.push(k);
    k
}

fn button_label(b: &NotificationActionButton) -> String {
    match b.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        Some(label) => label.to_string(),
        None => action_description(b.action).to_string(),
    }
}

fn action_description(action: ToastClickAction) -> &'static str {
    sharex_core::text::enum_description("ToastClickAction", action.name())
}

/// The preview size: the image scaled down, never up, to fit `max` (`LoadPreview`).
pub fn preview_size(image: (u32, u32), max: (i32, i32)) -> (f32, f32) {
    let (w, h) = (image.0.max(1) as f32, image.1.max(1) as f32);
    let (mw, mh) = (max.0.max(1) as f32, max.1.max(1) as f32);
    let scale = (mw / w).min(mh / h).min(1.0);
    ((w * scale).round().max(1.0), (h * scale).round().max(1.0))
}

/// The card of a text notification: its width (`MinimumTextWidth` to `MaximumTextWidth`) and the width the body
/// wraps at.
pub fn text_card_width(size_width: i32) -> f32 {
    (size_width as f32).clamp(MIN_TEXT_WIDTH, MAX_TEXT_WIDTH)
}

fn body_wrap_width(card_width: f32) -> f32 {
    card_width - 2.0 - 2.0 * TEXT_MARGIN_X - ICON_BOX - ICON_GAP
}

/// The height of a text notification's card, from what it shows. The text sits 16 px below the top and above the
/// action buttons, or 16 px above the bottom without them, and never takes more than `max(96, ToastWindowSize.Height)`.
pub fn text_card_height(has_title: bool, body_lines: usize, buttons: Option<f32>, size_height: i32) -> f32 {
    text_card_height_at(has_title, body_lines, buttons, size_height, 1.0)
}

/// The text column's rows at `scale` as Avalonia lays them out: the title's line (Segoe UI 14's 18.62px, rounded up to
/// device pixels), the gap to the body (`Spacing="3"`, from the title's rounded end), the body's lines (`LineHeight="19"`)
/// rounded up, and the column's height, its desired size rounded up. At 150% that is 28, 4.5 to 32, 29 and 62 (#1087).
#[derive(Clone, Copy, Debug, PartialEq)]
struct TextRows {
    title: f32,
    gap: f32,
    body: f32,
    height: f32,
}

fn text_rows(has_title: bool, body_lines: usize, scale: f32) -> TextRows {
    use sharex_ui::layout_round::{round_up, stack};
    // The title's own line, 19 at 100% in Segoe UI. Inter's (16.94) would round to 17, so the 19px line the toast has
    // always laid its title out in stays there.
    let exact = sharex_ui::form::text_block_line_exact(14.0);
    let title_line = if exact.ceil() == TITLE_LINE_HEIGHT { exact } else { TITLE_LINE_HEIGHT };
    let title = if has_title { round_up(title_line, scale) } else { 0.0 };
    let lines = body_lines.min(BODY_MAX_LINES);
    let body = if lines > 0 { round_up(lines as f32 * BODY_LINE_HEIGHT, scale) } else { 0.0 };
    let rows: Vec<f32> = [title, body].into_iter().filter(|h| *h > 0.0).collect();
    let (gaps, height) = stack(&rows, TITLE_BODY_GAP, scale);
    TextRows { title, gap: gaps.first().copied().unwrap_or(0.0), body, height: if rows.is_empty() { 0.0 } else { height } }
}

/// [`text_card_height`] at `scale`, each part rounded as Avalonia rounds it: the card's 1px border (2 device pixels a
/// side at 150%), the 16px margins and the text column ([`text_rows`]), so the card is 114 device pixels at 150% for a
/// title and a line, not 112.5 rounded up (#1087).
fn text_card_height_at(has_title: bool, body_lines: usize, buttons: Option<f32>, size_height: i32, scale: f32) -> f32 {
    use sharex_ui::layout_round::{round, round_up};
    let text = text_rows(has_title, body_lines, scale).height;
    let content = text.max(round_up(ICON_BOX, scale)).min((size_height as f32).max(96.0));
    // `TextContent.Margin`'s bottom, a `Thickness` Avalonia rounds on its own: the button size + 20, or 16.
    let bottom = round(buttons.map(|b| b + 20.0).unwrap_or(TEXT_MARGIN_TOP), scale);
    2.0 * sharex_ui::border::width_at(1.0, scale) + round(TEXT_MARGIN_TOP, scale) + content + bottom
}

/// Where the window goes in a work area (`GetHorizontalPosition`, `GetVerticalPosition`). `inset` is the card's
/// distance from the edge; the shadow margin lies outside the card, so it is taken off.
pub fn window_origin(placement: ContentAlignment, area: Bounds<Pixels>, window: (f32, f32), inset: f32, margin: f32) -> (f32, f32) {
    let offset = inset.max(0.0) - margin;
    let (ax, ay) = (f32::from(area.origin.x), f32::from(area.origin.y));
    let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
    use ContentAlignment::*;
    let x = match placement {
        TopLeft | MiddleLeft | BottomLeft => ax + offset,
        TopCenter | MiddleCenter | BottomCenter => ax + ((aw - window.0) / 2.0).floor(),
        TopRight | MiddleRight | BottomRight => ax + aw - window.0 - offset,
    };
    let y = match placement {
        TopLeft | TopCenter | TopRight => ay + offset,
        MiddleLeft | MiddleCenter | MiddleRight => ay + ((ah - window.1) / 2.0).floor(),
        BottomLeft | BottomCenter | BottomRight => ay + ah - window.1 - offset,
    };
    (x, y)
}

/// Whether a desktop pixel lies in a rectangle (x, y, width, height).
pub fn point_in_rect(p: (i32, i32), r: (i32, i32, i32, i32)) -> bool {
    p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
}

/// What a drag out of the card offers: the notification's file while it exists (`File.Exists`, so not a folder), and
/// nothing for a notification without one, such as a URL-only task or an image only copied to the clipboard.
pub fn drag_files(config: &NotificationConfig, exists: impl Fn(&std::path::Path) -> bool) -> Vec<PathBuf> {
    config.file_path.iter().filter(|p| !p.as_os_str().is_empty() && exists(p)).cloned().collect()
}

/// The fade's opacity after `elapsed` of `fade`, or `None` once it has faded out (`OnFadeTick`).
pub fn fade_opacity(elapsed: Duration, fade_ms: u32) -> Option<f32> {
    if fade_ms == 0 {
        return None;
    }
    let progress = elapsed.as_secs_f32() * 1000.0 / fade_ms as f32;
    (progress < 1.0).then_some(1.0 - progress)
}

/// The duration, the hover state and the fade of a notification (`_durationTimer`, `_fadeTimer` and
/// `UpdatePointerInside`), apart from its window: what it shows at a time, with the pointer over the card or not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToastClock {
    duration_ms: u32,
    fade_ms: u32,
    shown: Instant,
    duration_ended: bool,
    fade_started: Option<Instant>,
    hovered: bool,
    /// The file is being dragged out (`_isFileDragActive`).
    dragging: bool,
}

/// What a notification does after a [`ToastClock::step`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClockStep {
    /// It shows at this opacity; the next step is due after `next`.
    Show { opacity: f32, next: Duration },
    /// It has faded out, or ended with no fade: the window closes.
    Close,
}

impl ToastClock {
    /// The clock of a notification shown at `now` (the duration timer starts as the window shows).
    pub fn new(duration_ms: u32, fade_ms: u32, now: Instant) -> Self {
        Self { duration_ms, fade_ms, shown: now, duration_ended: false, fade_started: None, hovered: false, dragging: false }
    }

    /// The file drag started or ended. While it lasts the notification stays opaque and its fade does not start
    /// (`_fadeTimer.Stop()`, `Opacity = 1`, `StartFade` returning); after it, the fade starts from the beginning once
    /// the duration has ended and the pointer is not over the card.
    pub fn set_dragging(&mut self, dragging: bool) {
        self.dragging = dragging;
        self.fade_started = None;
    }

    /// The state at `now` with the pointer over the card or not. Over the card the notification stays opaque and
    /// the fade stops (`_fadeTimer.Stop()`, `Opacity = 1`); the duration keeps running. Once the duration has ended,
    /// the fade starts from the beginning whenever the pointer is not over the card (`EndDuration`, `StartFade`).
    pub fn step(&mut self, now: Instant, hovered: bool) -> ClockStep {
        if hovered != self.hovered {
            self.hovered = hovered;
            self.fade_started = None;
        }
        if !self.duration_ended && now.saturating_duration_since(self.shown) >= Duration::from_millis(self.duration_ms as u64) {
            self.duration_ended = true;
        }
        if !self.duration_ended || self.hovered || self.dragging {
            self.fade_started = None;
            return ClockStep::Show { opacity: 1.0, next: HOVER_TICK };
        }
        let started = *self.fade_started.get_or_insert(now);
        match fade_opacity(now.saturating_duration_since(started), self.fade_ms) {
            Some(opacity) => ClockStep::Show { opacity, next: FADE_TICK },
            None => ClockStep::Close,
        }
    }
}

/// The hover buttons' bar (`ActionsPanel`, 6 px padding) at the bottom of the card, and the buttons in it: a
/// `WrapPanel` centred in the bar, whose rows start at its left edge, each button with a 3 px margin. In card pixels,
/// the card's 1 px border included.
#[derive(Clone, Debug, PartialEq)]
pub struct ButtonBar {
    /// The bar's height (0 without buttons).
    pub height: f32,
    /// The buttons' size.
    pub size: f32,
    /// Each button's top left corner.
    pub buttons: Vec<(f32, f32)>,
}

impl ButtonBar {
    pub fn new(card: (f32, f32), count: usize, size: f32) -> Self {
        const PADDING: f32 = 6.0;
        const MARGIN: f32 = 3.0;
        if count == 0 {
            return Self { height: 0.0, size, buttons: Vec::new() };
        }
        let cell = size + 2.0 * MARGIN;
        let room = (card.0 - 2.0 - 2.0 * PADDING).max(0.0);
        let per_row = ((room / cell).floor() as usize).max(1);
        let rows = count.div_ceil(per_row);
        let block = count.min(per_row) as f32 * cell;
        let height = rows as f32 * cell + 2.0 * PADDING;
        // Layout rounding puts the centred panel on a whole pixel (`Math.Round`, halves to even).
        let left = 1.0 + PADDING + ((room - block) / 2.0).max(0.0).round_ties_even();
        let top = card.1 - 1.0 - height + PADDING;
        let buttons = (0..count).map(|i| (left + (i % per_row) as f32 * cell + MARGIN, top + (i / per_row) as f32 * cell + MARGIN)).collect();
        Self { height, size, buttons }
    }

    /// The button at a card point.
    pub fn button_at(&self, p: (f32, f32)) -> Option<usize> {
        self.buttons.iter().position(|&(x, y)| p.0 >= x && p.0 < x + self.size && p.1 >= y && p.1 < y + self.size)
    }
}

/// How long the pointer rests on a hover button before its tooltip shows (`ToolTip.SetShowDelay(button, 400)`).
pub const TOOLTIP_DELAY: Duration = Duration::from_millis(400);
/// After a tooltip closes, the next button's shows at once within this time (`ToolTip.SetBetweenShowDelay(button, 100)`).
pub const TOOLTIP_BETWEEN_DELAY: Duration = Duration::from_millis(100);

/// Which hover button's tooltip shows, from the button under the pointer over time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TooltipClock {
    /// The button under the pointer, and when its tooltip is due.
    over: Option<(usize, Instant)>,
    shown: Option<usize>,
    closed: Option<Instant>,
}

impl TooltipClock {
    /// The button whose tooltip shows at `now`, with `over` the button under the pointer.
    pub fn step(&mut self, now: Instant, over: Option<usize>) -> Option<usize> {
        if self.over.map(|(b, _)| b) != over {
            if self.shown.take().is_some() {
                self.closed = Some(now);
            }
            let between = self.closed.is_some_and(|c| now.saturating_duration_since(c) < TOOLTIP_BETWEEN_DELAY);
            self.over = over.map(|b| (b, if between { now } else { now + TOOLTIP_DELAY }));
        }
        if let Some((b, due)) = self.over
            && self.shown.is_none()
            && now >= due
        {
            self.shown = Some(b);
        }
        self.shown
    }
}

/// Whether GPUI has presented a frame of the toast, so that a press on it counts (#1498). Its window takes clicks from the
/// moment it is shown, but a window that has drawn nothing yet looks like the desktop or whatever is under it (on macOS
/// a toast once stayed blank over the Actions toolbar, and the next click meant for the toolbar ran the toast's click
/// action). The first render happens as the window opens, without presenting it; GPUI presents a frame only from a
/// frame request of the platform, and runs the next-frame callbacks at the start of that request, before presenting.
/// So the toast counts as drawn at the second frame request, which comes after the first one was presented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FirstFrame {
    /// The next-frame callback was asked for.
    requested: bool,
    /// The frame requests seen, up to [`Self::FRAMES`].
    frames: u8,
}

impl FirstFrame {
    /// The frame requests before the toast counts as drawn.
    const FRAMES: u8 = 2;

    /// A render: whether to ask for a next-frame callback, which calls [`Self::frame_requested`]. Asked for once.
    pub fn rendered(&mut self) -> bool {
        let ask = !self.requested && !self.takes_clicks();
        self.requested |= ask;
        ask
    }

    /// The platform asked for a frame: whether to ask for the next one's callback too.
    pub fn frame_requested(&mut self) -> bool {
        self.frames = (self.frames + 1).min(Self::FRAMES);
        !self.takes_clicks()
    }

    /// Whether a press on the toast counts.
    pub fn takes_clicks(&self) -> bool {
        self.frames >= Self::FRAMES
    }
}

/// Calls [`FirstFrame::frame_requested`] on the toast's next frame requests until it counts as drawn.
fn watch_first_frame(view: WeakEntity<NotificationWindow>, window: &Window) {
    window.on_next_frame(move |window, cx| {
        if view.update(cx, |this, _| this.first_frame.frame_requested()).unwrap_or(false) {
            watch_first_frame(view, window);
        }
    });
}

/// Where the tooltip of `size` for the hover button at `button` (card pixels, `button_size` square) goes in the toast
/// window: centred 4 px above the button (`Placement="Top"`, `VerticalOffset="-4"`), as ShareX's popup goes, but kept
/// inside the window (the card and its shadow margin), where ShareX's popup could reach past the card. On a whole
/// device pixel at `scale`, as Avalonia places a popup (`PixelPoint.FromPoint`).
pub fn tooltip_place(card: (f32, f32), button: (f32, f32), button_size: f32, size: (f32, f32), scale: f32) -> (f32, f32) {
    let room = (card.0 + 2.0 * SHADOW_MARGIN, card.1 + 2.0 * SHADOW_MARGIN);
    let anchor = (SHADOW_MARGIN + button.0, SHADOW_MARGIN + button.1, button_size, button_size);
    let (x, y) = crate::actions_toolbar::tooltip_origin(anchor, size, (0.0, 0.0, room.0, room.1));
    ((x * scale).floor() / scale, (y * scale).floor() / scale)
}

/// The scale of a pressed hover button (`Button.notification-action:pressed`, `RenderTransform` `scale(0.97)`).
const PRESSED_SCALE: f32 = 0.97;

/// The card's shadow's blur (`BoxShadow="0 0 15 #80000000"`), drawn with Avalonia's sigma by `sharex_ui::shadow`.
const SHADOW_BLUR: f32 = 15.0;

/// A monitor a notification can go on: its name, whether it is the primary one, whether the pointer is on it.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorChoice {
    pub name: String,
    pub primary: bool,
    pub has_cursor: bool,
}

/// `GetTargetScreen`: the monitor under the pointer, the primary one, or one by name. A specific monitor that is no
/// longer connected falls back to the primary monitor.
pub fn target_monitor(monitors: &[MonitorChoice], monitor: ToastWindowMonitor, device_name: &str) -> Option<usize> {
    let primary = monitors.iter().position(|m| m.primary).or((!monitors.is_empty()).then_some(0));
    let chosen = match monitor {
        ToastWindowMonitor::SpecificMonitor if !device_name.is_empty() => monitors.iter().position(|m| m.name.eq_ignore_ascii_case(device_name)),
        ToastWindowMonitor::ActiveMonitor => monitors.iter().position(|m| m.has_cursor),
        _ => None,
    };
    chosen.or(primary)
}

/// The GPUI display (by `display_ids`, in the displays' order) whose id is the monitor's `id`, where both name
/// displays by the same system id (`shared`: [`crate::sys::DISPLAY_IDS_ARE_CAPTURE_IDS`], macOS). GPUI puts every macOS
/// display at origin 0, so this is what tells two displays of the same size apart there (#376).
pub fn display_by_id(id: u32, display_ids: &[u64], shared: bool) -> Option<usize> {
    if !shared || id == 0 {
        return None;
    }
    display_ids.iter().position(|&d| d == u64::from(id))
}

/// The GPUI display of a monitor (`logical`: x, y, width, height), by its bounds. macOS reports every display at
/// origin 0, so there a display of the same size is taken when it is the only one.
pub fn match_display(logical: (f32, f32, f32, f32), displays: &[Bounds<Pixels>]) -> Option<usize> {
    let (x, y, w, h) = logical;
    let near = |a: Pixels, b: f32| (f32::from(a) - b).abs() < 2.0;
    let same_size = |b: &Bounds<Pixels>| near(b.size.width, w) && near(b.size.height, h);
    if let Some(i) = displays.iter().position(|b| same_size(b) && near(b.origin.x, x) && near(b.origin.y, y)) {
        return Some(i);
    }
    let mut local = displays.iter().enumerate().filter(|(_, b)| same_size(b) && near(b.origin.x, 0.0) && near(b.origin.y, 0.0));
    match (local.next(), local.next()) {
        (Some((i, _)), None) => Some(i),
        _ => None,
    }
}

/// [`match_display`], then, for a Wayland session where a fractional scale makes GPUI's display sizes and origins
/// differ from the monitors' logical rects (and GPUI's Wayland display list is in `HashMap` order): the unique display
/// with the monitor's origin, then, when there are as many displays as monitors, pairing monitors and displays by rank
/// sorted by `(x, y)` with a stable tie-break by `(width, height)`.
pub fn match_display_tolerant(index: usize, monitors: &[(f32, f32, f32, f32)], displays: &[Bounds<Pixels>]) -> Option<usize> {
    let logical = *monitors.get(index)?;
    if let Some(found) = match_display(logical, displays) {
        return Some(found);
    }
    let near = |a: Pixels, b: f32| (f32::from(a) - b).abs() < 2.0;
    let mut same_origin = displays.iter().enumerate().filter(|(_, b)| near(b.origin.x, logical.0) && near(b.origin.y, logical.1));
    if let (Some((i, _)), None) = (same_origin.next(), same_origin.next()) {
        return Some(i);
    }
    if monitors.len() != displays.len() {
        return None;
    }
    let mut mon_order: Vec<usize> = (0..monitors.len()).collect();
    mon_order.sort_by(|&a, &b| {
        let (ax, ay, aw, ah) = monitors[a];
        let (bx, by, bw, bh) = monitors[b];
        ax.total_cmp(&bx).then_with(|| ay.total_cmp(&by)).then_with(|| aw.total_cmp(&bw)).then_with(|| ah.total_cmp(&bh))
    });
    let mut disp_order: Vec<usize> = (0..displays.len()).collect();
    disp_order.sort_by(|&a, &b| {
        let (da, db) = (&displays[a], &displays[b]);
        f32::from(da.origin.x)
            .total_cmp(&f32::from(db.origin.x))
            .then_with(|| f32::from(da.origin.y).total_cmp(&f32::from(db.origin.y)))
            .then_with(|| f32::from(da.size.width).total_cmp(&f32::from(db.size.width)))
            .then_with(|| f32::from(da.size.height).total_cmp(&f32::from(db.size.height)))
    });
    let rank = mon_order.iter().position(|&m| m == index)?;
    disp_order.get(rank).copied()
}

// ---------------------------------------------------------------------------------------------------------------
// Showing

#[derive(Default)]
struct NotificationGlobal {
    window: Option<WindowHandle<NotificationWindow>>,
    /// Counts the notifications shown, so a notification still preparing its preview never replaces a newer one, and
    /// each system notification gets its own tag.
    generation: u64,
    /// The latest system notifications, by tag, for their responses. The desktop keeps each one until it is closed,
    /// so a click on an older one acts on that one.
    system: std::collections::VecDeque<(SharedString, Arc<NotificationConfig>)>,
    /// While a capture is about to read the screen, a notification waits here (the newest one) instead of opening.
    held: u32,
    pending: Option<(u64, NotificationConfig, Option<Arc<RenderImage>>)>,
}
impl Global for NotificationGlobal {}

/// Keeps notification windows from opening until [`release`], while a capture reads the screen.
pub fn hold(cx: &mut App) {
    cx.default_global::<NotificationGlobal>().held += 1;
}

/// Ends a [`hold`], and opens the notification that waited, if any.
pub fn release(cx: &mut App) {
    let global = cx.default_global::<NotificationGlobal>();
    global.held = global.held.saturating_sub(1);
    if global.held > 0 {
        return;
    }
    // Only when it is still the newest: a newer one still preparing its preview wins.
    if let Some((_, config, preview)) = global.pending.take().filter(|(g, ..)| *g == global.generation) {
        let place = placement(&config, cx);
        show_window(config, preview, place, cx);
    }
}

/// How many system notifications are remembered for their responses.
const SYSTEM_REMEMBERED: usize = 16;

/// Sets up the system notifications where the session plan uses them: the app's name and the response handler,
/// once, at startup (GPUI wants the identity before any window opens).
pub fn init(cx: &mut App) {
    // Also on a Wayland session that shows the card: a compositor without layer-shell falls back to the desktop.
    if base_presentation() == ToastPresentation::Window {
        return;
    }
    cx.set_app_identity("ShareX", "ShareX");
    // Notifications are sent on their own threads (see `show_system`); their button clicks come back here, to the
    // main thread, through this channel.
    let (sender, receiver) = async_channel::unbounded::<(SharedString, Option<String>)>();
    let _ = SYSTEM_RESPONSES.set(sender);
    cx.spawn(async move |cx| {
        while let Ok((tag, action_id)) = receiver.recv().await {
            cx.update(|cx| {
                let global = cx.default_global::<NotificationGlobal>();
                let Some(config) = global.system.iter().find(|(t, _)| *t == tag).map(|(_, c)| c.clone()) else { return };
                let action = match &action_id {
                    Some(id) => ToastClickAction::from_name(id).unwrap_or(ToastClickAction::CloseNotification),
                    // The body was clicked.
                    None => config.left_click_action,
                };
                run_action(action, &config, cx);
            });
        }
    })
    .detach();
}

/// The installed icon's theme name and desktop entry id for this app (`sharex`), when the desktop has them:
/// the install script (or package) puts `sharex.png` under an icon theme and `sharex.desktop` under
/// `applications`. Without them the notification carries the icon file instead. Looked up once per run.
fn installed_icon() -> Option<(&'static str, &'static str)> {
    static INSTALLED: std::sync::OnceLock<Option<(&'static str, &'static str)>> = std::sync::OnceLock::new();
    *INSTALLED.get_or_init(find_installed_icon)
}

fn find_installed_icon() -> Option<(&'static str, &'static str)> {
    const NAME: &str = "sharex";
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")));
    let mut dirs: Vec<std::path::PathBuf> = data_home.into_iter().collect();
    // An empty XDG_DATA_DIRS means the default, as an unset one does.
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|d| d.starts_with('/')).map(std::path::PathBuf::from));
    let has_entry = dirs.iter().any(|d| d.join("applications").join(format!("{NAME}.desktop")).is_file());
    let has_icon = dirs.iter().any(|d| ["256x256", "128x128", "64x64", "48x48"].iter().any(|s| d.join("icons/hicolor").join(s).join("apps").join(format!("{NAME}.png")).is_file()));
    (has_entry && has_icon).then_some((NAME, NAME))
}

/// Where a desktop notification's button clicks are sent (set by [`init`]).
static SYSTEM_RESPONSES: std::sync::OnceLock<async_channel::Sender<(SharedString, Option<String>)>> = std::sync::OnceLock::new();

/// The ShareX icon as a PNG file the notification server can read: written once per run and icon
/// (`UseWhiteShareXIcon`) next to the user's caches.
fn notification_icon() -> Option<std::path::PathBuf> {
    static ICONS: [std::sync::OnceLock<Option<std::path::PathBuf>>; 2] = [std::sync::OnceLock::new(), std::sync::OnceLock::new()];
    let white = crate::app_icon::use_white_icon();
    ICONS[white as usize].get_or_init(|| {
        let dir = std::env::var_os("XDG_CACHE_HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))?
            .join("sharex");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(if white { "notification-icon-white.png" } else { "notification-icon.png" });
        crate::app_icon::image(128)?.save_with_format(&path, image::ImageFormat::Png).ok()?;
        Some(path)
    })
    .clone()
}

/// `NotificationWindow.Show`: shows a notification, replacing the one on screen.
pub fn show(config: NotificationConfig, cx: &mut App) {
    // Nothing to show: no time, or no text and no image (in memory or from an image file).
    let image_file = config.file_path.as_deref().is_some_and(sharex_core::files::is_image_file);
    if !config.is_valid() || (config.image.is_none() && !image_file && config.text.trim().is_empty()) {
        return;
    }
    let global = cx.default_global::<NotificationGlobal>();
    global.generation += 1;
    let generation = global.generation;
    if presentation() == ToastPresentation::DesktopNotification {
        show_system(config, generation, cx);
        return;
    }
    // The preview is loaded and scaled off the UI thread; a newer notification shown meanwhile wins. The scale for the
    // preview's resolution is the target monitor's now; the window's place is decided when it opens.
    let scale = placement(&config, cx).scale;
    let work = sharex_ui::large_stack::spawn("notification-preview", move || {
        let mut config = config;
        // A file's preview comes from the file when there is no image in memory.
        if config.image.is_none()
            && let Some(path) = config.file_path.as_deref().filter(|p| sharex_core::files::is_image_file(p) && p.is_file())
        {
            config.image = sharex_imaging::load_image(path).ok().map(Arc::new);
        }
        let preview = config.image.as_ref().map(|image| {
            let (w, h) = preview_size((image.width(), image.height()), config.size);
            let (pw, ph) = (((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1));
            if (pw, ph) == image.dimensions() {
                sharex_editor::surface::render_image(image, 0, 0, pw, ph)
            } else {
                // `CreatePreview`: Skia's Mitchell cubic, which keeps edges as sharp as ShareX shows them.
                let resized = sharex_history_ui::resize_preview(image, pw, ph);
                sharex_editor::surface::render_image(&resized, 0, 0, pw, ph)
            }
        });
        (config, preview)
    });
    cx.spawn(async move |cx| {
        let (config, preview) = match work.await {
            Ok(ready) => ready,
            Err(e) => {
                log::error!("{e}");
                return;
            }
        };
        cx.update(|cx| {
            if cx.default_global::<NotificationGlobal>().generation != generation {
                return;
            }
            if config.image.is_none() && config.text.trim().is_empty() {
                return;
            }
            let global = cx.default_global::<NotificationGlobal>();
            if global.held > 0 {
                global.pending = Some((generation, config, preview));
                return;
            }
            let place = placement(&config, cx);
            show_window(config, preview, place, cx);
        });
    })
    .detach();
}

/// `TaskHelpers.ShowNotificationTip`: a text notification with the default task's settings. `duration` (ms) replaces
/// the settings' duration.
pub fn show_tip(text: &str, title: &str, duration: Option<u32>, cx: &mut App) {
    let general = AppState::get(cx).config.default_task_settings.general();
    let mut config = NotificationConfig::from_general(&general);
    if let Some(d) = duration {
        config.duration = d;
    }
    config.title = title.to_string();
    config.text = text.to_string();
    show(config, cx);
}

/// A task's tip, when the task shows notifications (`ShowToastNotificationAfterTaskCompleted`).
pub fn show_task_tip(general: &TaskSettingsGeneral, text: &str, title: &str, duration: Option<u32>, cx: &mut App) {
    if general.show_toast_notification_after_task_completed {
        show_tip(text, title, duration, cx);
    }
}

/// "ShareX - " and a title, as ShareX titles its notifications.
pub fn sharex_title(title: &str) -> String {
    format!("ShareX - {title}")
}

/// What a finished task shows (`TaskManager.Task_TaskCompleted`).
pub struct TaskResult {
    /// The result text: the URL, or the file path when nothing was uploaded, after `BalloonTipContentFormat`.
    pub text: String,
    pub url: Option<String>,
    pub file_path: Option<PathBuf>,
    pub image: Option<Arc<image::RgbaImage>>,
}

/// `DisableNotificationsOnFullscreen`: a finished or failed task says nothing while a full screen application is in
/// front.
fn hidden_on_fullscreen(general: &TaskSettingsGeneral) -> bool {
    general.disable_notifications_on_fullscreen && sharex_tools::inspect_window::is_active_window_fullscreen()
}

/// Whether the settings allow the completed-task toast. `fullscreen_in_front` is only asked when the setting needs it.
pub(crate) fn completed_toast_allowed(general: &TaskSettingsGeneral, fullscreen_in_front: impl FnOnce() -> bool) -> bool {
    general.show_toast_notification_after_task_completed && !(general.disable_notifications_on_fullscreen && fullscreen_in_front())
}

/// The notification of a task that completed: the result and the image, with the task's click actions.
pub fn show_task_completed(general: &TaskSettingsGeneral, result: TaskResult, cx: &mut App) -> bool {
    if (result.text.is_empty() && result.image.is_none()) || !completed_toast_allowed(general, sharex_tools::inspect_window::is_active_window_fullscreen) {
        return false;
    }
    let mut config = NotificationConfig::from_general(general).with_click_actions(general);
    config.title = sharex_title(tr(m::TaskManager_task_UploadCompleted_ShareX___Task_completed));
    config.text = result.text;
    config.url = result.url.filter(|u| !u.trim().is_empty());
    config.file_path = result.file_path;
    config.image = result.image;
    show(config, cx);
    true
}

/// The notification of a task that failed: its first error, for five seconds.
pub fn show_task_error(general: &TaskSettingsGeneral, error: &str, cx: &mut App) {
    if !error.is_empty() && !hidden_on_fullscreen(general) {
        show_task_tip(general, error, &sharex_title(tr(m::TaskManager_task_UploadCompleted_Error)), Some(5000), cx);
    }
}

/// `CloseActiveWindowAsync`: closes the notification on screen, before a capture (`ToastWindowAutoHide`). Returns
/// whether one was open, so a capture can give the screen a frame to drop it.
pub fn close_active(cx: &mut App) -> bool {
    let global = cx.default_global::<NotificationGlobal>();
    // A notification still preparing its preview is not shown either, so it cannot appear in the capture. ShareX
    // would still show one posted just before (it has no preparing step); keeping it out of the screenshot is the
    // point of the setting.
    global.generation += 1;
    global.pending = None;
    let Some(handle) = global.window.take() else { return false };
    close_window(handle, cx)
}

/// Closes a notification window at once, and the one it was replacing if that is still up; whether it was open.
fn close_window(handle: WindowHandle<NotificationWindow>, cx: &mut App) -> bool {
    let closed = handle.update(cx, |view, window, _| {
        view.closed = true;
        // Hidden now on Windows; GPUI destroys the window later.
        crate::platform::hide_window_now(window);
        window.remove_window();
        view.replaces.take()
    });
    if let Ok(Some(previous)) = closed {
        close_window(previous, cx);
    }
    closed.is_ok()
}

/// How a toast is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastPresentation {
    /// ShareX's own popup window (Windows, macOS, and Linux when the owner forces it).
    Window,
    /// The same card as a wlr-layer-shell surface: Wayland compositors do not place or tile it.
    LayerWindow,
    /// A notification through the desktop's notification service (`org.freedesktop.Notifications`).
    DesktopNotification,
}

/// Decides how toasts are shown. `os` is `std::env::consts::OS`; `wayland` is whether GPUI will use Wayland
/// (`WAYLAND_DISPLAY` set and not empty); `planned` is the session plan's first notifications backend, which already
/// carries the owner's override; `forced` is whether `SHAREX_BACKEND_NOTIFICATIONS` is set (and valid).
///
/// `SHAREX_BACKEND_NOTIFICATIONS`: `notifications` forces the desktop notification; `in-app` (or `portal-notification`,
/// which has no sender of its own yet) forces ShareX's popup window, which a Wayland compositor may tile. Unset, a
/// Wayland session shows the layer surface and any other Linux session follows the plan (the desktop notification).
pub fn toast_presentation(os: &str, wayland: bool, planned: Option<sharex_session::Backend>, forced: bool) -> ToastPresentation {
    use sharex_session::Backend;
    if os != "linux" {
        return ToastPresentation::Window;
    }
    let desktop = planned == Some(Backend::FreedesktopNotifications);
    match (forced, wayland, desktop) {
        (false, true, _) => ToastPresentation::LayerWindow,
        (_, _, true) => ToastPresentation::DesktopNotification,
        _ => ToastPresentation::Window,
    }
}

/// Whether GPUI opens its windows on Wayland: its Linux backend picks Wayland when `WAYLAND_DISPLAY` is set and not
/// empty, else X11, and ignores `XDG_SESSION_TYPE` (the same rule as Region Capture's).
pub fn session_is_wayland(wayland_display: Option<&str>) -> bool {
    wayland_display.is_some_and(|d| !d.is_empty())
}

/// The presentation the session and the environment give, decided once.
fn base_presentation() -> ToastPresentation {
    use sharex_session::Feature;
    static BASE: std::sync::OnceLock<ToastPresentation> = std::sync::OnceLock::new();
    *BASE.get_or_init(|| {
        let os = std::env::consts::OS;
        if os != "linux" {
            return ToastPresentation::Window;
        }
        let profile = sharex_session::SessionProfile::detect();
        let overrides = sharex_session::Overrides::from_process();
        let plan = sharex_session::plan(&profile, &overrides);
        let planned = plan.get(Feature::Notifications).first().copied();
        // An override counts when the plan took it (it leaves the one backend), not when it named something unknown.
        let forced = overrides.forced.contains_key(&Feature::Notifications) && plan.get(Feature::Notifications).len() == 1;
        let wayland = session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref());
        let presentation = toast_presentation(os, wayland, planned, forced);
        log::info!("notifications: {} ({presentation:?})", planned.map(sharex_session::Backend::name).unwrap_or("none"));
        presentation
    })
}

/// Set once a compositor refused a layer surface: later toasts go straight to the desktop notification.
static LAYER_SHELL_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn presentation() -> ToastPresentation {
    match base_presentation() {
        ToastPresentation::LayerWindow if LAYER_SHELL_REFUSED.load(std::sync::atomic::Ordering::Relaxed) => ToastPresentation::DesktopNotification,
        other => other,
    }
}

/// The card as a layer surface: which edges it is anchored to, the margins (top, right, bottom, left) and the size
/// of the surface (the card and its shadow margin), all in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerToast {
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub left: bool,
    pub margin: (f32, f32, f32, f32),
    pub size: (f32, f32),
}

/// The anchors for a placement: one edge per axis, none on an axis where the card is centred (the compositor centres
/// a surface that is not anchored on that axis; with no anchor it sits in the middle). The margin is the card's
/// `inset` from the edge less the shadow margin, as in [`window_origin`], on the anchored edges only. `size` is never
/// below 1x1: a 0x0 surface becomes a 0x0 viewport, a protocol error that drops the connection.
pub fn layer_toast(placement: ContentAlignment, window: (f32, f32), inset: f32, shadow: f32) -> LayerToast {
    use ContentAlignment::*;
    let margin = inset.max(0.0) - shadow;
    let top = matches!(placement, TopLeft | TopCenter | TopRight);
    let bottom = matches!(placement, BottomLeft | BottomCenter | BottomRight);
    let left = matches!(placement, TopLeft | MiddleLeft | BottomLeft);
    let right = matches!(placement, TopRight | MiddleRight | BottomRight);
    let edge = |on: bool| if on { margin } else { 0.0 };
    LayerToast { top, right, bottom, left, margin: (edge(top), edge(right), edge(bottom), edge(left)), size: (window.0.max(1.0), window.1.max(1.0)) }
}

fn show_system(mut config: NotificationConfig, generation: u64, cx: &mut App) {
    // The desktop shows no preview, so the image is not loaded, nor kept when the actions use the file.
    if config.has_file() {
        config.image = None;
    }
    let actions: Vec<(String, String)> = config.visible_buttons().into_iter().map(|b| (b.action.name().to_string(), button_label(b))).collect();
    let title = if config.title.is_empty() { "ShareX".to_string() } else { config.title.clone() };
    let tag = SharedString::from(format!("{SYSTEM_TAG}-{generation}"));
    let icon = notification_icon();
    let installed = installed_icon();
    let body = config.text.clone();
    let global = cx.default_global::<NotificationGlobal>();
    global.system.push_back((tag.clone(), Arc::new(config)));
    while global.system.len() > SYSTEM_REMEMBERED {
        global.system.pop_front();
    }
    let responses = SYSTEM_RESPONSES.get().cloned();
    let sent = crate::sys::notify::send(
        crate::sys::notify::DesktopNotification { app_name: "ShareX", title: &title, body: &body, actions: &actions, icon: icon.as_deref(), icon_name: installed.map(|i| i.0), desktop_entry: installed.map(|i| i.1) },
        move |action| {
            if let Some(responses) = responses {
                let _ = responses.try_send((tag, action));
            }
        },
    );
    if !sent {
        log::warn!("could not start the notification thread");
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Running actions

/// `ExecuteAction`: runs a click or button action. An action with nothing to act on does nothing.
pub fn run_action(action: ToastClickAction, config: &NotificationConfig, cx: &mut App) {
    if action == ToastClickAction::CloseNotification || !can_execute(action, config) {
        return;
    }
    let file = config.file_path.clone().filter(|p| !p.as_os_str().is_empty());
    let in_memory = config.has_image_in_memory().then(|| config.image.clone()).flatten();
    let log_err = |r: anyhow::Result<()>| {
        if let Err(e) = r {
            log::error!("notification action {} failed: {e:#}", action.name());
        }
    };
    match action {
        ToastClickAction::AnnotateImage => match (in_memory, file) {
            (Some(image), _) => crate::jobs::annotate_image((*image).clone(), cx),
            (None, Some(path)) => crate::jobs::annotate_image_from_file(&path, cx),
            _ => {}
        },
        ToastClickAction::CopyImageToClipboard => match (in_memory, file) {
            (Some(image), _) => log_err(sharex_core::clipboard::copy_image(&image)),
            (None, Some(path)) => log_err(sharex_core::clipboard::copy_image_from_file(&path)),
            _ => {}
        },
        ToastClickAction::CopyFile => {
            if let Some(path) = file {
                log_err(sharex_core::clipboard::copy_file(&path));
            }
        }
        ToastClickAction::CopyFilePath => {
            if let Some(path) = file {
                log_err(sharex_core::clipboard::copy_text(&path.to_string_lossy()));
            }
        }
        ToastClickAction::CopyUrl => {
            let text = config.url.clone().filter(|u| !u.trim().is_empty()).or_else(|| file.map(|p| p.to_string_lossy().into_owned()));
            if let Some(text) = text {
                log_err(sharex_core::clipboard::copy_text(&text));
            }
        }
        ToastClickAction::OpenFile => {
            if let Some(path) = file {
                crate::tasks::open_file(&path, cx);
            }
        }
        ToastClickAction::OpenFolder => {
            if let Some(path) = file {
                crate::tasks::open_folder_with_file(&path, cx);
            }
        }
        ToastClickAction::OpenUrl => match (config.url.as_deref().filter(|u| !u.trim().is_empty()), file) {
            (Some(url), _) => sharex_core::shell::open_url(url),
            (None, Some(path)) => crate::tasks::open_file(&path, cx),
            _ => {}
        },
        ToastClickAction::Upload => {
            let task = AppState::get(cx).default_task_settings();
            match (in_memory, file) {
                (Some(image), _) => {
                    // `UploadManager.UploadImage`: always an upload, whatever the clipboard upload settings say.
                    let mut task = task;
                    task.after_capture_job = sharex_core::AfterCaptureTasks::UploadImageToHost;
                    crate::tasks::run_capture_task((*image).clone(), Default::default(), task, cx);
                }
                (None, Some(path)) => crate::upload_jobs::upload_file(path, task, cx),
                _ => {}
            }
        }
        // `TaskHelpers.PinToScreen(image)` or `(filePath)`, with the default task settings.
        ToastClickAction::PinToScreen => {
            let task = AppState::get(cx).default_task_settings();
            match (in_memory, file) {
                (Some(image), _) => crate::pin_to_screen::pin_image((*image).clone(), &task, cx),
                (None, Some(path)) => crate::pin_to_screen::pin_file(&path, &task, cx),
                _ => {}
            }
        }
        // `ConfirmFileDelete`, then `FileHelpers.DeleteFile(filePath, sendToRecycleBin: true)`.
        ToastClickAction::DeleteFile => {
            if let Some(path) = file {
                delete_file(path, cx);
            }
        }
        ToastClickAction::CloseNotification => {}
    }
}

/// The file of a notification to the Recycle Bin or the trash, asked first while `ShowFileDeleteConfirmation` is on
/// (Yes with "Don't remind me again" turns it off).
fn delete_file(path: std::path::PathBuf, cx: &mut App) {
    let delete = move |cx: &mut App| {
        if !path.is_file() {
            return;
        }
        match crate::sys::recycle::send_to_recycle_bin(&path) {
            Ok(()) => log::info!("File sent to the trash: {}", path.display()),
            Err(e) => {
                log::warn!("{} was not deleted: {e}", path.display());
                // Windows shows the shell's own dialog.
                if !cfg!(windows) {
                    crate::message_box::show_over_active(crate::main_window::task_menu::delete_failed_message(&[path]), |_, _, _| {}, cx);
                }
            }
        }
    };
    if !AppState::get(cx).config.show_file_delete_confirmation {
        delete(cx);
        return;
    }
    let mb = crate::main_window::task_menu::file_delete_confirmation();
    crate::message_box::show_over_active(
        mb,
        move |result, dont_remind, cx| {
            let (delete_it, turn_off) = crate::main_window::task_menu::file_delete_answer(result, dont_remind);
            if turn_off {
                let state = AppState::get_mut(cx);
                state.config.show_file_delete_confirmation = false;
                state.save();
            }
            if delete_it {
                delete(cx);
            }
        },
        cx,
    );
}

// ---------------------------------------------------------------------------------------------------------------
// The window

/// The card's size and what decides it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CardLayout {
    width: f32,
    height: f32,
    /// The preview's size, for an image notification.
    preview: Option<(f32, f32)>,
    /// What a text notification shows, for its height at a scale: (title, body lines, buttons, `ToastWindowSize.Height`).
    text: Option<(bool, usize, Option<f32>, i32)>,
}

fn card_layout(config: &NotificationConfig, body_lines: impl FnOnce(f32) -> usize) -> CardLayout {
    if let Some(image) = &config.image {
        let (w, h) = preview_size((image.width(), image.height()), config.size);
        return CardLayout { width: w + 2.0, height: h + 2.0, preview: Some((w, h)), text: None };
    }
    let width = text_card_width(config.size.0);
    let lines = if config.text.trim().is_empty() { 0 } else { body_lines(body_wrap_width(width)) };
    let buttons = (!config.visible_buttons().is_empty()).then(|| config.button_size());
    let text = (!config.title.trim().is_empty(), lines, buttons, config.size.1);
    let height = text_card_height(text.0, text.1, text.2, text.3);
    CardLayout { width, height, preview: None, text: Some(text) }
}

/// The body's line count when wrapped at `width`, as the window will lay it out ([`wrap_text`]), counted up to one
/// line past what the card shows.
fn count_body_lines(text: &str, width: f32, cx: &App) -> usize {
    let theme = sharex_ui::Theme::get(cx);
    // SemiBold, as ShareX's `TextBlock` style sets it.
    let font = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(theme.font_family) };
    let shaper = gpui::WindowTextSystem::new(cx.text_system().clone());
    wrap_text(text, width, BODY_MAX_LINES + 1, |paragraph| pen_positions(paragraph, &font, 13.0, &shaper)).1.len().max(1)
}

/// Avalonia's paragraphs, the text between its required line breaks (CR LF, CR, LF, VT, FF, NEL, LS and PS). A text
/// that ends with a line break has an empty paragraph after it, as `TextLayout.CreateTextLines` adds an empty line
/// (measured on the reference: "One line\n" makes a card two body lines tall).
fn paragraphs(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(&text[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && chars.next_if(|&(_, n)| n == '\n').is_some() {
                start += 1;
            }
        }
    }
    out.push(&text[start..]);
    out
}

/// The pen position at each cluster start of `paragraph` and at its end, as GPUI's text system shapes it in one run.
/// `shaper` is a [`gpui::WindowTextSystem`] over the app's text system: the toast measures before its window exists.
fn pen_positions(paragraph: &str, font: &gpui::Font, size: f32, shaper: &gpui::WindowTextSystem) -> Vec<(usize, f32)> {
    let run = gpui::TextRun { len: paragraph.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let layout = shaper.layout_line(paragraph, px(size), &[run], None);
    let glyphs = layout.runs.iter().flat_map(|r| r.glyphs.iter().map(|g| (f32::from(g.position.x), g.index))).collect();
    pen_from_glyphs(glyphs, f32::from(layout.width), paragraph.len())
}

/// The pen positions in text order from shaped glyphs (each its x on the line and its byte index) and the line's
/// width. Glyphs sit in visual order, so a right-to-left run runs backwards: each glyph's advance comes from its place
/// on the line, and the clusters are added up in text order.
fn pen_from_glyphs(mut glyphs: Vec<(f32, usize)>, width: f32, len: usize) -> Vec<(usize, f32)> {
    glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut clusters: Vec<(usize, f32)> = glyphs.iter().enumerate().map(|(k, &(x, index))| (index, glyphs.get(k + 1).map_or(width, |g| g.0) - x)).collect();
    clusters.sort_by_key(|c| c.0);
    let mut pen: Vec<(usize, f32)> = Vec::with_capacity(clusters.len() + 1);
    let mut x = 0.0;
    for (index, advance) in clusters {
        // A cluster of several glyphs is one stop, as wide as all of them.
        if pen.last().is_none_or(|p| p.0 != index) {
            pen.push((index, x));
        }
        x += advance;
    }
    pen.push((len, x));
    pen
}

/// Where Avalonia ends the lines of one paragraph wrapped at `width` (`TextFormatterImpl.PerformTextWrapping`), as
/// byte ranges that keep the spaces hanging past the width. `pen` is [`pen_positions`]. `last` is the text's last
/// paragraph, the only one no line break ends. At most `limit` lines.
///
/// Each line takes the clusters whose advances fit the width (`MeasureLength`), or its first cluster when none does,
/// and ends at the last UAX #14 break opportunity whose text, without the spaces before the break, fits: spaces after
/// the last word hang past the width, and a word that doesn't fit goes down whole, leaving a short word before it alone.
/// Only a line with no opportunity in reach (an over-long word, a path without spaces) breaks at what fits.
fn wrap_paragraph(paragraph: &str, pen: &[(usize, f32)], width: f32, last: bool, limit: usize) -> Vec<(usize, usize)> {
    let x_at = |i: usize| pen.get(pen.partition_point(|p| p.0 < i)).or(pen.last()).map_or(0.0, |p| p.1);
    let mut lines = Vec::new();
    let mut start = 0;
    while lines.len() < limit {
        let rest = &paragraph[start..];
        if rest.is_empty() {
            if lines.is_empty() {
                lines.push((start, start));
            }
            break;
        }
        let x0 = x_at(start);
        // The cluster boundaries after the line's start, with the advance up to each.
        let mut after = pen.iter().filter(|p| p.0 > start).map(|&(b, x)| (b - start, x - x0));
        let fit = after.clone().take_while(|p| p.1 <= width + 0.001).last().map(|p| p.0);
        let fit = fit.unwrap_or_else(|| after.next().map_or(rest.len(), |p| p.0));
        // When only spaces after the paragraph's last word overflow, the required break after them is within reach and
        // they hang; at the end of the text there is none, so the line stops where they stop fitting and the rest of
        // them make lines of their own (measured on the reference: "abc" and 120 spaces make a card two lines tall).
        let mut end = if last { fit } else { rest.len() };
        let mut previous = None;
        for (wrap, _) in unicode_linebreak::linebreaks(rest) {
            let measure = rest[..wrap].trim_end_matches(' ').len();
            if measure > fit {
                end = previous.unwrap_or(fit);
                break;
            }
            previous = Some(wrap);
        }
        lines.push((start, start + end));
        start += end;
    }
    lines
}

/// `text` wrapped at `width` as Avalonia wraps a `TextBlock` with `TextWrapping="Wrap"`: its [`paragraphs`] and their
/// lines ([`wrap_paragraph`]), each as its paragraph and byte range in it, no more than `limit` lines. `pen` shapes a
/// paragraph ([`pen_positions`]).
fn wrap_text(text: &str, width: f32, limit: usize, mut pen: impl FnMut(&str) -> Vec<(usize, f32)>) -> (Vec<&str>, Vec<(usize, usize, usize)>) {
    let paragraphs = paragraphs(text);
    let mut lines = Vec::new();
    for (p, paragraph) in paragraphs.iter().enumerate() {
        if lines.len() >= limit {
            break;
        }
        let last = p + 1 == paragraphs.len();
        let wrapped = wrap_paragraph(paragraph, &pen(paragraph), width, last, limit - lines.len());
        lines.extend(wrapped.into_iter().map(|(start, end)| (p, start, end)));
    }
    (paragraphs, lines)
}

/// The wrapped lines of `paragraphs` (each line its paragraph and byte range in it) cut to `max_lines`, as Avalonia's
/// `MaxLines` and `TextTrimming` do (`TextLayout.CreateTextLines`): only the last line kept is cut, by `cut`, which
/// gets it with its trailing spaces; and only when wrapping broke it, not when it ends its paragraph. Measured on the
/// reference: a last line that ends at a line break keeps no "…" however long it is ("The sixth line is quite long,
/// nearly full", "abcd", "i" before more lines), nor before a blank line. The lines come back joined by line breaks.
fn clamp_lines(paragraphs: &[&str], lines: &[(usize, usize, usize)], max_lines: usize, cut: impl FnOnce(&str) -> String) -> String {
    let text = |&(p, start, end): &(usize, usize, usize)| &paragraphs[p][start..end];
    if lines.len() <= max_lines || max_lines == 0 {
        return lines.iter().map(|l| text(l).trim_end()).collect::<Vec<_>>().join("\n");
    }
    let mut kept: Vec<String> = lines[..max_lines - 1].iter().map(|l| text(l).trim_end().to_string()).collect();
    let (p, _, end) = lines[max_lines - 1];
    let last = text(&lines[max_lines - 1]);
    kept.push(if end == paragraphs[p].len() { last.trim_end().to_string() } else { cut(last) });
    kept.join("\n")
}

/// The word-break classes of UAX #29 (Avalonia's `WordBreakClass`) for the characters toast text holds: letters,
/// digits, the marks that join them (`.` `'` `:` `,` `_` ...), spaces, line breaks and combining marks; everything else
/// is `Other`, a segment of its own (a path's `\` and `/`, brackets, dashes, ideographs and kana).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordClass {
    Cr,
    Lf,
    Newline,
    Space,
    Letter,
    Numeric,
    MidLetter,
    MidNumLet,
    MidNum,
    ExtendNumLet,
    Extend,
    Other,
}

fn word_class(c: char) -> WordClass {
    use WordClass::*;
    match c {
        '\r' => Cr,
        '\n' => Lf,
        '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => Newline,
        ' ' | '\u{1680}' | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}' | '\u{205F}' | '\u{3000}' => Space,
        ':' | '\u{B7}' | '\u{387}' | '\u{55F}' | '\u{5F4}' | '\u{2027}' | '\u{FE13}' | '\u{FE55}' | '\u{FF1A}' => MidLetter,
        '.' | '\'' | '\u{2018}' | '\u{2019}' | '\u{2024}' | '\u{FE52}' | '\u{FF07}' | '\u{FF0E}' => MidNumLet,
        ',' | ';' | '\u{37E}' | '\u{589}' | '\u{60C}' | '\u{60D}' | '\u{66C}' | '\u{7F8}' | '\u{2044}' | '\u{FE10}' | '\u{FE14}' | '\u{FE50}'
        | '\u{FE54}' | '\u{FF0C}' | '\u{FF1B}' => MidNum,
        '_' | '\u{202F}' | '\u{203F}' | '\u{2040}' | '\u{2054}' | '\u{FE33}' | '\u{FE34}' | '\u{FE4D}'..='\u{FE4F}' | '\u{FF3F}' => ExtendNumLet,
        '\u{AD}' | '\u{200C}' | '\u{200D}' | '\u{200E}' | '\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{300}'..='\u{36F}'
        | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE00}'..='\u{FE0F}' | '\u{FE20}'..='\u{FE2F}'
        | '\u{3099}' | '\u{309A}' | '\u{1F3FB}'..='\u{1F3FF}' => Extend,
        // Ideographs and kana are not `ALetter`: each is a segment of its own.
        '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3134F}' => Other,
        // Letters, Roman numerals included, and the letters among superscripts and circled characters (ⁿ, ₐ, Ⓐ).
        c if c.is_alphabetic() => Letter,
        // Superscripts, fractions and circled numbers are numbers but not `Numeric`.
        '\u{B2}' | '\u{B3}' | '\u{B9}' | '\u{BC}'..='\u{BE}' | '\u{2070}'..='\u{209F}' | '\u{2150}'..='\u{215F}' | '\u{2460}'..='\u{24FF}'
        | '\u{2776}'..='\u{2793}' => Other,
        c if c.is_numeric() => Numeric,
        _ => Other,
    }
}

/// The word segments of `text` as byte ranges, by UAX #29's rules for [`WordClass`] (WB3 to WB13b): a word of letters
/// and digits holds `.` `'` `:` between letters and `.` `,` `;` between digits (`file.txt`, `don't`, `1,000.5`), `_`
/// joins (`snake_case`), spaces run together, combining marks stay with what they follow, and `\r\n` is one segment.
fn word_segments(text: &str) -> Vec<(usize, usize)> {
    use WordClass::*;
    // WB4: a combining mark or format character belongs to the character before it, unless that is a line break.
    let mut units: Vec<(usize, WordClass)> = Vec::new();
    for (i, c) in text.char_indices() {
        let class = word_class(c);
        if class == Extend && units.last().is_some_and(|&(_, k)| !matches!(k, Cr | Lf | Newline)) {
            continue;
        }
        units.push((i, class));
    }
    let mid_letter = |k: WordClass| matches!(k, MidLetter | MidNumLet);
    let mid_number = |k: WordClass| matches!(k, MidNum | MidNumLet);
    let mut segments = Vec::new();
    let mut start = 0;
    for j in 1..units.len() {
        let (a, b) = (units[j - 1].1, units[j].1);
        let before = j.checked_sub(2).map(|i| units[i].1);
        let after = units.get(j + 1).map(|u| u.1);
        let join = match (a, b) {
            (Cr, Lf) => true,
            (Cr | Lf | Newline, _) | (_, Cr | Lf | Newline) => false,
            (Space, Space) => true,
            (Letter | Numeric, Letter | Numeric) => true,
            (Letter, m) if mid_letter(m) => after == Some(Letter),
            (m, Letter) if mid_letter(m) => before == Some(Letter),
            (Numeric, m) if mid_number(m) => after == Some(Numeric),
            (m, Numeric) if mid_number(m) => before == Some(Numeric),
            (Letter | Numeric | ExtendNumLet, ExtendNumLet) | (ExtendNumLet, Letter | Numeric) => true,
            _ => false,
        };
        if !join {
            segments.push((start, units[j].0));
            start = units[j].0;
        }
    }
    if !text.is_empty() {
        segments.push((start, text.len()));
    }
    segments
}

/// `TextEllipsisHelper.Collapse` with `isWordEllipsis`: a cut after byte `length` of `line` steps back to the end of
/// the last word segment that ends before it, or to the start of a run of spaces. A segment that ends right at the cut
/// doesn't count, so a word that just fits is dropped too, and a first word that doesn't fit leaves nothing.
fn word_cut(line: &str, length: usize) -> usize {
    let mut cut = 0;
    for (start, end) in word_segments(line) {
        if end == 0 || end >= length {
            break;
        }
        let space = line[start..].chars().next().is_some_and(|c| word_class(c) == WordClass::Space);
        cut = if space { start } else { end };
    }
    cut
}

/// The last kept line cut short with "…" as `TextEllipsisHelper.Collapse` cuts it, at the line's own width with its
/// trailing spaces (`CollapseForTruncation`): a line narrower than "…" is drawn empty; otherwise it keeps the clusters
/// that fit with "…" after them, spaces included (`CharacterEllipsis`), or, with `words`, only up to a word segment
/// ([`word_cut`], `WordEllipsis`). `pen` is the line's [`pen_positions`]: the reference adds up the shaped glyphs'
/// advances (`TryMeasureCharacters`), kerning included. `ellipsis` is the width of "…".
fn ellipsis_line(line: &str, pen: &[(usize, f32)], ellipsis: f32, words: bool) -> String {
    let width = pen.last().map_or(0.0, |p| p.1);
    if width < ellipsis {
        return String::new();
    }
    // `FindLeadingCharCountWithinWidth`: the clusters whose advances add up to the room left, give or take rounding.
    let room = width - ellipsis;
    let mut length = 0;
    for &(end, x) in pen.iter().skip(1) {
        if x > room + 0.001 {
            break;
        }
        length = end;
    }
    if words && length > 0 && length < line.len() {
        length = word_cut(line, length);
    }
    format!("{}…", &line[..length])
}

/// `text` as Avalonia lays a `TextBlock` with `TextWrapping="Wrap"`, `MaxLines` and a `TextTrimming` out at `width`:
/// wrapped, and the last line kept cut short with "…" ([`ellipsis_line`]) when wrapping broke it and more is left
/// ([`clamp_lines`]); `words` is `WordEllipsis`, otherwise `CharacterEllipsis`.
fn clamp_text(text: &str, font: gpui::Font, size: f32, width: f32, max_lines: usize, words: bool, cx: &App) -> String {
    // One line past `max_lines` tells whether more is left.
    let limit = if max_lines == 0 { usize::MAX } else { max_lines + 1 };
    let shaper = gpui::WindowTextSystem::new(cx.text_system().clone());
    let (paragraphs, lines) = wrap_text(text, width, limit, |paragraph| pen_positions(paragraph, &font, size, &shaper));
    clamp_lines(&paragraphs, &lines, max_lines, |line| {
        let ellipsis = sharex_ui::fonts::line_width(&shaper, "…", &font, size);
        ellipsis_line(line, &pen_positions(line, &font, size, &shaper), ellipsis, words)
    })
}

/// A monitor's work area in GPUI's logical coordinates, with its display and scale.
#[derive(Clone, Copy)]
struct Placement {
    area: Bounds<Pixels>,
    display: Option<gpui::DisplayId>,
    scale: f32,
    /// Desktop pixels per GPUI point on the monitor ([`desktop_scale`]); `None` when no monitor was found.
    desktop_scale: Option<f32>,
}

/// Desktop pixels per GPUI point on the monitor `m`: its scale factor on Windows and Linux, but on macOS the largest
/// monitor scale, as desktop pixels there are global points times that ([`sharex_capture::cursor_position`]). Turning a
/// pointer position into points with the monitor's own scale puts it wrong on a Mac with mixed display scales.
pub(crate) fn desktop_scale(m: &sharex_capture::MonitorInfo) -> f32 {
    grid_scale(std::env::consts::OS, m.bounds.width, m.logical.2, m.scale_factor)
}

/// The pixel/point ratio only on macOS: on X11 `logical` is xcap's width rounded down to whole points (2560 / 1.5 gives
/// 1706), so the ratio there is a little off the scale GPUI uses.
fn grid_scale(os: &str, pixel_width: u32, logical_width: f32, scale_factor: f32) -> f32 {
    if os == "macos" && logical_width > 0.0 && pixel_width > 0 {
        pixel_width as f32 / logical_width
    } else {
        scale_factor.max(0.1)
    }
}

/// The area a toast goes in on the monitor at `logical` (GPUI's units): its `work` area where the desktop has a panel
/// on it, else the visible bounds of its GPUI display, else the monitor's own rect. On X11 (`x_screens`) GPUI's visible
/// bounds are the whole X screen, so with several monitors and no panel the monitor's own rect is taken instead, or the
/// toast would go to the last monitor's corner (#1490).
fn toast_area(work: Option<Bounds<Pixels>>, logical: (f32, f32, f32, f32), display_visible: Option<Bounds<Pixels>>, x_screens: bool) -> Bounds<Pixels> {
    work.unwrap_or_else(|| sharex_region::overlay::overlay_bounds(logical, display_visible, x_screens))
}

fn placement(config: &NotificationConfig, cx: &App) -> Placement {
    let monitors = sharex_region::overlay::gpui_monitors().unwrap_or_default();
    // `ActiveMonitor` is the one under the pointer (Windows and X11; none on Wayland).
    let cursor = sharex_capture::cursor_position().or_else(sharex_ui::native::pointer_position);
    let choices: Vec<MonitorChoice> = monitors
        .iter()
        .map(|m| MonitorChoice { name: m.name.clone(), primary: m.primary, has_cursor: cursor.is_some_and(|(x, y)| m.bounds.contains(x, y)) })
        .collect();
    let displays = cx.displays();
    if let Some(index) = target_monitor(&choices, config.monitor, &config.monitor_device_name)
        && let Some(monitor) = monitors.get(index)
    {
        let logicals: Vec<_> = monitors.iter().map(|m| m.logical).collect();
        let bounds: Vec<_> = displays.iter().map(|d| d.bounds()).collect();
        let ids: Vec<u64> = displays.iter().map(|d| u64::from(d.id())).collect();
        let display = display_by_id(monitor.id, &ids, crate::sys::DISPLAY_IDS_ARE_CAPTURE_IDS)
            .or_else(|| match_display_tolerant(index, &logicals, &bounds))
            .map(|i| &displays[i]);
        let x_screens = sharex_region::overlay::displays_are_x_screens(std::env::consts::OS, session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref()));
        let area = toast_area(crate::platform::logical_work_area(monitor), monitor.logical, display.map(|d| d.visible_bounds()), x_screens);
        return Placement { area, display: display.map(|d| d.id()), scale: monitor.scale_factor.max(0.1), desktop_scale: Some(desktop_scale(monitor)) };
    }
    let display = cx.primary_display();
    let area = display.as_ref().map(|d| d.visible_bounds()).unwrap_or_else(|| Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(720.0))));
    Placement { area, display: display.map(|d| d.id()), scale: 1.0, desktop_scale: None }
}

/// What to do when opening a toast window fails: `(fall_back_to_desktop, remember_layer_shell_refused)`.
/// Any error on the layer-surface path falls back to `show_system` for that toast so it is not lost, while only
/// `LayerShellNotSupportedError` permanently switches later toasts to the desktop.
fn fallback_action(is_layer: bool, unsupported: bool) -> (bool, bool) {
    (is_layer, is_layer && unsupported)
}

/// The shadow margin around the card at `scale`: Avalonia rounds it on its own (14px is 17.5 device pixels at 125%: 18,
/// 24.5 at 175%: 24), so the window, the card's place, its hit rectangle and the placement all take this one (#1087).
/// `scale` is the display's scale where it is known before the window opens (Windows); elsewhere 1.0, which keeps the
/// logical sizes (a Wayland layer surface learns its scale from the compositor only after it opens).
fn shadow_margin(scale: f32) -> f32 {
    sharex_ui::layout_round::round(SHADOW_MARGIN, scale)
}

/// The card's size at `scale`, rounded up to device pixels as Avalonia rounds a desired size; at 100% as it was.
fn card_size(layout: &CardLayout, scale: f32) -> (f32, f32) {
    if scale == 1.0 {
        return (layout.width, layout.height);
    }
    let height = match layout.text {
        Some((title, lines, buttons, size_height)) => text_card_height_at(title, lines, buttons, size_height, scale),
        None => layout.height,
    };
    (sharex_ui::layout_round::round_up(layout.width, scale), sharex_ui::layout_round::round_up(height, scale))
}

/// The toast window: the card and the shadow margin around it, so at 125% the window is 536x130 as the reference's.
fn window_size(layout: &CardLayout, scale: f32) -> (f32, f32) {
    let (w, h) = card_size(layout, scale);
    let margin = 2.0 * shadow_margin(scale);
    (w + margin, h + margin)
}

fn show_window(config: NotificationConfig, preview: Option<Arc<RenderImage>>, place: Placement, cx: &mut App) {
    // ShareX loads the new notification into the window on screen (`LoadConfig`), so one replacing another never
    // leaves the screen empty: the one on screen stays until the new window has drawn its first frame.
    let previous = cx.default_global::<NotificationGlobal>().window.take();
    let layout = card_layout(&config, |width| count_body_lines(&config.text, width, cx));
    let layered = presentation() == ToastPresentation::LayerWindow;
    let layout_scale = sharex_ui::window_place::display_scale(place.display, cx).filter(|_| !layered).unwrap_or(1.0);
    let window_size = window_size(&layout, layout_scale);
    // `Offset` is in device pixels, as in ShareX, while the shadow margin scales with the monitor.
    let inset = config.offset.max(0) as f32 / place.scale;
    let (x, y) = window_origin(config.placement, place.area, window_size, inset, shadow_margin(layout_scale));
    // On a Wayland compositor the card is a layer surface: it anchors itself, so `x` and `y` are not used there.
    let layer_spec = (presentation() == ToastPresentation::LayerWindow).then(|| layer_toast(config.placement, window_size, inset, shadow_margin(layout_scale)));
    let layer = layer_spec.as_ref().and_then(crate::sys::layer_toast::window_kind);
    let is_layer = layer.is_some();
    let (bw, bh) = layer_spec.filter(|_| is_layer).map(|spec| spec.size).unwrap_or(window_size);
    let bounds = Bounds::new(point(px(x), px(y)), size(px(bw), px(bh)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        show: true,
        kind: layer.unwrap_or(WindowKind::PopUp),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: place.display,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let fallback = is_layer.then(|| config.clone());
    let config = Arc::new(config);
    let opened = cx.open_window(options, move |window, cx| {
        // Kept as the window opens, so the next notification replaces this one from then on.
        cx.default_global::<NotificationGlobal>().window = window.window_handle().downcast::<NotificationWindow>();
        crate::platform::note_opened_without_focus(window, cx);
        // Desktop pixels: on Windows GPUI's popup is turned into a plain popup at this exact place, and the pointer
        // is checked against the card's part of it.
        let scale = place.desktop_scale.unwrap_or_else(|| window.scale_factor());
        let device = |v: f32| (v * scale).round() as i32;
        let rect = (device(x), device(y), device(window_size.0), device(window_size.1));
        let margin = device(shadow_margin(layout_scale));
        let card_rect = (rect.0 + margin, rect.1 + margin, rect.2 - 2 * margin, rect.3 - 2 * margin);
        crate::platform::make_notification_window(window, rect, cx);
        if is_layer {
            let (m, (w, h)) = (shadow_margin(layout_scale), card_size(&layout, layout_scale));
            let card = Bounds::new(point(px(m), px(m)), size(px(w), px(h)));
            crate::sys::layer_toast::restrict_input(window, card);
        }
        cx.new(|cx| {
            let mut view = NotificationWindow::new(config, layout, preview, card_rect, layout_scale, scale);
            view.replaces = previous;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    let tick = this.update_in(cx, |view: &mut NotificationWindow, window, cx| view.tick(window, cx)).unwrap_or(None);
                    let Some(tick) = tick else { break };
                    cx.background_executor().timer(tick).await;
                }
            })
            .detach();
            view
        })
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| match opened {
        Ok(_) => {}
        Err(e) => {
            let (fall_back, remember_refused) = fallback_action(fallback.is_some(), sharex_region::layer_shell_unsupported(&e));
            if remember_refused {
                // No layer-shell: this and the later toasts go to the desktop's notification service.
                log::warn!("the compositor has no layer-shell; notifications go to the desktop from now on");
                LAYER_SHELL_REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
            } else if fall_back {
                log::error!("opening the layer notification failed; falling back to the desktop for this toast: {e:#}");
            } else {
                log::error!("opening the notification failed: {e:#}");
            }
            if let Some(previous) = previous {
                close_window(previous, cx);
            }
            if fall_back && let Some(config) = fallback {
                let generation = cx.default_global::<NotificationGlobal>().generation;
                show_system(config, generation, cx);
            }
        }
    });
}

pub struct NotificationWindow {
    config: Arc<NotificationConfig>,
    layout: CardLayout,
    preview: Option<Arc<RenderImage>>,
    /// The duration, hover and fade.
    clock: ToastClock,
    opacity: f32,
    /// Whether the pointer is over the card, from the card's own pointer events, for where the pointer position is
    /// unknown ([`crate::platform::pointer_over`]).
    card_hovered: bool,
    /// The hover button under the pointer, from the buttons' hover events, for the same case.
    button_hovered: Option<usize>,
    /// The card in desktop pixels (x, y, width, height) when the window opened, for where the window's place cannot
    /// be read.
    card_rect: (i32, i32, i32, i32),
    /// Desktop pixels per point where the card is, to compare it with the pointer ([`desktop_scale`]).
    desktop_scale: f32,
    /// The scale the card and its margin are rounded at ([`shadow_margin`]): the display's on Windows, else 1.0.
    layout_scale: f32,
    /// A hover button was pressed, so the card's own click does not run.
    button_pressed: bool,
    /// The hover button held down by the left button, drawn pressed.
    held_button: Option<usize>,
    /// The hover state the window shows: the caption and the buttons.
    hovered: bool,
    /// The hover button whose tooltip shows, and the clock that decides it.
    tooltip: Option<usize>,
    tooltip_clock: TooltipClock,
    /// The mouse button pressed on the card, for a click when it is released there.
    pressed: Option<MouseButton>,
    /// A left press on the card, until it moves far enough to drag the file out.
    drag: sharex_ui::file_drag::Gesture,
    /// The notification this one replaces, closed once this one has drawn.
    replaces: Option<WindowHandle<NotificationWindow>>,
    /// Whether GPUI has presented a frame of the toast; presses before that are ignored.
    first_frame: FirstFrame,
    /// The last press on the card came before the first frame, so its release runs nothing.
    press_ignored: bool,
    closed: bool,
    /// The title and text as [`clamp_text`] wrapped them, by place and font family: the toast's text and width don't
    /// change, and it renders on every fade and hover tick.
    clamped: std::cell::RefCell<std::collections::HashMap<(&'static str, gpui::SharedString), String>>,
}

impl NotificationWindow {
    /// The text `clamp` makes for `slot` in `font`, made once.
    fn clamped(&self, slot: &'static str, font: &gpui::Font, clamp: impl FnOnce() -> String) -> String {
        self.clamped.borrow_mut().entry((slot, font.family.clone())).or_insert_with(clamp).clone()
    }

    fn new(config: Arc<NotificationConfig>, layout: CardLayout, preview: Option<Arc<RenderImage>>, card_rect: (i32, i32, i32, i32), layout_scale: f32, desktop_scale: f32) -> Self {
        let clock = ToastClock::new(config.duration, config.fade_duration, Instant::now());
        Self {
            layout_scale,
            config,
            layout,
            preview,
            clock,
            opacity: 1.0,
            card_hovered: false,
            button_hovered: None,
            card_rect,
            desktop_scale,
            button_pressed: false,
            held_button: None,
            hovered: false,
            tooltip: None,
            tooltip_clock: TooltipClock::default(),
            pressed: None,
            drag: Default::default(),
            replaces: None,
            first_frame: FirstFrame::default(),
            press_ignored: false,
            closed: false,
            clamped: Default::default(),
        }
    }

    fn on_card_pointer(&mut self, event: Pointer, cx: &mut Context<Self>) {
        if let Some(over) = pointer_over(event, crate::platform::paint_hover_is_stale())
            && over != self.card_hovered
        {
            self.card_hovered = over;
            cx.notify();
        }
    }

    /// The hover buttons' places on this card.
    fn button_bar(&self) -> ButtonBar {
        // On the card as it is drawn at this scale ([`card_size`]), whose bottom the buttons' panel follows.
        ButtonBar::new(card_size(&self.layout, self.layout_scale), self.config.visible_buttons().len(), self.config.button_size())
    }

    /// Advances the hover state, the tooltips, the duration and the fade. Returns when to check again, or `None` once
    /// closed.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Duration> {
        if self.closed {
            return None;
        }
        // `UpdatePointerInside`: the pointer position itself against the card where the window is now, so a
        // notification that opens under a still pointer stays; where it is unknown, the card's hover events.
        let scale = self.desktop_scale;
        let card = crate::platform::window_rect(window).map_or(self.card_rect, |(x, y, w, h)| {
            let margin = (shadow_margin(self.layout_scale) * scale).round() as i32;
            (x + margin, y + margin, w - 2 * margin, h - 2 * margin)
        });
        let pointer = sharex_capture::cursor_position();
        let hovered = match pointer {
            Some(p) => point_in_rect(p, card),
            None => self.card_hovered,
        };
        if hovered != self.hovered {
            self.hovered = hovered;
            if !hovered {
                // `ResetPointerInteraction`: leaving the card forgets the press, for a click and for a drag.
                self.pressed = None;
                self.held_button = None;
                self.drag.cancel();
            }
            cx.notify();
        }
        // The buttons only take the pointer while the card is hovered (`ActionsPanel.IsHitTestVisible`).
        let over_button = match pointer {
            _ if !hovered => None,
            Some((x, y)) => self.button_bar().button_at(((x - card.0) as f32 / scale, (y - card.1) as f32 / scale)),
            None => self.button_hovered,
        };
        let now = Instant::now();
        let tooltip = self.tooltip_clock.step(now, over_button);
        if tooltip != self.tooltip {
            self.tooltip = tooltip;
            cx.notify();
        }
        match self.clock.step(now, hovered) {
            ClockStep::Show { opacity, next } => {
                if opacity != self.opacity {
                    self.opacity = opacity;
                    cx.notify();
                }
                // A tooltip that is due needs no more than the hover tick to show.
                Some(next)
            }
            ClockStep::Close => {
                self.close(window, cx);
                None
            }
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut App) {
        if self.closed {
            return;
        }
        self.closed = true;
        let global = cx.default_global::<NotificationGlobal>();
        if global.window.is_some_and(|h| h.window_id() == window.window_handle().window_id()) {
            global.window = None;
        }
        if let Some(previous) = self.replaces.take() {
            cx.defer(move |cx| {
                close_window(previous, cx);
            });
        }
        window.remove_window();
    }

    /// Runs an action after the window closes, as the window's own handlers may not run once it is gone.
    fn run_and_close(&mut self, action: ToastClickAction, dismiss: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        let config = self.config.clone();
        if dismiss {
            self.close(window, cx);
        }
        cx.defer(move |cx| run_action(action, &config, cx));
    }

    fn on_card_down(&mut self, button: MouseButton, position: Point<Pixels>) {
        // A press on a hover button reaches the card after the button, and is not a click on the card
        // (`OnActionButtonPointerPressed`), nor the start of a drag.
        let on_button = std::mem::take(&mut self.button_pressed);
        // A press on a toast that has drawn nothing yet is no click, on the card or a button, and no drag (#1498).
        self.press_ignored = !self.first_frame.takes_clicks();
        if self.press_ignored {
            self.pressed = None;
            self.held_button = None;
            self.drag.cancel();
            return;
        }
        self.pressed = (!on_button).then_some(button);
        if button == MouseButton::Left && !on_button {
            self.drag.press(position);
        } else {
            self.drag.cancel();
        }
    }

    /// A pointer move anywhere, while the window has the pointer (it holds it from a press on the card). The move
    /// that takes a left press 20 px away drags the file out when it still exists; without a file the press stays a
    /// click (`OnCardPointerMoved`).
    fn on_pointer_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed || !self.drag.armed() {
            return;
        }
        let files = drag_files(&self.config, std::path::Path::is_file);
        if files.is_empty() || !self.drag.moved(e.position, e.pressed_button == Some(MouseButton::Left), DRAG_THRESHOLD) {
            return;
        }
        // A press that became a drag is no click on release (`_fileDragStarted`).
        self.pressed = None;
        self.held_button = None;
        self.clock.set_dragging(true);
        self.opacity = 1.0;
        cx.notify();
        let view = cx.entity().downgrade();
        let started = sharex_ui::file_drag::start_with(window, cx, files, sharex_ui::file_drag::Effects::CopyOrMove, move |cx| {
            let _ = view.update(cx, |this, cx| this.drag_ended(cx));
        });
        if !started {
            self.drag_ended(cx);
        }
    }

    /// The drop is done or the drag was cancelled: the press is forgotten, and the clock goes on (the fade starts on
    /// its next step when the duration has ended and the pointer is off the card).
    fn drag_ended(&mut self, cx: &mut Context<Self>) {
        self.clock.set_dragging(false);
        self.pressed = None;
        self.drag.cancel();
        cx.notify();
    }

    fn on_card_up(&mut self, button: MouseButton, window: &mut Window, cx: &mut Context<Self>) {
        if button == MouseButton::Left {
            self.drag.cancel();
        }
        if button == MouseButton::Left && self.held_button.take().is_some() {
            cx.notify();
        }
        if self.pressed.take() != Some(button) {
            return;
        }
        let action = self.config.click_action(button);
        self.run_and_close(action, true, window, cx);
    }

    /// The bar and its buttons, at the places [`ButtonBar`] gives (the card's children are placed inside its border).
    fn action_buttons(&self, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let bar = self.button_bar();
        let size = bar.size;
        let radius = (size / 4.0).clamp(4.0, 16.0);
        let group = sharex_ui::controls::BUTTON_GROUP;
        let buttons: Vec<AnyElement> = self
            .config
            .visible_buttons()
            .into_iter()
            .zip(bar.buttons.iter().copied())
            .enumerate()
            .map(|(index, (b, (x, y)))| {
                let action = b.action;
                let dismiss = b.dismiss_notification;
                let key = button_icon(b);
                let accent = sharex_ui::accent_gradient(p);
                let accent_border = hsla(p.accent_border);
                // `:pressed` scales the button about its centre (`RenderTransform`, layout unchanged).
                let scale = if self.held_button == Some(index) { PRESSED_SCALE } else { 1.0 };
                let inset = size * (1.0 - scale) / 2.0;
                div()
                    .id(SharedString::from(format!("notification-action-{index}")))
                    .group(group)
                    .absolute()
                    .left(px(x - 1.0))
                    .top(px(y - 1.0))
                    .size(px(size))
                    .child(
                        div()
                            .absolute()
                            .left(px(inset))
                            .top(px(inset))
                            .size(px(size - 2.0 * inset))
                            .rounded(px(radius * scale))
                            .bg(hsla(Rgba8::argb(0xCC383838)))
                            .scaled_border(1.0)
                            .border_color(hsla(Rgba8::argb(0x33FFFFFF)))
                            .group_hover(group, move |s| s.bg(accent).border_color(accent_border)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(key, size / 2.0 * scale, Rgba8::argb(0xF2FFFFFF)).hover_color(p.accent_foreground)),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                        if *hovered {
                            this.button_hovered = Some(index);
                        } else if this.button_hovered == Some(index) {
                            this.button_hovered = None;
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.button_pressed = true;
                            this.held_button = Some(index);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, _| this.button_pressed = true))
                    .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, _, _| this.button_pressed = true))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.held_button = None;
                        if this.press_ignored {
                            cx.notify();
                            return;
                        }
                        this.run_and_close(action, dismiss, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let bar_background = div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(px(bar.height))
            .rounded_b(px(3.0))
            .bg(hsla(Rgba8::argb(0xC01B1B1B)))
            .into_any_element();
        std::iter::once(bar_background).chain(buttons).collect()
    }

    /// The tooltip of the hover button `index` (`ToolTip.Placement="Top"`, `VerticalOffset="-4"`): centred 4 px
    /// above the button, in the toast's dark theme. ShareX shows it in a popup of its own; here it is drawn in the
    /// toast window, kept inside it, which puts it in the same place unless the card is too small to hold it.
    /// Measured on Windows: Fluent's dark tooltip (#2B2B2B, a translucent black border, padding 8,5,8,7) with the
    /// text at 13 px, which the tooltip takes from the window, so 87 x 32 for "Open folder".
    fn tooltip_element(&self, index: usize, window: &mut Window, cx: &App) -> Option<AnyElement> {
        let b = *self.config.visible_buttons().get(index)?;
        let bar = self.button_bar();
        let &(bx, by) = bar.buttons.get(index)?;
        let text = SharedString::from(button_label(b));
        let theme = sharex_ui::Theme::get(cx);
        const FONT_SIZE: f32 = 13.0;
        let font = sharex_ui::fonts::font(theme.font_family);
        // The text is `ShareX.Brush.Text.Secondary` (#D8DADB measured), in the regular weight (the 87 px width).
        let color = hsla(Palette::dark().text_secondary);
        let run = gpui::TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
        let text_width = f32::from(window.text_system().shape_line(text.clone(), px(FONT_SIZE), &[run], None).width).ceil();
        // Padding 8,5,8,7 and a 1px border, at most 320 wide; the line is the font's own spacing, rounded up.
        let line = (FONT_SIZE * theme.line_height).ceil();
        let size = ((text_width + 18.0).min(320.0), line + 14.0);
        let (x, y) = tooltip_place(card_size(&self.layout, self.layout_scale), (bx, by), bar.size, size, window.scale_factor());
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .max_w(px(320.0))
                .text_font(theme.font_family)
                .text_size(px(FONT_SIZE))
                .line_height(px(line))
                .text_color(color)
                .bg(hsla(Rgba8::rgb(0x2B2B2B)))
                .scaled_border(1.0)
                .border_color(hsla(Rgba8::argb(0x66000000)))
                .rounded(px(4.0))
                .pl(px(8.0))
                .pt(px(5.0))
                .pr(px(8.0))
                .pb(px(7.0))
                .child(text)
                .into_any_element(),
        )
    }

    fn text_content(&self, p: &Palette, cx: &App) -> AnyElement {
        let c = &self.config;
        let font = sharex_ui::Theme::get(cx).font_family;
        let semibold = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(font) };
        // `TextTrimming="WordEllipsis"`, `MaxLines="6"`.
        let body = self.clamped("body", &semibold, || clamp_text(&c.text, semibold.clone(), 13.0, body_wrap_width(self.layout.width), BODY_MAX_LINES, true, cx));
        let has_title = !c.title.trim().is_empty();
        let has_text = !c.text.trim().is_empty();
        let has_buttons = !c.visible_buttons().is_empty();
        let bottom = if has_buttons { c.button_size() + 20.0 } else { TEXT_MARGIN_TOP };
        let scale = self.layout_scale;
        let rows = text_rows(has_title, self.layout.text.map(|t| t.1).unwrap_or(0), scale);
        let icon_box = sharex_ui::layout_round::round_up(ICON_BOX, scale);
        // The Grid's row is as tall as the taller of the icon box and the text, and centres both in it, rounding the
        // offset the Avalonia way (at 150% the icon box goes 5.5 device pixels down, to 6).
        let row_height = rows.height.max(icon_box);
        let center = |child: f32| sharex_ui::layout_round::center(row_height, child, scale);
        let row = div()
            .flex()
            .flex_row()
            .items_start()
            .h(px(row_height))
            .gap(px(ICON_GAP))
            .child(
                div()
                    .flex_none()
                    .mt(px(center(icon_box)))
                    // Rounded up as Avalonia rounds its size: 43 device pixels at 125%, where GPUI made 42.5 into 42.
                    .size(px(icon_box))
                    .rounded(px(9.0))
                    .bg(sharex_ui::accent_gradient(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(i::IMAGE, 17.0, p.accent_foreground)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .mt(px(center(rows.height)))
                    .flex()
                    .flex_col()
                    .gap(px(rows.gap))
                    .when(has_title, |d| {
                        d.child(
                            div()
                                .h(px(rows.title))
                                .text_size(px(14.0))
                                .line_height(px(TITLE_LINE_HEIGHT))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla(c.title_color))
                                .truncate()
                                .child(SharedString::from(c.title.clone())),
                        )
                    })
                    .when(has_text, |d| {
                        d.child(
                            div()
                                .h(px(rows.body))
                                .text_size(px(13.0))
                                .line_height(px(BODY_LINE_HEIGHT))
                                // ShareX's `TextBlock` style makes every text block SemiBold.
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla(c.text_color))
                                // `clamp_text` has wrapped it already, as Avalonia does.
                                .whitespace_nowrap()
                                .child(SharedString::from(body)),
                        )
                    }),
            );
        // `TextContent.MaxHeight`: what does not fit is cut off at the bottom.
        let clip = div().max_h(px((c.size.1 as f32).max(96.0))).overflow_hidden().child(row);
        div().pt(px(TEXT_MARGIN_TOP)).pb(px(sharex_ui::layout_round::round(bottom, scale))).px(px(TEXT_MARGIN_X)).child(clip).into_any_element()
    }

    fn image_caption(&self, cx: &App) -> Option<AnyElement> {
        let c = &self.config;
        let has_title = !c.title.trim().is_empty();
        let has_text = !c.text.trim().is_empty();
        if !has_title && !has_text {
            return None;
        }
        // Avalonia's lines are the font's own spacing, rounded up to whole pixels.
        let theme = sharex_ui::Theme::get(cx);
        let line = |size: f32| px((size * theme.line_height).ceil());
        // `TextTrimming="CharacterEllipsis"`, `MaxLines="2"`, inside the 10 px padding.
        let semibold = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(theme.font_family) };
        let width = self.layout.width - 2.0 - 20.0;
        let title = self.clamped("caption-title", &semibold, || clamp_text(&c.title, semibold.clone(), 13.0, width, 2, false, cx));
        let body = self.clamped("caption-text", &semibold, || clamp_text(&c.text, semibold.clone(), 12.0, width, 2, false, cx));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .px(px(10.0))
                .py(px(7.0))
                .rounded_t(px(3.0))
                .bg(hsla(Rgba8::argb(0xC01B1B1B)))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .when(has_title, |d| {
                    d.child(
                        div()
                            .text_size(px(13.0))
                            .line_height(line(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(Rgba8::WHITE))
                            .whitespace_nowrap()
                            .child(SharedString::from(title)),
                    )
                })
                .when(has_text, |d| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .line_height(line(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(Rgba8::argb(0xD9FFFFFF)))
                            .whitespace_nowrap()
                            .child(SharedString::from(body)),
                    )
                })
                .into_any_element(),
        )
    }
}

impl Render for NotificationWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let shadow_scale = window.scale_factor();
        if self.first_frame.rendered() {
            watch_first_frame(cx.entity().downgrade(), window);
        }
        if let Some(previous) = self.replaces.take() {
            cx.defer(move |cx| {
                close_window(previous, cx);
            });
        }
        // The card is dark whatever the app theme (`RequestedThemeVariant = ShareXDark`).
        let p = Palette::dark();
        let font = sharex_ui::Theme::get(cx).font_family;
        let layout = self.layout;
        let (card_w, card_h) = card_size(&layout, self.layout_scale);
        let has_image = self.preview.is_some();
        let show_buttons = self.hovered && !self.config.visible_buttons().is_empty();
        let mut card = div()
            .id("notification-card")
            .relative()
            .w(px(card_w))
            .h(px(card_h))
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.accent_border))
            .overflow_hidden()
            .when(!has_image, |d| d.bg(hsla(self.config.background_color)))
            .shadow(vec![sharex_ui::shadow::from_avalonia(shadow_scale, 0.0, 0.0, SHADOW_BLUR, 0.0, Rgba8::argb(0x80000000))])
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.on_card_pointer(Pointer::Hover(*hovered), cx)))
            .when(crate::platform::paint_hover_is_stale(), |d| d.on_mouse_move(cx.listener(|this, _, _, cx| this.on_card_pointer(Pointer::Moved, cx))));
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            card = card
                .on_mouse_down(button, cx.listener(move |this, e: &gpui::MouseDownEvent, _, _| this.on_card_down(button, e.position)))
                .on_mouse_up(button, cx.listener(move |this, _, window, cx| this.on_card_up(button, window, cx)));
        }
        let card = match (&self.preview, layout.preview) {
            (Some(preview), Some((w, h))) => card
                .child(img(ImageSource::Render(preview.clone())).w(px(w)).h(px(h)).rounded(px(3.0)))
                .when(self.hovered, |d| d.children(self.image_caption(cx))),
            _ => card.child(self.text_content(&p, cx)),
        };
        let card = card.when(show_buttons, |d| d.children(self.action_buttons(&p, cx)));
        let tooltip = self.tooltip.filter(|_| show_buttons).and_then(|index| self.tooltip_element(index, window, cx));
        // Moves are taken window-wide, as GPUI holds the pointer for the window from a press: a flick that leaves the
        // card on its first move still drags.
        let view = cx.entity();
        let moves = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        view.update(cx, |this, cx| this.on_pointer_move(e, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0();
        div()
            .relative()
            .size_full()
            .p(px(shadow_margin(self.layout_scale)))
            .text_font(font)
            .opacity(self.opacity)
            .child(moves)
            .child(card)
            .children(tooltip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Desktop pixels per point: the monitor's scale factor on Windows and Linux, pixels over points on macOS, where a
    /// 1x display beside a 2x one is 2 pixels per point too; the scale factor when the size is unknown.
    #[test]
    fn the_desktop_scale_is_pixels_per_point() {
        assert_eq!(grid_scale("macos", 2880, 1920.0, 1.5), 1.5);
        assert_eq!(grid_scale("macos", 3840, 1920.0, 1.0), 2.0);
        assert_eq!(grid_scale("macos", 0, 0.0, 1.25), 1.25);
        // X11 at `Xft.dpi: 144`: xcap rounds 2560 / 1.5 down to 1706 points, but the scale is exactly 1.5.
        assert_eq!(grid_scale("linux", 2560, 1706.0, 1.5), 1.5);
        assert_eq!(grid_scale("linux", 1366, 1092.0, 1.25), 1.25);
        assert_eq!(grid_scale("windows", 3840, 1920.0, 1.0), 1.0);
        // The review's example: a 2x MacBook and a 1x screen to its right; external point 1612 reads as pixel 3224.
        let external = grid_scale("macos", 3840, 1920.0, 1.0);
        assert_eq!(1512.0 + (3224 - 3024) as f32 / external, 1612.0);
    }

    /// #1498: a toast takes no click until the platform has asked for a second frame, the first having been presented
    /// before it; the callback is asked for once however often the toast renders.
    #[test]
    fn a_toast_takes_clicks_only_once_a_frame_was_presented() {
        let mut f = FirstFrame::default();
        assert!(!f.takes_clicks());
        assert!(f.rendered());
        // Renders before the platform's next frame (hover changes, the clock) ask for nothing more.
        assert!(!f.rendered());
        // The first frame request runs the callback before it presents: ask for the next one.
        assert!(f.frame_requested());
        assert!(!f.takes_clicks());
        assert!(!f.rendered());
        // The second comes after the first frame was presented.
        assert!(!f.frame_requested());
        assert!(f.takes_clicks());
        assert!(!f.rendered());
        assert!(!f.frame_requested());
        assert!(f.takes_clicks());
    }

    fn general() -> TaskSettingsGeneral {
        TaskSettingsGeneral::default()
    }

    fn config() -> NotificationConfig {
        NotificationConfig::from_general(&general())
    }

    fn area() -> Bounds<Pixels> {
        Bounds::new(point(px(100.0), px(50.0)), size(px(1000.0), px(600.0)))
    }

    #[test]
    fn a_toast_goes_on_its_own_monitor_of_an_x_screen() {
        let r = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // #1490: two 1920x1080 monitors at 2x on X11, GPUI's display the 1920x540 X screen spanning both. With no panel
        // the toast takes its monitor's rect, not the whole screen (whose corner is on the last monitor).
        let screen = Some(r(0.0, 0.0, 1920.0, 540.0));
        assert_eq!(toast_area(None, (0.0, 0.0, 960.0, 540.0), screen, true), r(0.0, 0.0, 960.0, 540.0));
        assert_eq!(toast_area(None, (960.0, 0.0, 960.0, 540.0), None, true), r(960.0, 0.0, 960.0, 540.0));
        // A panel's work area comes first.
        let work = r(960.0, 0.0, 960.0, 525.0);
        assert_eq!(toast_area(Some(work), (960.0, 0.0, 960.0, 540.0), None, true), work);
        // One monitor: the X screen is the monitor (xcap's rounding can leave it a pixel off), and the screen's bounds
        // are kept as before.
        assert_eq!(toast_area(None, (0.0, 0.0, 960.0, 540.0), Some(r(0.0, 0.0, 961.0, 540.0)), true), r(0.0, 0.0, 961.0, 540.0));
        // Windows, macOS and Wayland: the display's visible bounds (without the taskbar or the Dock), as before.
        let visible = r(0.0, 0.0, 1536.0, 824.0);
        assert_eq!(toast_area(None, (0.0, 0.0, 1536.0, 864.0), Some(visible), false), visible);
    }

    #[test]
    fn config_from_task_settings_matches_the_defaults() {
        let c = config();
        assert_eq!(c.duration, 3000);
        assert_eq!(c.fade_duration, 1000);
        assert_eq!(c.placement, ContentAlignment::BottomRight);
        assert_eq!(c.monitor, ToastWindowMonitor::ActiveMonitor);
        assert_eq!(c.size, (400, 300));
        assert_eq!(c.offset, 5);
        // A tip closes on any click; a task's notification uses the task's click actions.
        assert_eq!(c.left_click_action, ToastClickAction::CloseNotification);
        let task = config().with_click_actions(&general());
        assert_eq!(task.left_click_action, ToastClickAction::OpenUrl);
        assert_eq!(task.right_click_action, ToastClickAction::CloseNotification);
        assert_eq!(task.middle_click_action, ToastClickAction::AnnotateImage);
        assert_eq!(task.click_action(MouseButton::Middle), ToastClickAction::AnnotateImage);
        assert_eq!(task.click_action(MouseButton::Navigate(gpui::NavigationDirection::Back)), ToastClickAction::CloseNotification);
        assert!(c.is_valid());
    }

    #[test]
    fn a_notification_needs_time_and_size() {
        let mut c = config();
        c.duration = 0;
        assert!(c.is_valid(), "a fade alone is enough");
        c.fade_duration = 0;
        assert!(!c.is_valid());
        let mut c = config();
        c.size = (0, 300);
        assert!(!c.is_valid());
    }

    #[test]
    fn actions_need_something_to_act_on() {
        let image = Arc::new(image::RgbaImage::new(4, 4));
        // A tip: only closing works, so it has no buttons.
        let tip = config();
        assert!(can_execute(ToastClickAction::CloseNotification, &tip));
        assert!(!can_execute(ToastClickAction::OpenUrl, &tip));
        assert!(tip.visible_buttons().is_empty());

        // An image only copied to the clipboard: the image actions, but no file or URL actions.
        let mut memory = config();
        memory.image = Some(image.clone());
        for a in [ToastClickAction::AnnotateImage, ToastClickAction::CopyImageToClipboard, ToastClickAction::Upload] {
            assert!(can_execute(a, &memory), "{a:?}");
        }
        for a in [ToastClickAction::CopyFile, ToastClickAction::OpenFolder, ToastClickAction::OpenUrl, ToastClickAction::CopyUrl] {
            assert!(!can_execute(a, &memory), "{a:?}");
        }
        // The default buttons, Pin to screen included (an image in memory can be pinned).
        let actions: Vec<_> = memory.visible_buttons().iter().map(|b| b.action).collect();
        assert_eq!(actions, vec![ToastClickAction::CopyImageToClipboard, ToastClickAction::AnnotateImage, ToastClickAction::PinToScreen, ToastClickAction::Upload]);
        assert!(!can_execute(ToastClickAction::DeleteFile, &memory), "no file to delete");

        // A saved image: its image is the file's, not one in memory.
        let mut saved = config();
        saved.image = Some(image);
        saved.file_path = Some(PathBuf::from("shot.png"));
        for a in [ToastClickAction::AnnotateImage, ToastClickAction::CopyFile, ToastClickAction::OpenFile, ToastClickAction::OpenUrl, ToastClickAction::CopyUrl] {
            assert!(can_execute(a, &saved), "{a:?}");
        }
        assert!(!saved.has_image_in_memory());

        // A text file: no image actions.
        let mut text = config();
        text.file_path = Some(PathBuf::from("notes.txt"));
        assert!(!can_execute(ToastClickAction::AnnotateImage, &text));
        assert!(can_execute(ToastClickAction::Upload, &text));

        // A URL only.
        let mut url = config();
        url.url = Some("https://example.com/a.png".into());
        assert!(can_execute(ToastClickAction::OpenUrl, &url));
        assert!(!can_execute(ToastClickAction::OpenFile, &url));

        // Pinning needs an image, deleting a file.
        assert!(can_execute(ToastClickAction::PinToScreen, &saved) == can_execute(ToastClickAction::AnnotateImage, &saved));
        assert!(can_execute(ToastClickAction::DeleteFile, &saved) == can_execute(ToastClickAction::OpenFile, &saved));
    }

    #[test]
    fn buttons_fall_back_to_the_default_icon_and_label() {
        let b = NotificationActionButton { action: ToastClickAction::OpenFolder, label: Some("  ".into()), icon: Some("Folder24".into()), dismiss_notification: true };
        assert_eq!(button_icon(&b), i::FOLDER_OPEN);
        assert_eq!(button_label(&b), action_description(ToastClickAction::OpenFolder));
        let b = NotificationActionButton { action: ToastClickAction::OpenFolder, label: Some("Folder".into()), icon: Some(i::PIN.into()), dismiss_notification: true };
        assert_eq!(button_icon(&b), i::PIN);
        assert_eq!(button_label(&b), "Folder");
        let mut c = config();
        c.action_button_size = 500;
        assert_eq!(c.button_size(), 128.0);
        c.action_button_size = 0;
        assert_eq!(c.button_size(), 16.0);
    }

    #[test]
    fn previews_shrink_to_fit_and_never_grow() {
        assert_eq!(preview_size((1920, 1080), (400, 300)), (400.0, 225.0));
        assert_eq!(preview_size((300, 1200), (400, 300)), (75.0, 300.0));
        assert_eq!(preview_size((200, 100), (400, 300)), (200.0, 100.0));
        assert_eq!(preview_size((0, 0), (400, 300)), (1.0, 1.0));
        let mut c = config();
        c.image = Some(Arc::new(image::RgbaImage::new(1920, 1080)));
        let layout = card_layout(&c, |_| unreachable!("an image notification has no text layout"));
        assert_eq!(layout, CardLayout { width: 402.0, height: 227.0, preview: Some((400.0, 225.0)), text: None });
    }

    #[test]
    fn text_cards_round_like_avalonia_at_each_scale() {
        // The reference's "Hotkeys disabled." toast (a title and one line), card heights in device pixels (#1087):
        // 75, 94 and 114 at 100%, 125% and 150%. At 150% the text column is 28, 4.5 and 29: 61.5, rounded up to 62.
        if sharex_ui::form::text_block_line_exact(14.0).ceil() != TITLE_LINE_HEIGHT {
            return;
        }
        let dp = |v: f32, s: f32| (v * s * 1000.0).round() / 1000.0;
        for (scale, card) in [(1.0, 75.0), (1.25, 94.0), (1.5, 114.0)] {
            assert_eq!(dp(text_card_height_at(true, 1, None, 0, scale), scale), card, "at {scale}");
        }
        let rows = text_rows(true, 1, 1.5);
        assert_eq!((dp(rows.title, 1.5), dp(rows.gap, 1.5), dp(rows.body, 1.5), dp(rows.height, 1.5)), (28.0, 4.0, 29.0, 62.0));
        // A body without a title has no gap.
        assert_eq!(text_rows(false, 2, 1.0), TextRows { title: 0.0, gap: 0.0, body: 38.0, height: 38.0 });
    }

    #[test]
    fn text_cards_size_to_their_text() {
        assert_eq!(text_card_width(400), 400.0);
        assert_eq!(text_card_width(100), 240.0);
        assert_eq!(text_card_width(2000), 520.0);
        // Title and one line: the icon box is taller (34 px).
        assert_eq!(text_card_height(true, 1, None, 300), 2.0 + 16.0 + 41.0 + 16.0);
        // Title and three lines.
        assert_eq!(text_card_height(true, 3, None, 300), 2.0 + 16.0 + 19.0 + 3.0 + 57.0 + 16.0);
        // Six lines at most.
        assert_eq!(text_card_height(false, 10, None, 300), 2.0 + 16.0 + 114.0 + 16.0);
        // Room for 40 px buttons below.
        assert_eq!(text_card_height(false, 1, Some(40.0), 300), 2.0 + 16.0 + 34.0 + 60.0);
        // A small height setting still allows 96 px of text.
        assert_eq!(text_card_height(true, 6, None, 50), 2.0 + 16.0 + 96.0 + 16.0);

        let mut c = config();
        c.title = "ShareX".into();
        c.text = "Hotkeys disabled.".into();
        let mut wrap = 0.0;
        let layout = card_layout(&c, |w| {
            wrap = w;
            1
        });
        assert_eq!(wrap, 400.0 - 84.0);
        assert_eq!(layout, CardLayout { width: 400.0, height: 75.0, preview: None, text: Some((true, 1, None, 300)) });
    }

    #[test]
    fn windows_go_in_the_corner_of_the_work_area() {
        // The window is the card plus 14 px of shadow; the card sits `offset` px from the edge.
        let w = (428.0, 128.0);
        assert_eq!(window_origin(ContentAlignment::BottomRight, area(), w, 5.0, SHADOW_MARGIN), (100.0 + 1000.0 - 428.0 + 9.0, 50.0 + 600.0 - 128.0 + 9.0));
        assert_eq!(window_origin(ContentAlignment::TopLeft, area(), w, 5.0, SHADOW_MARGIN), (100.0 - 9.0, 50.0 - 9.0));
        assert_eq!(window_origin(ContentAlignment::MiddleCenter, area(), w, 5.0, SHADOW_MARGIN), (100.0 + 286.0, 50.0 + 236.0));
        assert_eq!(window_origin(ContentAlignment::TopCenter, area(), w, -20.0, SHADOW_MARGIN), (386.0, 50.0 - 14.0));
        // At 200% the 5 device pixels are 2.5 logical pixels: ShareX keeps the card 5 device pixels from the edge.
        assert_eq!(window_origin(ContentAlignment::TopLeft, area(), w, 2.5, SHADOW_MARGIN), (100.0 - 11.5, 50.0 - 11.5));
    }

    #[test]
    fn displays_match_by_bounds_or_by_size_at_origin_zero() {
        let b = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let windows = [b(0.0, 0.0, 2560.0, 1440.0), b(2560.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_display((2560.0, 0.0, 1920.0, 1080.0), &windows), Some(1));
        assert_eq!(match_display((0.0, 0.0, 2560.0, 1440.0), &windows), Some(0));
        // macOS: every display at origin 0; a unique size still finds it, two of the same size do not guess.
        let mac = [b(0.0, 0.0, 1512.0, 982.0), b(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_display((1512.0, 0.0, 1920.0, 1080.0), &mac), Some(1));
        let twins = [b(0.0, 0.0, 1920.0, 1080.0), b(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_display((1920.0, 0.0, 1920.0, 1080.0), &twins), None);
        // By id, where GPUI and capture share them (macOS), the twins are told apart (#376); elsewhere ids say nothing.
        assert_eq!(display_by_id(722, &[69, 722], true), Some(1));
        assert_eq!(display_by_id(722, &[69, 722], false), None);
        assert_eq!(display_by_id(0, &[0, 722], true), None);
        assert_eq!(display_by_id(5, &[69, 722], true), None);
        assert_eq!(match_display((0.0, 0.0, 800.0, 600.0), &windows), None);
    }

    #[test]
    fn toasts_are_presented_by_system_and_override() {
        use sharex_session::Backend::{FreedesktopNotifications as Desktop, InAppFallback as InApp};
        use ToastPresentation::*;
        // Windows and macOS: always the window, whatever else is set.
        for os in ["windows", "macos"] {
            assert_eq!(toast_presentation(os, false, None, false), Window);
            assert_eq!(toast_presentation(os, true, Some(Desktop), true), Window);
        }
        // Linux on Wayland: the layer surface, unless the owner forces something else.
        assert_eq!(toast_presentation("linux", true, Some(Desktop), false), LayerWindow);
        assert_eq!(toast_presentation("linux", true, Some(InApp), false), LayerWindow);
        assert_eq!(toast_presentation("linux", true, Some(Desktop), true), DesktopNotification);
        assert_eq!(toast_presentation("linux", true, Some(InApp), true), Window);
        // Linux on X11 or without a display server: the plan's choice.
        assert_eq!(toast_presentation("linux", false, Some(Desktop), false), DesktopNotification);
        assert_eq!(toast_presentation("linux", false, Some(InApp), false), Window);
        assert_eq!(toast_presentation("linux", false, None, false), Window);
        assert_eq!(toast_presentation("linux", false, Some(Desktop), true), DesktopNotification);
        assert_eq!(toast_presentation("linux", false, Some(InApp), true), Window);
        // Other systems follow the window.
        assert_eq!(toast_presentation("freebsd", true, Some(Desktop), false), Window);
    }

    #[test]
    fn wayland_is_what_gpui_picks() {
        assert!(session_is_wayland(Some("wayland-1")));
        assert!(!session_is_wayland(Some("")));
        assert!(!session_is_wayland(None));
    }

    #[test]
    fn layer_anchors_follow_the_placement() {
        use ContentAlignment::*;
        let w = (428.0, 128.0);
        // 5 device pixels at 100%: the card is 5 px from the edge, the shadow margin takes 14 of it.
        let m = 5.0 - SHADOW_MARGIN;
        let cases = [
            (TopLeft, (true, false, false, true), (m, 0.0, 0.0, m)),
            (TopCenter, (true, false, false, false), (m, 0.0, 0.0, 0.0)),
            (TopRight, (true, true, false, false), (m, m, 0.0, 0.0)),
            (MiddleLeft, (false, false, false, true), (0.0, 0.0, 0.0, m)),
            (MiddleCenter, (false, false, false, false), (0.0, 0.0, 0.0, 0.0)),
            (MiddleRight, (false, true, false, false), (0.0, m, 0.0, 0.0)),
            (BottomLeft, (false, false, true, true), (0.0, 0.0, m, m)),
            (BottomCenter, (false, false, true, false), (0.0, 0.0, m, 0.0)),
            (BottomRight, (false, true, true, false), (0.0, m, m, 0.0)),
        ];
        for (placement, (top, right, bottom, left), margin) in cases {
            let spec = layer_toast(placement, w, 5.0, SHADOW_MARGIN);
            assert_eq!((spec.top, spec.right, spec.bottom, spec.left), (top, right, bottom, left), "{placement:?}");
            assert_eq!(spec.margin, margin, "{placement:?}");
            assert_eq!(spec.size, w);
        }
        // A larger inset moves the card in, a negative one is no inset.
        assert_eq!(layer_toast(ContentAlignment::BottomRight, w, 40.0, SHADOW_MARGIN).margin, (0.0, 26.0, 26.0, 0.0));
        assert_eq!(layer_toast(ContentAlignment::BottomRight, w, -20.0, SHADOW_MARGIN).margin, (0.0, -14.0, -14.0, 0.0));
    }

    #[test]
    fn a_layer_surface_is_never_empty() {
        for placement in [ContentAlignment::TopLeft, ContentAlignment::MiddleCenter, ContentAlignment::BottomRight] {
            assert_eq!(layer_toast(placement, (0.0, 0.0), 5.0, SHADOW_MARGIN).size, (1.0, 1.0));
            assert_eq!(layer_toast(placement, (-3.0, 0.2), 5.0, SHADOW_MARGIN).size, (1.0, 1.0));
        }
    }

    #[test]
    fn layer_open_errors_fall_back_without_permanently_refusing_transient_failures() {
        assert_eq!(fallback_action(true, true), (true, true));
        assert_eq!(fallback_action(true, false), (true, false));
        assert_eq!(fallback_action(false, false), (false, false));
        assert_eq!(fallback_action(false, true), (false, false));
    }

    #[test]
    fn a_display_is_found_under_a_fractional_scale() {
        let b = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // 3840x2160 at 1.25: the monitor is 3072x1728 logical, `wl_output` says 1920x1080 (as in Region Capture).
        let monitors = [(0.0, 0.0, 3072.0, 1728.0), (3072.0, 0.0, 1280.0, 720.0)];
        let displays = [b(0.0, 0.0, 1920.0, 1080.0), b(3072.0, 0.0, 1280.0, 720.0)];
        assert_eq!(match_display_tolerant(0, &monitors, &displays), Some(0));
        assert_eq!(match_display_tolerant(1, &monitors, &displays), Some(1));

        // Reversed display order (Wayland `HashMap` order) with scaled non-zero origin on the second monitor:
        // rank pairing by (x, y) pairs each monitor with its own display instead of colliding on index 1.
        let scaled_monitors = [(0.0, 0.0, 3072.0, 1728.0), (1966.08, 0.0, 1228.8, 691.2)];
        let reversed = [b(3072.0, 0.0, 1920.0, 1080.0), b(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_display_tolerant(0, &scaled_monitors, &reversed), Some(1));
        assert_eq!(match_display_tolerant(1, &scaled_monitors, &reversed), Some(0));

        // Two monitors with different scales (1.25x on the left, 1.5x on the right), displays in reversed order:
        // neither size nor the second monitor's origin matches directly, so rank pairing resolves both.
        let mixed_monitors = [(0.0, 0.0, 3072.0, 1728.0), (2048.0, 0.0, 1706.7, 960.0)];
        let mixed_displays = [b(1536.0, 0.0, 1280.0, 720.0), b(0.0, 0.0, 1920.0, 1080.0)];
        assert_eq!(match_display_tolerant(0, &mixed_monitors, &mixed_displays), Some(1));
        assert_eq!(match_display_tolerant(1, &mixed_monitors, &mixed_displays), Some(0));

        // Equal origins tie-break by size.
        let stacked_monitors = [(0.0, 0.0, 2560.0, 1440.0), (0.0, 0.0, 1920.0, 1080.0)];
        let stacked_displays = [b(0.0, 0.0, 960.0, 540.0), b(0.0, 0.0, 1280.0, 720.0)];
        assert_eq!(match_display_tolerant(0, &stacked_monitors, &stacked_displays), Some(1));
        assert_eq!(match_display_tolerant(1, &stacked_monitors, &stacked_displays), Some(0));

        // No origin matches: rank pairing works when counts agree, and returns None when counts differ.
        let moved = [b(10.0, 10.0, 800.0, 600.0), b(900.0, 10.0, 800.0, 600.0)];
        let two_monitors = [(100.0, 0.0, 800.0, 600.0), (5000.0, 0.0, 800.0, 600.0)];
        assert_eq!(match_display_tolerant(1, &two_monitors, &moved), Some(1));
        let three_monitors = [(100.0, 0.0, 800.0, 600.0), (5000.0, 0.0, 800.0, 600.0), (9000.0, 0.0, 800.0, 600.0)];
        assert_eq!(match_display_tolerant(0, &three_monitors, &moved), None);
        assert_eq!(match_display_tolerant(1, &three_monitors, &moved), None);
    }

    #[test]
    fn the_pointer_is_checked_against_the_card() {
        let card = (100, 50, 400, 300);
        assert!(point_in_rect((100, 50), card));
        assert!(point_in_rect((499, 349), card));
        assert!(!point_in_rect((500, 200), card));
        assert!(!point_in_rect((99, 200), card));
    }

    #[test]
    fn the_fade_runs_from_opaque_to_closed() {
        assert_eq!(fade_opacity(Duration::ZERO, 1000), Some(1.0));
        assert_eq!(fade_opacity(Duration::from_millis(250), 1000), Some(0.75));
        assert_eq!(fade_opacity(Duration::from_millis(1000), 1000), None);
        assert_eq!(fade_opacity(Duration::ZERO, 0), None, "no fade closes at once");
    }

    #[test]
    fn the_clock_waits_for_the_duration_then_fades_out() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut c = ToastClock::new(3000, 1000, t0);
        assert_eq!(c.step(ms(0), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(2999), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        // The fade starts at the first step after the duration and runs linearly from there.
        assert_eq!(c.step(ms(3000), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });
        assert_eq!(c.step(ms(3250), false), ClockStep::Show { opacity: 0.75, next: FADE_TICK });
        assert_eq!(c.step(ms(4000), false), ClockStep::Close);
    }

    #[test]
    fn the_pointer_over_the_card_holds_it() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut c = ToastClock::new(1000, 1000, t0);
        // Over the card past the duration: it stays opaque.
        assert_eq!(c.step(ms(100), true), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(5000), true), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        // Leaving after the duration starts the fade at once, from the beginning.
        assert_eq!(c.step(ms(5000), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });
        assert_eq!(c.step(ms(5500), false), ClockStep::Show { opacity: 0.5, next: FADE_TICK });
        // Back over it mid-fade: opaque again; leaving again fades from the beginning.
        assert_eq!(c.step(ms(5600), true), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(5700), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });
        assert_eq!(c.step(ms(6450), false), ClockStep::Show { opacity: 0.25, next: FADE_TICK });
        assert_eq!(c.step(ms(6700), false), ClockStep::Close);

        // Leaving before the duration ends changes nothing: the duration keeps running while hovered.
        let mut c = ToastClock::new(1000, 1000, t0);
        c.step(ms(100), true);
        assert_eq!(c.step(ms(500), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(1000), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });
    }

    #[test]
    fn a_file_drag_holds_the_fade_until_it_ends() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        // The drag starts mid-fade (the pointer was on the card a moment before): opaque at once, and it stays so
        // past the duration wherever the pointer goes.
        let mut c = ToastClock::new(1000, 1000, t0);
        c.step(ms(1000), false);
        assert_eq!(c.step(ms(1500), false), ClockStep::Show { opacity: 0.5, next: FADE_TICK });
        c.set_dragging(true);
        assert_eq!(c.step(ms(1500), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(9000), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        // Dropped off the card: the fade starts from the beginning.
        c.set_dragging(false);
        assert_eq!(c.step(ms(9000), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });
        assert_eq!(c.step(ms(9750), false), ClockStep::Show { opacity: 0.25, next: FADE_TICK });
        assert_eq!(c.step(ms(10000), false), ClockStep::Close);

        // Dropped back on the card: it stays until the pointer leaves.
        let mut c = ToastClock::new(1000, 1000, t0);
        c.step(ms(100), true);
        c.set_dragging(true);
        c.step(ms(2000), false);
        c.set_dragging(false);
        assert_eq!(c.step(ms(2000), true), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(3000), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });

        // A drag that ends before the duration changes nothing.
        let mut c = ToastClock::new(3000, 1000, t0);
        c.set_dragging(true);
        c.step(ms(500), false);
        c.set_dragging(false);
        assert_eq!(c.step(ms(1000), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(ms(3000), false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });

        // No fade: a drag dropped off the card after the duration closes it.
        let mut c = ToastClock::new(1000, 0, t0);
        c.set_dragging(true);
        assert_eq!(c.step(ms(2000), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        c.set_dragging(false);
        assert_eq!(c.step(ms(2000), false), ClockStep::Close);
    }

    #[test]
    fn a_drag_offers_the_file_only_while_it_exists() {
        let mut c = config();
        assert!(drag_files(&c, |_| true).is_empty(), "no file");
        c.url = Some("https://example.com/a.png".into());
        assert!(drag_files(&c, |_| true).is_empty(), "a URL-only task has nothing to drag");
        c.file_path = Some(PathBuf::new());
        assert!(drag_files(&c, |_| true).is_empty());
        c.file_path = Some(PathBuf::from("C:/shots/a.png"));
        assert_eq!(drag_files(&c, |_| true), [PathBuf::from("C:/shots/a.png")]);
        assert!(drag_files(&c, |_| false).is_empty(), "a file that is gone");
        let dir = std::env::temp_dir();
        c.file_path = Some(dir.clone());
        assert!(drag_files(&c, std::path::Path::is_file).is_empty(), "a folder is no file");
    }

    #[test]
    fn a_press_moving_less_than_20_px_stays_a_click() {
        let mut g = sharex_ui::file_drag::Gesture::default();
        g.press(point(px(100.0), px(50.0)));
        if !g.armed() {
            // No drag source on this system: the press never arms, so it always stays a click.
            assert!(!g.moved(point(px(200.0), px(50.0)), true, DRAG_THRESHOLD));
            return;
        }
        assert!(!g.moved(point(px(119.9), px(69.9)), true, DRAG_THRESHOLD));
        assert!(!g.moved(point(px(80.1), px(30.1)), true, DRAG_THRESHOLD));
        assert!(!g.passed());
        assert!(g.moved(point(px(100.0), px(70.0)), true, DRAG_THRESHOLD), "20 px down");
        assert!(g.passed());
        g.press(point(px(100.0), px(50.0)));
        assert!(g.moved(point(px(80.0), px(50.0)), true, DRAG_THRESHOLD), "20 px to the left");
    }

    #[test]
    fn no_duration_or_no_fade() {
        let t0 = Instant::now();
        // No duration: the fade starts at once.
        let mut c = ToastClock::new(0, 1000, t0);
        assert_eq!(c.step(t0, false), ClockStep::Show { opacity: 1.0, next: FADE_TICK });
        // No fade: it closes when the duration ends.
        let mut c = ToastClock::new(1000, 0, t0);
        assert_eq!(c.step(t0 + Duration::from_millis(999), false), ClockStep::Show { opacity: 1.0, next: HOVER_TICK });
        assert_eq!(c.step(t0 + Duration::from_millis(1000), false), ClockStep::Close);
    }

    #[test]
    fn buttons_sit_in_a_centred_block_at_the_bottom_of_the_card() {
        // The default four on a 402 x 227 card (a 1920 x 1080 capture at 400 x 300): one row of 46 px cells.
        let bar = ButtonBar::new((402.0, 227.0), 4, 40.0);
        assert_eq!(bar.height, 58.0);
        assert_eq!(bar.buttons, vec![(112.0, 177.0), (158.0, 177.0), (204.0, 177.0), (250.0, 177.0)]);
        // Three on a 190 x 108 card, as measured in ShareX: the middle one at 75 to 115 across, 58 to 98 down.
        let bar = ButtonBar::new((190.0, 108.0), 3, 40.0);
        assert_eq!(bar.buttons, vec![(29.0, 58.0), (75.0, 58.0), (121.0, 58.0)]);
        // Five there wrap: the block keeps the first row's width and the second row starts at its left.
        let bar = ButtonBar::new((190.0, 160.0), 5, 40.0);
        assert_eq!(bar.height, 104.0);
        assert_eq!(bar.buttons, vec![(29.0, 64.0), (75.0, 64.0), (121.0, 64.0), (29.0, 110.0), (75.0, 110.0)]);
        // Nothing to show: no bar.
        assert_eq!(ButtonBar::new((190.0, 108.0), 0, 40.0).height, 0.0);
        // A button wider than the room starts at the left.
        assert_eq!(ButtonBar::new((60.0, 108.0), 1, 64.0).buttons, vec![(10.0, 34.0)]);
    }

    #[test]
    fn the_pointer_finds_the_button_under_it() {
        let bar = ButtonBar::new((190.0, 108.0), 3, 40.0);
        assert_eq!(bar.button_at((95.0, 78.0)), Some(1));
        assert_eq!(bar.button_at((75.0, 58.0)), Some(1));
        assert_eq!(bar.button_at((115.0, 78.0)), None, "the right edge is the next pixel");
        assert_eq!(bar.button_at((72.0, 78.0)), None, "between buttons");
        assert_eq!(bar.button_at((30.0, 10.0)), None);
    }

    #[test]
    fn tooltips_wait_then_follow_the_pointer() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut t = TooltipClock::default();
        assert_eq!(t.step(ms(0), Some(1)), None);
        assert_eq!(t.step(ms(399), Some(1)), None);
        assert_eq!(t.step(ms(400), Some(1)), Some(1));
        // Over the gap to the next button and on it within 100 ms: its tooltip shows at once.
        assert_eq!(t.step(ms(500), None), None);
        assert_eq!(t.step(ms(560), Some(2)), Some(2));
        // Straight from one button to the next: the same.
        assert_eq!(t.step(ms(600), Some(0)), Some(0));
        // Away for longer: the full delay again.
        assert_eq!(t.step(ms(700), None), None);
        assert_eq!(t.step(ms(900), Some(1)), None);
        assert_eq!(t.step(ms(1299), Some(1)), None);
        assert_eq!(t.step(ms(1300), Some(1)), Some(1));
    }

    #[test]
    fn text_is_cut_to_its_lines_with_an_ellipsis() {
        let path = r"C:\Users\dev\AppData\x.png";
        // Fits: unchanged, line by line, trailing spaces at a break dropped.
        assert_eq!(clamp_lines(&[path], &[(0, 0, 2), (0, 2, path.len())], 2, |_| unreachable!()), "C:\n\\Users\\dev\\AppData\\x.png");
        // More than fits: only the last kept line is cut, with its trailing spaces, whatever follows it.
        let title = "Screenshot saved to clipboard and uploaded";
        let cut = clamp_lines(&[title], &[(0, 0, 20), (0, 20, 34), (0, 34, title.len())], 2, |line| {
            assert_eq!(line, "clipboard and ");
            "clipboard a…".to_string()
        });
        assert_eq!(cut, "Screenshot saved to\nclipboard a…");
        // A last line that ends its paragraph is kept whole, whatever follows (measured on the reference: "abcd" and
        // "The sixth line is quite long, nearly full" stay whole before a seventh line), and so before a blank line.
        assert_eq!(clamp_lines(&["a", "abcd", "c"], &[(0, 0, 1), (1, 0, 4), (2, 0, 1)], 2, |_| unreachable!()), "a\nabcd");
        assert_eq!(clamp_lines(&["a", "b", "", "c"], &[(0, 0, 1), (1, 0, 1), (2, 0, 0), (3, 0, 1)], 2, |_| unreachable!()), "a\nb");
        // A paragraph wrapped onto the last line and on past it: cut.
        assert_eq!(clamp_lines(&["a", "bb cc"], &[(0, 0, 1), (1, 0, 3), (1, 3, 5)], 2, |line| format!("{line}…")), "a\nbb …");
    }

    /// Segoe UI Semibold's advances for ' ' to '~' in font units, 2048 an em: the toast's font on Windows. Kerning
    /// left out.
    const SEGOE_UI_SEMIBOLD: [u16; 95] = [
        563, 622, 896, 1211, 1137, 1721, 1465, 529, 680, 680, 889, 1422, 494, 823, 494, 847, 1137, 824, 1137, 1137, 1180, 1137, 1143, 1098, 1137,
        1143, 494, 494, 1422, 1422, 1422, 909, 1955, 1375, 1237, 1272, 1469, 1060, 1029, 1428, 1506, 597, 812, 1251, 1001, 1893, 1571, 1548, 1197,
        1548, 1275, 1115, 1130, 1440, 1314, 1978, 1268, 1182, 1202, 680, 829, 680, 1422, 850, 591, 1069, 1234, 963, 1234, 1088, 706, 1234, 1192,
        535, 535, 1075, 535, 1814, 1195, 1223, 1234, 1234, 758, 883, 740, 1195, 1039, 1549, 1026, 1041, 951, 680, 570, 680, 1422,
    ];

    /// Yu Gothic UI Semibold's advances, in units of 2048 an em, for the kana and punctuation of the CJK cases: the
    /// font both apps fall back to for Japanese (it alone gives the reference's line breaks). Ideographs are an em.
    const YU_GOTHIC_UI_SEMIBOLD: [(char, u16); 51] = [
        ('ス', 1595), ('ク', 1575), ('リ', 1470), ('ー', 1350), ('ン', 1567), ('シ', 1679), ('ョ', 1294), ('ッ', 1434), ('ト', 1448),
        ('を', 1583), ('し', 1466), ('ま', 1583), ('た', 1649), ('。', 1360), ('フ', 1440), ('ァ', 1321), ('イ', 1491), ('ル', 1735),
        ('は', 1794), ('「', 1024), ('ド', 1481), ('キ', 1575), ('ュ', 1399), ('メ', 1481), ('」', 1024), ('ォ', 1430), ('ダ', 1694),
        ('に', 1636), ('あ', 1712), ('り', 1438), ('す', 1708), ('ア', 1628), ('プ', 1599), ('ロ', 1518), ('て', 1571), ('い', 1712),
        ('、', 1360), ('ば', 1812), ('ら', 1493), ('く', 1260), ('お', 1692), ('ち', 1569), ('だ', 1649), ('さ', 1456), ('…', 1666),
        ('保', 2048), ('存', 2048), ('画', 2048), ('像', 2048), ('待', 2048), ('，', 2048),
    ];

    /// A character's advance in the toast's fonts at `size`: Segoe UI Semibold for ASCII and "…", Yu Gothic UI
    /// Semibold for kana, an em for anything else.
    fn advance(c: char, size: f32) -> f32 {
        let units = match c {
            ' '..='~' => SEGOE_UI_SEMIBOLD[c as usize - 32],
            _ => YU_GOTHIC_UI_SEMIBOLD.iter().find(|p| p.0 == c).map_or(2048, |p| p.1),
        };
        f32::from(units) * size / 2048.0
    }

    /// The pen positions of `text` at `size` ([`advance`]), a character a cluster.
    fn font_pen(text: &str, size: f32) -> Vec<(usize, f32)> {
        let mut x = 0.0;
        let mut pen: Vec<(usize, f32)> = Vec::new();
        for (i, c) in text.char_indices() {
            pen.push((i, x));
            x += advance(c, size);
        }
        pen.push((text.len(), x));
        pen
    }

    /// `text` wrapped at `width` in the toast's fonts at `size`, its lines without their hanging spaces.
    fn wrapped(text: &str, size: f32, width: f32) -> Vec<&str> {
        let (paragraphs, lines) = wrap_text(text, width, usize::MAX, |p| font_pen(p, size));
        lines.iter().map(|&(p, start, end)| paragraphs[p][start..end].trim_end()).collect()
    }

    /// `text` as the toast lays it out: wrapped and cut to `max_lines` as `clamp_text` does, in the toast's fonts.
    fn clamped(text: &str, size: f32, width: f32, max_lines: usize, words: bool) -> String {
        let (paragraphs, lines) = wrap_text(text, width, max_lines + 1, |p| font_pen(p, size));
        clamp_lines(&paragraphs, &lines, max_lines, |line| ellipsis_line(line, &font_pen(line, size), advance('…', size), words))
    }

    /// The text card's body width and the image card's caption width for `ToastWindowSize` 400 x 300 (an 800 x 450
    /// capture on the image card).
    fn widths() -> (f32, f32) {
        let body = body_wrap_width(text_card_width(400));
        let (w, _) = preview_size((800, 450), (400, 300));
        (body, w + 2.0 - 2.0 - 20.0)
    }

    // The expected lines below are the reference's (Avalonia 12.1.6 in the C# app, Windows at 100 %), read from its
    // toasts with these texts as `BalloonTipContentFormat`.

    #[test]
    fn the_text_toasts_body_wraps_as_the_reference_does() {
        let (width, _) = widths();
        assert_eq!(width, 316.0);
        let body = |text| wrapped(text, 13.0, width);
        // "onto" stays on its line with its space hanging past the width (#1033).
        let para = "First paragraph\nSecond paragraph\nThird paragraph\nFourth paragraph\nThe fifth paragraph is long enough that it wraps onto the next line";
        assert_eq!(body(para), ["First paragraph", "Second paragraph", "Third paragraph", "Fourth paragraph", "The fifth paragraph is long enough that it wraps onto", "the next line"]);
        // "i" alone, then the over-long word broken where each line is full (#1033).
        let long = "i ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ";
        assert_eq!(body(long), ["i", "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLM", "NOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWX", "YZ"]);
        // A Windows path breaks only after "C:", then where the line is full; a URL after its hyphen.
        let path = r"Saved to C:\Users\dev\Documents\ShareX\Screenshots\2026-12\ShareX_Screenshot_20261201_123456.png and https://example.com/i/abc123/some-long-file-name.png";
        assert_eq!(
            body(path),
            ["Saved to C:", r"\Users\dev\Documents\ShareX\Screenshots\2026-12\", "ShareX_Screenshot_20261201_123456.png and", "https://example.com/i/abc123/some-long-file-", "name.png"]
        );
        let hyphen = "A well-known state-of-the-art screen-capture tool with drag-and-drop uploads, multi-monitor support and per-monitor-DPI-awareness-everywhere-in-the-whole-application.";
        assert_eq!(
            body(hyphen),
            ["A well-known state-of-the-art screen-capture tool", "with drag-and-drop uploads, multi-monitor support", "and per-monitor-DPI-awareness-everywhere-in-the-", "whole-application."]
        );
        let punct = "Done (uploaded) [ok] {fine}! Really? Yes: 1,000.50 items; see (https://example.com/a/b/c?x=1&y=2) or C:/Users/dev/file.png now.";
        assert_eq!(body(punct), ["Done (uploaded) [ok] {fine}! Really? Yes: 1,000.50", "items; see (https://example.com/a/b/c?x=1&y=2) or", "C:/Users/dev/file.png now."]);
        let cjk = "スクリーンショットを保存しました。ファイルは「ドキュメント」フォルダーにあります。画像をアップロードしています、しばらくお待ちください。截图已保存到文件夹，正在上传图片。";
        assert_eq!(
            body(cjk),
            ["スクリーンショットを保存しました。ファイルは「ドキュメント」フォ", "ルダーにあります。画像をアップロードしています、しばらくお待ち", "ください。截图已保存到文件夹，正在上传图片。"]
        );
        // A line break at the end adds an empty line, and so do spaces at the end that don't fit: both cards are two
        // body lines tall on the reference.
        assert_eq!(body("One line\n"), ["One line", ""]);
        assert_eq!(body(&format!("abc{}", " ".repeat(120))), ["abc", ""]);
        // Six lines and a line break: still six lines on the card, the sixth whole.
        assert_eq!(clamped("1\n2\n3\n4\n5\n6\n", 13.0, width, BODY_MAX_LINES, true), "1\n2\n3\n4\n5\n6");
        // Six lines, the sixth cut by words (`WordEllipsis`).
        let words: Vec<String> = (1..=40).map(|n| format!("word{n}")).collect();
        let words = words.join(" ");
        assert_eq!(
            clamped(&words, 13.0, width, BODY_MAX_LINES, true),
            "word1 word2 word3 word4 word5 word6 word7\nword8 word9 word10 word11 word12 word13 word14\nword15 word16 word17 word18 word19 word20\n\
             word21 word22 word23 word24 word25 word26\nword27 word28 word29 word30 word31 word32\nword33 word34 word35 word36 word37…"
        );
    }

    #[test]
    fn the_image_toasts_caption_wraps_as_the_reference_does() {
        let (_, width) = widths();
        assert_eq!(width, 380.0);
        // Two lines at 12 px, the second cut by characters (`CharacterEllipsis`).
        let caption = |text: &str| clamped(text, 12.0, width, 2, false);
        // "word10" stays on the first line with its space hanging past the width (#1033).
        let words: Vec<String> = (1..=40).map(|n| format!("word{n}")).collect();
        assert_eq!(caption(&words.join(" ")), "word1 word2 word3 word4 word5 word6 word7 word8 word9 word10\nword11 word12 word13 word14 word15 word16 word17 word18 word1…");
        assert_eq!(
            caption("i ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ"),
            "i\nABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUV…"
        );
        assert_eq!(
            caption(r"Saved to C:\Users\dev\Documents\ShareX\Screenshots\2026-12\ShareX_Screenshot_20261201_123456.png and https://example.com/i/abc123/some-long-file-name.png"),
            "Saved to C:\n\\Users\\dev\\Documents\\ShareX\\Screenshots\\2026-12\\ShareX_Scree…"
        );
        assert_eq!(
            caption("A well-known state-of-the-art screen-capture tool with drag-and-drop uploads, multi-monitor support and per-monitor-DPI-awareness-everywhere-in-the-whole-application."),
            "A well-known state-of-the-art screen-capture tool with drag-and-\ndrop uploads, multi-monitor support and per-monitor-D…"
        );
        assert_eq!(
            caption("Done (uploaded) [ok] {fine}! Really? Yes: 1,000.50 items; see (https://example.com/a/b/c?x=1&y=2) or C:/Users/dev/file.png now."),
            "Done (uploaded) [ok] {fine}! Really? Yes: 1,000.50 items; see (https://\nexample.com/a/b/c?x=1&y=2) or C:/Users/dev/file.png now."
        );
        assert_eq!(
            caption("スクリーンショットを保存しました。ファイルは「ドキュメント」フォルダーにあります。画像をアップロードしています、しばらくお待ちください。截图已保存到文件夹，正在上传图片。"),
            "スクリーンショットを保存しました。ファイルは「ドキュメント」フォルダーにあります。画\n像をアップロードしています、しばらくお待ちください。截图已保存到文件夹，…"
        );
    }

    /// One unit a character.
    fn mono(text: &str, width: f32) -> Vec<&str> {
        let (paragraphs, lines) = wrap_text(text, width, usize::MAX, |p| {
            p.char_indices().map(|(i, _)| i).chain([p.len()]).enumerate().map(|(n, i)| (i, n as f32)).collect()
        });
        lines.iter().map(|&(p, start, end)| &paragraphs[p][start..end]).collect()
    }

    #[test]
    fn paragraphs_end_at_every_required_break() {
        assert_eq!(paragraphs("a\r\nb\rc\nd\u{2028}e\u{0C}f"), ["a", "b", "c", "d", "e", "f"]);
        // A line break at the end leaves an empty last line, and a blank line is a paragraph of its own.
        assert_eq!(paragraphs("a\n"), ["a", ""]);
        assert_eq!(paragraphs("a\n\nb"), ["a", "", "b"]);
        assert_eq!(paragraphs(""), [""]);
    }

    #[test]
    fn pen_positions_follow_the_text_through_a_right_to_left_run() {
        // "ab אב": "ab " left to right (3 units each), then two Hebrew letters (4 and 5 units) drawn right to left, so
        // the second letter (byte 5) is drawn first at x 9 and the first (byte 3) after it at x 14.
        let glyphs = vec![(0.0, 0), (3.0, 1), (6.0, 2), (9.0, 5), (14.0, 3)];
        assert_eq!(pen_from_glyphs(glyphs, 18.0, 7), [(0, 0.0), (1, 3.0), (2, 6.0), (3, 9.0), (5, 13.0), (7, 18.0)]);
        // A cluster of two glyphs is one stop as wide as both.
        assert_eq!(pen_from_glyphs(vec![(0.0, 0), (2.0, 0), (5.0, 1)], 7.0, 2), [(0, 0.0), (1, 5.0), (2, 7.0)]);
    }

    #[test]
    fn spaces_hang_past_the_width_and_long_words_start_their_own_line() {
        // The word before a space that doesn't fit stays; the space hangs past the width.
        assert_eq!(mono("ab cd ef", 5.0), ["ab cd ", "ef"]);
        // Several spaces hang together.
        assert_eq!(mono("ab cd    ef", 5.0), ["ab cd    ", "ef"]);
        // A word that doesn't fit goes down whole, leaving the short word before it alone, and then breaks where the
        // line is full.
        assert_eq!(mono("i ABCDEFGHIJ", 5.0), ["i ", "ABCDE", "FGHIJ"]);
        // Nothing fits: the first character on each line.
        assert_eq!(mono("abc", 0.0), ["a", "b", "c"]);
        // Spaces at the end of a paragraph hang before a line break, while at the end of the text the line stops
        // where they stop fitting and the rest of them make a line of their own.
        assert_eq!(mono("abcd   \nx", 5.0), ["abcd   ", "x"]);
        assert_eq!(mono("abcd   ", 5.0), ["abcd ", "  "]);
        // An empty paragraph is one empty line.
        assert_eq!(mono("a\n\nb", 5.0), ["a", "", "b"]);
    }

    #[test]
    fn break_opportunities_follow_uax_14() {
        // After a hyphen, never before; not before a digit after it.
        assert_eq!(mono("well-known", 7.0), ["well-", "known"]);
        assert_eq!(mono("ab -12345", 7.0), ["ab ", "-12345"]);
        // After a slash, not before; `//` stays together.
        assert_eq!(mono("https://example.com/abc", 10.0), ["https://", "example.co", "m/abc"]);
        // A backslash is a prefix: no break next to letters or digits, so a Windows path breaks only after `C:`.
        assert_eq!(mono(r"C:\Users\dev\x", 10.0), ["C:", r"\Users\dev", r"\x"]);
        // No break before closing punctuation, `.`, `,` or `!`, nor after an opening bracket.
        assert_eq!(mono("ab (cd) ef", 6.0), ["ab ", "(cd) ", "ef"]);
        assert_eq!(mono("abcd, ef!", 5.0), ["abcd, ", "ef!"]);
        // Ideographs and kana break between any two, but not before `。` `、` `」` or a small kana.
        assert_eq!(mono("日本語のテキスト", 3.0), ["日本語", "のテキ", "スト"]);
        assert_eq!(mono("保存しました。", 6.0), ["保存しまし", "た。"]);
        assert_eq!(mono("ドキュメント", 2.0), ["ド", "キュ", "メン", "ト"]);
        assert_eq!(mono("「ドキュメント」", 3.0), ["「ド", "キュメ", "ント」"]);
    }

    /// The segments of `text` as strings.
    fn segments(text: &str) -> Vec<&str> {
        word_segments(text).into_iter().map(|(s, e)| &text[s..e]).collect()
    }

    #[test]
    fn word_segments_follow_uax_29_for_paths_words_and_numbers() {
        assert_eq!(segments(r"C:\Users\dev"), ["C", ":", "\\", "Users", "\\", "dev"]);
        assert_eq!(segments("/home/a b"), ["/", "home", "/", "a", " ", "b"]);
        assert_eq!(segments("file.txt don't e.g."), ["file.txt", " ", "don't", " ", "e.g", "."]);
        assert_eq!(segments("1,000.5 v2 snake_case _x"), ["1,000.5", " ", "v2", " ", "snake_case", " ", "_x"]);
        assert_eq!(segments("a  b\r\nc"), ["a", "  ", "b", "\r\n", "c"]);
        assert_eq!(segments("(x)-y"), ["(", "x", ")", "-", "y"]);
        // A combining mark stays with its letter; ideographs are a segment each.
        assert_eq!(segments("e\u{301}t\u{e9} 日本"), ["e\u{301}t\u{e9}", " ", "日", "本"]);
        // A superscript is not a digit; a Roman numeral is a letter.
        assert_eq!(segments("x² Ⅻb 2½"), ["x", "²", " ", "Ⅻb", " ", "2", "½"]);
        // Letters in those blocks stay letters.
        assert_eq!(segments("xⁿ Ⓐb"), ["xⁿ", " ", "Ⓐb"]);
        assert!(segments("").is_empty());
    }

    #[test]
    fn a_word_cut_steps_back_to_a_segment_as_avalonia_does() {
        // A path cuts after its last whole separator: "…\Folder15\…" as on the reference, not "…\Folder15\Fold…".
        assert_eq!(word_cut(r"Folder14\Folder15\Folder16", 22), 18);
        // Before a run of spaces.
        assert_eq!(word_cut("ab cd ef", 7), 5);
        // A word that ends right at the cut is dropped with what follows it (`segmentEnd >= length`).
        assert_eq!(word_cut("ab cd ", 5), 2);
        // A first word that doesn't fit leaves nothing.
        assert_eq!(word_cut("Supercalifragilistic", 19), 0);
    }

    #[test]
    fn the_last_line_is_cut_as_avalonia_cuts_it() {
        // One unit a character, "…" two: what's left of the line's own width after "…".
        let cut = |line: &str, words: bool| ellipsis_line(line, &unit_pen(line, 1.0), 2.0, words);
        // `CharacterEllipsis` keeps a space before "…" ("x yy zzz x …" on the reference); `WordEllipsis` cuts before it.
        assert_eq!(cut("ab cd", false), "ab …");
        assert_eq!(cut("ab cd", true), "ab…");
        assert_eq!(cut(r"Folder14\Folder15\Folder16", true), "Folder14\\Folder15\\…");
        assert_eq!(cut(r"Folder14\Folder15\Folder16", false), "Folder14\\Folder15\\Folder…");
        // Narrower than "…": drawn empty (the reference leaves a wrapped "i " line blank).
        assert_eq!(ellipsis_line("i ", &unit_pen("i ", 3.0), 10.0, true), "");
        // Exactly as wide as "…": only "…".
        assert_eq!(cut("ab", false), "…");
        // The line is as wide as it is shaped: "AV" kerned half a unit makes it 3.5, which leaves room for one "x" before
        // a 1.7 "…" (unkerned it would be 4, with room for both).
        assert_eq!(ellipsis_line("xxAV", &[(0, 0.0), (1, 1.0), (2, 2.0), (3, 2.5), (4, 3.5)], 1.7, false), "x…");
    }

    /// The pen positions of `line` with every character `advance` wide.
    fn unit_pen(line: &str, advance: f32) -> Vec<(usize, f32)> {
        line.char_indices().map(|(i, _)| i).chain([line.len()]).enumerate().map(|(k, i)| (i, k as f32 * advance)).collect()
    }

    #[test]
    fn a_tooltip_goes_above_its_button_inside_the_toast() {
        // "Open folder" (87 x 32) over the middle of three buttons on a 190 x 108 card: centred, 4 px above, on a
        // whole pixel as Avalonia places its popup.
        let card = (190.0, 108.0);
        assert_eq!(tooltip_place(card, (75.0, 58.0), 40.0, (87.0, 32.0), 1.0), (65.0, 14.0 + 58.0 - 4.0 - 32.0));
        assert_eq!(tooltip_place(card, (75.0, 58.0), 40.0, (87.0, 32.0), 2.0).0, 65.5);
        // Over the first button a wide tooltip would leave the window: it is kept inside it.
        assert_eq!(tooltip_place(card, (29.0, 58.0), 40.0, (160.0, 32.0), 1.0).0, 0.0);
        assert_eq!(tooltip_place(card, (121.0, 58.0), 40.0, (160.0, 32.0), 1.0).0, 218.0 - 160.0);
        // A card too short for it above the button: below the button, then kept inside.
        let (_, y) = tooltip_place((190.0, 50.0), (75.0, 4.0), 40.0, (87.0, 32.0), 1.0);
        assert_eq!(y, 78.0 - 32.0);
    }

    #[test]
    fn the_target_monitor_falls_back_to_the_primary() {
        let monitors = vec![
            MonitorChoice { name: r"\\.\DISPLAY1".into(), primary: false, has_cursor: false },
            MonitorChoice { name: r"\\.\DISPLAY2".into(), primary: true, has_cursor: false },
            MonitorChoice { name: r"\\.\DISPLAY3".into(), primary: false, has_cursor: true },
        ];
        assert_eq!(target_monitor(&monitors, ToastWindowMonitor::ActiveMonitor, ""), Some(2));
        assert_eq!(target_monitor(&monitors, ToastWindowMonitor::PrimaryMonitor, ""), Some(1));
        assert_eq!(target_monitor(&monitors, ToastWindowMonitor::SpecificMonitor, r"\\.\display1"), Some(0));
        assert_eq!(target_monitor(&monitors, ToastWindowMonitor::SpecificMonitor, r"\\.\DISPLAY9"), Some(1));
        assert_eq!(target_monitor(&monitors, ToastWindowMonitor::SpecificMonitor, ""), Some(1));
        let no_primary = vec![MonitorChoice { name: "a".into(), primary: false, has_cursor: false }];
        assert_eq!(target_monitor(&no_primary, ToastWindowMonitor::ActiveMonitor, ""), Some(0));
        assert_eq!(target_monitor(&[], ToastWindowMonitor::ActiveMonitor, ""), None);
    }
}
