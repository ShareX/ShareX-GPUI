//! Temporary files and folders for the tests of every crate. What a test makes here is deleted when that test ends,
//! whether it passed or not: each test runs on a thread of its own, and the thread's end deletes what was made on it.
//! So call these on the test's own thread, not on one it starts, and don't keep a path for another test.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// What the test on this thread made, deleted with the thread.
struct Made(RefCell<Vec<PathBuf>>);

impl Drop for Made {
    fn drop(&mut self) {
        for path in self.0.get_mut().drain(..).rev() {
            // A thread the test started may still be closing a file, which Windows doesn't delete until then.
            for _ in 0..40 {
                if delete(&path).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

thread_local! {
    static MADE: Made = const { Made(RefCell::new(Vec::new())) };
}

/// Deletes the file or folder at `path`, if there is one. A link goes itself, not what it leads to.
fn delete(path: &Path) -> std::io::Result<()> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        // A link to a folder is deleted as a folder on Windows.
        Ok(_) => std::fs::remove_file(path).or_else(|e| std::fs::remove_dir(path).map_err(|_| e)),
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Deletes the file or folder at `path` when the running test ends.
pub fn delete_after_test(path: impl Into<PathBuf>) {
    MADE.with(|made| made.0.borrow_mut().push(path.into()));
}

/// A path under the system's temp folder that nothing is at yet, different in every call and ending in `label` (so
/// `label` may have an extension). What the test puts there is deleted when it ends.
pub fn temp_path(label: impl AsRef<str>) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("sharex-test-{}-{n}-{}", std::process::id(), label.as_ref()));
    // Left by a run that was stopped, whose process id this one got.
    let _ = delete(&path);
    delete_after_test(&path);
    path
}

/// A new, empty folder at a [`temp_path`].
pub fn temp_dir(label: impl AsRef<str>) -> PathBuf {
    let path = temp_path(label);
    std::fs::create_dir_all(&path).expect("the test's folder is made");
    path
}

/// The controls without a name in a window's accessibility tree (`Window::debug_a11y_tree_json`), each with its element
/// and the code that made it. A screen reader only says what kind of control such a one is.
pub fn unnamed_controls(tree: &str) -> Vec<String> {
    const CONTROLS: [&str; 13] =
        ["Button", "CheckBox", "RadioButton", "Switch", "TextInput", "MultilineTextInput", "PasswordInput", "SpinButton", "Slider", "ComboBox", "ListBoxOption", "TreeItem", "MenuItem"];
    let tree: serde_json::Value = serde_json::from_str(tree).expect("the tree is JSON");
    let nodes = tree["nodes"].as_object().expect("the tree has nodes");
    assert!(!nodes.is_empty(), "the tree is built");
    let text = |node: &serde_json::Value, key: &str| node["aria"][key].as_str().unwrap_or_default().trim().to_owned();
    let mut unnamed: Vec<String> = nodes
        .values()
        .filter(|n| CONTROLS.contains(&text(n, "role").as_str()) && text(n, "label").is_empty())
        .map(|n| format!("{} {} at {}", text(n, "role"), n["element_id"], n["source_location"]))
        .collect();
    unnamed.sort();
    unnamed.dedup();
    unnamed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a test's thread left, after it ended.
    fn on_a_test_thread(test: impl FnOnce() -> PathBuf + Send) -> PathBuf {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = std::thread::scope(|s| {
            s.spawn(move || {
                tx.send(test()).unwrap();
                panic!("a failed test");
            })
            .join()
        });
        rx.recv().unwrap()
    }

    #[test]
    fn files_and_folders_go_when_the_test_ends_even_by_a_panic() {
        let folder = on_a_test_thread(|| {
            let folder = temp_dir("folder");
            std::fs::create_dir(folder.join("inner")).unwrap();
            std::fs::write(folder.join("inner").join("a.txt"), "a").unwrap();
            folder
        });
        assert!(!folder.exists());
        let file = on_a_test_thread(|| {
            let file = temp_path("file.txt");
            assert!(!file.exists() && file.extension().is_some_and(|e| e == "txt"));
            std::fs::write(&file, "a").unwrap();
            file
        });
        assert!(!file.exists());
    }

    #[test]
    fn a_link_goes_without_what_it_leads_to() {
        let real = temp_dir("real");
        std::fs::write(real.join("kept.txt"), "a").unwrap();
        let target = real.clone();
        let link = on_a_test_thread(move || {
            let link = temp_path("link");
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &link).unwrap();
            // Windows may not let this user make links; there is nothing to delete then.
            #[cfg(windows)]
            let _ = std::os::windows::fs::symlink_dir(&target, &link);
            link
        });
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(real.join("kept.txt").exists());
    }

    #[test]
    fn every_path_is_its_own() {
        assert_ne!(temp_path("same"), temp_path("same"));
    }
}

/// An X server on its own display, killed and its files removed when the guard drops, also after a failed assertion.
#[cfg(target_os = "linux")]
pub struct Xvfb {
    child: std::process::Child,
    pub display: String,
    number: u32,
}

#[cfg(target_os = "linux")]
impl Xvfb {
    /// `None` when there is no `Xvfb` to run (the test is skipped).
    pub fn start() -> Option<Self> {
        use std::process::{Command, Stdio};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..20 {
            let number = 700 + (std::process::id() % 200) + NEXT.fetch_add(1, Ordering::Relaxed) as u32 * 7;
            if Path::new(&format!("/tmp/.X{number}-lock")).exists() {
                continue;
            }
            let display = format!(":{number}");
            let args = [&display, "-screen", "0", "300x300x24", "-nolisten", "tcp", "-noreset"];
            let child = match Command::new("Xvfb").args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                Ok(child) => child,
                Err(e) => {
                    eprintln!("skipped: no Xvfb ({e})");
                    return None;
                }
            };
            let server = Self { child, display, number };
            for _ in 0..100 {
                if std::os::unix::net::UnixStream::connect(format!("/tmp/.X11-unix/X{number}")).is_ok() {
                    return Some(server);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        eprintln!("skipped: Xvfb did not start");
        None
    }
}

#[cfg(target_os = "linux")]
impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(format!("/tmp/.X{}-lock", self.number));
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{}", self.number));
    }
}
