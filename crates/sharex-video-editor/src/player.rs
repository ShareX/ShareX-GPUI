//! Plays a project: pictures a little ahead of time on one thread, sound on another, and a clock that follows the sound
//! as it is heard. The window asks for the picture to show whenever it draws.

use crate::compositor::{Compositor, Image};
use crate::mixer::{sample_at, Mixer, RATE};
use crate::model::{Id, Project};
use crate::time::{Time, TICKS};
use sharex_ffmpeg::DecodeOptions;
use sharex_media::clock::Clock;
use sharex_media::AudioOutput;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How many pictures are drawn ahead. They bridge a slow one: a cut to another file, a scene that is hard to decode.
const AHEAD: usize = 8;
/// How many must be ready before the sound starts.
const READY: usize = 3;
/// Sound mixed at a time, in samples.
const BLOCK: usize = 960;
/// How much sound the output holds, in seconds.
const BUFFER: f64 = 0.08;

struct State {
    project: Arc<Project>,
    /// The preview's size in pixels.
    size: (u32, u32),
    /// Where the playhead is, while nothing plays. While something does, the least it can be.
    position: Time,
    /// Another time to show while nothing plays. The playhead stays where it is.
    peek: Option<Time>,
    playing: bool,
    /// Goes up with every start, stop and jump: a thread that sees another number starts over.
    epoch: u64,
    /// Goes up when the pictures already drawn are out of date.
    stale: u64,
    /// The epoch whose first pictures are ready.
    ready: u64,
    /// The time that is heard, once the sound of this epoch runs.
    clock: Option<Clock>,
    frames: VecDeque<(Time, Image)>,
    /// What was drawn last while paused: the epoch, the state of `stale` and the time.
    drawn: Option<(u64, u64, Time)>,
    volume: f32,
    /// The files whose pictures could not be read, and those whose sound could not, with the reasons.
    broken: HashMap<PathBuf, String>,
    silent: HashMap<PathBuf, String>,
    error: Option<String>,
    retry: bool,
    /// A zoom left out while paused, as it is being set.
    bypass: Option<Id>,
    /// The only part that is played, for a trim.
    range: Option<(Time, Time)>,
    quit: bool,
}

impl State {
    fn now(&self) -> Time {
        match self.clock.filter(|_| self.playing) {
            Some(clock) => clock.now().clamp(self.position, self.end().max(self.position)),
            None => self.position,
        }
    }

    /// Where playback stops.
    fn end(&self) -> Time {
        let end = self.project.duration();
        self.range.map_or(end, |(_, to)| to.min(end))
    }

    /// Whether playback can be at `time`.
    fn plays_at(&self, time: Time) -> bool {
        self.range.is_none_or(|(from, to)| from <= time && time < to)
    }

    /// The time of the picture shown with the playhead at `time`: at the very end, the last one, also of a part.
    fn picture_time(&self, time: Time) -> Time {
        let rate = self.project.canvas.rate;
        let last = if self.range.is_some_and(|(_, to)| to == time) { time } else { self.project.duration() };
        rate.time_of(rate.frame_at(time.min(last - Time(1)).max(Time::ZERO)))
    }

    /// What the picture shown while paused must be drawn from, as in `drawn`.
    fn paused_picture(&self) -> (u64, u64, Time) {
        (self.epoch, self.stale, self.picture_time(self.peek.unwrap_or(self.position)))
    }

    fn stop(&mut self) {
        self.playing = false;
        self.clock = None;
        self.epoch += 1;
        self.frames.clear();
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Tells the window there is something new to draw.
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, most: Duration) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, most).unwrap_or_else(std::sync::PoisonError::into_inner).0
    }
}

/// Plays one project. Every call returns at once.
pub struct Player {
    shared: Arc<Shared>,
    /// The thread that draws, which holds the graphics device.
    pictures: Option<JoinHandle<()>>,
}

impl Player {
    /// `notify` runs on the player's threads whenever there is a new picture or playback stops by itself.
    pub fn new(project: Arc<Project>, notify: impl Fn() + Send + Sync + 'static) -> Self {
        let state = State {
            project,
            size: (0, 0),
            position: Time::ZERO,
            peek: None,
            playing: false,
            epoch: 0,
            stale: 0,
            ready: u64::MAX,
            clock: None,
            frames: VecDeque::new(),
            drawn: None,
            volume: 1.0,
            broken: HashMap::new(),
            silent: HashMap::new(),
            error: None,
            retry: false,
            bypass: None,
            range: None,
            quit: false,
        };
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new(), notify: Box::new(notify) });
        let start = |name: &str, run: fn(&Shared)| {
            let shared = shared.clone();
            // Drawing and FFmpeg want more stack than a thread gets by default.
            std::thread::Builder::new()
                .name(name.into())
                .stack_size(8 << 20)
                .spawn(move || run(&shared))
                .inspect_err(|e| log::error!("the Video editor's {name} thread could not start: {e}"))
                .ok()
        };
        let pictures = start("video-editor-picture", draw_pictures);
        start("video-editor-sound", play_sound);
        Self { shared, pictures }
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.shared.lock());
        self.shared.changed.notify_all();
    }

    pub fn set_project(&self, project: Arc<Project>) {
        self.change(|s| {
            if Arc::ptr_eq(&s.project, &project) {
                return;
            }
            let now = s.now();
            s.project = project;
            s.stale += 1;
            if s.playing {
                s.frames.clear();
                s.position = now;
            } else {
                // A picture not taken yet stays until the next is drawn: a drag changes the project more often than the window
                // draws, which would never get one.
                s.position = s.position.min(s.project.duration().max(Time::ZERO));
            }
        });
    }

    /// The preview's size in pixels.
    pub fn set_size(&self, size: (u32, u32)) {
        self.change(|s| {
            if s.size != size {
                s.size = size;
                s.stale += 1;
                s.frames.clear();
            }
        });
    }

    /// Leaves the zoom `clip` out of the picture while nothing plays, so the window can show where it moves in.
    pub fn set_bypass(&self, clip: Option<Id>) {
        self.change(|s| {
            if s.bypass != clip {
                s.bypass = clip;
                s.stale += u64::from(!s.playing);
            }
        });
    }

    /// Plays only what is from the first time up to the second, or everything again with `None`. The playhead can still be
    /// anywhere.
    pub fn set_range(&self, range: Option<(Time, Time)>) {
        // The window says it every time it draws.
        if self.shared.lock().range == range {
            return;
        }
        self.change(|s| {
            let now = s.now();
            s.range = range;
            if s.playing {
                // What was drawn ahead can be past the new end.
                s.frames.clear();
                s.stale += 1;
                s.position = now;
                if !s.plays_at(now) {
                    s.position = s.picture_time(now);
                    s.stop();
                }
            }
        });
    }

    /// Plays on from the playhead, or from the start when it is at the end or outside of the part that is played.
    pub fn play(&self) {
        self.change(|s| {
            let end = s.end();
            if s.playing || end <= Time::ZERO {
                return;
            }
            if s.picture_time(s.position) >= s.picture_time(end) || !s.plays_at(s.position) {
                s.position = s.range.map_or(Time::ZERO, |(from, _)| from);
            }
            s.playing = true;
            s.clock = None;
            s.epoch += 1;
            s.frames.clear();
        });
    }

    pub fn pause(&self) {
        self.change(|s| {
            if s.playing {
                s.position = s.picture_time(s.now());
                s.stop();
            }
        });
    }

    pub fn toggle(&self) {
        if self.is_playing() { self.pause() } else { self.play() }
    }

    /// Moves the playhead; playback goes on from there, unless that is outside of the part that is played.
    pub fn seek(&self, time: Time) {
        self.change(|s| {
            let time = s.project.canvas.rate.snap(time).clamp(Time::ZERO, s.project.duration().max(Time::ZERO));
            if s.playing || s.position != time {
                s.playing &= s.plays_at(time);
                s.position = time;
                s.clock = None;
                s.epoch += 1;
                s.frames.clear();
            }
        });
    }

    /// Shows the picture at `time` while nothing plays, or the playhead's again with `None`. The playhead stays.
    pub fn peek(&self, time: Option<Time>) {
        // The window says it every time it draws.
        let mut s = self.shared.lock();
        if s.peek != time {
            s.peek = time;
            drop(s);
            self.shared.changed.notify_all();
        }
    }

    pub fn position(&self) -> Time {
        self.shared.lock().now()
    }

    pub fn is_playing(&self) -> bool {
        self.shared.lock().playing
    }

    /// How loud the preview is, 0 to 1. The export doesn't know it.
    pub fn set_volume(&self, volume: f32) {
        self.change(|s| s.volume = volume.clamp(0.0, 1.0));
    }

    /// The picture to show now, if it is another than the last one given.
    pub fn take_picture(&self) -> Option<Image> {
        let mut s = self.shared.lock();
        let until = if s.playing { s.now() } else { Time::MAX };
        let due = s.frames.iter().take_while(|(time, _)| *time <= until).count();
        // A picture whose time has passed makes room for the next.
        let newest = s.frames.drain(..due).next_back().map(|(_, image)| image);
        drop(s);
        if newest.is_some() {
            self.shared.changed.notify_all();
        }
        newest
    }

    /// [`Self::take_picture`], but while nothing plays it waits up to `most` for the picture of the last change, so the
    /// window can show it together with what it draws itself.
    pub fn take_picture_within(&self, most: Duration) -> Option<Image> {
        let until = Instant::now() + most;
        let mut s = self.shared.lock();
        while !s.playing && s.size.0 > 0 && s.size.1 > 0 && s.drawn != Some(s.paused_picture()) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = self.shared.wait(s, left);
        }
        drop(s);
        self.take_picture()
    }

    /// The media files that could not be read, with the reasons.
    pub fn broken(&self) -> HashMap<PathBuf, String> {
        let s = self.shared.lock();
        s.silent.iter().chain(&s.broken).map(|(path, reason)| (path.clone(), reason.clone())).collect()
    }

    /// Why the pictures of one of the files can't be drawn, if so.
    pub fn unseen(&self) -> Option<String> {
        self.shared.lock().broken.values().next().cloned()
    }

    /// Why nothing can be drawn at all, if so.
    pub fn error(&self) -> Option<String> {
        self.shared.lock().error.clone()
    }

    /// Tries again to read the files that could not be read.
    pub fn retry(&self) {
        self.change(|s| {
            s.retry = true;
            s.stale += 1;
            s.frames.clear();
            // Every start of the sound tries again by itself.
            s.silent.clear();
        });
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.change(|s| s.quit = true);
        // ShareX may exit right after this, and the graphics driver crashes if a thread still uses it then. A picture takes a
        // few milliseconds, but a driver that is only starting on a busy computer takes seconds. A file that hangs doesn't
        // hold ShareX up for longer than this.
        let until = Instant::now() + Duration::from_secs(5);
        while self.pictures.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn draw_pictures(shared: &Shared) {
    let mut compositor = None;
    // The next picture while playing.
    let mut next = (u64::MAX, u64::MAX, Time::ZERO);
    // A lost graphics device was replaced for the picture being drawn.
    let mut replaced = false;
    let mut state = shared.lock();
    loop {
        if state.quit {
            return;
        }
        let rate = state.project.canvas.rate;
        let end = state.end();
        let time = if state.playing {
            if (next.0, next.1) != (state.epoch, state.stale) {
                next = (state.epoch, state.stale, state.picture_time(state.now()));
            }
            // Behind: on to the picture due next.
            let now = state.picture_time(state.now());
            if state.clock.is_some() && next.2 < now {
                next.2 = now + rate.frame();
            }
            let over = next.2 >= end;
            if state.ready != state.epoch && (over || state.frames.len() >= READY) {
                state.ready = state.epoch;
                shared.changed.notify_all();
            }
            // Whether or not everything was drawn: pictures nobody takes (the window is minimized) leave no room for the
            // last one, which is drawn once playback has stopped.
            if state.now() >= end {
                state.position = end;
                state.stop();
                drop(state);
                (shared.notify)();
                state = shared.lock();
                continue;
            }
            if over || state.frames.len() >= AHEAD {
                state = shared.wait(state, Duration::from_millis(10));
                continue;
            }
            next.2
        } else {
            let wanted = state.paused_picture();
            if state.drawn == Some(wanted) || state.size.0 == 0 || state.size.1 == 0 {
                state = shared.wait(state, Duration::from_secs(60));
                continue;
            }
            wanted.2
        };
        if state.size.0 == 0 || state.size.1 == 0 {
            state = shared.wait(state, Duration::from_millis(100));
            continue;
        }
        let (project, size, asked) = (state.project.clone(), state.size, (state.epoch, state.stale));
        let retry = std::mem::take(&mut state.retry);
        let bypass = state.bypass.filter(|_| !state.playing);
        drop(state);

        let made = match &mut compositor {
            Some(c) => Ok(c),
            None => Compositor::new(DecodeOptions::default()).map(|c| compositor.insert(c)),
        };
        let result = made.and_then(|c| {
            if retry {
                c.forget_broken();
            }
            c.release_unused(&project);
            c.set_bypass(bypass);
            c.render(&project, time, size)
        });

        let lost = compositor.as_ref().is_some_and(Compositor::is_lost);
        if lost {
            compositor = None;
        }
        state = shared.lock();
        if lost && result.is_err() && !std::mem::replace(&mut replaced, true) {
            continue;
        }
        replaced &= result.is_err();
        // A jump or an edit meanwhile: the picture is out of date. While paused it is shown all the same, so a drag that
        // changes something faster than it can be drawn still shows progress.
        let current = (state.epoch, state.stale) == asked;
        match result {
            Ok(image) => {
                state.error = None;
                if let Some(c) = &compositor {
                    state.broken.clone_from(c.broken());
                }
                if state.playing && current {
                    state.frames.push_back((time, image));
                    next.2 = rate.time_of(rate.frame_at(time) + 1);
                } else if !state.playing && size == state.size {
                    state.frames.clear();
                    state.frames.push_back((time, image));
                }
                state.drawn = (!state.playing).then_some((asked.0, asked.1, time));
            }
            Err(e) => {
                log::error!("the preview can't be drawn: {e:#}");
                state.error = Some(format!("{e:#}"));
                state.drawn = Some((asked.0, asked.1, time));
                if state.playing {
                    state.position = time;
                    state.stop();
                }
            }
        }
        shared.changed.notify_all();
        drop(state);
        (shared.notify)();
        state = shared.lock();
    }
}

fn play_sound(shared: &Shared) {
    let mut state = shared.lock();
    loop {
        while !state.quit && !(state.playing && state.ready == state.epoch) {
            state = shared.wait(state, Duration::from_secs(60));
        }
        if state.quit {
            return;
        }
        let (epoch, start) = (state.epoch, state.position);
        drop(state);
        run_sound(shared, epoch, start);
        state = shared.lock();
        // Until the next start.
        while !state.quit && state.epoch == epoch && state.playing {
            state = shared.wait(state, Duration::from_millis(50));
        }
    }
}

/// Plays the sound from `start` and sets the clock by it, until something else is asked for. Without a sound output the
/// clock runs by itself.
fn run_sound(shared: &Shared, epoch: u64, start: Time) {
    let mut output = AudioOutput::open(RATE, 2, BUFFER);
    let mut mixer = Mixer::default();
    let first = sample_at(start);
    let mut written = 0;
    let mut block = vec![0.0; BLOCK * 2];
    // Without an output the clock runs alone, from here unless the sound set it already.
    let run_alone = || {
        let mut state = shared.lock();
        // Looking for an output takes a while: a jump meanwhile starts a clock of its own.
        if state.epoch == epoch && state.clock.is_none() {
            state.clock = Some(Clock::start(start));
            shared.changed.notify_all();
        }
    };
    if output.is_none() {
        return run_alone();
    }
    loop {
        let state = shared.lock();
        if state.quit || state.epoch != epoch || !state.playing {
            return;
        }
        let (project, volume) = (state.project.clone(), state.volume);
        drop(state);
        mixer.mix(&project, first + written, &mut block);
        block.iter_mut().for_each(|s| *s *= volume);
        let latency = output.as_mut().and_then(|o| o.write(&block).then(|| o.latency()));
        let Some(latency) = latency else {
            // The device went away. Another may have taken its place; if not, the clock runs on alone.
            output = AudioOutput::open(RATE, 2, BUFFER);
            if output.is_none() {
                return run_alone();
            }
            continue;
        };
        written += BLOCK as i64;
        let heard = start + Time((written as f64 - latency * f64::from(RATE)) as i64 * (TICKS / i64::from(RATE)));
        let mut state = shared.lock();
        if state.epoch != epoch {
            return;
        }
        if state.silent.len() != mixer.broken().len() {
            state.silent.clone_from(mixer.broken());
        }
        // Slowing down to the sound never takes the playhead back.
        state.position = state.now();
        state.clock = Some(Clock::follow(state.clock, heard));
    }
}
