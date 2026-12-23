//! macOS and Linux: a file goes to the trash through the system's own tool. The C# app calls the Windows shell here
//! (`FileSystem.DeleteFile` with `RecycleOption.SendToRecycleBin`), which these systems do not have. When the tool
//! fails or is missing, the file stays where it is: it is never deleted for good.

use std::io;
use std::path::Path;
use std::process::Command;

/// Puts one file in the system's trash. The real one runs the system's tool; the tests use one that records the call.
trait Trasher {
    fn trash(&self, path: &Path) -> io::Result<()>;
}

/// The system's own trash tool.
struct SystemTrash;

impl Trasher for SystemTrash {
    fn trash(&self, path: &Path) -> io::Result<()> {
        trash(path)
    }
}

/// Moves `path` to the trash.
pub fn send_to_recycle_bin(path: &Path) -> io::Result<()> {
    send_with(&SystemTrash, path)
}

/// Hands the trash the absolute path, so the path is never read as an option of the tool. The file is only ever moved
/// by the trash: nothing here deletes it.
fn send_with(trasher: &dyn Trasher, path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    trasher.trash(&path)
}

/// `NSFileManager.trashItemAtURL` through JavaScript for Automation, which needs no permission to control the Finder.
#[cfg(target_os = "macos")]
fn trash(path: &Path) -> io::Result<()> {
    let Some(text) = path.to_str() else {
        return Err(io::Error::other("the path is not UTF-8; osascript cannot pass it"));
    };
    let script = "function run(argv) { ObjC.import('Foundation'); \
                  return $.NSFileManager.defaultManager.trashItemAtURLResultingItemURLError($.NSURL.fileURLWithPath(argv[0]), null, null); }";
    let out = Command::new("osascript").args(["-l", "JavaScript", "-e", script]).arg(text).output()?;
    if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "true" {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stderr = stderr.trim();
        Err(io::Error::other(if stderr.is_empty() { "the trash refused the file".to_string() } else { format!("osascript: {stderr}") }))
    }
}

/// The freedesktop.org trash, through `gio trash` (GLib), which GNOME, KDE and most desktops ship.
#[cfg(not(target_os = "macos"))]
fn trash(path: &Path) -> io::Result<()> {
    let out = Command::new("gio").arg("trash").arg(path).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("gio trash: {}", String::from_utf8_lossy(&out.stderr).trim())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Records what it was asked to trash and fails or succeeds as told. It never touches a file.
    struct FakeTrash {
        seen: RefCell<Vec<std::path::PathBuf>>,
        fail: bool,
    }

    impl Trasher for FakeTrash {
        fn trash(&self, path: &Path) -> io::Result<()> {
            self.seen.borrow_mut().push(path.to_path_buf());
            if self.fail { Err(io::Error::other("gio trash: not available")) } else { Ok(()) }
        }
    }

    use crate::test_support::temp_dir;

    fn fake(fail: bool) -> FakeTrash {
        FakeTrash { seen: RefCell::new(Vec::new()), fail }
    }

    #[test]
    fn a_file_is_handed_to_the_trash_and_not_deleted_by_us() {
        let dir = temp_dir("handed");
        let file = dir.join("shot.png");
        std::fs::write(&file, b"x").unwrap();
        let t = fake(false);
        send_with(&t, &file).unwrap();
        assert_eq!(*t.seen.borrow(), vec![file.clone()]);
        // The fake moved nothing, so the file is still there: only the trash tool removes it.
        assert!(file.is_file());
    }

    #[test]
    fn a_failing_trash_keeps_the_file_and_reports_the_error() {
        let dir = temp_dir("failing");
        let file = dir.join("shot.png");
        std::fs::write(&file, b"x").unwrap();
        let t = fake(true);
        let err = send_with(&t, &file).unwrap_err();
        assert!(err.to_string().contains("not available"));
        assert!(file.is_file());
    }

    #[test]
    fn a_relative_path_reaches_the_trash_absolute() {
        let t = fake(false);
        send_with(&t, Path::new("-rf")).unwrap();
        assert!(t.seen.borrow()[0].is_absolute());
    }
}
