//! The edits a user makes to a project. Each one leaves the project valid, says whether it changed anything, and keeps
//! away from locked tracks.
//!
//! On a packed track an edit closes the gap it leaves or makes the room it needs, and what is on the other tracks moves
//! with the clips it was over ([`Project::shift`]).

use crate::model::{Clip, Content, Id, Media, MediaClip, MediaKind, Project, Track, TrackKind, Transition, SPEEDS};
use crate::time::Time;

/// How long an image stays when it is added.
pub const IMAGE_LENGTH: Time = Time(5 * crate::time::TICKS);

/// Which end of a clip is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

impl Project {
    /// The shortest a clip can be: one frame.
    pub fn shortest(&self) -> Time {
        self.canvas.rate.frame()
    }

    /// Adds a file to the project's media, or gives the one that is there already.
    pub fn add_media(&mut self, mut media: Media) -> Id {
        if let Some(there) = self.media.iter().find(|m| m.path == media.path) {
            return there.id;
        }
        media.id = self.new_id();
        let id = media.id;
        self.media.push(media);
        id
    }

    /// Takes a file out of the project, with its clips.
    pub fn remove_media(&mut self, id: Id) {
        let clips: Vec<Id> = self.tracks.iter().filter(|t| !t.locked).flat_map(|t| &t.clips).filter(|c| c.media() == Some(id)).map(|c| c.id).collect();
        self.delete(&clips);
        if !self.tracks.iter().flat_map(|t| &t.clips).any(|c| c.media() == Some(id)) {
            self.media.retain(|m| m.id != id);
        }
    }

    /// The main track: the lowest one for pictures.
    pub fn main_track(&self) -> Option<Id> {
        self.tracks.iter().rev().find(|t| t.kind == TrackKind::Visual).map(|t| t.id)
    }

    /// Adds a track: one for pictures above the others, one for sound below them.
    pub fn add_track(&mut self, kind: TrackKind) -> Id {
        let id = self.new_id();
        let track = Track { id, kind, packed: false, hidden: false, muted: false, locked: false, clips: Vec::new() };
        match kind {
            TrackKind::Visual => self.tracks.insert(0, track),
            TrackKind::Sound => self.tracks.push(track),
        }
        id
    }

    /// Takes away a track and its clips. The main track stays.
    pub fn remove_track(&mut self, id: Id) -> bool {
        let keep = self.main_track() == Some(id) || self.track(id).is_none_or(|t| t.locked);
        if !keep {
            self.tracks.retain(|t| t.id != id);
        }
        !keep
    }

    /// A clip of the whole of `media`, not on any track yet.
    pub fn new_clip(&mut self, media: Id) -> Option<Clip> {
        let item = self.media_item(media)?;
        let length = if item.kind == MediaKind::Image { IMAGE_LENGTH } else { self.canvas.rate.snap(item.duration) }.max(self.shortest());
        let id = self.new_id();
        Some(Clip::new(id, length, Content::Media(MediaClip { media, offset: Time::ZERO, speed: 1.0 })))
    }

    /// How long text, a shape or an effect stays when it is added.
    pub const ADDED_LENGTH: Time = Time(3 * crate::time::TICKS);

    /// Puts text, a shape or an effect at `time` on the topmost unlocked track that has room there, above the main one; on a
    /// new track when none has.
    pub fn add_content(&mut self, content: Content, time: Time) -> Id {
        let id = self.new_id();
        let mut clip = Clip::new(id, Self::ADDED_LENGTH, content);
        clip.start = self.canvas.rate.snap(time.max(Time::ZERO));
        // It ends with the video rather than going on over nothing, unless hardly anything of it would be left.
        let left = self.duration() - clip.start;
        if left > Time(crate::time::TICKS / 2) {
            clip.length = clip.length.min(left);
        }
        // Text and shapes come and go softly.
        if matches!(clip.content, Content::Text(_) | Content::Shape(_)) {
            let soft = Transition { length: Time(crate::time::TICKS / 4), ..Default::default() };
            (clip.entry, clip.exit) = (Some(soft), Some(soft));
        }
        let main = self.main_track();
        let free = |t: &Track| t.kind == TrackKind::Visual && !t.packed && !t.locked && !t.hidden && Some(t.id) != main && t.clips.iter().all(|c| c.end() <= clip.start || c.start >= clip.end());
        let track = match self.tracks.iter().position(free) {
            Some(t) => t,
            None => {
                self.add_track(TrackKind::Visual);
                0
            }
        };
        let at = self.tracks[track].clips.partition_point(|c| c.start < clip.start);
        self.tracks[track].clips.insert(at, clip);
        id
    }

    /// Puts zooms on a track of their own where the recordings on the timeline were clicked ([`Self::click_zooms`]). Gives
    /// the new ones.
    pub fn add_click_zooms(&mut self, amount: f64) -> Vec<Id> {
        let zooms = self.click_zooms(amount);
        if zooms.is_empty() {
            return Vec::new();
        }
        self.add_track(TrackKind::Visual);
        let mut made = Vec::new();
        for (start, end, (x, y)) in zooms {
            let id = self.new_id();
            let zoom = crate::model::Zoom { amount, x, y, follow: true, ..Default::default() };
            // A new track for pictures is the first.
            self.tracks[0].clips.push(Clip { start, ..Clip::new(id, end - start, Content::Zoom(zoom)) });
            made.push(id);
        }
        made
    }

    /// The zooms that the clicks of the recordings call for: when each starts and ends, and the place on the canvas it is
    /// for. Clicks near each other share one. Zooms that are there stay, and there is none where one is.
    pub fn click_zooms(&self, amount: f64) -> Vec<(Time, Time, (f64, f64))> {
        /// What a zoom shows before its first click and after its last, and the longest wait between two clicks of one.
        const BEFORE: f64 = 0.9;
        const AFTER: f64 = 1.6;
        const WAIT: f64 = 3.0;
        let mut clicks: Vec<(f64, (f64, f64))> = Vec::new();
        for clip in self.tracks.iter().filter(|t| t.kind == TrackKind::Visual && !t.hidden).flat_map(|t| &t.clips) {
            let Some(track) = self.media_of(clip).and_then(|m| m.pointer.clone()) else { continue };
            let speed = clip.source().map_or(1.0, |s| s.speed);
            for (at, point) in track.clicks_between(clip.source_time(clip.start), clip.source_time(clip.end())) {
                if let Some(on_canvas) = crate::scene::media_point(self, clip, point) {
                    let time = clip.start.seconds() + (at - clip.source_time(clip.start)).seconds() / speed;
                    clicks.push((time, on_canvas));
                }
            }
        }
        clicks.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Clicks that follow soon and all fit in one zoom.
        let mut groups: Vec<Vec<(f64, (f64, f64))>> = Vec::new();
        for click in clicks {
            let fits = groups.last().is_some_and(|g| {
                let spread = |of: fn(&(f64, f64)) -> f64| {
                    let all = || g.iter().map(|c| of(&c.1)).chain([of(&click.1)]);
                    all().fold(f64::MIN, f64::max) - all().fold(f64::MAX, f64::min)
                };
                let room = 0.8 / amount;
                click.0 - g[g.len() - 1].0 <= WAIT && spread(|p| p.0) <= room && spread(|p| p.1) <= room
            });
            match groups.last_mut().filter(|_| fits) {
                Some(group) => group.push(click),
                None => groups.push(vec![click]),
            }
        }
        let end = self.duration().seconds();
        let taken: Vec<(Time, Time)> = self.tracks.iter().flat_map(|t| &t.clips).filter(|c| matches!(c.content, Content::Zoom(_))).map(|c| (c.start, c.end())).collect();
        let mut spans: Vec<(Time, Time, (f64, f64))> = Vec::new();
        for (i, group) in groups.iter().enumerate() {
            let next = groups.get(i + 1).map_or(end, |g| g[0].0 - BEFORE);
            let from = (group[0].0 - BEFORE).max(spans.last().map_or(0.0, |s| s.1.seconds()));
            let to = (group[group.len() - 1].0 + AFTER).min(next.max(group[group.len() - 1].0 + 0.3)).min(end);
            let count = group.len() as f64;
            let middle = group.iter().fold((0.0, 0.0), |m, c| (m.0 + c.1.0 / count, m.1 + c.1.1 / count));
            let [start, stop] = [from, to].map(|t| self.canvas.rate.snap(Time::from_seconds(t)));
            let free = taken.iter().all(|&(a, b)| b <= start || a >= stop);
            if to - from >= 0.8 && stop > start && free {
                spans.push((start, stop, middle));
            }
        }
        spans
    }

    /// Whether a new clip like `clip` goes on a track of `kind`. A video's sound that was detached is on a sound track
    /// all the same.
    pub fn fits(&self, clip: &Clip, kind: TrackKind) -> bool {
        let visual = self.media_of(clip).is_none_or(Media::is_visual);
        visual == (kind == TrackKind::Visual)
    }

    /// Puts `clip` on `track` at `time`: between the clips of a packed track, or in the free space nearest to `time` on
    /// another. [`Time::MAX`] is right after the track's last clip. Gives where it starts, or `None` when the track can't
    /// take it.
    pub fn insert(&mut self, track: Id, clip: Clip, time: Time) -> Option<Time> {
        let t = self.tracks.iter().position(|t| t.id == track && !t.locked)?;
        self.fits(&clip, self.tracks[t].kind).then(|| self.place(t, clip, time))
    }

    /// [`Self::insert`] for a clip that can go on track `t`. Gives where it starts.
    fn place(&mut self, t: usize, mut clip: Clip, time: Time) -> Time {
        let time = if time == Time::MAX { self.tracks[t].end() } else { time.max(Time::ZERO) };
        let time = self.canvas.rate.snap(time);
        if self.tracks[t].packed {
            let clips = &self.tracks[t].clips;
            // The cut nearest to the time.
            let at = clips.iter().position(|c| time < c.start + Time(c.length.0 / 2)).unwrap_or(clips.len());
            clip.start = clips.get(at).map_or(self.tracks[t].end(), |c| c.start);
            let (start, length) = (clip.start, clip.length);
            self.tracks[t].clips.insert(at, clip);
            for c in &mut self.tracks[t].clips[at + 1..] {
                c.start += length;
            }
            self.shift(t, |s| if s >= start { s + length } else { s });
            start
        } else {
            clip.start = free_place(&self.tracks[t].clips, time, clip.length);
            let start = clip.start;
            let at = self.tracks[t].clips.partition_point(|c| c.start < start);
            self.tracks[t].clips.insert(at, clip);
            start
        }
    }

    /// Moves the clips of the other tracks from where they start to where `to` says, with a packed track that changed.
    /// Clips it would put over each other go after one another.
    fn shift(&mut self, except: usize, to: impl Fn(Time) -> Time) {
        for (i, track) in self.tracks.iter_mut().enumerate() {
            if i == except || track.locked || track.packed {
                continue;
            }
            let mut end = Time::ZERO;
            for clip in &mut track.clips {
                clip.start = to(clip.start).max(end);
                end = clip.end();
            }
        }
    }

    /// Whether the clip is there and its track isn't locked.
    pub fn is_editable(&self, clip: Id) -> bool {
        self.find(clip).is_some_and(|(t, _)| !self.tracks[t].locked)
    }

    /// A clip to change, when its track isn't locked.
    pub fn clip_mut_unlocked(&mut self, clip: Id) -> Option<&mut Clip> {
        if self.is_editable(clip) { self.clip_mut(clip) } else { None }
    }

    /// Cuts the clips at `time`: those of `only`, or of every unlocked track when it is empty. Gives the new right halves.
    pub fn split(&mut self, time: Time, only: &[Id]) -> Vec<Id> {
        let time = self.canvas.rate.snap(time);
        let mut made = Vec::new();
        for clip in self.clips_across(time, only) {
            let Some((t, c)) = self.find(clip) else { continue };
            let id = self.new_id();
            // The last frame of a fast clip can go on past the media, but no clip starts there.
            let most = self.media_of(&self.tracks[t].clips[c]).filter(|m| m.kind != MediaKind::Image).map_or(Time::MAX, |m| m.duration);
            let left = &mut self.tracks[t].clips[c];
            let mut right = left.clone();
            right.id = id;
            right.start = time;
            right.length = left.end() - time;
            let offset = left.source_time(time).min(most);
            if let Some(source) = right.source_mut() {
                source.offset = offset;
            }
            left.length = time - left.start;
            // The transitions and the fades stay at the outer ends.
            left.exit = None;
            right.entry = None;
            left.sound.fade_out = Time::ZERO;
            left.sound.fade_in = left.sound.fade_in.min(left.length);
            right.sound.fade_in = Time::ZERO;
            right.sound.fade_out = right.sound.fade_out.min(right.length);
            self.tracks[t].clips.insert(c + 1, right);
            made.push(id);
        }
        made
    }

    /// Takes clips away. A packed track closes up.
    pub fn delete(&mut self, clips: &[Id]) -> bool {
        self.remove(clips, false)
    }

    /// [`Self::delete`], closing the gap on every track.
    pub fn ripple_delete(&mut self, clips: &[Id]) -> bool {
        self.remove(clips, true)
    }

    fn remove(&mut self, clips: &[Id], close: bool) -> bool {
        let mut changed = false;
        for &id in clips {
            let Some((t, c)) = self.find(id).filter(|(t, _)| !self.tracks[*t].locked) else { continue };
            changed = true;
            let gone = self.tracks[t].clips.remove(c);
            let (from, to) = (gone.start, gone.end());
            let packed = self.tracks[t].packed;
            if packed || close {
                for clip in &mut self.tracks[t].clips[c..] {
                    clip.start -= gone.length;
                }
            }
            if packed {
                self.shift(t, |s| if s < from { s } else { from.max(s - (to - from)) });
            }
        }
        changed
    }

    /// The unlocked clips that `time` is inside of: those of `only`, or of every track when it is empty.
    pub fn clips_across(&self, time: Time, only: &[Id]) -> Vec<Id> {
        let time = self.canvas.rate.snap(time);
        let tracks = self.tracks.iter().filter(|t| !t.locked);
        tracks.flat_map(|t| &t.clips).filter(|c| c.start < time && time < c.end() && (only.is_empty() || only.contains(&c.id))).map(|c| c.id).collect()
    }

    /// Cuts off what the clips across `time` have before it ([`Edge::Start`]) or after it, as [`Self::clips_across`] finds
    /// them. Gives where the picture that was at `time` is now: a packed track closes up. `None` when nothing is there.
    pub fn trim_to(&mut self, time: Time, edge: Edge, only: &[Id]) -> Option<Time> {
        let mut clips = self.clips_across(time, only);
        if clips.is_empty() {
            return None;
        }
        let mut now = self.canvas.rate.snap(time);
        // The packed track comes last, as it takes along what lies over it.
        clips.sort_by_key(|&c| self.find(c).is_some_and(|(t, _)| self.tracks[t].packed));
        for clip in clips {
            self.trim(clip, edge, time);
            if let (Edge::Start, Some((t, c))) = (edge, self.find(clip))
                && self.tracks[t].packed
            {
                now = self.tracks[t].clips[c].start;
            }
        }
        Some(now)
    }

    /// Drags one end of a clip to `time`. It stops at one frame, at the ends of its media, and at its neighbours (on a
    /// packed track they move instead).
    pub fn trim(&mut self, clip: Id, edge: Edge, time: Time) -> bool {
        let Some((t, c)) = self.find(clip).filter(|(t, _)| !self.tracks[*t].locked) else { return false };
        let shortest = self.shortest();
        let time = self.canvas.rate.snap(time);
        let packed = self.tracks[t].packed;
        let track = &self.tracks[t];
        let old = track.clips[c].clone();
        // The media that limits it: an image, or a clip without media, can last as long as it likes.
        let media = self.media_of(&old).filter(|m| m.kind != MediaKind::Image);
        let (speed, offset) = old.source().map_or((1.0, Time::ZERO), |m| (m.speed, m.offset));
        match edge {
            Edge::Start => {
                // How far back the media and the neighbour allow.
                let mut limit = if media.is_some() { old.start - offset.scale(1.0 / speed) } else { Time(-Time::MAX.0) };
                if !packed {
                    limit = limit.max(c.checked_sub(1).map_or(Time::ZERO, |p| track.clips[p].end()));
                }
                // The first frame from there.
                let least = self.canvas.rate.time_of(self.canvas.rate.frame_at(limit + shortest - Time(1)));
                // At another frame rate than it was made for, a clip can be shorter than a frame: it gets no longer than
                // there is room for.
                let start = time.max(least).min(old.end() - shortest).max(limit);
                let moved = start - old.start;
                if moved.is_zero() {
                    return false;
                }
                let most = media.map(|m| m.duration);
                let clip = &mut self.tracks[t].clips[c];
                clip.length -= moved;
                if let (Some(source), Some(most)) = (clip.source_mut(), most) {
                    source.offset = (offset + moved.scale(speed)).clamp(Time::ZERO, most);
                }
                if packed {
                    // The clip stays where it is and what follows moves, with what lies over it.
                    for clip in &mut self.tracks[t].clips[c + 1..] {
                        clip.start -= moved;
                    }
                    self.shift(t, |s| if s > old.start { old.start.max(s - moved) } else { s });
                } else {
                    clip.start = start;
                }
            }
            Edge::End => {
                // The last frame may be shorter than the media's end by less than a frame.
                let most = media.map_or(Time::MAX, |m| self.canvas.rate.snap(old.start + (m.duration - offset).scale(1.0 / speed)));
                let mut end = time.min(most).max(old.start + shortest);
                if !packed && let Some(next) = track.clips.get(c + 1) {
                    // Which starts between two frames when it was put there at another frame rate.
                    end = end.min(next.start);
                }
                let moved = end - old.end();
                if moved.is_zero() {
                    return false;
                }
                self.tracks[t].clips[c].length += moved;
                if packed {
                    self.reflow(t, c + 1, old.end(), moved);
                }
            }
        }
        let clip = &mut self.tracks[t].clips[c];
        clip.sound.fade_in = clip.sound.fade_in.min(clip.length);
        clip.sound.fade_out = clip.sound.fade_out.min(clip.length);
        true
    }

    /// After the clip before clip `from` of a packed track came to end `by` later than `end`: the rest follow, on every
    /// track.
    fn reflow(&mut self, track: usize, from: usize, end: Time, by: Time) {
        for clip in &mut self.tracks[track].clips[from..] {
            clip.start += by;
        }
        self.shift(track, |s| if s >= end { s + by } else if by < Time::ZERO && s > end + by { end + by } else { s });
    }

    /// Moves a clip to `time` on `track`, one of the kind it is on. Gives whether anything changed.
    pub fn move_clip(&mut self, clip: Id, track: Id, time: Time) -> bool {
        let Some((t, c)) = self.find(clip).filter(|(t, _)| !self.tracks[*t].locked) else { return false };
        let Some(target) = self.tracks.iter().position(|x| x.id == track && !x.locked) else { return false };
        if self.tracks[t].kind != self.tracks[target].kind {
            return false;
        }
        let moving = self.tracks[t].clips[c].clone();
        let was = moving.start;
        if t == target && self.tracks[t].packed {
            // A new place in the row. The other tracks keep their places, as the length stays.
            // It passes a clip once its leading edge is past that clip's middle.
            let back = time < moving.start;
            let edge = if back { time } else { time + moving.length };
            let passed = |x: &Clip| {
                let middle = x.start + Time(x.length.0 / 2);
                if back { middle < edge } else { middle <= edge }
            };
            let row = &mut self.tracks[t].clips;
            let at = row.iter().filter(|x| x.id != clip && passed(x)).count();
            row.remove(c);
            row.insert(at, moving);
            pack(row);
        } else {
            self.remove(&[clip], false);
            self.place(target, moving, time);
        }
        t != target || self.clip(clip).is_some_and(|c| c.start != was)
    }

    /// Plays a media clip faster or slower, keeping the piece of media it shows.
    pub fn set_speed(&mut self, clip: Id, speed: f64) -> bool {
        let Some((t, c)) = self.find(clip).filter(|(t, _)| !self.tracks[*t].locked) else { return false };
        if !speed.is_finite() || self.media_of(&self.tracks[t].clips[c]).is_none_or(|m| m.kind == MediaKind::Image) {
            return false;
        }
        let speed = speed.clamp(SPEEDS.0, SPEEDS.1);
        let old = self.tracks[t].clips[c].clone();
        let Some(source) = old.source().filter(|m| m.speed != speed) else { return false };
        // A fast clip's last frame can go on past the media: slowed down, that would be many frames.
        let left = self.media_of(&old).map_or(Time::MAX, |m| m.duration - source.offset);
        let shown = old.length.scale(source.speed).min(left);
        let mut length = self.canvas.rate.snap(shown.scale(1.0 / speed)).max(self.shortest());
        let packed = self.tracks[t].packed;
        if !packed && let Some(next) = self.tracks[t].clips.get(c + 1) {
            length = length.min(next.start - old.start);
        }
        let clip = &mut self.tracks[t].clips[c];
        if let Some(source) = clip.source_mut() {
            source.speed = speed;
        }
        clip.length = length;
        clip.sound.fade_in = clip.sound.fade_in.min(length);
        clip.sound.fade_out = clip.sound.fade_out.min(length);
        if packed {
            self.reflow(t, c + 1, old.end(), length - old.length);
        }
        true
    }

    /// Puts copies of clips on their tracks after the last of them all, in the same order and as far apart; on a packed
    /// track end to end. Gives the copies.
    pub fn duplicate(&mut self, clips: &[Id]) -> Vec<Id> {
        let mut copies: Vec<(usize, Clip)> = clips.iter().filter(|&&id| self.is_editable(id)).filter_map(|&id| self.find(id)).map(|(t, c)| (t, self.tracks[t].clips[c].clone())).collect();
        // The packed track first: what lies over it moves out of the way before its own copies come.
        copies.sort_by_key(|(t, c)| (!self.tracks[*t].packed, *t, c.start));
        let first = copies.iter().map(|(_, c)| c.start).min().unwrap_or_default();
        let last = copies.iter().map(|(_, c)| c.end()).max().unwrap_or_default();
        let mut made = Vec::new();
        // Where the last copy on a packed track ended.
        let mut end = None::<(usize, Time)>;
        for (t, mut copy) in copies {
            copy.id = self.new_id();
            made.push(copy.id);
            let (length, start) = (copy.length, copy.start);
            if self.tracks[t].packed {
                let row = end.filter(|e| e.0 == t).map_or_else(|| self.tracks[t].clips.iter().filter(|c| clips.contains(&c.id)).map(Clip::end).max().unwrap_or(last), |e| e.1);
                end = Some((t, self.place(t, copy, row) + length));
            } else {
                self.place(t, copy, start + last - first);
            }
        }
        made
    }

    /// Whether the clip is a video that still has its sound.
    pub fn can_detach(&self, clip: Id) -> bool {
        self.find(clip).is_some_and(|(t, c)| {
            let (track, clip) = (&self.tracks[t], &self.tracks[t].clips[c]);
            track.kind == TrackKind::Visual && !track.locked && !clip.sound.muted && self.media_of(clip).is_some_and(|m| m.has_audio)
        })
    }

    /// Moves a video's sound to a clip of its own on a sound track, under the same place. Gives the new clip.
    pub fn detach_sound(&mut self, clip: Id) -> Option<Id> {
        let source = self.clip(clip).filter(|_| self.can_detach(clip))?.clone();
        let free = |t: &Track| t.kind == TrackKind::Sound && !t.locked && !t.packed && t.clips.iter().all(|c| c.end() <= source.start || c.start >= source.end());
        let track = match self.tracks.iter().position(free) {
            Some(t) => t,
            None => {
                self.add_track(TrackKind::Sound);
                self.tracks.len() - 1
            }
        };
        // The way it comes in stays: it still mixes with the sound before it.
        let id = self.new_id();
        let sound = Clip { start: source.start, sound: source.sound, entry: source.entry, ..Clip::new(id, source.length, source.content) };
        let at = self.tracks[track].clips.partition_point(|c| c.start < sound.start);
        self.tracks[track].clips.insert(at, sound);
        self.clip_mut(clip)?.sound.muted = true;
        Some(id)
    }

    /// Packs a track's clips end to end, or lets them be moved apart.
    pub fn set_packed(&mut self, track: Id, packed: bool) {
        if let Some(track) = self.tracks.iter_mut().find(|t| t.id == track && !t.locked) {
            track.packed = packed;
            if packed {
                pack(&mut track.clips);
            }
        }
    }
}

fn pack(clips: &mut [Clip]) {
    let mut end = Time::ZERO;
    for clip in clips {
        clip.start = end;
        end = clip.end();
    }
}

/// Where a clip of `length` can start nearest to `time` without touching `clips`.
fn free_place(clips: &[Clip], time: Time, length: Time) -> Time {
    let mut best = None::<Time>;
    let mut from = Time::ZERO;
    for (to, next) in clips.iter().map(|c| (c.start, c.end())).chain([(Time::MAX, Time::MAX)]) {
        if to - from >= length {
            let start = time.clamp(from, to - length);
            if best.is_none_or(|b| (start - time).0.abs() < (b - time).0.abs()) {
                best = Some(start);
            }
        }
        from = next;
    }
    // There is always room after the last clip.
    best.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    fn s(seconds: f64) -> Time {
        Time::from_seconds(seconds)
    }

    fn media(name: &str, kind: MediaKind, seconds: f64) -> Media {
        Media { id: Id(0), path: name.into(), kind, width: 1920, height: 1080, duration: s(seconds), rate: None, has_audio: kind != MediaKind::Image, pointer: None }
    }

    /// A 10 s, a 4 s and a 6 s clip on the main track.
    fn project() -> (Project, Id, [Id; 3]) {
        let mut p = Project::default();
        let main = p.main_track().unwrap();
        let clips = [("a.mp4", 10.0), ("b.mp4", 4.0), ("c.mp4", 6.0)].map(|(name, seconds)| {
            let m = p.add_media(media(name, MediaKind::Video, seconds));
            let clip = p.new_clip(m).unwrap();
            let id = clip.id;
            p.insert(main, clip, Time::MAX).unwrap();
            id
        });
        (p, main, clips)
    }

    /// An overlay image track with a clip at each time.
    fn overlays(p: &mut Project, times: &[f64], seconds: f64) -> Vec<Id> {
        let m = p.add_media(media("logo.png", MediaKind::Image, 0.0));
        let track = p.add_track(TrackKind::Visual);
        times
            .iter()
            .map(|&t| {
                let mut clip = p.new_clip(m).unwrap();
                clip.length = s(seconds);
                let id = clip.id;
                p.insert(track, clip, s(t)).unwrap();
                id
            })
            .collect()
    }

    fn spans(p: &Project, track: Id) -> Vec<(f64, f64)> {
        assert!(p.is_valid(), "{p:#?}");
        p.track(track).unwrap().clips.iter().map(|c| ((c.start.seconds() * 1000.0).round() / 1000.0, (c.length.seconds() * 1000.0).round() / 1000.0)).collect()
    }

    fn starts(p: &Project, clips: &[Id]) -> Vec<f64> {
        clips.iter().map(|&c| p.clip(c).unwrap().start.seconds()).collect()
    }

    #[test]
    fn clips_go_end_to_end_on_the_main_track() {
        let (mut p, main, _) = project();
        assert_eq!(spans(&p, main), [(0.0, 10.0), (10.0, 4.0), (14.0, 6.0)]);
        assert_eq!(p.duration(), s(20.0));
        // Dropped over the second half of the first clip: after it.
        let clip = p.new_clip(p.media[1].id).unwrap();
        assert_eq!(p.insert(main, clip, s(7.0)), Some(s(10.0)));
        assert_eq!(spans(&p, main), [(0.0, 10.0), (10.0, 4.0), (14.0, 4.0), (18.0, 6.0)]);
        // The same file is one item.
        assert_eq!(p.add_media(media("a.mp4", MediaKind::Video, 10.0)), p.media[0].id);
        assert_eq!(p.media.len(), 3);
    }

    #[test]
    fn sound_is_added_after_the_last_one() {
        let mut p = Project::default();
        let track = p.add_track(TrackKind::Sound);
        for name in ["a.mp3", "b.mp3"] {
            let m = p.add_media(media(name, MediaKind::Audio, 5.0));
            let clip = p.new_clip(m).unwrap();
            p.insert(track, clip, Time::MAX).unwrap();
        }
        assert_eq!(spans(&p, track), [(0.0, 5.0), (5.0, 5.0)]);
    }

    #[test]
    fn splitting_keeps_the_media_running() {
        let (mut p, main, [a, ..]) = project();
        p.clip_mut(a).unwrap().sound = crate::model::Sound { fade_in: s(1.0), fade_out: s(2.0), ..Default::default() };
        assert!(p.set_speed(a, 2.0));
        let made = p.split(s(2.0), &[]);
        assert_eq!(spans(&p, main), [(0.0, 2.0), (2.0, 3.0), (5.0, 4.0), (9.0, 6.0)]);
        let (left, right) = (p.clip(a).unwrap(), p.clip(made[0]).unwrap());
        assert_eq!(right.source().unwrap().offset, s(4.0));
        assert_eq!(left.source_time(s(2.0)), right.source_time(s(2.0)));
        assert_eq!((left.sound.fade_in, left.sound.fade_out), (s(1.0), Time::ZERO));
        assert_eq!((right.sound.fade_in, right.sound.fade_out), (Time::ZERO, s(2.0)));
        // At a cut there is nothing to split.
        assert!(p.split(s(2.0), &[]).is_empty());
        assert!(p.split(s(6.0), &[a]).is_empty());
    }

    #[test]
    fn deleting_closes_up_and_takes_the_overlays_along() {
        let (mut p, main, [_, b, _]) = project();
        let over = overlays(&mut p, &[1.0, 11.0, 15.0], 1.0);
        assert!(p.delete(&[b]));
        assert_eq!(spans(&p, main), [(0.0, 10.0), (10.0, 6.0)]);
        // What was over the deleted clip goes to where it was; what came later moves with its clip.
        assert_eq!(starts(&p, &over), [1.0, 10.0, 11.0]);
        // On a free track a gap stays unless asked.
        let track = p.tracks[0].id;
        assert!(p.delete(&[over[0]]));
        assert_eq!(spans(&p, track), [(10.0, 1.0), (11.0, 1.0)]);
        assert!(p.ripple_delete(&[over[1]]));
        assert_eq!(spans(&p, track), [(10.0, 1.0)]);
        assert!(!p.delete(&[over[1]]));
    }

    #[test]
    fn trimming_stops_at_the_media_and_the_neighbours() {
        let (mut p, main, [a, b, _]) = project();
        let over = overlays(&mut p, &[8.0, 12.0], 1.0);
        assert!(!p.trim(a, Edge::End, s(30.0)), "a clip can't be longer than its media");
        assert!(p.trim(a, Edge::End, s(6.0)));
        assert_eq!(spans(&p, main), [(0.0, 6.0), (6.0, 4.0), (10.0, 6.0)]);
        assert_eq!(starts(&p, &over), [6.0, 8.0]);
        // The start of a clip in the row: it stays in place, shorter.
        assert!(p.trim(b, Edge::Start, s(7.0)));
        assert_eq!(spans(&p, main), [(0.0, 6.0), (6.0, 3.0), (9.0, 6.0)]);
        assert_eq!(p.clip(b).unwrap().source().unwrap().offset, s(1.0));
        assert_eq!(starts(&p, &over), [6.0, 7.0]);
        assert!(p.trim(b, Edge::Start, s(-50.0)));
        assert_eq!(p.clip(b).unwrap().source().unwrap().offset, Time::ZERO);
        assert_eq!(spans(&p, main), [(0.0, 6.0), (6.0, 4.0), (10.0, 6.0)]);
        // Never less than a frame.
        assert!(p.trim(b, Edge::Start, s(100.0)));
        assert_eq!(p.clip(b).unwrap().length, p.shortest());
        // An image has no end, but its neighbour has a start.
        let track = p.tracks[0].id;
        assert!(p.trim(over[0], Edge::Start, s(0.0)));
        assert!(p.trim(over[1], Edge::End, s(500.0)));
        let v = spans(&p, track);
        assert_eq!((v[0].0, v[1].0 + v[1].1), (0.0, 500.0));
        assert!(!p.trim(over[0], Edge::End, s(400.0)), "it touches its neighbour already");
    }

    #[test]
    fn trimming_keeps_apart_what_another_frame_rate_put_there() {
        let (mut p, ..) = project();
        p.canvas.rate = crate::time::FrameRate::FPS_60;
        let frames = |n: i64| crate::time::FrameRate::FPS_60.time_of(n);
        let over = overlays(&mut p, &[0.0, 2.0], 1.0);
        let track = p.tracks[0].id;
        // One picture at 60 a second, right before and right after an odd one.
        p.trim(over[0], Edge::End, frames(61));
        p.trim(over[1], Edge::Start, frames(119));
        p.move_clip(over[1], track, frames(61));
        p.trim(over[1], Edge::End, frames(62));
        p.canvas.rate = crate::time::FrameRate::FPS_30;
        for time in [0.0, 1.0, 1.02, 1.05, 9.0] {
            for edge in [Edge::Start, Edge::End] {
                for clip in &over {
                    let mut p = p.clone();
                    p.trim(*clip, edge, s(time));
                    assert!(p.is_valid(), "{edge:?} to {time}: {:?}", p.tracks[0].clips.iter().map(|c| (c.start.seconds(), c.end().seconds())).collect::<Vec<_>>());
                }
            }
        }
    }

    #[test]
    fn moving_reorders_the_main_track_and_finds_room_elsewhere() {
        let (mut p, main, [a, b, c]) = project();
        let order = |p: &Project| p.track(main).unwrap().clips.iter().map(|c| c.id).collect::<Vec<_>>();
        // Moved a little it stays.
        assert!(!p.move_clip(a, main, s(1.0)));
        assert!(p.move_clip(a, main, s(4.0)));
        assert_eq!(order(&p), [b, a, c]);
        assert_eq!(spans(&p, main), [(0.0, 4.0), (4.0, 10.0), (14.0, 6.0)]);
        assert!(p.move_clip(c, main, s(0.0)));
        assert_eq!(order(&p), [c, b, a]);
        // To another track and back.
        let over = overlays(&mut p, &[0.0, 5.0], 2.0);
        let track = p.tracks[0].id;
        assert!(p.move_clip(b, track, s(1.0)));
        // The 3 s between the two images are too short for 4 s, so it goes after them.
        assert_eq!(p.clip(b).unwrap().start, s(7.0));
        assert_eq!(spans(&p, main), [(0.0, 6.0), (6.0, 10.0)]);
        // An overlay can't land on another.
        assert!(p.move_clip(over[0], track, s(4.0)));
        assert_eq!(p.clip(over[0]).unwrap().start, s(3.0));
        // A picture can't go on a sound track.
        let sound = p.add_track(TrackKind::Sound);
        assert!(!p.move_clip(a, sound, s(0.0)));
        assert!(p.is_valid());
    }

    #[test]
    fn added_text_finds_a_track() {
        let (mut p, main, _) = project();
        let text = || Content::Text(crate::model::Text { text: "Hi".into(), ..Default::default() });
        let a = p.add_content(text(), s(1.0));
        let b = p.add_content(text(), s(5.0));
        assert_eq!((p.tracks.len(), p.find(a).unwrap().0, p.find(b).unwrap().0), (2, 0, 0), "both fit on one new track");
        let c = p.add_content(text(), s(2.0));
        assert_eq!((p.tracks.len(), p.find(c).unwrap().0), (3, 0), "a new one goes on top");
        assert!(p.is_valid());
        assert_eq!(p.main_track(), Some(main));
        let last = p.add_content(text(), s(18.5));
        assert_eq!(p.clip(last).unwrap().length, s(1.5), "it ends with the video");
        // It has no media to run out of, and its halves keep their outer transitions.
        assert!(p.trim(a, Edge::End, s(4.5)));
        let right = p.split(s(2.0), &[a])[0];
        assert!(p.clip(a).unwrap().entry.is_some() && p.clip(a).unwrap().exit.is_none());
        assert!(p.clip(right).unwrap().entry.is_none() && p.clip(right).unwrap().exit.is_some());
        assert!(!p.set_speed(a, 2.0));
    }

    #[test]
    fn zooms_go_where_the_recording_was_clicked() {
        let (mut p, _, [a, ..]) = project();
        // Two clicks together, one elsewhere soon after, one much later that is cut away.
        let clicks = vec![(2000, 0.2, 0.2), (3000, 0.25, 0.3), (5000, 0.9, 0.9), (9500, 0.5, 0.5)];
        p.media[0].pointer = Some(std::sync::Arc::new(crate::pointer::PointerTrack { drawn: true, moves: Vec::new(), clicks }));
        p.trim(a, Edge::End, s(8.0));
        assert_eq!(p.click_zooms(2.0).len(), 2);
        let made = p.add_click_zooms(2.0);
        assert!(p.is_valid());
        let zooms: Vec<_> = made.iter().map(|&id| p.clip(id).unwrap()).map(|c| (c.start.seconds(), c.end().seconds(), c.content.clone())).collect();
        assert_eq!(zooms.len(), 2, "{zooms:?}");
        assert!((zooms[0].0 - 1.1).abs() < 0.04 && (zooms[0].1 - 4.1).abs() < 0.04, "it ends where the next begins: {:?}", zooms[0]);
        let Content::Zoom(z) = zooms[0].2 else { panic!() };
        assert!((z.x - 0.225).abs() < 1e-6 && (z.y - 0.25).abs() < 1e-6 && z.follow);
        assert!((zooms[1].1 - 6.6).abs() < 0.04);
        // Again: they are there already, and no empty track is added.
        let tracks = p.tracks.len();
        assert!(p.click_zooms(2.0).is_empty() && p.add_click_zooms(2.0).is_empty());
        assert_eq!(p.tracks.len(), tracks);
        // Twice as fast, the clicks come twice as soon.
        p.delete(&made);
        p.set_speed(a, 2.0);
        let made = p.add_click_zooms(2.0);
        assert!((p.clip(made[0]).unwrap().start.seconds() - 0.1).abs() < 0.04);
    }

    #[test]
    fn clips_are_trimmed_to_a_time() {
        let (mut p, _, [a, ..]) = project();
        let before = p.clone();
        let (start, end) = (p.clip(a).unwrap().start, p.clip(a).unwrap().end());
        let at = start + s(1.0);
        // The start: the clip stays where it is, and shows what was there.
        let shown = p.clip(a).unwrap().source_time(at);
        assert_eq!(p.trim_to(at, Edge::Start, &[a]), Some(start));
        let clip = p.clip(a).unwrap();
        assert_eq!((clip.start, clip.length, clip.source_time(start)), (start, end - at, shown));
        assert!(p.is_valid());
        // The end.
        let mut p = before.clone();
        assert_eq!(p.trim_to(at, Edge::End, &[a]), Some(at));
        assert_eq!((p.clip(a).unwrap().start, p.clip(a).unwrap().end()), (start, at));
        assert!(p.is_valid());
        // On a track with room between its clips the start moves instead.
        let mut p = before.clone();
        let text = p.add_content(Content::Text(Default::default()), Time::ZERO);
        let long = p.clip(text).unwrap().end();
        assert_eq!(p.trim_to(s(1.0), Edge::Start, &[text]), Some(s(1.0)));
        assert_eq!((p.clip(text).unwrap().start, p.clip(text).unwrap().end()), (s(1.0), long));
        // Both together stay together.
        let mut both = before.clone();
        let text = both.add_content(Content::Text(Default::default()), Time::ZERO);
        assert_eq!(both.trim_to(s(1.0), Edge::Start, &[]), Some(Time::ZERO));
        assert_eq!(both.clip(text).unwrap().start, Time::ZERO);
        assert!(both.is_valid());
        // Nothing where no clip is, at a clip's own edge, or on a locked track.
        let mut p = before.clone();
        assert_eq!(p.trim_to(start, Edge::Start, &[a]), None);
        assert_eq!(p.trim_to(p.duration() + s(5.0), Edge::End, &[]), None);
        p.tracks.iter_mut().for_each(|t| t.locked = true);
        let locked = p.clone();
        assert_eq!(p.trim_to(at, Edge::End, &[a]), None);
        assert_eq!(p, locked);
    }

    #[test]
    fn a_locked_track_stays_as_it_is() {
        let (mut p, main, [a, b, _]) = project();
        let over = overlays(&mut p, &[12.0], 1.0);
        p.tracks[0].locked = true;
        p.delete(&[a]);
        assert_eq!(starts(&p, &over), [12.0]);
        p.tracks[1].locked = true;
        let before = p.clone();
        assert!(!p.delete(&[b]) && !p.trim(b, Edge::End, s(1.0)) && !p.set_speed(b, 2.0) && !p.move_clip(b, main, s(9.0)));
        assert!(p.split(s(1.0), &[]).is_empty() && p.duplicate(&[b]).is_empty() && p.detach_sound(b).is_none());
        assert_eq!(Project { last_id: before.last_id, ..p }, before);
    }

    #[test]
    fn detached_sound_plays_from_its_own_track() {
        let (mut p, _, [a, b, _]) = project();
        let video = p.clip_mut(b).unwrap();
        (video.look.radius, video.color.contrast, video.exit) = (0.1, 0.5, Some(Transition::default()));
        let sound = p.detach_sound(b).unwrap();
        let clip = p.clip(sound).unwrap();
        assert_eq!((clip.start, clip.length, clip.sound.muted), (s(10.0), s(4.0), false));
        assert!(p.clip(b).unwrap().sound.muted);
        assert!(clip.look == Default::default() && clip.color == Default::default() && clip.exit.is_none(), "nothing of the picture is left");
        assert!(p.detach_sound(b).is_none(), "it has no sound left");
        assert!(!p.can_detach(sound) && p.detach_sound(sound).is_none(), "it is detached already");
        p.detach_sound(a).unwrap();
        assert_eq!(p.tracks.len(), 2, "both fit on one track");
        assert!(p.is_valid());
        // It can be moved and copied there, but isn't a picture any more.
        let track = p.tracks[1].id;
        assert!(p.move_clip(sound, track, s(20.0)));
        assert_eq!(p.clip(sound).unwrap().start, s(20.0));
        assert_eq!(p.duplicate(&[sound]).len(), 1);
        assert!(!p.move_clip(sound, p.main_track().unwrap(), s(0.0)) && !p.move_clip(b, track, s(0.0)));
        assert!(p.is_valid());
    }

    #[test]
    fn copies_follow_the_clips_as_a_group() {
        let (mut p, main, [a, b, _]) = project();
        let over = overlays(&mut p, &[2.0], 1.0);
        let made = p.duplicate(&[b, over[0], a]);
        // 10 s and 4 s, and again, before the 6 s clip; what lay over the first lies over its copy.
        assert_eq!(spans(&p, main), [(0.0, 10.0), (10.0, 4.0), (14.0, 10.0), (24.0, 4.0), (28.0, 6.0)]);
        assert_eq!(starts(&p, &made), [14.0, 24.0, 16.0]);
        // One alone goes right after itself.
        let one = p.duplicate(&[over[0]]);
        assert_eq!(starts(&p, &one), [3.0]);
        assert!(p.duplicate(&[]).is_empty());
    }

    /// Whatever is done in whatever order, the project stays in order, clips stay within their media, and locked tracks
    /// stay as they are.
    #[test]
    fn any_edits_leave_the_project_valid() {
        use crate::time::{FrameRate, TICKS};
        for seed in 1..=300u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut random = |below: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % below.max(1) as u64) as usize
            };
            let (mut p, _, _) = project();
            p.add_media(media("music.mp3", MediaKind::Audio, 7.3));
            p.add_media(media("logo.png", MediaKind::Image, 0.0));
            for step in 0..60 {
                let clips: Vec<Id> = p.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
                let clip = clips.get(random(clips.len())).copied().unwrap_or_default();
                let other = clips.get(random(clips.len())).copied().unwrap_or_default();
                let track = p.tracks[random(p.tracks.len())].id;
                let time = Time(random((TICKS * 30) as usize) as i64 - TICKS * 2);
                let edge = if random(2) == 0 { Edge::Start } else { Edge::End };
                let before = p.clone();
                let what = random(18);
                let mut unlocks = false;
                match what {
                    0 | 1 => {
                        let m = p.media.get(random(p.media.len())).map(|m| m.id).unwrap_or_default();
                        if let Some(clip) = p.new_clip(m) {
                            p.insert(track, clip, if random(3) == 0 { Time::MAX } else { time });
                        }
                    }
                    2 => drop(p.split(time, &[])),
                    3 => drop(p.split(time, &[clip])),
                    4 | 5 => drop(p.trim(clip, edge, time)),
                    6 => drop(p.trim_to(time, edge, &[])),
                    7 | 8 => drop(p.move_clip(clip, track, time)),
                    9 => drop(p.duplicate(&[clip, other])),
                    10 => drop(p.delete(&[clip])),
                    11 => drop(p.ripple_delete(&[clip, other])),
                    12 => drop(p.set_speed(clip, [0.1, 0.37, 1.0, 1.7, 5.3, 16.0][random(6)])),
                    13 => drop(p.detach_sound(clip)),
                    14 => drop(p.add_content(Content::Text(Default::default()), time)),
                    15 => drop(p.set_packed(track, random(2) == 0)),
                    16 => {
                        p.canvas.rate = [FrameRate::FPS_30, FrameRate::FPS_60, FrameRate::new(24, 1).unwrap(), FrameRate::new(30000, 1001).unwrap()][random(4)];
                    }
                    _ => {
                        unlocks = true;
                        let t = random(p.tracks.len());
                        p.tracks[t].locked = !p.tracks[t].locked;
                    }
                }
                let at = format!("seed {seed}, step {step}, edit {what}");
                assert!(p.is_valid(), "{at}");
                for c in p.tracks.iter().flat_map(|t| &t.clips) {
                    let Some(m) = p.media_of(c).filter(|m| m.kind != MediaKind::Image) else { continue };
                    let (speed, over) = (c.source().unwrap().speed, c.source_time(c.end()) - m.duration);
                    // A clip lasts at least a frame, and its last one can go on past its media. When that one is split at a
                    // higher rate, its end does so by another: two frames of the slowest rate here.
                    assert!(over.seconds() <= speed * 2.0 / 23.0, "{at}: a clip is {} s longer than its media at {speed}", over.seconds());
                }
                for t in before.tracks.iter().filter(|t| t.locked && !unlocks) {
                    assert_eq!(p.track(t.id), Some(t), "{at}: a locked track changed");
                }
            }
        }
    }

    #[test]
    fn a_media_item_goes_with_its_clips() {
        let (mut p, main, [_, b, _]) = project();
        let m = p.clip(b).unwrap().media().unwrap();
        p.remove_media(m);
        assert_eq!(p.media.len(), 2);
        assert_eq!(spans(&p, main), [(0.0, 10.0), (10.0, 6.0)]);
    }

    #[test]
    fn a_drag_is_one_step_to_undo() {
        let (p, main, [a, ..]) = project();
        let mut h = History::new(p.clone());
        for end in [9.0, 8.0, 7.0] {
            h.edit_open("trim", |p| p.trim(a, Edge::End, s(end)));
        }
        h.close();
        h.edit(|p| p.delete(&[a]));
        assert!(h.undo() && h.undo() && !h.undo());
        assert_eq!(**h.project(), p);
        assert!(h.is_saved());
        assert!(h.redo());
        assert_eq!(spans(h.project(), main)[0], (0.0, 7.0));
        assert!(!h.is_saved());
        // A drag back to where it began leaves no step.
        let mut h = History::new(p);
        h.edit_open("trim", |p| p.trim(a, Edge::End, s(5.0)));
        h.edit_open("trim", |p| p.trim(a, Edge::End, s(10.0)));
        h.close();
        assert!(!h.can_undo() && h.is_saved());
        // It also keeps what was undone, and a change of another name is a step of its own.
        h.edit(|p| p.delete(&[a]));
        h.undo();
        h.edit_open("trim", |p| p.trim(a, Edge::End, s(5.0)));
        assert_eq!(h.before_open("trim").duration(), s(20.0));
        assert_eq!(h.before_open("move").duration(), s(15.0));
        h.edit_open("trim", |p| p.trim(a, Edge::End, s(10.0)));
        h.close();
        assert!(h.can_redo() && !h.can_undo());
        // A new change forgets what was undone.
        h.edit(|p| p.delete(&[a]));
        h.undo();
        h.edit(|p| p.split(s(1.0), &[]));
        assert!(!h.can_redo());
    }
}
