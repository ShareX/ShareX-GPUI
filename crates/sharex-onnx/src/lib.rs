//! ONNX Runtime allows one environment per process, and `ort` refuses a second one even after the first is dropped, so
//! every model runner (`sharex-ocr`, `sharex-background-remover`) builds its sessions on this one. Sessions keep it
//! alive.
//!
//! ONNX Runtime is Microsoft's shared library, loaded here the first time a model runs, as the C# app's
//! `Microsoft.ML.OnnxRuntime` loads it on first use. Nothing of it runs before then, so ShareX starts on any CPU and
//! without the library; OCR and the Background remover then report why they can't run. The build puts the library
//! next to the executables (see `build.rs`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use anyhow::anyhow;
use sharex_l10n::{tools as t, tr};

#[cfg(windows)]
mod signature;

/// The process's ONNX Runtime environment, built on first use. Built under a lock, so two first callers cannot race;
/// a failed load or build is tried again next time.
pub fn environment() -> anyhow::Result<&'static ort::environment::Environment> {
    static ENVIRONMENT: OnceLock<ort::environment::Environment> = OnceLock::new();
    static INIT: Mutex<()> = Mutex::new(());
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    let _guard = INIT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    let path = library_path();
    // On Windows the libraries must carry Microsoft's signature before any of their code runs (see `signature.rs`). A
    // debug build that `ORT_DYLIB_PATH` points at a developer's own, unsigned build of the library loads it as it is.
    #[cfg(windows)]
    if !(cfg!(debug_assertions) && std::env::var_os("ORT_DYLIB_PATH").is_some_and(|p| !p.is_empty())) {
        signature::check_libraries(&path)?;
    }
    if !path.is_file() {
        return Err(anyhow!("{}", tr(t::Onnx_RuntimeMissing).replace("{0}", &path.display().to_string())));
    }
    // `ort` reads `ORT_DYLIB_PATH` itself only when its API is used before a library is loaded. This loads one first,
    // and every session is built on the environment it returns, so that never happens.
    let builder = ort::init_from(&path).map_err(|e| anyhow!("{}", tr(t::Onnx_RuntimeNotLoaded).replace("{0}", &e.to_string())))?;
    let environment = builder.with_name("ShareX").build()?;
    Ok(ENVIRONMENT.get_or_init(|| environment))
}

/// In a debug build `ORT_DYLIB_PATH` when it is set (as `ort` reads it), else the library next to the executable. Never
/// a bare name for the system to find: Windows has an older `onnxruntime.dll` of its own in System32.
fn library_path() -> PathBuf {
    if let Some(path) = library_override(cfg!(debug_assertions), std::env::var_os("ORT_DYLIB_PATH")) {
        return path;
    }
    let exe = std::env::current_exe().ok();
    let folder = exe.as_deref().and_then(Path::parent).unwrap_or(Path::new("."));
    let beside = folder.join(library_file_name());
    if !beside.is_file()
        && let Some(profile) = cargo_profile_folder(folder)
    {
        return profile.join(library_file_name());
    }
    beside
}

/// `ORT_DYLIB_PATH`, for a developer's own build of the library. A release build ignores it and only ever loads the
/// library it ships with, as the C# app does: an environment variable is no reason for ShareX to load code from
/// elsewhere.
fn library_override(debug: bool, value: Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value.filter(|v| debug && !v.is_empty())?);
    // Made absolute here, from the working folder, so `ort` loads the file `environment` checked.
    Some(std::path::absolute(&path).unwrap_or(path))
}

/// `<target>/<profile>` for a test binary that Cargo's build directory layout runs from
/// `<target>/<profile>/build/<package>/<hash>/out` (Cargo 1.100), where the build puts the library. `None` for any other
/// folder, so a shipped ShareX only ever loads the library next to it.
fn cargo_profile_folder(folder: &Path) -> Option<&Path> {
    if folder.file_name()? != "out" {
        return None;
    }
    let hash = folder.parent()?;
    let hash_name = hash.file_name()?.to_str()?;
    if hash_name.len() != 16 || !hash_name.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let build = hash.parent()?.parent()?;
    if build.file_name()? != "build" {
        return None;
    }
    build.parent()
}

/// `onnxruntime.dll`, `libonnxruntime.so` or `libonnxruntime.dylib`.
fn library_file_name() -> String {
    format!("{}onnxruntime{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX)
}

/// The Catmull-Rom weights (`SKCubicResampler.CatmullRom`) of the four source pixels around a sample `t` (0 to 1) past
/// the second one, as the model runners scale their inputs.
pub fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        (-t3 + 2.0 * t2 - t) / 2.0,
        (3.0 * t3 - 5.0 * t2 + 2.0) / 2.0,
        (-3.0 * t3 + 4.0 * t2 + t) / 2.0,
        (t3 - t2) / 2.0,
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_caller_gets_the_same_environment() {
        let first = super::environment().unwrap() as *const _;
        let second = std::thread::spawn(|| super::environment().unwrap() as *const _ as usize).join().unwrap();
        assert_eq!(first as usize, second);
    }

    #[test]
    fn a_test_binary_in_cargos_build_folder_finds_the_profile_folder() {
        use std::path::Path;
        let profile = Path::new("target").join("debug");
        let out = profile.join("build").join("sharex-ocr").join("2cafef92a0a46325").join("out");
        assert_eq!(super::cargo_profile_folder(&out), Some(profile.as_path()));
        // The older layout's `deps`, an installed ShareX and a folder named `out` elsewhere get nothing.
        assert_eq!(super::cargo_profile_folder(&profile.join("deps")), None);
        assert_eq!(super::cargo_profile_folder(Path::new("ShareX")), None);
        assert_eq!(super::cargo_profile_folder(&Path::new("a").join("b").join("c").join("out")), None);
        assert_eq!(super::cargo_profile_folder(Path::new("out")), None);
        // Only Cargo's 16 hex digit hash folder, not any folder there.
        assert_eq!(super::cargo_profile_folder(&profile.join("build").join("sharex").join("app").join("out")), None);
    }

    #[test]
    fn only_a_debug_build_honours_ort_dylib_path() {
        use std::ffi::OsString;
        let set = || Some(OsString::from("my-onnxruntime"));
        assert_eq!(super::library_override(false, set()), None);
        let path = super::library_override(true, set()).unwrap();
        assert!(path.is_absolute() && path.ends_with("my-onnxruntime"), "{}", path.display());
        assert_eq!(super::library_override(true, Some(OsString::new())), None);
        assert_eq!(super::library_override(true, None), None);
    }

    #[test]
    fn the_library_is_next_to_the_executable() {
        // The build copies it there, for the test binaries too (or to the profile folder they are run from).
        let name = super::library_file_name();
        assert!(["onnxruntime.dll", "libonnxruntime.so", "libonnxruntime.dylib"].contains(&name.as_str()), "{name}");
        if std::env::var_os("ORT_DYLIB_PATH").is_none() {
            assert!(super::library_path().is_file(), "{} is missing", super::library_path().display());
        }
    }
}
