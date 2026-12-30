//! The window: its state, its commands and how its parts are put together.

use crate::deck::Meter;
use crate::layout;
use crate::recording::Recording;
use crate::timeline::Timeline;
use crate::AudioEditorServices;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder as _, px, size, App, AppContext, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, Global, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Point, Render, Styled, Subscription, Window, WindowHandle,
};
use sharex_audio_editor::edit::{Edge, Piece, Selection};
use sharex_audio_editor::export::ExportSettings;
use sharex_audio_editor::file;
use sharex_audio_editor::history::History;
use sharex_audio_editor::library::{probe, Library};
use sharex_audio_editor::model::{Clip, Id, Project, Source, Track};
use sharex_audio_editor::player::Player;
use sharex_audio_editor::recorder::SoundSources;
use sharex_audio_editor::time::{Time, TICKS};
use sharex_l10n::{audio_editor as a, tr};
use sharex_media_ui::documents::{describe_failure, Document, HasDocument};
use sharex_media_ui::exporting::{ExportDialog, Exports as _};
use sharex_media_ui::lists::{HasLists as _, Lists};
use sharex_media_ui::menu_bar::{HasMenuBar as _, MainMenu};
use sharex_media_ui::{controls, frame};
use sharex_photo_editor_ui::{chrome as pe, menu_keys};
use sharex_ui::{message_box, own_frame, Theme};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How long a fade is that nothing else says the length of, and silence that is inserted.
pub const USUAL_LENGTH: Time = Time(TICKS);

/// What was last copied, for every editor window.
#[derive(Default)]
struct Copied(Option<Piece>);

impl Global for Copied {}

/// A track being given a name.
pub struct Renaming {
    pub track: Id,
    pub state: Entity<InputState>,
    _subscription: Subscription,
}

pub struct AudioEditorWindow {
    pub(crate) services: AudioEditorServices,
    pub(crate) history: History<Project>,
    pub(crate) library: Arc<Library>,
    pub(crate) player: Player,
    pub(crate) document: Document,
    pub(crate) selection: Selection,
    /// The track that something new goes on.
    pub(crate) track: Option<Id>,
    pub(crate) timeline: Timeline,
    pub(crate) meter: Meter,
    /// How loud the preview is, also while it is muted.
    volume: f32,
    muted: bool,
    pub(crate) lists: Lists,
    pub(crate) main_menu: MainMenu,
    pub(crate) renaming: Option<Renaming>,
    /// The groups of properties that are folded.
    pub(crate) folded: HashSet<&'static str>,
    /// The effect whose settings are shown.
    pub(crate) open_effect: Option<Id>,
    pub(crate) curve: crate::effects_panel::Curve,
    pub(crate) inspector_scroll: gpui::ScrollHandle,
    pub(crate) export: Option<ExportDialog>,
    pub(crate) export_settings: ExportSettings,
    /// Whether only the selected range is exported, while there is one.
    pub(crate) export_selection: bool,
    pub(crate) recording: Option<Recording>,
    pub(crate) record_sources: SoundSources,
    pub(crate) play_along: bool,
    /// How many files are being read.
    importing: usize,
    /// Goes up with every project opened: what was read for the one before is not for this one.
    opened: u64,
    pub(crate) focus: FocusHandle,
    title: String,
}

/// Opens the editor. `files` are added to a new project, or opened when the first is a project.
pub fn show(services: AudioEditorServices, files: Vec<PathBuf>, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let options = frame::window_options(services.screen, tr(a::WindowTitle), size(px(1360.0), px(820.0)), size(px(980.0), px(560.0)), cx);
    let opening = cx.open_window(options, move |window, cx| {
        // The text boxes' own menus have the look of the others.
        sharex_ui::text_menu::set_flyout_look(window, cx, true, pe::text_box_flyout_look);
        let view = cx.new(|cx| AudioEditorWindow::new(services, Player::new, window, cx));
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| v.update(cx, |v, cx| v.may_close(window, cx)));
        view.update(cx, |v, cx| v.open_files(files, None, window, cx));
        view
    });
    cx.spawn(async move |_| opening.await.map(|h: WindowHandle<AudioEditorWindow>| h.into()).inspect_err(|e| log::error!("the Audio editor window could not be opened: {e:#}")))
}

/// Makes a player that calls its last argument from its own thread.
type MakePlayer = fn(Arc<Project>, Arc<Library>, Box<dyn Fn() + Send + Sync>) -> Player;

impl AudioEditorWindow {
    pub(crate) fn new(services: AudioEditorServices, player: MakePlayer, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = History::new(Project::default());
        // The decoder and the player work on threads of their own; this wakes the window.
        let (wake, woken) = async_channel::bounded::<()>(1);
        let waker = move || {
            let wake = wake.clone();
            move || {
                let _ = wake.try_send(());
            }
        };
        cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let library = Arc::new(Library::new(waker()));
        let player = player(history.present().clone(), library.clone(), Box::new(waker()));
        let focus = sharex_ui::focus::initial_focus(window, cx);
        cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus.clone(), cx)).detach();
        // The user may have put a missing file back meanwhile.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.library.retry() {
                this.player.forget_broken();
                cx.notify();
            }
        })
        .detach();
        Self {
            services,
            history,
            library,
            player,
            document: Document::default(),
            selection: Selection::None,
            track: None,
            timeline: Timeline::default(),
            meter: Meter::default(),
            volume: 1.0,
            muted: false,
            lists: Lists::default(),
            main_menu: MainMenu::new(Self::headers().len(), cx),
            renaming: None,
            folded: HashSet::new(),
            open_effect: None,
            curve: Default::default(),
            inspector_scroll: Default::default(),
            export: None,
            export_settings: ExportSettings::default(),
            export_selection: true,
            recording: None,
            record_sources: SoundSources { microphone: true, ..Default::default() },
            play_along: true,
            importing: 0,
            opened: 0,
            focus,
            title: String::new(),
        }
    }

    pub(crate) fn project(&self) -> &Arc<Project> {
        self.history.present()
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

    /// After the project changed: the player and the selection follow.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let project = self.project().clone();
        self.selection.retain(&project);
        self.track = self.track.filter(|&t| project.track(t).is_some()).or(project.tracks.first().map(|t| t.id));
        self.player.set_project(project);
        self.sync_range();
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

    // What is selected.

    pub(crate) fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.selection = selection;
        self.sync_range();
        cx.notify();
    }

    /// The player plays the selected range. Not while it is being dragged, as every change begins it again, or while
    /// something is recorded to what plays.
    pub(crate) fn sync_range(&mut self) {
        if !self.timeline.is_selecting() && self.recording.is_none() {
            self.player.set_range(self.selection.range());
        }
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        let clips: Vec<Id> = self.project().clips().map(|c| c.id).collect();
        self.select(if clips.is_empty() { Selection::None } else { Selection::Clips(clips) }, cx);
    }

    // Commands on what is selected.

    pub(crate) fn delete(&mut self, close: bool, cx: &mut Context<Self>) {
        let selection = std::mem::take(&mut self.selection);
        if selection.is_none() {
            return;
        }
        self.edit(cx, |p| p.delete(&selection, close));
        if let Some((from, _)) = selection.range() {
            self.seek(from, cx);
        }
    }

    /// Deletes as the Delete key does: a part of the time goes with its time, and a clip leaves its place empty. With
    /// Shift it is the other way round.
    pub(crate) fn delete_usual(&mut self, other: bool, cx: &mut Context<Self>) {
        self.delete(self.selection.range().is_some() != other, cx);
    }

    /// A range becomes silence, and clips are muted or heard again.
    pub(crate) fn silence(&mut self, cx: &mut Context<Self>) {
        match self.selection.clone() {
            Selection::Clips(clips) => {
                let muted = clips.iter().all(|&c| self.project().clip(c).is_some_and(|c| c.muted));
                self.edit(cx, |p| clips.iter().for_each(|&c| p.clip_mut(c).into_iter().for_each(|c| c.muted = !muted)));
            }
            range => self.edit(cx, |p| p.delete(&range, false)),
        }
    }

    /// Takes everything away but the selected range.
    pub(crate) fn keep(&mut self, cx: &mut Context<Self>) {
        let Selection::Range { from, to, tracks } = std::mem::take(&mut self.selection) else { return };
        self.edit(cx, |p| p.keep(from, to, &tracks));
        self.timeline.fit_next = true;
        self.seek(Time::ZERO, cx);
    }

    pub(crate) fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(piece) = self.project().copy(&self.selection) {
            cx.set_global(Copied(Some(piece)));
            cx.notify();
        }
    }

    pub(crate) fn cut(&mut self, cx: &mut Context<Self>) {
        self.copy(cx);
        self.delete_usual(false, cx);
    }

    pub(crate) fn can_paste(&self, cx: &App) -> bool {
        cx.try_global::<Copied>().is_some_and(|c| c.0.is_some())
    }

    /// Puts what was copied at the playhead, or in place of the selected range.
    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(piece) = cx.try_global::<Copied>().and_then(|c| c.0.clone()) else { return };
        let (replaced, at) = match &self.selection {
            Selection::Range { from, tracks, .. } => (self.selection.clone(), Some((tracks.first().copied(), *from))),
            _ => (Selection::None, None),
        };
        let (track, time) = at.unwrap_or((self.track, self.player.position()));
        let made = self.edit(cx, |p| {
            p.delete(&replaced, true);
            p.paste(&piece, track, time)
        });
        self.select(Selection::Clips(made), cx);
        self.seek(time, cx);
    }

    pub(crate) fn duplicate(&mut self, cx: &mut Context<Self>) {
        let made = match self.selection.clone() {
            Selection::None => return,
            Selection::Clips(clips) => self.edit(cx, |p| p.duplicate(&clips)),
            Selection::Range { to, tracks, .. } => {
                let Some(piece) = self.project().copy(&self.selection) else { return };
                self.edit(cx, |p| p.paste(&piece, tracks.first().copied(), to))
            }
        };
        self.select(Selection::Clips(made), cx);
    }

    /// Whether there is something to split: a range, or a clip under the playhead.
    pub(crate) fn can_split(&self) -> bool {
        self.selection.range().is_some() || !self.project().clips_across(self.player.position(), self.selection.clips()).is_empty()
    }

    /// Cuts a selected range out as clips of its own, and otherwise the clips at the playhead.
    pub(crate) fn split(&mut self, cx: &mut Context<Self>) {
        if self.selection.range().is_some() {
            let range = self.selection.clone();
            let made = self.edit(cx, |p| p.take_clips(&range));
            return self.select(if made.is_empty() { Selection::None } else { Selection::Clips(made) }, cx);
        }
        let (time, only) = (self.player.position(), self.selection.clips().to_vec());
        let only = if self.project().clips_across(time, &only).is_empty() { Vec::new() } else { only };
        let made = self.edit(cx, |p| p.split(time, &only));
        if !only.is_empty() {
            self.select(Selection::Clips(made), cx);
        }
    }

    pub(crate) fn can_trim(&self) -> bool {
        self.selection.range().is_none() && !self.project().clips_across(self.player.position(), self.selection.clips()).is_empty()
    }

    /// Cuts off what is before or after the playhead of the selected clips, or of all under it.
    pub(crate) fn trim_to_playhead(&mut self, edge: Edge, cx: &mut Context<Self>) {
        if self.can_trim() {
            let (time, only) = (self.player.position(), self.selection.clips().to_vec());
            self.edit(cx, |p| p.trim_to(time, edge, &only));
        }
    }

    pub(crate) fn fade(&mut self, edge: Edge, cx: &mut Context<Self>) {
        let selection = self.selection.clone();
        self.edit(cx, |p| p.fade(&selection, edge, USUAL_LENGTH));
    }

    pub(crate) fn can_join(&self) -> bool {
        !self.project().joinable(self.selection.clips()).is_empty()
    }

    pub(crate) fn join(&mut self, cx: &mut Context<Self>) {
        let clips = self.selection.clips().to_vec();
        self.edit(cx, |p| p.join(&clips));
    }

    /// Makes room on every track, or on those of the selected range and as long as that.
    pub(crate) fn insert_silence(&mut self, cx: &mut Context<Self>) {
        let (time, length, tracks) = match &self.selection {
            Selection::Range { from, to, tracks } => (*from, *to - *from, tracks.clone()),
            _ => (self.player.position(), USUAL_LENGTH, self.project().tracks.iter().map(|t| t.id).collect()),
        };
        self.edit(cx, |p| p.insert_silence(time, length, &tracks));
    }

    /// Takes the pauses out of the selected clips, or of all when none is selected.
    pub(crate) fn remove_silences(&mut self, cx: &mut Context<Self>) {
        let range = self.selection.clone();
        let library = self.library.clone();
        self.edit(cx, |p| {
            let clips = if range.is_none() { p.clips().map(|c| c.id).collect() } else { p.take_clips(&range) };
            for id in clips {
                let Some(c) = p.clip(id) else { continue };
                let Some(sound) = p.source(c.source).map(|s| library.get(s, p.rate)).filter(|s| s.is_done()) else { continue };
                let times: Vec<(Time, Time)> = sound.pauses(p.sample_at(c.offset), p.sample_at(c.offset + c.span()), p.rate).into_iter().map(|(a, b)| (p.time_of(a), p.time_of(b))).collect();
                p.take_out(id, &times);
            }
        });
        self.select(Selection::None, cx);
    }

    pub(crate) fn add_marker(&mut self, cx: &mut Context<Self>) {
        let time = self.player.position();
        self.edit(cx, |p| p.add_marker(time));
    }

    // Tracks.

    pub(crate) fn add_track(&mut self, cx: &mut Context<Self>) {
        let id = self.edit(cx, |p| p.add_track(String::new()));
        self.track = Some(id);
    }

    pub(crate) fn change_track(&mut self, id: Id, cx: &mut Context<Self>, change: impl FnOnce(&mut Track)) {
        self.edit(cx, |p| p.track_mut(id).map(change));
    }

    /// The name of a track: the one it was given, or its number.
    pub(crate) fn track_name(&self, track: &Track) -> String {
        if track.name.is_empty() { self.track_number(track) } else { track.name.clone() }
    }

    fn track_number(&self, track: &Track) -> String {
        let number = self.project().tracks.iter().position(|t| t.id == track.id).unwrap_or(0) + 1;
        tr(a::NewTrack).replace("{0}", &number.to_string())
    }

    /// The number and the name of a track, where it could be taken for a clip.
    pub(crate) fn numbered_name(&self, track: &Track) -> String {
        if track.name.is_empty() { self.track_number(track) } else { format!("{} · {}", self.track_number(track), track.name) }
    }

    pub(crate) fn clip_name(&self, clip: &Clip) -> String {
        self.project().source(clip.source).map(Source::name).unwrap_or_default()
    }

    /// Opens a text box for a track's name, in place of it.
    pub(crate) fn rename_track(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.project().track(id).map(|t| self.track_name(t)) else { return };
        let state = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let _subscription = cx.subscribe_in(&state, window, |this: &mut Self, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_renaming(window, cx);
            }
        });
        window.focus(&state.focus_handle(cx), cx);
        state.update(cx, |s, cx| s.select_all(window, cx));
        self.renaming = Some(Renaming { track: id, state, _subscription });
        cx.notify();
    }

    /// Gives the track the name in the box and closes that. Enter does too, after which the box loses the keyboard.
    fn finish_renaming(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Renaming { track, state, .. }) = self.renaming.take() else { return };
        let name = state.read(cx).value().trim().to_string();
        let same = self.project().track(track).is_none_or(|t| self.track_name(t) == name);
        if !same {
            self.change_track(track, cx, |t| t.name = name);
        }
        window.focus(&self.focus.clone(), cx);
        cx.notify();
    }

    // Playing.

    /// Moves the playhead. While something is recorded it stays, as what plays along would be out of time.
    pub(crate) fn seek(&mut self, time: Time, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return;
        }
        self.player.seek(time.clamp(Time::ZERO, self.project().duration().max(self.player.position())));
        cx.notify();
    }

    pub(crate) fn seek_by(&mut self, seconds: f64, cx: &mut Context<Self>) {
        self.seek((self.player.position() + Time::from_seconds(seconds)).clamp(Time::ZERO, self.project().duration()), cx);
    }

    pub(crate) fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return self.stop_recording(cx);
        }
        self.player.toggle();
        cx.notify();
    }

    pub(crate) fn toggle_loop(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return;
        }
        self.player.set_looping(!self.player.is_looping());
        cx.notify();
    }

    /// How loud the preview is; the project doesn't change with it.
    pub(crate) fn preview_volume(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }

    pub(crate) fn set_preview_volume(&mut self, volume: f32, muted: bool, cx: &mut Context<Self>) {
        (self.volume, self.muted) = (volume.clamp(0.0, 1.0), muted);
        self.player.set_volume(self.preview_volume());
        cx.notify();
    }

    pub(crate) fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let on = self.preview_volume() > 0.0;
        self.set_preview_volume(if self.volume > 0.0 { self.volume } else { 1.0 }, on, cx);
    }

    // Files.

    /// Opens a project, or adds the sound of files to this one: at a place on a track, or each on a new track.
    pub(crate) fn open_files(&mut self, files: Vec<PathBuf>, at: Option<(Option<Id>, Time)>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = files.iter().find(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case(file::EXTENSION))) {
            return self.open_project(project.clone(), window, cx);
        }
        self.import(files, at, window, cx);
    }

    pub(crate) fn import(&mut self, files: Vec<PathBuf>, at: Option<(Option<Id>, Time)>, window: &mut Window, cx: &mut Context<Self>) {
        if files.is_empty() {
            return;
        }
        self.importing += 1;
        cx.notify();
        let opened = self.opened;
        let work = sharex_ui::large_stack::spawn("audio-editor-import", move || files.into_iter().map(|f| (probe(&f), f)).collect::<Vec<_>>());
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
                let (mut good, mut failed) = (Vec::new(), Vec::new());
                for (source, path) in read {
                    match source {
                        Ok(source) => good.push(source),
                        Err(e) => failed.push(describe_failure(&path, &e)),
                    }
                }
                if !good.is_empty() {
                    this.timeline.fit_next |= this.project().is_empty();
                    let clips = this.edit(cx, |p| add_sources(p, good, at));
                    let track = clips.first().and_then(|&c| this.project().find(c)).map(|(t, _)| this.project().tracks[t].id);
                    this.track = track.or(this.track);
                    if clips.len() == 1 {
                        this.select(Selection::Clips(clips), cx);
                    }
                }
                if !failed.is_empty() {
                    this.show_error(failed.join("\n"), window, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn browse_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use sharex_audio_editor::files::{AUDIO_EXTENSIONS, VIDEO_EXTENSIONS};
        let all: Vec<&str> = AUDIO_EXTENSIONS.iter().chain(&VIDEO_EXTENSIONS).copied().filter(|e| *e != "gif").collect();
        let last = self.services.import_folder.as_ref().and_then(|f| f(cx)).filter(|f| f.is_dir());
        let types = sharex_ui::open_dialog::type_and_all(tr(a::AudioFiles), &all);
        let options = sharex_ui::open_dialog::OpenOptions::file().multiple(true).file_types(types).title(tr(a::AddAudio)).start_folder_opt(last.or_else(|| self.services.default_folder.clone()));
        let receiver = sharex_ui::open_dialog::prompt_for_paths(options, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let (Some(save), Some(folder)) = (&this.services.save_import_folder, paths.first().and_then(|f| f.parent())) {
                        save(folder.to_path_buf(), cx);
                    }
                    this.import(paths, None, window, cx);
                });
            }
        })
        .detach();
    }

    /// Shows another project, with nothing to undo.
    fn replace_project(&mut self, project: Project, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.player.pause();
        self.opened += 1;
        self.history = History::new(project);
        self.document.path = path;
        self.selection = Selection::None;
        self.timeline.fit_next = true;
        self.library.clear();
        self.changed(cx);
        self.player.seek(Time::ZERO);
    }

    pub(crate) fn new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording.is_none() {
            self.after_saving(window, cx, |this, _, cx| this.replace_project(Project::default(), None, cx));
        }
    }

    pub(crate) fn browse_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let types = sharex_ui::open_dialog::type_and_all(tr(a::AudioProjects), &[file::EXTENSION]);
        let options = sharex_ui::open_dialog::OpenOptions::file().file_types(types).title(tr(sharex_l10n::video_editor::OpenProject));
        let receiver = sharex_ui::open_dialog::prompt_for_path(options, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.open_project(path, window, cx));
            }
        })
        .detach();
    }

    fn open_project(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return;
        }
        self.after_saving(window, cx, move |this, window, cx| match file::open(&path) {
            Ok(project) => this.replace_project(project, Some(path), cx),
            Err(e) => this.show_error(describe_failure(&path, &e), window, cx),
        });
    }

    pub(crate) fn is_importing(&self) -> bool {
        self.importing > 0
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
        if self.renaming.is_some() && e.keystroke.key == "escape" {
            self.renaming = None;
            window.focus(&self.focus.clone(), cx);
            cx.notify();
            return cx.stop_propagation();
        }
        self.key_down(e, window, cx);
    }

    /// Does what a key is for in the editor. Whether it is for anything.
    pub(crate) fn editor_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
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
            (true, false, "i") => self.browse_audio(window, cx),
            (true, false, "e") => self.open_export(cx),
            (true, false, "x") => self.cut(cx),
            (true, false, "c") => self.copy(cx),
            (true, false, "v") => self.paste(cx),
            (true, false, "d") => self.duplicate(cx),
            (true, false, "a") => self.select_all(cx),
            (true, false, "l") => self.silence(cx),
            (true, false, "t") => self.keep(cx),
            (true, false, "j") => self.join(cx),
            (true, false, "=" | "+") => self.zoom_timeline(1.25, cx),
            (true, false, "-") => self.zoom_timeline(0.8, cx),
            (true, false, "0") => self.fit_timeline(cx),
            (false, false, "z") => self.zoom_to_selection(cx),
            (false, false, "s") => self.split(cx),
            (false, false, "q") => self.trim_to_playhead(Edge::Start, cx),
            (false, false, "w") => self.trim_to_playhead(Edge::End, cx),
            (false, false, "m") => self.add_marker(cx),
            (false, false, "n") => self.toggle_snapping(cx),
            (false, false, "l") => self.toggle_loop(cx),
            (false, false, "r") => self.toggle_recording(window, cx),
            (false, shift, "delete" | "backspace") => self.delete_usual(shift, cx),
            (false, false, "space") => self.toggle_play(cx),
            (false, false, "home") => self.seek(Time::ZERO, cx),
            (false, false, "end") => self.seek(self.project().duration(), cx),
            (false, shift, "left") => self.seek_by(if shift { -5.0 } else { -1.0 }, cx),
            (false, shift, "right") => self.seek_by(if shift { 5.0 } else { 1.0 }, cx),
            (false, false, "escape") => self.select(Selection::None, cx),
            _ => return false,
        }
        true
    }
}

/// Adds files to a project, and a clip of each: at a place on a track one after another, or each at the start of a track of
/// its own. Gives the clips.
pub(crate) fn add_sources(p: &mut Project, sources: Vec<(Source, u32)>, at: Option<(Option<Id>, Time)>) -> Vec<Id> {
    let mut made = Vec::new();
    let mut place = at;
    for (source, rate) in sources {
        // A project with nothing in it takes the rate of its first file, so that one isn't converted.
        if p.sources.is_empty() {
            p.set_rate(Project::usual_rate(rate));
        }
        let name = source.name();
        let id = p.add_source(source);
        let track = match place {
            Some((Some(track), _)) => track,
            _ => p.tracks.iter().find(|t| t.clips.is_empty() && at.is_none()).map(|t| t.id).unwrap_or_else(|| p.add_track(String::new())),
        };
        if let Some(track) = p.track_mut(track).filter(|t| t.clips.is_empty() && t.name.is_empty()) {
            track.name = name;
        }
        let Some(clip) = p.new_clip(id) else { continue };
        let (clip_id, length) = (clip.id, clip.length);
        let start = p.insert(track, clip, place.map_or(Time::ZERO, |(_, time)| time));
        if place.is_some() {
            place = start.map(|s| (Some(track), s + length));
        }
        made.push(clip_id);
    }
    made
}

impl HasDocument for AudioEditorWindow {
    const EXTENSION: &'static str = file::EXTENSION;

    fn window_title() -> &'static str {
        tr(a::WindowTitle)
    }

    fn file_type() -> &'static str {
        tr(a::AudioProjects)
    }

    fn document(&self) -> &Document {
        &self.document
    }

    fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    fn is_saved(&self) -> bool {
        self.history.is_saved()
    }

    fn finish_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_renaming(window, cx);
    }

    fn write(&mut self, path: &Path) -> anyhow::Result<()> {
        self.history.close();
        file::save(self.project(), path)?;
        self.history.mark_saved();
        Ok(())
    }

    fn first_file(&self) -> Option<&Path> {
        self.project().sources.first().map(|s| s.path.as_path())
    }

    fn default_folder(&self) -> Option<PathBuf> {
        self.services.default_folder.clone()
    }
}

impl Render for AudioEditorWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.poll_recording(window, cx);
        self.update_meter();
        if self.player.is_playing() || self.recording.is_some() || self.meter.is_falling() {
            window.request_animation_frame();
        }
        let title = format!("{}{} - {}", if self.is_saved() { "" } else { "*" }, self.name(), tr(a::WindowTitle));
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        menu_keys::sync(self, window, cx);
        let theme = Theme::get(cx).clone();
        let p = controls::palette(cx);
        let blocker = message_box::owner_blocker(window.window_handle(), cx);
        let title_bar = self.title_bar(window, cx);
        let bar = self.action_bar(f32::from(own_frame::content_size(window).width), cx);
        let tracks = self.render_tracks(&p, window, cx);
        let inspector = self.render_inspector(&p, window, cx);
        let deck = self.render_deck(&p, cx);
        let export = self.render_export(&p, window, cx);
        let (menu_layer, presses, context_menu) = (self.menu_layer(cx), self.menu_presses(cx), self.context_menu_layer(cx));

        let editor = div()
            .id("audio-editor")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::key))
            .capture_key_down(cx.listener(Self::key_first))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .map(|d| frame::root(d, &theme))
            .child(presses)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if !this.is_covered(window, cx) {
                    let at = this.drop_place(window.mouse_position());
                    this.open_files(paths.paths().to_vec(), at, window, cx);
                }
            }))
            // The keys go to the editor again after a press on a button.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| {
                if this.export.is_none() && this.lists.menu.is_none() && this.main_menu.open.is_none() && this.lists.open_combo.is_none() && this.renaming.is_none() {
                    window.focus(&this.focus.clone(), cx);
                }
            }))
            .child(title_bar)
            .child(bar)
            .child(div().flex_1().min_h_0().mt(px(2.0)).flex().child(tracks).child(inspector))
            .child(deck)
            .child(self.status_bar())
            .children(menu_layer)
            .children(export)
            .children(context_menu)
            .children(blocker);
        // The frame the window draws itself on Linux.
        let resizable = !message_box::blocks(window.window_handle(), cx);
        own_frame::frame(window, resizable, editor)
    }
}

impl AudioEditorWindow {
    /// Where a file let go at `at` goes: on the track there, or on a new one below them. Beside the tracks it has no place.
    fn drop_place(&self, at: Point<Pixels>) -> Option<(Option<Id>, Time)> {
        let bounds = self.timeline.bounds.get();
        if self.project().is_empty() || !bounds.contains(&at) {
            return None;
        }
        let (x, y) = (f32::from(at.x - bounds.origin.x), f32::from(at.y - bounds.origin.y));
        let track = match layout::hit(self.project(), &self.timeline.view, self.timeline.height, x, y) {
            layout::Hit::Track(t) | layout::Hit::Clip { track: t, .. } => Some(self.project().tracks[t].id),
            layout::Hit::Below => None,
        };
        Some((track, self.timeline.view.time(x).max(Time::ZERO)))
    }

}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
