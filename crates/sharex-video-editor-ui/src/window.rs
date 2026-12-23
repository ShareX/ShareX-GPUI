//! The window: its state, its commands and how its parts are put together.

use crate::chrome::{MainMenu, Panel, Panels};
use crate::exporting::{ExportDialog, Exports as _};
use crate::frame;
use crate::host::{PlaysVideo, VideoWindow, Viewer};
use crate::layout::{self, Hit};
use crate::media::MediaPreviews;
use crate::timeline::{Drag, Timeline};
use crate::tracks::Grab;
use crate::VideoEditorServices;
use gpui::{
    div, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Bounds, Context, Entity, ExternalPaths, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString, Styled, Subscription, Window, WindowHandle,
};
use sharex_l10n::{photo_editor as ph, tr, video_editor as v};
use sharex_photo_editor_ui::{chrome as pe, menu_keys};
use sharex_theme::Palette;
use sharex_ui::color_picker::ColorPicker;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::message_box::{self, Buttons, DialogResult, MessageBox};
use sharex_ui::{own_frame, Theme};
use sharex_video_editor::edit::Edge;
use sharex_video_editor::file;
use sharex_video_editor::history::History;
use sharex_video_editor::model::{Id, Media, Project, TrackKind};
use sharex_video_editor::time::Time;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// How long a frame of the window waits for the picture of what is being dragged. Most take a few milliseconds.
const DRAG_WAIT: Duration = Duration::from_millis(12);

/// A colour picker open from a button.
pub(crate) struct OpenPicker {
    pub id: &'static str,
    pub picker: Entity<ColorPicker>,
    pub _subscription: Subscription,
}

pub struct VideoEditorWindow {
    pub(crate) services: VideoEditorServices,
    pub(crate) history: History,
    pub(crate) viewer: Viewer,
    pub(crate) previews: MediaPreviews,
    /// The project's file, once it has one.
    pub(crate) path: Option<PathBuf>,
    pub(crate) selection: Vec<Id>,
    pub(crate) stage: crate::stage::Stage,
    pub(crate) timeline: Timeline<Grab>,
    pub(crate) open_combo: Option<&'static str>,
    pub(crate) picker: Option<OpenPicker>,
    /// The selection the properties were last drawn for.
    shown: Vec<Id>,
    pub(crate) text_box: Option<crate::properties::TextBox>,
    /// The context menu.
    pub(crate) menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    pub(crate) main_menu: MainMenu,
    pub(crate) panels: Panels,
    /// The groups of properties that are folded.
    pub(crate) folded: HashSet<&'static str>,
    pub(crate) inspector_scroll: gpui::ScrollHandle,
    pub(crate) shelf_scroll: gpui::ScrollHandle,
    /// How wide the lists' boxes were last drawn.
    combo_widths: RefCell<HashMap<&'static str, Rc<Cell<f32>>>>,
    pub(crate) export: Option<ExportDialog>,
    pub(crate) export_settings: sharex_video_editor::export::ExportSettings,
    /// How many files are being read.
    importing: usize,
    /// Goes up with every project opened: what was read for the one before is not for this one.
    opened: u64,
    pub(crate) focus: FocusHandle,
    title: String,
    /// The question about unsaved changes was answered: the window may close.
    closing: bool,
}

/// Opens the editor. `files` are added to a new project, or opened when the first is a project.
pub fn show(services: VideoEditorServices, files: Vec<PathBuf>, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let options = frame::window_options(services.screen, tr(v::WindowTitle), size(px(1440.0), px(900.0)), size(px(980.0), px(620.0)), cx);
    let opening = cx.open_window(options, move |window, cx| {
        // The text boxes' own menus have the look of the others.
        sharex_ui::text_menu::set_flyout_look(window, cx, true, pe::text_box_flyout_look);
        let view = cx.new(|cx| VideoEditorWindow::new(services, window, cx));
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| v.update(cx, |v, cx| v.may_close(window, cx)));
        view.update(cx, |v, cx| v.open_files(files, window, cx));
        view
    });
    cx.spawn(async move |_| opening.await.map(|h: WindowHandle<VideoEditorWindow>| h.into()).inspect_err(|e| log::error!("the Video editor window could not be opened: {e:#}")))
}

impl VideoEditorWindow {
    fn new(services: VideoEditorServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = History::new(Project::default());
        let viewer = Viewer::new(history.project().clone(), cx);
        let previews = MediaPreviews::new(cx);
        let focus = sharex_ui::focus::initial_focus(window, cx);
        cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus.clone(), cx)).detach();
        // The user may have put a missing file back meanwhile.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.retry_files(cx);
            }
        })
        .detach();
        Self {
            services,
            history,
            viewer,
            previews,
            path: None,
            selection: Vec::new(),
            stage: Default::default(),
            timeline: Timeline::default(),
            open_combo: None,
            picker: None,
            shown: Vec::new(),
            text_box: None,
            menu: None,
            main_menu: MainMenu::new(cx),
            panels: Panels::default(),
            folded: HashSet::new(),
            inspector_scroll: Default::default(),
            shelf_scroll: Default::default(),
            combo_widths: RefCell::default(),
            export: None,
            export_settings: Default::default(),
            importing: 0,
            opened: 0,
            focus,
            title: String::new(),
            closing: false,
        }
    }

    /// Makes `change` one step to undo.
    pub(crate) fn edit<R>(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Project) -> R) -> R {
        let result = self.history.edit(change);
        self.changed(cx);
        result
    }

    /// Makes `change` part of the step `name`, a drag or a slider being moved ([`Self::finish_edit`] ends it).
    pub(crate) fn edit_open<R>(&mut self, name: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Project) -> R) -> R {
        let result = self.history.edit_open(name, change);
        self.changed(cx);
        result
    }

    pub(crate) fn finish_edit(&mut self, cx: &mut Context<Self>) {
        self.history.close();
        cx.notify();
    }

    /// After the project changed: the player, the previews and the selection follow.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let project = self.history.project().clone();
        self.selection.retain(|&id| project.clip(id).is_some());
        self.previews.sync(&project, cx);
        self.viewer.player.set_project(project);
        cx.notify();
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) {
        if self.history.undo() {
            self.changed(cx);
        }
    }

    pub(crate) fn redo(&mut self, cx: &mut Context<Self>) {
        if self.history.redo() {
            self.changed(cx);
        }
    }

    // Commands on the clips.

    pub(crate) fn split(&mut self, cx: &mut Context<Self>) {
        let time = self.viewer.player.position();
        // The selected clips that the playhead is inside of, or else everything there.
        let only = if self.selection.is_empty() { Vec::new() } else { self.project().clips_across(time, &self.selection) };
        let made = self.edit(cx, |p| p.split(time, &only));
        if !only.is_empty() {
            self.selection = made;
        }
    }

    pub(crate) fn delete(&mut self, close_gap: bool, cx: &mut Context<Self>) {
        let clips = std::mem::take(&mut self.selection);
        self.edit(cx, |p| if close_gap { p.ripple_delete(&clips) } else { p.delete(&clips) });
    }

    /// Whether the playhead is inside a clip that can be split.
    pub(crate) fn can_split(&self) -> bool {
        !self.project().clips_across(self.viewer.player.position(), &[]).is_empty()
    }

    /// Whether the playhead is inside a clip that can be trimmed: a selected one, or any when none is.
    pub(crate) fn can_trim(&self) -> bool {
        !self.project().clips_across(self.viewer.player.position(), &self.selection).is_empty()
    }

    /// Cuts off what is before or after the playhead of the selected clips, or of all under it. The same picture stays shown.
    pub(crate) fn trim_to_playhead(&mut self, edge: Edge, cx: &mut Context<Self>) {
        if !self.can_trim() {
            return;
        }
        self.viewer.player.pause();
        let (time, only) = (self.viewer.player.position(), self.selection.clone());
        if let Some(now) = self.edit(cx, |p| p.trim_to(time, edge, &only)) {
            self.seek(now, cx);
        }
    }

    pub(crate) fn duplicate(&mut self, cx: &mut Context<Self>) {
        let clips = self.selection.clone();
        let made = self.edit(cx, |p| p.duplicate(&clips));
        if !made.is_empty() {
            self.selection = made;
        }
    }

    pub(crate) fn detach_sound(&mut self, cx: &mut Context<Self>) {
        let clips = self.selection.clone();
        self.edit(cx, |p| clips.iter().filter_map(|&c| p.detach_sound(c)).count());
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = self.project().tracks.iter().filter(|t| !t.locked).flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
        cx.notify();
    }

    /// Whether a selected clip is a video that still has its sound.
    pub(crate) fn can_detach(&self) -> bool {
        self.selection.iter().any(|&id| self.project().can_detach(id))
    }

    // Files.

    /// Opens a project, or adds media files to this one and to the timeline.
    pub(crate) fn open_files(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = files.iter().find(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case(file::EXTENSION))) {
            return self.open_project(project.clone(), window, cx);
        }
        self.import(files, true, window, cx);
    }

    /// Reads media files and adds them to the project, on the timeline too when `place`.
    pub(crate) fn import(&mut self, files: Vec<PathBuf>, place: bool, window: &mut Window, cx: &mut Context<Self>) {
        if files.is_empty() {
            return;
        }
        self.importing += 1;
        cx.notify();
        let opened = self.opened;
        let pointers = self.services.pointer_folder.clone();
        let work = sharex_ui::large_stack::spawn("video-editor-import", move || {
            let read = |f: &Path| {
                let mut media = sharex_video_editor::probe::probe(f)?;
                attach_pointer(&mut media, pointers.as_deref());
                Ok(media)
            };
            files.into_iter().map(|f| (read(&f), f)).collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.importing -= 1;
                cx.notify();
                if this.opened != opened {
                    return;
                }
                let read = match read {
                    Ok(read) => read,
                    Err(e) => return this.show_error(e.to_string(), window, cx),
                };
                let mut failed = Vec::new();
                let mut good = Vec::new();
                for (media, path) in read {
                    match media {
                        Ok(media) => good.push(media),
                        Err(e) => failed.push(describe_failure(&path, &e)),
                    }
                }
                if !good.is_empty() {
                    this.edit(cx, |p| {
                        for media in good {
                            add_media(p, media, place);
                        }
                    });
                }
                if !failed.is_empty() {
                    this.show_error(failed.join("\n"), window, cx);
                }
            });
        })
        .detach();
    }

    /// Where the import dialog starts: the folder last used, or the screenshots folder when there is none any more.
    fn import_folder(&self, cx: &App) -> Option<PathBuf> {
        let last = self.services.import_folder.as_ref().and_then(|f| f(cx)).filter(|f| f.is_dir());
        last.or_else(|| self.services.default_folder.clone())
    }

    fn remember_import_folder(&self, files: &[PathBuf], cx: &mut App) {
        if let (Some(save), Some(folder)) = (&self.services.save_import_folder, files.first().and_then(|f| f.parent())) {
            save(folder.to_path_buf(), cx);
        }
    }

    pub(crate) fn browse_media(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use sharex_video_editor::probe::{AUDIO_EXTENSIONS, IMAGE_EXTENSIONS, VIDEO_EXTENSIONS};
        let all: Vec<&str> = VIDEO_EXTENSIONS.iter().chain(&AUDIO_EXTENSIONS).chain(&IMAGE_EXTENSIONS).copied().collect();
        let types = sharex_ui::open_dialog::type_and_all(tr(v::MediaFiles), &all);
        let options = sharex_ui::open_dialog::OpenOptions::file().multiple(true).file_types(types).title(tr(v::ImportMedia)).start_folder_opt(self.import_folder(cx));
        let receiver = sharex_ui::open_dialog::prompt_for_paths(options, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.remember_import_folder(&paths, cx);
                    let place = this.project().is_empty();
                    this.import(paths, place, window, cx);
                });
            }
        })
        .detach();
    }

    /// Runs `then` once the changes are saved or given up; not at all when the user cancels.
    fn after_saving(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.history.is_saved() {
            return then(self, window, cx);
        }
        let question = tr(ph::PhotoEditorWindow_SaveChangesPrompt).replace("{0}", &self.name());
        let mb = MessageBox::new(question, tr(v::WindowTitle), Buttons::YesNoCancel).icon(message_box::Icon::Warning);
        let (view, handle) = (cx.entity().downgrade(), window.window_handle());
        cx.defer(move |cx| {
            message_box::show_over(
                Some(handle),
                mb,
                move |answer, _, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |this, cx| match answer {
                            DialogResult::Yes => this.save(false, window, cx, then),
                            DialogResult::No => then(this, window, cx),
                            _ => {}
                        });
                    });
                },
                cx,
            );
        });
    }

    pub(crate) fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if message_box::blocks(window.window_handle(), cx) {
            return false;
        }
        if self.closing || self.history.is_saved() {
            return true;
        }
        self.after_saving(window, cx, |this, window, _| {
            this.closing = true;
            window.remove_window();
        });
        false
    }

    /// Shows another project, with nothing to undo.
    fn replace_project(&mut self, project: Project, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.viewer.player.pause();
        self.opened += 1;
        self.history = History::new(project);
        self.path = path;
        self.selection.clear();
        self.timeline.fit_next = true;
        self.changed(cx);
        self.seek(Time::ZERO, cx);
    }

    pub(crate) fn new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.after_saving(window, cx, |this, _, cx| this.replace_project(Project::default(), None, cx));
    }

    pub(crate) fn browse_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let types = sharex_ui::open_dialog::type_and_all(tr(v::ProjectFiles), &[file::EXTENSION]);
        let options = sharex_ui::open_dialog::OpenOptions::file().file_types(types).title(tr(v::OpenProject));
        let receiver = sharex_ui::open_dialog::prompt_for_paths(options, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open_project(path, window, cx));
            }
        })
        .detach();
    }

    fn open_project(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.after_saving(window, cx, move |this, window, cx| {
            let before = this.project().clone();
            let (pointers, file) = (this.services.pointer_folder.clone(), path.clone());
            let work = sharex_ui::large_stack::spawn("video-editor-open", move || {
                let mut project = file::open(&file)?;
                project.media.iter_mut().for_each(|m| attach_pointer(m, pointers.as_deref()));
                anyhow::Ok(project)
            });
            cx.spawn_in(window, async move |this, cx| {
                let read = work.await.unwrap_or_else(|e| Err(e.into()));
                let _ = this.update_in(cx, |this, window, cx| match read {
                    Ok(project) if Arc::ptr_eq(&before, this.project()) => this.replace_project(project, Some(path), cx),
                    // Something was changed meanwhile.
                    Ok(project) => this.after_saving(window, cx, |this, _, cx| this.replace_project(project, Some(path), cx)),
                    Err(e) => this.show_error(describe_failure(&path, &e), window, cx),
                });
            })
            .detach();
        });
    }

    /// Saves the project, asking where when it has no file yet or `elsewhere`; then runs `then`.
    pub(crate) fn save(&mut self, elsewhere: bool, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let write = |this: &mut Self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>, then: Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>| {
            this.history.close();
            match file::save(this.project(), &path) {
                Ok(()) => {
                    this.history.mark_saved();
                    this.path = Some(path);
                    cx.notify();
                    then(this, window, cx);
                }
                Err(e) => {
                    let text = tr(ph::EditorCommands_CouldNotSaveFile).replace("{0}", &file_name(&path)).replace("{1}", &format!("{e:#}"));
                    this.show_error(text, window, cx);
                }
            }
        };
        if let Some(path) = self.path.clone().filter(|_| !elsewhere) {
            return write(self, path, window, cx, Box::new(then));
        }
        let folder = self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| self.services.default_folder.clone()).unwrap_or_default();
        let name = format!("{}.{}", self.name(), file::EXTENSION);
        let types = [sharex_ui::save_dialog::FileType::new(tr(v::ProjectFiles), &[file::EXTENSION])];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&folder, Some(&name), &types, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| write(this, path, window, cx, Box::new(then)));
            }
        })
        .detach();
    }

    /// The project's name: its file's, or its first media file's.
    pub(crate) fn name(&self) -> String {
        let stem = |p: &Path| p.file_stem().map(|s| s.to_string_lossy().into_owned());
        let first = || self.project().media.first().and_then(|m| stem(&m.path));
        self.path.as_deref().and_then(stem).or_else(first).unwrap_or_else(|| tr(ph::NewDocumentDialog_Untitled).to_owned())
    }

    pub(crate) fn show_error(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        cx.defer(move |cx| {
            let mb = MessageBox::new(text, tr(v::WindowTitle), Buttons::Ok).icon(message_box::Icon::Error);
            message_box::show_over(Some(handle), mb, |_, _, _| {}, cx);
        });
    }

    // Menus and lists.

    /// A menu item that does something in this window.
    pub(crate) fn entry(&self, label: &'static str, icon: &'static str, gesture: &'static str, window: &Window, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> FlyoutEntry {
        let (view, handle, act) = (cx.entity().downgrade(), window.window_handle(), Rc::new(act));
        let entry = FlyoutEntry::item(label, icon, move |cx| {
            let (view, act) = (view.clone(), act.clone());
            // The menu runs this while the window is being updated.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| view.update(cx, |this, cx| act(this, window, cx)));
            });
        });
        if gesture.is_empty() { entry } else { entry.gesture(SharedString::from(sharex_ui::keys::shortcut_text(gesture).into_owned())) }
    }

    pub(crate) fn open_menu(&mut self, at: Point<Pixels>, entries: Vec<FlyoutEntry>, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        // With room for the icons.
        let mut look = (*pe::menu_look(cx)).clone();
        (look.icon_column, look.icon_gap) = (16.0, 8.0);
        let menu = cx.new(|_| {
            FlyoutMenu::new("video-editor-menu", move |_| entries.clone(), move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
            .look(Rc::new(look))
        });
        self.menu = Some((at, menu));
        cx.notify();
    }

    /// A drop-down list of `items`, `width` wide or as wide as its place (0).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn combo(
        &self,
        id: &'static str,
        name: &'static str,
        items: Vec<SharedString>,
        selected: Option<usize>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let select = Rc::new(sharex_ui::fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            this.open_combo = None;
            on_select(this, index, window, cx);
            cx.notify();
        }));
        let set_open = sharex_ui::fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            this.open_combo = open.then_some(id);
            cx.notify();
        });
        let text = selected.and_then(|i| items.get(i)).cloned().unwrap_or_default();
        let combo = pe::Combo { key: id.into(), items, selected, text, open: self.open_combo == Some(id), enabled: true, min_width: width };
        let drawn = self.combo_widths.borrow_mut().entry(id).or_default().clone();
        let combo = pe::combo(combo, drawn, Rc::new(set_open), Rc::new(move |i, w: &mut Window, cx: &mut App| select(i, w, cx)), window, cx);
        sharex_ui::a11y::name(div().id(SharedString::from(format!("{id}-named"))), name)
            .map(|d| if width > 0.0 { d.flex_none().w(px(width)) } else { d.w_full() })
            .child(combo)
            .into_any_element()
    }

    // Keys.

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if message_box::blocks(window.window_handle(), cx) {
            return;
        }
        if self.export.is_some() {
            if e.keystroke.key == "escape" {
                self.close_export(cx);
                cx.stop_propagation();
            }
            return;
        }
        self.sync_menu_focus(cx);
        let alt = e.keystroke.modifiers.alt;
        if self.main_menu.open.is_some() || self.menu.is_some() || self.is_typing(window, cx) {
            if alt && self.menu.is_none() && self.access_key(e, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        // The menu bar has the keyboard after Alt.
        if self.main_menu.keys.keys.has_keyboard() {
            let taken = match menu_keys::Key::from_name(&e.keystroke.key) {
                Some(key) => {
                    let (taken, requests) = self.main_menu.keys.keys.key(key);
                    menu_keys::apply(self, requests, window, cx);
                    taken
                }
                None => false,
            };
            if taken || self.access_key(e, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.shortcut(e, window, cx) {
            self.main_menu.keys.keys.window_took_key();
            cx.stop_propagation();
        } else if alt && self.access_key(e, window, cx) {
            cx.stop_propagation();
        }
    }

    /// Does what a key is for in the editor. Whether it is for anything.
    pub(crate) fn shortcut(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let command = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if m.alt || (m.control && m.platform) {
            return false;
        }
        match (command, m.shift, key) {
            (true, false, "z") => self.undo(cx),
            (true, true, "z") | (true, false, "y") => self.redo(cx),
            (true, false, "n") => self.new_project(window, cx),
            (true, false, "o") => self.browse_project(window, cx),
            (true, false, "s") => self.save(false, window, cx, |_, _, _| {}),
            (true, true, "s") => self.save(true, window, cx, |_, _, _| {}),
            (true, false, "i") => self.browse_media(window, cx),
            (true, false, "e") => self.open_export(cx),
            (true, false, "d") => self.duplicate(cx),
            (true, false, "a") => self.select_all(cx),
            (false, false, "s") => self.split(cx),
            (false, false, "q") => self.trim_to_playhead(Edge::Start, cx),
            (false, false, "w") => self.trim_to_playhead(Edge::End, cx),
            (false, false, "delete" | "backspace") => self.delete(false, cx),
            (false, true, "delete" | "backspace") => self.delete(true, cx),
            (false, false, "escape") => {
                self.selection.clear();
                cx.notify();
            }
            _ if self.view_shortcut(command, m.shift, key, cx) => {}
            _ => return false,
        }
        // What a key does, it does at the playhead.
        self.end_hover(cx);
        true
    }

    /// Closes the list and the colour picker of properties that are not shown any more: they would come back with those of
    /// another clip, and still change the one before.
    fn sync_lists(&mut self) {
        if self.shown != self.selection {
            self.shown.clone_from(&self.selection);
            self.open_combo = None;
            if self.picker.take().is_some() {
                self.history.close();
            }
        }
    }

    pub(crate) fn is_importing(&self) -> bool {
        self.importing > 0
    }
}

/// Finds the mouse pointer the recorder noted for a video.
fn attach_pointer(media: &mut Media, folder: Option<&Path>) {
    if let Some(folder) = folder.filter(|_| media.kind == sharex_video_editor::model::MediaKind::Video) {
        media.pointer = sharex_video_editor::pointer::load(folder, &media.path);
    }
}

/// Adds a file to the project, and its clip at the end of the main track, or on a sound track.
pub(crate) fn add_media(p: &mut Project, media: Media, place: bool) {
    if place {
        p.adopt_canvas(&media);
    }
    let id = p.add_media(media);
    if place {
        place_media(p, id, None);
    }
}

/// Puts a clip of `media` on the timeline: at `time` on a track that has room, or at the end.
pub(crate) fn place_media(p: &mut Project, media: Id, at: Option<(Id, Time)>) -> Option<Id> {
    let clip = p.new_clip(media)?;
    let id = clip.id;
    if let Some((track, time)) = at {
        return p.insert(track, clip, time).map(|_| id);
    }
    let kind = if p.fits(&clip, TrackKind::Visual) { TrackKind::Visual } else { TrackKind::Sound };
    let found = match kind {
        TrackKind::Visual => p.main_track().filter(|&t| p.track(t).is_some_and(|t| !t.locked)),
        TrackKind::Sound => p.tracks.iter().find(|t| t.kind == kind && !t.locked).map(|t| t.id),
    };
    let track = found.unwrap_or_else(|| p.add_track(kind));
    p.insert(track, clip, Time::MAX).map(|_| id)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Why a file could not be opened, for the user.
pub(crate) fn describe_failure(path: &Path, e: &anyhow::Error) -> String {
    let missing = e.chain().any(|c| c.downcast_ref::<sharex_ffmpeg::Error>().is_some_and(sharex_ffmpeg::Error::is_missing_library));
    if missing {
        return tr(v::LibrariesMissing).replace("{0}", &format!("{e:#}"));
    }
    if e.is::<file::Newer>() {
        return tr(v::NewerProject).to_owned();
    }
    tr(v::CannotOpen).replace("{0}", &file_name(path)).replace("{1}", &format!("{e:#}"))
}

impl Render for VideoEditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        // The handles are drawn where the clip is now: during a drag its picture is worth a short wait, so both move as one.
        self.viewer.poll(if self.is_stage_dragged() { DRAG_WAIT } else { Duration::ZERO }, window);
        self.sync_text_box(window, cx);
        self.sync_lists();
        self.viewer.player.set_bypass(self.bypassed());
        self.track_leaving(sharex_ui::pointer_left_window(window), cx);
        self.viewer.player.peek(self.peeked());
        let title = format!("{}{} - {}", if self.history.is_saved() { "" } else { "*" }, self.name(), tr(v::WindowTitle));
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        menu_keys::sync(self, window, cx);
        let theme = Theme::get(cx).clone();
        let p = crate::controls::palette(cx);
        let menu = self.menu.clone();
        let blocker = message_box::owner_blocker(window.window_handle(), cx);
        let room = own_frame::content_size(window);
        let (shelf_width, inspector_width, timeline_height) = self.panels.fitted(f32::from(room.width), f32::from(room.height));
        let title_bar = self.title_bar(window, cx);
        let rail = self.tool_rail(cx);
        let shelf = self.render_shelf(shelf_width, &p, cx);
        let stage = self.render_stage(&p, cx);
        let inspector = self.render_inspector(inspector_width, &p, window, cx);
        let timeline = self.render_timeline(timeline_height, &p, cx);
        let export = self.render_export(&p, window, cx);
        let gutters = [(Panel::Shelf, shelf_width), (Panel::Inspector, inspector_width), (Panel::Timeline, timeline_height)].map(|(panel, size)| self.gutter(panel, size, cx));
        let [beside_shelf, beside_inspector, over_timeline] = gutters;
        let menu_layer = self.menu_layer(cx);
        let pressed = cx.entity().downgrade();

        let editor = div()
            .id("video-editor")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::key))
            .capture_key_down(cx.listener(Self::key_first))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .map(|d| frame::root(d, &theme))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, window, cx| {
                            if phase == gpui::DispatchPhase::Capture {
                                let _ = pressed.update(cx, |this, cx| this.menu_press(e.position, window, cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, w, cx| {
                if !this.is_covered(w, cx) {
                    this.open_files(paths.paths().to_vec(), w, cx);
                }
            }))
            // The keys go to the editor again after a press on a button.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| {
                if this.export.is_none() && this.menu.is_none() && this.main_menu.open.is_none() && this.open_combo.is_none() && this.picker.is_none() {
                    window.focus(&this.focus.clone(), cx);
                }
            }))
            .child(title_bar)
            .child(div().flex_1().min_h_0().mt(px(2.0)).flex().child(shelf).child(beside_shelf).child(rail).child(stage).child(beside_inspector).child(inspector))
            .child(over_timeline)
            .child(timeline)
            .child(self.status_bar())
            .children(menu_layer)
            .children(export)
            .when_some(menu, |d, (position, menu)| {
                let view = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                }))
                .child(sharex_ui::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
            })
            .children(blocker);
        // The frame the window draws itself on Linux.
        let resizable = !message_box::blocks(window.window_handle(), cx);
        own_frame::frame(window, resizable, editor)
    }
}

impl PlaysVideo for VideoEditorWindow {
    fn project(&self) -> &Arc<Project> {
        self.history.project()
    }

    fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    fn viewer_mut(&mut self) -> &mut Viewer {
        &mut self.viewer
    }

    fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    fn before_moving(&mut self, cx: &mut Context<Self>) {
        self.end_hover(cx);
    }
}

impl VideoWindow for VideoEditorWindow {
    type Grab = Grab;
    const HEADER: f32 = layout::HEADER_WIDTH;

    fn timeline(&self) -> &Timeline<Grab> {
        &self.timeline
    }

    fn timeline_mut(&mut self) -> &mut Timeline<Grab> {
        &mut self.timeline
    }

    fn previews(&self) -> &MediaPreviews {
        &self.previews
    }

    fn previews_mut(&mut self) -> &mut MediaPreviews {
        &mut self.previews
    }

    fn is_free(&self) -> bool {
        self.menu.is_none() && self.export.is_none()
    }

    fn catch(&self, time: Time) -> Option<Time> {
        layout::snap(self.project(), &self.timeline.view, Time::ZERO, &[], &[time]).map(|(_, to)| to)
    }

    fn press(&mut self, e: &MouseDownEvent, x: f32, y: f32) -> Option<Drag<Grab>> {
        self.press_tracks(e, x, y)
    }

    fn drag(&mut self, grab: Grab, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.drag_tracks(grab, at, cx);
    }

    fn release(&mut self, grab: Option<Grab>, cx: &mut Context<Self>) {
        self.release_tracks(grab, cx);
    }

    fn is_edge(&self, x: f32, y: f32) -> bool {
        matches!(layout::hit(self.project(), &self.timeline.view, x, y), Hit::Clip { edge: Some(_), .. })
    }

    fn drags_edge(&self, grab: Grab) -> bool {
        matches!(grab, Grab::Edge { .. })
    }

    fn paint_tracks(&self, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        self.paint_clips(tracks, p, window, cx);
    }

    fn context_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.clip_menu(e, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::View;
    use gpui::{point, Modifiers, VisualTestContext};
    use sharex_video_editor::model::MediaKind;
    use sharex_video_editor::previews::Preview;

    #[test]
    fn a_file_for_the_shelf_only_leaves_the_canvas() {
        let mut p = Project::default();
        (p.canvas.width, p.canvas.height) = (1080, 1920);
        let media = Media { id: Id(0), path: "a.mp4".into(), kind: MediaKind::Video, width: 1280, height: 720, duration: seconds(4.0), rate: None, has_audio: true, pointer: None };
        add_media(&mut p, media.clone(), false);
        assert_eq!((p.canvas.width, p.canvas.height), (1080, 1920));
        add_media(&mut p, media, true);
        assert_eq!((p.canvas.width, p.canvas.height), (1280, 720));
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn seconds(s: f64) -> Time {
        Time::from_seconds(s)
    }

    /// An editor with two 4 s clips, `a.mp4` and `b.mp4`, at 100 pixels a second. The files don't exist: the window
    /// works without their pictures.
    fn editor(cx: &mut gpui::TestAppContext) -> (Entity<VideoEditorWindow>, [Id; 2], &mut VisualTestContext) {
        // The player and the previews are threads of their own.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui::component::init(cx);
            Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        let (view, cx) = cx.add_window_view(|window, cx| VideoEditorWindow::new(VideoEditorServices::default(), window, cx));
        cx.simulate_resize(size(px(1300.0), px(860.0)));
        let ids = view.update(cx, |v, cx| {
            v.edit(cx, |p| {
                for name in ["a.mp4", "b.mp4"] {
                    let media = Media { id: Id(0), path: name.into(), kind: MediaKind::Video, width: 1280, height: 720, duration: seconds(4.0), rate: None, has_audio: true, pointer: None };
                    add_media(p, media, true);
                }
            });
            let clips = &v.project().tracks[0].clips;
            [clips[0].id, clips[1].id]
        });
        draw(cx);
        view.update(cx, |v, cx| {
            v.timeline.fit_next = false;
            v.timeline.view = View { zoom: 100.0, ..View::default() };
            cx.notify();
        });
        draw(cx);
        (view, ids, cx)
    }

    /// The point of the window at `time` on track `track`.
    fn at(view: &Entity<VideoEditorWindow>, track: usize, time: f64, cx: &mut VisualTestContext) -> Point<Pixels> {
        view.update(cx, |v, _| {
            let (top, height) = layout::rows(v.project())[track];
            v.timeline.bounds.get().origin + point(px(v.timeline.view.x(seconds(time))), px(top + height / 2.0))
        })
    }

    fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        draw(cx);
        for i in 1..=4 {
            let part = i as f32 / 4.0;
            cx.simulate_mouse_move(point(from.x + (to.x - from.x) * part, from.y + (to.y - from.y) * part), Some(MouseButton::Left), Modifiers::none());
            draw(cx);
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        draw(cx);
    }

    fn spans(view: &Entity<VideoEditorWindow>, cx: &mut VisualTestContext) -> Vec<Vec<(f64, f64)>> {
        let round = |t: Time| (t.seconds() * 100.0).round() / 100.0;
        view.update(cx, |v, _| v.project().tracks.iter().map(|t| t.clips.iter().map(|c| (round(c.start), round(c.length))).collect()).collect())
    }

    #[gpui::test]
    fn the_keys_cut_and_undo(cx: &mut gpui::TestAppContext) {
        let (view, [a, _], cx) = editor(cx);
        let ruler = at(&view, 0, 1.0, cx) - point(px(0.0), px(50.0));
        cx.simulate_click(ruler, Modifiers::none());
        assert_eq!(view.update(cx, |v, _| v.viewer.player.position()), seconds(1.0), "a press on the ruler moves the playhead");
        cx.simulate_keystrokes("s");
        assert_eq!(spans(&view, cx), [[(0.0, 1.0), (1.0, 3.0), (4.0, 4.0)]]);
        let first = at(&view, 0, 0.5, cx);
        cx.simulate_click(first, Modifiers::none());
        assert_eq!(view.update(cx, |v, _| (v.selection.clone(), v.viewer.player.position())), (vec![a], seconds(0.5)), "a click on a clip selects it and moves the playhead there");
        cx.simulate_keystrokes("delete");
        assert_eq!(spans(&view, cx), [[(0.0, 3.0), (3.0, 4.0)]]);
        cx.simulate_keystrokes("secondary-z secondary-z");
        assert_eq!(spans(&view, cx), [[(0.0, 4.0), (4.0, 4.0)]]);
        cx.simulate_keystrokes("secondary-y");
        assert_eq!(spans(&view, cx)[0].len(), 3);
        cx.simulate_keystrokes("right right shift-right");
        let position = view.update(cx, |v, _| v.viewer.player.position());
        assert!((position.seconds() - (1.5 + 2.0 / 30.0)).abs() < 1e-6, "{position:?}");
    }

    #[gpui::test]
    fn a_split_leaves_a_selected_clip_that_only_begins_there(cx: &mut gpui::TestAppContext) {
        let (view, [_, b], cx) = editor(cx);
        view.update(cx, |v, cx| {
            v.edit(cx, |p| p.add_content(sharex_video_editor::model::Content::Text(Default::default()), seconds(3.0)));
            v.selection = vec![b];
            v.seek(seconds(4.0), cx);
            assert!(v.can_split());
            v.split(cx);
        });
        assert_eq!(spans(&view, cx), [vec![(3.0, 1.0), (4.0, 2.0)], vec![(0.0, 4.0), (4.0, 4.0)]], "the text is cut");
        assert_eq!(view.update(cx, |v, _| v.selection.clone()), [b]);
    }

    #[gpui::test]
    fn the_import_dialog_starts_where_it_was_last_used(cx: &mut gpui::TestAppContext) {
        use std::cell::RefCell;
        let (view, _, cx) = editor(cx);
        let kept: Rc<RefCell<Option<PathBuf>>> = Rc::default();
        let (read, write) = (kept.clone(), kept.clone());
        let used = std::env::temp_dir();
        view.update(cx, |v, cx| {
            v.services.default_folder = Some("screenshots".into());
            v.services.import_folder = Some(Rc::new(move |_| read.borrow().clone()));
            v.services.save_import_folder = Some(Rc::new(move |folder, _| *write.borrow_mut() = Some(folder)));
            assert_eq!(v.import_folder(cx), Some("screenshots".into()));
            v.remember_import_folder(&[used.join("a.mp4"), used.join("b.mp4")], cx);
            assert_eq!(v.import_folder(cx).as_deref(), Some(used.as_path()));
        });
        // A folder that is gone.
        *kept.borrow_mut() = Some(used.join("sharex-no-such-folder"));
        view.update(cx, |v, cx| assert_eq!(v.import_folder(cx), Some("screenshots".into())));
    }

    #[gpui::test]
    fn the_menus_open_by_mouse_and_keys(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let open = |cx: &mut VisualTestContext| {
            draw(cx);
            view.update(cx, |v, _| v.main_menu.open.as_ref().map(|(n, _)| *n))
        };
        cx.simulate_keystrokes("alt-e");
        assert_eq!(open(cx), Some(1));
        cx.simulate_keystrokes("escape");
        assert_eq!(open(cx), None);
        // Where the menus are: further right on macOS, after the window's buttons.
        let header = |n: usize, cx: &mut VisualTestContext| view.update(cx, |v, _| v.main_menu.headers.borrow()[n].center());
        let (file, edit) = (header(0, cx), header(1, cx));
        // The first menu; its neighbour as the pointer goes there; and a press elsewhere.
        cx.simulate_click(file, Modifiers::none());
        assert_eq!(open(cx), Some(0));
        cx.simulate_mouse_move(edit, None, Modifiers::none());
        assert_eq!(open(cx), Some(1));
        // The shortcuts still work, on the project.
        cx.simulate_keystrokes("secondary-z");
        assert!(view.update(cx, |v, _| v.project().is_empty()));
        cx.simulate_click(point(px(700.0), px(300.0)), Modifiers::none());
        assert_eq!(open(cx), None);
        cx.simulate_keystrokes("secondary-y");
        assert_eq!(spans(&view, cx)[0].len(), 2, "the editor has the keys again");
    }

    #[gpui::test]
    fn a_list_opens_and_closes(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        // The canvas's size, on the right of the first line of the project's properties.
        let list = point(px(1300.0 - 70.0), px(102.0));
        cx.simulate_click(list, Modifiers::none());
        draw(cx);
        assert_eq!(view.update(cx, |v, _| v.open_combo), Some("ve-canvas-size"));
        cx.simulate_click(point(px(600.0), px(200.0)), Modifiers::none());
        draw(cx);
        assert_eq!(view.update(cx, |v, _| v.open_combo), None);
        // The item over the project's own size, which is the last, by the keys.
        cx.simulate_click(list, Modifiers::none());
        draw(cx);
        let before = view.update(cx, |v, _| v.project().canvas.clone());
        cx.simulate_keystrokes("up enter");
        draw(cx);
        assert_ne!(view.update(cx, |v, _| v.project().canvas.clone()), before);
        assert_eq!(view.update(cx, |v, _| v.open_combo), None);
    }

    #[gpui::test]
    fn a_picker_closes_with_the_properties_it_is_in(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let [first, second] = view.update(cx, |v, cx| {
            v.edit(cx, |p| [0.0, 4.0].map(|t| p.add_content(sharex_video_editor::model::Content::Shape(Default::default()), seconds(t))))
        });
        view.update(cx, |v, cx| {
            v.selection = vec![first];
            cx.notify();
        });
        draw(cx);
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let picker = cx.new(|cx| ColorPicker::new(sharex_theme::Rgba8::rgb(0xFFFFFF), window, cx));
                let _subscription = cx.subscribe(&picker, |_, _, _, _| {});
                v.picker = Some(OpenPicker { id: "ve-fill-color", picker, _subscription });
                v.open_combo = Some("ve-shape");
            })
        });
        draw(cx);
        assert!(view.update(cx, |v, _| v.picker.is_some() && v.open_combo.is_some()));
        view.update(cx, |v, cx| {
            v.selection = vec![second];
            cx.notify();
        });
        draw(cx);
        assert!(view.update(cx, |v, _| v.picker.is_none() && v.open_combo.is_none()));
    }

    #[gpui::test]
    fn the_tracks_scroll_up_and_down(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let place = view.update(cx, |v, _| v.timeline.bounds.get());
        let (over, heads, bar) = (place.center(), point(place.left() - px(60.0), place.center().y), point(place.right() - px(3.0), place.center().y));
        let wheel = |at: Point<Pixels>, modifiers: Modifiers, cx: &mut VisualTestContext| {
            let delta = gpui::ScrollDelta::Pixels(point(px(0.0), px(-60.0)));
            cx.simulate_event(gpui::ScrollEvent { position: at, delta, modifiers, ..Default::default() });
            draw(cx);
            view.update(cx, |v, _| (v.timeline.view.scroll > 0.0, v.timeline.view.scroll_y))
        };
        assert_eq!(wheel(heads, Modifiers::none(), cx), (false, 0.0), "one track fits");
        view.update(cx, |v, cx| {
            v.edit(cx, |p| for _ in 0..8 { p.add_track(sharex_video_editor::model::TrackKind::Visual); });
        });
        draw(cx);
        assert_eq!(wheel(heads, Modifiers::none(), cx), (false, 30.0));
        assert_eq!(wheel(bar, Modifiers::none(), cx), (false, 60.0));
        assert_eq!(wheel(over, Modifiers::shift(), cx), (false, 90.0));
        // A notch of a mouse's wheel, which scroll bars take for their viewers.
        cx.simulate_event(gpui::ScrollEvent { position: over, delta: gpui::ScrollDelta::Lines(point(-3.0, 0.0)), modifiers: Modifiers::shift(), ..Default::default() });
        draw(cx);
        let (along, down) = view.update(cx, |v, _| (v.timeline.view.scroll, v.timeline.view.scroll_y));
        assert!(along == 0.0 && down > 90.0, "{along} {down}");
        assert_eq!(wheel(over, Modifiers::none(), cx), (true, down), "over the clips it goes along the timeline");
        // The thumb, from the top, as far down as it goes.
        for always in [false, true] {
            cx.update(|_, cx| cx.global_mut::<Theme>().always_expand_scroll_bars = always);
            view.update(cx, |v, cx| {
                v.timeline.view.scroll_y = 0.0;
                v.selection.clear();
                cx.notify();
            });
            draw(cx);
            draw(cx);
            let before = view.update(cx, |v, _| v.viewer.player.position());
            let thumb = point(place.right() - px(3.0), place.top() + px(22.0));
            drag(cx, thumb, thumb + point(px(0.0), px(400.0)));
            let (top, end, after) = view.update(cx, |v, _| (v.timeline.view.scroll_y, layout::content_height(v.project()) - f32::from(place.size.height), v.viewer.player.position()));
            assert!((top - end).abs() < 0.5, "always {always}: {top} {end}");
            assert_eq!(before, after, "nothing under the bar was pressed");
        }
    }

    #[gpui::test]
    fn the_properties_scroll_by_their_bar(cx: &mut gpui::TestAppContext) {
        let (view, [a, _], cx) = editor(cx);
        view.update(cx, |v, cx| {
            v.selection = vec![a];
            cx.notify();
        });
        draw(cx);
        draw(cx);
        let scroll = view.update(cx, |v, _| v.inspector_scroll.clone());
        let place = scroll.bounds();
        assert!(scroll.max_offset().y > px(100.0), "a clip has more properties than fit: {:?}", scroll.max_offset());
        // The thumb is at the top, under the bar's arrow, and thin until the pointer has been on it a while.
        let thumb = point(place.right() - px(3.0), place.top() + px(30.0));
        drag(cx, thumb, thumb + point(px(0.0), px(80.0)));
        assert!(scroll.offset().y < px(-60.0), "{:?}", scroll.offset());
        assert_eq!(view.update(cx, |v, _| v.selection.clone()), [a], "nothing under the bar was pressed");
        // The options end before the widest the bar gets, also when it always is that wide.
        for always in [false, true] {
            cx.update(|_, cx| cx.global_mut::<Theme>().always_expand_scroll_bars = always);
            view.update(cx, |_, cx| cx.notify());
            draw(cx);
            draw(cx);
            let (value, place) = (cx.debug_bounds("ve-value").expect("a slider's value"), scroll.bounds());
            assert!(value.right() <= place.right() - px(sharex_ui::scroll_bar::SIZE + 2.0), "always {always}: {value:?} {place:?}");
        }
    }

    #[gpui::test]
    fn the_gutters_size_the_panels_and_groups_fold(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let stage = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.stage.area.get());
        let before = stage(cx);
        // Between the shelf and the stage.
        let gutter = point(px(232.0 + 2.0), px(200.0));
        drag(cx, gutter, gutter - point(px(60.0), px(0.0)));
        assert!(stage(cx).left() < before.left() && stage(cx).size.width > before.size.width);
        let header = point(px(1100.0), px(75.0));
        cx.simulate_click(header, Modifiers::none());
        assert!(view.update(cx, |v, _| v.folded.contains("ve-sec-project")));
        draw(cx);
        cx.simulate_click(header, Modifiers::none());
        assert!(view.update(cx, |v, _| v.folded.is_empty()));
    }

    #[gpui::test]
    fn the_stage_shows_what_is_under_the_pointer(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        view.update(cx, |v, cx| v.seek(seconds(1.0), cx));
        let state = |cx: &mut VisualTestContext| view.update(cx, |v, _| (v.hover_time(), v.peeked(), v.viewer.player.position()));
        let hover = |place: Point<Pixels>, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(place, None, Modifiers::none());
            draw(cx);
        };
        let place = at(&view, 0, 2.5, cx);
        hover(place, cx);
        assert_eq!(state(cx), (Some(seconds(2.5)), Some(seconds(2.5)), seconds(1.0)), "the playhead stays");
        // On the ruler too, and next to a cut it is where a click would go.
        let ruler = at(&view, 0, 3.97, cx) - point(px(0.0), px(50.0));
        hover(ruler, cx);
        assert_eq!(state(cx).1, Some(seconds(4.0)));
        // Past the end there is nothing.
        let place = at(&view, 0, 9.0, cx);
        hover(place, cx);
        assert_eq!(state(cx).0, None);
        // A key is for the playhead, whose picture shows until the pointer moves again.
        let place = at(&view, 0, 2.5, cx);
        hover(place, cx);
        cx.simulate_keystrokes("right");
        draw(cx);
        hover(place, cx);
        assert_eq!(state(cx).1, None, "a pointer that rests doesn't count");
        hover(place + point(px(10.0), px(0.0)), cx);
        assert_eq!(state(cx).1, Some(seconds(2.6)));
        // A click takes the playhead there.
        cx.simulate_click(place + point(px(10.0), px(0.0)), Modifiers::none());
        assert_eq!(state(cx), (None, None, seconds(2.6)));
        // Elsewhere in the window, and out of it.
        hover(place, cx);
        assert!(state(cx).1.is_some());
        hover(point(px(400.0), px(200.0)), cx);
        assert_eq!(state(cx).0, None);
        hover(place, cx);
        view.update(cx, |v, cx| {
            v.track_leaving(false, cx);
            assert!(v.peeked().is_some());
            v.track_leaving(true, cx);
            assert_eq!(v.hover_time(), None);
        });
    }

    #[gpui::test]
    fn a_click_on_a_clip_moves_the_playhead(cx: &mut gpui::TestAppContext) {
        let (view, [a, b], cx) = editor(cx);
        let state = |cx: &mut VisualTestContext| view.update(cx, |v, _| (v.viewer.player.position(), v.selection.clone()));
        let click = |time: f64, keys: Modifiers, cx: &mut VisualTestContext| {
            let place = at(&view, 0, time, cx);
            cx.simulate_click(place, keys);
        };
        click(5.5, Modifiers::none(), cx);
        assert_eq!(state(cx), (seconds(5.5), vec![b]));
        // Adding to the selection leaves the playhead alone, and so do a drag and a trim.
        click(1.0, Modifiers { shift: true, ..Modifiers::none() }, cx);
        assert_eq!(state(cx), (seconds(5.5), vec![b, a]));
        let from = at(&view, 0, 1.0, cx);
        drag(cx, from, from + point(px(300.0), px(0.0)));
        assert_eq!(state(cx).0, seconds(5.5));
        cx.simulate_keystrokes("secondary-z");
        let from = at(&view, 0, 3.97, cx);
        drag(cx, from, from - point(px(97.0), px(0.0)));
        assert_eq!((state(cx).0, spans(&view, cx)), (seconds(5.5), vec![vec![(0.0, 3.0), (3.0, 4.0)]]));
        cx.simulate_keystrokes("secondary-z");
        // Next to a cut it catches on the cut, and trims nothing.
        click(3.97, Modifiers::none(), cx);
        assert_eq!((state(cx).0, spans(&view, cx)), (seconds(4.0), vec![vec![(0.0, 4.0), (4.0, 4.0)]]));
        // On a locked track too.
        view.update(cx, |v, cx| v.edit(cx, |p| p.tracks[0].locked = true));
        click(2.0, Modifiers::none(), cx);
        assert_eq!(state(cx).0, seconds(2.0));
    }

    #[gpui::test]
    fn clips_are_trimmed_to_the_playhead(cx: &mut gpui::TestAppContext) {
        let (view, [_, b], cx) = editor(cx);
        let seek = |time: f64, cx: &mut VisualTestContext| view.update(cx, |v, cx| v.seek(seconds(time), cx));
        let position = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.viewer.player.position());
        // The first clip's first second goes, and the playhead stays on the same picture.
        seek(1.0, cx);
        cx.simulate_keystrokes("q");
        assert_eq!(spans(&view, cx), [[(0.0, 3.0), (3.0, 4.0)]]);
        assert_eq!(position(cx), Time::ZERO);
        seek(2.0, cx);
        cx.simulate_keystrokes("w");
        assert_eq!(spans(&view, cx), [[(0.0, 2.0), (2.0, 4.0)]]);
        // A selected clip that is not under the playhead stays as it is, with nothing to undo.
        view.update(cx, |v, _| v.selection = vec![b]);
        seek(1.0, cx);
        assert_eq!(view.update(cx, |v, _| (v.can_trim(), v.can_split())), (false, true));
        cx.simulate_keystrokes("q w");
        assert_eq!(spans(&view, cx), [[(0.0, 2.0), (2.0, 4.0)]]);
        cx.simulate_keystrokes("secondary-z secondary-z");
        assert_eq!(spans(&view, cx), [[(0.0, 4.0), (4.0, 4.0)]]);
    }

    #[gpui::test]
    fn clips_are_dragged_and_trimmed(cx: &mut gpui::TestAppContext) {
        let (view, [a, b], cx) = editor(cx);
        // The end of the first clip, a second to the left: the second follows.
        let from = at(&view, 0, 3.97, cx);
        drag(cx, from, from - point(px(97.0), px(0.0)));
        assert_eq!(spans(&view, cx), [[(0.0, 3.0), (3.0, 4.0)]]);
        // The second clip to the front.
        let from = at(&view, 0, 5.0, cx);
        drag(cx, from, from - point(px(280.0), px(0.0)));
        assert_eq!(view.update(cx, |v, _| v.project().tracks[0].clips.iter().map(|c| c.id).collect::<Vec<_>>()), [b, a]);
        // Above the tracks: a track of its own, next to the playhead it catches on.
        let from = at(&view, 0, 5.0, cx);
        drag(cx, from, from + point(px(-396.0), px(-32.0)));
        assert_eq!(spans(&view, cx), [vec![(0.0, 3.0)], vec![(0.0, 4.0)]]);
        // Each drag is one step.
        cx.simulate_keystrokes("secondary-z secondary-z secondary-z");
        assert_eq!(spans(&view, cx), [[(0.0, 4.0), (4.0, 4.0)]]);
        // A press that hardly moves only selects.
        let from = at(&view, 0, 5.0, cx);
        drag(cx, from, from + point(px(2.0), px(1.0)));
        assert_eq!(view.update(cx, |v, _| (v.selection.clone(), v.history.can_redo())), (vec![b], true));
    }

    #[gpui::test]
    fn what_a_drag_cuts_off_stays_until_it_ends(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        view.update(cx, |v, _| v.timeline.snapping = false);
        let whole = vec![vec![(0.0, 4.0), (4.0, 4.0)]];
        // The start of the second clip and the end of the first, both a second inwards.
        for (grab, by, after) in [(4.03, 100.0, vec![vec![(0.0, 4.0), (4.0, 2.97)]]), (3.97, -100.0, vec![vec![(0.0, 2.97), (2.97, 4.0)]])] {
            let (from, cut) = (at(&view, 0, grab, cx), at(&view, 0, 4.0, cx));
            let to = |part: f32| from + point(px(by * part), px(0.0));
            let hold = |place: Point<Pixels>, cx: &mut VisualTestContext| {
                cx.simulate_mouse_move(place, Some(MouseButton::Left), Modifiers::none());
                draw(cx);
            };
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            hold(to(1.0), cx);
            assert_eq!(spans(&view, cx), whole);
            cx.simulate_mouse_up(to(1.0), MouseButton::Left, Modifiers::none());
            assert_eq!(spans(&view, cx), after);
            // It is one step, and none when the end came back.
            cx.simulate_keystrokes("secondary-z");
            assert_eq!(spans(&view, cx), whole);
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            hold(to(1.0), cx);
            hold(cut, cx);
            cx.simulate_mouse_up(cut, MouseButton::Left, Modifiers::none());
            assert_eq!((spans(&view, cx), view.update(cx, |v, _| v.history.can_redo())), (whole.clone(), true));
        }
    }

    #[gpui::test]
    fn thumbnails_go_with_their_file(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let picture = |index| {
            let image = sharex_video_editor::compositor::Image { width: 1, height: 1, bgra: vec![0, 0, 0, 255] };
            Preview::Picture { path: "a.mp4".into(), step: seconds(1.0), index, image }
        };
        view.update(cx, |v, cx| {
            v.previews.take(vec![picture(0), picture(3), picture(3), Preview::Levels { path: "a.mp4".into(), levels: Arc::new(vec![1]) }], cx);
            assert_eq!((v.previews.strips.len(), v.previews.levels.len(), v.previews.strips[Path::new("a.mp4")].pictures.len()), (1, 1, 4));
            let id = v.project().media[0].id;
            v.edit(cx, |p| p.remove_media(id));
            assert!(v.previews.strips.is_empty() && v.previews.levels.is_empty());
            // One that was still being made.
            v.previews.take(vec![picture(1)], cx);
            assert!(v.previews.strips.is_empty());
            v.undo(cx);
            v.previews.take(vec![picture(1)], cx);
            assert_eq!(v.previews.strips.len(), 1, "it is asked for again");
        });
    }

    #[test]
    fn the_first_picture_shapes_the_canvas_also_after_a_sound() {
        let media = |name: &str, kind| Media { id: Id(0), path: name.into(), kind, width: 640, height: 360, duration: seconds(4.0), rate: None, has_audio: true, pointer: None };
        let mut p = Project::default();
        add_media(&mut p, media("a.mp3", MediaKind::Audio), true);
        add_media(&mut p, media("b.mp3", MediaKind::Audio), true);
        let sound = &p.tracks[1];
        assert_eq!((sound.kind, sound.end(), p.canvas.width), (TrackKind::Sound, seconds(8.0), 1920));
        p.add_content(sharex_video_editor::model::Content::Text(Default::default()), Time::ZERO);
        add_media(&mut p, media("a.mp4", MediaKind::Video), true);
        add_media(&mut p, Media { width: 100, ..media("b.mp4", MediaKind::Video) }, true);
        assert_eq!((p.canvas.width, p.canvas.height), (640, 360));
    }

    #[gpui::test]
    fn an_import_stays_with_the_project_it_was_for(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let file = sharex_test_support::temp_path("import.png");
        image::RgbaImage::new(4, 4).save(&file).unwrap();
        let import = |replace: bool, cx: &mut VisualTestContext| {
            view.update_in(cx, |v, window, cx| {
                v.import(vec![file.clone()], true, window, cx);
                if replace {
                    v.replace_project(Project::default(), None, cx);
                }
            });
            let start = std::time::Instant::now();
            while view.update(cx, |v, _| v.is_importing()) {
                assert!(start.elapsed().as_secs() < 20);
                std::thread::sleep(std::time::Duration::from_millis(5));
                cx.run_until_parked();
            }
            view.update(cx, |v, _| v.project().media.len())
        };
        assert_eq!(import(false, cx), 3);
        assert_eq!(import(true, cx), 0, "another project was opened meanwhile");
        assert_eq!(import(false, cx), 1);
    }

    #[gpui::test]
    fn a_mute_keeps_the_volume(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        view.update(cx, |v, _| {
            v.viewer.set_volume(0.3, false);
            v.viewer.toggle_mute();
            assert_eq!(v.viewer.volume(), 0.0);
            v.viewer.toggle_mute();
            assert_eq!(v.viewer.volume(), 0.3);
            // Turned down to nothing, there is no other to go back to.
            v.viewer.set_volume(0.0, false);
            v.viewer.toggle_mute();
            assert_eq!(v.viewer.volume(), 1.0);
        });
    }

    #[gpui::test]
    fn the_speed_goes_back_and_forth(cx: &mut gpui::TestAppContext) {
        let (view, [a, _], cx) = editor(cx);
        let to = |speed: f64, cx: &mut VisualTestContext| view.update(cx, |v, cx| v.speed_to(a, speed, cx));
        for speed in [1.1, 2.9, 7.3, 8.0, 5.7] {
            to(speed, cx);
        }
        assert_eq!(spans(&view, cx)[0][0], (0.0, 0.7));
        to(1.0, cx);
        assert_eq!(spans(&view, cx), [[(0.0, 4.0), (4.0, 4.0)]]);
        // It is one step.
        to(2.0, cx);
        view.update(cx, |v, cx| v.finish_edit(cx));
        cx.simulate_keystrokes("secondary-z");
        assert_eq!(spans(&view, cx), [[(0.0, 4.0), (4.0, 4.0)]]);
    }

    #[gpui::test]
    fn the_stage_moves_and_scales_the_selected_clip(cx: &mut gpui::TestAppContext) {
        let (view, [a, _], cx) = editor(cx);
        let area = view.update(cx, |v, _| v.stage.area.get());
        assert!(area.size.width > px(400.0));
        let place = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.project().clip(a).unwrap().placement);
        // A click with a hand that isn't quite still only selects.
        drag(cx, area.center() + point(px(60.0), px(60.0)), area.center() + point(px(62.0), px(61.0)));
        assert_eq!((place(cx), view.update(cx, |v, _| v.selection.clone())), (Default::default(), vec![a]));
        drag(cx, area.center(), area.center() + point(area.size.width * 0.25, px(3.0)));
        let p = place(cx);
        assert!((p.x - 0.25).abs() < 0.01 && p.y == 0.0, "{p:?}: near the middle it catches");
        // A corner, held just inside the stage, halfway to the clip's middle.
        let middle = area.center() + point(area.size.width * 0.25, px(0.0));
        let corner = middle + point(-area.size.width * 0.5 + px(3.0), area.size.height * 0.5 - px(3.0));
        drag(cx, corner, point(middle.x - area.size.width * 0.25, middle.y + area.size.height * 0.25));
        assert!((place(cx).scale - 0.5).abs() < 0.02, "{:?}", place(cx));
        // The handle above the clip, a quarter round.
        let arm = area.size.height * 0.25 + px(26.0);
        drag(cx, middle - point(px(0.0), arm), middle + point(arm, px(0.0)));
        assert_eq!(place(cx).rotation, 90.0);
        cx.simulate_keystrokes("secondary-z secondary-z secondary-z");
        assert_eq!(place(cx), Default::default());
    }

    #[gpui::test]
    fn the_export_opens_over_the_editor(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        cx.simulate_keystrokes("secondary-e");
        draw(cx);
        assert!(view.update(cx, |v, _| v.export.is_some()));
        // The editor's keys do nothing under it.
        cx.simulate_keystrokes("secondary-z s");
        assert_eq!(spans(&view, cx)[0].len(), 2);
        cx.simulate_keystrokes("escape");
        assert!(view.update(cx, |v, _| v.export.is_none()));
        // What was chosen for a larger canvas doesn't stay for a smaller one.
        view.update(cx, |v, cx| {
            let rate = sharex_video_editor::time::FrameRate::new(25, 1);
            (v.export_settings.height, v.export_settings.rate) = (Some(480), rate);
            v.open_export(cx);
            assert_eq!((v.export_settings.height, v.export_settings.rate), (Some(480), rate));
            v.close_export(cx);
            v.edit(cx, |p| (p.canvas.width, p.canvas.height, p.canvas.rate) = (640, 360, rate.unwrap()));
            v.open_export(cx);
            assert_eq!((v.export_settings.height, v.export_settings.rate), (None, None));
        });
    }

    #[gpui::test]
    fn text_is_added_written_and_undone(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let add = |n: usize, cx: &mut VisualTestContext| {
            view.update(cx, |v, cx| {
                let (content, ..) = crate::properties::addable().swap_remove(n);
                let id = v.edit(cx, |p| p.add_content(content, seconds(1.0)));
                v.selection = vec![id];
                v.seek(seconds(2.0), cx);
                id
            })
        };
        let id = add(0, cx);
        draw(cx);
        let state = view.update(cx, |v, _| v.text_box.as_ref().unwrap().state.clone());
        cx.update(|window, cx| window.focus(&gpui::Focusable::focus_handle(&state, cx), cx));
        draw(cx);
        // The editor's keys are letters here.
        cx.simulate_keystrokes("end");
        cx.simulate_input("s n");
        let text = |cx: &mut VisualTestContext| {
            view.update(cx, |v, _| match &v.project().clip(id).unwrap().content {
                sharex_video_editor::model::Content::Text(t) => t.text.clone(),
                _ => panic!("not text"),
            })
        };
        let first = tr(v::TextPlaceholder);
        assert_eq!(text(cx), format!("{first}s n"));
        assert_eq!(spans(&view, cx)[1].len(), 2, "nothing was split");
        view.update(cx, |v, cx| v.undo(cx));
        draw(cx);
        assert_eq!(text(cx), first);
        assert_eq!(state.read_with(cx, |s, _| s.value().to_string()), first, "the box follows");

        // An arrow is dragged by its tip: longer, and turned.
        let arrow = add(2, cx);
        draw(cx);
        let area = view.update(cx, |v, _| v.stage.area.get());
        let half = area.size.height * 0.35 * 0.5;
        // It is longer than its width, for its head: by four times its line. The handle is right on its tip.
        let tip = area.center() + point(half + area.size.height * 0.024, px(0.0));
        let held = view.update(cx, |v, _| v.staged_ends().unwrap());
        assert!((held.1 - f64::from(area.size.width / 2.0 + half + area.size.height * 0.024)).abs() < 0.5, "{held:?}");
        drag(cx, tip, area.center() + point(px(0.0), area.size.height * 0.4));
        let placement = view.update(cx, |v, _| v.project().clip(arrow).unwrap().placement);
        assert!((placement.rotation - 60.0).abs() < 8.0 && placement.y > 0.15 && placement.x < -0.02, "{placement:?}");
    }

    #[gpui::test]
    fn a_zoom_is_set_by_its_frame(cx: &mut gpui::TestAppContext) {
        let (view, _, cx) = editor(cx);
        let id = view.update(cx, |v, cx| {
            let id = v.edit(cx, |p| p.add_content(sharex_video_editor::model::Content::Zoom(sharex_video_editor::model::Zoom { amount: 2.0, ..Default::default() }), Time::ZERO));
            v.selection = vec![id];
            v.seek(seconds(1.0), cx);
            id
        });
        draw(cx);
        let area = view.update(cx, |v, _| v.stage.area.get());
        let zoom = |cx: &mut VisualTestContext| match view.update(cx, |v, _| v.project().clip(id).unwrap().content.clone()) {
            sharex_video_editor::model::Content::Zoom(z) => z,
            _ => panic!("not a zoom"),
        };
        drag(cx, area.center(), area.center() + point(area.size.width * 0.1, area.size.height * 0.9));
        assert!((zoom(cx).x - 0.6).abs() < 0.01 && zoom(cx).y == 0.75, "{:?}: it stays on the canvas", zoom(cx));
        // Its corner halfway in: twice as near.
        let middle = area.origin + point(area.size.width * 0.6, area.size.height * 0.75);
        drag(cx, middle - point(area.size.width * 0.25, area.size.height * 0.25), middle - point(area.size.width * 0.125, area.size.height * 0.125));
        assert!((zoom(cx).amount - 4.0).abs() < 0.2, "{:?}", zoom(cx));
        assert_eq!(view.update(cx, |v, _| v.bypassed()), Some(id));
    }

    #[gpui::test]
    fn a_click_beside_the_frame_of_a_zoom_finds_what_is_shown(cx: &mut gpui::TestAppContext) {
        use sharex_video_editor::model::{Content, Placement, Region, Zoom};
        let (view, _, cx) = editor(cx);
        let region = view.update(cx, |v, cx| {
            let ids = v.edit(cx, |p| {
                let region = p.add_content(Content::Region(Region { width: 0.2, height: 0.2, ..Default::default() }), Time::ZERO);
                p.clip_mut(region).unwrap().placement = Placement { x: -0.3, y: -0.3, ..Default::default() };
                [region, p.add_content(Content::Zoom(Zoom { amount: 4.0, ..Default::default() }), Time::ZERO)]
            });
            v.selection = vec![ids[1]];
            v.seek(seconds(1.5), cx);
            ids[0]
        });
        draw(cx);
        let area = view.update(cx, |v, _| v.stage.area.get());
        cx.simulate_click(area.origin + point(area.size.width * 0.2, area.size.height * 0.2), Modifiers::none());
        assert_eq!(view.update(cx, |v, _| v.selection.clone()), [region]);
    }

    #[gpui::test]
    fn a_recording_is_zoomed_in_where_it_was_clicked(cx: &mut gpui::TestAppContext) {
        use sharex_video_editor::model::{Content, TrackKind};
        let (view, [a, _], cx) = editor(cx);
        view.update(cx, |v, cx| {
            let track = sharex_video_editor::pointer::PointerTrack { drawn: false, moves: vec![(0, 0.2, 0.2), (3000, 0.8, 0.8)], clicks: vec![(2000, 0.6, 0.6)] };
            v.edit(cx, |p| p.media[0].pointer = Some(track.into()));
            v.selection = vec![a];
            cx.notify();
        });
        draw(cx);
        let sound = cx.debug_bounds("ve-click-sound").expect("the click sound can be turned on");
        cx.simulate_click(point(sound.left() + px(10.0), sound.center().y), Modifiers::none());
        draw(cx);
        assert!(view.update(cx, |v, _| v.project().clip(a).unwrap().pointer.click_sound));
        let button = cx.debug_bounds("ve-click-zooms").expect("the card of the mouse cursor is shown");
        cx.simulate_click(button.center(), Modifiers::none());
        draw(cx);
        let zooms = |view: &Entity<VideoEditorWindow>, cx: &mut VisualTestContext| {
            view.update(cx, |v, _| v.project().tracks.iter().filter(|t| t.kind == TrackKind::Visual).flat_map(|t| &t.clips).filter_map(|c| if let Content::Zoom(z) = c.content { Some((c.id, z)) } else { None }).collect::<Vec<_>>())
        };
        let made = zooms(&view, cx);
        assert_eq!(made.len(), 1);
        assert!(made[0].1.follow);
        // Again adds nothing, not even a step to undo.
        cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(zooms(&view, cx).len(), 1);
        cx.simulate_keystrokes("secondary-z");
        assert!(zooms(&view, cx).is_empty());
    }
}
