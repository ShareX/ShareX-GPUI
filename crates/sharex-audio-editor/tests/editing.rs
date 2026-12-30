//! Edits real files, and listens to what is played and exported.

use sharex_audio_editor::edit::{Edge, Selection};
use sharex_audio_editor::engine::Engine;
use sharex_audio_editor::export::{export, Depth, ExportSettings, Format, Outcome, Quality, Refused};
use sharex_audio_editor::library::{probe, Library};
use sharex_audio_editor::model::{Id, Project};
use sharex_audio_editor::player::Player;
use sharex_audio_editor::time::Time;
use sharex_ffmpeg::{sys, AudioSettings, Input, Kind, Output};
use sharex_media::sound::SoundWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RATE: usize = 48_000;

/// Whether the libraries are there. They are on every system ShareX has a pinned build for; Intel Macs have none.
fn available() -> bool {
    match sharex_ffmpeg::init() {
        Ok(()) => true,
        Err(e) if e.is_missing_library() && cfg!(all(target_os = "macos", target_arch = "x86_64")) => false,
        Err(e) => panic!("{e}"),
    }
}

fn s(seconds: f64) -> Time {
    Time::from_seconds(seconds)
}

/// A file with a tone that goes over each channel differently.
fn tone(path: &Path, rate: u32, channels: u8, seconds: f64, hz: f64) -> Vec<f32> {
    let samples: Vec<f32> = (0..(f64::from(rate) * seconds) as usize)
        .flat_map(|i| (0..channels).map(move |c| ((i as f64 / f64::from(rate) * hz * f64::from(c + 1) * std::f64::consts::TAU).sin() * 0.5) as f32))
        .collect();
    let mut output = Output::create(path, "wav").unwrap();
    let settings = AudioSettings { sample_rate: rate, bit_rate: 0, channels, bits: 0, quality: None };
    let mut writer = SoundWriter::open("pcm_f32le", sys::AV_SAMPLE_FMT_FLT, settings, &mut output).unwrap();
    output.begin(&[]).unwrap();
    writer.write(&samples, &mut output).unwrap();
    writer.finish(&mut output).unwrap();
    output.finish().unwrap();
    samples
}

struct Edited {
    folder: PathBuf,
    library: Arc<Library>,
    project: Project,
    track: Id,
    clip: Id,
    samples: Vec<f32>,
}

/// Two seconds of a tone in a file on a track.
fn edited(name: &str) -> Edited {
    let folder = sharex_test_support::temp_dir(format!("audio-editor-{name}"));
    let samples = tone(&folder.join("a.wav"), RATE as u32, 2, 2.0, 300.0);
    let library = Arc::new(Library::new(|| {}));
    let mut project = Project::default();
    let (source, rate) = probe(&folder.join("a.wav")).unwrap();
    assert_eq!((rate, source.channels, source.duration), (RATE as u32, 2, s(2.0)));
    let source = project.add_source(source);
    let track = project.add_track(String::new());
    let clip = project.new_clip(source).unwrap();
    let id = clip.id;
    project.insert(track, clip, Time::ZERO).unwrap();
    Edited { folder, library, project, track, clip: id, samples }
}

fn render(library: &Arc<Library>, project: &Project, block: usize) -> Vec<f32> {
    assert!(project.is_valid());
    let mut engine = Engine::exact(library.clone(), Default::default(), &|| true);
    let mut out = vec![0.0; project.sample_at(project.duration()) as usize * 2];
    let project = &Arc::new(project.clone());
    for (n, part) in out.chunks_mut(block * 2).enumerate() {
        engine.render(project, (n * block) as i64, part).unwrap();
    }
    out
}

fn loudness(samples: &[f32]) -> f32 {
    (samples.iter().map(|x| x * x).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

fn furthest(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

/// The pitch of the left channel, by how often it goes up through zero.
fn pitch(samples: &[f32], rate: f64) -> f64 {
    let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
    left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64 * rate / left.len() as f64
}

#[test]
fn what_is_not_changed_stays_exactly_as_it_was() {
    if !available() {
        return;
    }
    let mut e = edited("same");
    assert_eq!(render(&e.library, &e.project, 512), e.samples);
    // Cut in pieces it is still the same, in blocks of any size.
    for time in [0.3, 0.5001, 1.7] {
        e.project.split(s(time), &[]);
    }
    assert_eq!(render(&e.library, &e.project, 777), e.samples);
}

#[test]
fn cuts_do_not_click_and_fades_are_smooth() {
    if !available() {
        return;
    }
    let mut e = edited("cuts");
    let all = [e.track];
    // Half a second out of the middle: at the cut it goes down to nothing and comes up again.
    e.project.delete(&Selection::Range { from: s(0.501), to: s(1.0), tracks: all.to_vec() }, true);
    let out = render(&e.library, &e.project, 512);
    let cut = (0.501 * RATE as f64) as usize * 2;
    assert_eq!(out.len(), e.samples.len() - (0.499 * RATE as f64) as usize * 2);
    assert_eq!(out[..cut - 1000], e.samples[..cut - 1000]);
    assert!(out[cut].abs() < 0.02 && out[cut - 2].abs() < 0.02);
    let steps = out.chunks(2).map(|s| s[0]).collect::<Vec<_>>().windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
    assert!(steps < 0.05, "a step of {steps}");
    // The ends of the file are left alone.
    assert_eq!(out[out.len() - 100..], e.samples[e.samples.len() - 100..]);

    let mut e = edited("fades");
    e.project.fade(&Selection::Clips(vec![e.clip]), Edge::Start, s(1.0));
    e.project.fade(&Selection::Clips(vec![e.clip]), Edge::End, s(0.5));
    let out = render(&e.library, &e.project, 512);
    let part = |from: f64, to: f64| loudness(&out[(from * RATE as f64) as usize * 2..(to * RATE as f64) as usize * 2]) / loudness(&e.samples);
    assert!(part(0.0, 0.05) < 0.06 && (0.6..0.8).contains(&part(0.45, 0.55)) && part(1.1, 1.4) > 0.99 && part(1.95, 2.0) < 0.12);
}

#[test]
fn volume_pan_mute_and_solo_are_heard() {
    if !available() {
        return;
    }
    let mut e = edited("volume");
    let sides = |p: &Project| {
        let out = render(&e.library, p, 512);
        let side = |c: usize| loudness(&out.iter().skip(c).step_by(2).copied().collect::<Vec<_>>()) / 0.353_55;
        [side(0), side(1)]
    };
    let near = |a: [f32; 2], b: [f32; 2]| assert!((a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01, "{a:?} and not {b:?}");
    near(sides(&e.project), [1.0, 1.0]);
    e.project.clip_mut(e.clip).unwrap().volume = -6.0206;
    near(sides(&e.project), [0.5, 0.5]);
    e.project.track_mut(e.track).unwrap().pan = 0.5;
    near(sides(&e.project), [0.25, 0.5]);
    e.project.volume = 6.0206;
    near(sides(&e.project), [0.5, 1.0]);
    let other = e.project.duplicate_track(e.track).unwrap();
    near(sides(&e.project), [1.0, 2.0]);
    e.project.track_mut(other).unwrap().muted = true;
    near(sides(&e.project), [0.5, 1.0]);
    e.project.track_mut(other).unwrap().muted = false;
    e.project.track_mut(other).unwrap().pan = -1.0;
    e.project.track_mut(other).unwrap().solo = true;
    near(sides(&e.project), [1.0, 0.0]);
    e.project.clips().map(|c| c.id).collect::<Vec<_>>().into_iter().for_each(|c| e.project.clip_mut(c).unwrap().muted = true);
    near(sides(&e.project), [0.0, 0.0]);
}

#[test]
fn a_changed_volume_is_a_slope() {
    if !available() {
        return;
    }
    let mut e = edited("slope");
    let mut engine = Engine::exact(e.library.clone(), Default::default(), &|| true);
    let mut out = vec![0.0; 9600 * 2];
    let (first, second) = out.split_at_mut(4800 * 2);
    engine.render(&Arc::new(e.project.clone()), 0, first).unwrap();
    e.project.track_mut(e.track).unwrap().volume = -60.0;
    engine.render(&Arc::new(e.project.clone()), 4800, second).unwrap();
    assert_eq!(engine.levels().tracks[0].0, e.track);
    let step = |s: &[f32]| s.chunks(2).map(|s| s[0]).collect::<Vec<_>>().windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
    assert!(step(&out) <= step(&e.samples) * 1.05);
    assert!(out[out.len() - 2].abs() < 1e-3);
    // Somewhere else it is as it is now at once.
    let mut later = vec![0.0; 512];
    engine.render(&Arc::new(e.project.clone()), 50_000, &mut later).unwrap();
    assert!(later.iter().all(|s| *s == 0.0));
}

#[test]
fn reversed_and_faster_sound_is_right() {
    if !available() {
        return;
    }
    let mut e = edited("reversed");
    e.project.clip_mut(e.clip).unwrap().reversed = true;
    let back: Vec<f32> = e.samples.chunks(2).rev().flatten().copied().collect();
    assert_eq!(render(&e.library, &e.project, 512), back);
    e.project.split(s(0.7), &[]);
    assert_eq!(render(&e.library, &e.project, 512), back, "a split of it too");

    for (speed, tape, semitones, wanted) in [(2.0, true, 0.0, 600.0), (0.5, false, 0.0, 300.0), (1.5, false, 0.0, 300.0), (1.0, false, 12.0, 600.0), (2.0, true, -12.0, 300.0)] {
        let mut e = edited("faster");
        e.project.set_speed(e.clip, speed);
        let clip = e.project.clip_mut(e.clip).unwrap();
        (clip.tape, clip.pitch) = (tape, semitones);
        assert_eq!(e.project.duration(), s(2.0 / speed));
        let whole = render(&e.library, &e.project, 512);
        let hz = pitch(&whole, RATE as f64);
        assert!((hz - wanted).abs() < wanted * 0.03, "{speed} {tape} {semitones}: {hz}");
        // Split, it goes on in the same stretch.
        e.project.split(s(0.4), &[]);
        let split = render(&e.library, &e.project, 512);
        assert!(furthest(&whole, &split) < 1e-3, "{speed} {tape} {semitones}: {}", furthest(&whole, &split));
    }
}

#[test]
fn every_format_is_written() {
    if !available() {
        return;
    }
    let e = edited("formats");
    let go = AtomicBool::new(false);
    for &format in Format::ALL {
        for (quality, mono, rate) in [(Quality::Small, true, Some(44_100)), (Quality::High, false, None)] {
            let settings = ExportSettings { format, quality, mono, rate, depth: Depth::Float, range: Some((s(0.5), s(1.5))) };
            let path = e.folder.join(format!("out-{mono}.{}", format.extension()));
            let mut done = 0.0;
            assert_eq!(export(&Arc::new(e.project.clone()), &e.library, &Default::default(), &settings, &path, &go, |p| done = p).unwrap(), Outcome::Saved);
            assert_eq!(done, 1.0);
            let input = Input::open(&path).unwrap();
            let sound = input.best(Kind::Audio).unwrap();
            assert_eq!((sound.channels, sound.sample_rate), (if mono { 1 } else { 2 }, settings.sample_rate(&e.project)), "{format:?}");
            let (source, _) = probe(&path).unwrap();
            assert!((source.duration.seconds() - 1.0).abs() < 0.06, "{format:?}: {:?}", source.duration);
            let sound = e.library.get(&source, RATE as u32);
            sound.wait().unwrap();
            let mut heard = vec![0.0; RATE / 2 * 2];
            sound.read(RATE as i64 / 4, &mut heard).unwrap();
            // Both channels as one are as loud as two tones added up.
            let wanted = if mono { 0.25 } else { 0.3536 };
            assert!((loudness(&heard) - wanted).abs() < 0.02, "{format:?} {mono}: {}", loudness(&heard));
        }
    }
}

#[test]
fn an_untouched_file_is_saved_as_it_was() {
    if !available() {
        return;
    }
    let e = edited("lossless");
    let path = e.folder.join("same.wav");
    let settings = ExportSettings { format: Format::Wav, depth: Depth::Float, ..Default::default() };
    export(&Arc::new(e.project.clone()), &e.library, &Default::default(), &settings, &path, &AtomicBool::new(false), |_| {}).unwrap();
    let sound = e.library.get(&probe(&path).unwrap().0, RATE as u32);
    sound.wait().unwrap();
    let mut back = vec![0.0; e.samples.len()];
    sound.read(0, &mut back).unwrap();
    assert_eq!((sound.frames() as usize, back), (e.samples.len() / 2, e.samples));
}

#[test]
fn an_export_that_cannot_be_leaves_nothing() {
    if !available() {
        return;
    }
    let mut e = edited("refused");
    let go = AtomicBool::new(false);
    let settings = ExportSettings::default();
    let refused = |r: anyhow::Result<Outcome>| r.unwrap_err().downcast::<Refused>().unwrap();
    let own = e.folder.join("a.wav");
    assert_eq!(refused(export(&Arc::new(e.project.clone()), &e.library, &Default::default(), &settings, &own, &go, |_| {})), Refused::UsedFile);
    let path = e.folder.join("out.mp3");
    let stop = AtomicBool::new(false);
    let outcome = export(&Arc::new(e.project.clone()), &e.library, &Default::default(), &settings, &path, &stop, |_| stop.store(true, Ordering::Relaxed)).unwrap();
    assert_eq!(outcome, Outcome::Cancelled);
    e.project.sources[0].path = e.folder.join("gone.wav");
    assert_eq!(refused(export(&Arc::new(e.project.clone()), &e.library, &Default::default(), &settings, &path, &go, |_| {})), Refused::Missing(e.folder.join("gone.wav")));
    assert_eq!(std::fs::read_dir(&e.folder).unwrap().count(), 1);
    assert!(export(&Default::default(), &e.library, &Default::default(), &settings, &path, &go, |_| {}).is_err());
}

/// Waits for something, for at most a few seconds.
fn wait(what: &str, until: impl Fn() -> bool) {
    let start = Instant::now();
    while !until() {
        assert!(start.elapsed().as_secs() < 10, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn the_player_plays_what_is_asked_for() {
    if !available() {
        return;
    }
    let mut e = edited("player");
    let stopped = Arc::new(AtomicBool::new(false));
    let told = stopped.clone();
    let player = Player::silent(Arc::new(e.project.clone()), e.library.clone(), move || told.store(true, Ordering::Relaxed));
    player.seek(s(1.6));
    assert_eq!(player.position(), s(1.6));
    let start = Instant::now();
    player.play();
    wait("sound", || player.is_heard() && player.levels().is_some_and(|l| l.all[0] > 0.4));
    wait("the end", || !player.is_playing());
    assert!((0.35..1.5).contains(&start.elapsed().as_secs_f64()), "{:?}", start.elapsed());
    assert_eq!(player.position(), s(2.0));
    wait("being told", || stopped.load(Ordering::Relaxed));
    // From the end it starts again.
    player.play();
    wait("a start", || player.position() > s(0.1) && player.position() < s(1.0));
    player.seek(s(1.0));
    assert!(player.position() >= s(1.0));
    player.pause();
    let at = player.position();
    assert!(at < s(1.5) && !player.is_playing());

    // Only a part, from where the playhead is in it, and back to its start.
    player.set_range(Some((s(0.5), s(0.7))));
    player.play();
    assert!(player.position() >= s(0.5) && player.position() < s(0.7));
    wait("the end of the part", || !player.is_playing());
    assert_eq!(player.position(), s(0.5));
    // Round and round.
    player.set_looping(true);
    player.play();
    let (mut last, mut rounds) = (Time::ZERO, 0);
    let start = Instant::now();
    while rounds < 3 {
        let now = player.position();
        assert!(now >= s(0.5) && now <= s(0.7), "{now:?}");
        rounds += usize::from(now + s(0.05) < last);
        last = now;
        assert!(start.elapsed().as_secs() < 10);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!((0.5..2.5).contains(&start.elapsed().as_secs_f64()), "{:?}", start.elapsed());

    // An edit is heard without a stop.
    player.set_range(None);
    e.project.track_mut(e.track).unwrap().muted = true;
    player.set_project(Arc::new(e.project.clone()));
    wait("silence", || player.levels().is_some_and(|l| l.all == [0.0; 2]));
    assert!(player.is_playing());
    // Without anything it ends.
    player.set_looping(false);
    player.set_project(Arc::new(Project::default()));
    wait("the end", || !player.is_playing());
    player.play();
    assert!(!player.is_playing());
}

#[test]
fn a_file_that_is_gone_is_told() {
    if !available() {
        return;
    }
    let mut e = edited("gone");
    e.project.sources[0].path = e.folder.join("gone.wav");
    let player = Player::silent(Arc::new(e.project.clone()), e.library.clone(), || {});
    player.play();
    wait("the news", || player.broken().contains_key(&e.folder.join("gone.wav")));
}
