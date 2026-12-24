//! What some effects have to know about all of the sound before they can work on any of it: how loud it gets, or what its
//! noise is. That is found out on a thread of its own, once for each question, by listening to the sound as it goes into
//! the effect.

use crate::effects::{Effect, Learner, NoiseSample};
use crate::engine::{Engine, Stopped};
use crate::library::Library;
use crate::loudness::Meter;
use crate::model::{Clip, Id, Project, Track};
use sharex_media::save::Refused;
use sharex_media::time::Time;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The loudest sample.
    Peak,
    /// In LUFS.
    Loudness,
    Noise,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Level(f64),
    /// How loud each frequency of the noise is.
    Noise(Arc<[f32]>),
}

/// A question about the sound of a project that has only what matters to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    project: Project,
    what: What,
    /// Everything is noise, not only what is there in the pauses.
    pure: bool,
}

/// What an effect is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Clip(Id),
    Track(Id),
    Project,
}

/// Everything that the effects of a project ask, by what they are on and their numbers.
pub fn questions(project: &Project) -> Vec<((Scope, Id), Question)> {
    let asks = |effects: &[Effect]| (0..effects.len()).filter(|&n| effects[n].on && effects[n].kind.asks().is_some()).collect::<Vec<_>>();
    let mut all = Vec::new();
    for track in &project.tracks {
        for clip in &track.clips {
            all.extend(asks(&clip.effects).into_iter().filter_map(|n| Some(((Scope::Clip(clip.id), clip.effects[n].id), of_clip(project, clip, n)?))));
        }
        all.extend(asks(&track.effects).into_iter().filter_map(|n| Some(((Scope::Track(track.id), track.effects[n].id), of_track(project, track, n)?))));
    }
    all.extend(asks(&project.effects).into_iter().filter_map(|n| Some(((Scope::Project, project.effects[n].id), of_all(project, n)?))));
    all
}

/// How much of the time there is only noise, where nobody has shown a part with nothing else.
const PAUSES: f64 = 0.12;

/// A project with nothing but `clip`.
fn alone(project: &Project, clip: Clip) -> Project {
    let sources = project.sources.iter().filter(|s| s.id == clip.source).cloned().collect();
    let track = Track { clips: vec![clip], ..bare(Id(1)) };
    Project { rate: project.rate, sources, tracks: vec![track], ..Project::default() }
}

fn bare(id: Id) -> Track {
    Track { id, name: String::new(), color: 0, volume: 0.0, pan: 0.0, muted: false, solo: false, effects: Vec::new(), clips: Vec::new() }
}

/// What an effect asks about the sound that comes into it, if anything. `before` makes the project whose sound that is.
fn question(project: &Project, effect: &Effect, before: impl FnOnce() -> Project) -> Option<Question> {
    let what = effect.kind.asks()?;
    match effect.noise.filter(|_| what == What::Noise) {
        Some(NoiseSample { source, from, to }) if project.source(source).is_some() => {
            Some(Question { project: alone(project, Clip { offset: from, ..Clip::new(Id(2), source, to - from) }), what, pure: true })
        }
        _ => Some(Question { project: before(), what, pure: false }),
    }
}

/// What effect `index` of a clip asks.
fn of_clip(project: &Project, clip: &Clip, index: usize) -> Option<Question> {
    question(project, &clip.effects[index], || {
        alone(project, Clip { id: Id(2), start: Time::ZERO, volume: 0.0, muted: false, fade_in: Time::ZERO, fade_out: Time::ZERO, effects: clip.effects[..index].to_vec(), ..clip.clone() })
    })
}

/// What effect `index` of a track asks.
fn of_track(project: &Project, track: &Track, index: usize) -> Option<Question> {
    question(project, &track.effects[index], || {
        let used = |id: Id| track.clips.iter().any(|c| c.source == id);
        let sources = project.sources.iter().filter(|s| used(s.id)).cloned().collect();
        let track = Track { effects: track.effects[..index].to_vec(), clips: track.clips.clone(), ..bare(track.id) };
        Project { rate: project.rate, sources, tracks: vec![track], ..Project::default() }
    })
}

/// What effect `index` of the whole project asks.
fn of_all(project: &Project, index: usize) -> Option<Question> {
    question(project, &project.effects[index], || {
        // Names, colours and markers can't be heard.
        let tracks = project.tracks.iter().filter(|t| project.is_heard(t)).map(|t| Track { name: String::new(), color: 0, solo: false, ..t.clone() }).collect();
        Project { rate: project.rate, sources: project.sources.clone(), tracks, effects: project.effects[..index].to_vec(), ..Project::default() }
    })
}

/// Listens to the sound of a question. `None` when `wanted` says that nobody wants to know any more.
fn answer(question: &Question, library: &Arc<Library>, measures: &Arc<Measures>, wanted: &dyn Fn() -> bool) -> Result<Option<Answer>, Refused> {
    let project = Arc::new(question.project.clone());
    let mut engine = Engine::exact(library.clone(), measures.clone(), wanted);
    let end = project.sample_at(project.duration());
    let (mut peak, mut meter, mut learner) = (0f32, Meter::new(project.rate), Learner::new(project.rate));
    let mut block = vec![0.0; 8192 * 2];
    let mut at = 0;
    while at < end {
        if !wanted() {
            return Ok(None);
        }
        let frames = 8192.min((end - at) as usize);
        let part = &mut block[..frames * 2];
        match engine.render(&project, at, part) {
            Ok(()) => {}
            Err(Stopped::Unwanted) => return Ok(None),
            Err(Stopped::Refused(why)) => return Err(why),
        }
        match question.what {
            What::Peak => peak = part.iter().fold(peak, |m, s| m.max(s.abs())),
            What::Loudness => meter.add(part),
            What::Noise => learner.add(part),
        }
        at += frames as i64;
    }
    Ok(Some(match question.what {
        What::Peak => Answer::Level(f64::from(peak)),
        What::Loudness => Answer::Level(meter.finish()),
        What::Noise => Answer::Noise(learner.finish(if question.pure { 0.5 } else { PAUSES }).into()),
    }))
}

#[derive(Default)]
struct State {
    /// Asked and not answered yet.
    wanted: Vec<Arc<Question>>,
    /// The latest answers, the last one last.
    known: Vec<(Arc<Question>, Answer)>,
    quit: bool,
}

/// The questions and their answers.
#[derive(Default)]
pub struct Measures {
    state: Mutex<State>,
    changed: Condvar,
}

/// How many answers are kept: an undo should find them again.
const KEPT: usize = 200;

impl Measures {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answers on a thread of its own, until [`Self::quit`]. `notify` runs there after every answer.
    pub fn work(self: &Arc<Self>, library: Arc<Library>, notify: impl Fn() + Send + 'static) {
        let this = self.clone();
        let started = std::thread::Builder::new().name("audio-editor-measure".into()).stack_size(8 << 20).spawn(move || {
            loop {
                let mut state = this.lock();
                let next = loop {
                    if state.quit {
                        return;
                    }
                    match state.wanted.first() {
                        Some(next) => break next.clone(),
                        None => state = this.changed.wait(state).unwrap_or_else(PoisonError::into_inner),
                    }
                };
                drop(state);
                let wanted = || {
                    let state = this.lock();
                    !state.quit && state.wanted.contains(&next)
                };
                let found = answer(&next, &library, &this, &wanted);
                let mut state = this.lock();
                state.wanted.retain(|q| *q != next);
                match found {
                    Ok(Some(answer)) => state.keep(next, answer),
                    Ok(None) => {}
                    Err(e) => log::warn!("an effect can't be set up: {e}"),
                }
                drop(state);
                notify();
            }
        });
        if let Err(e) = started {
            log::error!("nothing measures sound: {e}");
        }
    }

    pub fn quit(&self) {
        self.lock().quit = true;
        self.changed.notify_all();
    }

    /// Whether something is being found out.
    pub fn is_busy(&self) -> bool {
        !self.lock().wanted.is_empty()
    }

    /// From now on only these are wanted.
    pub fn want(&self, questions: impl Iterator<Item = Arc<Question>>) {
        let mut state = self.lock();
        state.wanted = questions.filter(|q| state.find(q).is_none()).collect();
        self.changed.notify_all();
    }

    pub fn get(&self, question: &Question) -> Option<Answer> {
        self.lock().find(question)
    }

    /// Finds an answer out right here when it isn't known, for as long as it is `wanted`.
    pub fn find_out(self: &Arc<Self>, question: &Arc<Question>, library: &Arc<Library>, wanted: &dyn Fn() -> bool) -> Result<Answer, Stopped> {
        if let Some(known) = self.get(question) {
            return Ok(known);
        }
        let found = answer(question, library, self, wanted)?.ok_or(Stopped::Unwanted)?;
        self.lock().keep(question.clone(), found.clone());
        Ok(found)
    }
}

impl State {
    fn find(&self, question: &Question) -> Option<Answer> {
        self.known.iter().rev().find(|(q, _)| **q == *question).map(|(_, a)| a.clone())
    }

    fn keep(&mut self, question: Arc<Question>, answer: Answer) {
        self.known.push((question, answer));
        if self.known.len() > KEPT {
            self.known.remove(0);
        }
    }
}
