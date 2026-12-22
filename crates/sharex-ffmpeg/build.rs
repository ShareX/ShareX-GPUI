//! Puts FFmpeg's shared libraries next to the executables, where `src/load.rs` loads them the first time they are used.
//! They are from the GPL shared build of the FFmpeg release whose `ffmpeg` executable the packages ship
//! (`.github/workflows/release.yml`, `packaging/linux/install-linux.sh`): move them together, and generate the bindings
//! again for a new major version (`README.md`).
//!
//! The archive is downloaded once into the user's cache folder and checked against its SHA-256 hash every time the script
//! runs. When the download is not possible (offline, `CARGO_NET_OFFLINE`, `SHAREX_FFMPEG_SKIP_DOWNLOAD`), the build still
//! succeeds with a warning; the Video editor then says that the libraries are missing.

include!("../profile_dirs.rs");
include!("../pinned_download.rs");

const RELEASE: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45";
const BUILD: &str = "ffmpeg-n9.1-7-gb19b76de55";

/// Each library's name and major version, in the order they depend on each other.
const LIBRARIES: [(&str, u32); 6] = [("avutil", 61), ("swresample", 7), ("swscale", 10), ("avcodec", 63), ("avformat", 63), ("avfilter", 12)];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../pinned_download.rs");
    println!("cargo:rerun-if-changed=../profile_dirs.rs");
    for var in ["CARGO_NET_OFFLINE", "SHAREX_FFMPEG_SKIP_DOWNLOAD"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let (target, extension, sha256) = match (os.as_str(), arch.as_str()) {
        ("windows", "x86_64") => ("win64", "zip", "65b78c3dd8e2885e1ac98f8ff39ae04fde4d88e9373fe30f24b87a4644ff3df4"),
        ("windows", "aarch64") => ("winarm64", "zip", "5345e39b2db418beea68b6a89786510136075ab01c2ac4907d2fca0a5279197a"),
        ("linux", "x86_64") => ("linux64", "tar.xz", "85073619134aceab23f39b27e60fc7fed27a59e15b40ad12555b172bf4b595a5"),
        ("linux", "aarch64") => ("linuxarm64", "tar.xz", "f7eafbd3f87f37ebf07e4185c1e69132476eb9f9640d36873f999307ad0be32a"),
        // No pinned build: libraries the user installed are used when they are this FFmpeg version (`src/load.rs`).
        _ => return,
    };
    let profile_dirs = profile_dirs();
    if profile_dirs.is_empty() {
        println!("cargo:warning=no target folder found to put the FFmpeg libraries in");
        return;
    }
    let windows = os == "windows";
    let file_name = |(name, major): (&str, u32)| if windows { format!("{name}-{major}.dll") } else { format!("lib{name}.so.{major}") };
    // While one is missing the script runs again on every build, so it fills them in once the download works.
    for dir in &profile_dirs {
        for library in LIBRARIES {
            println!("cargo:rerun-if-changed={}", dir.join(file_name(library)).display());
        }
    }
    let offline = std::env::var_os("CARGO_NET_OFFLINE").is_some_and(|v| v == "true")
        || std::env::var_os("SHAREX_FFMPEG_SKIP_DOWNLOAD").is_some_and(|v| !v.is_empty());
    let folder = format!("{BUILD}-{target}-gpl-shared-9.1");
    let archive_name = format!("{folder}.{extension}");
    let archive = cache_dir("ffmpeg", "SHAREX_FFMPEG_CACHE").join(&archive_name);
    let result = checked_download("the FFmpeg libraries", &format!("{RELEASE}/{archive_name}"), sha256, &archive, offline)
        .and_then(|file| if windows { read_zip(file, &folder, &file_name) } else { read_tar(&archive, &folder, &file_name) });
    let files = match result {
        Ok(files) => files,
        Err(e) => {
            println!("cargo:warning=the FFmpeg libraries could not be put next to the executables; the Video editor will not run without them: {e}");
            return;
        }
    };
    for (name, bytes) in &files {
        for dir in &profile_dirs {
            if name == LICENSE {
                report(write_if_changed(bytes, &dir.join("Licenses").join(name)), name);
                continue;
            }
            let library = dir.join(name);
            report(write_if_changed(bytes, &library), name);
            // The test binaries and examples run from folders of their own. The libraries are 190 MB, so those get links.
            for sub in ["deps", "examples"] {
                let sub = dir.join(sub);
                if sub.is_dir() {
                    report(link_or_copy(&library, bytes, &sub.join(name)), name);
                }
            }
        }
    }
}

const LICENSE: &str = "FFmpeg_license.txt";

fn report(result: Result<(), String>, name: &str) {
    if let Err(e) = result {
        println!("cargo:warning={name} could not be copied: {e}");
    }
}

fn link_or_copy(from: &Path, bytes: &[u8], to: &Path) -> Result<(), String> {
    if fs::metadata(to).is_ok_and(|m| m.len() == bytes.len() as u64) && fs::read(to).is_ok_and(|current| current == bytes) {
        return Ok(());
    }
    let _ = fs::remove_file(to);
    fs::hard_link(from, to).or_else(|_| fs::copy(from, to).map(|_| ())).map_err(|e| format!("{}: {e}", to.display()))
}

type Files = Vec<(String, Vec<u8>)>;

fn read_zip(file: fs::File, folder: &str, file_name: &dyn Fn((&str, u32)) -> String) -> Result<Files, String> {
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut read = |entry: String| {
        let mut bytes = Vec::new();
        archive.by_name(&entry).map_err(|e| format!("{entry}: {e}"))?.read_to_end(&mut bytes).map_err(|e| format!("{entry}: {e}"))?;
        Ok::<_, String>(bytes)
    };
    let mut files = vec![(LICENSE.to_owned(), read(format!("{folder}/LICENSE.txt"))?)];
    for library in LIBRARIES {
        let name = file_name(library);
        let bytes = read(format!("{folder}/bin/{name}"))?;
        files.push((name, bytes));
    }
    Ok(files)
}

/// The Linux archives are read with the system's `tar`, as the packaging script reads them.
fn read_tar(archive: &Path, folder: &str, file_name: &dyn Fn((&str, u32)) -> String) -> Result<Files, String> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("ffmpeg");
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let status = std::process::Command::new("tar")
        .arg("-xJf")
        .arg(archive)
        .arg("-C")
        .arg(&out)
        .args([format!("{folder}/lib"), format!("{folder}/LICENSE.txt")])
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    if !status.success() {
        return Err(format!("tar could not unpack {}", archive.display()));
    }
    let read = |path: PathBuf| fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
    let root = out.join(folder);
    let mut files = vec![(LICENSE.to_owned(), read(root.join("LICENSE.txt"))?)];
    for library in LIBRARIES {
        // `lib<name>.so.<major>` is a link to the library; reading follows it.
        let name = file_name(library);
        let bytes = read(root.join("lib").join(&name))?;
        files.push((name, bytes));
    }
    let _ = fs::remove_dir_all(&out);
    Ok(files)
}
