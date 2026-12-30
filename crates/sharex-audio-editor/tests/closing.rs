//! ShareX closing while sound is recorded. In a file of its own: it can't be undone in the process.

use sharex_audio_editor::library::Library;
use sharex_audio_editor::recorder::{Phase, Recorder, RATE};
use sharex_media::save::{stop_all, wait_until_stopped};
use std::time::{Duration, Instant};

#[test]
fn a_recording_is_whole_when_sharex_closes() {
    if sharex_ffmpeg::init().is_err() {
        return;
    }
    let path = sharex_test_support::temp_dir("audio-closing").join("a.flac");
    let recorder = Recorder::test_tone(path, usize::MAX);
    let start = Instant::now();
    while recorder.sound().frames() < 9600 {
        assert!(start.elapsed().as_secs() < 20, "{:?}", recorder.phase());
        std::thread::sleep(Duration::from_millis(5));
    }
    stop_all();
    wait_until_stopped();
    // The phase follows the file by a moment.
    let source = loop {
        match recorder.phase() {
            Phase::Done(source, None) => break source,
            Phase::Running(_) if start.elapsed().as_secs() < 20 => std::thread::sleep(Duration::from_millis(1)),
            other => panic!("{other:?}"),
        }
    };
    let read = Library::new(|| {}).get(&source, RATE);
    read.wait().unwrap();
    assert_eq!(read.frames(), recorder.sound().frames());
}
