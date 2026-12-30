// Included by the build scripts that put pinned third-party libraries next to the executables. They need `sha2` and
// `ureq` as build dependencies.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// One cache for every checkout, so another checkout doesn't download the archives again: `<user cache>/sharex-build/<name>`,
/// or under the folder the environment variable `override_var` names.
fn cache_dir(name: &str, override_var: &str) -> PathBuf {
    // The build script runs on the host, so these are the host's conventions.
    let home = |var: &str| std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = home(override_var)
        .or_else(|| if cfg!(windows) { home("LOCALAPPDATA") } else { None })
        .or_else(|| home("XDG_CACHE_HOME"))
        .or_else(|| {
            let home = home("HOME")?;
            Some(if cfg!(target_os = "macos") { home.join("Library/Caches") } else { home.join(".cache") })
        })
        // No per-user folder: this build's own folder, never the shared temp folder, where another user could put a library.
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("OUT_DIR").unwrap()));
    println!("cargo:rerun-if-env-changed={override_var}");
    base.join("sharex-build").join(name)
}

/// The file at `path`, checked against its SHA-256 hash on every build (downloaded from `url` first when it is missing or
/// not the pinned one). Its contents are read through the handle that was hashed, so what goes next to the executables is
/// always the pinned file's, whatever else is in the cache folder. `what` names it in messages.
fn checked_download(what: &str, url: &str, sha256_hex: &str, path: &Path, offline: bool) -> Result<fs::File, String> {
    let open_checked = || {
        let mut file = fs::File::open(path).ok()?;
        let good = sha256(&mut file).is_ok_and(|hash| hash == sha256_hex);
        (good && std::io::Seek::rewind(&mut file).is_ok()).then_some(file)
    };
    match open_checked() {
        Some(file) => Ok(file),
        None if offline => Err(format!(
            "{what} is not in {} (or does not match its SHA-256) and downloads are off",
            path.parent().unwrap().display()
        )),
        None => {
            download(what, url, sha256_hex, path)?;
            open_checked().ok_or_else(|| format!("{} does not have SHA-256 {sha256_hex}", path.display()))
        }
    }
}

fn download(what: &str, url: &str, sha256_hex: &str, to: &Path) -> Result<(), String> {
    println!("cargo:warning=Downloading {what} (once, into {})", to.parent().unwrap().display());
    // A stalled download ends in the warning instead of hanging the build.
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout_read(Duration::from_secs(120))
        .try_proxy_from_env(true)
        .build();
    let mut request = agent.get(url);
    // GitHub's package server, where Homebrew's packages are, wants a token also for what everyone may have: this one is
    // for anyone, the one Homebrew sends.
    if url.starts_with("https://ghcr.io/") {
        request = request.set("Authorization", "Bearer QQ==");
    }
    let response = request.call().map_err(|e| format!("{url}: {e}"))?;
    let mut bytes = Vec::new();
    response.into_reader().take(1 << 30).read_to_end(&mut bytes).map_err(|e| format!("{url}: {e}"))?;
    let hash = hex(&Sha256::digest(&bytes));
    if hash != sha256_hex {
        return Err(format!("{url} has SHA-256 {hash}, expected {sha256_hex}"));
    }
    match write_atomically(to, &bytes) {
        // Another build may have put the checked file there first and be reading it.
        Err(_) if fs::File::open(to).and_then(sha256).is_ok_and(|hash| hash == sha256_hex) => Ok(()),
        result => result,
    }
}

/// Written beside the target and renamed, so a build never sees half a file and a running process keeps the library
/// it has open (Linux and macOS; on Windows the rename fails while it is loaded).
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().unwrap();
    fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let temp = folder.join(format!(".{}.{}.tmp", path.file_name().unwrap().to_string_lossy(), std::process::id()));
    let write = fs::File::create(&temp).and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()));
    write.and_then(|()| fs::rename(&temp, path)).map_err(|e| {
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

// A file already there is kept only when it has exactly these bytes, so one changed after an earlier build is put back.
// A running ShareX or test binary holds the library open on Windows; the write then fails with a warning and the old one
// stays.
fn write_if_changed(bytes: &[u8], to: &Path) -> Result<(), String> {
    if fs::metadata(to).is_ok_and(|m| m.len() == bytes.len() as u64) && fs::read(to).is_ok_and(|current| current == bytes) {
        return Ok(());
    }
    write_atomically(to, bytes)
}
