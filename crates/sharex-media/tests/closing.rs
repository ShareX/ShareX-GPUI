//! ShareX closing while a file is written. In a file of its own: it can't be undone in the process.

use sharex_media::save::{is_cancelled, stop_all, wait_until_stopped, whole_file, Outcome};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[test]
fn an_unfinished_file_is_removed_as_sharex_closes() {
    let folder = sharex_test_support::temp_dir("closing");
    let path = folder.join("video.mp4");
    let (begun, wait) = std::sync::mpsc::channel();
    let writing = std::thread::spawn(move || {
        whole_file(&path, |partial| {
            std::fs::write(partial, "half")?;
            begun.send(())?;
            while !is_cancelled(&AtomicBool::new(false)) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Outcome::Cancelled)
        })
    });
    wait.recv().unwrap();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    stop_all();
    wait_until_stopped();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    assert_eq!(writing.join().unwrap().unwrap(), Outcome::Cancelled);
}
