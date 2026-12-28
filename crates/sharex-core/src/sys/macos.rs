//! macOS app bundles: the executable sits in `ShareX.app/Contents/MacOS`, a folder that belongs to the signed
//! bundle and, on the default case-insensitive file system, already holds the `sharex` executable under the name
//! portable mode wants for its `ShareX` folder.

use std::ffi::{c_void, CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The running program `exe` where the user has it. macOS runs an app that was downloaded and never moved from a
/// read-only folder with a random name ("app translocation"), which is gone when it quits: a login item or a browser's
/// host with that path is broken from then on, and the `Portable` file beside the app isn't there.
pub(super) fn original_executable(exe: PathBuf) -> PathBuf {
    static ORIGINAL: OnceLock<Option<PathBuf>> = OnceLock::new();
    if !is_translocated(&exe) {
        return exe;
    }
    let original = ORIGINAL.get_or_init(|| {
        let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))?;
        let original = original_path(bundle)?.join(exe.strip_prefix(bundle).ok()?);
        log::info!("ShareX runs from {}; it is {}", exe.display(), original.display());
        original.is_file().then_some(original)
    });
    original.clone().unwrap_or(exe)
}

fn is_translocated(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "AppTranslocation")
}

/// `SecTranslocateCreateOriginalPathForURL`: in Security.framework since macOS 10.12, but in no header, so it is looked
/// up. `None` when there is no such function or it knows no other path.
fn original_path(path: &Path) -> Option<PathBuf> {
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(allocator: *const c_void, bytes: *const u8, length: isize, folder: u8) -> *const c_void;
        fn CFURLGetFileSystemRepresentation(url: *const c_void, absolute: u8, buffer: *mut u8, size: isize) -> u8;
        fn CFRelease(value: *const c_void);
    }
    type CreateOriginalPath = unsafe extern "C" fn(*const c_void, *mut *const c_void) -> *const c_void;

    let bytes = path.as_os_str().as_bytes();
    let mut buffer = [0u8; 4096];
    // SAFETY: the framework is a part of the system and stays loaded; the function has had this signature since it was
    // added. Both URLs are made here and released once, and the buffer is as large as is said.
    unsafe {
        let security = libc::dlopen(c"/System/Library/Frameworks/Security.framework/Security".as_ptr(), libc::RTLD_LAZY);
        if security.is_null() {
            return None;
        }
        let function = libc::dlsym(security, c"SecTranslocateCreateOriginalPathForURL".as_ptr());
        if function.is_null() {
            return None;
        }
        let create = std::mem::transmute::<*mut c_void, CreateOriginalPath>(function);
        let url = CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, 1);
        if url.is_null() {
            return None;
        }
        let original = create(url, std::ptr::null_mut());
        CFRelease(url);
        if original.is_null() {
            return None;
        }
        let read = CFURLGetFileSystemRepresentation(original, 1, buffer.as_mut_ptr(), buffer.len() as isize) != 0;
        CFRelease(original);
        if !read {
            return None;
        }
    }
    let end = CStr::from_bytes_until_nul(&buffer).ok()?;
    Some(PathBuf::from(OsStr::from_bytes(end.to_bytes())))
}

/// The folder that holds the `.app` bundle when `folder` is a bundle's `Contents/MacOS`, otherwise `None`.
pub(super) fn app_bundle_parent(folder: &Path) -> Option<PathBuf> {
    let contents = folder.parent()?;
    let bundle = contents.parent()?;
    let is_bundle = folder.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()?.eq_ignore_ascii_case("app");
    is_bundle.then(|| bundle.parent().map(Path::to_path_buf)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_executable_folder_maps_to_the_folder_holding_the_bundle() {
        assert_eq!(
            app_bundle_parent(Path::new("/Users/me/Apps/ShareX.app/Contents/MacOS")),
            Some(PathBuf::from("/Users/me/Apps"))
        );
        assert_eq!(
            app_bundle_parent(Path::new("/Volumes/USB/ShareX.APP/Contents/MacOS")),
            Some(PathBuf::from("/Volumes/USB"))
        );
    }

    #[test]
    fn an_app_that_is_not_translocated_is_where_it_runs() {
        let exe = PathBuf::from("/Applications/ShareX.app/Contents/MacOS/sharex");
        assert_eq!(original_executable(exe.clone()), exe);
        let random = Path::new("/private/var/folders/ab/T/AppTranslocation/0A1B/d/ShareX.app/Contents/MacOS/sharex");
        assert!(is_translocated(random) && !is_translocated(&exe));
        // The system's function takes a path that isn't translocated, and gives that or nothing.
        let folder = std::env::temp_dir().canonicalize().unwrap();
        assert!(original_path(&folder).is_none_or(|p| p.canonicalize().unwrap() == folder));
    }

    #[test]
    fn a_plain_folder_is_not_a_bundle() {
        assert_eq!(app_bundle_parent(Path::new("/Users/me/ShareX-GPUI/target/debug")), None);
        assert_eq!(app_bundle_parent(Path::new("/Users/me/ShareX/Contents/MacOS")), None);
        assert_eq!(app_bundle_parent(Path::new("/Users/me/ShareX.app/Contents/Resources")), None);
        assert_eq!(app_bundle_parent(Path::new("/MacOS")), None);
    }
}
