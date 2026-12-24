//! Plays a project on a thread of its own, and knows what is heard at the moment. The window asks for that whenever it
//! draws.

use crate::engine::{Engine, Levels};
use crate::library::Library;
use crate::measure::{questions, Measures};
use crate::model::Project;
use sharex_media::clock::Clock;
use sharex_media::time::Time;
use sharex_media::AudioOutput;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Sound mixed at a time, in samples.
const BLOCK: usize = 512;
/// How much sound the output holds, in seconds.
const BUFFER: f64 = 0.08;

struct State {
    project: Arc<Project>,
    /// Where the playhead is, while nothing plays.
    position: Time,
    playing: bool,
    /// Goes up with every start, stop and jump: a thread that sees another number starts over.
    epoch: u64,
    /// The only part that is played.
    range: Option<(Time, Time)>,
    looping: bool,
    volume: f32,
    /// How much of what was written since the start is heard.
    clock: Option<Clock>,
    /// From which written sample on it is which of the project: more than one when it went round.
    runs: VecDeque<(i64, i64)>,
    written: i64,
    /// How loud what was written is, by its first sample.
    levels: VecDeque<(i64, Levels)>,
    broken: HashMap<PathBuf, String>,
    quit: bool,
}

impl State {
    /// The written sample that is heard now.
    fn heard(&self) -> i64 {
        self.clock.map_or(0, |c| self.project.sample_at(c.now()).clamp(0, self.written))
    }

    fn now(&self) -> Time {
        let heard = self.heard();
        match self.runs.iter().rev().find(|r| r.0 <= heard).filter(|_| self.playing && self.clock.is_some()) {
            Some((from, sample)) => self.project.time_of(sample + heard - from),
            None => self.position,
        }
    }

    /// What is played: the range, or everything.
    fn part(&self) -> (Time, Time) {
        self.range.unwrap_or((Time::ZERO, self.project.heard_duration()))
    }

    fn stop(&mut self) {
        self.playing = false;
        self.start_over();
    }

    fn start_over(&mut self) {
        self.epoch += 1;
        self.clock = None;
        self.runs.clear();
        self.levels.clear();
        self.written = 0;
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
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Plays one project. Every call returns at once.
pub struct Player {
    shared: Arc<Shared>,
    measures: Arc<Measures>,
}

impl Player {
    /// `notify` runs on the player's thread when playback stops by itself or a file turns out not to be readable.
    pub fn new(project: Arc<Project>, library: Arc<Library>, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_output(project, library, |rate| AudioOutput::open(rate, 2, BUFFER), notify)
    }

    /// One that nobody hears, for tests: it plays as fast as one that is heard.
    pub fn silent(project: Arc<Project>, library: Arc<Library>, notify: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_output(project, library, |_| None, notify)
    }

    fn with_output(project: Arc<Project>, library: Arc<Library>, open: fn(u32) -> Option<AudioOutput>, notify: impl Fn() + Send + Sync + 'static) -> Self {
        let measures = Arc::new(Measures::default());
        measures.want(questions(&project).into_iter().map(|(_, q)| Arc::new(q)));
        let state = State {
            project,
            position: Time::ZERO,
            playing: false,
            epoch: 0,
            range: None,
            looping: false,
            volume: 1.0,
            clock: None,
            runs: VecDeque::new(),
            written: 0,
            levels: VecDeque::new(),
            broken: HashMap::new(),
            quit: false,
        };
        let shared = Arc::new(Shared { state: Mutex::new(state), changed: Condvar::new(), notify: Box::new(notify) });
        let told = shared.clone();
        measures.work(library.clone(), move || (told.notify)());
        let (thread, known) = (shared.clone(), measures.clone());
        if let Err(e) = std::thread::Builder::new().name("audio-editor-player".into()).stack_size(8 << 20).spawn(move || run(&thread, library, known, open)) {
            log::error!("the Audio editor's player could not start: {e}");
        }
        Self { shared, measures }
    }

    fn change<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let result = f(&mut self.shared.lock());
        self.shared.changed.notify_all();
        result
    }

    /// Goes on with the project as it is now. What was changed is heard as soon as what is mixed already has been.
    pub fn set_project(&self, project: Arc<Project>) {
        self.measures.want(questions(&project).into_iter().map(|(_, q)| Arc::new(q)));
        self.change(|s| {
            let now = s.now();
            // The output is open for one rate.
            if s.project.rate != project.rate && s.playing {
                s.position = now;
                s.start_over();
            }
            s.project = project;
            if !s.playing {
                s.position = s.position.min(s.project.duration());
            }
        });
    }

    /// Plays only what is from the first time up to the second, or everything again with `None`.
    pub fn set_range(&self, range: Option<(Time, Time)>) {
        self.change(|s| {
            if s.range != range {
                s.position = s.now();
                s.range = range;
                if s.playing {
                    s.start_over();
                }
            }
        });
    }

    /// Whether it starts again at the end.
    pub fn set_looping(&self, looping: bool) {
        self.change(|s| s.looping = looping);
    }

    pub fn is_looping(&self) -> bool {
        self.shared.lock().looping
    }

    /// Plays on from the playhead, or from the start of what is played when it is not in there.
    pub fn play(&self) {
        self.change(|s| {
            let (from, to) = s.part();
            if s.playing || to <= from {
                return;
            }
            if s.position < from || s.position >= to {
                s.position = from;
            }
            s.playing = true;
            s.start_over();
        });
    }

    pub fn pause(&self) {
        self.change(|s| {
            if s.playing {
                s.position = s.now();
                s.stop();
            }
        });
    }

    pub fn toggle(&self) {
        if self.is_playing() { self.pause() } else { self.play() }
    }

    /// Moves the playhead; playback goes on from there.
    pub fn seek(&self, time: Time) {
        self.change(|s| {
            let time = s.project.snap(time.max(Time::ZERO));
            if s.playing || s.position != time {
                s.position = time;
                s.start_over();
            }
        });
    }

    pub fn position(&self) -> Time {
        self.shared.lock().now()
    }

    pub fn is_playing(&self) -> bool {
        self.shared.lock().playing
    }

    /// Whether what is played can be heard yet.
    pub fn is_heard(&self) -> bool {
        let s = self.shared.lock();
        s.playing && s.clock.is_some_and(|c| c.now() > Time::ZERO)
    }

    /// How loud the preview is, 0 to 1. The export doesn't know it.
    pub fn set_volume(&self, volume: f32) {
        self.change(|s| s.volume = volume.clamp(0.0, 1.0));
    }

    /// How loud what is heard now is, before the preview's volume.
    pub fn levels(&self) -> Option<Levels> {
        let s = self.shared.lock();
        let heard = s.heard();
        s.levels.iter().rev().find(|l| l.0 <= heard).filter(|_| s.playing).map(|l| l.1.clone())
    }

    /// The files heard that can't be read, with the reasons.
    pub fn broken(&self) -> HashMap<PathBuf, String> {
        self.shared.lock().broken.clone()
    }

    /// What effects have to know about the sound, which an export needs too.
    pub fn measures(&self) -> &Arc<Measures> {
        &self.measures
    }

    pub fn forget_broken(&self) {
        self.change(|s| s.broken.clear());
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.change(|s| s.quit = true);
        self.measures.quit();
    }
}

fn run(shared: &Shared, library: Arc<Library>, measures: Arc<Measures>, open: fn(u32) -> Option<AudioOutput>) {
    let mut engine = Engine::new(library, measures, false);
    let mut state = shared.lock();
    loop {
        while !state.quit && !state.playing {
            state = shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        if state.quit {
            return;
        }
        let (epoch, rate) = (state.epoch, state.project.rate);
        drop(state);
        play(shared, &mut engine, epoch, rate, open);
        state = shared.lock();
    }
}

/// Plays until something else is asked for, or the end.
fn play(shared: &Shared, engine: &mut Engine, epoch: u64, rate: u32, open: fn(u32) -> Option<AudioOutput>) {
    let mut output = open(rate);
    let mut block = [0.0; BLOCK * 2];
    let mut next = None;
    loop {
        let mut state = shared.lock();
        if state.quit || state.epoch != epoch {
            return;
        }
        let project = state.project.clone();
        let (from, to) = state.part();
        let (first, last) = (project.sample_at(from), project.sample_at(to.min(project.heard_duration())));
        let mut at = match next {
            Some(at) => at,
            None => {
                let at = project.sample_at(state.position);
                state.runs.push_back((0, at));
                at
            }
        };
        if at >= last {
            if state.looping && last > first {
                at = first;
                let written = state.written;
                state.runs.push_back((written, first));
            } else {
                // All of it is on its way. It ends when it was heard.
                if state.heard() >= state.written {
                    state.position = if state.range.is_some() { from } else { project.duration() };
                    state.stop();
                    drop(state);
                    return (shared.notify)();
                }
                drop(shared.changed.wait_timeout(state, Duration::from_millis(5)).unwrap_or_else(PoisonError::into_inner));
                continue;
            }
        }
        let volume = state.volume;
        // Without an output the clock runs alone, and the sound is made just as far ahead of it.
        if output.is_none() {
            let clock = *state.clock.get_or_insert_with(|| Clock::start(Time::ZERO));
            if project.time_of(state.written) > clock.now() + Time::from_seconds(BUFFER) {
                next = Some(at);
                drop(shared.changed.wait_timeout(state, Duration::from_millis(5)).unwrap_or_else(PoisonError::into_inner));
                continue;
            }
        }
        drop(state);

        let frames = BLOCK.min((last - at) as usize);
        let part = &mut block[..frames * 2];
        // It only fails where it has to be exact.
        let _ = engine.render(&project, at, part);
        part.iter_mut().for_each(|s| *s = (*s * volume).clamp(-1.0, 1.0));
        next = Some(at + frames as i64);
        let latency = output.as_mut().map(|o| o.write(part).then(|| o.latency()));
        if latency == Some(None) {
            // The device went away. Another may have taken its place; if not, the clock runs on alone.
            output = open(rate);
        }

        let mut state = shared.lock();
        if state.epoch != epoch {
            return;
        }
        let written = state.written;
        state.levels.push_back((written, engine.levels().clone()));
        state.written += frames as i64;
        if let Some(Some(latency)) = latency {
            let heard = project.time_of(state.written) - Time::from_seconds(latency);
            state.clock = Some(Clock::follow(state.clock, heard));
        }
        // What was heard long ago isn't asked for any more.
        let heard = state.heard();
        while state.levels.get(1).is_some_and(|l| l.0 <= heard) {
            state.levels.pop_front();
        }
        while state.runs.get(1).is_some_and(|r| r.0 <= heard) {
            state.runs.pop_front();
        }
        let new: Vec<_> = engine.broken().iter().filter(|(path, _)| !state.broken.contains_key(*path)).map(|(p, e)| (p.clone(), e.clone())).collect();
        if !new.is_empty() {
            for (path, reason) in &new {
                log::warn!("the sound of {} can't be played: {reason}", path.display());
            }
            state.broken.extend(new);
            drop(state);
            (shared.notify)();
        }
    }
}
