//! Loading FFmpeg's libraries. They ship next to the executable (`build.rs`), and the ones there are the ones used.

use crate::{sys, Error, Result};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Loads the libraries and checks their versions, once; later calls give the first answer. Every other call in this
/// crate needs this to have succeeded.
pub fn init() -> Result<()> {
    static LOADED: OnceLock<Result<()>> = OnceLock::new();
    LOADED
        .get_or_init(|| {
            platform::load().map_err(|e| if platform::is_old_system() { Error::old_system(e) } else { Error::missing(e) })?;
            // SAFETY: the libraries are loaded, and these take nothing or a plain number.
            let versions = unsafe {
                sys::av_log_set_level(sys::AV_LOG_FATAL as i32);
                [
                    ("avutil", sys::avutil_version(), sys::LIBAVUTIL_VERSION_MAJOR),
                    ("swresample", sys::swresample_version(), sys::LIBSWRESAMPLE_VERSION_MAJOR),
                    ("swscale", sys::swscale_version(), sys::LIBSWSCALE_VERSION_MAJOR),
                    ("avcodec", sys::avcodec_version(), sys::LIBAVCODEC_VERSION_MAJOR),
                    ("avformat", sys::avformat_version(), sys::LIBAVFORMAT_VERSION_MAJOR),
                    ("avfilter", sys::avfilter_version(), sys::LIBAVFILTER_VERSION_MAJOR),
                ]
            };
            // Struct layouts only change with a major version.
            match versions.iter().find(|(_, version, major)| version >> 16 != *major) {
                Some((name, version, major)) => Err(Error::missing(format!("{name} is version {}, not {major}", version >> 16))),
                None => Ok(()),
            }
        })
        .clone()
}

/// Whether FFmpeg may be asked for VA-API, which its GPU decoder and Intel's encoders use on Linux. The pinned build loads
/// these libraries of the system on first use and ends the process when one is missing, so they are looked for here first.
#[cfg(target_os = "linux")]
pub(crate) fn has_va_api() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        ["libdrm.so.2", "libX11.so.6", "libva.so.2", "libva-drm.so.2", "libva-x11.so.2"].iter().all(|name| platform::open(name.as_ref()).is_ok())
    })
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn has_va_api() -> bool {
    true
}

/// The folder the libraries are in: the executable's, or for a test binary, which Cargo's newer build directory layout runs
/// from `<profile>/build/<package>/<hash>/out`, the profile folder the build script put them in.
fn folder() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let beside = exe.parent()?;
    let hash = beside.file_name().filter(|n| *n == "out").and(beside.parent());
    let build = hash
        .filter(|h| h.file_name().is_some_and(|n| n.len() == 16 && n.to_string_lossy().bytes().all(|b| b.is_ascii_hexdigit())))
        .and_then(|h| h.parent()?.parent())
        .filter(|b| b.file_name().is_some_and(|n| n == "build"));
    Some(build.and_then(|b| b.parent()).unwrap_or(beside).to_path_buf())
}

/// The first macOS the libraries are built for (`homebrew.rs`).
pub const OLDEST_MACOS: u32 = 15;

#[cfg(windows)]
mod platform {
    pub fn is_old_system() -> bool {
        false
    }

    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};

    /// Loads each DLL from the executable's own folder by its full path, in the order they depend on each other. The
    /// linker's delay-load stubs then find them loaded, so no search path is ever used.
    pub fn load() -> Result<(), String> {
        let folder = super::folder().ok_or("the executable's folder is unknown")?;
        for name in ["avutil-61.dll", "swresample-7.dll", "swscale-10.dll", "avcodec-63.dll", "avformat-63.dll", "avfilter-12.dll"] {
            let path = folder.join(name);
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            // SAFETY: `wide` is a NUL-terminated path, and the reserved handle is null.
            let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32) };
            if module.is_null() {
                return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
            }
        }
        Ok(())
    }
}

/// Links the functions on Windows, and looks each up in its shared library on first use elsewhere, where linking would
/// keep ShareX from starting without the libraries.
#[cfg(windows)]
macro_rules! functions {
    ($($library:tt $short:ident { $(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)* })*) => {
        $(
            #[link(name = $library, kind = "raw-dylib")]
            unsafe extern "C" {
                $(pub fn $name($($arg: $ty),*) $(-> $ret)?;)*
            }
        )*
    };
}
#[cfg(not(windows))]
macro_rules! functions {
    ($($library:tt $short:ident { $(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)* })*) => {
        $($(
            pub unsafe fn $name($($arg: $ty),*) $(-> $ret)? {
                static SYMBOL: crate::load::Symbol = crate::load::Symbol::new($library, concat!(stringify!($name), "\0"));
                // SAFETY: the symbol is the function of this name, whose type FFmpeg's headers give.
                unsafe {
                    core::mem::transmute::<*mut core::ffi::c_void, unsafe extern "C" fn($($ty),*) $(-> $ret)?>(SYMBOL.address())($($arg),*)
                }
            }
        )*)*
    };
}
pub(crate) use functions;

#[cfg(not(windows))]
pub(crate) use platform::Symbol;

#[cfg(not(windows))]
mod platform {
    use std::collections::HashMap;
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::OnceLock;

    unsafe extern "C" {
        fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlerror() -> *const c_char;
    }

    /// Whether this is a macOS from before [`super::OLDEST_MACOS`].
    #[cfg(target_os = "macos")]
    pub fn is_old_system() -> bool {
        unsafe extern "C" {
            fn sysctlbyname(name: *const c_char, value: *mut c_void, size: *mut usize, new: *mut c_void, new_size: usize) -> c_int;
        }
        let (mut text, mut size) = ([0u8; 32], 32usize);
        // SAFETY: a NUL-terminated name, and a buffer with its size.
        let code = unsafe { sysctlbyname(c"kern.osproductversion".as_ptr(), text.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
        let major = text.split(|&b| b == b'.' || b == 0).next().and_then(|t| std::str::from_utf8(t).ok()?.parse::<u32>().ok());
        code == 0 && major.is_some_and(|m| m < super::OLDEST_MACOS)
    }
    #[cfg(not(target_os = "macos"))]
    pub fn is_old_system() -> bool {
        false
    }

    const RTLD_NOW: c_int = 2;
    #[cfg(target_os = "macos")]
    const RTLD_GLOBAL: c_int = 0x8;
    #[cfg(not(target_os = "macos"))]
    const RTLD_GLOBAL: c_int = 0x100;

    /// The loaded libraries by the name the bindings give them (`avutil-61`), as addresses.
    static HANDLES: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();

    pub(super) fn open(path: &Path) -> Result<usize, String> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        // SAFETY: a NUL-terminated name; the library stays loaded for the life of the process.
        let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
        if !handle.is_null() {
            return Ok(handle as usize);
        }
        // SAFETY: `dlerror` gives a NUL-terminated string or null after a failed call.
        let reason = unsafe {
            let e = dlerror();
            if e.is_null() { String::new() } else { CStr::from_ptr(e).to_string_lossy().into_owned() }
        };
        Err(if reason.is_empty() { path.display().to_string() } else { reason })
    }

    /// The libraries next to the executable, or the system's when they are the same major version.
    pub fn load() -> Result<(), String> {
        let mut handles = HashMap::new();
        for library in ["avutil-61", "swresample-7", "swscale-10", "avcodec-63", "avformat-63", "avfilter-12"] {
            let (name, major) = library.split_once('-').unwrap_or((library, ""));
            let file = if cfg!(target_os = "macos") { format!("lib{name}.{major}.dylib") } else { format!("lib{name}.so.{major}") };
            let result = match super::folder().map(|f| f.join(&file)).filter(|p| p.is_file()) {
                Some(own) => open(&own),
                None => open(Path::new(&file)),
            };
            handles.insert(library, result?);
        }
        HANDLES.set(handles).map_err(|_| "the libraries were loaded twice".to_owned())
    }

    pub(crate) struct Symbol {
        library: &'static str,
        name: &'static str,
        address: OnceLock<usize>,
    }

    impl Symbol {
        pub(crate) const fn new(library: &'static str, name: &'static str) -> Self {
            Self { library, name, address: OnceLock::new() }
        }

        /// The function's address. Panics when [`super::init`] has not loaded the libraries, or when a library of the right
        /// version lacks the function, which no FFmpeg build does.
        pub(crate) fn address(&self) -> *mut c_void {
            *self.address.get_or_init(|| {
                let handle = HANDLES.get().and_then(|h| h.get(self.library)).expect("sharex_ffmpeg::init must succeed first");
                // SAFETY: `name` ends in NUL (`functions!`), and the handle is a loaded library's.
                let address = unsafe { dlsym(*handle as *mut c_void, self.name.as_ptr().cast()) };
                assert!(!address.is_null(), "{} has no {}", self.library, self.name);
                address as usize
            }) as *mut c_void
        }
    }
}
