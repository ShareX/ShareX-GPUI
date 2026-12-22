//! The project: a canvas, the media it uses, and tracks of clips. Everything the editor can undo is in here, and nothing
//! else is: the engine and the window only read it. A project is small (it names its media files, it doesn't hold them), so
//! history keeps whole copies.
//!
//! Tracks are in the order the timeline shows them, top first; a picture on a higher track covers the ones below.
//! Clips on one track are sorted and never overlap ([`Track::is_valid`]).

use crate::time::{FrameRate, Time};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Names a media item, track or clip for the life of the project; never given out twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Id(pub u64);

/// A straight-alpha sRGB colour, `#RRGGBBAA` in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 4]);

impl Color {
    pub const BLACK: Color = Color([0, 0, 0, 255]);
    pub const WHITE: Color = Color([255, 255, 255, 255]);

    /// Red, green, blue and alpha from 0 to 1.
    pub fn to_f32(self) -> [f32; 4] {
        self.0.map(|c| f32::from(c) / 255.0)
    }
}

impl TryFrom<String> for Color {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        let bad = || format!("{s:?} is not a colour");
        let hex = s.strip_prefix('#').filter(|h| h.len() == 8 && h.is_ascii()).ok_or_else(bad)?;
        u32::from_str_radix(hex, 16).map(|v| Color(v.to_be_bytes())).map_err(|_| bad())
    }
}

impl From<Color> for String {
    fn from(c: Color) -> String {
        format!("#{:08X}", u32::from_be_bytes(c.0))
    }
}

/// What lies behind every clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    Color(Color),
}

/// The picture being made: its size, frame rate and backdrop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rate: FrameRate,
    pub backdrop: Backdrop,
}

impl Canvas {
    /// The largest side a canvas can have: what every GPU can draw.
    pub const MAX_SIDE: u32 = 8192;

    /// `width` x `height` made even, which video formats need, and within what can be drawn.
    pub fn fit_size(width: u32, height: u32) -> (u32, u32) {
        let side = |v: u32| (v.clamp(16, Self::MAX_SIDE) + 1) & !1;
        (side(width), side(height))
    }
}

impl Default for Canvas {
    fn default() -> Self {
        Self { width: 1920, height: 1080, rate: FrameRate::FPS_30, backdrop: Backdrop::Color(Color::BLACK) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

/// A file the project uses, with what the editor needs to know about it without opening it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub id: Id,
    pub path: PathBuf,
    pub kind: MediaKind,
    /// Upright, with square pixels.
    #[serde(default, skip_serializing_if = "is_default")]
    pub width: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub height: u32,
    /// Zero for an image, which lasts as long as its clip.
    #[serde(default, skip_serializing_if = "is_default")]
    pub duration: Time,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<FrameRate>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub has_audio: bool,
}

impl Media {
    /// The file's name, as the editor shows it.
    pub fn name(&self) -> String {
        self.path.file_name().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }

    pub fn is_visual(&self) -> bool {
        self.kind != MediaKind::Audio
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// Pictures, with the sound of its videos.
    Visual,
    /// Sound only.
    Sound,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub kind: TrackKind,
    /// Its clips stay end to end from the start: an edit moves the later ones up or back.
    #[serde(default, skip_serializing_if = "is_default")]
    pub packed: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub locked: bool,
    #[serde(default)]
    pub clips: Vec<Clip>,
}

impl Track {
    pub fn end(&self) -> Time {
        self.clips.last().map_or(Time::ZERO, Clip::end)
    }

    /// The clip playing at `time`.
    pub fn clip_at(&self, time: Time) -> Option<&Clip> {
        self.clips.iter().find(|c| c.contains(time))
    }

    /// Whether the clips are sorted, apart, not empty and after zero, and end to end when packed.
    pub fn is_valid(&self) -> bool {
        let mut end = Time::ZERO;
        self.clips.iter().all(|c| {
            let ok = c.length > Time::ZERO && if self.packed { c.start == end } else { c.start >= end };
            end = c.end();
            ok
        })
    }
}

/// Something on the timeline, from `start` for `length`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub start: Time,
    pub length: Time,
    pub content: Content,
    #[serde(default, skip_serializing_if = "is_default")]
    pub placement: Placement,
    #[serde(default, skip_serializing_if = "is_default")]
    pub sound: Sound,
}

impl Clip {
    pub fn end(&self) -> Time {
        self.start + self.length
    }

    pub fn contains(&self, time: Time) -> bool {
        self.start <= time && time < self.end()
    }

    /// The piece of media it plays, for a clip that has one.
    pub fn source(&self) -> Option<&MediaClip> {
        match &self.content {
            Content::Media(m) => Some(m),
        }
    }

    pub fn source_mut(&mut self) -> Option<&mut MediaClip> {
        match &mut self.content {
            Content::Media(m) => Some(m),
        }
    }

    pub fn media(&self) -> Option<Id> {
        self.source().map(|m| m.media)
    }

    /// Where in its media the clip is at timeline `time`.
    pub fn source_time(&self, time: Time) -> Time {
        self.source().map_or(Time::ZERO, |m| m.offset + (time - self.start).scale(m.speed))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Media(MediaClip),
}

/// A piece of a media file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaClip {
    pub media: Id,
    /// The time in the media at the clip's start.
    #[serde(default, skip_serializing_if = "is_default")]
    pub offset: Time,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f64,
}

/// The slowest and fastest a clip plays.
pub const SPEEDS: (f64, f64) = (0.1, 16.0);

/// Where a picture goes on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    /// The middle's distance from the canvas's middle, in canvas widths and heights.
    pub x: f64,
    pub y: f64,
    /// 1 is as large as fits the canvas whole.
    pub scale: f64,
    /// Clockwise, in degrees.
    pub rotation: f64,
    pub opacity: f64,
    pub flip_x: bool,
    pub flip_y: bool,
    pub crop: Insets,
}

impl Default for Placement {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, opacity: 1.0, flip_x: false, flip_y: false, crop: Insets::default() }
    }
}

/// How much is cut off each side, as a part of the whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Insets {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Insets {
    /// The least of a side that a crop leaves.
    const LEAST: f64 = 0.02;

    /// Kept from crossing over.
    pub fn valid(self) -> Self {
        let pair = |a: f64, b: f64| {
            let a = a.clamp(0.0, 1.0 - Self::LEAST);
            (a, b.clamp(0.0, 1.0 - Self::LEAST - a))
        };
        let ((left, right), (top, bottom)) = (pair(self.left, self.right), pair(self.top, self.bottom));
        Self { left, top, right, bottom }
    }
}

/// How a clip sounds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    /// 1 is the media's own loudness.
    pub volume: f64,
    pub muted: bool,
    pub fade_in: Time,
    pub fade_out: Time,
}

impl Default for Sound {
    fn default() -> Self {
        Self { volume: 1.0, muted: false, fade_in: Time::ZERO, fade_out: Time::ZERO }
    }
}

/// The loudest a clip can be made.
pub const MAX_VOLUME: f64 = 4.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub canvas: Canvas,
    #[serde(default)]
    pub media: Vec<Media>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// The last number given to an [`Id`].
    #[serde(default)]
    pub last_id: u64,
}

impl Default for Project {
    /// A packed main track and an empty canvas.
    fn default() -> Self {
        let mut project = Self { canvas: Canvas::default(), media: Vec::new(), tracks: Vec::new(), last_id: 0 };
        let id = project.new_id();
        project.tracks.push(Track { id, kind: TrackKind::Visual, packed: true, hidden: false, muted: false, locked: false, clips: Vec::new() });
        project
    }
}

impl Project {
    pub fn new_id(&mut self) -> Id {
        self.last_id += 1;
        Id(self.last_id)
    }

    /// When the last clip ends.
    pub fn duration(&self) -> Time {
        self.tracks.iter().map(Track::end).max().unwrap_or_default()
    }

    pub fn media_item(&self, id: Id) -> Option<&Media> {
        self.media.iter().find(|m| m.id == id)
    }

    /// The media a clip plays.
    pub fn media_of(&self, clip: &Clip) -> Option<&Media> {
        self.media_item(clip.media()?)
    }

    pub fn track(&self, id: Id) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    /// The track and clip numbers of a clip.
    pub fn find(&self, clip: Id) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(t, track)| track.clips.iter().position(|c| c.id == clip).map(|c| (t, c)))
    }

    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.find(id).map(|(t, c)| &self.tracks[t].clips[c])
    }

    pub fn clip_mut(&mut self, id: Id) -> Option<&mut Clip> {
        self.find(id).map(|(t, c)| &mut self.tracks[t].clips[c])
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.iter().all(|t| t.clips.is_empty())
    }

    /// Whether every track is in order and every clip has its media.
    pub fn is_valid(&self) -> bool {
        self.tracks.iter().all(Track::is_valid)
            && self.tracks.iter().flat_map(|t| &t.clips).all(|c| c.media().is_none_or(|m| self.media_item(m).is_some()))
    }
}

pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn one() -> f64 {
    1.0
}

fn is_one(v: &f64) -> bool {
    *v == 1.0
}
