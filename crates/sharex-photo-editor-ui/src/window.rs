//! `PhotoEditorWindow`: the window with its own title bar (`PhotoEditorWindow.TitleBar.cs`), the tool options bar,
//! the toolbar, the document tabs over the canvas area, the dock on the right and the status bar
//! (`PhotoEditorWindow.cs`), opening and closing (`PhotoEditorWindow.Lifetime.cs`) and the start screen shown while
//! no document is open.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::canvas::{self, CanvasFrame, CanvasGeometry, RulerFrame};
use crate::documents::{self, DocumentEntry};
use crate::layout::{self, ScreenMode, WindowShown};
use crate::settings::EditorSettings;
use crate::{start_screen, sys, PhotoEditorServices, TaskCallback};
use gpui::{
    div, img, prelude::FluentBuilder, px, relative, size, App, AppContext, Bounds, Context, FocusHandle, Focusable, FontWeight, ImageSource,
    InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Render, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, TitlebarOptions, Window,
    WindowBounds, WindowControlArea, WindowHandle, WindowOptions,
};
use sharex_l10n::{photo_editor as s, tr};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_theme::Rgba8;
use sharex_ui::{hsla, Theme};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// A task window's callback, taken once when the window closes.
pub(crate) type TaskSlot = Rc<RefCell<Option<TaskCallback>>>;

pub struct PhotoEditorWindow {
    pub(crate) services: PhotoEditorServices,
    pub(crate) settings: EditorSettings,
    pub(crate) screen_mode: ScreenMode,
    pub(crate) panels_hidden: bool,
    /// The main menu open under its header (`Menu`), by header.
    open_menu: Option<(usize, gpui::Entity<sharex_ui::flyout::FlyoutMenu>)>,
    /// Where the menu headers were drawn, in window coordinates: a press or the pointer over one while a menu is open
    /// goes to it through the window's layers.
    menu_headers: Rc<RefCell<Vec<gpui::Bounds<gpui::Pixels>>>>,
    /// The recent files that exist, read when a menu opens (`RecentFiles` checks them as its submenu opens).
    pub(crate) menu_recent: Vec<std::path::PathBuf>,
    /// The main menu's keyboard: Alt, the access keys and the headers' keyboard mode (#871).
    pub(crate) menu_keys: crate::menu_keys::MenuBarKeyboard,
    /// The painting tool Alt switched to the Eyedropper, to go back to when it is let go (`_springReturn`).
    spring_return: Option<sharex_photo_editor::tools::ToolId>,
    /// The dock's groups and what it keeps between frames.
    pub(crate) dock: crate::dock_view::DockState,
    /// The Layers panel's state.
    pub(crate) layers: crate::layers_panel::LayersPanel,
    /// The Channels, Paths, Navigator and Info panels' state.
    pub(crate) side: crate::side_panels::SidePanels,
    /// The Color and Adjustments panels' state.
    pub(crate) colors: crate::color_panels::ColorPanels,
    /// The foreground and background colours with their alpha (`_foreground`, `_background`); the settings keep
    /// their hex.
    pub(crate) foreground: sharex_photo_editor::color::Color,
    pub(crate) background: sharex_photo_editor::color::Color,
    /// The tools and what the canvas keeps for them.
    pub(crate) tools: crate::tool_host::ToolState,
    /// The toolbar's open flyout and held press.
    pub(crate) toolbar: crate::toolbar::ToolbarState,
    /// The options bar's boxes, sliders and open popup.
    pub(crate) options: crate::options_bar::OptionsBar,
    /// The Brushes panel's form for the active painting tool.
    pub(crate) brushes: crate::brushes_panel::BrushesPanel,
    pub(crate) properties: crate::properties_panel::PropertiesPanel,
    /// The live preview of an adjustment or filter dialog, while one is open (`PreviewSession`).
    pub(crate) preview_session: Option<crate::preview_session::PreviewSession>,
    /// The type layer being edited on the canvas, and its text box (`IsTextEditing`).
    pub(crate) text_editing: Option<crate::text_editing::TextEditor>,
    /// What Filter > Last Filter runs again (`RepeatLastFilter`).
    pub(crate) last_filter: Option<crate::filter_commands::LastFilter>,
    /// `BrushPresets`: the built-in presets and the ones New Brush Preset added.
    pub(crate) brush_presets: Vec<sharex_photo_editor::resources::BrushPreset>,
    /// The traced edges of the selection last drawn, by its mask (`_outlineSource`, `_outline`).
    outline: Option<(sharex_photo_editor::surface::Mask, canvas::SelectionEdges)>,
    /// The drawn ants overlay, kept across frames.
    ants: Rc<RefCell<canvas::AntsCache>>,
    /// The selection's edges worked out for the frame being rendered.
    pending_selection: Option<canvas::SelectionEdges>,
    /// A status message (`SetStatus`).
    status_text: Option<String>,
    /// Set for a window opened by an after capture task (`TaskDocument`): closing it hands the image back.
    task: Option<TaskSlot>,
    pub(crate) focus: FocusHandle,
    pub(crate) thumbnails: start_screen::Thumbnails,
    pub(crate) recent: start_screen::RecentList,
    /// The status bar's zoom percentage (`_zoomBox`).
    pub(crate) zoom_box: crate::zoom_box::ZoomBox,
    /// The guide being dragged out of a ruler (`PendingGuide`).
    pub(crate) pending_guide: Option<crate::ruler_drag::PendingGuide>,
    /// The files being dragged over the window, taken by a drop.
    pub(crate) dragged_files: Option<gpui::ExternalPaths>,
    /// The open documents (`_views`) and the active one (`_view`).
    pub(crate) docs: Vec<DocumentEntry>,
    pub(crate) active: Option<usize>,
    /// The number of the last clipboard paste or New from Clipboard; an older one still reading is dropped.
    pub(crate) clipboard_request: u64,
    canvas: Rc<Cell<CanvasGeometry>>,
    /// The last pointer position over the canvas while panning with the middle button or Space (`_panLast`).
    pan_last: Option<(f32, f32)>,
    space_held: bool,
    /// The pointer's document position (`LastDocPoint`), shown in the status bar and the rulers.
    pub(crate) last_doc_point: (f64, f64),
    pub(crate) cursor_info: String,
    /// The flattened task document, taken when it closed (`TaskResult`).
    task_result: Option<image::RgbaImage>,
    window_title: String,
    /// The zoomed-in picture (from 200%), with what it was made from: the display's revision, the view and the canvas.
    zoomed: Option<(ZoomedKey, (f32, f32, f32, f32), Arc<RenderImage>)>,
    /// The last normal placement seen on X11, with the frame's position (`Position`): `SaveNormalWindowPlacement`,
    /// which C# runs as the window moves; once maximized, GPUI's restore rectangle (#803).
    normal_placement: Option<WindowShown>,
    /// X11: the frame positions that place GPUI's restore rectangle (#803).
    normal_frames: sharex_ui::window_place::NormalFrames,
}

/// What the zoomed-in picture depends on.
#[derive(Clone, PartialEq)]
struct ZoomedKey {
    doc: u64,
    revision: u64,
    view: crate::view::ViewState,
    canvas: CanvasGeometry,
}

/// The `ToolTip` style of `PhotoEditorTheme.axaml`: light and compact.
pub fn tooltip_style() -> sharex_ui::tooltip::TooltipStyle {
    sharex_ui::tooltip::TooltipStyle {
        background: c::TOOLTIP_BACKGROUND,
        foreground: c::TOOLTIP_FOREGROUND,
        border: c::TOOLTIP_BORDER,
        radius: 2.0,
        padding: [7.0, 4.0, 7.0, 4.0],
        max_width: 360.0,
        // The theme's `TextBlock` style: 12px, Normal.
        text_size: 12.0,
        weight: gpui::FontWeight::NORMAL,
    }
}

/// A tooltip builder in the editor's style.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| sharex_ui::tooltip::Tooltip::view_styled(text.clone(), tooltip_style(), window, cx)
}

thread_local! {
    /// While the editor being drawn shows one of its toolbar's or options bar's popups (set at the top of its
    /// render, read while the same render builds the bars).
    static BAR_TIPS_HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the bars' controls go without tooltips this frame.
pub(crate) fn bar_tips_hidden() -> bool {
    BAR_TIPS_HIDDEN.with(|h| h.get())
}

/// [`tooltip`] for the toolbar's and the options bar's controls, left out while one of their popups is open: a popup's
/// light-dismiss layer keeps the pointer from the controls under it (and Avalonia closes a tooltip on a press), where
/// GPUI would show the tooltip of the control the popup was opened from over the popup. With no tooltip on the
/// element, GPUI drops a pending or shown one.
pub(crate) trait BarTip: gpui::StatefulInteractiveElement + Sized {
    fn bar_tip(self, text: impl Into<SharedString>) -> Self {
        // Hidden, the control keeps its description for screen readers.
        if bar_tips_hidden() { sharex_ui::a11y::help_text(self, text) } else { sharex_ui::tooltip::TooltipExt::tip_styled(self, text, tooltip_style()) }
    }
}

impl<E: gpui::StatefulInteractiveElement + Sized> BarTip for E {}

/// Opens a Photo editor window where its settings say (`ApplySavedWindowState`), or centred on the host's screen. The
/// window opens asynchronously (`sharex_ui::when_open`).
pub(crate) fn open(services: PhotoEditorServices, task: Option<TaskSlot>, cx: &mut App) -> gpui::Task<anyhow::Result<WindowHandle<PhotoEditorWindow>>> {
    let settings = services.settings.clone().unwrap_or_default().normalize();
    // GPUI's displays, or the monitors on X11, where GPUI has one display for all of them.
    let screens = sharex_ui::window_place::placement_screens(cx);
    let bounds: Vec<(f32, f32, f32, f32)> = screens.iter().map(|s| s.bounds).collect();
    let target = services.screen.and_then(|t| screens.iter().position(|s| s.target.is(t)));
    let placement = layout::saved_placement(&settings, &bounds, target);
    // GPUI checks the bounds against the display it is given (the primary without one), so the window always gets the
    // display it opens on.
    let screen = placement.screen.map(|i| screens[i].target);
    let display_id = screen.and_then(|s| s.display);
    // On Linux the window draws its frame around the client area the settings keep (`own_frame`).
    let window_size = sharex_ui::own_frame::outer_size(size(px(placement.width), px(placement.height)));
    let bounds = match (placement.origin, screen) {
        // `WindowStartupLocation.Manual` at the remembered position: put there before the map on X11.
        (Some((x, y)), _) => sharex_ui::window_place::opens_at_saved_position((x as i32, y as i32), window_size, cx),
        (None, Some(screen)) => sharex_ui::window_place::centered_with_own_title_bar_on_screen(screen, window_size, cx),
        (None, None) => sharex_ui::window_place::centered_with_own_title_bar(None, window_size, cx),
    };
    let title = SharedString::from(tr(s::PhotoEditorWindow_WindowTitle));
    let mut options = WindowOptions {
        window_bounds: Some(if placement.maximized { sharex_ui::window_place::maximized(bounds) } else { WindowBounds::Windowed(bounds) }),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: true, traffic_light_position: None }),
        window_min_size: Some(size(px(m::WINDOW_MIN_WIDTH), px(m::WINDOW_MIN_HEIGHT))),
        app_id: Some("ShareX".into()),
        display_id,
        ..Default::default()
    };
    sharex_ui::own_frame::apply(&mut options);
    cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Its text boxes' Cut, Copy and Paste flyout is `PhotoEditorTheme`'s, not Fluent's.
        sharex_ui::text_menu::set_flyout_look(window, cx, true, crate::menu_bar::text_box_flyout_look);
        // Cmd+W is its own Close (Ctrl+W, D161), which closes the document rather than the window (#1531).
        sharex_ui::close_shortcut::leave_to_window(window, cx);
        let settings_panels = settings.panels.clone();
        let (settings_foreground, settings_background) = (settings.foreground.clone(), settings.background.clone());
        // `Settings.Swatches.AddRange(DefaultSwatches)` when the window opens with none.
        let mut settings = settings;
        if settings.swatches.is_empty() {
            settings.swatches.extend(crate::color_panels::DEFAULT_SWATCHES.iter().map(|s| s.to_string()));
        }
        let view = cx.new(|cx| PhotoEditorWindow {
            services,
            settings,
            screen_mode: ScreenMode::Standard,
            panels_hidden: false,
            task,
            focus: cx.focus_handle(),
            thumbnails: Default::default(),
            recent: Default::default(),
            zoom_box: crate::zoom_box::ZoomBox::new(window, cx),
            pending_guide: None,
            dragged_files: None,
            docs: Vec::new(),
            active: None,
            canvas: Default::default(),
            pan_last: None,
            space_held: false,
            last_doc_point: (0.0, 0.0),
            cursor_info: String::new(),
            task_result: None,
            window_title: title.to_string(),
            zoomed: None,
            normal_placement: None,
            normal_frames: Default::default(),
            open_menu: None,
            menu_headers: Default::default(),
            menu_recent: Vec::new(),
            menu_keys: crate::menu_keys::MenuBarKeyboard::new(crate::commands::MENU_HEADERS.len(), cx),
            spring_return: None,
            clipboard_request: 0,
            dock: crate::dock_view::DockState::new(crate::dock::from_settings(&settings_panels)),
            layers: crate::layers_panel::LayersPanel::new(window, cx),
            side: Default::default(),
            colors: crate::color_panels::ColorPanels::new(window, cx),
            tools: Default::default(),
            toolbar: Default::default(),
            options: Default::default(),
            brushes: Default::default(),
            properties: Default::default(),
            preview_session: None,
            last_filter: None,
            text_editing: None,
            brush_presets: sharex_photo_editor::resources::BrushPreset::defaults(),
            foreground: sharex_photo_editor::color::Color::parse_hex(&settings_foreground).unwrap_or(sharex_photo_editor::color::Color::BLACK),
            background: sharex_photo_editor::color::Color::parse_hex(&settings_background).unwrap_or(sharex_photo_editor::color::Color::WHITE),
            outline: None,
            ants: Default::default(),
            pending_selection: None,
            status_text: None,
        });
        // `_antsTimer`: every 150ms the ants move on while a selection's edges show.
        view.update(cx, |_, cx| {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                if this.update(cx, |v, cx| v.step_ants(cx)).is_err() {
                    break;
                }
            })
            .detach();
        });
        // `QueueWindowPlacementSave`: the normal placement as the window moves, where only it says that (X11). A window
        // opening maximized isn't sampled yet: the window manager may have maximized it before GPUI has read its state.
        // Each sample waits for the next frame, so a maximize that moves the window first is seen with its state, as C#
        // posts the save.
        if sharex_ui::window_place::remembered_position(window).is_some() {
            view.update(cx, |v, cx| {
                if !placement.maximized {
                    v.track_normal_placement(window);
                }
                cx.observe_window_bounds(window, |_, window, cx| cx.on_next_frame(window, |v, window, _| v.track_normal_placement(window))).detach();
            });
        }
        // `ApplyVisibility` refreshes the start screen as it first shows.
        view.update(cx, |v, _| v.refresh_start_screen());
        // When the control with the keyboard goes (a flyout or the bar closing round it), the window takes the
        // keyboard back, so its keys reach the editor again. A flyout that closes gives it back to what it took it from
        // ([`sharex_ui::flyout::focus_to_give_back`]): the text box a Cut, Copy and Paste flyout opened on keeps its
        // keyboard, as in C# (#1241).
        view.update(cx, |_, cx| {
            cx.on_focus_lost(window, |v, window, cx| {
                let root = v.focus.clone();
                match sharex_ui::flyout::focus_to_give_back(window, cx).filter(|f| root.contains(f, window)) {
                    Some(target) => {
                        window.focus(&target, cx);
                        // GPUI draws no frame for a focus moved here, and only a frame gives the box its text input back.
                        window.defer(cx, |window, _| window.refresh());
                    }
                    None => window.focus(&root, cx),
                }
            })
            .detach();
        });
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| v.update(cx, |v, cx| v.closing(window, cx)));
        view
    })
}

impl Focusable for PhotoEditorWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Runs `f` on `view` in its window once what the app is doing now is over: a menu's or a slider's own update, which
/// holds the window.
pub(crate) fn defer_in<V: 'static>(view: &gpui::WeakEntity<V>, window: gpui::AnyWindowHandle, cx: &mut App, f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static) {
    let view = view.clone();
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            let _ = view.update(cx, |v, cx| f(v, window, cx));
        });
    });
}

impl PhotoEditorWindow {
    /// `BringToFront`: activates the window, restoring it when minimized.
    pub(crate) fn bring_to_front(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        window.activate_window();
    }

    /// `EditorCommands.OpenFile`: activates the document if the file is open, else opens it and adds it to the recent
    /// files; a failure is shown.
    pub(crate) fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = documents::find_open(&self.docs, path) {
            self.activate(i, cx);
            return;
        }
        match documents::open_path(path) {
            Ok(doc) => {
                self.settings.add_recent_file(&path.to_string_lossy());
                self.open_document(doc, None, cx);
            }
            Err(message) => self.show_message(message, window, cx),
        }
    }

    /// `EditorCommands.OpenBitmap` as `PhotoEditorIntegration.Show` calls it: titled "Screenshot" unless a title is
    /// given, keeping the title as the file path when it names a file.
    pub(crate) fn open_image(&mut self, image: image::RgbaImage, title: Option<String>, _window: &mut Window, cx: &mut Context<Self>) {
        let name = title.clone().unwrap_or_else(|| tr(s::EditorCommands_Screenshot).to_string());
        let file = title.as_deref().map(Path::new).filter(|p| p.is_file());
        let doc = documents::from_image(&image, &name, file);
        self.open_document(doc, None, cx);
    }

    /// The image of a task window (`TaskDocument = Document`).
    pub(crate) fn open_task_image(&mut self, image: image::RgbaImage, title: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_image(image, title, window, cx);
        if let Some(entry) = self.docs.last_mut() {
            entry.task = true;
        }
    }

    /// `OpenDocument`.
    pub(crate) fn open_document(&mut self, doc: sharex_photo_editor::PhotoDocument, history_name: Option<&str>, cx: &mut Context<Self>) {
        self.docs.push(DocumentEntry::new(doc, self.settings.history_states, history_name));
        self.activate(self.docs.len() - 1, cx);
    }

    /// `ActivateView`.
    pub(crate) fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        // `if (IsTextEditing) EndTextEditing(true)`, first.
        self.finish_text_editing(true, cx);
        self.flush_property_change();
        if self.active == Some(index) || index >= self.docs.len() {
            return;
        }
        self.active = Some(index);
        // `ActivateView` ends with `ApplyVisibility`.
        self.apply_visibility();
        cx.notify();
    }

    /// `CloseViewAsync` after its save prompt ([`Self::request_close`]): closes a document, taking the task
    /// document's image first, and activates its neighbour (or applies visibility for the empty workspace).
    pub(crate) fn close_view(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.docs.len() {
            return;
        }
        // Closing the active document ends the editing as `ActivateView` does; another one leaves it.
        if self.active == Some(index) {
            self.finish_text_editing(true, cx);
        }
        let mut entry = self.docs.remove(index);
        self.release_properties_for(entry.id, window, cx);
        // The traced selection goes with its document (the start screen draws no canvas to drop it).
        self.outline = None;
        self.ants.borrow_mut().clear();
        if entry.task {
            self.task_result = Some(entry.flattened());
        }
        for image in entry.display.take_all().into_iter().chain(entry.thumbs.take_all()).chain(entry.panel_thumbs.take_all()) {
            let _ = window.drop_image(image);
        }
        if let Some((_, _, image)) = self.zoomed.take_if(|(k, _, _)| k.doc == entry.id) {
            let _ = window.drop_image(image);
        }
        let was_active = self.active == Some(index);
        self.active = match self.active {
            Some(a) if a == index => documents::next_after_close(index, self.docs.len()),
            Some(a) if a > index => Some(a - 1),
            other => other,
        };
        // Another document becomes the active one (`ActivateDocument` applies visibility); closing one in the
        // background leaves the dock as it is.
        if was_active {
            self.apply_visibility();
        }
        if self.active.is_none() {
            // `RefreshStatus` with no view: the tool's hint again, whatever message was showing.
            self.status_text = None;
            self.refresh_start_screen();
            // The canvas isn't laid out while the start screen shows; the next document fits against its next layout.
            self.canvas.set(CanvasGeometry::default());
        }
        cx.notify();
    }

    /// `ShowMessage`.
    pub(crate) fn show_message(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        // `DialogBuilder.ShowMessageAsync`, titled with the editor's name.
        crate::dialogs::message(window.window_handle(), tr(s::PhotoEditorWindow_PhotoEditor).to_string(), text, |_| {}, cx);
    }

    /// Whether a dialog over the editor (its own or ShareX's message box) is open: the editor takes no input then.
    pub(crate) fn dialog_open(window: &Window, cx: &gpui::App) -> bool {
        let handle = window.window_handle();
        crate::dialogs::blocks(handle, cx) || sharex_ui::message_box::blocks(handle, cx)
    }

    /// `EditorCommands.OpenAsync`: the files picked in the system's dialog, one after another.
    pub(crate) fn open_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::dialogs::system_dialog_opened();
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::image_dialogs::open_file_types()).start_folder_opt(self.services.default_folder.clone()).multiple(true).title(tr(s::EditorCommands_Open)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update_in(cx, |v, window, cx| {
                    for path in paths {
                        v.open_file(&path, window, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// `SetStatus`.
    pub(crate) fn set_status(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        self.status_text = text;
        cx.notify();
    }

    /// `ClearRecentFiles`: the list emptied and saved, the start screen read again.
    pub(crate) fn clear_recent_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.recent_files.clear();
        self.save_settings(window, cx);
        self.refresh_start_screen();
        cx.notify();
    }

    /// `ApplyVisibility`'s dock column: back to the clamped setting, which only a save changes (a drag of its
    /// splitter lasts until then).
    pub(crate) fn apply_visibility(&mut self) {
        self.dock.live_width = None;
    }

    /// `TogglePanels` (Tab): the toolbar, options bar and dock hide and come back.
    pub(crate) fn toggle_panels(&mut self, cx: &mut Context<Self>) {
        self.panels_hidden = !self.panels_hidden;
        self.apply_visibility();
        cx.notify();
    }

    /// A left press on header `index`: its menu opens, or closes when it is the one open (`PointerPressed`).
    fn header_pressed(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.menu_keys.keys.header_pressed(index);
        crate::menu_keys::apply(self, requests, window, cx);
    }

    /// The pointer moved onto header `index`: while a menu is open that header's opens (`Menu`'s behaviour); while the
    /// menu bar is in use it is selected.
    fn header_entered(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.menu_keys.keys.header_entered(index);
        crate::menu_keys::apply(self, requests, window, cx);
        cx.notify();
    }

    /// Whether the title bar with the menu is shown.
    fn title_bar_shown(&self) -> bool {
        layout::visibility(self.screen_mode, self.panels_hidden, &self.settings, self.active.is_some()).title_bar
    }

    /// The header at `point`, in window coordinates.
    fn header_at(&self, point: gpui::Point<gpui::Pixels>) -> Option<usize> {
        self.menu_headers.borrow().iter().position(|b| b.contains(&point))
    }

    /// The open menu's layer was pressed (or the window deactivated): a press on a header goes to it; one anywhere
    /// else closed the menu already (the window's press listener, `RootPointerPressed`) and goes no further, as the
    /// menu's popup eats it.
    fn dismiss_menu_at(&mut self, point: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let requests = if !window.is_window_active() {
            self.menu_keys.keys.deactivated()
        } else if let Some(index) = self.header_at(point) {
            self.menu_keys.keys.header_pressed(index)
        } else {
            self.menu_keys.keys.pointer_down(false)
        };
        crate::menu_keys::apply(self, requests, window, cx);
    }

    /// The open menu closed by itself (an item ran): the keyboard it had goes back.
    pub(crate) fn menu_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_menu = None;
        let requests = self.menu_keys.keys.menu_closed();
        crate::menu_keys::apply(self, requests, window, cx);
        cx.notify();
    }

    /// Whether the point is on a header or in the open menu (`Menu.IsLogicalAncestorOf` for a press).
    fn in_menu(&self, point: gpui::Point<gpui::Pixels>, cx: &App) -> bool {
        self.header_at(point).is_some() || self.open_menu.as_ref().is_some_and(|(_, m)| m.read(cx).contains(point, cx))
    }

    /// An access key: the headers it is the key of take it as the menu bar's state says (Alt+letter, or a letter while
    /// the menu bar is in use). Returns whether it was taken.
    fn menu_access_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke.modifiers;
        if k.platform {
            return false;
        }
        let headers: Vec<&str> = crate::commands::MENU_HEADERS.iter().map(|h| tr(*h)).collect();
        let matches = crate::menu_keys::access_matches(&e.keystroke.key, &headers);
        let (taken, requests) = self.menu_keys.keys.access_key(k.alt, k.control, &matches);
        crate::menu_keys::apply(self, requests, window, cx);
        taken
    }

    /// `OnKeyDownTunnel` and `OnKeyUpTunnel` for the modifiers, which GPUI reports as changes: Alt held switches a
    /// painting tool to the Eyedropper until it is let go, and what the window leaves of Alt, Ctrl, Shift and the
    /// Windows key goes to the main menu's access keys.
    fn on_modifiers_changed(&mut self, e: &gpui::ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let change = self.menu_keys.modifiers(e.modifiers);
        // A dialog over the window has the keys (its owner is disabled).
        if Self::dialog_open(window, cx) {
            return;
        }
        let open = self.open_menu.as_ref().map(|(_, m)| m.clone());
        crate::menu_keys::sync_menu_focus(self, open.as_ref(), cx);
        if change.others_down {
            self.menu_keys.keys.key_down();
        }
        if change.others_up {
            self.menu_keys.keys.modifier_up();
        }
        match change.alt {
            Some(true) => {
                let handled = self.alt_spring_down(window, cx);
                let requests = self.menu_keys.keys.alt_down(handled);
                crate::menu_keys::apply(self, requests, window, cx);
            }
            Some(false) => {
                let handled = self.alt_spring_up(window, cx);
                let requests = self.menu_keys.keys.alt_up(handled, change.others_held);
                crate::menu_keys::apply(self, requests, window, cx);
            }
            None => {}
        }
    }

    /// `OnKeyDownTunnel` for Alt: returns whether the window took it. Not while a type layer is edited or a text box
    /// has the keys; every key while slow work runs; a painting tool switches to the Eyedropper (`_springReturn`).
    fn alt_spring_down(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use sharex_photo_editor::tools::ToolId;
        if self.text_editing.is_some() || self.typing(window, cx) {
            return false;
        }
        if self.tools.busy {
            return true;
        }
        let Some(active) = self.tools_manager().map(|m| m.active_id()) else { return false };
        if self.spring_return.is_some() || !matches!(active, ToolId::Brush | ToolId::Pencil | ToolId::Gradient | ToolId::PaintBucket | ToolId::ColorReplacement) {
            return false;
        }
        self.spring_return = Some(active);
        self.with_tools(window, cx, |m, h| m.select(h, ToolId::Eyedropper));
        true
    }

    /// `OnKeyUpTunnel` for Alt: the painting tool comes back; returns whether the window took it.
    fn alt_spring_up(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tool) = self.spring_return.take() else { return false };
        self.with_tools(window, cx, |m, h| m.select(h, tool));
        true
    }

    /// `IsTextInput`: a text or number box has the keys, or a combo list is open.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.layers.typing(window, cx) || self.colors.typing(window, cx) || self.zoom_box.typing(window, cx) || self.layers.blend_open() || self.options_typing(window, cx) || self.properties_typing(window, cx)
    }

    pub(crate) fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.open_menu.take().is_some() {
            cx.notify();
        }
    }

    /// The selection's edges for the canvas when they show (`ShowSelectionEdges`, a selection, not Quick Mask), traced
    /// again only when the selection changed.
    fn selection_edges(&mut self) -> Option<canvas::SelectionEdges> {
        let shown = self.active_doc().filter(|d| self.settings.show_selection_edges && !d.quick_mask).and_then(|d| d.selection().cloned());
        let Some(mask) = shown else {
            // Nothing drawn: the traced selection isn't kept (it would hold a closed document's mask).
            self.outline = None;
            self.ants.borrow_mut().clear();
            return None;
        };
        if !self.outline.as_ref().is_some_and(|(m, _)| m.ptr_eq(&mask)) {
            let segments = sharex_photo_editor::imaging::mask_ops::trace_outline(mask.as_data(), 400_000);
            self.outline = Some((mask, canvas::SelectionEdges::new(segments, self.ants.clone())));
        }
        let (_, edges) = self.outline.as_ref()?;
        let phase = self.active.map_or(0, |i| self.docs[i].ants_phase);
        Some(canvas::SelectionEdges { phase, ..edges.clone() })
    }

    /// Takes the ants tiles nothing draws any more out of the GPU atlas.
    fn drop_stale_ants(&mut self, window: &mut Window) {
        for image in std::mem::take(&mut self.ants.borrow_mut().stale) {
            let _ = window.drop_image(image);
        }
    }

    /// The ants timer's tick.
    fn step_ants(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.active.map(|i| &self.docs[i]) else { return };
        let doc = &entry.doc;
        if doc.selection().is_none() || !self.settings.show_selection_edges || doc.quick_mask {
            return;
        }
        // Past the edge limit the ants stand still; otherwise the phase moves on, and the canvas is redrawn only when
        // there are edges to see.
        let edges = self.outline.as_ref().map(|(_, e)| e);
        if edges.is_some_and(|e| e.segments.len() > canvas::MAX_ANIMATED_SEGMENTS) {
            return;
        }
        let scale = self.canvas.get().scale.max(1.0);
        let visible = edges.is_some_and(|e| e.crosses(&entry.view, entry.view.viewport.0, entry.view.viewport.1, scale));
        if let Some(i) = self.active {
            self.docs[i].ants_phase = (self.docs[i].ants_phase + 1) % 8;
        }
        if visible {
            cx.notify();
        }
    }

    /// `RefreshStartScreen`: reads the recent files again.
    pub(crate) fn refresh_start_screen(&mut self) {
        self.recent = start_screen::RecentList::read(&self.settings.recent_files);
        self.thumbnails.forget_changed();
    }

    /// `SaveNormalWindowPlacement` on X11: a normal window's bounds with its frame's position, and once it is
    /// maximized GPUI's restore rectangle, placed with the frame positions seen (#803).
    fn track_normal_placement(&mut self, window: &Window) {
        use sharex_ui::window_place::X11Normal;
        if let Some(X11Normal::Now((x, y), size) | X11Normal::Restore((x, y), size)) =
            sharex_ui::window_place::x11_normal(window, &mut self.normal_frames)
        {
            // The client area's size, without the frame the window draws on Linux (`own_frame`).
            let size = sharex_ui::own_frame::client_size(size);
            self.normal_placement = Some(WindowShown::Normal(x as f32, y as f32, f32::from(size.width), f32::from(size.height)));
        }
    }

    /// `SaveSettings`: the window's placement, then hands the settings to the host to keep.
    pub(crate) fn save_settings(&mut self, window: &Window, cx: &mut App) {
        // The window as it is now, for a change no bounds callback reported yet (X11).
        self.track_normal_placement(window);
        // `Position` is the frame's top left corner, which GPUI's origin isn't on X11 (#1243).
        let frame = sharex_ui::window_place::remembered_position(window).map(|(x, y)| (x as f32, y as f32));
        let normal = |b: Bounds<gpui::Pixels>| {
            let (x, y) = frame.unwrap_or((f32::from(b.origin.x), f32::from(b.origin.y)));
            // The client area's size, without the frame the window draws on Linux (`own_frame`).
            let size = sharex_ui::own_frame::client_size(b.size);
            WindowShown::Normal(x, y, f32::from(size.width), f32::from(size.height))
        };
        // On X11 GPUI's state can lag the window manager's, which is read instead; a report it hasn't caught up with
        // (maximized either way) keeps the last normal placement seen, as X11 has no restore rectangle.
        let x11_maximized = frame.is_some().then(|| sharex_ui::window_place::is_maximized(window));
        match window.window_bounds() {
            WindowBounds::Fullscreen(_) => layout::save_window_state(&mut self.settings, WindowShown::Other),
            // X11 restored before its normal geometry came: GPUI reports where it goes back to, tracked above.
            WindowBounds::Windowed(b) if frame.is_some() && b != window.bounds() && x11_maximized != Some(true) => {
                match self.normal_placement {
                    Some(restore) => layout::save_window_state(&mut self.settings, restore),
                    // No normal placement seen: the saved one stays, no longer maximized.
                    None if self.settings.remember_window_state => self.settings.window_state.is_maximized = false,
                    None => {}
                }
            }
            WindowBounds::Windowed(b) if x11_maximized != Some(true) => layout::save_window_state(&mut self.settings, normal(b)),
            WindowBounds::Windowed(b) | WindowBounds::Maximized(b) => {
                // GPUI keeps the bounds a maximized window restores to, which `SaveNormalWindowPlacement` stored while
                // it was normal; on X11 those are the maximized bounds, so the last normal placement seen is kept.
                let restore = if frame.is_some() { self.normal_placement } else { Some(normal(b)) };
                if let Some(restore) = restore {
                    layout::save_window_state(&mut self.settings, restore);
                }
                if x11_maximized == Some(false) {
                    // Restored already: not maximized, even with no normal placement seen yet.
                    if self.settings.remember_window_state {
                        self.settings.window_state.is_maximized = false;
                    }
                } else {
                    layout::save_window_state(&mut self.settings, WindowShown::Maximized);
                }
            }
        }
        // `Panels.SaveLayout`.
        self.settings.panels = self.dock.saved_layout();
        // `RightDockWidth = _dockColumn.ActualWidth` while the dock shows.
        let vis = layout::visibility(self.screen_mode, self.panels_hidden, &self.settings, self.active.is_some());
        if vis.dock {
            self.settings.right_dock_width = self.dock.live_width.unwrap_or(crate::settings::dock_width(&self.settings)) as f64;
        }
        if let Some(save) = &self.services.save_settings {
            save(&self.settings, cx);
        }
    }

    /// `OnClosing`: saves the settings, takes the task document's flattened image (`CaptureTaskResult`) and hands it
    /// back to the task.
    fn closing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // `OnClosing` cancels while a tool's slow work runs (`IsBusy`).
        if Self::dialog_open(window, cx) || self.tools.busy {
            return false;
        }
        // A text being typed belongs to its document before the document is asked about or handed back.
        self.end_text_editing_now(true, window, cx);
        self.flush_property_change();
        // `OnClosing`: changed documents are asked about first, one by one; the window closes once they all closed. None
        // is left then, so there is no `_closingConfirmed` to keep: were that close refused, it would let the next one
        // drop changes without asking.
        if self.docs.iter().any(|e| e.doc.is_dirty && !e.task) {
            self.close_all(
                Box::new(|v, closed, window, cx| {
                    if closed {
                        v.close(window, cx);
                    }
                }),
                window,
                cx,
            );
            return false;
        }
        self.save_settings(window, cx);
        if let Some(entry) = self.docs.iter().find(|e| e.task) {
            self.task_result = Some(entry.flattened());
        }
        for entry in &mut self.docs {
            for image in entry.display.take_all().into_iter().chain(entry.thumbs.take_all()).chain(entry.panel_thumbs.take_all()) {
                let _ = window.drop_image(image);
            }
        }
        self.docs.clear();
        self.active = None;
        if let Some(done) = self.task.take().and_then(|slot| slot.borrow_mut().take()) {
            let result = self.task_result.take();
            cx.defer(move |cx| done(result, cx));
        }
        if let Some(handle) = PhotoEditorWindow::handle(window) {
            cx.defer(move |cx| crate::window_closed(handle, cx));
        }
        true
    }

    /// The caption's close button: closes as the system's close does.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing(window, cx) {
            window.remove_window();
        }
    }

    /// Asked of the host every frame, so the icon follows the host's setting (`UseWhiteShareXIcon`); the host keeps
    /// one image per size.
    fn title_icon(&self, window: &Window) -> Option<Arc<RenderImage>> {
        let px_size = (m::TITLE_ICON_SIZE * window.scale_factor()).round() as u32;
        self.services.title_icon.as_ref().and_then(|f| f(px_size))
    }

    /// The main menu (`Menu > MenuItem`: 24 high, 9,3 padding, radius 3, the hover fill, which stays on the open
    /// header), with the open menu under its header and the layer that closes it on a press outside.
    fn menu_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = self.open_menu.clone();
        let keys = &self.menu_keys.keys;
        let underlines = keys.underlines();
        let focus_colors = sharex_ui::focus::focus_colors(&crate::controls::editor_palette(cx));
        let looks: Vec<(crate::menu_keys::Look, bool)> =
            (0..crate::commands::MENU_HEADERS.len()).map(|i| (keys.look(i), keys.focus() == crate::menu_keys::Focus::Header(i) && keys.submenu().is_none())).collect();
        let headers = looks.into_iter().enumerate().map(|(i, (look, keyboard))| {
            let (fill, text) = crate::menu_keys::header_colors(look);
            let header = div()
                .id(("pe-menu", i))
                .relative()
                .h(px(m::MENU_HEADER_HEIGHT))
                // `Padding="9,3"`, rounded to device pixels as Avalonia rounds a thickness (13.5 is 14 at 150%, #1087).
                .px(px(sharex_ui::layout_round::round(m::MENU_HEADER_PADDING_X, window.scale_factor())))
                .rounded(px(m::MENU_HEADER_RADIUS))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .text_color(hsla(text))
                .when_some(fill, |d, fill| d.bg(hsla(fill)))
                .hover(|s| s.bg(hsla(c::HOVER)));
            let header = sharex_ui::a11y::MenuItemA11y::new(crate::menu_bar::header_text(i), None, Some(look == crate::menu_keys::Look::Open), None, keyboard).apply(header);
            let header = if matches!(look, crate::menu_keys::Look::Selected { adorner: true }) { sharex_ui::focus::adorn(header, focus_colors.0, focus_colors.1) } else { header };
            header
                .on_hover(cx.listener(move |v, hovered: &bool, window, cx| {
                    if *hovered {
                        v.header_entered(i, window, cx);
                    } else {
                        v.menu_keys.keys.header_left(i);
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                    cx.stop_propagation();
                    v.header_pressed(i, window, cx);
                }))
                .child({
                    let store = self.menu_headers.clone();
                    gpui::canvas(
                        move |bounds, _, _| {
                            let mut headers = store.borrow_mut();
                            if headers.len() <= i {
                                headers.resize(i + 1, gpui::Bounds::default());
                            }
                            headers[i] = bounds;
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                })
                .child(crate::menu_keys::header_label(tr(crate::commands::MENU_HEADERS[i]), underlines, text, window, cx))
                .when_some(open.as_ref().filter(|(o, _)| *o == i).map(|(_, menu)| menu.clone()), |d, menu| {
                    // The menu's top left on the header's bottom left, as the reference opens it.
                    d.child(div().absolute().top(px(m::MENU_HEADER_HEIGHT)).left_0().child(sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(4)))
                })
        });
        // The menu bar holds the keyboard while a header has it (`Menu > MenuItem` focused), so the keys come through
        // the window's handlers to it.
        sharex_ui::a11y::menu(div().id("pe-menu-bar").track_focus(&self.menu_keys.focus))
            .flex_none()
            // A height rounds up to device pixels in Avalonia (32.5 is 33 at 125%, #1087); GPUI would round it down.
            .h(px(sharex_ui::layout_round::round_up(m::MENU_HEIGHT, window.scale_factor())))
            .px(px(m::MENU_PADDING_X))
            .flex()
            .items_center()
            .children(headers)
    }

    /// While a menu is open: the window's layer that a press outside the menu closes it on (the popup eats the press,
    /// `Popup` light dismiss; a press on another header opens that menu), and the pointer moving onto another header
    /// opening that one (`Menu`'s behaviour), heard by the window as the layer covers the headers.
    fn menu_layer(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.open_menu.as_ref()?;
        let (close, hover) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(
            div()
                .absolute()
                .inset_0()
                .child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |window, cx| {
                    let point = window.mouse_position();
                    let _ = close.update(cx, |v, cx| v.dismiss_menu_at(point, window, cx));
                }))
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Bubble {
                                    let _ = hover.update(cx, |v, cx| {
                                        if let Some(index) = v.header_at(e.position) {
                                            v.header_entered(index, window, cx);
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                ),
        )
    }

    /// `CreateTitleBar`: the icon and menu on the left, the document's name centred on the window when it fits
    /// (`TitleBarPanel`: the two sides share what's left equally until one needs more), the caption buttons on the
    /// right. Everything but the menu and the buttons drags the window.
    fn title_bar(&mut self, title_text: String, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let maximized = window.is_maximized();
        // Each part that moves the window (`WindowDecorationsElementRole.TitleBar`); on Linux the window moves it itself.
        let drag = || sharex_ui::own_frame::drag_area(div().h_full());
        let icon = self.title_icon(window);
        let left = div()
            .flex_1()
            .flex_basis(px(0.0))
            .h_full()
            .flex()
            .items_center()
            .child(drag().w(px(sys::SYSTEM_BUTTONS_INSET)).flex_none())
            .child(
                drag()
                    .flex_none()
                    .flex()
                    .items_center()
                    .pl(px(m::TITLE_ICON_MARGIN_LEFT))
                    .pr(px(m::TITLE_ICON_MARGIN_RIGHT))
                    .child(match icon {
                        Some(icon) => img(ImageSource::Render(icon)).size(px(m::TITLE_ICON_SIZE)).into_any_element(),
                        None => div().size(px(m::TITLE_ICON_SIZE)).into_any_element(),
                    }),
            )
            .child(self.menu_bar(window, cx))
            .child(drag().flex_1());
        let title = div()
            .flex_shrink(1.0)
            .min_w_0()
            .h_full()
            .px(px(m::TITLE_TEXT_MARGIN))
            .flex()
            .items_center()
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(hsla(c::TEXT_DIM)).child(title_text));
        let title = sharex_ui::own_frame::drag_area(title);
        let close = cx.listener(|v, _, window, cx| v.close(window, cx));
        let right = div().flex_1().flex_basis(px(0.0)).h_full().flex().items_center().child(drag().flex_1()).when(sys::DRAWS_CAPTION_BUTTONS, |d| {
            d.child(caption_button("pe-minimize", tr(s::TitleBar_Minimize), MINIMIZE_GLYPH, WindowControlArea::Min, false).on_click(|_, window, _| window.minimize_window()))
                .child(
                    caption_button(
                        "pe-maximize",
                        tr(if maximized { s::TitleBar_Restore } else { s::TitleBar_Maximize }),
                        if maximized { RESTORE_GLYPH } else { MAXIMIZE_GLYPH },
                        WindowControlArea::Max,
                        false,
                    )
                    .on_click(|_, window, _| window.zoom_window()),
                )
                .child(caption_button("pe-close", tr(s::EditorCommands_Close), CLOSE_GLYPH, WindowControlArea::Close, true).on_click(close))
        });
        div().id("pe-title-bar").flex_none().h(px(m::TITLE_BAR_HEIGHT)).w_full().flex().items_center().bg(hsla(c::CHROME)).child(left).child(title).child(right)
    }
}

/// The status bar: the zoom box, the document's size and the pointer's position on the left, the status text
/// filling the rest (`RefreshStatus`).
impl PhotoEditorWindow {
    /// `_busy`: over the whole window (it takes every press), black at 120 of 255, with the message (white, 14px) 10
    /// above a 260 wide progress bar, centred. Fluent's `ProgressBar`: 4 high, the track base-low (white at 0x33),
    /// the done part the accent, the control corner radius. The block (19 + 10 + 4 high) is centred down the window as
    /// Avalonia places it, an exact half pixel rounded to even (`layout_round::center`), where GPUI's flex centring
    /// would put it a pixel lower.
    fn busy_overlay(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let top = sharex_ui::layout_round::center(f32::from(sharex_ui::own_frame::content_size(window).height), 33.0, scale);
        let accent = crate::controls::editor_palette(cx).accent;
        let progress = f32::from_bits(self.tools.busy_progress.load(std::sync::atomic::Ordering::Relaxed)).clamp(0.0, 1.0);
        div()
            .id("pe-busy-blocker")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x0000_0078))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(top))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    // 14px Segoe UI's line (18.6) rounded up by layout to 19.
                    .child(div().h(px(19.0)).text_size(px(14.0)).text_color(gpui::white()).child(self.tools.busy_message.clone()))
                    .child(
                        div()
                            .w(px(260.0))
                            .h(px(4.0))
                            .rounded(px(2.0))
                            .bg(gpui::rgba(0xFFFF_FF33))
                            .child(div().h_full().w(px(260.0 * progress)).rounded(px(2.0)).bg(hsla(accent))),
                    ),
            )
    }
}

fn status_bar(zoom: impl IntoElement, doc_info: String, cursor_info: String, status: String, line_height: f32) -> impl IntoElement {
    // Sizes round up to device pixels as Avalonia rounds them (27.5 is 28 at 125%, #1087), and the line is centred in
    // device pixels.
    let scale = sharex_ui::border::scale();
    let (height, line) = (sharex_ui::layout_round::round_up(m::STATUS_HEIGHT, scale), sharex_ui::layout_round::round_up(m::SMALL_FONT_SIZE * line_height, scale));
    // Avalonia rounds the 11px line (14.6px) up to 15 and centres it at 3.5px, which its layout rounding takes to 4
    // (halves to even); GPUI would put it at 3.
    let top = (((height * scale).round() - (line * scale).round()) / 2.0).round_ties_even() / scale;
    div().flex_none().mt(px(m::STATUS_MARGIN_TOP)).h(px(height)).bg(hsla(c::CHROME)).child(
        div()
            .mx(px(m::STATUS_MARGIN_X))
            .h_full()
            .flex()
            .items_start()
            .gap(px(4.0))
            .text_size(px(m::SMALL_FONT_SIZE))
            .line_height(px(line))
            .pt(px(top))
            .text_color(hsla(c::TEXT_DIM))
            // Centred in the bar's height, over the text's inset.
            .child(div().flex_none().mt(px(-top)).h(px(height)).flex().items_center().child(zoom))
            .child(div().flex_none().mx(px(10.0)).whitespace_nowrap().child(doc_info))
            .child(div().flex_none().mx(px(10.0)).min_w(px(110.0)).whitespace_nowrap().child(cursor_info))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(status)),
    )
}

pub const MINIMIZE_GLYPH: &str = "M0 5.5 H10";
pub const MAXIMIZE_GLYPH: &str = "M0.5 0.5 H9.5 V9.5 H0.5 Z";
pub const RESTORE_GLYPH: &str = "M0.5 2.5 H7.5 V9.5 H0.5 Z M2.5 2.5 V0.5 H9.5 V7.5 H7.5";
pub const CLOSE_GLYPH: &str = "M0 0 L10 10 M10 0 L0 10";

/// A caption glyph: a 10 by 10 path stroked 1px wide (`CreateCaptionButton`). Avalonia doesn't clip the stroke to
/// the path's box, so the close cross's ends spill a pixel past it: the glyph is drawn on a 12px canvas around it.
pub fn glyph(path: &str, color: Rgba8) -> impl IntoElement {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="-1 -1 12 12"><path d="{path}" fill="none" stroke="{}" stroke-width="1"/></svg>"#,
        sharex_ui::vector::svg_hex(color)
    );
    div().ml(px(-1.0)).mt(px(-1.0)).child(sharex_ui::vector::vector(svg, 12.0, 12.0))
}

/// `Button.caption`: 46 by 32 with the hover and pressed fills, red for close with a white glyph.
pub fn caption_button(id: &'static str, tip: &'static str, path: &str, area: WindowControlArea, close: bool) -> gpui::Stateful<gpui::Div> {
    let group = SharedString::from(format!("{id}-group"));
    let (hover, pressed) = if close { (c::CLOSE_HOVER, c::CLOSE_PRESSED) } else { (c::HOVER, c::PRESSED) };
    let glyphs = div().relative().size(px(10.0)).child(div().absolute().top_0().left_0().child(glyph(path, c::TEXT))).when(close, |d| {
        d.child(div().absolute().top_0().left_0().opacity(0.0).group_hover(group.clone(), |s| s.opacity(1.0)).child(glyph(path, c::WHITE)))
    });
    sharex_ui::a11y::button(div().id(id), tip)
        .group(group)
        .flex_none()
        .w(px(sharex_ui::layout_round::round_up(m::CAPTION_BUTTON_WIDTH, sharex_ui::border::scale())))
        .h(px(m::TITLE_BAR_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .window_control_area(area)
        .hover(move |s| s.bg(hsla(hover)))
        .active(move |s| s.bg(hsla(pressed)))
        .tip_styled(tip, tooltip_style())
        .child(glyphs)
}

/// `AccessText`: the label without its access key marker (`_File` shows as File, `__` as one underscore), and the
/// index of the access key's character in what is shown.
pub fn access_text(text: &str) -> (String, Option<usize>) {
    let mut shown = String::with_capacity(text.len());
    let mut key = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '_' {
            match chars.next() {
                Some('_') => shown.push('_'),
                Some(next) => {
                    if key.is_none() {
                        key = Some(shown.chars().count());
                    }
                    shown.push(next);
                }
                None => {}
            }
        } else {
            shown.push(c);
        }
    }
    (shown, key)
}

/// The toolbar's width (`ApplyColumns`): two 34px columns plus 8, or one column wide enough for the color widget.
fn toolbar_width(two_columns: bool) -> f32 {
    const COLOR_WIDGET_WIDTH: f32 = 46.0;
    if two_columns { m::TOOLBAR_BUTTON_WIDTH * 2.0 + 8.0 } else { (m::TOOLBAR_BUTTON_WIDTH + 6.0).max(COLOR_WIDGET_WIDTH + 2.0) }
}

/// `EditorSettings.ParseColor(GuideColor, (0, 200, 255))`: `#AARRGGBB` or `#RRGGBB`.
fn guide_color(text: &str) -> Rgba8 {
    match sharex_photo_editor::Color::parse_hex(text) {
        Some(c) => crate::controls::color8(c),
        None => Rgba8::rgb(0x00C8FF),
    }
}

impl PhotoEditorWindow {
    pub(crate) fn active_doc(&self) -> Option<&sharex_photo_editor::PhotoDocument> {
        self.active.map(|i| &self.docs[i].doc)
    }

    /// Before drawing: the canvas's size into the view (fitting a new document), the document's changes into the
    /// display (`Update`), and the replaced tiles out of the GPU atlas.
    fn update_active(&mut self, window: &mut Window) {
        let g = self.canvas.get();
        for image in self.thumbnails.stale.drain(..) {
            let _ = window.drop_image(image);
        }
        let Some(i) = self.active else { return };
        let entry = &mut self.docs[i];
        if g.width > 0.0 && g.height > 0.0 {
            entry.view.set_viewport(g.width as f64, g.height as f64, g.scale as f64);
        }
        entry.take_changes();
        entry.update_display();
        for image in entry.display.take_stale() {
            let _ = window.drop_image(image);
        }

        self.update_zoomed(window);
    }

    /// `Render`'s interpolation modes: from 200% Avalonia draws the document's pixels as squares (`None`), below 100%
    /// it samples between mipmap levels (`HighQuality`); GPUI's images are only ever sampled linearly without mipmaps,
    /// which matches `LowQuality` (100% to 200%) only. Outside that range the visible part is made on the CPU at device
    /// size whenever the view or the pixels change, and drawn one to one.
    fn update_zoomed(&mut self, window: &mut Window) {
        let g = self.canvas.get();
        // GPUI draws the tiles only where one document pixel is one device pixel: anywhere else its linear sampling of
        // separate tiles would show their edges.
        let wanted = self.active.filter(|&i| {
            !self.docs[i].view.one_to_one(g.scale as f64) && g.width > 0.0 && g.height > 0.0
        });
        let Some(i) = wanted else {
            if let Some((_, _, image)) = self.zoomed.take() {
                let _ = window.drop_image(image);
            }
            return;
        };
        let entry = &mut self.docs[i];
        let key = ZoomedKey { doc: entry.id, revision: entry.display.revision(), view: entry.view.clone(), canvas: g };
        if self.zoomed.as_ref().is_some_and(|(k, _, _)| *k == key) {
            return;
        }
        let scale = g.scale as f64;
        // The document's box on the canvas, clipped to it, in device pixels.
        let (l, t, w, h) = entry.view.doc_to_screen().transform_rect((0.0, 0.0, entry.view.doc_width, entry.view.doc_height));
        let x0 = (l.max(0.0) * scale).floor() as i32;
        let y0 = (t.max(0.0) * scale).floor() as i32;
        let x1 = ((l + w).min(g.width as f64) * scale).ceil() as i32;
        let y1 = ((t + h).min(g.height as f64) * scale).ceil() as i32;
        let rect = (x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32);
        let m = entry.view.doc_to_screen();
        let options = crate::display::DisplayOptions::of(&entry.doc, true);
        let image = if entry.view.zoom >= 2.0 {
            m.invert().and_then(|inv| entry.display.nearest_image(&options, |x, y| inv.transform((x / scale, y / scale)), rect))
        } else {
            let s = scale as f32;
            let skia = [m.m11 as f32 * s, m.m21 as f32 * s, m.m31 as f32 * s, m.m12 as f32 * s, m.m22 as f32 * s, m.m32 as f32 * s, 0.0, 0.0, 1.0];
            let sampling = if entry.view.zoom >= 1.0 { crate::display::ViewSampling::Linear } else { crate::display::ViewSampling::Mipmapped };
            entry.display.resampled_image(&options, skia, rect, sampling)
        };
        if let Some((_, _, old)) = self.zoomed.take() {
            let _ = window.drop_image(old);
        }
        let s = g.scale;
        self.zoomed = image.map(|image| (key, (x0 as f32 / s, y0 as f32 / s, rect.2 as f32 / s, rect.3 as f32 / s), image));
    }

    /// The canvas with the rulers above and to its left (`canvasGrid`), and the corner between them.
    fn canvas_area(&mut self, rulers: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (overlay, outline) = self.tool_overlay(window, cx);
        let cursor = self.tool_cursor(outline);
        // `OverlayContext.AccentBrush` is the ShareX accent (`ShareX.Color.Accent.Start`), its labels `AccentTextBrush`.
        let palette = crate::controls::editor_palette(cx);
        let accent = palette.accent_start;
        let item_options = crate::doc_items::ItemOptions {
            show_slices: self.settings.show_slices,
            show_notes: self.settings.show_notes,
            show_count: self.settings.show_count,
            active_tool: self.active_tool(),
            accent,
            accent_text: palette.accent_text,
        };
        let selection = self.pending_selection.take();
        let entry = self.active.map(|i| &self.docs[i]);
        let frame = entry.map(|e| CanvasFrame {
            view: e.view.clone(),
            tiles: e.display.tiles().iter().map(|t| (t.rect, t.image.clone())).collect(),
            checker_size: self.settings.checker_size,
            show_pixel_grid: self.settings.show_pixel_grid,
            show_grid: self.settings.show_grid,
            grid_spacing: self.settings.grid_spacing,
            grid_subdivisions: self.settings.grid_subdivisions,
            show_guides: self.settings.show_guides,
            guides: e.doc.guides.clone(),
            guide_color: guide_color(&self.settings.guide_color),
            zoomed: self.zoomed.as_ref().filter(|(k, _, _)| k.doc == e.id).map(|(_, r, image)| (*r, image.clone())),
            selection,
            items: crate::doc_items::build(&e.doc, &crate::tool_host::tool_view(&e.view, e.ants_phase), &item_options),
            overlay,
            accent,
            pending_guide: self.pending_guide_shown(),
        });
        let marker = crate::controls::accent_border(cx);
        let ruler = |horizontal: bool| {
            entry.map(|e| RulerFrame { view: e.view.clone(), horizontal, pointer: self.last_doc_point, marker })
        };
        let canvas_element = div()
            .id("pe-canvas")
            .flex_1()
            .min_w_0()
            .h_full()
            .on_scroll(cx.listener(Self::on_wheel))
            .on_pinch(cx.listener(Self::on_pinch))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_pan_press))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_press))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_press))
            .on_mouse_move(cx.listener(Self::on_canvas_move))
            .when(self.pan_last.is_none(), |d| d.cursor(cursor))
            .relative()
            .child(canvas::element(frame, self.canvas.clone()))
            .children(self.text_box_element(window, cx));
        let (h, v) = (ruler(true), ruler(false));
        let size = px(crate::ruler::SIZE);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(rulers, |d| {
                d.child(
                    div()
                        .flex_none()
                        .h(size)
                        .flex()
                        .child(div().flex_none().size(size).bg(hsla(c::RULER_CORNER)))
                        .child(Self::ruler_drag(div().flex_1().min_w_0().h_full(), true, cx).child(canvas::ruler_element(h, self.canvas.clone()))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(rulers, |d| d.child(Self::ruler_drag(div().flex_none().w(size).h_full(), false, cx).child(canvas::ruler_element(v, self.canvas.clone()))))
                    .child(canvas_element),
            )
    }

    /// `RefreshTabs`: the active tab joins the canvas area, the others sit on the darker strip.
    fn tabs(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let accent = crate::controls::accent_border(cx);
        let mut out = Vec::new();
        for (i, entry) in self.docs.iter().enumerate() {
            let active = self.active == Some(i);
            let tip = entry.doc.file_path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| entry.doc.title.clone());
            let close = div()
                .id(("pe-tab-close", i))
                .flex_none()
                .size(px(16.0))
                .rounded(px(3.0))
                .flex()
                .items_center()
                .justify_center()
                .opacity(if active { 1.0 } else { 0.6 })
                .hover(|s| s.bg(hsla(c::HOVER)))
                .tip_styled(tr(s::EditorCommands_Close), tooltip_style())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |v, _, window, cx| {
                    cx.stop_propagation();
                    v.request_close(i, Box::new(|_, _, _, _| {}), window, cx);
                }))
                .child(sharex_ui::icon(sharex_icons::photo_editor::CLOSE, 10.0, c::TEXT));
            out.push(
                div()
                    .id(("pe-tab", i))
                    .flex_none()
                    .h(px(m::TAB_STRIP_HEIGHT))
                    .mr(px(1.0))
                    .pl(px(12.0))
                    .pr(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .bg(hsla(if active { c::CHROME } else { c::TAB_INACTIVE }))
                    .when(active, |d| d.scaled_border_t(2.0).border_color(hsla(accent)))
                    .tip_styled(tip, tooltip_style())
                    // The busy overlay is modal: a tool's slow work belongs to the document shown.
                    .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| {
                        if !v.tools.busy {
                            v.activate(i, cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |v, _, window, cx| v.request_close(i, Box::new(|_, _, _, _| {}), window, cx)))
                    .child(div().whitespace_nowrap().text_color(hsla(if active { c::WHITE } else { c::TAB_INACTIVE_TEXT })).child(match self.frozen_tab(i) {
                        Some(focus) => documents::tab_text_for(&entry.doc, entry.view.zoom, focus.active, focus.editing_mask),
                        None => documents::tab_text(&entry.doc, entry.view.zoom),
                    }))
                    .child(close)
                    .into_any_element(),
            );
        }
        out
    }

    pub(crate) fn canvas_point(&self, p: gpui::Point<gpui::Pixels>) -> (f32, f32) {
        let g = self.canvas.get();
        (f32::from(p.x) - g.x, f32::from(p.y) - g.y)
    }

    /// `OnPointerWheelChanged`.
    fn on_wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let (x, y) = self.canvas_point(e.position);
        let notches = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
        let view = &mut self.docs[i].view;
        match crate::wheel::wheel_action(notches, crate::menu_bar::ctrl_held(&e.modifiers) || e.modifiers.alt, e.modifiers.shift) {
            crate::wheel::WheelAction::Zoom(f) => view.zoom_at(view.zoom * f, (x as f64, y as f64)),
            crate::wheel::WheelAction::Pan(dx, dy) => view.pan = (view.pan.0 + dx, view.pan.1 + dy),
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A trackpad pinch (#1522, macOS's magnify gesture): zooms by its magnification, keeping the point under its
    /// centre in place, as Ctrl + wheel zooms around the pointer.
    fn on_pinch(&mut self, e: &gpui::PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let (x, y) = self.canvas_point(e.position);
        let view = &mut self.docs[i].view;
        view.zoom_at(sharex_ui::wheel::pinch_zoom(view.zoom, e.delta), (x as f64, y as f64));
        cx.stop_propagation();
        cx.notify();
    }

    /// `OnPointerPressed` with the middle button: panning starts.
    fn on_pan_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.active.is_some() {
            self.pan_last = Some(self.canvas_point(e.position));
            cx.notify();
        }
    }

    /// `OnPointerPressed` with the left button: panning while Space is held, else the tool's press.
    fn on_left_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.active.is_some() && self.space_held {
            self.pan_last = Some(self.canvas_point(e.position));
            cx.notify();
            return;
        }
        self.tool_press(e, window, cx);
    }

    fn on_pan_release(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.pan_last = None;
    }

    /// `OnPointerMoved` while panning, anywhere in the window: the view follows the pointer.
    fn on_pan_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(i), Some((lx, ly))) = (self.active, self.pan_last) else { return };
        if e.pressed_button.is_none() {
            // The button came up somewhere no release reached (outside the window).
            self.pan_last = None;
            return;
        }
        let (x, y) = self.canvas_point(e.position);
        let view = &mut self.docs[i].view;
        view.pan = (view.pan.0 + (x - lx) as f64, view.pan.1 + (y - ly) as f64);
        self.pan_last = Some((x, y));
        cx.notify();
    }

    /// `OnPointerMoved` over the canvas: the pointer's document position for the status bar and the rulers
    /// (`UpdateStatusForPointer`).
    fn on_canvas_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.is_none() {
            return;
        }
        // A press being dragged hears the window's moves (below).
        if self.pan_last.is_some() || self.tools.pointer_down || self.pending_guide.is_some() {
            return;
        }
        // The tool's move sets the snapped point for the status bar (`UpdateStatusForPointer`).
        self.tool_move(e, window, cx);
        cx.notify();
    }

    /// `OnKeyDownTunnel`: Space held pans with the left button (`SpaceHeld`); a key gesture of the registry runs its
    /// command. (Tab comes as the window's focus action: see `render`.)
    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if Self::dialog_open(window, cx) {
            cx.stop_propagation();
            return;
        }
        // `IsBusy`: while slow work runs, a key goes nowhere unless it is typed in a text or number box (`IsTextInput`
        // comes first, and there an access key still opens its menu, as in the reference).
        let typing = self.layers.typing(window, cx) || self.colors.typing(window, cx) || self.zoom_box.typing(window, cx) || self.options_typing(window, cx) || self.properties_typing(window, cx);
        if self.tools.busy && !typing {
            self.menu_keys.keys.window_took_key();
            cx.stop_propagation();
            return;
        }
        // An access key opens its menu (`_File`: Alt+F) as the menu bar's state says (not from a menu opened from the
        // keyboard), after the window's own handler (`OnKeyDownTunnel` first: a gesture rebound to Alt+F runs);
        // not while the menu isn't shown (full screen), as the access keys skip what isn't visible.
        // Not while a stroke or drag is on: the reference takes every other key then, before an access key can
        // open a menu that would outlast the drag.
        let open = self.open_menu.as_ref().map(|(_, m)| m.clone());
        crate::menu_keys::sync_menu_focus(self, open.as_ref(), cx);
        let alt = e.keystroke.modifiers.alt;
        let access = |v: &Self| alt && v.title_bar_shown() && !v.tools.pointer_down;
        if self.open_menu.is_some() {
            // The window's own handler had the key first ([`Self::main_menu_key`]); the open menu kept the keys it
            // answers, and Alt keys come through to the access keys.
            if access(self) && self.menu_access_key(e, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        // `IsTextInput`: keys typed in a text or number box, or in an open combo list, are theirs; `if (IsTextEditing)
        // { ...; return; }`: while a type layer is edited, keys are the text box's. The tunnel leaves them, so an access
        // key still opens its menu.
        if typing || self.layers.blend_open() || self.text_editing.is_some() {
            if access(self) && self.menu_access_key(e, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.run_shortcut(e, window, cx) {
            self.menu_keys.keys.window_took_key();
            cx.stop_propagation();
            return;
        }
        if access(self) && self.menu_access_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        // What the window leaves goes to the header that has the keyboard (`DefaultMenuInteractionHandler.KeyDown`),
        // then to the access keys (a letter without Alt while the menu bar is in use).
        if self.menu_keys.keys.has_keyboard() && self.title_bar_shown() {
            if let Some(key) = crate::menu_keys::Key::from_name(&e.keystroke.key) {
                let (taken, requests) = self.menu_keys.keys.key(key);
                crate::menu_keys::apply(self, requests, window, cx);
                if taken {
                    cx.stop_propagation();
                    return;
                }
            }
            if !alt && self.menu_access_key(e, window, cx) {
                cx.stop_propagation();
            }
        }
    }

    /// `OnKeyDownTunnel` while the main menu is open: the window's handler has the key before the menu, as the C#
    /// window's tunnel handler has the main menu's keys, whether the menu was opened with a click or from the keyboard
    /// (#1216: Ctrl+S saves, Ctrl+Z undoes and a tool's letter selects the tool with the File menu open, and the menu
    /// stays open). What it leaves goes on to the menu. The menu keeps its navigation keys
    /// ([`crate::menu_keys::main_menu_keeps`], #872). A context menu keeps its keys, as C#'s does.
    fn main_menu_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_menu.is_none() || crate::menu_keys::main_menu_keeps(&e.keystroke) {
            return;
        }
        // `run_shortcut` swallows every key while slow work runs (`IsBusy`) or a press is dragged, as the tunnel does.
        if self.run_shortcut(e, window, cx) {
            self.menu_keys.keys.window_took_key();
            cx.stop_propagation();
            // A frame, in which `menu_keys::sync` closes the menu if the command opened a dialog.
            cx.notify();
        }
    }

    /// The document point under the pointer last (`Canvas.LastDocPoint`).
    pub(crate) fn last_doc_point(&self) -> (f64, f64) {
        self.last_doc_point
    }

    /// The canvas's top left in the window.
    pub(crate) fn canvas_geometry(&self) -> (f32, f32) {
        let g = self.canvas.get();
        (g.x, g.y)
    }

    /// Whether the middle button, or the left with Space, pans the view now.
    pub(crate) fn panning(&self) -> bool {
        self.pan_last.is_some()
    }

    /// Whether Space is held (`SpaceHeld`).
    pub(crate) fn space_held(&self) -> bool {
        self.space_held
    }

    /// Whether no main menu is open.
    pub(crate) fn open_menu_is_none(&self) -> bool {
        self.open_menu.is_none()
    }

    /// `OnKeyDownTunnel` past the text input check: Space starts a pan and a command's gesture runs it. Returns
    /// whether the key was taken.
    pub(crate) fn run_shortcut(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // `IsBusy`: no keys while a tool's slow work runs.
        if self.tools.busy {
            return true;
        }
        // `OnKeyDownTunnel` returns while `IsTextEditing`: no shortcut runs, wherever the keyboard is.
        if self.text_editing.is_some() {
            return false;
        }
        // While a stroke or drag is on, only modifier keys, Space, Escape and Enter reach the tool; commands wait.
        if self.tools.pointer_down && !matches!(e.keystroke.key.as_str(), "shift" | "control" | "alt" | "platform" | "space" | "escape" | "enter") {
            return true;
        }
        if e.keystroke.key == "space" {
            if !self.space_held {
                self.space_held = true;
                cx.notify();
            }
            return true;
        }
        // `Tools.Active.KeyDown`, before the editor's commands.
        if self.tool_key_down(e, window, cx) {
            return true;
        }
        if let Some(id) = crate::menu_bar::command_for(&e.keystroke, self, cx) {
            // `Match` takes the key whether or not the command can run now.
            if self.can_execute(id) {
                self.execute(id, window, cx);
            }
            return true;
        }
        // `Tools.HandleShortcut`: a tool's letter, without Ctrl or Alt, selects it (Shift cycles its group).
        is_tool_shortcut(&e.keystroke, &self.settings.hidden_tools) && self.tool_shortcut(&e.keystroke, window, cx)
    }

    fn on_key_up(&mut self, e: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "space" {
            self.space_held = false;
            cx.notify();
        }
        self.tool_key_up(&e.keystroke, window, cx);
    }
}

impl PhotoEditorWindow {
    /// A press anywhere in the window, before anything handles it.
    fn menu_press(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let in_menu = self.in_menu(position, cx);
        let requests = self.menu_keys.keys.pointer_down(in_menu);
        crate::menu_keys::apply(self, requests, window, cx);
        // The press goes on; what it lands on takes the keyboard if it takes any, else the window does.
        if !in_menu && self.menu_keys.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }
}

impl crate::menu_keys::MenuBarHost for PhotoEditorWindow {
    fn menu_bar_keyboard(&mut self) -> &mut crate::menu_keys::MenuBarKeyboard {
        &mut self.menu_keys
    }

    /// Opens the menu under header `index`, with its first enabled item selected when it opens from the keyboard
    /// (`Open(item, selectFirst: true)`).
    fn show_menu(&mut self, index: usize, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A tab menu of the dock goes as a main menu opens (the access keys reach the window past it).
        self.dock.menu = None;
        // File, the only menu with recent files.
        if index == 0 {
            self.menu_recent = self.settings.recent_files.iter().map(std::path::PathBuf::from).filter(|p| p.is_file()).take(15).collect();
        }
        let view = cx.entity();
        let first = if first { crate::menu_bar::first_enabled(index, self, &view.downgrade(), window.window_handle()) } else { None };
        let menu = crate::menu_bar::open(index, first, &view, window, cx);
        self.open_menu = Some((index, menu));
        cx.notify();
    }

    fn hide_menu(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
    }

    fn root_focus(&self) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

/// Whether a key is a tool's one-letter shortcut (`ToolManager.HandleShortcut`): a letter some tool on the toolbar has
/// (not one of the `HiddenTools`), without Ctrl or Alt.
fn is_tool_shortcut(k: &gpui::Keystroke, hidden: &[String]) -> bool {
    if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
        return false;
    }
    let mut chars = k.key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return false };
    let letter = c.to_ascii_uppercase();
    letter.is_ascii_uppercase()
        && sharex_photo_editor::tools::default_layout()
            .iter()
            .flat_map(|(_, tools)| tools.iter())
            .filter(|t| !hidden.iter().any(|h| *h == format!("{t:?}")))
            .any(|t| sharex_photo_editor::tools::shortcut(*t) == Some(letter))
}

/// Hands the settings of the open editors to the host, as each does when it closes: for an exit, which closes the
/// windows without asking them.
pub fn save_open_settings(cx: &mut gpui::App) {
    for window in cx.windows() {
        if let Some(handle) = window.downcast::<PhotoEditorWindow>() {
            let _ = handle.update(cx, |v, window, cx| v.save_settings(window, cx));
        }
    }
}

impl Render for PhotoEditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx);
        let (font, line_height) = (theme.font_family, theme.line_height);
        // `ActivateView`'s Deactivate and Activate, before anything is drawn for the document now active.
        if self.tools.manager_made() {
            self.sync_tool_document(window, cx);
        }
        self.update_active(window);
        // Its key-up went to the window that is active now.
        if !window.is_window_active() {
            self.space_held = false;
        }
        // Alt was let go where this window didn't hear it (in a dialog a gesture with Alt opened, or another window):
        // the painting tool comes back now.
        if self.spring_return.is_some() && !window.modifiers().alt {
            cx.defer_in(window, |v, window, cx| {
                v.alt_spring_up(window, cx);
            });
        }
        // A tool change resets the options bar's controls first (its popups and boxes go with the old tool), before
        // the bars and the dock make the new tool's.
        let tool = self.active_tool();
        self.options_for(tool);
        // The selection's edges for this frame; an overlay they no longer need leaves the GPU atlas now, also when
        // the last document closed.
        self.pending_selection = self.selection_edges();
        self.drop_stale_ants(window);
        let title = documents::window_title(self.active_doc());
        if title != self.window_title {
            window.set_window_title(&title);
            self.window_title = title;
        }
        let title_text = self.active_doc().map(|d| d.display_name()).unwrap_or_else(|| tr(s::PhotoEditorWindow_PhotoEditor).to_string());
        let vis = layout::visibility(self.screen_mode, self.panels_hidden, &self.settings, self.active.is_some());
        if !vis.title_bar {
            // No headers to press or point at while the title bar is hidden.
            self.menu_headers.borrow_mut().clear();
            let requests = self.menu_keys.keys.hidden();
            if !requests.is_empty() {
                cx.defer_in(window, move |v, window, cx| crate::menu_keys::apply(v, requests, window, cx));
            }
        }
        crate::menu_keys::sync(self, window, cx);
        // A splitter that isn't drawn can't keep the keyboard, or the keys would go past the editor's handlers: the
        // window takes it back, as Avalonia's does when the focused control goes (Tab hiding the dock, a group
        // closed). The dock's own splitter and one between each two groups are drawn with the dock.
        let drawn = if vis.dock { self.dock.layout.len().max(1) } else { 0 };
        if self.dock.focus_on_retired_splitter(window) | self.dock.focus_on_hidden_splitter(drawn, window) {
            cx.defer_in(window, |v, window, cx| window.focus(&v.focus, cx));
        }
        let dock_width = self.dock.live_width.unwrap_or(crate::settings::dock_width(&self.settings));
        let canvas_area = div().flex_1().min_h_0().relative().map(|d| {
            if vis.start_screen { d.child(start_screen::render(self, window, cx)) } else { d.flex().flex_col().child(self.canvas_area(vis.rulers, window, cx)) }
        });
        let tabs = self.tabs(cx);
        let tabs_scroll = sharex_ui::focus::keyed_scroll("pe-tabs", window, cx);
        let center_width = self.dock.center_width();
        let center = div()
            .relative()
            .child(gpui::canvas(move |b, _, _| center_width.set(f32::from(b.size.width)), |_, _, _, _| {}).absolute().inset_0())
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .when(vis.tabs, |d| {
                // `ScrollViewer` with hidden bars and no vertical scrolling: a horizontal or Shift wheel step scrolls the tabs
                // sideways, 50px a notch, a plain one doesn't.
                d.child(
                    div()
                        .id("pe-tabs")
                        .flex_none()
                        .h(px(m::TAB_STRIP_HEIGHT))
                        .bg(hsla(c::TAB_STRIP))
                        .flex()
                        .overflow_x_scroll()
                        .track_scroll(&tabs_scroll)
                        .restrict_scroll_to_axis()
                        .children(tabs)
                        .child(sharex_ui::scroll_bar::horizontal(&tabs_scroll).wheel_only()),
                )
            })
            .child(canvas_area);
        let info = self.active.map(|i| &self.docs[i]).map(|e| documents::document_info(&e.doc, e.view.rotation)).unwrap_or_default();
        let cursor_info = if self.active.is_some() { self.cursor_info.clone() } else { String::new() };
        // Built only while shown, so a hidden dock measures nothing; hiding it ends a splitter's drag where it got to
        // (the splitter loses the pointer, `DragCompleted`).
        if !vis.dock {
            self.dock.end_drags();
        }
        // The Layers panel says whether it was drawn; a drag or an open list there ends when it isn't.
        self.layers.drawn = false;
        self.brushes.begin_frame();
        self.properties.begin_frame();
        let dock = vis.dock.then(|| (crate::dock_view::dock_gutter(self, dock_width, cx), crate::dock_view::dock_view(self, window, cx)));
        // A drag on a Brushes panel that isn't drawn this frame (hidden, another tab) ends there.
        self.brushes.end_frame();
        if let Some(form) = self.properties.end_frame(vis.dock, cx) {
            form.read(cx).release_images(window);
        }
        if !self.layers.drawn {
            self.layers.hidden();
        }
        if !vis.toolbar {
            self.toolbar = Default::default();
        }
        if !vis.options {
            self.close_options_popup();
        }
        // The bars know whether a popup of theirs is open while they are built.
        BAR_TIPS_HIDDEN.with(|h| h.set(self.options_popup_open() || self.toolbar_flyout_open()));
        let toolbar = vis.toolbar.then(|| self.toolbar(toolbar_width(self.settings.toolbar_two_columns), window, cx));
        let options_bar = vis.options.then(|| self.options_bar(window, cx));
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .when_some(toolbar, |d, toolbar| d.child(div().flex_none().mr(px(m::TOOLBAR_MARGIN_RIGHT)).h_full().child(toolbar)))
            .child(center)
            .when_some(dock, |d, (gutter, dock)| d.child(gutter).child(div().flex_none().w(px(dock_width)).h_full().child(dock)));
        let zoom = self.zoom_box_element(window, cx);
        let menu_layer = self.menu_layer(cx);
        let dock_menu = crate::dock_view::dock_menu_layer(self, cx);
        let tool_flyout = self.toolbar_flyout_layer(cx);
        let options_popup = self.options_popup_layer(cx);
        // The frame the window draws on Linux (`own_frame`), its grips idle while a dialog blocks the window.
        let resizable = !Self::dialog_open(window, cx);
        let editor = div()
            .id("photo-editor")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(hsla(c::GUTTER))
            .text_font(font)
            .text_size(px(m::FONT_SIZE))
            .line_height(relative(line_height))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(c::TEXT))
            .on_key_down(cx.listener(Self::on_key_down))
            // `OnKeyDownTunnel` while `IsTextEditing`, wherever the keyboard is: Escape cancels, Ctrl+Enter commits. With
            // the main menu open the window's shortcuts come before the menu.
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| {
                // `AccessKeyHandler.OnPreviewKeyDown` hears every key the window's handler doesn't take.
                v.menu_keys.keys.key_down();
                if Self::dialog_open(window, cx) {
                    return;
                }
                if v.text_editing.is_none() {
                    v.main_menu_key(e, window, cx);
                    return;
                }
                // An open context menu or flyout keeps every key (#1216), the text box's Escape and Ctrl+Enter too: the
                // menu handles them (Escape closes it), and the text box stays open. The text box's own Cut, Copy and
                // Paste flyout is one too (#1241).
                if v.dock.menu.is_some() || sharex_ui::flyout::has_focus(window) {
                    return;
                }
                let k = &e.keystroke;
                if k.key == "escape" {
                    cx.stop_propagation();
                    v.menu_keys.keys.window_took_key();
                    v.end_text_editing_now(false, window, cx);
                } else if k.key == "enter" && crate::menu_bar::ctrl_held(&k.modifiers) {
                    cx.stop_propagation();
                    v.menu_keys.keys.window_took_key();
                    v.end_text_editing_now(true, window, cx);
                }
            }))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            // A tab's right press opens its menu on the release, wherever in the window that is; a release outside
            // it forgets the press.
            .on_mouse_up(MouseButton::Right, cx.listener(|v, e: &gpui::MouseUpEvent, window, cx| crate::dock_view::right_release(v, e.position, window, cx)))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|v, _: &gpui::MouseUpEvent, _, _| v.dock.forget_right_press()))
            // Tab with the main menu open is the window's too (`OnKeyDownTunnel` has it before the menu, #1216): it
            // toggles the panels and the menu stays open, but not during a stroke or slow work, which swallow it. While
            // a type layer is edited the tunnel leaves it to the menu.
            .capture_action(cx.listener(|v, _: &sharex_ui::focus::FocusNextControl, window, cx| {
                if v.open_menu.is_none() || v.text_editing.is_some() || Self::dialog_open(window, cx) {
                    return;
                }
                if !v.tools.busy && !v.tools.pointer_down {
                    v.toggle_panels(cx);
                }
                cx.stop_propagation();
            }))
            // Tab is the window's focus action (`TogglePanels` in the reference, which takes it before focus moves).
            .on_action(cx.listener(|v, _: &sharex_ui::focus::FocusNextControl, window, cx| {
                // No Tab while a dialog is open, a tool's slow work runs or a press is dragged.
                if Self::dialog_open(window, cx) || v.tools.busy || v.tools.pointer_down {
                    return;
                }
                // In a text box Tab moves the keyboard on (`IsTextInput`).
                // While a type layer is edited, Tab is the keyboard's, not `TogglePanels` (the tunnel returns first).
                if v.text_editing.is_some() || v.layers.typing(window, cx) || v.colors.typing(window, cx) || v.zoom_box.typing(window, cx) || v.options_box_focused(window, cx) || v.properties_text_focused(window, cx) || v.properties_form_focused(window, cx) {
                    window.focus_next(cx);
                    sharex_ui::focus::tabbed(window, cx);
                } else if v.open_menu.is_none() {
                    v.toggle_panels(cx);
                }
            }))
            // Shift+Tab isn't `TogglePanels`: it moves the keyboard back, as Avalonia's navigation does.
            .on_action(cx.listener(|v, _: &sharex_ui::focus::FocusPreviousControl, window, cx| {
                if Self::dialog_open(window, cx) || v.tools.busy || v.tools.pointer_down || v.open_menu.is_some() {
                    return;
                }
                window.focus_prev(cx);
                sharex_ui::focus::tabbed(window, cx);
            }))
            // A pan holds the pointer until the button comes up, wherever it goes (`Pointer.Capture`). The platform
            // captures the mouse while a button is down, but an element only hears moves over it, so while a pan is on
            // the window's own listener takes them, outside the window too.
            .when(self.pan_last.is_some(), |d| {
                let view = cx.entity().downgrade();
                d.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Bubble {
                                    let _ = view.update(cx, |v, cx| v.on_pan_move(e, window, cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            // A tool's press keeps the pointer until it is released, wherever it goes: the window's moves and its
            // release, heard on every frame (a release may come before the frame after the press is drawn) and before
            // anything else can stop them.
            .child({
                let view = cx.entity().downgrade();
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let (moved, released, pressed, menu) = (view.clone(), view.clone(), view.clone(), view);
                        // `OnPreviewPointerPressed` and `RootPointerPressed`: a press hides the access keys, and one
                        // outside the menu bar and its menu ends its use.
                        window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                let _ = menu.update(cx, |v, cx| v.menu_press(e.position, window, cx));
                            }
                        });
                        // While a tool (or a guide from a ruler) drags, it holds the pointer (C#'s capture): a second
                        // button's press reaches nothing else, neither a tab nor a panel (#909).
                        window.on_mouse_event(move |_: &gpui::MouseDownEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture && pressed.read_with(cx, |v, _| v.tools.pointer_down || v.pending_guide.is_some()).unwrap_or(false) {
                                cx.stop_propagation();
                            }
                        });
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                let _ = moved.update(cx, |v, cx| {
                                    if v.tools.pointer_down {
                                        v.tool_move(e, window, cx);
                                    }
                                    v.guide_moved(e, cx);
                                });
                            }
                        });
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture && e.button == MouseButton::Left {
                                let _ = released.update(cx, |v, cx| {
                                    v.tool_release(e, window, cx);
                                    v.guide_released(e.position, window, cx);
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_0()
            })
            .map(|d| Self::file_drop(d, cx))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_pan_release))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_pan_release))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::on_pan_release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_pan_release))
            .on_key_up(cx.listener(Self::on_key_up))
            .when(vis.title_bar, |d| d.child(self.title_bar(title_text, window, cx)))
            .when_some(options_bar, |d, bar| {
                // `_optionsHost`: 38 high with padding 6,3, 2 above the canvas area.
                d.child(div().flex_none().h(px(sharex_ui::layout_round::round_up(m::OPTIONS_HEIGHT, window.scale_factor()))).mb(px(m::OPTIONS_MARGIN_BOTTOM)).px(px(6.0)).py(px(3.0)).bg(hsla(c::CHROME)).child(bar))
            })
            .child(body)
            // No message of its own (`SetStatus(null)`, and at the start): the active tool's hint.
            .child(status_bar(
                zoom,
                info,
                cursor_info,
                self.status_text.clone().or_else(|| self.tool_hint()).unwrap_or_default(),
                line_height,
            ))
            .children(menu_layer)
            .children(dock_menu)
            .children(tool_flyout)
            .children(options_popup)
            // While a dialog is open, a press anywhere brings it to the front.
            // `RunBusyAsync`'s overlay takes every press while slow work runs: nothing may change the document under the
            // work.
            .when(self.tools.busy, |d| d.child(self.busy_overlay(window, cx)))
            .children(crate::dialogs::owner_blocker(window.window_handle(), cx))
            .children(sharex_ui::message_box::owner_blocker(window.window_handle(), cx));
        sharex_ui::own_frame::frame(window, resizable, editor)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tools_letter_is_a_shortcut_unless_the_tool_is_hidden() {
        let key = |k: &'static str| gpui::Keystroke::parse(k).unwrap();
        assert!(super::is_tool_shortcut(&key("s"), &[]));
        assert!(super::is_tool_shortcut(&key("shift-s"), &[]));
        assert!(!super::is_tool_shortcut(&key("ctrl-s"), &[]));
        assert!(!super::is_tool_shortcut(&key("x"), &[]), "no tool has X");
        let hidden = ["CloneStamp".to_string(), "PatternStamp".to_string()];
        assert!(!super::is_tool_shortcut(&key("s"), &hidden));
    }

    #[test]
    fn toolbar_width_follows_the_columns() {
        assert_eq!(super::toolbar_width(true), 76.0);
        assert_eq!(super::toolbar_width(false), 48.0);
    }

    #[test]
    fn access_text_drops_the_marker() {
        assert_eq!(super::access_text("_File"), ("File".to_string(), Some(0)));
        assert_eq!(super::access_text("Fil_ter"), ("Filter".to_string(), Some(3)));
        assert_eq!(super::access_text("a__b_c"), ("a_bc".to_string(), Some(3)));
        assert_eq!(super::access_text("Plain"), ("Plain".to_string(), None));
    }
}
