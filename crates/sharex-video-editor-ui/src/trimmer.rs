//! The Video trimmer window: one video with the part of it that is kept, on what the Video editor's window is made of.
//!
//! The video plays as a project with one clip, which never changes; the kept part is a [`Span`] of it. The export is the
//! FFmpeg program (`sharex_tools::video_trimmer`), a lossless copy or an exact re-encode.

use crate::controls::{accent_button, palette, tool_button, vsep};
use crate::exporting::{ExportDialog, ExportServices, Exports};
use crate::frame;
use crate::host::{VideoWindow, Viewer};
use crate::inspector::rate_text;
use crate::layout::{self, View};
use crate::media::MediaPreviews;
use crate::timeline::{self, clip_color, clip_kind, paint_cut_label, paint_frame, paint_media, Drag, Timeline, BAR_HEIGHT, CUT, LANE, LEFT_OUT};
use crate::viewer;
use crate::window::{add_media, describe_failure};
use crate::TitleIcon;
use gpui::component::input::{InputEvent, InputState};
use gpui::component::{Sizable as _, Size as InputSize};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Bounds, Context, Corners, Entity, ExternalPaths, FocusHandle, Focusable, HitboxBehavior,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, WindowHandle,
};
use sharex_icons::{app as i, video_editor as vi};
use sharex_l10n::{photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_photo_editor_ui::{chrome as pe, controls};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Palette;
use sharex_tools::video_trimmer::{self as ffmpeg, TrimError};
use sharex_ui::border::ScaledBorder;
use sharex_ui::message_box::{self, Buttons, MessageBox};
use sharex_ui::text_undo::SetText as _;
use sharex_ui::{hsla, own_frame, Theme};
use sharex_video_editor::edit::Edge;
use sharex_video_editor::export::Outcome;
use sharex_video_editor::history::History;
use sharex_video_editor::model::{Media, MediaKind, Project};
use sharex_video_editor::probe;
use sharex_video_editor::time::Time;
use sharex_video_editor::trim::Span;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// The height of the video on the timeline.
const CLIP_HEIGHT: f32 = 64.0;
/// How near an end the pointer must be to grab it.
const REACH: f32 = 9.0;

/// What the application gives the trimmer.
#[derive(Clone)]
pub struct VideoTrimmerServices {
    /// The FFmpeg program, or `None` after telling the user that it is missing.
    pub ffmpeg: Rc<dyn Fn(&mut App) -> Option<PathBuf>>,
    /// What is done with an exported file.
    pub export: ExportServices,
    /// ShareX's icon at a size in pixels, for the title bar.
    pub title_icon: Option<TitleIcon>,
    /// The screen the window opens on.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}

/// An end of the kept part being dragged.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grab {
    edge: Edge,
    from: Point<Pixels>,
    moving: bool,
    /// Where the end was.
    before: Time,
}

pub struct VideoTrimmerWindow {
    services: VideoTrimmerServices,
    path: Option<PathBuf>,
    project: Arc<Project>,
    history: History<Span>,
    /// How much later than the file its pictures begin, which the FFmpeg program counts from.
    lead_in: Time,
    viewer: Viewer,
    previews: MediaPreviews,
    timeline: Timeline<Grab>,
    start_text: Entity<InputState>,
    end_text: Entity<InputState>,
    /// Re-encodes for exact cuts rather than copying.
    precise: bool,
    export: Option<ExportDialog>,
    /// Goes up with every video asked for: only the last one is shown.
    asked: u64,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

/// Opens the trimmer, with `file` when given.
pub fn show(services: VideoTrimmerServices, file: Option<PathBuf>, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let options = frame::window_options(services.screen, tr(t::VideoTrimmer_Title), size(px(1100.0), px(760.0)), size(px(920.0), px(520.0)), cx);
    let opening = cx.open_window(options, move |window, cx| {
        window.set_window_title(tr(t::VideoTrimmer_Title));
        // The text boxes' own menus have the look of the others.
        sharex_ui::text_menu::set_flyout_look(window, cx, true, pe::text_box_flyout_look);
        cx.new(|cx| {
            let mut view = VideoTrimmerWindow::new(services, window, cx);
            if let Some(file) = file {
                view.load(file, window, cx);
            }
            view
        })
    });
    cx.spawn(async move |_| opening.await.map(|h: WindowHandle<VideoTrimmerWindow>| h.into()).inspect_err(|e| log::error!("the Video trimmer window could not be opened: {e:#}")))
}

/// The words for an export that went wrong.
fn trim_message(e: &TrimError) -> String {
    match e {
        TrimError::SourceOverwrite => tr(t::VideoTrimmer_SourceOverwrite).to_owned(),
        TrimError::Extension(ext) => tr(t::VideoTrimmer_OutputExtension).replace("{0}", ext),
        TrimError::EmptyOutput => tr(t::VideoTrimmer_EmptyOutput).to_owned(),
        TrimError::Range | TrimError::Failed(_) => e.to_string(),
    }
}

/// The end of `span` that a press at `x` grabs: the nearer one, also from beside it, where nothing is kept.
fn edge_at(span: &Span, view: &View, x: f32) -> Option<Edge> {
    let (from, to) = (view.x(span.start()), view.x(span.end()));
    // The middle third stays for the playhead.
    let inside = REACH.min((to - from) / 3.0);
    if (from - REACH..from + inside).contains(&x) {
        Some(Edge::Start)
    } else if (to - inside..to + REACH).contains(&x) {
        Some(Edge::End)
    } else {
        None
    }
}

/// The nearest of `targets` that is near enough to `time` for it to catch there.
fn catch(view: &View, time: Time, targets: &[Time]) -> Option<Time> {
    let far = |target: &Time| (target.0 - time.0).abs();
    targets.iter().copied().filter(|t| far(t) <= Time::from_seconds(layout::SNAP / view.zoom).0).min_by_key(far)
}

impl VideoTrimmerWindow {
    fn new(services: VideoTrimmerServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let project = Arc::new(Project::default());
        let viewer = Viewer::new(project.clone(), cx);
        let previews = MediaPreviews::new(cx);
        let [start_text, end_text] = [(); 2].map(|()| cx.new(|cx| InputState::new(window, cx).default_value(ffmpeg::format_time(0.0))));
        // A typed time is taken on Enter or when its box is left.
        let _subscriptions = [(&start_text, Edge::Start), (&end_text, Edge::End)].map(|(state, edge)| {
            cx.subscribe_in(state, window, move |this: &mut Self, state, e: &InputEvent, window, cx| {
                let enter = matches!(e, InputEvent::PressEnter { .. });
                if enter || matches!(e, InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    this.take_time(edge, &text, cx);
                    this.show_time(edge, window, cx);
                }
                if enter {
                    window.focus(&this.focus.clone(), cx);
                }
            })
        });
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
            path: None,
            project,
            history: History::new(Span::whole(Time::ZERO)),
            lead_in: Time::ZERO,
            viewer,
            previews,
            timeline: Timeline::default(),
            start_text,
            end_text,
            precise: false,
            export: None,
            asked: 0,
            focus,
            _subscriptions,
        }
    }

    fn span(&self) -> Span {
        **self.history.present()
    }

    /// Whether there is something to export: a video that something is cut off.
    fn can_export(&self) -> bool {
        !self.project.is_empty() && !self.span().is_whole()
    }

    fn is_exporting(&self) -> bool {
        matches!(self.export, Some(ExportDialog::Running { .. }))
    }

    // The video.

    /// Reads a video and shows it in place of the one before, which stays when it can't be read.
    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_exporting() {
            return;
        }
        self.close_export(cx);
        self.asked += 1;
        let (asked, file) = (self.asked, path.clone());
        let work = sharex_ui::large_stack::spawn("video-trimmer-open", move || {
            let media = probe::probe(&file)?;
            let lead_in = if media.kind == MediaKind::Video { probe::lead_in(&file)? } else { Time::ZERO };
            anyhow::Ok((media, lead_in))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(read) = work.await.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.asked != asked {
                    return;
                }
                match read {
                    Ok((media, lead_in)) if media.kind == MediaKind::Video => this.set_video(media, lead_in, cx),
                    Ok(_) => this.show_error(tr(t::VideoTrimmer_InvalidVideo).to_owned(), window, cx),
                    Err(e) => this.show_error(describe_failure(&path, &e), window, cx),
                }
            });
        })
        .detach();
    }

    fn set_video(&mut self, media: Media, lead_in: Time, cx: &mut Context<Self>) {
        // It could have been asked for an export while the video was read.
        if self.export.is_some() {
            return;
        }
        let mut project = Project::default();
        self.path = Some(media.path.clone());
        add_media(&mut project, media, true);
        self.history = History::new(Span::whole(project.duration()));
        self.lead_in = lead_in;
        self.project = Arc::new(project);
        self.previews.sync(&self.project, cx);
        self.timeline.fit_next = true;
        self.timeline.drag = None;
        let player = &self.viewer.player;
        player.pause();
        player.set_range(None);
        player.set_project(self.project.clone());
        self.seek(Time::ZERO, cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A GIF has a trimmer of its own.
        let videos: Vec<&str> = probe::VIDEO_EXTENSIONS.into_iter().filter(|&e| e != "gif").collect();
        let types = sharex_ui::open_dialog::type_and_all(tr(t::VideoTrimmer_VideoFiles), &videos);
        let folder = self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let options = sharex_ui::open_dialog::OpenOptions::file().file_types(types).title(tr(t::VideoTrimmer_Open)).start_folder_opt(folder);
        let receiver = sharex_ui::open_dialog::prompt_for_paths(options, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.load(path, window, cx));
            }
        })
        .detach();
    }

    fn show_error(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        cx.defer(move |cx| {
            let mb = MessageBox::new(text, tr(t::VideoTrimmer_Title), Buttons::Ok).icon(message_box::Icon::Error);
            message_box::show_over(Some(handle), mb, |_, _, _| {}, cx);
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !message_box::blocks(window.window_handle(), cx) {
            window.remove_window();
        }
    }

    // The kept part.

    /// Moves an end to `time`, as one step to undo.
    fn trim(&mut self, edge: Edge, time: Time, cx: &mut Context<Self>) {
        let rate = self.project.canvas.rate;
        if !self.project.is_empty() {
            self.history.edit(|s| s.trim(edge, time, rate));
            cx.notify();
        }
    }

    /// Puts an end where the playhead is.
    fn trim_here(&mut self, edge: Edge, cx: &mut Context<Self>) {
        self.end_hover(cx);
        self.viewer.player.pause();
        self.trim(edge, self.viewer.player.position(), cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        let duration = self.project.duration();
        self.history.edit(|s| *s = Span::whole(duration));
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        self.history.undo();
        cx.notify();
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        self.history.redo();
        cx.notify();
    }

    fn time_box(&self, edge: Edge) -> &Entity<InputState> {
        match edge {
            Edge::Start => &self.start_text,
            Edge::End => &self.end_text,
        }
    }

    fn time_text(&self, edge: Edge) -> String {
        ffmpeg::format_time(self.span().at(edge).seconds())
    }

    /// Takes a typed time, and shows what is there. Text that is no time changes nothing.
    fn take_time(&mut self, edge: Edge, text: &str, cx: &mut Context<Self>) {
        if self.export.is_some() || self.project.is_empty() || text == self.time_text(edge) {
            return;
        }
        if let Some(seconds) = ffmpeg::parse_time(text) {
            self.trim(edge, Time::from_seconds(seconds.min(self.project.duration().seconds())), cx);
            self.seek(self.span().at(edge), cx);
        }
    }

    fn show_time(&self, edge: Edge, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.time_text(edge);
        self.time_box(edge).clone().set_text_if_changed(text, window, cx);
    }

    fn is_typing(&self, edge: Edge, window: &Window, cx: &App) -> bool {
        self.time_box(edge).focus_handle(cx).is_focused(window)
    }

    /// What the drag going on has cut off so far.
    fn being_cut(&self) -> Option<(Time, Time)> {
        let Some(Drag::Own(Grab { edge, moving: true, before, .. })) = self.timeline.drag else { return None };
        let now = self.span().at(edge);
        let (from, to) = match edge {
            Edge::Start => (before, now),
            Edge::End => (now, before),
        };
        (from < to).then_some((from, to))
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
        let typing = [Edge::Start, Edge::End].into_iter().any(|edge| self.is_typing(edge, window, cx));
        if !typing && self.shortcut(e, window, cx) {
            // What a key does, it does at the playhead.
            self.end_hover(cx);
            cx.stop_propagation();
        }
    }

    fn shortcut(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        let command = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if m.alt || (m.control && m.platform) {
            return false;
        }
        match (command, m.shift, e.keystroke.key.as_str()) {
            (true, false, "z") => self.undo(cx),
            (true, true, "z") | (true, false, "y") => self.redo(cx),
            (true, false, "o") => self.browse(window, cx),
            (true, false, "s" | "e") => self.open_export(cx),
            // The Video editor's keys, and those the trimmer always had.
            (false, false, "q" | "i") => self.trim_here(Edge::Start, cx),
            (false, false, "w" | "o") => self.trim_here(Edge::End, cx),
            (false, false, ",") => self.step(-1, cx),
            (false, false, ".") => self.step(1, cx),
            (_, _, key) => return self.view_shortcut(command, m.shift, key, cx),
        }
        true
    }

    // The export.

    fn open_export(&mut self, cx: &mut Context<Self>) {
        if self.can_export() && self.export.is_none() {
            self.end_hover(cx);
            self.viewer.player.pause();
            self.export = Some(ExportDialog::Settings);
            cx.notify();
        }
    }

    /// The kept part in seconds as the FFmpeg program counts them, and the video's end.
    fn file_times(&self) -> (f64, f64, f64) {
        let span = self.span();
        let at = |time: Time| (time + self.lead_in).seconds();
        // From the very start everything stays, also sound that begins before the pictures.
        let start = if span.start() == Time::ZERO { 0.0 } else { at(span.start()) };
        (start, at(span.end()), at(self.project.duration()))
    }

    fn mode(&self, precise: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (id, name, hint) = if precise { ("vt-precise", t::VideoTrimmer_Precise, t::VideoTrimmer_PreciseHint) } else { ("vt-lossless", t::VideoTrimmer_Lossless, t::VideoTrimmer_CopyHint) };
        let on = self.precise == precise;
        let radio = sharex_ui::a11y::radio_button(div().id(id), tr(name), on)
            .group(id)
            .debug_selector(move || id.into())
            .flex()
            .gap(px(10.0))
            .p(px(8.0))
            .rounded(px(3.0))
            .cursor_pointer()
            .when(on, |d| d.bg(hsla(c::DEEP)))
            .hover(|s| s.bg(hsla(c::HOVER)))
            .child(sharex_ui::form::radio_glyph(on, id, p))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.0)).child(tr(name)).child(div().text_color(hsla(c::TEXT_DIM)).child(tr(hint))));
        sharex_ui::a11y::help_text(sharex_ui::focus::tab_stop(radio, true, p), tr(hint))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.precise = precise;
                cx.notify();
            }))
            .into_any_element()
    }

    // The window's parts.

    fn title_bar(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = sharex_ui::focus::tab_stop(controls::button("vt-open", tr(t::VideoTrimmer_Open), None), true, p).flex_none().on_click(cx.listener(|this, _, w, cx| this.browse(w, cx)));
        let ready = self.can_export();
        let export = accent_button("vt-export", tr(ph::EditorCommands_Export), ready, p)
            .mr(px(8.0))
            .child(sharex_ui::icon(i::SCISSORS, 13.0, p.accent_foreground))
            .child(tr(ph::EditorCommands_Export))
            .when(ready, |d| d.on_click(cx.listener(|this, _, _, cx| this.open_export(cx))));
        let name = self.path.as_deref().and_then(Path::file_name).map_or_else(|| tr(t::VideoTrimmer_Title).to_owned(), |n| n.to_string_lossy().into_owned());
        frame::title_bar(self.services.title_icon.as_ref(), open.into_any_element(), name, export.into_any_element(), Self::close, window, cx)
    }

    fn stage(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let shape = (f64::from(self.project.canvas.width), f64::from(self.project.canvas.height));
        let empty = self.project.is_empty();
        let view = cx.entity().downgrade();
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                if empty {
                    return;
                }
                let (whole, pixels) = viewer::place(bounds, shape, f64::from(window.scale_factor()));
                viewer::paint(&view, whole, pixels, window, cx);
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                        let _ = view.update(cx, |this, cx| {
                            window.focus(&this.focus.clone(), cx);
                            this.toggle_play(cx);
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let open = sharex_ui::focus::tab_stop(controls::button("vt-stage-open", tr(t::VideoTrimmer_Open), None), true, p).on_click(cx.listener(|this, _, w, cx| this.browse(w, cx)));
        viewer::stage(self, surface, (tr(t::VideoTrimmer_ChooseVideo), open.into_any_element()), cx)
    }

    /// A box with the time of an end.
    fn time_field(&self, edge: Edge, name: &'static str, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let state = self.time_box(edge);
        let enabled = !self.project.is_empty();
        let input = sharex_ui::a11y::text_input(sharex_ui::fields::input(state).disabled(!enabled).with_size(InputSize::XSmall), name);
        div().flex_none().flex().items_center().gap(px(6.0)).child(div().text_color(hsla(c::TEXT_DIM)).child(name)).child(
            controls::field(&state.focus_handle(cx), window, cx)
                .debug_selector(move || format!("vt-time-{edge:?}"))
                .w(px(98.0))
                .when(!enabled, |d| d.opacity(0.5))
                .child(sharex_ui::text_menu::input(input, state)),
        )
    }

    fn bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let any = !self.project.is_empty();
        let span = self.span();
        div()
            .flex_none()
            .h(px(BAR_HEIGHT))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .bg(hsla(c::CHROME))
            .scaled_border_b(1.0)
            .border_color(hsla(c::GUTTER))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(tool_button("ve-undo", i::UNDO, tr(ph::EditorCommands_Undo), self.history.can_undo(), false, cx.listener(|this, _, _, cx| this.undo(cx))))
                    .child(tool_button("ve-redo", i::REDO, tr(ph::EditorCommands_Redo), self.history.can_redo(), false, cx.listener(|this, _, _, cx| this.redo(cx))))
                    .child(vsep())
                    .child(tool_button("ve-trim-start", vi::TRIM_START, tr(v::TrimStart), any, false, cx.listener(|this, _, _, cx| this.trim_here(Edge::Start, cx))))
                    .child(tool_button("ve-trim-end", vi::TRIM_END, tr(v::TrimEnd), any, false, cx.listener(|this, _, _, cx| this.trim_here(Edge::End, cx))))
                    .child(tool_button("vt-reset", i::RESET, tr(t::VideoTrimmer_Reset), any && !span.is_whole(), false, cx.listener(|this, _, _, cx| this.reset(cx))))
                    .child(vsep())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .whitespace_nowrap()
                            .child(self.time_field(Edge::Start, tr(t::VideoTrimmer_Start), window, cx))
                            .child(self.time_field(Edge::End, tr(t::VideoTrimmer_End), window, cx))
                            .child(div().flex().gap(px(6.0)).text_color(hsla(c::TEXT_DIM)).child(tr(t::VideoTrimmer_Duration)).child(div().text_color(hsla(c::TEXT)).child(ffmpeg::format_time(span.length().seconds())))),
                    ),
            )
            .child(timeline::view_controls(self, cx).flex_none())
    }

    fn status_bar(&self) -> impl IntoElement + use<> {
        let canvas = &self.project.canvas;
        let media = self.project.media.first();
        let facts = media.map(|m| vec![format!("{} × {}", m.width, m.height), format!("{}: {}", tr(v::FrameRate), rate_text(canvas.rate))]);
        frame::status_bar(facts.unwrap_or_default(), tr(t::VideoTrimmer_Hint))
    }
}

impl VideoWindow for VideoTrimmerWindow {
    type Grab = Grab;
    /// So the start can be grabbed from both sides.
    const MARGIN: f32 = 14.0;

    fn project(&self) -> &Arc<Project> {
        &self.project
    }

    fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    fn viewer_mut(&mut self) -> &mut Viewer {
        &mut self.viewer
    }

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

    fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    fn is_free(&self) -> bool {
        self.export.is_none()
    }

    fn catch(&self, time: Time) -> Option<Time> {
        let span = self.span();
        catch(&self.timeline.view, time, &[Time::ZERO, span.start(), span.end(), self.project.duration()])
    }

    fn press(&mut self, e: &MouseDownEvent, x: f32, _: f32) -> Option<Drag<Grab>> {
        let edge = edge_at(&self.span(), &self.timeline.view, x).filter(|_| !self.project.is_empty());
        Some(edge.map_or(Drag::Playhead, |edge| Drag::Own(Grab { edge, from: e.position, moving: false, before: self.span().at(edge) })))
    }

    fn drag(&mut self, grab: Grab, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !grab.moving && layout::is_click(f64::from(at.x - grab.from.x), f64::from(at.y - grab.from.y)) {
            return;
        }
        // The stage shows the picture the video will begin or end with.
        self.viewer.player.pause();
        let time = self.timeline.view.time(self.on_tracks(at).0);
        let caught = if self.timeline.snapping { catch(&self.timeline.view, time, &[self.viewer.player.position()]) } else { None };
        self.timeline.caught = caught;
        self.timeline.drag = Some(Drag::Own(Grab { moving: true, ..grab }));
        let rate = self.project.canvas.rate;
        self.history.edit_open("trim", |s| s.trim(grab.edge, caught.unwrap_or(time), rate));
        cx.notify();
    }

    fn release(&mut self, grab: Option<Grab>, cx: &mut Context<Self>) {
        // A click on an end moves the playhead there.
        if let Some(Grab { from, moving: false, .. }) = grab {
            self.playhead_to(self.on_tracks(from).0, cx);
        }
        self.history.close();
    }

    fn is_edge(&self, x: f32, _: f32) -> bool {
        !self.project.is_empty() && edge_at(&self.span(), &self.timeline.view, x).is_some()
    }

    fn drags_edge(&self, _: Grab) -> bool {
        true
    }

    fn ends(&self) -> (Time, Time) {
        (self.span().start(), self.span().end())
    }

    fn left_out(&self) -> Vec<(Time, Time)> {
        let span = self.span();
        [(Time::ZERO, span.start()), (span.end(), self.project.duration())].into_iter().filter(|(from, to)| from < to).collect()
    }

    fn peeked(&self) -> Option<Time> {
        match self.timeline.drag {
            Some(Drag::Own(Grab { edge, moving: true, .. })) => Some(self.span().picture(edge)),
            _ => self.hovered_picture(),
        }
    }

    fn paint_tracks(&self, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let view = self.timeline.view;
        let row = Bounds::new(point(tracks.origin.x, tracks.origin.y + px(layout::GAP)), size(tracks.size.width, px(CLIP_HEIGHT)));
        window.paint_quad(gpui::fill(row, hsla(LANE)));
        let Some((track, clip)) = self.project.tracks.iter().find_map(|t| Some((t, t.clips.first()?))) else { return };
        let Some(media) = self.project.media_of(clip) else { return };
        let part = |from: Time, to: Time| {
            let (from, to) = (view.x(from), view.x(to));
            Bounds::new(point(row.origin.x + px(from), row.origin.y), size(px((to - from).max(2.0)), row.size.height))
        };
        let place = part(clip.start, clip.end());
        let radius = px(3.0);
        window.paint_quad(gpui::fill(place, hsla(clip_color(clip_kind(&self.project, track, clip)))).corner_radii(Corners::all(radius)));
        // What lies outside the window costs nothing, and the last picture ends with the video.
        let shown = place.intersect(&tracks);
        window.with_content_mask(Some(gpui::ContentMask { bounds: shown }), |window| paint_media(clip, media, track.kind, &self.previews, &view, place, shown, p, window));
        for (from, to) in self.left_out() {
            window.paint_quad(gpui::fill(part(from, to), hsla(LEFT_OUT)));
        }
        let cut = self.being_cut().map(|(from, to)| (to - from, part(from, to)));
        if let Some((_, gone)) = cut {
            window.paint_quad(gpui::fill(gone, hsla(CUT)));
        }
        paint_frame(part(self.span().start(), self.span().end()), radius, true, p, window);
        if let Some((length, gone)) = cut {
            paint_cut_label(length, gone, tracks, window, cx);
        }
    }
}

impl Exports for VideoTrimmerWindow {
    fn export(&self) -> Option<&ExportDialog> {
        self.export.as_ref()
    }

    fn export_mut(&mut self) -> &mut Option<ExportDialog> {
        &mut self.export
    }

    fn export_services(&self) -> &ExportServices {
        &self.services.export
    }

    fn export_title(&self) -> &'static str {
        tr(v::ExportVideo)
    }

    fn export_settings(&self, p: &Palette, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![div().text_color(hsla(c::TEXT_DIM)).child(tr(t::VideoTrimmer_TrimMode)).into_any_element(), self.mode(false, p, cx), self.mode(true, p, cx)]
    }

    fn start_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.path.clone().filter(|_| self.can_export()) else { return };
        let find = self.services.ffmpeg.clone();
        let Some(program) = find(cx) else { return };
        let precise = self.precise;
        let folder = input.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = ffmpeg::suggested_name(&input, precise);
        let extension = Path::new(&name).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let types = [sharex_ui::save_dialog::FileType::new(tr(t::VideoTrimmer_VideoFiles), &[extension.as_str()])];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&folder, Some(&name), &types, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update(cx, |this, cx| {
                    let (start, end, duration) = this.file_times();
                    this.run_export(path, cx, move |path, cancel, mut progress| {
                        match ffmpeg::trim(&program, &input, path, start, end, duration, precise, cancel.clone(), |percent| progress(percent / 100.0)) {
                            Ok(ffmpeg::Outcome::Saved) => Ok(Outcome::Saved),
                            Ok(ffmpeg::Outcome::Cancelled) => Ok(Outcome::Cancelled),
                            Err(e) => Err(trim_message(&e)),
                        }
                    });
                });
            }
        })
        .detach();
    }
}

impl Render for VideoTrimmerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.viewer.poll(Duration::ZERO, window);
        self.track_leaving(sharex_ui::pointer_left_window(window), cx);
        let span = self.span();
        self.viewer.player.set_range((!span.is_whole()).then(|| (span.start(), span.end())));
        self.viewer.player.peek(self.peeked());
        for edge in [Edge::Start, Edge::End] {
            if !self.is_typing(edge, window, cx) {
                self.show_time(edge, window, cx);
            }
        }
        self.settle_view(0.0);
        let theme = Theme::get(cx).clone();
        let p = palette(cx);
        let blocker = message_box::owner_blocker(window.window_handle(), cx);
        let title_bar = self.title_bar(&p, window, cx);
        let stage = self.stage(&p, cx);
        let bar = self.bar(window, cx);
        let export = self.render_export(&p, window, cx);
        let trimmer = div()
            .id("video-trimmer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::key))
            .map(|d| frame::root(d, &theme))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if this.export.is_none()
                    && !message_box::blocks(window.window_handle(), cx)
                    && let Some(file) = paths.paths().first().cloned()
                {
                    this.load(file, window, cx);
                }
            }))
            // The keys go to the window again after a press on a button.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| {
                if this.export.is_none() && ![Edge::Start, Edge::End].into_iter().any(|edge| this.is_typing(edge, window, cx)) {
                    window.focus(&this.focus.clone(), cx);
                }
            }))
            .child(title_bar)
            .child(div().flex_1().min_h_0().mt(px(2.0)).flex().child(stage))
            .child(
                div()
                    .flex_none()
                    .mt(px(4.0))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(hsla(c::DEEP))
                    .child(bar)
                    .child(
                        sharex_ui::a11y::name(div().id("vt-timeline"), SharedString::from(tr(t::VideoTrimmer_Timeline)))
                            .h(px(layout::RULER_HEIGHT + CLIP_HEIGHT + layout::GAP * 2.0))
                            .w_full()
                            .overflow_hidden()
                            .on_scroll(cx.listener(|this, e, _, cx| this.timeline_wheel(e, cx)))
                            .child(timeline::surface(self, &p, cx)),
                    )
                    .child(timeline::overview(self, &p, cx)),
            )
            .child(self.status_bar())
            .children(export)
            .children(blocker);
        // The frame the window draws itself on Linux.
        let resizable = !message_box::blocks(window.window_handle(), cx);
        own_frame::frame(window, resizable, trimmer)
    }
}

#[cfg(test)]
mod tests;
