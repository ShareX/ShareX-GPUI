//! A window for one video, as the Video trimmer and the Video player are: reading it, choosing another, and showing it.
//! The video plays as a project with one clip.

use crate::frame;
use crate::host::PlaysVideo;
use crate::inspector::rate_text;
use crate::viewer;
use crate::window::{add_media, describe_failure};
use crate::TitleIcon;
use gpui::{
    canvas, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, DispatchPhase, Div, ExternalPaths, HitboxBehavior, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, Pixels, SharedString, Size, Stateful, StatefulInteractiveElement, Styled, Window, WindowHandle,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr, video_editor as v};
use sharex_photo_editor_ui::{chrome as pe, controls};
use sharex_theme::Palette;
use sharex_ui::message_box::{self, Buttons, MessageBox};
use sharex_ui::window_place::TargetScreen;
use sharex_video_editor::model::{Media, MediaKind, Project};
use sharex_video_editor::probe;
use sharex_video_editor::time::Time;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The video of a window.
#[derive(Default)]
pub(crate) struct Opened {
    pub project: Arc<Project>,
    pub path: Option<PathBuf>,
    /// How much later than the file its pictures begin, which the FFmpeg program counts from.
    pub lead_in: Time,
    /// Goes up with every video asked for: only the last one is shown.
    asked: u64,
    loading: bool,
}

/// Opens a window that `build` makes, with `file` when given.
pub(crate) fn show<V: OneVideo + 'static>(
    screen: Option<TargetScreen>,
    title: &'static str,
    sizes: [Size<Pixels>; 2],
    file: Option<PathBuf>,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let options = frame::window_options(screen, title, sizes[0], sizes[1], cx);
    let opening = cx.open_window(options, move |window, cx| {
        window.set_window_title(title);
        // The text boxes' own menus have the look of the others.
        sharex_ui::text_menu::set_flyout_look(window, cx, true, pe::text_box_flyout_look);
        cx.new(|cx| {
            let mut view = build(window, cx);
            if let Some(file) = file {
                view.load(file, window, cx);
            }
            view
        })
    });
    cx.spawn(async move |_| opening.await.map(|h: WindowHandle<V>| h.into()).inspect_err(|e| log::error!("the window {title} could not be opened: {e:#}")))
}

pub(crate) trait OneVideo: PlaysVideo + 'static {
    /// The window's name.
    fn title(&self) -> &'static str;
    fn title_icon(&self) -> Option<&TitleIcon>;
    fn opened(&self) -> &Opened;
    fn opened_mut(&mut self) -> &mut Opened;
    /// Another video was opened: the player shows its beginning.
    fn video_opened(&mut self, cx: &mut Context<Self>);

    /// Whether another video can be opened now.
    fn may_open(&self) -> bool {
        true
    }

    /// The files the dialog offers.
    fn extensions(&self) -> Vec<&'static str> {
        probe::VIDEO_EXTENSIONS.to_vec()
    }

    /// Reads a video and shows it in place of the one before, which stays when it can't be read.
    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_open() {
            return;
        }
        let opened = self.opened_mut();
        opened.asked += 1;
        opened.loading = true;
        cx.notify();
        let (asked, file) = (opened.asked, path.clone());
        let work = sharex_ui::large_stack::spawn("video-open", move || {
            let media = probe::probe(&file)?;
            let lead_in = if media.kind == MediaKind::Video { probe::lead_in(&file)? } else { Time::ZERO };
            anyhow::Ok((media, lead_in))
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = work.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.opened().asked != asked {
                    return;
                }
                this.opened_mut().loading = false;
                cx.notify();
                match read {
                    Ok((media, lead_in)) if media.kind == MediaKind::Video => {
                        // It could have been asked for something else while the video was read.
                        if this.may_open() {
                            this.set_video(media, lead_in, cx);
                            window.set_window_title(&format!("{} - {}", this.name(), this.title()));
                        }
                    }
                    Ok(_) => this.show_error(tr(t::VideoTrimmer_InvalidVideo).to_owned(), window, cx),
                    Err(e) => this.show_error(describe_failure(&path, &e), window, cx),
                }
            });
        })
        .detach();
    }

    fn set_video(&mut self, media: Media, lead_in: Time, cx: &mut Context<Self>) {
        let path = media.path.clone();
        let mut project = Project::default();
        add_media(&mut project, media, true);
        let project = Arc::new(project);
        let opened = self.opened_mut();
        (opened.path, opened.lead_in, opened.project) = (Some(path), lead_in, project.clone());
        let player = &self.viewer().player;
        player.pause();
        player.set_range(None);
        player.set_project(project);
        self.seek(Time::ZERO, cx);
        self.video_opened(cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let types = sharex_ui::open_dialog::type_and_all(tr(t::VideoTrimmer_VideoFiles), &self.extensions());
        let folder = self.opened().path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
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
        let (handle, title) = (window.window_handle(), self.title());
        cx.defer(move |cx| {
            let mb = MessageBox::new(text, title, Buttons::Ok).icon(message_box::Icon::Error);
            message_box::show_over(Some(handle), mb, |_, _, _| {}, cx);
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !message_box::blocks(window.window_handle(), cx) {
            window.remove_window();
        }
    }

    /// The file's name, or the window's without one.
    fn name(&self) -> String {
        self.opened().path.as_deref().and_then(Path::file_name).map_or_else(|| self.title().to_owned(), |n| n.to_string_lossy().into_owned())
    }

    // What the windows show alike.

    /// The title bar, with the button that opens a video.
    fn title_bar(&self, action: AnyElement, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<Self> {
        let open = frame::title_button("vt-open", tr(t::VideoTrimmer_Open), i::FOLDER_OPEN, p).ml(px(8.0)).on_click(cx.listener(|this, _, w, cx| this.browse(w, cx)));
        frame::title_bar(self.title_icon(), open.into_any_element(), self.name(), action, Self::close, window, cx)
    }

    /// The picture, which a press plays or pauses, and how to begin in place of none.
    fn surface(&self, p: &Palette, cx: &mut Context<Self>) -> (AnyElement, (&'static str, Option<AnyElement>)) {
        let canvas_size = &self.opened().project.canvas;
        let shape = (f64::from(canvas_size.width), f64::from(canvas_size.height));
        let empty = self.opened().project.is_empty();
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
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                        let _ = view.update(cx, |this, cx| {
                            window.focus(&this.focus().clone(), cx);
                            this.toggle_play(cx);
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let begin = if self.opened().loading {
            (tr(t::VideoPlayer_Loading), None)
        } else {
            let open = sharex_ui::focus::tab_stop(controls::button("vt-stage-open", tr(t::VideoTrimmer_Open), None), true, p).on_click(cx.listener(|this, _, w, cx| this.browse(w, cx)));
            (tr(t::VideoTrimmer_ChooseVideo), Some(open.into_any_element()))
        };
        (surface.into_any_element(), begin)
    }

    /// The video's size and rate, and what the mouse and the keys do.
    fn status_bar(&self, hint: &str) -> impl IntoElement + use<Self> {
        let project = &self.opened().project;
        let facts = project.media.first().map(|m| vec![format!("{} × {}", m.width, m.height), format!("{}: {}", tr(v::FrameRate), rate_text(project.canvas.rate))]);
        frame::status_bar(facts.unwrap_or_default(), hint)
    }

    /// The root of the window, which files can be dropped on.
    fn root(&self, id: &'static str, theme: &sharex_ui::Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let root = gpui::div().id(SharedString::from(id)).track_focus(self.focus()).map(sharex_ui::focus::tab_navigation);
        frame::root(root, theme).on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
            if !message_box::blocks(window.window_handle(), cx)
                && let Some(file) = paths.paths().first().cloned()
            {
                this.load(file, window, cx);
            }
        }))
    }
}
