//! What is on the Video editor's timeline: the tracks with their heads, their clips, and what the mouse does with them.

use crate::controls::{tool_button, vsep};
use crate::host::{PlaysVideo as _, VideoWindow as _};
use crate::layout::{self, Hit, HEADER_WIDTH, RULER_HEIGHT};
use crate::shelf::DraggedMedia;
use crate::timeline::{self, clip_color, clip_kind, paint_cut_label, paint_frame, paint_media, split_place, text, Drag, BAR_HEIGHT, CUT, LANE, NAME_HEIGHT, RULER};
use crate::window::VideoEditorWindow;
use gpui::{
    div, point, prelude::FluentBuilder, px, size, App, Bounds, Context, Corners, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    ScrollEvent, SharedString, Styled, Window,
};
use sharex_icons::{app as i, video_editor as vi};
use sharex_l10n::{helpers as h, image_editor as im, main as mn, photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_media_ui::lists::HasLists as _;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::hsla;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::{Id, Project, Track, TrackKind};
use sharex_video_editor::scene;
use sharex_video_editor::time::Time;

/// What can be dragged on the tracks.
#[derive(Clone, Copy, Debug)]
pub enum Grab {
    /// A clip, held this far from its start.
    Clip { clip: Id, hold: Time, from: Point<Pixels>, moving: bool },
    /// An end of a clip, to go to `to`. What that cuts off stays on its track until the drag ends, `cut` long.
    Edge { clip: Id, edge: Edge, from: Point<Pixels>, moving: bool, to: Time, cut: Time },
}

type ClickAction = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

impl VideoEditorWindow {
    pub(crate) fn press_tracks(&mut self, e: &MouseDownEvent, x: f32, y: f32) -> Option<Drag<Grab>> {
        let toggle = sharex_ui::keys::ctrl_held(&e.modifiers) || e.modifiers.shift;
        let Hit::Clip { clip, edge } = layout::hit(self.project(), &self.timeline.view, x, y) else {
            if !toggle {
                self.selection.clear();
            }
            return Some(Drag::Playhead);
        };
        if toggle {
            // Only the selection changes.
            match self.selection.iter().position(|&c| c == clip) {
                Some(i) => drop(self.selection.remove(i)),
                None => self.selection.push(clip),
            }
            return None;
        }
        if !self.selection.contains(&clip) {
            self.selection = vec![clip];
        }
        if !self.project().is_editable(clip) {
            // A locked clip can't be dragged, so the press is for the playhead.
            return Some(Drag::Playhead);
        }
        let start = self.project().clip(clip).map_or(Time::ZERO, |c| c.start);
        let hold = self.timeline.view.time(x) - start;
        Some(Drag::Own(match edge {
            Some(edge) => Grab::Edge { clip, edge, from: e.position, moving: false, to: Time::ZERO, cut: Time::ZERO },
            None => Grab::Clip { clip, hold, from: e.position, moving: false },
        }))
    }

    pub(crate) fn drag_tracks(&mut self, grab: Grab, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.on_tracks(at);
        let view = self.timeline.view;
        let snapping = self.timeline.snapping;
        let playhead = self.viewer.player.position();
        let still = |from: Point<Pixels>| layout::is_click(f64::from(at.x - from.x), f64::from(at.y - from.y));
        match grab {
            Grab::Edge { clip, edge, from, moving, .. } => {
                if !moving && still(from) {
                    return;
                }
                let time = view.time(x);
                // Every move starts over from the project before the drag, so it can go back and forth.
                let before = self.history.before_open("trim").clone();
                let caught = if snapping { layout::snap(&before, &view, playhead, &[clip], &[time]) } else { None };
                self.timeline.caught = caught.map(|(_, to)| to);
                let to = caught.map_or(time, |(_, to)| to);
                let mut after = (*before).clone();
                after.trim(clip, edge, to);
                let length = |p: &Project| p.clip(clip).map_or(Time::ZERO, |c| c.length);
                let cut = (length(&before) - length(&after)).max(Time::ZERO);
                self.timeline.drag = Some(Drag::Own(Grab::Edge { clip, edge, from, moving: true, to, cut }));
                // On a packed track the clips would close up under the pointer, so a cut is only shown until the drag ends.
                self.edit_open("trim", cx, |p| *p = if cut > Time::ZERO { (*before).clone() } else { after });
            }
            Grab::Clip { clip, hold, from, moving } => {
                if !moving && still(from) {
                    return;
                }
                self.timeline.drag = Some(Drag::Own(Grab::Clip { clip, hold, from, moving: true }));
                self.move_dragged(clip, view.time(x) - hold, x, y, cx);
            }
        }
    }

    /// How much the drag going on cuts off `clip`, and at which end.
    fn cut_of(&self, clip: Id) -> Option<(Edge, Time)> {
        match self.timeline.drag {
            Some(Drag::Own(Grab::Edge { clip: dragged, edge, cut, .. })) if dragged == clip && cut > Time::ZERO => Some((edge, cut)),
            _ => None,
        }
    }

    fn move_dragged(&mut self, clip: Id, start: Time, x: f32, y: f32, cx: &mut Context<Self>) {
        let (view, snapping, playhead) = (self.timeline.view, self.timeline.snapping, self.viewer.player.position());
        let before = self.history.before_open("move").clone();
        let Some(moving) = before.clip(clip).cloned() else { return };
        let kind = before.find(clip).map(|(t, _)| before.tracks[t].kind);
        let hit = layout::hit(&before, &view, x, y);
        let track = match hit {
            Hit::Track(t) => Some(before.tracks[t].id),
            Hit::Clip { clip, .. } => before.find(clip).map(|(t, _)| before.tracks[t].id),
            Hit::Above | Hit::Below => None,
        };
        // Among the clips of a packed track there is nothing to catch on: they make room.
        let packed = track.and_then(|t| before.track(t)).is_some_and(|t| t.packed);
        let caught = if snapping && !packed { layout::snap(&before, &view, playhead, &[clip], &[start, start + moving.length]) } else { None };
        self.timeline.caught = caught.map(|(_, to)| to);
        let start = caught.map_or(start, |(by, _)| start + by);
        self.edit_open("move", cx, |p| {
            *p = (*before).clone();
            let target = track.unwrap_or_else(|| p.add_track(kind.unwrap_or(TrackKind::Visual)));
            p.move_clip(clip, target, start);
        });
    }

    pub(crate) fn release_tracks(&mut self, grab: Option<Grab>, cx: &mut Context<Self>) {
        // A click on a clip moves the playhead there, and on one of several selected clips selects it alone.
        if let Some(Grab::Clip { clip, from, moving: false, .. } | Grab::Edge { clip, from, moving: false, .. }) = grab {
            self.selection = vec![clip];
            let (x, _) = self.on_tracks(from);
            self.playhead_to(x, cx);
        }
        if let Some(Grab::Edge { clip, edge, to, cut, .. }) = grab
            && cut > Time::ZERO
        {
            self.edit_open("trim", cx, |p| p.trim(clip, edge, to));
        }
        self.finish_edit(cx);
    }

    pub(crate) fn clip_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What the menu does, it does at the playhead.
        self.end_hover(cx);
        let (x, y) = self.on_tracks(e.position);
        let Hit::Clip { clip, .. } = layout::hit(self.project(), &self.timeline.view, x, y) else { return };
        if !self.selection.contains(&clip) {
            self.selection = vec![clip];
        }
        let editable = self.selection.iter().any(|&c| self.project().is_editable(c));
        // The menu is the selected clips': they are cut where the playhead is inside them.
        let trims = self.can_trim();
        let entries = vec![
            self.entry(tr(v::Split), i::SCISSORS, "S", window, cx, |this, _, cx| this.split(cx)).enabled(trims),
            self.entry(tr(v::TrimStart), vi::TRIM_START, "Q", window, cx, |this, _, cx| this.trim_to_playhead(Edge::Start, cx)).enabled(trims),
            self.entry(tr(v::TrimEnd), vi::TRIM_END, "W", window, cx, |this, _, cx| this.trim_to_playhead(Edge::End, cx)).enabled(trims),
            self.entry(tr(im::EditorView_Duplicate), i::DUPLICATE, "Ctrl+D", window, cx, |this, _, cx| this.duplicate(cx)).enabled(editable),
            self.entry(tr(v::DetachSound), i::AUDIO, "", window, cx, |this, _, cx| this.detach_sound(cx)).enabled(self.can_detach()),
            sharex_ui::flyout::FlyoutEntry::Separator,
            self.entry(tr(ph::EditorCommands_Delete), i::TRASH, "Delete", window, cx, |this, _, cx| this.delete(false, cx)).enabled(editable),
            self.entry(tr(v::DeleteAndCloseGap), vi::CLOSE_GAP, "Shift+Delete", window, cx, |this, _, cx| this.delete(true, cx)).enabled(editable),
        ];
        self.open_menu(e.position, entries, cx);
    }

    /// A media file from the shelf let go over the tracks.
    fn drop_media(&mut self, d: &DraggedMedia, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = self.on_tracks(at);
        let view = self.timeline.view;
        let (media, time) = (d.media, view.time(x).max(Time::ZERO));
        let placed = self.edit(cx, |p| {
            let item = p.media_item(media).cloned()?;
            p.adopt_canvas(&item);
            let kind = if item.is_visual() { TrackKind::Visual } else { TrackKind::Sound };
            let track = match layout::hit(p, &view, x, y) {
                Hit::Track(t) => Some(p.tracks[t].id),
                Hit::Clip { clip, .. } => p.find(clip).map(|(t, _)| p.tracks[t].id),
                Hit::Above | Hit::Below => None,
            };
            // On a track of the other kind, or none, it gets a new one; the first picture goes on the main track.
            let good = |t: &Id| p.track(*t).is_some_and(|t| t.kind == kind && !t.locked);
            let empty = |t: &Id| p.track(*t).is_some_and(|t| t.clips.is_empty());
            let track = track.filter(good).or_else(|| p.main_track().filter(|t| empty(t) && good(t)));
            let track = track.unwrap_or_else(|| p.add_track(kind));
            crate::window::place_media(p, media, Some((track, time)))
        });
        self.selection = placed.into_iter().collect();
        cx.notify();
    }

    pub(crate) fn render_timeline(&mut self, tall: f32, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.settle_view(layout::content_height(self.project()));
        let scroll = self.timeline.scroll.clone();
        let view = self.timeline.view;
        let project = self.project().clone();
        let mut heads = Vec::new();
        for (track, row) in project.tracks.iter().zip(layout::rows(&project)) {
            // Counted from the main track up, and the sound tracks down.
            let same = |t: &&Track| t.kind == track.kind;
            let place = project.tracks.iter().filter(same).position(|t| t.id == track.id).unwrap_or(0);
            let number = if track.kind == TrackKind::Visual { project.tracks.iter().filter(same).count() - place } else { place + 1 };
            heads.push(self.track_head(track, number, row, view.scroll_y, cx));
        }
        div()
            .flex_none()
            .h(px(tall))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(c::DEEP))
            .child(self.clip_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.timeline_wheel(e, cx)))
                    .child(
                        div()
                            .flex_none()
                            .w(px(HEADER_WIDTH))
                            .flex()
                            .flex_col()
                            .bg(hsla(c::DEEP))
                            .scaled_border_r(1.0)
                            .border_color(hsla(c::GUTTER))
                            .child(div().flex_none().h(px(RULER_HEIGHT)).bg(hsla(RULER)))
                            .child(div().relative().flex_1().min_h_0().w_full().overflow_hidden().children(heads)),
                    )
                    .child(
                        div()
                            .id("ve-tracks")
                            .flex_1()
                            .min_w_0()
                            .relative()
                            .overflow_hidden()
                            .child(timeline::surface(self, p, cx))
                            .on_drop(cx.listener(|this, d: &DraggedMedia, window, cx| this.drop_media(d, window.mouse_position(), cx)))
                            .vertical_scroll_bar(&scroll, cx),
                    ),
            )
            .child(timeline::overview(self, p, cx))
    }

    /// What to do with the clips, and how much of the timeline shows.
    fn clip_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selection.iter().any(|&id| self.project().is_editable(id));
        let trims = self.can_trim();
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
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(tool_button("ve-undo", i::UNDO, tr(ph::EditorCommands_Undo), self.history.can_undo(), false, cx.listener(|this, _, _, cx| this.undo(cx))))
                    .child(tool_button("ve-redo", i::REDO, tr(ph::EditorCommands_Redo), self.history.can_redo(), false, cx.listener(|this, _, _, cx| this.redo(cx))))
                    .child(vsep())
                    .child(tool_button("ve-split", i::SCISSORS, tr(v::Split), self.can_split(), false, cx.listener(|this, _, _, cx| this.split(cx))))
                    .child(tool_button("ve-trim-start", vi::TRIM_START, tr(v::TrimStart), trims, false, cx.listener(|this, _, _, cx| this.trim_to_playhead(Edge::Start, cx))))
                    .child(tool_button("ve-trim-end", vi::TRIM_END, tr(v::TrimEnd), trims, false, cx.listener(|this, _, _, cx| this.trim_to_playhead(Edge::End, cx))))
                    .child(vsep())
                    .child(tool_button("ve-duplicate", i::DUPLICATE, tr(im::EditorView_Duplicate), selected, false, cx.listener(|this, _, _, cx| this.duplicate(cx))))
                    .child(tool_button("ve-detach", i::AUDIO, tr(v::DetachSound), self.can_detach(), false, cx.listener(|this, _, _, cx| this.detach_sound(cx))))
                    .child(tool_button("ve-delete", i::TRASH, tr(ph::EditorCommands_Delete), selected, false, cx.listener(|this, _, _, cx| this.delete(false, cx))))
                    .child(tool_button("ve-close-gap", vi::CLOSE_GAP, tr(v::DeleteAndCloseGap), selected, false, cx.listener(|this, _, _, cx| this.delete(true, cx))))
                    .child(vsep())
                    .child(tool_button("ve-add-visual", vi::ADD_VISUAL_TRACK, tr(v::AddVisualTrack), true, false, cx.listener(|this, _, _, cx| {
                        this.edit(cx, |p| p.add_track(TrackKind::Visual));
                    })))
                    .child(tool_button("ve-add-sound", vi::ADD_SOUND_TRACK, tr(v::AddSoundTrack), true, false, cx.listener(|this, _, _, cx| {
                        this.edit(cx, |p| p.add_track(TrackKind::Sound));
                    }))),
            )
            .child(timeline::view_controls(self, cx))
    }

    fn track_head(&self, track: &Track, number: usize, (top, height): (f32, f32), scroll: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = track.id;
        let main = self.project().main_track() == Some(id);
        let visual = track.kind == TrackKind::Visual;
        let button = |name: &str, icon, tip, active, act: ClickAction| {
            div().id(SharedString::from(format!("{name}-{}", id.0))).child(tool_button("b", icon, tip, true, active, act).size(22.0, 22.0).icon_size(13.0))
        };
        let (packed, locked) = (track.packed, track.locked);
        div()
            .id(("ve-track", id.0 as usize))
            .absolute()
            .top(px(top - scroll))
            .left_0()
            .right_0()
            .h(px(height))
            .pl(px(8.0))
            .pr(px(4.0))
            .flex()
            .items_center()
            .gap(px(1.0))
            .bg(hsla(c::CHROME))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_color(hsla(if main { c::WHITE } else { c::TEXT_DIM }))
                    .when(main, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                    .child(sharex_ui::icon(if visual { i::FILM } else { i::AUDIO }, 13.0, if main { c::WHITE } else { c::TEXT_DIM }))
                    .child(number.to_string()),
            )
            .when(visual, |d| {
                d.child(button("hide", if track.hidden { vi::EYE_OFF } else { i::EYE }, tr(if track.hidden { ph::EditorCommands_Show } else { h::ImagePreviewVisibility_Hide }), track.hidden, Box::new(self.track_toggle(id, |t| t.hidden = !t.hidden, cx))))
            })
            .child(button("mute", if track.muted { i::MUTE } else { i::VOLUME }, tr(if track.muted { t::VideoPlayer_Unmute } else { t::VideoPlayer_Mute }), track.muted, Box::new(self.track_toggle(id, |t| t.muted = !t.muted, cx))))
            .child(button("lock", if track.locked { i::LOCK } else { vi::LOCK_OPEN }, tr(if track.locked { v::UnlockTrack } else { v::LockTrack }), track.locked, Box::new(self.track_toggle(id, |t| t.locked = !t.locked, cx))))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                let entries = vec![
                    this.entry(tr(v::KeepClipsTogether), vi::CLOSE_GAP, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.set_packed(id, !packed))).toggle(sharex_ui::flyout::Toggle::CheckBox(packed)).enabled(!locked),
                    this.entry(tr(mn::AccessibleName_Remove), i::TRASH, "", window, cx, move |this, _, cx| {
                        this.edit(cx, |p| p.remove_track(id));
                    })
                    .enabled(!main && !locked),
                ];
                this.open_menu(e.position, entries, cx);
            }))
    }

    fn track_toggle(&self, id: Id, set: fn(&mut Track), cx: &mut Context<Self>) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + use<> {
        let view = cx.entity().downgrade();
        move |_, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.edit(cx, |p| {
                    if let Some(t) = p.tracks.iter_mut().find(|t| t.id == id) {
                        set(t);
                    }
                });
            });
        }
    }

    pub(crate) fn paint_clips(&self, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let view = self.timeline.view;
        let mut label = None;
        for (track, (top, height)) in self.project().tracks.iter().zip(layout::rows(self.project())) {
            let row = Bounds::new(point(tracks.origin.x, tracks.origin.y + px(top - view.scroll_y)), size(tracks.size.width, px(height)));
            window.paint_quad(gpui::fill(row, hsla(LANE)));
            for (index, clip) in track.clips.iter().enumerate() {
                let (from, to) = (view.x(clip.start), view.x(clip.end()));
                if to < 0.0 || from > f32::from(tracks.size.width) {
                    continue;
                }
                // A hairline between two clips that touch.
                let place = Bounds::new(point(tracks.origin.x + px(from), row.origin.y), size(px((to - from - 1.0).max(2.0)), px(height)));
                let cut = self.cut_of(clip.id).map(|(edge, length)| (length, split_place(place, edge, px((length.seconds() * view.zoom) as f32))));
                let (kept, gone) = cut.map_or((place, None), |(_, (kept, gone))| (kept, Some(gone)));
                self.paint_clip(track, index, place, kept, gone, tracks, p, window, cx);
                label = label.or(cut.map(|(length, (_, gone))| (length, gone)));
            }
        }
        if let Some((length, gone)) = label {
            paint_cut_label(length, gone, tracks, window, cx);
        }
    }

    /// Clip `index` of `track` at `place`. While a drag cuts some of it off, that is `gone` and the rest `kept`, which
    /// is all of it otherwise.
    #[allow(clippy::too_many_arguments)]
    fn paint_clip(&self, track: &Track, index: usize, place: Bounds<Pixels>, kept: Bounds<Pixels>, gone: Option<Bounds<Pixels>>, tracks: Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App) {
        let clip = &track.clips[index];
        let media = self.project().media_of(clip);
        let kind = clip_kind(self.project(), track, clip);
        let selected = self.selection.contains(&clip.id);
        let dim = track.hidden || track.locked || (track.kind == TrackKind::Sound && (track.muted || clip.sound.muted));
        let base = clip_color(kind);
        let radius = px(3.0).min(place.size.width / 2.0);
        window.paint_quad(gpui::fill(place, hsla(base)).corner_radii(Corners::all(radius)));
        // What lies outside the window costs nothing.
        let shown = place.intersect(&tracks);
        window.with_content_mask(Some(gpui::ContentMask { bounds: shown }), |window| {
            let inner = Bounds::new(point(place.origin.x, place.origin.y + px(NAME_HEIGHT)), size(place.size.width, place.size.height - px(NAME_HEIGHT + 2.0)));
            if let Some(media) = media {
                paint_media(clip, media, track.kind, &self.previews, &self.timeline.view, inner, shown, p, window);
            }
            // How a clip comes and goes: a wedge as long as it takes.
            let zoom = self.timeline.view.zoom;
            let wedge = |length: Time| px((length.seconds() * zoom) as f32);
            let (entry, exit) = scene::transition_lengths(track, index);
            for (length, coming) in [(entry, true), (exit, false)] {
                if length <= Time::ZERO {
                    continue;
                }
                let (top, bottom) = (place.top(), place.bottom());
                let (edge, inner) = if coming { (place.left(), place.left() + wedge(length)) } else { (place.right(), place.right() - wedge(length)) };
                let mut path = gpui::PathBuilder::fill();
                path.move_to(point(edge, top));
                path.line_to(point(inner, top));
                path.line_to(point(edge, bottom));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, hsla(c::DEEP.with_alpha(0x90)));
                }
            }
            if let Some(gone) = gone {
                window.paint_quad(gpui::fill(gone, hsla(CUT)));
            }
            if kept.size.width > px(26.0) {
                let color = Rgba8::argb(0xE8FFFFFF);
                let speed = clip.source().map(|s| s.speed).filter(|s| *s != 1.0).map(|s| format!("{}×  ", sharex_core::locale::decimal_up_to(s, 2))).unwrap_or_default();
                // The name stays in sight while its clip runs out on the left.
                let x = kept.origin.x.max(tracks.origin.x) + px(7.0);
                text(format!("{speed}{}", self.clip_name(clip)), point(x, place.origin.y), NAME_HEIGHT, 11.0, hsla(color), window, cx);
            }
        });
        if dim {
            window.paint_quad(gpui::fill(place, hsla(c::DEEP.with_alpha(0x90))).corner_radii(Corners::all(radius)));
        }
        if selected {
            paint_frame(kept, radius, !track.locked, p, window);
        }
    }
}
