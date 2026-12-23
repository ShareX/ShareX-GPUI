//! Where the mouse pointer was during a recording made by ShareX, and when it clicked: what automatic zooms, click effects
//! and a drawn pointer go by. It holds nothing but places in the recorded picture and times.
//!
//! The recorder saves it in ShareX's own folder, not beside the video, and it is found by the video's contents: it stays with
//! the video when that is moved or renamed.

use crate::time::Time;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How many recordings' pointers are kept: the oldest go first.
const KEPT: usize = 300;

/// Times are milliseconds of the recording; places are parts of its width and height, outside 0 to 1 when the pointer was
/// outside the picture.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PointerTrack {
    /// Whether the recording shows the pointer itself.
    #[serde(default)]
    pub drawn: bool,
    #[serde(default)]
    pub moves: Vec<(u32, f32, f32)>,
    #[serde(default)]
    pub clicks: Vec<(u32, f32, f32)>,
}

/// Copies of a project share the pointers of its recordings, and history compares them at every edit: thousands of places
/// are not gone through for what is the same one.
impl PartialEq for PointerTrack {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || (self.drawn, &self.moves, &self.clicks) == (other.drawn, &other.moves, &other.clicks)
    }
}

fn millis(time: Time) -> f64 {
    time.seconds() * 1000.0
}

impl PointerTrack {
    /// Adds a place, unless the pointer stayed.
    pub fn moved(&mut self, at: u32, x: f32, y: f32) {
        match self.moves.last() {
            Some(&(_, lx, ly)) if lx == x && ly == y => {}
            Some(&(last, lx, ly)) => {
                // It stayed there until now: without this it would seem to drift for all that time.
                if at.saturating_sub(last) > 40 {
                    self.moves.push((at - 1, lx, ly));
                }
                self.moves.push((at, x, y));
            }
            None => self.moves.push((at, x, y)),
        }
    }

    /// Moves every time by `by` milliseconds, to where the video's own clock starts.
    pub fn shift(&mut self, by: i64) {
        let shifted = |t: u32| (i64::from(t) + by).clamp(0, i64::from(u32::MAX)) as u32;
        self.moves.iter_mut().for_each(|m| m.0 = shifted(m.0));
        self.clicks.iter_mut().for_each(|c| c.0 = shifted(c.0));
    }

    /// Where the pointer is at `ms`.
    fn at(&self, ms: f64) -> Option<(f64, f64)> {
        let next = self.moves.partition_point(|m| f64::from(m.0) <= ms);
        let point = |m: &(u32, f32, f32)| (f64::from(m.1), f64::from(m.2));
        let (Some(before), Some(after)) = (next.checked_sub(1).map(|i| &self.moves[i]), self.moves.get(next)) else {
            // Before the first place, or after the last.
            return self.moves.get(next).or(self.moves.last()).map(point);
        };
        let part = (ms - f64::from(before.0)) / f64::from((after.0 - before.0).max(1));
        let ((ax, ay), (bx, by)) = (point(before), point(after));
        Some((ax + (bx - ax) * part, ay + (by - ay) * part))
    }

    /// Where the pointer is at `time` with its moves smoothed: the mean over about `width` around it, what is near
    /// counting most. The same at any frame rate and from any start.
    pub fn smoothed(&self, time: Time, width: f64) -> Option<(f64, f64)> {
        const STEPS: i32 = 12;
        let now = millis(time);
        if width <= 0.001 {
            return self.at(now);
        }
        let (mut x, mut y, mut sum) = (0.0, 0.0, 0.0);
        for step in -STEPS..=STEPS {
            let off = f64::from(step) / f64::from(STEPS);
            let weight = (-off * off * 4.0).exp();
            let (px, py) = self.at(now + off * width * 500.0)?;
            (x, y, sum) = (x + px * weight, y + py * weight, sum + weight);
        }
        Some((x / sum, y / sum))
    }

    /// The clicks from `from` up to `to`, with their times.
    pub fn clicks_between(&self, from: Time, to: Time) -> impl Iterator<Item = (Time, (f64, f64))> + '_ {
        let (from, to) = (millis(from), millis(to));
        let inside = self.clicks.iter().filter(move |c| (from..to).contains(&f64::from(c.0)));
        inside.map(|c| (Time::from_seconds(f64::from(c.0) / 1000.0), (f64::from(c.1), f64::from(c.2))))
    }
}

/// A name for a file by what is in it: its length, its start and its end.
fn fingerprint(video: &Path) -> Result<String> {
    const PART: u64 = 256 * 1024;
    let mut file = std::fs::File::open(video)?;
    let length = file.metadata()?.len();
    let mut hash = Sha256::new();
    hash.update(length.to_le_bytes());
    let mut part = Vec::new();
    (&mut file).take(PART).read_to_end(&mut part)?;
    hash.update(&part);
    if length > PART {
        part.clear();
        file.seek(SeekFrom::Start(length.saturating_sub(PART).max(PART)))?;
        file.take(PART).read_to_end(&mut part)?;
        hash.update(&part);
    }
    Ok(hash.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect())
}

fn file_for(folder: &Path, video: &Path) -> Result<PathBuf> {
    Ok(folder.join(format!("{}.json", fingerprint(video)?)))
}

/// Keeps the pointer of a recording in `folder`.
pub fn save(track: &PointerTrack, folder: &Path, video: &Path) -> Result<()> {
    std::fs::create_dir_all(folder).with_context(|| format!("{} can't be made", folder.display()))?;
    std::fs::write(file_for(folder, video)?, serde_json::to_vec(track)?)?;
    let mut files: Vec<_> = std::fs::read_dir(folder)?
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    if files.len() > KEPT {
        files.sort();
        for (_, old) in &files[..files.len() - KEPT] {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(())
}

/// The pointer of a recording, when `folder` has it.
pub fn load(folder: &Path, video: &Path) -> Option<Arc<PointerTrack>> {
    let file = file_for(folder, video).ok()?;
    let json = std::fs::read(&file).ok()?;
    serde_json::from_slice(&json).inspect_err(|e| log::warn!("{}: {e}", file.display())).ok().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(v: f64) -> Time {
        Time::from_seconds(v / 1000.0)
    }

    #[test]
    fn the_pointer_moves_between_places_and_stays_between_moves() {
        let mut t = PointerTrack::default();
        for (at, x) in [(0, 0.0), (20, 0.1), (40, 0.1), (900, 0.1), (1000, 0.5)] {
            t.moved(at, x, 0.5);
        }
        assert_eq!(t.moves.len(), 4, "a rest is one place until just before it ends");
        assert!((t.at(10.0).unwrap().0 - 0.05).abs() < 1e-6);
        assert!((t.at(950.0).unwrap().0 - 0.1).abs() < 1e-6, "it doesn't drift");
        assert_eq!(t.at(5000.0).unwrap().0, 0.5);
        assert_eq!(PointerTrack::default().smoothed(ms(5.0), 0.3), None);
        // Smoothed, a jump becomes a slide around it.
        let before = t.smoothed(ms(900.0), 0.6).unwrap().0;
        let during = t.smoothed(ms(1000.0), 0.6).unwrap().0;
        assert!(0.1 < before && before < during && during < 0.5, "{before} {during}");
        assert!((t.smoothed(ms(3000.0), 0.6).unwrap().0 - 0.5).abs() < 1e-6);
    }

    #[test]
    fn it_is_found_by_the_videos_contents() {
        let folder = sharex_test_support::temp_dir("pointer");
        let (a, b) = (folder.join("a.mp4"), folder.join("b.mp4"));
        std::fs::write(&a, vec![7; 600_000]).unwrap();
        let mut other = vec![7; 600_000];
        other[599_999] = 8;
        std::fs::write(&b, &other).unwrap();
        let mut track = PointerTrack { drawn: true, moves: vec![(5, 0.25, 0.5)], clicks: vec![(9, 0.5, 0.5)] };
        track.shift(-6);
        assert_eq!((track.moves[0].0, track.clicks[0].0), (0, 3));
        let kept = folder.join("pointers");
        save(&track, &kept, &a).unwrap();
        assert!(load(&kept, &b).is_none());
        std::fs::rename(&a, folder.join("moved.mp4")).unwrap();
        assert_eq!(*load(&kept, &folder.join("moved.mp4")).unwrap(), track);
    }
}
