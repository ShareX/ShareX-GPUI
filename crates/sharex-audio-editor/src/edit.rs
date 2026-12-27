//! The edits a user makes to a project. Each one leaves the project valid, and says whether it changed anything where the
//! window needs to know.

use crate::effects::{Effect, Kind, NoiseSample};
use crate::model::{Clip, Id, Marker, Project, Source, Track, COLORS, SPEEDS};
use sharex_media::time::Time;

/// Which end of something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// What an edit is for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Selection {
    #[default]
    None,
    Clips(Vec<Id>),
    /// The time from the first up to the second on some tracks.
    Range { from: Time, to: Time, tracks: Vec<Id> },
}

impl Selection {
    pub fn is_none(&self) -> bool {
        *self == Selection::None
    }

    /// The selected clips; none for a range.
    pub fn clips(&self) -> &[Id] {
        if let Selection::Clips(clips) = self { clips } else { &[] }
    }

    pub fn range(&self) -> Option<(Time, Time)> {
        if let Selection::Range { from, to, .. } = self { Some((*from, *to)) } else { None }
    }

    /// Leaves out what is not in the project any more.
    pub fn retain(&mut self, project: &Project) {
        match self {
            Selection::None => return,
            Selection::Clips(clips) => clips.retain(|&c| project.clip(c).is_some()),
            Selection::Range { tracks, .. } => tracks.retain(|&t| project.track(t).is_some()),
        }
        let empty = matches!(self, Selection::Clips(v) | Selection::Range { tracks: v, .. } if v.is_empty());
        if empty {
            *self = Selection::None;
        }
    }
}

/// What a list of effects belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Clips that have the same effects, which stay the same.
    Clips(Vec<Id>),
    Track(Id),
    /// Everything together.
    Project,
}

/// Something copied: clips on one or more rows, from zero on, with the files they play.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    sources: Vec<Source>,
    rows: Vec<Vec<Clip>>,
    pub length: Time,
}

impl Project {
    /// Adds a file, or gives the one that is there already.
    pub fn add_source(&mut self, mut source: Source) -> Id {
        if let Some(there) = self.sources.iter().find(|s| s.path == source.path) {
            return there.id;
        }
        source.id = self.new_id();
        let id = source.id;
        self.sources.push(source);
        id
    }

    /// The shortest a clip can be: long enough to be seen and heard.
    fn shortest(&self) -> Time {
        Time(self.sample().0 * 32)
    }

    // Tracks.

    pub fn add_track(&mut self, name: String) -> Id {
        self.insert_track(self.tracks.len(), name)
    }

    fn insert_track(&mut self, at: usize, name: String) -> Id {
        let id = self.new_id();
        // The colour that the fewest tracks have.
        let color = (0..COLORS).min_by_key(|&c| self.tracks.iter().filter(|t| t.color == c).count()).unwrap_or(0);
        self.tracks.insert(at, Track { id, name, color, volume: 0.0, pan: 0.0, muted: false, solo: false, effects: Vec::new(), clips: Vec::new() });
        id
    }

    pub fn remove_track(&mut self, id: Id) {
        self.tracks.retain(|t| t.id != id);
        self.forget_sources();
    }

    /// Moves a track up or down by `by` places.
    pub fn move_track(&mut self, id: Id, by: isize) {
        if let Some(from) = self.tracks.iter().position(|t| t.id == id) {
            let to = from.saturating_add_signed(by).min(self.tracks.len() - 1);
            let track = self.tracks.remove(from);
            self.tracks.insert(to, track);
        }
    }

    /// Puts a copy of a track under it.
    pub fn duplicate_track(&mut self, id: Id) -> Option<Id> {
        let at = self.tracks.iter().position(|t| t.id == id)?;
        let new = self.insert_track(at + 1, String::new());
        let mut copy = Track { id: new, color: self.tracks[at + 1].color, ..self.tracks[at].clone() };
        for clip in &mut copy.clips {
            clip.id = self.new_id();
        }
        self.tracks[at + 1] = copy;
        Some(new)
    }

    /// Lets go of the files that no clip plays and no effect has its noise from. Those of a recording stay on the disk all
    /// the same.
    fn forget_sources(&mut self) {
        let lists = self.clips().map(|c| &c.effects).chain(self.tracks.iter().map(|t| &t.effects)).chain([&self.effects]);
        let noise = lists.flatten().filter_map(|e| e.noise).map(|n| n.source);
        let used: Vec<Id> = self.clips().map(|c| c.source).chain(noise).collect();
        self.sources.retain(|s| used.contains(&s.id));
    }

    /// Gives the project another sample rate, with every time on a sample of it.
    pub fn set_rate(&mut self, rate: u32) {
        self.rate = rate;
        let mut tracks = std::mem::take(&mut self.tracks);
        tracks.iter_mut().for_each(|t| self.snap_clips(&mut t.clips));
        self.tracks = tracks;
        let mut markers = std::mem::take(&mut self.markers);
        markers.iter_mut().for_each(|m| m.time = self.snap(m.time));
        self.markers = markers;
    }

    /// Puts both ends of a track's clips on samples. Edges that touch stay together, as both go to the same sample.
    fn snap_clips(&self, clips: &mut [Clip]) {
        let mut free = Time::ZERO;
        for clip in clips {
            let end = self.snap(clip.end());
            // A clip shorter than a sample becomes one, which moves the start of the clip that touches it.
            clip.start = self.snap(clip.start).max(free);
            clip.length = (end - clip.start).max(self.sample());
            clip.settle_fades();
            free = clip.end();
        }
    }

    // Clips.

    /// A clip of the whole of a file, not on any track yet.
    pub fn new_clip(&mut self, source: Id) -> Option<Clip> {
        let length = self.snap(self.source(source)?.duration).max(self.shortest());
        Some(Clip::new(self.new_id(), source, length))
    }

    /// Puts a clip on a track, in the free space nearest to `time`; [`Time::MAX`] is right after the last clip. Gives where
    /// it starts.
    pub fn insert(&mut self, track: Id, mut clip: Clip, time: Time) -> Option<Time> {
        let time = if time == Time::MAX { self.track(track)?.end() } else { self.snap(time.max(Time::ZERO)) };
        let clips = &mut self.track_mut(track)?.clips;
        clip.start = sharex_media::time::free_place(clips.iter().map(|c| (c.start, c.end())), time, clip.length);
        let start = clip.start;
        let at = clips.partition_point(|c| c.start < start);
        clips.insert(at, clip);
        Some(start)
    }

    /// The clips that `time` is inside of: those of `only`, or of every track when it is empty.
    pub fn clips_across(&self, time: Time, only: &[Id]) -> Vec<Id> {
        let time = self.snap(time);
        self.clips().filter(|c| c.is_across(time) && (only.is_empty() || only.contains(&c.id))).map(|c| c.id).collect()
    }

    /// Cuts the clips at `time`: those of `only`, or of every track when it is empty. Gives the new right halves.
    pub fn split(&mut self, time: Time, only: &[Id]) -> Vec<Id> {
        let time = self.snap(time);
        self.clips_across(time, only).into_iter().filter_map(|clip| self.split_clip(clip, time)).collect()
    }

    fn split_clip(&mut self, clip: Id, time: Time) -> Option<Id> {
        let (t, c) = self.find(clip)?;
        let id = self.new_id();
        let left = &mut self.tracks[t].clips[c];
        let mut right = left.clone();
        let cut = left.source_time(time);
        let (start, end) = (left.start, left.end());
        // Each half plays its part of the file: the later one the earlier part when it goes back.
        if left.reversed { left.offset = cut } else { right.offset = cut }
        (right.id, right.start, right.length) = (id, time, end - time);
        left.length = time - start;
        // The fades stay at the outer ends.
        left.fade_out = Time::ZERO;
        right.fade_in = Time::ZERO;
        left.settle_fades();
        right.settle_fades();
        self.tracks[t].clips.insert(c + 1, right);
        Some(id)
    }

    /// Cuts the tracks at both ends of a range, and gives the clips in it.
    pub fn isolate(&mut self, from: Time, to: Time, tracks: &[Id]) -> Vec<Id> {
        let (from, to) = (self.snap(from), self.snap(to));
        for time in [from, to] {
            let across: Vec<Id> = self.tracks.iter().filter(|t| tracks.contains(&t.id)).flat_map(|t| &t.clips).filter(|c| c.is_across(time)).map(|c| c.id).collect();
            for clip in across {
                self.split_clip(clip, time);
            }
        }
        self.tracks.iter().filter(|t| tracks.contains(&t.id)).flat_map(|t| &t.clips).filter(|c| c.start >= from && c.end() <= to).map(|c| c.id).collect()
    }

    /// The clips an edit of `selection` is for. A range is cut out of the clips it goes through.
    pub fn take_clips(&mut self, selection: &Selection) -> Vec<Id> {
        match selection {
            Selection::None => Vec::new(),
            Selection::Clips(clips) => clips.clone(),
            Selection::Range { from, to, tracks } => self.isolate(*from, *to, tracks),
        }
    }

    /// Whether `tracks` are all that have clips, so that an edit of their times is one of the whole project's.
    fn are_all(&self, tracks: &[Id]) -> bool {
        self.tracks.iter().all(|t| t.clips.is_empty() || tracks.contains(&t.id))
    }

    /// Takes the selection away. What comes after it on its tracks closes up when `close`, and otherwise stays, with
    /// silence before it.
    pub fn delete(&mut self, selection: &Selection, close: bool) {
        // What closes up goes by as much as was cut out, which is whole samples.
        let selection = &match selection {
            Selection::Range { from, to, tracks } => Selection::Range { from: self.snap(*from), to: self.snap(*to), tracks: tracks.clone() },
            other => other.clone(),
        };
        if let Selection::Range { from, to, tracks } = selection
            && close
            && self.are_all(tracks)
        {
            let (from, length) = (*from, *to - *from);
            self.markers.retain(|m| m.time < from || m.time >= from + length);
            self.markers.iter_mut().filter(|m| m.time >= from).for_each(|m| m.time -= length);
        }
        let gone = self.take_clips(selection);
        for track in &mut self.tracks {
            // How much was taken away before each clip.
            let mut closed = Time::ZERO;
            if let Selection::Range { from, to, tracks } = selection {
                track.clips.retain(|c| !gone.contains(&c.id));
                if close && tracks.contains(&track.id) {
                    track.clips.iter_mut().filter(|c| c.start >= *to).for_each(|c| c.start -= *to - *from);
                }
                continue;
            }
            track.clips.retain_mut(|c| {
                if gone.contains(&c.id) {
                    closed += c.length;
                    return false;
                }
                if close {
                    c.start -= closed;
                }
                true
            });
        }
        self.forget_sources();
    }

    /// Takes times out of a clip, given from its file, sorted and apart. What comes after closes up.
    pub fn take_out(&mut self, clip: Id, times: &[(Time, Time)]) {
        let Some(c) = self.clip(clip).cloned() else { return };
        let Some(track) = self.find(clip).map(|(t, _)| self.tracks[t].id) else { return };
        // Where in the file it is, the other way round.
        let place = |t: Time| {
            let into = (t - c.offset).scale(1.0 / c.speed);
            if c.reversed { c.end() - into } else { c.start + into }
        };
        let mut spans: Vec<(Time, Time)> = times.iter().map(|&(a, b)| (place(a).min(place(b)), place(a).max(place(b)))).map(|(a, b)| (a.max(c.start), b.min(c.end()))).filter(|(a, b)| a < b).collect();
        // From the last, so the others stay where they are.
        spans.sort_by_key(|s| std::cmp::Reverse(s.0));
        for (from, to) in spans {
            self.delete(&Selection::Range { from, to, tracks: vec![track] }, true);
        }
    }

    /// Takes away everything on `tracks` but a range. When that is all there is, the project starts with it.
    pub fn keep(&mut self, from: Time, to: Time, tracks: &[Id]) {
        let (from, to) = (self.snap(from), self.snap(to));
        let kept = self.isolate(from, to, tracks);
        let all = self.are_all(tracks);
        for track in self.tracks.iter_mut().filter(|t| tracks.contains(&t.id)) {
            track.clips.retain(|c| kept.contains(&c.id));
            if all {
                track.clips.iter_mut().for_each(|c| c.start -= from);
            }
        }
        if all {
            self.markers.retain(|m| m.time >= from && m.time <= to);
            self.markers.iter_mut().for_each(|m| m.time -= from);
        }
        self.forget_sources();
    }

    /// Makes room for `length` at `time` on `tracks`: what comes after moves.
    pub fn insert_silence(&mut self, time: Time, length: Time, tracks: &[Id]) {
        let (time, length) = (self.snap(time), self.snap(length));
        let all = self.are_all(tracks);
        self.isolate(time, time, tracks);
        for clip in self.tracks.iter_mut().filter(|t| tracks.contains(&t.id)).flat_map(|t| &mut t.clips).filter(|c| c.start >= time) {
            clip.start += length;
        }
        if all {
            self.markers.iter_mut().filter(|m| m.time >= time).for_each(|m| m.time += length);
        }
    }

    // Copies.

    /// A copy of the selection. A range keeps the silence in it.
    pub fn copy(&self, selection: &Selection) -> Option<Piece> {
        // On a copy of the project, which is small, the parts of the clips can be cut out.
        let mut p = self.clone();
        let clips = p.take_clips(selection);
        let rows: Vec<Vec<Clip>> = p.tracks.iter().map(|t| t.clips.iter().filter(|c| clips.contains(&c.id)).cloned().collect()).collect();
        // The rows from the first with something in it to the last.
        let used = |row: &Vec<Clip>| !row.is_empty();
        let (first, last) = (rows.iter().position(used)?, rows.iter().rposition(used)?);
        let mut rows = rows[first..=last].to_vec();
        let all = || rows.iter().flatten();
        let start = selection.range().map_or_else(|| all().map(|c| c.start).min().unwrap_or_default(), |r| self.snap(r.0));
        let end = selection.range().map_or_else(|| all().map(Clip::end).max().unwrap_or_default(), |r| self.snap(r.1));
        let sources = p.sources.iter().filter(|s| all().any(|c| c.source == s.id)).cloned().collect();
        rows.iter_mut().flatten().for_each(|c| c.start -= start);
        Some(Piece { sources, rows, length: end - start })
    }

    /// Puts a copy at `time` on `track` and those under it. A clip that is there is cut, and what comes after makes as much
    /// room as is needed. Gives the new clips.
    pub fn paste(&mut self, piece: &Piece, track: Option<Id>, time: Time) -> Vec<Id> {
        let time = self.snap(time.max(Time::ZERO));
        let first = track.and_then(|id| self.tracks.iter().position(|t| t.id == id)).unwrap_or(0);
        let ids: Vec<(Id, Id)> = piece.sources.iter().map(|s| (s.id, self.add_source(s.clone()))).collect();
        // It can come from a project with another sample rate.
        let length = self.snap(piece.length);
        let mut made = Vec::new();
        for (n, row) in piece.rows.iter().enumerate() {
            if first + n >= self.tracks.len() {
                self.add_track(String::new());
            }
            let track = self.tracks[first + n].id;
            if row.is_empty() {
                continue;
            }
            self.isolate(time, time, &[track]);
            let mut row = row.clone();
            self.snap_clips(&mut row);
            for clip in &mut row {
                clip.id = self.new_id();
                let known = |source: Id| ids.iter().find(|(from, _)| *from == source).map(|(_, to)| *to);
                clip.source = known(clip.source).unwrap_or(clip.source);
                // Noise from a file that isn't copied along is found in the sound again.
                clip.effects.iter_mut().for_each(|e| e.noise = e.noise.and_then(|n| Some(NoiseSample { source: known(n.source)?, ..n })));
                clip.start += time;
                made.push(clip.id);
            }
            let clips = &mut self.tracks[first + n].clips;
            let at = clips.partition_point(|c| c.start < time);
            if let Some(next) = clips.get(at).map(|c| c.start) {
                let end = (time + length).max(row.last().map_or(time, Clip::end));
                let by = (end - next).max(Time::ZERO);
                clips[at..].iter_mut().for_each(|c| c.start += by);
            }
            clips.splice(at..at, row);
        }
        made
    }

    /// Puts copies of clips right after them. Gives the copies.
    pub fn duplicate(&mut self, clips: &[Id]) -> Vec<Id> {
        let Some(piece) = self.copy(&Selection::Clips(clips.to_vec())) else { return Vec::new() };
        let own = || self.tracks.iter().map(|t| t.clips.iter().filter(|c| clips.contains(&c.id)));
        let track = own().position(|mut c| c.next().is_some()).map(|t| self.tracks[t].id);
        let end = own().flatten().map(Clip::end).max().unwrap_or_default();
        self.paste(&piece, track, end)
    }

    // One clip.

    /// Drags one end of a clip to `time`. It stops at the ends of its file and at its neighbours.
    pub fn trim(&mut self, clip: Id, edge: Edge, time: Time) -> bool {
        let Some((t, c)) = self.find(clip) else { return false };
        let time = self.snap(time);
        let clips = &self.tracks[t].clips;
        let old = clips[c].clone();
        let duration = self.source(old.source).map_or(Time::ZERO, |s| s.duration);
        // What the file has before the part that is played, and after it.
        let (before, after) = (old.offset, (duration - old.offset - old.span()).max(Time::ZERO));
        let (at_start, at_end) = if old.reversed { (after, before) } else { (before, after) };
        let whole = |t: Time| Time(t.0.div_euclid(self.sample().0) * self.sample().0);
        let shortest = self.shortest().min(old.length);
        let mut new = old.clone();
        match edge {
            Edge::Start => {
                let room = whole(at_start.scale(1.0 / old.speed));
                let least = (old.start - room).max(c.checked_sub(1).map_or(Time::ZERO, |p| clips[p].end()));
                new.start = time.clamp(least, old.end() - shortest);
                new.length = old.end() - new.start;
                if !old.reversed {
                    new.offset = (old.offset + (new.start - old.start).scale(old.speed)).max(Time::ZERO);
                }
            }
            Edge::End => {
                let room = whole(at_end.scale(1.0 / old.speed));
                let most = (old.end() + room).min(clips.get(c + 1).map_or(Time::MAX, |n| n.start));
                new.length = time.clamp(old.start + shortest, most) - old.start;
                if old.reversed {
                    new.offset = (old.offset + (old.length - new.length).scale(old.speed)).max(Time::ZERO);
                }
            }
        }
        new.settle_fades();
        let changed = new != old;
        self.tracks[t].clips[c] = new;
        changed
    }

    /// Cuts off what the clips across `time` have before or after it.
    pub fn trim_to(&mut self, time: Time, edge: Edge, only: &[Id]) -> bool {
        let clips = self.clips_across(time, only);
        clips.iter().filter(|&&c| self.trim(c, edge, time)).count() > 0
    }

    /// Moves clips by `by` in time and `down` tracks down, as near to there as they have room. They stay as they are to
    /// each other. Moved past the last track, they get new ones.
    pub fn move_clips(&mut self, clips: &[Id], by: Time, down: isize) {
        let mut moving: Vec<(usize, Clip)> = Vec::new();
        for (t, track) in self.tracks.iter_mut().enumerate() {
            moving.extend(track.clips.extract_if(.., |c| clips.contains(&c.id)).map(|c| (t, c)));
        }
        let (Some(top), Some(bottom), Some(first)) = (moving.iter().map(|m| m.0).min(), moving.iter().map(|m| m.0).max(), moving.iter().map(|m| m.1.start).min()) else { return };
        // The lowest of them can go one below the last track.
        let down = down.clamp(-(top as isize), self.tracks.len() as isize - bottom as isize);
        while self.tracks.len() <= bottom.saturating_add_signed(down) {
            self.add_track(String::new());
        }
        moving.iter_mut().for_each(|m| m.0 = m.0.saturating_add_signed(down));
        let by = self.snap(by).max(Time::ZERO - first);
        let fits = |by: Time| first + by >= Time::ZERO && moving.iter().all(|(t, c)| self.tracks[*t].clips.iter().all(|o| c.end() + by <= o.start || c.start + by >= o.end()));
        // Where one of them touches what is there.
        let touching = moving.iter().flat_map(|(t, c)| self.tracks[*t].clips.iter().flat_map(move |o| [o.start - c.end(), o.end() - c.start]));
        let nearest = [by, Time::ZERO - first].into_iter().chain(touching).filter(|&b| fits(b)).min_by_key(|b| (b.0 - by.0).abs());
        // After everything there is always room.
        let by = nearest.unwrap_or_else(|| self.duration() - first);
        for (t, mut clip) in moving {
            clip.start += by;
            let at = self.tracks[t].clips.partition_point(|c| c.start < clip.start);
            self.tracks[t].clips.insert(at, clip);
        }
    }

    /// Plays a clip faster or slower. It gets shorter or longer, and what comes after it makes the room it needs.
    pub fn set_speed(&mut self, clip: Id, speed: f64) {
        let Some((t, c)) = self.find(clip) else { return };
        let (sample, shortest) = (self.sample(), self.shortest());
        let clips = &mut self.tracks[t].clips;
        let clip = &mut clips[c];
        let speed = speed.clamp(SPEEDS.0, SPEEDS.1);
        let scale = clip.speed / speed;
        let to_sample = |t: Time| Time((t.0 as f64 / sample.0 as f64).round() as i64 * sample.0);
        clip.speed = speed;
        clip.length = to_sample(clip.length.scale(scale)).max(shortest.min(clip.length));
        (clip.fade_in, clip.fade_out) = (to_sample(clip.fade_in.scale(scale)), to_sample(clip.fade_out.scale(scale)));
        clip.settle_fades();
        let end = clip.end();
        if let Some(next) = clips.get(c + 1).map(|n| n.start) {
            let by = (end - next).max(Time::ZERO);
            clips[c + 1..].iter_mut().for_each(|c| c.start += by);
        }
    }

    /// Lets the selection come in or go out softly. The fade is as long as a range, whose clips are cut where it ends or
    /// begins, so what is beside it stays as loud as it was. On clips it is as long as `usual`, or half of a short one.
    pub fn fade(&mut self, selection: &Selection, edge: Edge, usual: Time) {
        let clips = match selection {
            Selection::None => return,
            Selection::Clips(clips) => clips.clone(),
            Selection::Range { from, to, tracks } => {
                let cut = if edge == Edge::Start { *from } else { *to };
                self.isolate(cut, cut, tracks);
                let (from, to) = (self.snap(*from), self.snap(*to));
                self.tracks.iter().filter(|t| tracks.contains(&t.id)).flat_map(|t| &t.clips).filter(|c| if edge == Edge::Start { c.start >= from && c.start < to } else { c.end() <= to && c.end() > from }).map(|c| c.id).collect()
            }
        };
        let sample = self.sample().0;
        for id in clips {
            let range = selection.range().map(|(from, to)| (self.snap(from), self.snap(to)));
            let Some(clip) = self.clip_mut(id) else { continue };
            let length = match (range, edge) {
                (None, _) => usual.min(Time(clip.length.0 / 2 / sample * sample)),
                (Some((_, to)), Edge::Start) => to.min(clip.end()) - clip.start,
                (Some((from, _)), Edge::End) => clip.end() - from.max(clip.start),
            };
            match edge {
                Edge::Start => {
                    clip.fade_in = length;
                    clip.fade_out = clip.fade_out.min(clip.length - length);
                }
                Edge::End => {
                    clip.fade_out = length;
                    clip.fade_in = clip.fade_in.min(clip.length - length);
                }
            }
        }
    }

    /// The clips of `only` that go on in the one right after them, which is one of them too.
    pub fn joinable(&self, only: &[Id]) -> Vec<Id> {
        let pairs = self.tracks.iter().flat_map(|t| t.clips.windows(2));
        pairs.filter(|p| only.contains(&p[0].id) && only.contains(&p[1].id) && p[0].continues_in(&p[1])).map(|p| p[0].id).collect()
    }

    /// Makes one clip again of those that were split.
    pub fn join(&mut self, clips: &[Id]) {
        // From the last, so each takes in what the ones after it have become.
        for id in self.joinable(clips).into_iter().rev() {
            let Some((t, c)) = self.find(id) else { continue };
            let next = self.tracks[t].clips.remove(c + 1);
            let clip = &mut self.tracks[t].clips[c];
            clip.length += next.length;
            clip.fade_out = next.fade_out;
            if clip.reversed {
                clip.offset = next.offset;
            }
        }
    }

    // Effects.

    /// The effects of a target. `None` for clips that differ, or something that isn't there.
    pub fn effects(&self, target: &Target) -> Option<&Vec<Effect>> {
        match target {
            Target::Clips(clips) => {
                let first = &self.clip(*clips.first()?)?.effects;
                clips.iter().all(|&c| self.clip(c).is_some_and(|c| c.effects == *first)).then_some(first)
            }
            Target::Track(id) => self.track(*id).map(|t| &t.effects),
            Target::Project => Some(&self.effects),
        }
    }

    /// Changes the effects of a target: those of every clip alike.
    pub fn change_effects(&mut self, target: &Target, change: impl Fn(&mut Vec<Effect>)) {
        match target {
            Target::Clips(clips) => clips.iter().for_each(|&c| self.clip_mut(c).into_iter().for_each(|c| change(&mut c.effects))),
            Target::Track(id) => self.track_mut(*id).into_iter().for_each(|t| change(&mut t.effects)),
            Target::Project => change(&mut self.effects),
        }
    }

    /// Adds an effect as it usually is after the others. Gives its number.
    pub fn add_effect(&mut self, target: &Target, kind: Kind) -> Id {
        let id = self.new_id();
        self.change_effects(target, |list| list.push(Effect::new(id, kind)));
        id
    }

    /// Changes one effect of a target.
    pub fn change_effect(&mut self, target: &Target, effect: Id, change: impl Fn(&mut Effect)) {
        self.change_effects(target, |list| list.iter_mut().filter(|e| e.id == effect).for_each(&change));
    }

    pub fn remove_effect(&mut self, target: &Target, effect: Id) {
        self.change_effects(target, |list| list.retain(|e| e.id != effect));
    }

    /// Moves an effect before or after its neighbours: the sound goes through them in order.
    pub fn move_effect(&mut self, target: &Target, effect: Id, by: isize) {
        self.change_effects(target, |list| {
            if let Some(from) = list.iter().position(|e| e.id == effect) {
                let to = from.saturating_add_signed(by).min(list.len() - 1);
                let moved = list.remove(from);
                list.insert(to, moved);
            }
        });
    }

    // Markers.

    pub fn add_marker(&mut self, time: Time) -> Id {
        let time = self.snap(time.max(Time::ZERO));
        if let Some(there) = self.markers.iter().find(|m| m.time == time) {
            return there.id;
        }
        let id = self.new_id();
        let at = self.markers.partition_point(|m| m.time < time);
        self.markers.insert(at, Marker { id, time, name: String::new() });
        id
    }

    pub fn move_marker(&mut self, id: Id, time: Time) {
        let time = self.snap(time.max(Time::ZERO));
        if let Some(marker) = self.markers.iter_mut().find(|m| m.id == id) {
            marker.time = time;
        }
        self.markers.sort_by_key(|m| m.time);
    }

    pub fn remove_marker(&mut self, id: Id) {
        self.markers.retain(|m| m.id != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(seconds: f64) -> Time {
        Time::from_seconds(seconds)
    }

    fn source(name: &str, seconds: f64) -> Source {
        Source { id: Id(0), path: name.into(), duration: s(seconds), channels: 2 }
    }

    /// A 10 s file on a track of its own, for each of the names.
    fn project(names: &[&str]) -> (Project, Vec<Id>, Vec<Id>) {
        let mut p = Project::default();
        let (mut tracks, mut clips) = (Vec::new(), Vec::new());
        for name in names {
            let id = p.add_source(source(name, 10.0));
            let track = p.add_track(String::new());
            let clip = p.new_clip(id).unwrap();
            clips.push(clip.id);
            p.insert(track, clip, Time::ZERO);
            tracks.push(track);
        }
        (p, tracks, clips)
    }

    /// The start, length and offset of the clips on track `t`, in seconds.
    fn spans(p: &Project, t: usize) -> Vec<(f64, f64, f64)> {
        assert!(p.is_valid());
        let round = |t: Time| (t.seconds() * 1000.0).round() / 1000.0;
        p.tracks[t].clips.iter().map(|c| (round(c.start), round(c.length), round(c.offset))).collect()
    }

    fn range(from: f64, to: f64, tracks: &[Id]) -> Selection {
        Selection::Range { from: s(from), to: s(to), tracks: tracks.to_vec() }
    }

    #[test]
    fn a_range_is_taken_out_with_or_without_closing_up() {
        let (p, tracks, _) = project(&["a"]);
        let mut q = p.clone();
        q.add_marker(s(3.0));
        q.add_marker(s(6.0));
        q.delete(&range(2.0, 5.0, &tracks), true);
        assert_eq!(spans(&q, 0), [(0.0, 2.0, 0.0), (2.0, 5.0, 5.0)]);
        assert_eq!(q.markers.iter().map(|m| m.time).collect::<Vec<_>>(), [s(3.0)], "one goes with its sound, and the other stays with its own");
        let mut q = p.clone();
        q.delete(&range(2.0, 5.0, &tracks), false);
        assert_eq!(spans(&q, 0), [(0.0, 2.0, 0.0), (5.0, 5.0, 5.0)]);
        // All of it, which leaves no file behind.
        let mut q = p;
        q.delete(&range(-1.0, 50.0, &tracks), true);
        assert!(q.is_empty() && q.sources.is_empty());
    }

    #[test]
    fn a_clip_leaves_its_place_empty_unless_it_is_closed() {
        let (mut p, tracks, clips) = project(&["a"]);
        let parts = [p.split(s(2.0), &[]), p.split(s(5.0), &[])].concat();
        let mut q = p.clone();
        q.delete(&Selection::Clips(vec![parts[0]]), false);
        assert_eq!(spans(&q, 0), [(0.0, 2.0, 0.0), (5.0, 5.0, 5.0)]);
        q.delete(&Selection::Clips(clips.clone()), true);
        assert_eq!(spans(&q, 0), [(3.0, 5.0, 5.0)]);
        p.delete(&Selection::Clips(vec![clips[0], parts[0]]), true);
        assert_eq!(spans(&p, 0), [(0.0, 5.0, 5.0)]);
        assert_eq!(p.tracks[0].id, tracks[0]);
    }

    #[test]
    fn pauses_are_taken_out_of_a_clip() {
        for (reversed, speed) in [(false, 1.0), (true, 1.0), (false, 2.0)] {
            let (mut p, _, clips) = project(&["a"]);
            p.set_speed(clips[0], speed);
            p.clip_mut(clips[0]).unwrap().reversed = reversed;
            let left = p.split(s(8.0 / speed), &[]);
            p.take_out(clips[0], &[(s(2.0), s(3.0)), (s(5.0), s(6.5))]);
            assert!(p.is_valid());
            let length = p.duration().seconds() * speed;
            assert!((length - 7.5).abs() < 1e-3, "{reversed} {speed}: {length}");
            assert_eq!(p.clips().count(), if reversed { 3 } else { 4 }, "one of them is at the end of what is played backwards");
            assert_eq!(left.len(), 1);
        }
    }

    #[test]
    fn pauses_between_two_samples_leave_no_gap() {
        // At this speed the pauses of the file begin and end between the samples of the timeline.
        for speed in [0.7, 1.3, 3.1] {
            let (mut p, _, clips) = project(&["a"]);
            p.set_speed(clips[0], speed);
            p.take_out(clips[0], &[(s(1.000_1), s(2.000_3)), (s(3.000_7), s(4.000_9)), (s(5.001_1), s(6.001_3))]);
            assert!(p.is_valid());
            for pair in p.tracks[0].clips.windows(2) {
                assert_eq!(pair[0].end(), pair[1].start, "{speed}");
                assert_eq!(p.snap(pair[1].start), pair[1].start, "{speed}");
            }
        }
    }

    #[test]
    fn keeping_a_range_starts_the_project_with_it() {
        let (p, tracks, _) = project(&["a", "b"]);
        let mut q = p.clone();
        q.keep(s(2.0), s(5.0), &tracks);
        assert_eq!((spans(&q, 0), spans(&q, 1)), (vec![(0.0, 3.0, 2.0)], vec![(0.0, 3.0, 2.0)]));
        // With other tracks around it stays in step with them.
        let mut q = p;
        q.keep(s(2.0), s(5.0), &tracks[..1]);
        assert_eq!((spans(&q, 0), spans(&q, 1)), (vec![(2.0, 3.0, 2.0)], vec![(0.0, 10.0, 0.0)]));
    }

    #[test]
    fn what_is_copied_is_pasted_between() {
        let (mut p, tracks, _) = project(&["a", "b"]);
        let piece = p.copy(&range(1.0, 3.0, &tracks[..1])).unwrap();
        assert_eq!(piece.length, s(2.0));
        assert_eq!(spans(&p, 0).len(), 1, "a copy changes nothing");
        let made = p.paste(&piece, Some(tracks[1]), s(4.0));
        assert_eq!(made.len(), 1);
        assert_eq!(spans(&p, 1), [(0.0, 4.0, 0.0), (4.0, 2.0, 1.0), (6.0, 6.0, 4.0)]);
        // Where there is room nothing moves.
        p.delete(&Selection::Clips(made), false);
        p.paste(&piece, Some(tracks[1]), s(4.0));
        assert_eq!(spans(&p, 1), [(0.0, 4.0, 0.0), (4.0, 2.0, 1.0), (6.0, 6.0, 4.0)]);
        // Into another project, with its file, and below its last track.
        let mut q = Project::default();
        let both = p.copy(&range(0.0, 1.0, &tracks)).unwrap();
        q.paste(&both, None, s(0.5));
        assert_eq!((q.sources.len(), spans(&q, 0), spans(&q, 1)), (2, vec![(0.5, 1.0, 0.0)], vec![(0.5, 1.0, 0.0)]));
        assert_eq!(p.copy(&Selection::None), None);
        assert_eq!(p.copy(&range(50.0, 60.0, &tracks)), None);
    }

    #[test]
    fn a_clip_of_one_sample_stays_apart_at_a_lower_rate() {
        let (mut p, _, _) = project(&["a"]);
        p.set_rate(96_000);
        p.split(p.time_of(384_000), &[]);
        p.split(p.time_of(384_001), &[]);
        assert_eq!(p.tracks[0].clips.len(), 3);
        p.set_rate(44_100);
        assert!(p.is_valid());
    }

    #[test]
    fn a_paste_at_another_rate_keeps_what_follows_on_a_sample() {
        let (mut p, tracks, _) = project(&["a"]);
        let first = p.time_of(1);
        let piece = p.copy(&Selection::Range { from: Time::ZERO, to: p.time_of(4801), tracks: tracks.clone() }).unwrap();
        p.set_rate(44_100);
        assert_ne!(p.snap(first), first);
        p.paste(&piece, None, Time::ZERO);
        assert_eq!(p.tracks[0].clips.len(), 2);
        assert!(p.clips().all(|c| p.snap(c.start) == c.start && p.snap(c.length) == c.length));
    }

    #[test]
    fn a_copied_range_keeps_the_silence_in_it() {
        let (mut p, tracks, _) = project(&["a"]);
        p.delete(&range(2.0, 4.0, &tracks), false);
        let piece = p.copy(&range(3.0, 5.0, &tracks)).unwrap();
        p.paste(&piece, None, s(0.0));
        assert_eq!(spans(&p, 0)[0], (1.0, 1.0, 4.0));
        assert_eq!(spans(&p, 0)[1], (2.0, 2.0, 0.0));
    }

    #[test]
    fn a_duplicate_comes_right_after() {
        let (mut p, _, clips) = project(&["a"]);
        let made = p.duplicate(&clips);
        assert_eq!(spans(&p, 0), [(0.0, 10.0, 0.0), (10.0, 10.0, 0.0)]);
        assert_eq!(p.tracks[0].clips[1].id, made[0]);
    }

    #[test]
    fn a_trim_stops_at_the_file_and_the_neighbours() {
        let (mut p, _, clips) = project(&["a"]);
        let a = clips[0];
        assert!(p.trim(a, Edge::Start, s(3.0)));
        assert!(p.trim(a, Edge::End, s(8.0)));
        assert_eq!(spans(&p, 0), [(3.0, 5.0, 3.0)]);
        p.trim(a, Edge::Start, s(-5.0));
        p.trim(a, Edge::End, s(50.0));
        assert_eq!(spans(&p, 0), [(0.0, 10.0, 0.0)]);
        assert!(!p.trim(a, Edge::End, s(50.0)));
        // Played backwards, its start is the end of its part of the file.
        p.clip_mut(a).unwrap().reversed = true;
        p.trim(a, Edge::Start, s(4.0));
        assert_eq!(spans(&p, 0), [(4.0, 6.0, 0.0)]);
        p.trim(a, Edge::End, s(9.0));
        assert_eq!(spans(&p, 0), [(4.0, 5.0, 1.0)]);
        // Never to nothing.
        p.trim(a, Edge::End, s(0.0));
        assert!(p.clip(a).unwrap().length > Time::ZERO);
    }

    #[test]
    fn a_split_leaves_the_same_sound() {
        for reversed in [false, true] {
            for speed in [1.0, 2.0] {
                let (mut p, _, clips) = project(&["a"]);
                p.set_speed(clips[0], speed);
                let c = p.clip_mut(clips[0]).unwrap();
                c.reversed = reversed;
                (c.fade_in, c.fade_out) = (s(1.0), s(1.0));
                let whole = c.clone();
                let right = p.split(s(2.0), &[])[0];
                assert!(p.is_valid());
                let (l, r) = (p.clip(clips[0]).unwrap(), p.clip(right).unwrap());
                assert_eq!((l.source_time(s(1.0)), r.source_time(s(3.0))), (whole.source_time(s(1.0)), whole.source_time(s(3.0))));
                assert_eq!((l.fade_in, l.fade_out, r.fade_in, r.fade_out), (s(1.0), Time::ZERO, Time::ZERO, s(1.0)));
                assert!(l.continues_in(r));
                p.join(&[clips[0], right]);
                assert_eq!(*p.clip(clips[0]).unwrap(), whole);
            }
        }
    }

    #[test]
    fn only_what_goes_on_is_joined() {
        let (mut p, tracks, clips) = project(&["a"]);
        let mut all = clips.clone();
        all.extend(p.split(s(2.0), &[]));
        all.extend(p.split(s(4.0), &[]));
        all.extend(p.split(s(6.0), &[]));
        p.clip_mut(all[2]).unwrap().volume = -3.0;
        assert_eq!(p.joinable(&all), [all[0]]);
        p.join(&all);
        assert_eq!(spans(&p, 0), [(0.0, 4.0, 0.0), (4.0, 2.0, 4.0), (6.0, 4.0, 6.0)]);
        p.delete(&range(1.0, 2.0, &tracks), true);
        let ids: Vec<Id> = p.clips().map(|c| c.id).collect();
        assert!(p.joinable(&ids).is_empty(), "something is missing between them");
    }

    #[test]
    fn clips_move_together_to_where_they_fit() {
        let (mut p, tracks, clips) = project(&["a", "b"]);
        let right = p.split(s(4.0), &[clips[0]])[0];
        // Past the end of the track there is room.
        p.move_clips(&[clips[0], right], s(2.5), 0);
        assert_eq!(spans(&p, 0), [(2.5, 4.0, 0.0), (6.5, 6.0, 4.0)]);
        // On the other track they would be over its clip: the nearest place is after it.
        p.move_clips(&[clips[0], right], s(5.0), 1);
        assert_eq!(spans(&p, 1)[1..], [(10.0, 4.0, 0.0), (14.0, 6.0, 4.0)]);
        assert!(p.tracks[0].clips.is_empty());
        // Not before the start, and to a new track.
        p.move_clips(&[right], s(-90.0), 5);
        assert_eq!((p.tracks.len(), spans(&p, 2)), (3, vec![(0.0, 6.0, 4.0)]));
        // Between two others that leave no room.
        p.move_clips(&[right], s(3.0), -1);
        assert_eq!(spans(&p, 1).len(), 3);
        assert_eq!(p.tracks[1].id, tracks[1]);
    }

    #[test]
    fn another_speed_makes_room() {
        let (mut p, _, clips) = project(&["a"]);
        p.split(s(4.0), &[]);
        p.set_speed(clips[0], 0.5);
        assert_eq!(spans(&p, 0), [(0.0, 8.0, 0.0), (8.0, 6.0, 4.0)]);
        p.set_speed(clips[0], 2.0);
        assert_eq!(spans(&p, 0), [(0.0, 2.0, 0.0), (8.0, 6.0, 4.0)]);
        assert_eq!(p.clip(clips[0]).unwrap().span(), s(4.0));
    }

    #[test]
    fn fades_are_as_long_as_what_is_selected() {
        let (p, tracks, clips) = project(&["a"]);
        let fades = |p: &Project| p.clips().map(|c| (c.fade_in.seconds(), c.fade_out.seconds())).collect::<Vec<_>>();
        let mut q = p.clone();
        q.fade(&range(0.0, 2.0, &tracks), Edge::Start, s(1.0));
        q.fade(&range(7.0, 10.0, &tracks), Edge::End, s(1.0));
        assert_eq!(fades(&q), [(2.0, 3.0)]);
        // In the middle the rest stays as loud as it was.
        let mut q = p.clone();
        q.fade(&range(4.0, 6.0, &tracks), Edge::End, s(1.0));
        assert_eq!((fades(&q), spans(&q, 0)), (vec![(0.0, 2.0), (0.0, 0.0)], vec![(0.0, 6.0, 0.0), (6.0, 4.0, 6.0)]));
        let mut q = p.clone();
        q.fade(&range(4.0, 6.0, &tracks), Edge::Start, s(1.0));
        assert_eq!((fades(&q), spans(&q, 0)), (vec![(0.0, 0.0), (2.0, 0.0)], vec![(0.0, 4.0, 0.0), (4.0, 6.0, 4.0)]));
        let mut q = p;
        q.fade(&Selection::Clips(clips), Edge::Start, s(1.0));
        assert_eq!(fades(&q), [(1.0, 0.0)]);
    }

    #[test]
    fn silence_pushes_what_comes_after() {
        let (mut p, tracks, _) = project(&["a"]);
        p.add_marker(s(5.0));
        p.insert_silence(s(3.0), s(2.0), &tracks);
        assert_eq!(spans(&p, 0), [(0.0, 3.0, 0.0), (5.0, 7.0, 3.0)]);
        assert_eq!(p.markers[0].time, s(7.0));
    }

    #[test]
    fn another_rate_keeps_clips_together() {
        let (mut p, _, _) = project(&["a"]);
        p.split(s(1.234_567), &[]);
        p.split(s(3.210_987), &[]);
        p.set_rate(44_100);
        assert!(p.is_valid());
        for pair in p.tracks[0].clips.windows(2) {
            assert_eq!(pair[0].end(), pair[1].start);
            assert_eq!(p.snap(pair[1].start), pair[1].start);
        }
    }

    #[test]
    fn tracks_are_copied_and_moved() {
        let (mut p, tracks, _) = project(&["a", "b"]);
        p.track_mut(tracks[0]).unwrap().volume = -6.0;
        let copy = p.duplicate_track(tracks[0]).unwrap();
        assert!(p.is_valid());
        assert_eq!((p.tracks.len(), p.tracks[1].id, p.tracks[1].volume), (3, copy, -6.0));
        assert_ne!(p.tracks[0].color, p.tracks[1].color);
        p.move_track(copy, 9);
        assert_eq!(p.tracks[2].id, copy);
        p.move_track(copy, -9);
        assert_eq!(p.tracks[0].id, copy);
        p.remove_track(tracks[1]);
        assert_eq!((p.tracks.len(), p.sources.len()), (2, 1));
    }

    #[test]
    fn effects_are_changed_on_every_clip_alike() {
        let (mut p, tracks, clips) = project(&["a"]);
        let parts = p.isolate(s(2.0), s(4.0), &tracks);
        let one = Target::Clips(parts.clone());
        let echo = p.add_effect(&one, Kind::Echo);
        let all: Vec<Id> = p.clips().map(|c| c.id).collect();
        assert_eq!((p.effects(&one).map(Vec::len), p.effects(&Target::Clips(all.clone()))), (Some(1), None), "the clips differ");
        // A split clip has its effects in both halves, and is joined again as long as they are the same.
        let half = p.split(s(3.0), &[])[0];
        let both = Target::Clips(vec![parts[0], half]);
        let limiter = p.add_effect(&both, Kind::Limiter);
        p.move_effect(&both, limiter, -1);
        p.change_effect(&both, echo, |e| e.values[0] = 500.0);
        let list = p.effects(&both).unwrap();
        assert_eq!((list[0].kind, list[1].values[0]), (Kind::Limiter, 500.0));
        assert_eq!(p.joinable(&all.iter().copied().chain([half]).collect::<Vec<_>>()), [parts[0]]);
        p.remove_effect(&Target::Clips(vec![half]), echo);
        assert!(p.joinable(&[parts[0], half]).is_empty());
        assert_eq!(p.effects(&Target::Track(tracks[0])).map(Vec::len), Some(0));
        p.add_effect(&Target::Project, Kind::Reverb);
        assert!(p.is_valid() && p.heard_duration() > p.duration());
        assert_eq!(clips.len(), 1);
    }

    /// Whatever is done in whatever order, the project stays in order, clips begin and end on samples and stay within their
    /// files.
    #[test]
    fn any_edits_leave_the_project_valid() {
        use crate::model::RATES;
        use crate::time::TICKS;
        for seed in 1..=300u64 {
            let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let mut random = |below: usize| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state % below.max(1) as u64) as usize
            };
            let (mut p, _, _) = project(&["a", "b"]);
            let mut piece = None;
            for step in 0..60 {
                let pick = |ids: Vec<Id>, n: usize| ids.get(n % ids.len().max(1)).copied().unwrap_or_default();
                let clip = pick(p.clips().map(|c| c.id).collect(), random(1000));
                let other = pick(p.clips().map(|c| c.id).collect(), random(1000));
                let track = pick(p.tracks.iter().map(|t| t.id).collect(), random(1000));
                let mut time = || Time(random((TICKS * 25) as usize) as i64);
                let (time, to, by) = (time(), time(), time() - Time(TICKS * 12));
                let (from, to) = (time.min(to), time.max(to));
                let edge = if random(2) == 0 { Edge::Start } else { Edge::End };
                let selection = match random(3) {
                    0 => Selection::Range { from, to, tracks: vec![track] },
                    1 => Selection::Range { from, to, tracks: p.tracks.iter().map(|t| t.id).collect() },
                    _ => Selection::Clips(vec![clip, other]),
                };
                let what = random(26);
                match what {
                    0 => {
                        let id = p.add_source(source(["a", "b", "c"][random(3)], 10.0));
                        let clip = p.new_clip(id).unwrap();
                        p.insert(track, clip, time);
                    }
                    1 => drop(p.split(time, &[])),
                    2 => drop(p.split(time, &[clip])),
                    3 | 4 => drop(p.trim(clip, edge, time)),
                    5 => drop(p.trim_to(time, edge, &[])),
                    6 | 7 => p.move_clips(&[clip, other], by, random(5) as isize - 2),
                    8 => drop(p.duplicate(&[clip, other])),
                    9 => p.delete(&selection, true),
                    10 => p.delete(&selection, false),
                    11 => p.set_speed(clip, [0.25, 0.37, 1.0, 1.7, 3.3, 4.0][random(6)]),
                    12 => drop(p.clip_mut(clip).map(|c| c.reversed = !c.reversed)),
                    13 => p.fade(&selection, edge, s(1.0)),
                    14 => p.join(&[clip, other]),
                    15 => p.join(&[]),
                    16 => piece = p.copy(&selection).or(piece),
                    17 | 18 => drop(piece.as_ref().map(|piece| p.paste(piece, Some(track).filter(|_| step % 2 == 0), time))),
                    19 => p.insert_silence(time, to - from, &[track]),
                    20 => p.take_out(clip, &[(from, to)]),
                    21 => p.set_rate(RATES[random(RATES.len())]),
                    22 => drop(p.duplicate_track(track)),
                    23 if p.tracks.len() > 1 => p.remove_track(track),
                    24 => p.move_track(track, if random(2) == 0 { 1 } else { -1 }),
                    25 if random(4) == 0 => p.keep(from, to, &[track]),
                    _ => drop(p.take_clips(&selection)),
                }
                let at = format!("seed {seed}, step {step}, edit {what}");
                assert!(p.is_valid(), "{at}");
                for c in p.clips() {
                    assert_eq!((c.start, c.length), (p.snap(c.start), p.snap(c.length)), "{at}: between samples");
                    let over = c.offset + c.span() - p.source(c.source).unwrap().duration;
                    // The shortest clip, 32 samples, stays as long when it is played faster, and is made longer from there when
                    // slower.
                    assert!(over.seconds() <= 0.005, "{at}: a clip plays {} s more than its file has", over.seconds());
                }
            }
            let text = serde_json::to_string(&p).unwrap();
            assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p, "seed {seed}");
        }
    }

    #[test]
    fn a_selection_forgets_what_is_gone() {
        let (mut p, tracks, clips) = project(&["a", "b"]);
        let mut a = Selection::Clips(clips.clone());
        let mut b = range(0.0, 1.0, &tracks[..1]);
        p.remove_track(tracks[0]);
        a.retain(&p);
        b.retain(&p);
        assert_eq!((a, b), (Selection::Clips(vec![clips[1]]), Selection::None));
    }
}
