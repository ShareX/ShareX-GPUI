//! Recording: what is recorded, where it goes, and the menu that chooses the devices. What comes in is shown on a track
//! under the others, and becomes one of them when it ends.

use crate::window::AudioEditorWindow;
use gpui::{Context, MouseDownEvent, Pixels, Point, RenderImage, Window};
use sharex_audio_editor::edit::Selection;
use sharex_audio_editor::library::Sound;
use sharex_audio_editor::model::{Clip, Id, Project, Source};
use sharex_audio_editor::recorder::{self, Phase, Recorder};
use sharex_audio_editor::time::{Time, TICKS};
use sharex_icons::app as i;
use sharex_l10n::{audio_editor as a, helpers as h, main as mn, tr};
use sharex_media_ui::documents::HasDocument as _;
use sharex_media_ui::lists::HasLists as _;
use sharex_ui::flyout::{FlyoutEntry, Toggle};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Recording {
    recorder: Recorder,
    /// Where it goes on the timeline.
    at: Time,
    /// Whether the other tracks play along, and how much was recorded before they were heard at `at`: that is left out, so
    /// what was played to them is in time with them.
    along: bool,
    lead_in: Option<Time>,
    started: bool,
    /// Whether the player starts again at the end, which it doesn't while this goes on.
    looping: bool,
    pub image: RefCell<Option<Arc<RenderImage>>>,
}

impl AudioEditorWindow {
    pub(crate) fn toggle_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recording.is_some() {
            return self.stop_recording(cx);
        }
        self.start_recording(window, cx);
    }

    /// Ends the recording. It comes onto the timeline as soon as its file is whole.
    pub(crate) fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(recording) = &self.recording {
            recording.recorder.stop();
            self.player.pause();
            cx.notify();
        }
    }

    fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.record_sources.microphone && !self.record_sources.system_audio {
            return self.record_menu(window.mouse_position(), window, cx);
        }
        self.player.pause();
        let at = self.player.position();
        let folder = self.services.recordings_folder.clone().or_else(|| self.services.default_folder.clone()).unwrap_or_else(std::env::temp_dir);
        let name = format!("{} {}", tr(mn::TaskSettingsWindow_Recording), chrono::Local::now().format("%Y-%m-%d %H-%M-%S"));
        self.begin(Recorder::start(self.record_sources.clone(), free_path(folder, &name), tr(mn::TaskSettingsWindow_Recording), || {}), at, cx);
    }

    pub(crate) fn begin(&mut self, recorder: Recorder, at: Time, cx: &mut Context<Self>) {
        // What the computer plays would be recorded again.
        let along = self.play_along && !self.record_sources.system_audio && at < self.project().duration();
        self.select(Selection::None, cx);
        let looping = self.player.is_looping();
        self.player.set_looping(false);
        self.recording = Some(Recording { recorder, at, along, lead_in: None, started: false, looping, image: RefCell::default() });
    }

    /// The recording is over: the player is the user's again.
    fn take_recording(&mut self) -> Option<Recording> {
        let recording = self.recording.take()?;
        self.player.pause();
        self.player.set_looping(recording.looping);
        self.sync_range();
        Some(recording)
    }

    /// Follows the recording, as often as the window is drawn.
    pub(crate) fn poll_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else { return };
        match recording.recorder.phase() {
            Phase::Starting => {}
            Phase::Running(since) => {
                if !std::mem::replace(&mut recording.started, true) && recording.along {
                    self.player.seek(recording.at);
                    self.player.play();
                }
                if recording.along && recording.lead_in.is_none() && self.player.is_heard() {
                    let played = self.player.position() - recording.at;
                    recording.lead_in = Some((Time::from_seconds(since.elapsed().as_secs_f64()) - played).max(Time::ZERO));
                }
            }
            Phase::Done(source, reason) => {
                self.finish_recording(source, cx);
                if let Some(reason) = reason {
                    self.show_error(tr(a::RecordingStopped).replace("{0}", &reason), window, cx);
                }
            }
            Phase::Failed(e) => {
                self.take_recording();
                self.show_error(tr(a::RecordingFailed).replace("{0}", &e), window, cx);
            }
        }
    }

    fn finish_recording(&mut self, source: Source, cx: &mut Context<Self>) {
        let Some(recording) = self.take_recording() else { return };
        let first = self.project().sources.is_empty();
        let rate = if first { recorder::RATE } else { self.project().rate };
        // Its sound is here already.
        if rate == recorder::RATE {
            self.library.insert(&source.path, rate, recording.recorder.sound().clone());
        }
        self.timeline.fit_next |= self.project().is_empty();
        let made = self.edit(cx, |p| {
            if first {
                p.set_rate(rate);
            }
            add_recording(p, source, recording.at, recording.lead_in.unwrap_or_default())
        });
        if let Some((track, clip)) = made {
            self.track = Some(track);
            self.select(Selection::Clips(vec![clip]), cx);
        }
        self.seek(recording.at, cx);
    }

    /// Where the recording that goes on has come to.
    pub(crate) fn recording_end(&self) -> Time {
        self.recorded_so_far().map_or_else(|| self.recording.as_ref().map_or(Time::ZERO, |r| r.at), |(clip, ..)| clip.end())
    }

    /// The recording that goes on as a clip, and what it takes to draw that.
    pub(crate) fn recorded_so_far(&self) -> Option<(Clip, Project, Arc<Sound>)> {
        let recording = self.recording.as_ref()?;
        let sound = recording.recorder.sound().clone();
        let lead_in = recording.lead_in.unwrap_or_default();
        let length = Time(sound.frames() * (TICKS / i64::from(recorder::RATE))) - lead_in;
        let mut project = Project::default();
        project.rate = recorder::RATE;
        (length > Time::ZERO).then(|| (Clip { start: project.snap(recording.at), offset: project.snap(lead_in), ..Clip::new(Id(0), Id(0), length) }, project, sound))
    }

    /// How loud the recording that goes on is.
    pub(crate) fn recording_level(&self) -> Option<[f32; 2]> {
        self.recording.as_ref().map(|r| r.recorder.level())
    }

    /// The menu that chooses what is recorded.
    pub(crate) fn record_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let sources = self.record_sources.clone();
        let mut entries = vec![self.entry(tr(mn::ScreenRecorderBar_Microphone), "", "", window, cx, |this, _, _| this.record_sources.microphone ^= true).toggle(Toggle::CheckBox(sources.microphone))];
        if recorder::can_record_system_audio() {
            entries.push(self.entry(tr(mn::ScreenRecorderBar_SystemAudio), "", "", window, cx, |this, _, _| this.record_sources.system_audio ^= true).toggle(Toggle::CheckBox(sources.system_audio)));
        }
        entries.push(self.entry(tr(a::PlayWhileRecording), "", "", window, cx, |this, _, _| this.play_along ^= true).toggle(Toggle::CheckBox(self.play_along)).enabled(!sources.system_audio));
        // Which microphone, when there is a choice.
        let microphones = sharex_record::list_microphones().inspect_err(|e| log::warn!("the microphones can't be listed: {e:#}")).unwrap_or_default();
        if microphones.len() > 1 {
            entries.push(FlyoutEntry::Separator);
            entries.push(self.entry(tr(h::PNGBitDepth_Default), i::MICROPHONE, "", window, cx, |this, _, _| this.record_sources.microphone_id = None).toggle(Toggle::Radio(sources.microphone_id.is_none())));
            for microphone in microphones {
                let on = sources.microphone_id.as_ref() == Some(&microphone.id);
                let id = microphone.id;
                entries.push(
                    self.entry(microphone.name, i::MICROPHONE, "", window, cx, move |this, _, _| {
                        this.record_sources.microphone_id = Some(id.clone());
                        this.record_sources.microphone = true;
                    })
                    .toggle(Toggle::Radio(on)),
                );
            }
        }
        self.open_menu(at, entries, cx);
    }

    pub(crate) fn record_menu_at(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.record_menu(e.position, window, cx);
    }
}

/// Puts a recording on a track of its own, without what was recorded before the others were heard.
fn add_recording(p: &mut Project, source: Source, at: Time, lead_in: Time) -> Option<(Id, Id)> {
    let name = source.name();
    let source = p.add_source(source);
    let empty = p.tracks.iter().find(|t| t.clips.is_empty()).map(|t| t.id);
    let track = empty.unwrap_or_else(|| p.add_track(String::new()));
    if let Some(track) = p.track_mut(track).filter(|t| t.name.is_empty()) {
        track.name = name;
    }
    let mut clip = p.new_clip(source)?;
    let id = clip.id;
    let lead_in = p.snap(lead_in);
    if lead_in < clip.length {
        clip.offset = lead_in;
        clip.length -= lead_in;
    }
    p.insert(track, clip, at)?;
    Some((track, id))
}

/// A file in `folder` that isn't there yet.
fn free_path(folder: PathBuf, name: &str) -> PathBuf {
    let numbered = |n: u32| folder.join(if n == 1 { format!("{name}.{}", recorder::EXTENSION) } else { format!("{name} ({n}).{}", recorder::EXTENSION) });
    (1..).map(numbered).find(|p| !p.exists()).unwrap_or_else(|| numbered(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_starts_with_what_was_heard() {
        let s = Time::from_seconds;
        let mut p = Project::default();
        let source = Source { id: Id(0), path: "Recording.flac".into(), duration: s(5.0), channels: 2 };
        let (track, clip) = add_recording(&mut p, source, s(2.0), s(0.25)).unwrap();
        let c = p.clip(clip).unwrap();
        assert_eq!((c.start, c.offset, c.length), (s(2.0), s(0.25), s(4.75)));
        assert_eq!(p.track(track).unwrap().name, "Recording");
        assert!(p.is_valid());
    }

    #[test]
    fn a_file_that_is_there_is_not_written_over() {
        let folder = sharex_test_support::temp_dir("audio-free-path");
        assert_eq!(free_path(folder.clone(), "a"), folder.join("a.flac"));
        std::fs::write(folder.join("a.flac"), "").unwrap();
        assert_eq!(free_path(folder.clone(), "a"), folder.join("a (2).flac"));
    }
}
