//! Wallpapers in a format the editor cannot decode (JPEG XL on Linux, HEIC on macOS), converted to PNG once and kept.

#![cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The file name after the last `/`.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The extension with its dot (`Path.GetExtension`): from the file name's last dot, empty when there is none or the
/// name ends with it. `.jxl` alone counts as an extension.
pub(crate) fn dotnet_extension(path: &str) -> &str {
    let name = file_name(path);
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// The file name without its extension (`Path.GetFileNameWithoutExtension`).
pub(crate) fn dotnet_stem(path: &str) -> &str {
    let name = file_name(path);
    name.rfind('.').map_or(name, |i| &name[..i])
}

/// The converted PNG's file name for a source file (`GetWallpaperConversionCachePath`): its name without the
/// extension and a hash of its path, size and modification time, so a changed file is converted again.
/// `modified_ticks` is the time in 100 ns steps since 0001-01-01 UTC, as .NET counts it.
pub(crate) fn conversion_cache_file_name(source_path: &str, length: u64, modified_ticks: i64) -> String {
    let key = format!("{source_path}|{length}|{modified_ticks}");
    // FNV-1a: stable across builds, which is all a cache key needs (C# uses SHA-256; the names are not shared).
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    let stem = Some(dotnet_stem(source_path)).filter(|s| !s.trim().is_empty()).unwrap_or("wallpaper");
    format!("{stem}-{hash:016x}.png")
}

/// The temporary file the PNG is written to before it is moved into place (`GetTemporaryConvertedWallpaperPath`).
pub(crate) fn temporary_converted_path(output: &Path) -> PathBuf {
    let dir = output.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let stem = output.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "wallpaper".into());
    dir.join(format!("{stem}.tmp.png"))
}

/// Serialises conversions, so two lookups never write the same cache file at once (`WallpaperConversionLocks`).
static CONVERSION: Mutex<()> = Mutex::new(());

/// The wallpaper `source` converted to PNG in the folder `dir`, reused while the source is unchanged
/// (`TryConvertWallpaper`). `write` makes the PNG at its second path and leaves only a whole one at its third.
pub(crate) fn convert_in(dir: &Path, source: &Path, write: impl FnOnce(&Path, &Path, &Path) -> anyhow::Result<()>) -> Option<PathBuf> {
    let meta = std::fs::metadata(source).ok()?;
    let ticks = meta.modified().ok().map_or(0, dotnet_ticks);
    let mut folder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.recursive(true).create(dir).ok()?;
    let output = dir.join(conversion_cache_file_name(&source.to_string_lossy(), meta.len(), ticks));
    let _guard = CONVERSION.lock().unwrap_or_else(|e| e.into_inner());
    if output.is_file() {
        return Some(output);
    }
    let written = write(source, &temporary_converted_path(&output), &output);
    written.inspect_err(|e| log::warn!("the wallpaper {} can't be converted: {e:#}", source.display())).ok().map(|()| output)
}

/// A file time in .NET ticks (`DateTime.Ticks`): 100 ns steps since 0001-01-01 UTC.
pub(crate) fn dotnet_ticks(t: std::time::SystemTime) -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => UNIX_EPOCH_TICKS + (d.as_nanos() / 100) as i64,
        Err(e) => UNIX_EPOCH_TICKS - (e.duration().as_nanos() / 100) as i64,
    }
}
