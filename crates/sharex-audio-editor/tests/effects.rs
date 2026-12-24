//! Effects on clips, tracks and the project, as they are played and exported.

use sharex_audio_editor::edit::Target;
use sharex_audio_editor::effects::{Kind, NoiseSample};
use sharex_audio_editor::engine::{Engine, Stopped};
use sharex_audio_editor::export::{export, Depth, ExportSettings, Format, Outcome, Refused};
use sharex_audio_editor::library::{Library, Sound};
use sharex_audio_editor::measure::Measures;
use sharex_audio_editor::model::{Id, Project, Source};
use sharex_audio_editor::player::Player;
use sharex_audio_editor::time::Time;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RATE: usize = 48_000;

fn s(seconds: f64) -> Time {
    Time::from_seconds(seconds)
}

struct Edited {
    library: Arc<Library>,
    measures: Arc<Measures>,
    project: Project,
    track: Id,
    clip: Id,
    source: Id,
}

/// A clip of sound that was never in a file.
fn edited(sound: &[f32]) -> Edited {
    let library = Arc::new(Library::new(|| {}));
    let decoded = Sound::new(2);
    decoded.push(sound).unwrap();
    decoded.finish(Ok(()));
    let mut project = Project::default();
    let source = Source { id: Id(0), path: "made.wav".into(), duration: project.time_of(sound.len() as i64 / 2), channels: 2 };
    library.insert(&source.path, project.rate, Arc::new(decoded));
    let source = project.add_source(source);
    let track = project.add_track(String::new());
    let clip = project.new_clip(source).unwrap();
    let id = clip.id;
    project.insert(track, clip, Time::ZERO);
    Edited { library, measures: Arc::default(), project, track, clip: id, source }
}

impl Edited {
    /// What is heard, from the start to the end of the last echo.
    fn heard(&self, block: usize) -> Vec<f32> {
        assert!(self.project.is_valid());
        let project = Arc::new(self.project.clone());
        let mut engine = Engine::exact(self.library.clone(), self.measures.clone(), &|| true);
        let mut out = vec![0.0; project.sample_at(project.heard_duration()) as usize * 2];
        for (n, part) in out.chunks_mut(block * 2).enumerate() {
            engine.render(&project, (n * block) as i64, part).unwrap();
        }
        out
    }
}

fn tone(hz: f64, volume: f32, seconds: f64) -> Vec<f32> {
    (0..(seconds * RATE as f64) as usize).flat_map(|i| [(i as f64 * hz / RATE as f64 * std::f64::consts::TAU).sin() as f32 * volume; 2]).collect()
}

fn hiss(volume: f32, seconds: f64) -> Vec<f32> {
    let mut seed = 7u32;
    (0..(seconds * RATE as f64) as usize * 2)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0) * volume
        })
        .collect()
}

fn loudness(sound: &[f32], from: f64, to: f64) -> f32 {
    let part = &sound[(from * RATE as f64) as usize * 2..(to * RATE as f64) as usize * 2];
    (part.iter().map(|x| x * x).sum::<f32>() / part.len() as f32).sqrt()
}

fn peak(sound: &[f32]) -> f32 {
    sound.iter().fold(0.0, |m, s| m.max(s.abs()))
}

fn furthest(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

#[test]
fn normalizing_knows_the_loudest_sample_wherever_it_is() {
    // Quiet, and once loud near the end.
    let mut sound = tone(300.0, 0.1, 2.0);
    sound[RATE * 3] = 0.5;
    for target in [|e: &Edited| Target::Clips(vec![e.clip]), |e: &Edited| Target::Track(e.track), |_: &Edited| Target::Project] {
        let mut e = edited(&sound);
        let target = target(&e);
        e.project.add_effect(&target, Kind::Normalize);
        let out = e.heard(512);
        assert!((peak(&out) - 0.8913).abs() < 1e-3, "{target:?}: {}", peak(&out));
        assert!(loudness(&out, 0.0, 0.5) / loudness(&sound, 0.0, 0.5) > 1.7, "from the first sample on");
        // What comes before it counts: after an echo it is another.
        let echo = e.project.add_effect(&target, Kind::Echo);
        e.project.move_effect(&target, echo, -1);
        assert!((peak(&e.heard(512)) - 0.8913).abs() < 1e-3);
    }
}

#[test]
fn everything_comes_to_the_loudness_asked_for() {
    let mut e = edited(&tone(997.0, 0.02, 3.0));
    e.project.add_effect(&Target::Project, Kind::Loudness);
    // -16 LUFS is a tone of -16 dB in both channels.
    let out = e.heard(777);
    assert!((20.0 * (loudness(&out, 1.0, 2.0) * 2f32.sqrt()).log10() + 16.0).abs() < 0.2);
}

#[test]
fn effects_that_need_to_look_ahead_stay_in_time() {
    let mut sound = vec![0.0; RATE * 2 * 2];
    // A knock at half a second.
    sound[RATE..RATE + 200].fill(0.8);
    for kind in [Kind::Limiter, Kind::NoiseReduction] {
        let mut e = edited(&sound);
        for target in [Target::Clips(vec![e.clip]), Target::Track(e.track), Target::Project] {
            let id = e.project.add_effect(&target, kind);
            e.project.change_effect(&target, id, |e| e.values[0] = 0.0);
        }
        let out = e.heard(480);
        assert!(furthest(&out, &sound) < 1e-3, "{kind:?}: {}", furthest(&out, &sound));
    }
}

#[test]
fn an_echo_goes_on_after_its_clip() {
    let mut e = edited(&tone(500.0, 0.5, 1.0));
    let target = Target::Clips(vec![e.clip]);
    let echo = e.project.add_effect(&target, Kind::Echo);
    e.project.change_effect(&target, echo, |e| e.values = vec![500.0, 40.0, 50.0]);
    let out = e.heard(512);
    assert!(out.len() > RATE * 2 * 2);
    assert!(loudness(&out, 1.1, 1.4) > 0.2 && loudness(&out, 1.6, 1.9) > 0.05);
    // One that fades out takes it along.
    e.project.clip_mut(e.clip).unwrap().fade_out = s(0.3);
    assert_eq!(loudness(&e.heard(512), 1.1, 1.4), 0.0);
}

#[test]
fn a_split_is_not_heard_through_effects() {
    for kind in [Kind::Reverb, Kind::Limiter, Kind::NoiseReduction, Kind::Compressor] {
        let sound: Vec<f32> = tone(300.0, 0.4, 2.0).iter().zip(hiss(0.05, 2.0)).map(|(a, b)| a + b).collect();
        // Another speed is FFmpeg's work, which macOS may be without.
        let speeds: &[f64] = if sharex_ffmpeg::init().is_ok() { &[1.0, 1.25] } else { &[1.0] };
        for &speed in speeds {
            let mut e = edited(&sound);
            e.project.set_speed(e.clip, speed);
            e.project.add_effect(&Target::Clips(vec![e.clip]), kind);
            let whole = e.heard(512);
            e.project.split(s(0.7), &[]);
            e.project.split(s(1.1), &[]);
            let split = e.heard(512);
            if kind == Kind::NoiseReduction {
                // Each part finds the noise in its own pauses, so they are only alike.
                assert!((loudness(&whole, 0.2, 1.4) / loudness(&split, 0.2, 1.4) - 1.0).abs() < 0.05);
            } else {
                assert!(furthest(&whole, &split) < 1e-3, "{kind:?} {speed}: {}", furthest(&whole, &split));
            }
        }
    }
}

#[test]
fn noise_can_be_shown() {
    // All of it is the tone and the hiss, but for a second of hiss at the start.
    let noise = hiss(0.03, 4.0);
    let voice: Vec<f32> = tone(700.0, 0.3, 4.0).iter().enumerate().map(|(i, s)| if i < RATE * 2 { 0.0 } else { *s }).collect();
    let sound: Vec<f32> = noise.iter().zip(&voice).map(|(a, b)| a + b).collect();
    let mut e = edited(&sound);
    let target = Target::Clips(vec![e.clip]);
    let id = e.project.add_effect(&target, Kind::NoiseReduction);
    let sample = NoiseSample { source: e.source, from: s(0.0), to: s(1.0) };
    e.project.change_effect(&target, id, |e| (e.noise, e.values) = (Some(sample), vec![24.0, 50.0]));
    let out = e.heard(512);
    assert!(loudness(&out, 0.2, 0.9) < loudness(&sound, 0.2, 0.9) * 0.15);
    let left: Vec<f32> = out.iter().zip(&voice).map(|(a, b)| a - b).collect();
    assert!(loudness(&left, 2.0, 3.5) < loudness(&noise, 2.0, 3.5) * 0.6, "{} of {}", loudness(&left, 2.0, 3.5), loudness(&noise, 2.0, 3.5));
}

#[test]
fn an_effect_that_is_off_does_nothing() {
    let sound = tone(300.0, 0.4, 1.0);
    let mut e = edited(&sound);
    let target = Target::Track(e.track);
    for kind in Kind::ALL {
        let id = e.project.add_effect(&target, kind);
        e.project.change_effect(&target, id, |e| e.on = false);
    }
    assert_eq!(e.heard(512), sound);
}

fn wait(what: &str, until: impl Fn() -> bool) {
    let start = Instant::now();
    while !until() {
        assert!(start.elapsed().as_secs() < 10, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn an_effect_is_heard_while_it_plays() {
    let mut e = edited(&tone(300.0, 0.2, 5.0));
    let player = Player::silent(Arc::new(e.project.clone()), e.library.clone(), || {});
    let level = || player.levels().map_or(0.0, |l| l.all[0]);
    player.play();
    wait("sound", || (level() - 0.2).abs() < 0.01);
    e.project.add_effect(&Target::Project, Kind::Normalize);
    player.set_project(Arc::new(e.project.clone()));
    wait("the effect", || (level() - 0.89).abs() < 0.01);
    assert!(!player.measures().is_busy() && player.is_playing());
    assert!(player.position() > Time::ZERO);
}

/// A clip that can't be stretched is silent and named while it is played, and ends an export.
#[test]
fn a_clip_that_cannot_be_stretched_is_not_left_out_of_an_export() {
    let mut e = edited(&tone(300.0, 0.2, 1.0));
    let clip = e.project.tracks.iter_mut().flat_map(|t| &mut t.clips).find(|c| c.id == e.clip).unwrap();
    // Higher than anything takes.
    clip.pitch = 1000.0;
    let project = Arc::new(e.project.clone());
    let mut out = vec![1.0; 9600];

    let mut played = Engine::new(e.library.clone(), e.measures.clone());
    played.render(&project, 0, &mut out).unwrap();
    assert!(out.iter().all(|s| *s == 0.0));
    assert!(played.broken().contains_key(std::path::Path::new("made.wav")));

    let mut exported = Engine::exact(e.library.clone(), e.measures.clone(), &|| true);
    assert!(matches!(exported.render(&project, 0, &mut out), Err(Stopped::Refused(Refused::Unreadable(path, _))) if path == std::path::Path::new("made.wav")));
}

/// While a long file is still read, or an effect listens to it, there is nothing to show for it but the button that cancels.
#[test]
fn an_export_that_waits_can_be_cancelled() {
    if sharex_ffmpeg::init().is_err() {
        return;
    }
    for effect in [None, Some(Kind::Normalize)] {
        let mut e = edited(&tone(300.0, 0.2, 1.0));
        if let Some(kind) = effect {
            e.project.add_effect(&Target::Project, kind);
        }
        // One that never comes to its end.
        e.library.insert(std::path::Path::new("made.wav"), RATE as u32, Arc::new(Sound::new(2)));
        let path = sharex_test_support::temp_dir("audio-effects-cancel").join("a.wav");
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Relaxed);
            });
            let done = export(&Arc::new(e.project.clone()), &e.library, &e.measures, &ExportSettings { format: Format::Wav, ..Default::default() }, &path, &cancel, |_| {});
            assert_eq!(done.unwrap(), Outcome::Cancelled);
        });
        assert!(start.elapsed().as_secs() < 5 && !path.exists());
    }
}

#[test]
fn what_is_exported_is_what_is_heard() {
    if sharex_ffmpeg::init().is_err() {
        return;
    }
    let mut e = edited(&tone(300.0, 0.2, 1.0));
    e.project.add_effect(&Target::Clips(vec![e.clip]), Kind::Reverb);
    e.project.add_effect(&Target::Track(e.track), Kind::Compressor);
    e.project.add_effect(&Target::Project, Kind::Loudness);
    let path = sharex_test_support::temp_dir("audio-effects-export").join("a.wav");
    let settings = ExportSettings { format: Format::Wav, depth: Depth::Float, ..Default::default() };
    export(&Arc::new(e.project.clone()), &e.library, &e.measures, &settings, &path, &AtomicBool::new(false), |_| {}).unwrap();
    let (source, _) = sharex_audio_editor::library::probe(&path).unwrap();
    let saved = e.library.get(&source, RATE as u32);
    saved.wait().unwrap();
    let heard = e.heard(4096);
    let mut back = vec![0.0; heard.len()];
    saved.read(0, &mut back).unwrap();
    assert_eq!(saved.frames() as usize * 2, heard.len(), "with the end of the reverb");
    assert!(furthest(&back, &heard) < 1e-3, "{}", furthest(&back, &heard));
}
