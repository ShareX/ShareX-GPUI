//! The project: a canvas, the media it uses, and tracks of clips. Everything the editor can undo is in here, and nothing
//! else is: the engine and the window only read it. A project is small (it names its media files, it doesn't hold them), so
//! history keeps whole copies.
//!
//! Tracks are in the order the timeline shows them, top first; a picture on a higher track covers the ones below.
//! Clips on one track are sorted and never overlap ([`Track::is_valid`]).

use crate::pointer::PointerTrack;
use crate::time::{FrameRate, Time};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

pub use sharex_media::Id;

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
        let hex = s.strip_prefix('#').filter(|h| h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(bad)?;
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
    /// From one colour to another; the angle is clockwise from straight down, in degrees.
    Gradient { from: Color, to: Color, angle: f64 },
    /// An image file that covers the canvas.
    Image { path: PathBuf },
    /// The main track's own picture, covering the canvas and blurred: the strength is from 0 to 1.
    Blur { strength: f64 },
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
    /// Where the mouse pointer was, for a recording made by ShareX. It is kept outside the project ([`crate::pointer`]).
    #[serde(skip)]
    pub pointer: Option<Arc<PointerTrack>>,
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

    /// The clip right before clip `index`, when they touch.
    pub fn before(&self, index: usize) -> Option<&Clip> {
        index.checked_sub(1).map(|i| &self.clips[i]).filter(|b| b.end() == self.clips[index].start)
    }

    /// The clip right after clip `index`, when they touch.
    pub fn after(&self, index: usize) -> Option<&Clip> {
        self.clips.get(index + 1).filter(|n| n.start == self.clips[index].end())
    }

    /// The clip playing at `time`.
    pub fn clip_at(&self, time: Time) -> Option<&Clip> {
        self.clips.iter().find(|c| c.contains(time))
    }

    /// Whether the clips are sorted, apart, not empty and after zero, and end to end when packed.
    pub fn is_valid(&self) -> bool {
        let mut end = Time::ZERO;
        self.clips.iter().all(|c| {
            let placed = if self.packed { c.start == end } else { (end..=Time::MAX).contains(&c.start) };
            if !placed || !(Time(1)..=Time::MAX).contains(&c.length) {
                return false;
            }
            end = c.end();
            end <= Time::MAX && c.has_usual_numbers() && c.source().is_none_or(|s| (Time::ZERO..=Time::MAX).contains(&s.offset) && (SPEEDS.0..=SPEEDS.1).contains(&s.speed))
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
    #[serde(default, skip_serializing_if = "is_default")]
    pub look: Look,
    #[serde(default, skip_serializing_if = "is_default")]
    pub color: Grade,
    #[serde(default, skip_serializing_if = "is_default")]
    pub pointer: PointerLook,
    /// How it comes in: from the clip right before it on its track, or from nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<Transition>,
    /// How it goes, when no clip follows right after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Transition>,
}

impl Clip {
    /// A clip with nothing set.
    pub fn new(id: Id, length: Time, content: Content) -> Self {
        Self { id, start: Time::ZERO, length, content, placement: Placement::default(), sound: Sound::default(), look: Look::default(), color: Grade::default(), pointer: PointerLook::default(), entry: None, exit: None }
    }

    pub fn end(&self) -> Time {
        self.start + self.length
    }

    pub fn contains(&self, time: Time) -> bool {
        self.start <= time && time < self.end()
    }

    /// Whether its sizes, places and lengths can be drawn and heard: none below nothing where there is no such thing, and
    /// none far beyond what the window sets.
    fn has_usual_numbers(&self) -> bool {
        const MOST: f64 = 1e6;
        let Self { placement: p, sound, look, color, pointer, .. } = self;
        let (sizes, others) = match &self.content {
            Content::Media(_) => ([0.0; 4], [0.0; 2]),
            Content::Text(t) => ([t.size, t.outline, 0.0, 0.0], [0.0; 2]),
            Content::Shape(s) => ([s.width, s.height, s.stroke, s.radius], [0.0; 2]),
            Content::Region(r) => ([r.width, r.height, r.feather, r.round], [r.strength, 0.0]),
            Content::Zoom(z) => ([z.amount, 0.0, 0.0, 0.0], [z.x, z.y]),
        };
        let sizes = sizes.into_iter().chain([p.scale, p.opacity, sound.volume, look.radius, look.border, look.shadow, pointer.size, pointer.smooth, pointer.click_volume]);
        let others = others.into_iter().chain([p.x, p.y, p.rotation, p.crop.left, p.crop.top, p.crop.right, p.crop.bottom]);
        let colors = [color.exposure, color.contrast, color.saturation, color.temperature, color.vignette];
        let ease = if let Content::Zoom(z) = &self.content { z.ease } else { Time::ZERO };
        let moves = [&self.entry, &self.exit].into_iter().flatten().map(|t| t.length);
        sizes.into_iter().all(|v| (0.0..=MOST).contains(&v))
            && others.chain(colors).all(|v| (-MOST..=MOST).contains(&v))
            && moves.chain([ease, sound.fade_in, sound.fade_out]).all(|t| (Time::ZERO..=Time::MAX).contains(&t))
    }

    /// The piece of media it plays, for a clip that has one.
    pub fn source(&self) -> Option<&MediaClip> {
        match &self.content {
            Content::Media(m) => Some(m),
            _ => None,
        }
    }

    pub fn source_mut(&mut self) -> Option<&mut MediaClip> {
        match &mut self.content {
            Content::Media(m) => Some(m),
            _ => None,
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
    Text(Text),
    Shape(Shape),
    Region(Region),
    Zoom(Zoom),
}

/// Written text. Sizes are parts of the canvas's height, so it looks the same on every canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    pub text: String,
    pub font: String,
    pub size: f64,
    pub color: Color,
    pub bold: bool,
    pub italic: bool,
    pub align: Align,
    pub outline: f64,
    pub outline_color: Color,
    pub shadow: bool,
    /// A box behind the text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<Color>,
}

impl Default for Text {
    fn default() -> Self {
        Self {
            text: String::new(),
            font: if cfg!(windows) { "Segoe UI" } else { "Inter" }.into(),
            size: 0.08,
            color: Color::WHITE,
            bold: true,
            italic: false,
            align: Align::Center,
            outline: 0.0,
            outline_color: Color::BLACK,
            shadow: true,
            background: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    #[default]
    Rectangle,
    Ellipse,
    /// A line as long as the shape is wide, from left to right.
    Line,
    Arrow,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 4] = [ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::Arrow, ShapeKind::Line];

    /// Whether it goes from one point to another rather than filling a box.
    pub fn is_line(self) -> bool {
        matches!(self, ShapeKind::Line | ShapeKind::Arrow)
    }
}

/// A drawn figure. Sizes are parts of the canvas's height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shape {
    pub kind: ShapeKind,
    pub width: f64,
    pub height: f64,
    pub stroke: f64,
    pub stroke_color: Color,
    pub fill: Color,
    /// Of a rectangle's corners.
    pub radius: f64,
    pub shadow: bool,
}

impl Shape {
    /// A shape as it is when it is added.
    pub fn new(kind: ShapeKind) -> Self {
        if kind.is_line() { Self { kind, width: 0.35, stroke: 0.012, ..Default::default() } } else { Self { kind, ..Default::default() } }
    }
}

impl Default for Shape {
    fn default() -> Self {
        Self { kind: ShapeKind::Rectangle, width: 0.5, height: 0.28, stroke: 0.009, stroke_color: Color([239, 68, 68, 255]), fill: Color([0, 0, 0, 0]), radius: 0.0, shadow: true }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionKind {
    #[default]
    Blur,
    Pixelate,
    /// Everything outside goes dark.
    Spotlight,
}

impl RegionKind {
    pub const ALL: [RegionKind; 3] = [RegionKind::Blur, RegionKind::Pixelate, RegionKind::Spotlight];
}

/// A part of the picture below that is changed. Sizes are parts of the canvas's height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Region {
    pub kind: RegionKind,
    pub width: f64,
    pub height: f64,
    /// 0 to 1.
    pub strength: f64,
    /// How soft its edge is, 0 to 1.
    pub feather: f64,
    /// How round its corners are: at 1 it is an ellipse.
    pub round: f64,
}

impl Region {
    /// A region as it is when it is added.
    pub fn new(kind: RegionKind) -> Self {
        match kind {
            RegionKind::Spotlight => Self { kind, round: 0.2, feather: 0.1, ..Default::default() },
            _ => Self { kind, ..Default::default() },
        }
    }
}

impl Default for Region {
    fn default() -> Self {
        Self { kind: RegionKind::Blur, width: 0.5, height: 0.28, strength: 0.5, feather: 0.05, round: 0.1 }
    }
}

/// Moves in on a part of everything below for as long as the clip lasts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Zoom {
    pub amount: f64,
    /// The place it moves in on, 0 to 1 across and down the canvas.
    pub x: f64,
    pub y: f64,
    /// How long it takes to move in, and out again.
    pub ease: Time,
    /// Goes along with the mouse pointer of the recording below, where there is one.
    pub follow: bool,
}

/// The least and most a zoom moves in.
pub const ZOOMS: (f64, f64) = (1.0, 8.0);

impl Default for Zoom {
    fn default() -> Self {
        Self { amount: 1.8, x: 0.5, y: 0.5, ease: Time(crate::time::TICKS * 7 / 10), follow: false }
    }
}

/// The frame of a picture. Sizes are parts of the canvas's height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub radius: f64,
    pub border: f64,
    pub border_color: Color,
    /// How dark the shadow is, 0 to 1.
    pub shadow: f64,
}

impl Default for Look {
    fn default() -> Self {
        Self { radius: 0.0, border: 0.0, border_color: Color::WHITE, shadow: 0.0 }
    }
}

/// What is drawn for the mouse pointer of a recording made by ShareX.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PointerLook {
    /// A ring spreads from every click.
    pub clicks: bool,
    pub click_color: Color,
    /// Every click is heard, also when the recording has no sound or is muted.
    pub click_sound: bool,
    /// How loud that is, 0 to 1.
    pub click_volume: f64,
    /// Draws a pointer, for a recording without one.
    pub show: bool,
    /// Its height, as a part of the canvas's height.
    pub size: f64,
    /// How much its moves are evened out, 0 to 1.
    pub smooth: f64,
}

impl Default for PointerLook {
    fn default() -> Self {
        Self { clicks: false, click_color: Color([255, 200, 40, 255]), click_sound: false, click_volume: 0.5, show: false, size: 0.045, smooth: 0.4 }
    }
}

/// Colour correction; each from -1 to 1 with nothing changed at 0, the vignette from 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grade {
    pub exposure: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub temperature: f64,
    pub vignette: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    #[default]
    Fade,
    /// Slides in over what is there.
    Slide,
    /// Pushes the clip before it out.
    Push,
    /// Is uncovered from one side.
    Wipe,
    /// Grows out of its middle.
    Grow,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 5] = [TransitionKind::Fade, TransitionKind::Slide, TransitionKind::Push, TransitionKind::Wipe, TransitionKind::Grow];
}

/// The side a transition comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    #[default]
    Right,
    Top,
    Bottom,
}

impl Side {
    pub const ALL: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];

    /// The way to that side: across and down.
    pub fn direction(self) -> (f64, f64) {
        match self {
            Side::Left => (-1.0, 0.0),
            Side::Right => (1.0, 0.0),
            Side::Top => (0.0, -1.0),
            Side::Bottom => (0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    #[serde(default, skip_serializing_if = "is_default")]
    pub from: Side,
    pub length: Time,
}

impl Default for Transition {
    fn default() -> Self {
        Self { kind: TransitionKind::Fade, from: Side::Right, length: Time(crate::time::TICKS / 2) }
    }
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
    /// Takes steady noise away: a fan, a hiss.
    pub denoise: bool,
    /// Brings quiet and loud parts to the same loudness.
    pub level: bool,
}

impl Default for Sound {
    fn default() -> Self {
        Self { volume: 1.0, muted: false, fade_in: Time::ZERO, fade_out: Time::ZERO, denoise: false, level: false }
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

    /// Whether every track is in order, every clip has its media, no two things have the same number, and no time runs over.
    pub fn is_valid(&self) -> bool {
        let mut used = HashSet::new();
        let mut ids = self.media.iter().map(|m| m.id).chain(self.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id).chain([t.id])));
        ids.all(|id| used.insert(id))
            && self.media.iter().all(|m| (Time::ZERO..=Time::MAX).contains(&m.duration))
            && self.tracks.iter().all(Track::is_valid)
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
