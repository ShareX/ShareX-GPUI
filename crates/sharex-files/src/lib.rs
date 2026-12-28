//! Puts a file that was written beside another in its place.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long it waits in all is the sum: under half a second.
const WAITS: [u64; 6] = [10, 20, 40, 80, 120, 200];

/// `std::fs::rename`, trying again for a moment while another program holds one of the files. On Windows a virus scanner
/// or a program that syncs the folder (OneDrive, Dropbox) opens a file as soon as it is written, and until it is done
/// the file can't be moved, nor can one be moved over it.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for wait in WAITS {
        match std::fs::rename(from, to) {
            Err(e) if is_held(&e) => std::thread::sleep(Duration::from_millis(wait)),
            result => return result,
        }
    }
    std::fs::rename(from, to)
}

/// The file that `path` is a link to, or `path` itself. A file that replaces another belongs there: put in the place of
/// the link, what it led to (in a synced folder, or on another disk) would get no more changes.
pub fn linked(path: &Path) -> PathBuf {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
    if is_link { std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()) } else { path.to_path_buf() }
}

/// [`rename`] of the finished file `new` over the user's file `old`, whose permissions it takes on Linux and macOS: a
/// file only its owner can read stays that.
pub fn replace(new: &Path, old: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Ok(there) = std::fs::metadata(old) {
        // A disk without permissions (FAT) refuses, and needs none.
        let _ = std::fs::set_permissions(new, there.permissions());
    }
    rename(new, old)
}

/// Whether the error may be another program's hold on the file: `ERROR_SHARING_VIOLATION`, `ERROR_LOCK_VIOLATION`, or the
/// `ERROR_ACCESS_DENIED` Windows gives for a target that is open. Elsewhere an open file doesn't keep it from being moved.
fn is_held(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_not_there_is_an_error_at_once() {
        let folder = sharex_test_support::temp_dir("files-missing");
        let started = std::time::Instant::now();
        assert_eq!(rename(&folder.join("a"), &folder.join("b")).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(started.elapsed() < Duration::from_millis(300));
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_place_and_its_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = sharex_test_support::temp_dir("files-replaced");
        let (file, link) = (folder.join("file"), folder.join("link"));
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let target = linked(&link);
        assert_eq!(target, file.canonicalize().unwrap());
        assert_eq!(linked(&file), file);
        std::fs::write(folder.join("new"), "new").unwrap();
        replace(&folder.join("new"), &target).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
        // A link that leads nowhere is replaced itself.
        std::os::unix::fs::symlink(folder.join("gone"), folder.join("lost")).unwrap();
        assert_eq!(linked(&folder.join("lost")), folder.join("lost"));
    }

    /// The file replaced, or the new one, is open in another program for a moment.
    #[cfg(windows)]
    #[test]
    fn a_file_another_program_holds_is_moved_once_it_lets_go() {
        use std::os::windows::fs::OpenOptionsExt;
        for held in ["new", "old"] {
            let folder = sharex_test_support::temp_dir("files-held");
            let (new, old) = (folder.join("new"), folder.join("old"));
            std::fs::write(&new, "new").unwrap();
            std::fs::write(&old, "old").unwrap();
            // Shared for reading only, as a program that doesn't expect the file to be moved opens it.
            let hold = std::fs::File::options().read(true).share_mode(1).open(folder.join(held)).unwrap();
            assert!(is_held(&std::fs::rename(&new, &old).unwrap_err()), "{held}");
            let holder = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                drop(hold);
            });
            rename(&new, &old).unwrap();
            holder.join().unwrap();
            assert_eq!(std::fs::read_to_string(&old).unwrap(), "new", "{held}");
            assert!(!new.exists());
        }
    }
}
