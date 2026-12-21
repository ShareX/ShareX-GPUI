//! Puts Microsoft's ONNX Runtime shared library next to the executables, where `sharex_onnx::environment` loads it
//! the first time a model runs. These are the files of the NuGet packages the C# app ships
//! (`Microsoft.ML.OnnxRuntime.DirectML` on Windows, with `Microsoft.AI.DirectML`), and `Microsoft.ML.OnnxRuntime` on
//! Linux and macOS, all at the version the C# app uses. Microsoft's build picks its AVX2 and AVX-512 kernels at run
//! time, so it loads on any x86-64 CPU; the prebuilt library `ort` would link statically needs AVX in its static
//! initialisers and stopped every executable that linked it on a CPU without (#679).
//!
//! Each package's licence and third-party notices go in `Licenses/` beside the executables, as the C# app ships them.
//!
//! The packages are downloaded once into the user's cache folder and checked against their SHA-256 hash every time the
//! script runs, and the files next to the executables are compared byte for byte with the package's. When the
//! download is not possible (offline, `CARGO_NET_OFFLINE`, `SHAREX_ONNXRUNTIME_SKIP_DOWNLOAD`), the build still
//! succeeds with a warning; OCR and the Background remover then report that ONNX Runtime is missing, and
//! `ORT_DYLIB_PATH` can point a debug build at a library instead.
//!
//! On macOS it also links Apple Clang's `clang_rt.osx` static runtime, which the statically linked `ort-sys` CoreML
//! objects needed for `___isPlatformVersionAtLeast`. Nothing links ONNX Runtime statically any more, so nothing should
//! reference it now and the linker takes nothing from the archive; it stays until a macOS release build has run
//! without it.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use sha2::{Digest, Sha256};

struct Package {
    id: &'static str,
    version: &'static str,
    sha256: &'static str,
    /// The licence file at the package's root.
    license: &'static str,
}

const ONNXRUNTIME: Package = Package {
    id: "Microsoft.ML.OnnxRuntime",
    version: "1.24.4",
    sha256: "4b978d5065b85e7004b6c6f60ca494bd978fbe6836cbf0a0b52d82b61ab99638",
    license: "LICENSE",
};
const ONNXRUNTIME_DIRECTML: Package = Package {
    id: "Microsoft.ML.OnnxRuntime.DirectML",
    version: "1.24.4",
    sha256: "57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681",
    license: "LICENSE",
};
const DIRECTML: Package = Package {
    id: "Microsoft.AI.DirectML",
    version: "1.15.4",
    sha256: "4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9",
    license: "LICENSE.txt",
};

include!("../profile_dirs.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for var in ["CARGO_NET_OFFLINE", "SHAREX_ONNXRUNTIME_SKIP_DOWNLOAD"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os == "macos" {
        link_clang_rt_osx();
    }
    // (package, file in the package) for each library that goes next to the executables.
    let libraries: Vec<(&Package, String)> = match (os.as_str(), arch.as_str()) {
        ("windows", "x86_64" | "aarch64") => {
            let (rid, dml) = if arch == "x86_64" { ("win-x64", "x64-win") } else { ("win-arm64", "arm64-win") };
            vec![
                (&ONNXRUNTIME_DIRECTML, format!("runtimes/{rid}/native/onnxruntime.dll")),
                (&ONNXRUNTIME_DIRECTML, format!("runtimes/{rid}/native/onnxruntime_providers_shared.dll")),
                (&DIRECTML, format!("bin/{dml}/DirectML.dll")),
            ]
        }
        ("linux", "x86_64" | "aarch64") => {
            let rid = if arch == "x86_64" { "linux-x64" } else { "linux-arm64" };
            vec![
                (&ONNXRUNTIME, format!("runtimes/{rid}/native/libonnxruntime.so")),
                (&ONNXRUNTIME, format!("runtimes/{rid}/native/libonnxruntime_providers_shared.so")),
            ]
        }
        ("macos", "aarch64") => vec![(&ONNXRUNTIME, "runtimes/osx-arm64/native/libonnxruntime.dylib".to_owned())],
        _ => {
            println!("cargo:warning=Microsoft ships no ONNX Runtime for {arch} {os}: OCR and the Background remover will not run there.");
            return;
        }
    };

    let profile_dirs = profile_dirs();
    if profile_dirs.is_empty() {
        // The packaging scripts point at these warnings when ONNX Runtime is missing.
        println!("cargo:warning=no target folder found to put ONNX Runtime in");
        return;
    }
    // The library goes next to the executables and next to the test binaries in `deps`, as `ort`'s `copy-dylibs` put
    // `DirectML.dll`. Each package's licence and third-party notices go in `Licenses/`, which ships beside the
    // executables as the C# app's `Licenses` folder does, named after the package as there.
    let mut files: Vec<(&Package, String, Vec<PathBuf>)> = Vec::new();
    for (package, entry) in libraries {
        let name = entry.rsplit('/').next().unwrap().to_owned();
        let targets = profile_dirs
            .iter()
            .flat_map(|dir| [dir.join(&name), dir.join("deps").join(&name), dir.join("examples").join(&name)])
            .collect();
        if !files.iter().any(|(p, _, _)| p.id == package.id) {
            for (notice, suffix) in [(package.license, "license"), ("ThirdPartyNotices.txt", "ThirdPartyNotices")] {
                let targets = profile_dirs
                    .iter()
                    .map(|dir| dir.join("Licenses").join(format!("{}_{suffix}.txt", package.id)))
                    .collect();
                files.push((package, notice.to_owned(), targets));
            }
        }
        files.push((package, entry, targets));
    }

    let offline = std::env::var_os("CARGO_NET_OFFLINE").is_some_and(|v| v == "true")
        || std::env::var_os("SHAREX_ONNXRUNTIME_SKIP_DOWNLOAD").is_some_and(|v| !v.is_empty());
    let cache = cache_dir();
    // Each package is checked once per build, and one that could not be had is not tried again for its next file.
    let mut packages: Vec<(&str, Result<zip::ZipArchive<fs::File>, String>)> = Vec::new();
    for (package, entry, targets) in &files {
        let name = entry.rsplit('/').next().unwrap();
        // While one is missing the script runs again on every build, so it fills them in once the download works.
        for target in targets {
            println!("cargo:rerun-if-changed={}", target.display());
        }
        if !packages.iter().any(|(id, _)| *id == package.id) {
            packages.push((package.id, checked_package(&cache, package, offline)));
        }
        let archive = &mut packages.iter_mut().find(|(id, _)| *id == package.id).unwrap().1;
        let bytes = match archive.as_mut().map_err(|e| e.clone()).and_then(|archive| read_entry(archive, entry)) {
            Ok(bytes) => bytes,
            Err(e) => {
                println!("cargo:warning={name} of {} could not be put next to the executables; without ONNX Runtime OCR and the Background remover will not run: {e}", package.id);
                continue;
            }
        };
        for target in targets {
            if let Err(e) = write_if_changed(&bytes, target) {
                println!("cargo:warning={name} could not be copied: {e}");
            }
        }
    }
}

/// One cache for every checkout, as `ort-sys` kept its downloads, so another checkout doesn't download the packages again
/// (214 MB for Windows, 125 MB for Linux and macOS).
fn cache_dir() -> PathBuf {
    // The build script runs on the host, so these are the host's conventions.
    let home = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = home("SHAREX_ONNXRUNTIME_CACHE")
        .or_else(|| if cfg!(windows) { home("LOCALAPPDATA") } else { None })
        .or_else(|| home("XDG_CACHE_HOME"))
        .or_else(|| {
            let home = home("HOME")?;
            Some(if cfg!(target_os = "macos") { home.join("Library/Caches") } else { home.join(".cache") })
        })
        // No per-user folder: this build's own folder, never the shared temp folder, where another user could put a library.
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("OUT_DIR").unwrap()));
    println!("cargo:rerun-if-env-changed=SHAREX_ONNXRUNTIME_CACHE");
    base.join("sharex-build").join("onnxruntime")
}

/// The package in the cache, checked against its SHA-256 hash on every build (downloaded first when it is missing or
/// not the pinned one). The entries are read through the handle that was hashed, so what goes next to the executables
/// is always the pinned package's, whatever else is in the cache folder.
fn checked_package(cache: &Path, package: &Package, offline: bool) -> Result<zip::ZipArchive<fs::File>, String> {
    let folder = cache.join(format!("{}.{}", package.id.to_lowercase(), package.version));
    let nupkg = folder.join(format!("{}.{}.nupkg", package.id.to_lowercase(), package.version));
    let open_checked = || {
        let mut file = fs::File::open(&nupkg).ok()?;
        sha256(&mut file).is_ok_and(|hash| hash == package.sha256).then_some(file)
    };
    let file = match open_checked() {
        Some(file) => file,
        None if offline => {
            let (id, version, folder) = (package.id, package.version, folder.display());
            return Err(format!("{id} {version} is not in {folder} (or does not match its SHA-256) and downloads are off"));
        }
        None => {
            download(package, &nupkg)?;
            open_checked().ok_or_else(|| format!("{} does not have SHA-256 {}", nupkg.display(), package.sha256))?
        }
    };
    zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", nupkg.display()))
}

fn read_entry(archive: &mut zip::ZipArchive<fs::File>, entry: &str) -> Result<Vec<u8>, String> {
    let mut source = archive.by_name(entry).map_err(|e| format!("{entry}: {e}"))?;
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes).map_err(|e| format!("{entry}: {e}"))?;
    Ok(bytes)
}

fn download(package: &Package, to: &Path) -> Result<(), String> {
    let url = format!("https://www.nuget.org/api/v2/package/{}/{}", package.id, package.version);
    println!("cargo:warning=Downloading {} {} (once, into {})", package.id, package.version, to.parent().unwrap().display());
    // A stalled download ends in the warning instead of hanging the build.
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(120))
        .try_proxy_from_env(true)
        .build();
    let response = agent.get(&url).call().map_err(|e| format!("{url}: {e}"))?;
    let mut bytes = Vec::new();
    response.into_reader().take(1 << 30).read_to_end(&mut bytes).map_err(|e| format!("{url}: {e}"))?;
    let hash = hex(&Sha256::digest(&bytes));
    if hash != package.sha256 {
        return Err(format!("{url} has SHA-256 {hash}, expected {}", package.sha256));
    }
    match write_atomically(to, &bytes) {
        // Another build may have put the checked package there first and be reading it.
        Err(_) if fs::File::open(to).and_then(sha256).is_ok_and(|hash| hash == package.sha256) => Ok(()),
        result => result,
    }
}

/// Written beside the target and renamed, so a build never sees half a file and a running process keeps the library
/// it has open (Linux and macOS; on Windows the rename fails while it is loaded).
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_atomically(path, |temp| fs::File::create(temp).and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all())))
}

fn replace_atomically(path: &Path, write: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), String> {
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let temp = folder.join(format!(".{}.{}.tmp", path.file_name().unwrap().to_string_lossy(), std::process::id()));
    write(&temp).and_then(|()| fs::rename(&temp, path)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        format!("{}: {e}", path.display())
    })
}

fn sha256(mut file: impl Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// A file already there is kept only when it has exactly the package's bytes, so one changed after an earlier build is
// put back. A running ShareX or test binary holds the library open on Windows; the write then fails with a warning and
// the old one stays.
fn write_if_changed(bytes: &[u8], to: &Path) -> Result<(), String> {
    if fs::metadata(to).is_ok_and(|m| m.len() == bytes.len() as u64) && fs::read(to).is_ok_and(|current| current == bytes) {
        return Ok(());
    }
    write_atomically(to, bytes)
}

fn link_clang_rt_osx() {
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    if let Some(dir) = find_clang_rt_osx_dir() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    } else {
        println!("cargo:warning=could not locate libclang_rt.osx.a via xcrun/clang");
    }
}

fn find_clang_rt_osx_dir() -> Option<PathBuf> {
    let candidates: [(&str, &[&str]); 4] = [
        ("xcrun", &["clang", "--print-resource-dir"]),
        ("clang", &["--print-resource-dir"]),
        ("xcrun", &["clang", "--print-file-name=libclang_rt.osx.a"]),
        ("clang", &["--print-file-name=libclang_rt.osx.a"]),
    ];

    for (index, (program, args)) in candidates.iter().enumerate() {
        let Ok(output) = Command::new(program).args(*args).output() else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if stdout.is_empty() {
            continue;
        }
        if index < 2 {
            let dir = Path::new(&stdout).join("lib").join("darwin");
            if dir.join("libclang_rt.osx.a").is_file() {
                return Some(dir);
            }
        } else {
            let path = Path::new(&stdout);
            if path.is_file()
                && let Some(parent) = path.parent()
            {
                return Some(parent.to_path_buf());
            }
        }
    }

    None
}
