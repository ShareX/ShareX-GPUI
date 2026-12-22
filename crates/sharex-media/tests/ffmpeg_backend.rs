//! The FFmpeg backend (Linux and macOS) end to end on a clip FFmpeg makes: open, length and size, the first frame, the
//! filmstrip, play, seek, frame steps and the end. Skipped when there is no `ffmpeg` on `PATH`. The clip has no sound,
//! so no audio device is ever opened.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use sharex_media::{Player, Status};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn ffmpeg() -> Option<PathBuf> {
    let ok = Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success());
    ok.then(|| PathBuf::from("ffmpeg"))
}

/// 2 s of 30 fps 64 x 48 test picture, every frame a key frame so seeks are cheap.
fn clip(dir: &Path, ffmpeg: &Path) -> PathBuf {
    let path = dir.join("clip: with colon.mp4");
    let status = Command::new(ffmpeg)
        .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=30:duration=2", "-g", "1", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .expect("running ffmpeg");
    assert!(status.success());
    path
}

/// A new folder under the temp folder for one test, named after `label`.
fn test_dir(label: &str) -> PathBuf {
    sharex_test_support::temp_dir(format!("media-{label}"))
}

fn until(what: &str, secs: f64, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed().as_secs_f64() < secs, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn plays_a_clip_through_ffmpeg() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("no ffmpeg on PATH: skipped");
        return;
    };
    let dir = test_dir("play");
    let path = clip(&dir, &ffmpeg);
    assert!(Player::supported());

    let player = Player::open(&path, &ffmpeg).unwrap();
    until("the clip to load", 20.0, || !matches!(player.status(), Status::Loading));
    let Status::Ready(info) = player.status() else { panic!("{:?}", player.status()) };
    assert!((info.duration - 2.0).abs() < 0.05, "{info:?}");
    assert_eq!((info.width, info.height), (64, 48));

    // Paused at the start with the first frame.
    let first = player.take_frame().expect("the first frame");
    assert_eq!((first.width, first.height, first.bgra.len()), (64, 48, 64 * 48 * 4));
    assert!(first.position.abs() < 0.001);
    assert!(first.bgra.chunks(4).all(|p| p[3] == 255));

    let thumbs = sharex_media::thumbnails(&path, &ffmpeg, info.duration, 4, (32, 32), &Default::default()).unwrap();
    assert_eq!(thumbs.iter().map(|f| f.position).collect::<Vec<_>>(), vec![0.0, 0.5, 1.0, 1.5]);
    assert!(thumbs.iter().all(|f| (f.width, f.height) == (32, 24)));

    // A paused seek shows the frame there; steps move one frame each way.
    player.seek(1.0);
    until("the seek", 20.0, || player.position() == 1.0);
    let mut frame = None;
    until("the frame at 1 s", 20.0, || {
        frame = player.take_frame().or(frame.take());
        frame.as_ref().is_some_and(|f| (f.position - 1.0).abs() < 0.01)
    });
    player.step(true);
    until("a step forward", 20.0, || (player.position() - (1.0 + 1.0 / 30.0)).abs() < 0.005);
    player.step(false);
    player.step(false);
    until("two steps back", 20.0, || (player.position() - (1.0 - 1.0 / 30.0)).abs() < 0.005);

    // Playing moves on and reaches the end.
    player.play();
    until("playback", 20.0, || player.is_playing());
    let from = player.position();
    until("time to pass", 20.0, || player.position() > from + 0.3);
    until("the end", 20.0, || player.is_ended());
    assert!(!player.is_playing());
    assert_eq!(player.position(), info.duration);

    // Play again starts over.
    player.play();
    until("playing from the start", 20.0, || player.is_playing() && player.position() < 1.0);
    player.pause();
    until("the pause", 20.0, || !player.is_playing());
    drop(player);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A variable frame rate: 10 fps with the frames from 0.5 s to 1.0 s left out, so 0.4 s is followed by 1.1 s.
#[test]
fn seeks_and_steps_follow_the_frames_own_times() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("no ffmpeg on PATH: skipped");
        return;
    };
    let dir = test_dir("vfr");
    let path = dir.join("vfr.mkv");
    let status = Command::new(&ffmpeg)
        .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=10:duration=2"])
        .args(["-vf", "select='not(between(n,5,10))'", "-fps_mode", "vfr", "-g", "1", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .expect("running ffmpeg");
    assert!(status.success());
    let player = Player::open(&path, &ffmpeg).unwrap();
    until("the clip to load", 20.0, || !matches!(player.status(), Status::Loading));
    assert!(matches!(player.status(), Status::Ready(_)), "{:?}", player.status());
    let shown = |want: f64| {
        let mut frame = None;
        until(&format!("the frame at {want}"), 20.0, || {
            frame = player.take_frame().or(frame.take());
            frame.as_ref().is_some_and(|f| (f.position - want).abs() < 0.005)
        });
    };

    // In the gap, the frame shown is the last one before it.
    player.seek(0.7);
    shown(0.4);
    // Steps cross the gap frame by frame.
    player.step(true);
    shown(1.1);
    until("the position after the step", 20.0, || (player.position() - 1.1).abs() < 0.005);
    player.step(false);
    shown(0.4);
    // A step sent right after a seek runs from the frame the seek shows.
    player.seek(1.5);
    player.step(true);
    shown(1.6);
    until("the position after seek and step", 20.0, || (player.position() - 1.6).abs() < 0.005);
    // Seek, step and play in one go: the seek and the step happen, then it plays.
    player.seek(0.2);
    player.step(true);
    player.play();
    until("playback after seek, step and play", 20.0, || player.is_playing());
    drop(player);

    // A millisecond time base at 30 fps (frames at 0, 33, 67, 100 ms): each step is the next frame.
    let path = dir.join("ms.mkv");
    let status = Command::new(&ffmpeg)
        .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=30:duration=1", "-g", "1", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .expect("running ffmpeg");
    assert!(status.success());
    let player = Player::open(&path, &ffmpeg).unwrap();
    until("the clip to load", 20.0, || !matches!(player.status(), Status::Loading));
    for want in [0.033, 0.067, 0.1] {
        player.step(true);
        until(&format!("the step to {want}"), 20.0, || (player.position() - want).abs() < 0.0001);
    }
    player.step(false);
    until("the step back to 0.067", 20.0, || (player.position() - 0.067).abs() < 0.0001);
    // A seek just before a frame's start shows the frame before it.
    player.seek(0.0328);
    until("the seek to 32.8 ms", 20.0, || player.position() == 0.0328);
    let mut frame = None;
    until("the frame at 0", 20.0, || {
        frame = player.take_frame().or(frame.take());
        frame.as_ref().is_some_and(|f| f.position.abs() < 0.0001)
    });
    drop(player);
    let _ = std::fs::remove_dir_all(&dir);
}

/// MPEG-TS, where a seek can land well past the time asked for: a paused seek still shows the frame at that time,
/// steps move one frame, and playing after a seek, or seeking while playing, starts from that frame.
#[test]
fn mpeg_ts_seeks_show_the_frame_asked_for() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("no ffmpeg on PATH: skipped");
        return;
    };
    let dir = test_dir("ts");
    let path = dir.join("clip.ts");
    let status = Command::new(&ffmpeg)
        .args(["-nostdin", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=30:duration=8", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-f", "mpegts"])
        .arg(&path)
        .status()
        .expect("running ffmpeg");
    assert!(status.success());
    let player = Player::open(&path, &ffmpeg).unwrap();
    until("the clip to load", 20.0, || !matches!(player.status(), Status::Loading));
    let Status::Ready(info) = player.status() else { panic!("{:?}", player.status()) };
    let frame_at = |t: f64| {
        let mut frame = None;
        until(&format!("the frame shown at {t}"), 20.0, || {
            frame = player.take_frame().or(frame.take());
            frame.as_ref().is_some_and(|f| f.position <= t + 1e-6 && f.position > t - 1.0 / 30.0 - 1e-6)
        });
        frame.unwrap().position
    };
    for t in [1.6, 4.25] {
        player.seek(t);
        let shown = frame_at(t);
        player.step(true);
        until("a step forward", 20.0, || (player.position() - (shown + 1.0 / 30.0)).abs() < 0.002);
        player.step(false);
        until("a step back", 20.0, || (player.position() - shown).abs() < 0.002);
    }
    // Playing after a paused seek starts with the frame shown there, and plays on.
    let playing_from = |t: f64| {
        let mut first = None;
        until(&format!("frames playing from {t}"), 20.0, || {
            // A frame from before a seek while playing is from much later in this clip: not this play's.
            if let Some(f) = player.take_frame().filter(|f| f.position < t + 0.5) {
                first.get_or_insert(f.position);
            }
            // The position can still be the one before the seek for a moment.
            first.is_some() && player.is_playing() && (t + 0.3..t + 2.0).contains(&player.position())
        });
        assert!(!player.is_ended());
        let first = first.expect("a frame while playing");
        assert!(first <= t + 1.0 / 30.0 + 1e-6 && first > t - 1.0 / 30.0 - 1e-6, "the first frame from {t} was at {first}");
    };
    player.seek(4.25);
    frame_at(4.25);
    player.play();
    playing_from(4.25);
    // A seek while playing goes on playing from there.
    player.seek(1.6);
    playing_from(1.6);
    player.pause();
    until("the pause", 20.0, || !player.is_playing());
    // Near the end, the last frame.
    player.seek(info.duration - 0.01);
    frame_at(info.duration - 0.01);
    drop(player);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_ffmpeg_or_a_non_video_fails_cleanly() {
    let dir = test_dir("bad");
    let text = dir.join("notes.txt");
    std::fs::write(&text, "not a video").unwrap();

    let player = Player::open(&text, Path::new("/nonexistent/ffmpeg")).unwrap();
    until("the failure", 20.0, || !matches!(player.status(), Status::Loading));
    let Status::Failed(message) = player.status() else { panic!("{:?}", player.status()) };
    assert!(message.contains("FFmpeg was not found"), "{message}");

    if let Some(ffmpeg) = ffmpeg() {
        let player = Player::open(&text, &ffmpeg).unwrap();
        until("the failure", 20.0, || !matches!(player.status(), Status::Loading));
        assert!(matches!(player.status(), Status::Failed(_) | Status::Invalid), "{:?}", player.status());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
