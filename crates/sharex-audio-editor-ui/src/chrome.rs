//! What is around the tracks: the title bar with the menus and the export, the bar with what is done most, and the status
//! bar. And the menus of the tracks.

use crate::layout::{Hit, NEAREST};
use crate::timeline::track_color;
use crate::window::AudioEditorWindow;
use gpui::{div, prelude::FluentBuilder, px, App, ClickEvent, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window};
use sharex_audio_editor::edit::{Edge, Selection};
use sharex_audio_editor::time::format_time;
use sharex_icons::{app as i, audio_editor as ai, video_editor as vi};
use sharex_l10n::{audio_editor as a, image_editor as im, main as mn, photo_editor as ph, tr, video_editor as v};
use sharex_media_ui::controls::{palette, tool_button, vsep};
use sharex_media_ui::documents::HasDocument as _;
use sharex_media_ui::frame;
use sharex_media_ui::lists::{HasLists, Lists};
use sharex_media_ui::menu_bar::{HasMenuBar, MainMenu};
use sharex_media_ui::timeline::LEAST_ZOOM;
use sharex_photo_editor_ui::chrome::tooltip_style;
use sharex_photo_editor_ui::menu_keys::{MenuBarHost, MenuBarKeyboard};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::border::ScaledBorder;
use sharex_ui::flyout::{FlyoutEntry, Toggle};
use sharex_ui::slider::Slider;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon, message_box};

const BAR_HEIGHT: f32 = 50.0;
/// From this width on the buttons of the bar have their names under them.
const NAMES_FROM: f32 = 1120.0;

impl MenuBarHost for AudioEditorWindow {
    fn menu_bar_keyboard(&mut self) -> &mut MenuBarKeyboard {
        &mut self.main_menu.keys
    }

    fn show_menu(&mut self, index: usize, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_main_menu(index, first, window, cx);
    }

    fn hide_menu(&mut self, cx: &mut Context<Self>) {
        self.close_main_menu(cx);
    }

    fn root_focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl HasLists for AudioEditorWindow {
    fn lists(&self) -> &Lists {
        &self.lists
    }

    fn lists_mut(&mut self) -> &mut Lists {
        &mut self.lists
    }
}

impl HasMenuBar for AudioEditorWindow {
    fn main_menu(&self) -> &MainMenu {
        &self.main_menu
    }

    fn main_menu_mut(&mut self) -> &mut MainMenu {
        &mut self.main_menu
    }

    fn headers() -> Vec<&'static str> {
        vec![tr(ph::EditorCommands_MenuFile), tr(ph::EditorCommands_MenuEdit), tr(v::MenuClip), tr(a::MenuTrack), tr(ph::EditorCommands_MenuView)]
    }

    fn menu_entries(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Vec<FlyoutEntry> {
        let any = !self.project().is_empty();
        let selected = !self.selection.is_none();
        let range = self.selection.range().is_some();
        match index {
            0 => vec![
                self.entry(tr(v::NewProject), "", "Ctrl+N", window, cx, |this, w, cx| this.new_project(w, cx)),
                self.entry(tr(v::OpenProject), "", "Ctrl+O", window, cx, |this, w, cx| this.browse_project(w, cx)),
                FlyoutEntry::Separator,
                self.entry(tr(ph::EditorCommands_Save), "", "Ctrl+S", window, cx, |this, w, cx| this.save(false, w, cx, |_, _, _| {})),
                self.entry(tr(im::AnnotationToolbar_SaveasEllipsis), "", "Ctrl+Shift+S", window, cx, |this, w, cx| this.save(true, w, cx, |_, _, _| {})),
                FlyoutEntry::Separator,
                self.entry(tr(a::AddAudio), "", "Ctrl+I", window, cx, |this, w, cx| this.browse_audio(w, cx)).enabled(!self.is_importing()),
                self.entry(tr(a::ExportAudio), "", "Ctrl+E", window, cx, |this, _, cx| this.open_export(cx)).enabled(any),
                FlyoutEntry::Separator,
                self.entry(tr(ph::EditorCommands_Close), "", "", window, cx, |this, w, cx| this.close(w, cx)),
            ],
            1 => vec![
                self.entry(tr(ph::EditorCommands_Undo), "", "Ctrl+Z", window, cx, |this, _, cx| this.undo(cx)).enabled(self.history.can_undo()),
                self.entry(tr(ph::EditorCommands_Redo), "", "Ctrl+Y", window, cx, |this, _, cx| this.redo(cx)).enabled(self.history.can_redo()),
                FlyoutEntry::Separator,
                self.entry(tr(ph::EditorCommands_Cut), "", "Ctrl+X", window, cx, |this, _, cx| this.cut(cx)).enabled(selected),
                self.entry(tr(ph::EditorCommands_Copy), "", "Ctrl+C", window, cx, |this, _, cx| this.copy(cx)).enabled(selected),
                self.entry(tr(ph::EditorCommands_Paste), "", "Ctrl+V", window, cx, |this, _, cx| this.paste(cx)).enabled(self.can_paste(cx)),
                self.entry(tr(im::EditorView_Duplicate), "", "Ctrl+D", window, cx, |this, _, cx| this.duplicate(cx)).enabled(selected),
                self.entry(tr(ph::EditorCommands_Delete), "", "Delete", window, cx, |this, _, cx| this.delete_usual(false, cx)).enabled(selected),
                self.entry(tr(v::DeleteAndCloseGap), "", "Shift+Delete", window, cx, |this, _, cx| this.delete(true, cx)).enabled(selected && !range),
                FlyoutEntry::Separator,
                self.entry(tr(a::KeepSelection), "", "Ctrl+T", window, cx, |this, _, cx| this.keep(cx)).enabled(range),
                self.entry(tr(a::Silence), "", "Ctrl+L", window, cx, |this, _, cx| this.silence(cx)).enabled(selected),
                self.entry(tr(a::InsertSilence), "", "", window, cx, |this, _, cx| this.insert_silence(cx)).enabled(any),
                FlyoutEntry::Separator,
                self.entry(tr(v::SelectAllClips), "", "Ctrl+A", window, cx, |this, _, cx| this.select_all(cx)).enabled(any),
            ],
            2 => self.clip_entries(window, cx),
            3 => {
                let mut entries = vec![self.entry(tr(a::AddTrack), "", "", window, cx, |this, _, cx| this.add_track(cx)), FlyoutEntry::Separator];
                entries.extend(self.track_entries(self.track.unwrap_or_default(), window, cx));
                entries
            }
            _ => vec![
                self.entry(tr(ph::EditorCommands_ZoomIn), "", "Ctrl++", window, cx, |this, _, cx| this.zoom_timeline(1.25, cx)).enabled(any),
                self.entry(tr(ph::EditorCommands_ZoomOut), "", "Ctrl+-", window, cx, |this, _, cx| this.zoom_timeline(0.8, cx)).enabled(any),
                self.entry(tr(im::ZoomPickerDropdown_ZoomtoFit), "", "Ctrl+0", window, cx, |this, _, cx| this.fit_timeline(cx)).enabled(any),
                self.entry(tr(a::ZoomToSelection), "", "Z", window, cx, |this, _, cx| this.zoom_to_selection(cx)).enabled(selected),
                FlyoutEntry::Separator,
                self.entry(tr(a::TallerTracks), "", "Alt+↑", window, cx, |this, _, cx| this.scale_tracks(1.25, cx)),
                self.entry(tr(a::ShorterTracks), "", "Alt+↓", window, cx, |this, _, cx| this.scale_tracks(0.8, cx)),
                FlyoutEntry::Separator,
                self.entry(tr(a::AddMarker), "", "M", window, cx, |this, _, cx| this.add_marker(cx)),
                self.entry(tr(ph::EditorCommands_Snap), "", "N", window, cx, |this, _, cx| this.toggle_snapping(cx)).toggle(Toggle::CheckBox(self.timeline.snapping)),
            ],
        }
    }

    fn is_covered(&self, window: &Window, cx: &App) -> bool {
        self.export.is_some() || message_box::blocks(window.window_handle(), cx)
    }

    fn is_typing(&self, _: &Window, _: &App) -> bool {
        self.renaming.is_some()
    }

    fn shortcut(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        if m.alt && !m.control && !m.platform && !m.shift {
            match e.keystroke.key.as_str() {
                "up" => self.scale_tracks(1.25, cx),
                "down" => self.scale_tracks(0.8, cx),
                _ => return false,
            }
            return true;
        }
        self.editor_key(e, window, cx)
    }
}

impl AudioEditorWindow {
    /// What can be done with the clips.
    fn clip_entries(&self, window: &Window, cx: &mut Context<Self>) -> Vec<FlyoutEntry> {
        let trims = self.can_trim();
        let selected = !self.selection.is_none();
        vec![
            self.entry(tr(v::Split), ai::SPLIT, "S", window, cx, |this, _, cx| this.split(cx)).enabled(self.can_split()),
            self.entry(tr(a::Join), ai::JOIN, "Ctrl+J", window, cx, |this, _, cx| this.join(cx)).enabled(self.can_join()),
            self.entry(tr(v::TrimStart), vi::TRIM_START, "Q", window, cx, |this, _, cx| this.trim_to_playhead(Edge::Start, cx)).enabled(trims),
            self.entry(tr(v::TrimEnd), vi::TRIM_END, "W", window, cx, |this, _, cx| this.trim_to_playhead(Edge::End, cx)).enabled(trims),
            FlyoutEntry::Separator,
            self.entry(tr(v::FadeIn), ai::FADE_IN, "", window, cx, |this, _, cx| this.fade(Edge::Start, cx)).enabled(selected),
            self.entry(tr(v::FadeOut), ai::FADE_OUT, "", window, cx, |this, _, cx| this.fade(Edge::End, cx)).enabled(selected),
            self.entry(tr(ph::AdjustmentEditor_Reverse), ai::REVERSE, "", window, cx, |this, _, cx| this.reverse(cx)).enabled(selected),
            FlyoutEntry::Separator,
            self.effects_entry(window, cx).enabled(selected || self.track.is_some()),
            self.entry(tr(a::RemoveSilences), "", "", window, cx, |this, _, cx| this.remove_silences(cx)).enabled(!self.project().is_empty()),
        ]
    }

    /// The menu of what is under the pointer: the selected range, a clip, a marker or a track.
    pub(crate) fn timeline_menu(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.timeline.bounds.get();
        let (x, y) = (f32::from(e.position.x - bounds.origin.x), f32::from(e.position.y - bounds.origin.y));
        if y < 0.0 {
            let mut entries = vec![self.entry(tr(a::AddMarker), ai::MARKER, "M", window, cx, |this, _, cx| this.add_marker(cx))];
            if let Some(id) = self.marker_at(x) {
                entries.push(self.entry(tr(a::RemoveMarker), i::TRASH, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.remove_marker(id))));
            }
            return self.open_menu(e.position, entries, cx);
        }
        let time = self.timeline.view.time(x);
        let hit = self.hit(x, y);
        let track = match hit {
            Hit::Track(t) | Hit::Clip { track: t, .. } => Some(self.project().tracks[t].id),
            Hit::Below => None,
        };
        self.track = track.or(self.track);
        let in_range = matches!(&self.selection, Selection::Range { from, to, tracks } if (*from..*to).contains(&time) && track.is_some_and(|t| tracks.contains(&t)));
        if !in_range {
            let clip = if let Hit::Clip { clip, .. } = hit { Some(clip) } else { None };
            match clip {
                Some(clip) if !self.selection.clips().contains(&clip) => self.select(Selection::Clips(vec![clip]), cx),
                Some(_) => {}
                None => self.select(Selection::None, cx),
            }
        }
        let selected = !self.selection.is_none();
        let mut entries = vec![
            self.entry(tr(ph::EditorCommands_Cut), i::SCISSORS, "Ctrl+X", window, cx, |this, _, cx| this.cut(cx)).enabled(selected),
            self.entry(tr(ph::EditorCommands_Copy), i::COPY, "Ctrl+C", window, cx, |this, _, cx| this.copy(cx)).enabled(selected),
            self.entry(tr(ph::EditorCommands_Paste), i::CLIPBOARD_PASTE, "Ctrl+V", window, cx, |this, _, cx| this.paste(cx)).enabled(self.can_paste(cx)),
            self.entry(tr(ph::EditorCommands_Delete), i::TRASH, "Delete", window, cx, |this, _, cx| this.delete_usual(false, cx)).enabled(selected),
        ];
        if in_range {
            entries.push(self.entry(tr(a::KeepSelection), ai::KEEP, "Ctrl+T", window, cx, |this, _, cx| this.keep(cx)));
        } else {
            entries.push(self.entry(tr(v::DeleteAndCloseGap), vi::CLOSE_GAP, "Shift+Delete", window, cx, |this, _, cx| this.delete(true, cx)).enabled(selected));
        }
        entries.push(self.entry(tr(a::Silence), ai::SILENCE, "Ctrl+L", window, cx, |this, _, cx| this.silence(cx)).enabled(selected));
        entries.push(FlyoutEntry::Separator);
        entries.extend(self.clip_entries(window, cx));
        self.open_menu(e.position, entries, cx);
    }

    /// The title bar with the menus, the project's name and the export.
    pub(crate) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = self.project().is_empty();
        let p = palette(cx);
        let menus = self.menu_bar(window, cx);
        let name = format!("{}{}", self.name(), if self.is_saved() { "" } else { "*" });
        let export = frame::main_button("ae-export", tr(ph::EditorCommands_Export), i::AUDIO, !empty, &p)
            .mr(px(10.0))
            .when(!empty, |d| d.on_click(cx.listener(|this, _, _, cx| this.open_export(cx))));
        frame::title_bar(self.services.title_icon.as_ref(), menus.into_any_element(), name, export.into_any_element(), Self::close, window, cx)
    }

    /// What is done most, with names, so that nobody has to learn the signs. It works on what is selected.
    pub(crate) fn action_bar(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let named = width >= NAMES_FROM;
        let selected = !self.selection.is_none();
        let range = self.selection.range().is_some();
        let any = !self.project().is_empty();
        let button = |id: &'static str, sign: &'static str, name: &'static str, tip: &'static str, keys: &'static str, enabled: bool, act: fn(&mut Self, &mut Window, &mut Context<Self>), cx: &mut Context<Self>| {
            let tip = if keys.is_empty() { tip.to_owned() } else { format!("{tip} ({})", sharex_ui::keys::shortcut_text(keys)) };
            let color = if enabled { c::TEXT } else { c::TEXT_DISABLED };
            let button = sharex_ui::a11y::button(div().id(id).debug_selector(move || id.into()), name)
                .flex_none()
                .h(px(42.0))
                .min_w(px(if named { 50.0 } else { 34.0 }))
                .px(px(6.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .rounded(px(4.0))
                .text_color(hsla(color))
                .child(icon(sign, 18.0, color))
                .when(named, |d| d.child(div().text_size(px(10.5)).line_height(px(12.0)).whitespace_nowrap().child(name)))
                .when(enabled, |d| d.hover(|s| s.bg(hsla(c::HOVER))).active(|s| s.bg(hsla(c::PRESSED))))
                .tip_styled(tip, tooltip_style());
            let button = sharex_ui::focus::tab_stop(button, enabled, &palette(cx));
            if enabled { button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| act(this, window, cx))) } else { button }
        };
        let gap = || div().px(px(3.0)).child(vsep());
        div()
            .flex_none()
            .h(px(BAR_HEIGHT))
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .bg(hsla(c::CHROME))
            .scaled_border_t(1.0)
            .border_color(hsla(c::GUTTER))
            .child(
                div()
                    .flex()
                    .flex_shrink(1.0)
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(px(1.0))
                    .child(button("ae-undo", i::UNDO, tr(ph::EditorCommands_Undo), tr(ph::EditorCommands_Undo), "Ctrl+Z", self.history.can_undo(), |this, _, cx| this.undo(cx), cx))
                    .child(button("ae-redo", i::REDO, tr(ph::EditorCommands_Redo), tr(ph::EditorCommands_Redo), "Ctrl+Y", self.history.can_redo(), |this, _, cx| this.redo(cx), cx))
                    .child(gap())
                    .child(button("ae-cut", i::SCISSORS, tr(ph::EditorCommands_Cut), tr(ph::EditorCommands_Cut), "Ctrl+X", selected, |this, _, cx| this.cut(cx), cx))
                    .child(button("ae-copy", i::COPY, tr(ph::EditorCommands_Copy), tr(ph::EditorCommands_Copy), "Ctrl+C", selected, |this, _, cx| this.copy(cx), cx))
                    .child(button("ae-paste", i::CLIPBOARD_PASTE, tr(ph::EditorCommands_Paste), tr(ph::EditorCommands_Paste), "Ctrl+V", self.can_paste(cx), |this, _, cx| this.paste(cx), cx))
                    .child(button("ae-delete", i::TRASH, tr(ph::EditorCommands_Delete), tr(ph::EditorCommands_Delete), "Delete", selected, |this, _, cx| this.delete_usual(false, cx), cx))
                    .child(gap())
                    .child(button("ae-keep", ai::KEEP, tr(ph::EditorCommands_Trim), tr(a::KeepSelection), "Ctrl+T", range, |this, _, cx| this.keep(cx), cx))
                    .child(button("ae-silence", ai::SILENCE, tr(a::Silence), tr(a::Silence), "Ctrl+L", selected, |this, _, cx| this.silence(cx), cx))
                    .child(button("ae-split", ai::SPLIT, tr(v::Split), tr(v::Split), "S", self.can_split(), |this, _, cx| this.split(cx), cx))
                    .child(gap())
                    .child(button("ae-fade-in", ai::FADE_IN, tr(v::FadeIn), tr(v::FadeIn), "", selected, |this, _, cx| this.fade(Edge::Start, cx), cx))
                    .child(button("ae-fade-out", ai::FADE_OUT, tr(v::FadeOut), tr(v::FadeOut), "", selected, |this, _, cx| this.fade(Edge::End, cx), cx))
                    .child(gap())
                    .child(button("ae-effects", i::SLIDERS, tr(mn::TaskSettingsWindow_Effects), tr(a::AddEffect), "", any, |this, window, cx| this.effects_menu(window.mouse_position(), window, cx), cx)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(tool_button("ae-marker", ai::MARKER, tr(a::AddMarker), any, false, cx.listener(|this, _, _, cx| this.add_marker(cx))))
                    .child(tool_button("ae-snap", vi::MAGNET, tr(ph::EditorCommands_Snap), true, self.timeline.snapping, cx.listener(|this, _, _, cx| this.toggle_snapping(cx))))
                    .child(vsep())
                    .child(tool_button("ae-zoom-fit", i::MOVE_HORIZONTAL, tr(im::ZoomPickerDropdown_ZoomtoFit), any, false, cx.listener(|this, _, _, cx| this.fit_timeline(cx))))
                    .child(tool_button("ae-zoom-out", i::MINUS, tr(ph::EditorCommands_ZoomOut), any, false, cx.listener(|this, _, _, cx| this.zoom_timeline(0.8, cx))).icon_size(13.0))
                    .child(
                        // By doublings, as the eye takes it.
                        Slider::new("ae-zoom", self.timeline.view.zoom.log2() as f32, LEAST_ZOOM.log2() as f32, NEAREST.log2() as f32).compact().step(0.0).small_change(0.25).large_change(1.0).width(110.0).name(tr(v::Zoom)).on_change(
                            sharex_ui::fields::by_value(cx, |this: &mut Self, value: f32, _, cx| {
                                let factor = f64::from(value).exp2() / this.timeline.view.zoom;
                                this.zoom_timeline(factor, cx);
                            }),
                        ),
                    )
                    .child(tool_button("ae-zoom-in", i::PLUS, tr(ph::EditorCommands_ZoomIn), any, false, cx.listener(|this, _, _, cx| this.zoom_timeline(1.25, cx))).icon_size(13.0)),
            )
    }

    /// The project's length and rate, and what the mouse and the keys do now.
    pub(crate) fn status_bar(&self) -> impl IntoElement + use<> {
        let project = self.project();
        frame::status_bar(
            vec![format!("{}: {}", tr(v::Duration), format_time(project.duration())), tr(a::Hertz).replace("{0}", &project.rate.to_string())],
            tr(if self.selection.range().is_some() { a::StatusHintRange } else { a::StatusHint }),
        )
    }

    /// The squares to choose a track's colour from.
    pub(crate) fn color_squares(&self, id: sharex_audio_editor::model::Id, now: u8, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div().flex().gap(px(5.0)).children((0..sharex_audio_editor::model::COLORS).map(|n| {
            sharex_ui::a11y::button(div().id(("ae-color", usize::from(n))), format!("{} {}", tr(sharex_l10n::image_effects::ImageEffectProperty_Color), n + 1))
                .size(px(16.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .bg(hsla(track_color(n)))
                .when(n == now, |d| d.scaled_border(2.0).border_color(hsla(c::WHITE)))
                .on_click(cx.listener(move |this, _, _, cx| this.change_track(id, cx, |t| t.color = n)))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_has_an_access_key_of_its_own() {
        use sharex_photo_editor_ui::chrome::access_text;
        let headers = AudioEditorWindow::headers();
        let mut keys: Vec<_> = headers.iter().map(|h| access_text(h)).map(|(text, at)| text.chars().nth(at.expect("an access key")).unwrap().to_lowercase().to_string()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), headers.len());
    }
}
