//! Whole projects, played and written to files.

mod support;

use sharex_ffmpeg::DecodeOptions;
use sharex_video_editor::compositor::{Compositor, Image};
use sharex_video_editor::export::{export, ExportSettings, Format, Outcome, Quality};
use sharex_video_editor::mixer::{Mixer, RATE};
use sharex_video_editor::model::{Id, Project};
use sharex_video_editor::player::Player;
use sharex_video_editor::probe::probe;
use sharex_video_editor::source::VideoSource;
use sharex_video_editor::time::{FrameRate, Time};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{available, grey, near, pixel, Folder, Video};

fn seconds(s: f64) -> Time {
    Time::from_seconds(s)
}

/// A project of whole files, one after another.
fn project(files: &[&Path]) -> (Project, Vec<Id>) {
    let mut p = Project::default();
    let main = p.main_track().unwrap();
    let clips = files
        .iter()
        .map(|f| {
            let media = probe(f).unwrap();
            p.adopt_canvas(&media);
            let m = p.add_media(media);
            let clip = p.new_clip(m).unwrap();
            let id = clip.id;
            p.insert(main, clip, Time::MAX).unwrap();
            id
        })
        .collect();
    (p, clips)
}

/// How often a mono version of the sound rises through zero in a second, and its loudest sample.
fn tone(samples: &[f32]) -> (f64, f32) {
    let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
    let rises = left.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
    (rises as f64 * f64::from(RATE) / left.len() as f64, left.iter().fold(0.0, |m, s| m.max(s.abs())))
}

fn mix(mixer: &mut Mixer, p: &Project, from: f64, length: f64) -> Vec<f32> {
    let mut out = vec![0.0; (length * f64::from(RATE)) as usize * 2];
    let mut at = (from * f64::from(RATE)) as i64;
    // In blocks, as the player asks for it.
    for block in out.chunks_mut(960 * 2) {
        mixer.mix(p, at, block);
        at += (block.len() / 2) as i64;
    }
    out
}

#[test]
fn sound_follows_the_edits() {
    if !available() {
        return;
    }
    let folder = Folder::new("sound");
    let (a, b) = (folder.file("a.mp4"), folder.file("b.mp4"));
    Video { tone: Some(440.0), ..Default::default() }.write(&a);
    Video { tone: Some(1000.0), ..Default::default() }.write(&b);
    let (mut p, clips) = project(&[&a, &b]);
    let mut m = Mixer::default();
    let heard = |m: &mut Mixer, p: &Project, from, hz: f64| {
        let (f, peak) = tone(&mix(m, p, from, 0.5));
        assert!((f - hz).abs() < 8.0 && (peak - 0.5).abs() < 0.08, "{f} Hz at {peak}, not {hz}");
    };
    heard(&mut m, &p, 0.5, 440.0);
    heard(&mut m, &p, 2.5, 1000.0);
    // Faster sound keeps its pitch.
    p.set_speed(clips[0], 2.0);
    heard(&mut m, &p, 0.25, 440.0);
    heard(&mut m, &p, 1.25, 1000.0);
    p.set_speed(clips[0], 0.5);
    heard(&mut m, &p, 2.0, 440.0);
    p.set_speed(clips[0], 1.0);

    // A split alone changes nothing that can be heard.
    let whole = mix(&mut Mixer::default(), &p, 0.0, 2.0);
    let right = p.split(seconds(1.0), &[])[0];
    let split = mix(&mut Mixer::default(), &p, 0.0, 2.0);
    let worst = whole.iter().zip(&split).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(worst < 1e-4, "{worst}");
    // A mix from the middle is the same as one that got there.
    let late = mix(&mut Mixer::default(), &p, 1.5, 0.25);
    let worst = whole[(1.5 * f64::from(RATE)) as usize * 2..].iter().zip(&late).skip(200).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(worst < 0.02, "{worst}");

    // A transition mixes the two: the first, cut short, goes on under the second as it comes in.
    let mut mixed = p.clone();
    mixed.delete(&[right]);
    mixed.clip_mut(clips[1]).unwrap().entry = Some(sharex_video_editor::model::Transition { length: seconds(0.4), ..Default::default() });
    let sound = mix(&mut Mixer::default(), &mixed, 1.0, 0.5);
    let part = |from: f64, to: f64| tone(&sound[(from * f64::from(RATE)) as usize * 2..(to * f64::from(RATE)) as usize * 2]);
    let (start, middle, end) = (part(0.0, 0.05), part(0.15, 0.25), part(0.42, 0.5));
    assert!((start.0 - 440.0).abs() < 40.0 && start.1 > 0.4, "{start:?}");
    assert!(middle.1 > 0.55, "{middle:?}: both are heard");
    assert!((end.0 - 1000.0).abs() < 30.0, "{end:?}");
    // Cleaned and levelled sound keeps its time and gets louder.
    let mut clean = p.clone();
    let quiet = clean.clip_mut(clips[0]).unwrap();
    (quiet.sound.level, quiet.sound.volume) = (true, 0.5);
    let (hz, peak) = tone(&mix(&mut Mixer::default(), &clean, 0.25, 0.5));
    assert!((hz - 440.0).abs() < 8.0 && peak > 0.3, "{hz} Hz at {peak}");

    // A half that is muted, though, leaves a cut to soften.
    let mut half = p.clone();
    half.clip_mut(clips[0]).unwrap().sound.muted = true;
    let cut = mix(&mut Mixer::default(), &half, 1.0, 0.1);
    let unsoftened = mix(&mut Mixer::default(), &p, 1.0, 0.1);
    assert!((0..40).all(|i| cut[i * 2].abs() <= unsoftened[i * 2].abs() * 0.6 + 1e-4), "{:?}", &cut[..80]);

    // Volume, fades and mute.
    p.clip_mut(right).unwrap().sound.volume = 0.5;
    let (_, peak) = tone(&mix(&mut m, &p, 1.25, 0.5));
    assert!((peak - 0.25).abs() < 0.04, "{peak}");
    p.clip_mut(right).unwrap().sound.fade_out = seconds(1.0);
    let faded = mix(&mut m, &p, 1.0, 1.0);
    let (_, early) = tone(&faded[..9600]);
    let (_, late) = tone(&faded[faded.len() - 1920..]);
    assert!(early > 0.2 && late < 0.02, "{early} to {late}");
    p.clip_mut(right).unwrap().sound.muted = true;
    assert_eq!(tone(&mix(&mut m, &p, 1.25, 0.5)).1, 0.0);
    p.tracks[0].muted = true;
    assert_eq!(tone(&mix(&mut m, &p, 0.25, 0.5)).1, 0.0);
    assert!(m.broken().is_empty());
}

/// The pictures of a written file, by drawing it as a project.
fn picture(file: &Path, time: Time) -> Image {
    let (p, _) = project(&[file]);
    Compositor::new(DecodeOptions::default()).unwrap().render(&p, time, (160, 90)).unwrap()
}

#[test]
fn an_export_has_every_picture_and_the_sound() {
    if !available() {
        return;
    }
    let folder = Folder::new("export");
    let source = folder.file("a.mp4");
    Video::default().write(&source);
    let (mut p, _) = project(&[&source]);
    // The second second first, then the first half of the first.
    let right = p.split(seconds(1.0), &[])[0];
    let main = p.main_track().unwrap();
    p.move_clip(right, main, Time::ZERO);
    p.trim(p.tracks[0].clips[1].id, sharex_video_editor::edit::Edge::End, seconds(1.5));
    let rate = FrameRate::FPS_30;

    for (format, name, hardware) in [(Format::Mp4, "out.mp4", false), (Format::Mp4, "hardware.mp4", true), (Format::Hevc, "hevc.mp4", false), (Format::WebM, "out.webm", false)] {
        let path = folder.file(name);
        let mut last = 0.0;
        let settings = ExportSettings { format, quality: Quality::High, hardware, ..Default::default() };
        let outcome = export(&p, &settings, &path, &AtomicBool::new(false), |x| {
            assert!(x >= last);
            last = x;
        });
        assert_eq!((outcome.unwrap(), last), (Outcome::Saved, 1.0), "{name}");
        let made = probe(&path).unwrap();
        assert_eq!((made.width, made.height, made.rate, made.has_audio), (640, 360, Some(rate), true), "{name}");
        assert!((made.duration - seconds(1.5)).seconds().abs() < 0.03, "{name} is {:?}", made.duration.seconds());
        for (n, from) in [(0, 30), (17, 47), (29, 59), (30, 0), (44, 14)] {
            let c = pixel(&picture(&path, rate.time_of(n)), 0.5, 0.5);
            assert!(near(c, [grey(from); 3], 4), "picture {n} of {name} is {c:?}, not {}", grey(from));
        }
        let (q, _) = project(&[&path]);
        let (hz, peak) = tone(&mix(&mut Mixer::default(), &q, 0.25, 0.5));
        assert!((hz - 440.0).abs() < 8.0 && (peak - 0.5).abs() < 0.1, "{name}: {hz} Hz at {peak}");
    }

    // Another size and rate, as an animated picture.
    let path = folder.file("out.gif");
    let settings = ExportSettings { format: Format::Gif, height: Some(180), rate: FrameRate::new(10, 1), ..Default::default() };
    export(&p, &settings, &path, &AtomicBool::new(false), |_| {}).unwrap();
    let made = probe(&path).unwrap();
    assert_eq!((made.width, made.height, made.has_audio), (320, 180, false));
    assert!((made.duration - seconds(1.5)).seconds().abs() < 0.06);
    assert!(near(pixel(&picture(&path, seconds(0.55)), 0.5, 0.5), [grey(45); 3], 6));

    // Nothing is left of a cancelled one, and the file that was there stays.
    let path = folder.file("out.mp4");
    let before = std::fs::read(&path).unwrap();
    let cancel = AtomicBool::new(false);
    let outcome = export(&p, &ExportSettings::default(), &path, &cancel, |x| cancel.store(x > 0.2, Ordering::Relaxed));
    assert_eq!(outcome.unwrap(), Outcome::Cancelled);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 6);
    // Nor can it write over what it reads.
    assert!(export(&p, &ExportSettings::default(), &source, &AtomicBool::new(false), |_| {}).is_err());
    assert!(export(&Project::default(), &ExportSettings::default(), &path, &AtomicBool::new(false), |_| {}).is_err());
    // A file that is gone or can't be read is said, not left out.
    std::fs::write(&source, "no video").unwrap();
    let fails = |p: &Project| export(p, &ExportSettings::default(), &path, &AtomicBool::new(false), |_| {}).unwrap_err().to_string();
    assert!(fails(&p).contains("can't be read"), "{}", fails(&p));
    std::fs::remove_file(&source).unwrap();
    assert!(fails(&p).contains("a.mp4 is missing"), "{}", fails(&p));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{what} took too long");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn the_player_shows_what_is_asked_for() {
    if !available() {
        return;
    }
    let folder = Folder::new("player");
    let source = folder.file("a.mp4");
    Video::default().write(&source);
    let (p, clips) = project(&[&source]);
    let rate = FrameRate::FPS_30;
    let player = Player::new(Arc::new(p.clone()), || {});
    player.set_size((160, 90));
    let shows = |n: i64| {
        wait(&format!("picture {n}"), || player.take_picture().filter(|i| near(pixel(i, 0.5, 0.5), [grey(n); 3], 3)));
    };
    shows(0);
    player.seek(rate.time_of(40));
    shows(40);
    assert_eq!(player.position(), rate.time_of(40));
    // The very end shows the last picture.
    player.seek(seconds(9.0));
    assert_eq!(player.position(), seconds(2.0));
    shows(59);
    // A look elsewhere leaves the playhead alone.
    player.peek(Some(rate.time_of(20)));
    shows(20);
    player.peek(Some(rate.time_of(5)));
    shows(5);
    assert_eq!(player.position(), seconds(2.0));
    player.peek(None);
    shows(59);
    // An edit shows at once.
    let mut q = p.clone();
    q.clip_mut(clips[0]).unwrap().placement.opacity = 0.0;
    player.set_project(Arc::new(q));
    wait("the edit", || player.take_picture().filter(|i| pixel(i, 0.5, 0.5) == [0; 3]));
    player.set_project(Arc::new(p));
    shows(59);

    // From the end it plays from the start, in step with the clock, to the end.
    player.play();
    assert!(player.is_playing());
    let (mut last, mut count, mut steps) = (Time(-1), 0, Vec::new());
    wait("playing", || {
        let now = player.position();
        assert!(now >= last, "time runs back from {last:?} to {now:?}");
        last = now;
        if let Some(image) = player.take_picture().filter(|_| player.is_playing()) {
            count += 1;
            // The clock can go on to the next picture between the two calls.
            steps.push((pixel(&image, 0.5, 0.5), now, player.position()));
        }
        (!player.is_playing()).then_some(())
    });
    assert_eq!(player.position(), seconds(2.0));
    // A computer that draws in software skips pictures to keep up, and each is that much later.
    assert!(count > 15, "{count} of 60 pictures were shown");
    let late = 2 * ((60 + count - 1) / count);
    let shown = |color, from: i64, to| (from..=to).any(|n: i64| near(color, [grey(n.max(0)); 3], 3));
    let mut held_up = 0;
    for &(color, now, then) in &steps {
        let (n, then) = (rate.frame_at(now), rate.frame_at(then));
        // The colors start over after 28 pictures: none of the last 26 means one that isn't due yet.
        assert!(shown(color, n - 26, then), "{color:?} at picture {n}");
        held_up += usize::from(!shown(color, n - late, then));
    }
    // A busy computer may hold up a picture now and then.
    assert!(held_up * 10 <= steps.len(), "{held_up} of {count} pictures came late");

    // Pausing stays where it is, and playing goes on from a jump.
    player.seek(seconds(0.5));
    player.play();
    wait("a start", || (player.position() > seconds(0.7)).then_some(()));
    player.seek(seconds(1.0));
    wait("a jump", || (player.position() > seconds(1.1)).then_some(()));
    player.pause();
    let at = player.position();
    assert!(at >= seconds(1.1) && at < seconds(1.9), "{at:?}");
    shows(rate.frame_at(at));
    assert_eq!(player.position(), at);
    assert_eq!(player.error(), None);

    // A file that isn't there is told, and read once it is.
    let late = folder.file("late.mp4");
    let mut p = p_with(&source, &late);
    let player = Player::new(Arc::new(p.clone()), || {});
    player.set_size((160, 90));
    wait("the missing file", || player.broken().contains_key(&late).then_some(()));
    assert!(player.unseen().is_some());
    std::fs::copy(&source, &late).unwrap();
    player.retry();
    wait("the file", || player.take_picture().filter(|i| near(pixel(i, 0.5, 0.5), [grey(0); 3], 3)));
    assert!(player.broken().is_empty());
    assert_eq!(player.unseen(), None);
    // Sound that can't be read is told too, once it is played.
    let sound = folder.file("sound.mp3");
    std::fs::write(&sound, "no sound").unwrap();
    p.media[0].path = sound.clone();
    p.media[0].kind = sharex_video_editor::model::MediaKind::Audio;
    let track = p.add_track(sharex_video_editor::model::TrackKind::Sound);
    let clip = p.new_clip(p.media[0].id).unwrap();
    p.insert(track, clip, Time::ZERO).unwrap();
    p.tracks[0].clips.clear();
    player.set_project(Arc::new(p));
    player.play();
    let start = Instant::now();
    while player.is_playing() && !player.broken().contains_key(&sound) {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(2));
    }
    // Without a sound output nothing is mixed, so nothing is found out.
    assert!(player.broken().contains_key(&sound) || sharex_media::AudioOutput::open(RATE, 2, 0.1).is_none());
}

/// Playback ends on time with nobody taking the pictures (a minimized window), whichever picture is the last one.
#[test]
fn playback_ends_when_no_picture_is_taken() {
    if !available() {
        return;
    }
    let folder = Folder::new("untaken");
    let source = folder.file("a.mp4");
    Video::default().write(&source);
    let (p, _) = project(&[&source]);
    let player = Player::new(Arc::new(p), || {});
    player.set_size((160, 90));
    for pictures in [14, 15, 16, 17] {
        let end = FrameRate::FPS_30.time_of(pictures);
        player.set_range(Some((Time::ZERO, end)));
        player.play();
        assert!(player.is_playing());
        wait(&format!("the end after {pictures} pictures"), || (!player.is_playing()).then_some(()));
        assert_eq!(player.position(), end);
    }
}

/// The project of `source` with `path` in its place.
fn p_with(source: &Path, path: &Path) -> Project {
    let (mut p, _) = project(&[source]);
    p.media[0].path = path.to_path_buf();
    p
}

#[test]
fn previews_show_the_pictures_and_the_levels() {
    use sharex_video_editor::previews::{Preview, Previews, LEVELS};
    if !available() {
        return;
    }
    let folder = Folder::new("previews");
    let source = folder.file("a.mp4");
    Video { frames: 90, ..Default::default() }.write(&source);
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let previews = Previews::new(move |p| drop(tx.lock().unwrap().send(p)));
    previews.request(&probe(&source).unwrap());
    let (mut pictures, mut sound) = (Vec::new(), None);
    while pictures.len() < 4 || sound.is_none() {
        match rx.recv_timeout(Duration::from_secs(20)).unwrap() {
            Preview::Picture { step, index, image, .. } => {
                assert_eq!((step, image.width, image.height), (seconds(1.0), 128, 72));
                pictures.push((index, pixel(&image, 0.5, 0.5)));
            }
            Preview::Levels { levels, .. } => sound = Some(levels),
        }
    }
    pictures.sort();
    // The last one is asked for at the end, where the last picture still stands.
    for ((index, color), n) in pictures.iter().zip([0, 30, 60, 89]) {
        assert!(near(*color, [grey(n); 3], 4), "{index}: {color:?}, not {}", grey(n));
    }
    let levels = sound.unwrap();
    assert!((levels.len() as i64 - 3 * LEVELS as i64).abs() <= 4, "{}", levels.len());
    assert!(levels[10..140].iter().all(|l| (115..145).contains(l)), "{levels:?}");
}

/// The sound of a file begins where the file says, not with its first picture (a microphone that opened late).
#[test]
fn sound_that_begins_late_stays_late() {
    if !available() {
        return;
    }
    let folder = Folder::new("late-sound");
    let file = folder.file("late.mp4");
    Video { sound_from: i64::from(RATE) / 2, ..Default::default() }.write(&file);
    let (p, _) = project(&[&file]);
    let peak = |samples: &[f32]| samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    let mut mixer = Mixer::default();
    assert!(peak(&mix(&mut mixer, &p, 0.0, 0.45)) < 0.02);
    assert!(peak(&mix(&mut mixer, &p, 0.55, 0.3)) > 0.2);
    // Also when it starts from there.
    assert!(peak(&mix(&mut Mixer::default(), &p, 0.3, 0.15)) < 0.02);
    assert!(peak(&mix(&mut Mixer::default(), &p, 1.0, 0.3)) > 0.2);
}

/// A stream cut in the middle begins with pictures that can't be decoded: the first one that can is shown for them.
#[test]
fn a_stream_cut_in_the_middle_begins_with_its_first_picture() {
    if !available() {
        return;
    }
    let folder = Folder::new("cut");
    let whole = folder.file("whole.ts");
    Video { frames: 90, tone: None, format: "mpegts", ..Default::default() }.write(&whole);
    let bytes = std::fs::read(&whole).unwrap();
    let packets = bytes.len() / 188;
    let cut = folder.file("cut.ts");
    std::fs::write(&cut, &bytes[packets / 6 * 188..]).unwrap();
    let mut source = VideoSource::open(&cut, Default::default()).unwrap();
    let first = source.picture_at(Time::ZERO).unwrap();
    assert!(first.time > seconds(0.1), "the cut is inside a group of pictures: {:?}", first.time);
    let last = source.picture_at(seconds(1.5)).unwrap();
    assert!(last.time > first.time);
    for early in [0.0, 0.03, 0.07] {
        assert_eq!(source.picture_at(seconds(early)).unwrap().time, first.time, "{early}");
    }
}

#[test]
fn the_player_keeps_to_the_part_that_is_kept() {
    if !available() {
        return;
    }
    let folder = Folder::new("range");
    let source = folder.file("a.mp4");
    Video::default().write(&source);
    let (p, _) = project(&[&source]);
    let rate = FrameRate::FPS_30;
    let player = Player::new(Arc::new(p), || {});
    player.set_size((160, 90));
    let shows = |n: i64| {
        wait(&format!("picture {n}"), || player.take_picture().filter(|i| near(pixel(i, 0.5, 0.5), [grey(n); 3], 3)));
    };
    let (from, to) = (rate.time_of(15), rate.time_of(30));
    player.set_range(Some((from, to)));
    // Everything can still be looked at.
    player.seek(rate.time_of(50));
    shows(50);
    // It plays from the start of the part, to its end, where its last picture stays.
    player.play();
    assert_eq!(player.position(), from);
    let mut furthest = Time::ZERO;
    wait("playing", || {
        furthest = furthest.max(player.position());
        let _ = player.take_picture();
        (!player.is_playing()).then_some(())
    });
    assert_eq!((player.position(), furthest), (to, to));
    // Again from the end, and out of the part it stops.
    player.play();
    assert_eq!(player.position(), from);
    player.seek(rate.time_of(5));
    assert!(!player.is_playing());
    shows(5);
    player.play();
    wait("a start", || (player.position() > from + rate.frame()).then_some(()));
    // The part shrinks past the playhead.
    player.set_range(Some((from, from + rate.frame())));
    assert!(!player.is_playing());
    // At its end the last picture that stays is shown, and elsewhere the one that is there.
    player.set_range(Some((from, to)));
    player.seek(to);
    shows(29);
    player.seek(to + rate.frame());
    shows(31);
    player.seek(to);
    shows(29);
    player.set_range(None);
    player.seek(rate.time_of(3));
    shows(3);
    player.seek(to);
    shows(30);
}

#[test]
fn a_file_can_begin_before_its_pictures() {
    if !available() {
        return;
    }
    let folder = Folder::new("lead-in");
    let source = folder.file("a.mkv");
    Video { format: "matroska", ..Default::default() }.write(&source);
    let lead = sharex_video_editor::probe::lead_in(&source).unwrap().seconds();
    // The sound's encoder begins a little early.
    assert!((0.0..0.05).contains(&lead), "{lead}");
}
