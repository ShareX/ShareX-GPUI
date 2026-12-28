//! The desktop wallpaper on Linux (`LinuxDesktopWallpaperService`): the file and its layout, read from the desktop's
//! own settings. The desktop named by `XDG_CURRENT_DESKTOP` (then `KDE_FULL_SESSION`, then `DESKTOP_SESSION`) is asked
//! first, then every other provider in a fixed order, and the first that gives a file that exists wins:
//!
//! | Provider | Where it reads |
//! |---|---|
//! | GNOME, Cinnamon (Budgie and others on the GNOME schema) | `gsettings get <schema> picture-uri` (`picture-uri-dark` when `color-scheme` is `prefer-dark`), `picture-options` |
//! | MATE | `gsettings get org.mate.background picture-filename`, `picture-options` |
//! | Xfce | `xfconf-query -c xfce4-desktop`: the `last-image` / `image-path` properties, workspace 0 first, and `image-style` |
//! | KDE Plasma | `~/.config/plasma-org.kde.plasma.desktop-appletsrc`, the `[...][Wallpaper][org.kde.image][General]` groups; an `Image` that is a folder (Plasma's own wallpapers, which ShareX doesn't read) has a file per screen size in `contents/images` |
//! | LXQt, LXDE | pcmanfm-qt's and pcmanfm's profile configs under the user's and the system's (`/etc/xdg`) config folders |
//!
//! In a Flatpak sandbox a path that is not visible is looked for again under `/run/host` and `/var/run/host`. A JPEG XL
//! wallpaper, which the editor cannot decode, is converted to PNG once with FFmpeg's libraries and kept in the user's
//! cache folder.
//!
//! The parsers take text and are tested on every system, and so is the conversion; only the commands and files they read
//! need Linux.

// Everything but the tests' fixtures is reached from `lookup` and `supported`, which only Linux builds call.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::{DesktopWallpaper, WallpaperLayout};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const SANDBOX_HOST_ROOT_PREFIXES: [&str; 2] = ["/run/host", "/var/run/host"];
const COMMON_EXECUTABLE_DIRECTORIES: [&str; 3] = ["/usr/bin", "/bin", "/usr/local/bin"];
/// How long a settings command may take (`WaitForExit(2000)`).
const COMMAND_TIMEOUT: Duration = Duration::from_millis(2000);

/// Where the wallpaper setting is read from (`Provider`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Provider {
    Gnome,
    Cinnamon,
    Mate,
    Xfce,
    Kde,
    Lxqt,
    Lxde,
}

/// The order the providers are tried in when the desktop does not name one.
const FALLBACK_ORDER: [Provider; 7] = [Provider::Gnome, Provider::Cinnamon, Provider::Mate, Provider::Xfce, Provider::Kde, Provider::Lxqt, Provider::Lxde];

/// The running desktop (`DetectDesktopEnvironment`), from `XDG_CURRENT_DESKTOP`, `KDE_FULL_SESSION` and
/// `DESKTOP_SESSION`: `GNOME`, `CINNAMON`, `MATE`, `XFCE`, `KDE`, `LXQT` or `LXDE`.
pub(crate) fn detect_desktop(current_desktop: Option<&str>, kde_full_session: Option<&str>, desktop_session: Option<&str>) -> Option<&'static str> {
    const TOKENS: [&str; 7] = ["GNOME", "CINNAMON", "MATE", "XFCE", "KDE", "LXQT", "LXDE"];
    let first_token = |value: Option<&str>| {
        let value = value.filter(|v| !v.trim().is_empty())?.to_ascii_uppercase();
        TOKENS.into_iter().find(|t| value.contains(t))
    };
    if let Some(d) = first_token(current_desktop) {
        return Some(d);
    }
    if kde_full_session.is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return Some("KDE");
    }
    first_token(desktop_session)
}

/// The providers to try, the running desktop's first (`GetPreferredProviders`). Cinnamon also tries the GNOME schema
/// right after its own.
pub(crate) fn preferred_providers(desktop: Option<&str>) -> Vec<Provider> {
    let mut providers = match desktop {
        Some("GNOME") => vec![Provider::Gnome],
        Some("CINNAMON") => vec![Provider::Cinnamon, Provider::Gnome],
        Some("MATE") => vec![Provider::Mate],
        Some("XFCE") => vec![Provider::Xfce],
        Some("KDE") => vec![Provider::Kde],
        Some("LXQT") => vec![Provider::Lxqt],
        Some("LXDE") => vec![Provider::Lxde],
        _ => Vec::new(),
    };
    for p in FALLBACK_ORDER {
        if !providers.contains(&p) {
            providers.push(p);
        }
    }
    providers
}

/// What `gsettings get` printed, without its quotes, or `None` when it is empty or `nothing` (`TryReadGSettingsValue`).
pub(crate) fn gsettings_value(output: &str) -> Option<String> {
    let value = output.trim().trim_matches(['\'', '"']);
    (!value.trim().is_empty() && !value.eq_ignore_ascii_case("nothing")).then(|| value.to_string())
}

/// GNOME's, Cinnamon's and MATE's `picture-options` (`MapGSettingsPictureOptions`).
pub(crate) fn gsettings_layout(option: &str) -> WallpaperLayout {
    match option.trim().trim_matches(['\'', '"']).to_lowercase().as_str() {
        "wallpaper" => WallpaperLayout::Tile,
        "centered" => WallpaperLayout::Center,
        "scaled" => WallpaperLayout::Fit,
        "stretched" => WallpaperLayout::Stretch,
        "spanned" => WallpaperLayout::Span,
        _ => WallpaperLayout::Fill,
    }
}

/// Xfce's `image-style` (`MapXfceStyle`).
pub(crate) fn xfce_layout(style: &str) -> WallpaperLayout {
    match style.trim().parse::<i32>() {
        Ok(1) => WallpaperLayout::Center,
        Ok(2) => WallpaperLayout::Tile,
        Ok(3) => WallpaperLayout::Stretch,
        Ok(4) => WallpaperLayout::Fit,
        Ok(6) => WallpaperLayout::Span,
        _ => WallpaperLayout::Fill,
    }
}

/// KDE's `FillMode`, a number or a name (`MapKdeFillMode`).
pub(crate) fn kde_layout(fill_mode: Option<&str>) -> WallpaperLayout {
    let Some(value) = fill_mode.map(str::trim) else { return WallpaperLayout::Fill };
    if let Ok(n) = value.parse::<i32>() {
        return match n {
            0 => WallpaperLayout::Stretch,
            1 => WallpaperLayout::Fit,
            3..=5 => WallpaperLayout::Tile,
            6 => WallpaperLayout::Center,
            _ => WallpaperLayout::Fill,
        };
    }
    match value.to_lowercase().as_str() {
        "stretch" => WallpaperLayout::Stretch,
        "preserveaspectfit" => WallpaperLayout::Fit,
        "tile" => WallpaperLayout::Tile,
        "pad" => WallpaperLayout::Center,
        _ => WallpaperLayout::Fill,
    }
}

/// pcmanfm's and pcmanfm-qt's `wallpaper_mode` (`MapPcmanfmWallpaperMode`).
pub(crate) fn pcmanfm_layout(mode: Option<&str>) -> WallpaperLayout {
    match mode.unwrap_or("").trim().trim_matches(['\'', '"']).to_lowercase().as_str() {
        "center" | "centered" => WallpaperLayout::Center,
        "tile" | "tiled" => WallpaperLayout::Tile,
        "stretch" | "stretched" => WallpaperLayout::Stretch,
        "fit" | "scaled" => WallpaperLayout::Fit,
        _ => WallpaperLayout::Fill,
    }
}

/// A wallpaper setting as a path (`ParseWallpaperPath`): without quotes, `None` when empty or `none`, and a `file://`
/// URI as its local path.
pub(crate) fn parse_wallpaper_path(raw: &str) -> Option<String> {
    let value = raw.trim().trim_matches(['\'', '"']);
    if value.trim().is_empty() || value.eq_ignore_ascii_case("none") {
        return None;
    }
    match value.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("file://")) {
        Some(_) => Some(file_uri_local_path(&value[7..])),
        None => Some(value.to_string()),
    }
}

/// The local path of what follows `file://` (`Uri.LocalPath`): the host is dropped when it is empty or `localhost`,
/// kept as `//host` otherwise, the query and fragment are cut and `%XX` escapes are decoded.
fn file_uri_local_path(rest: &str) -> String {
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let decoded = percent_decode(path);
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        decoded
    } else {
        format!("//{host}{decoded}")
    }
}

/// `%XX` escapes as their bytes, read as UTF-8; a `%` not followed by two hex digits stays as it is.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether `path` already points into the sandbox's view of the host (`IsSandboxHostMirrorPath`).
pub(crate) fn is_sandbox_host_mirror_path(path: &str) -> bool {
    SANDBOX_HOST_ROOT_PREFIXES.iter().any(|prefix| path == *prefix || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/')))
}

/// The paths to look for a wallpaper at (`GetAccessiblePathCandidates`): the path itself, then, for an absolute path
/// outside them, the same path under the sandbox's host mirrors.
pub(crate) fn accessible_path_candidates(path: &str) -> Vec<String> {
    let mut out = vec![path.to_string()];
    if path.trim().is_empty() || !path.starts_with('/') || is_sandbox_host_mirror_path(path) {
        return out;
    }
    let relative = path.trim_start_matches('/');
    out.extend(SANDBOX_HOST_ROOT_PREFIXES.iter().map(|prefix| format!("{prefix}/{relative}")));
    out
}

/// Whether the editor cannot decode `path` and it has to be converted first (`RequiresWallpaperConversion`): JPEG XL.
pub(crate) fn requires_conversion(path: &str) -> bool {
    dotnet_extension(path).eq_ignore_ascii_case(".jxl")
}

/// The file name after the last `/`.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The extension with its dot (`Path.GetExtension`): from the file name's last dot, empty when there is none or the
/// name ends with it. `.jxl` alone counts as an extension.
fn dotnet_extension(path: &str) -> &str {
    let name = file_name(path);
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => &name[i..],
        _ => "",
    }
}

/// The file name without its extension (`Path.GetFileNameWithoutExtension`).
fn dotnet_stem(path: &str) -> &str {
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

/// The Xfce properties that may hold the wallpaper, in the order they are tried (`TryGetXfceWallpaper`): every
/// `.../last-image` and `.../image-path` that `xfconf-query -l` listed, workspace 0 first, then by name.
pub(crate) fn xfce_candidate_properties(list: &str) -> Vec<String> {
    let mut props: Vec<String> = list.split('\n').map(str::trim).filter(|l| !l.is_empty() && (l.ends_with("/last-image") || l.ends_with("/image-path"))).map(String::from).collect();
    props.sort_by(|a, b| {
        let rank = |s: &str| if s.to_lowercase().contains("workspace0") { 0 } else { 1 };
        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });
    props
}

/// The `image-style` property next to an Xfce image property.
pub(crate) fn xfce_style_property(property: &str) -> String {
    let base = property.strip_suffix("/last-image").or_else(|| property.strip_suffix("/image-path")).unwrap_or(property);
    format!("{base}/image-style")
}

/// The wallpaper in KDE Plasma's `plasma-org.kde.plasma.desktop-appletsrc` (`TryGetKdeWallpaper`): the `Image` of the
/// `...[Wallpaper][org.kde.image][General]` groups that `resolve` finds a file for, the last one in the first group
/// that has one, and the `FillMode` last seen in any of those groups up to there.
pub(crate) fn kde_wallpaper(config: &str, mut resolve: impl FnMut(&str) -> Option<String>) -> Option<(String, WallpaperLayout)> {
    let mut path: Option<String> = None;
    let mut fill_mode: Option<String> = None;
    let mut in_wallpaper = false;
    for raw in config.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if path.is_some() {
                break;
            }
            in_wallpaper = line.contains("Wallpaper][org.kde.image][General]");
            continue;
        }
        if !in_wallpaper {
            continue;
        }
        let Some(sep) = line.find('=').filter(|&i| i > 0) else { continue };
        let (key, value) = (line[..sep].trim(), line[sep + 1..].trim());
        if key == "Image" {
            if let Some(p) = parse_wallpaper_path(value).and_then(|p| resolve(&p)) {
                path = Some(p);
            }
        } else if key == "FillMode" {
            fill_mode = Some(value.to_string());
        }
    }
    path.map(|p| (p, kde_layout(fill_mode.as_deref())))
}

/// The raw `wallpaper` and `wallpaper_mode` (or `WallpaperMode`) values in a pcmanfm or pcmanfm-qt config, the last
/// of each anywhere in the file (`TryReadPcmanfmWallpaper`).
pub(crate) fn pcmanfm_values(config: &str) -> (Option<String>, Option<String>) {
    let (mut path, mut mode) = (None, None);
    for raw in config.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
            continue;
        }
        let Some(sep) = line.find('=').filter(|&i| i > 0) else { continue };
        let (key, value) = (line[..sep].trim(), line[sep + 1..].trim());
        if key.eq_ignore_ascii_case("wallpaper") {
            path = Some(value.to_string());
        } else if key.eq_ignore_ascii_case("wallpaper_mode") || key.eq_ignore_ascii_case("wallpapermode") {
            mode = Some(value.to_string());
        }
    }
    (path, mode)
}

/// The first line `command -v` printed, trimmed.
pub(crate) fn first_line(output: &str) -> Option<String> {
    output.split('\n').map(str::trim).find(|l| !l.is_empty()).map(String::from)
}

/// Whether `gsettings list-schemas` listed `schema`.
pub(crate) fn schema_listed(list: &str, schema: &str) -> bool {
    list.split('\n').map(str::trim).any(|l| l == schema)
}

/// The pcmanfm config folders (`EnumeratePcmanfmRoots`): the user's, then the system's and the host's in a sandbox.
fn pcmanfm_roots(app: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(config) = user_config_dir() {
        roots.push(config.join(app));
    }
    roots.extend(["/etc/xdg", "/run/host/etc/xdg", "/var/run/host/etc/xdg"].iter().map(|r| Path::new(r).join(app)));
    roots
}

/// .NET's `SpecialFolder.ApplicationData` on Linux: `XDG_CONFIG_HOME`, or `~/.config`.
fn user_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| home_dir().map(|h| h.join(".config")))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// `~/.config/plasma-org.kde.plasma.desktop-appletsrc` (`GetKdeWallpaperConfigPath`).
fn kde_config_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".config").join("plasma-org.kde.plasma.desktop-appletsrc"))
}

/// The config files to read the wallpaper from (`EnumeratePcmanfmConfigFiles`): under each root that exists, the
/// preferred profiles first, then every profile folder by name.
fn pcmanfm_config_files(app: &str, profiles: &[&str], names: &[&str]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let push = |file: PathBuf, out: &mut Vec<PathBuf>| {
        if file.is_file() && !out.contains(&file) {
            out.push(file);
        }
    };
    for root in pcmanfm_roots(app) {
        if !root.is_dir() {
            continue;
        }
        for profile in profiles {
            for name in names {
                push(root.join(profile).join(name), &mut out);
            }
        }
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort_by(|a, b| a.as_os_str().as_encoded_bytes().cmp(b.as_os_str().as_encoded_bytes()));
        for dir in dirs {
            for name in names {
                push(dir.join(name), &mut out);
            }
        }
    }
    out
}

/// What one lookup has found out about the system, so each command runs once per lookup.
#[derive(Default)]
struct Probe {
    commands: Vec<(String, Option<String>)>,
    schemas: Option<Option<String>>,
}

impl Probe {
    /// The command's path (`TryResolveCommandPath`): what `sh -lc 'command -v <name>'` prints, else the first `PATH`
    /// folder that has it, else `/usr/bin`, `/bin` or `/usr/local/bin`.
    fn resolve_command(&mut self, command: &str) -> Option<String> {
        if let Some((_, path)) = self.commands.iter().find(|(c, _)| c == command) {
            return path.clone();
        }
        let path = resolve_command(command);
        self.commands.push((command.to_string(), path.clone()));
        path
    }

    /// Whether gsettings has `schema` (`GSettingsSchemaExists`).
    fn schema_exists(&mut self, schema: &str) -> bool {
        let list = self.schemas.get_or_insert_with(|| read_command("gsettings", &["list-schemas"]));
        list.as_deref().is_some_and(|l| schema_listed(l, schema))
    }

    /// Whether `provider` can be asked on this system (`IsAvailable`).
    fn available(&mut self, provider: Provider) -> bool {
        match provider {
            Provider::Gnome => self.resolve_command("gsettings").is_some() && self.schema_exists("org.gnome.desktop.background"),
            Provider::Cinnamon => self.resolve_command("gsettings").is_some() && self.schema_exists("org.cinnamon.desktop.background"),
            Provider::Mate => self.resolve_command("gsettings").is_some() && self.schema_exists("org.mate.background"),
            Provider::Xfce => self.resolve_command("xfconf-query").is_some(),
            Provider::Kde => kde_config_path().is_some_and(|p| p.is_file()),
            Provider::Lxqt => pcmanfm_roots("pcmanfm-qt").iter().any(|r| r.is_dir()),
            Provider::Lxde => pcmanfm_roots("pcmanfm").iter().any(|r| r.is_dir()),
        }
    }

    fn wallpaper(provider: Provider) -> Option<DesktopWallpaper> {
        let (path, layout) = match provider {
            Provider::Gnome => gsettings_wallpaper("org.gnome.desktop.background")?,
            Provider::Cinnamon => gsettings_wallpaper("org.cinnamon.desktop.background")?,
            Provider::Mate => {
                let path = resolve_accessible_path(&parse_wallpaper_path(&gsettings_get("org.mate.background", "picture-filename")?)?)?;
                (path, gsettings_get("org.mate.background", "picture-options").map_or(WallpaperLayout::Fill, |o| gsettings_layout(&o)))
            }
            Provider::Xfce => xfce_wallpaper()?,
            Provider::Kde => {
                let config = std::fs::read(kde_config_path()?).ok()?;
                kde_wallpaper(&String::from_utf8_lossy(&config), |p| resolve_accessible_path(p).or_else(|| resolve_kde_package(p)))?
            }
            Provider::Lxqt => pcmanfm_wallpaper("pcmanfm-qt", &["lxqt", "default"], &["settings.conf"])?,
            Provider::Lxde => pcmanfm_wallpaper("pcmanfm", &["LXDE", "default", "lxde"], &["pcmanfm.conf", "desktop-items-0.conf"])?,
        };
        Some(DesktopWallpaper { path: PathBuf::from(path), layout })
    }
}

/// [`preferred_providers`] of the desktop running now.
fn session_providers() -> Vec<Provider> {
    let env = |k: &str| std::env::var(k).ok();
    preferred_providers(detect_desktop(env("XDG_CURRENT_DESKTOP").as_deref(), env("KDE_FULL_SESSION").as_deref(), env("DESKTOP_SESSION").as_deref()))
}

/// The desktop wallpaper, from the first provider that has one (`TryGetDesktopWallpaper`).
pub(crate) fn lookup() -> Option<DesktopWallpaper> {
    let mut probe = Probe::default();
    for provider in session_providers() {
        if !probe.available(provider) {
            continue;
        }
        if let Some(w) = Probe::wallpaper(provider) {
            log::debug!("desktop wallpaper from {provider:?}: {} ({:?})", w.path.display(), w.layout);
            return Some(w);
        }
    }
    None
}

/// Whether any provider can be asked here (`IsSupported`). Worked out once: the editor asks every time it lists the
/// background modes, and the answer needs several commands.
pub(crate) fn supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut probe = Probe::default();
        session_providers().into_iter().any(|p| probe.available(p))
    })
}

fn gsettings_get(schema: &str, key: &str) -> Option<String> {
    gsettings_value(&read_command("gsettings", &["get", schema, key])?)
}

/// GNOME's or Cinnamon's wallpaper (`TryGetGSettingsWallpaper`): the dark variant when the dark style is on and it is
/// set, else `picture-uri`.
fn gsettings_wallpaper(schema: &str) -> Option<(String, WallpaperLayout)> {
    let dark = gsettings_get("org.gnome.desktop.interface", "color-scheme").is_some_and(|c| c.eq_ignore_ascii_case("prefer-dark"));
    let picture = dark.then(|| gsettings_get(schema, "picture-uri-dark")).flatten().or_else(|| gsettings_get(schema, "picture-uri"))?;
    let path = resolve_accessible_path(&parse_wallpaper_path(&picture)?)?;
    Some((path, gsettings_get(schema, "picture-options").map_or(WallpaperLayout::Fill, |o| gsettings_layout(&o))))
}

fn xfce_wallpaper() -> Option<(String, WallpaperLayout)> {
    let list = read_command("xfconf-query", &["-c", "xfce4-desktop", "-l"])?;
    for property in xfce_candidate_properties(&list) {
        let Some(value) = read_command("xfconf-query", &["-c", "xfce4-desktop", "-p", &property]) else { continue };
        let Some(path) = parse_wallpaper_path(&value).and_then(|p| resolve_accessible_path(&p)) else { continue };
        let layout = read_command("xfconf-query", &["-c", "xfce4-desktop", "-p", &xfce_style_property(&property)]).map_or(WallpaperLayout::Fill, |s| xfce_layout(&s));
        return Some((path, layout));
    }
    None
}

fn pcmanfm_wallpaper(app: &str, profiles: &[&str], names: &[&str]) -> Option<(String, WallpaperLayout)> {
    for file in pcmanfm_config_files(app, profiles, names) {
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let (path, mode) = pcmanfm_values(&String::from_utf8_lossy(&bytes));
        if let Some(path) = path.as_deref().and_then(parse_wallpaper_path).and_then(|p| resolve_accessible_path(&p)) {
            return Some((path, pcmanfm_layout(mode.as_deref())));
        }
    }
    None
}

/// The first candidate path that exists, converted when the editor cannot read it (`ResolveAccessibleWallpaperPath`).
fn resolve_accessible_path(path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let found = accessible_path_candidates(path).into_iter().find(|c| Path::new(c).is_file())?;
    if requires_conversion(&found) {
        convert(Path::new(&found)).map(|p| p.to_string_lossy().into_owned())
    } else {
        Some(found)
    }
}

/// The largest image of the KDE wallpaper package (a folder) at `path`, in its light variant.
fn resolve_kde_package(path: &str) -> Option<String> {
    let images = accessible_path_candidates(path).into_iter().map(|c| Path::new(&c).join("contents/images")).find(|d| d.is_dir())?;
    let names: Vec<String> = std::fs::read_dir(&images).ok()?.flatten().filter(|e| e.path().is_file()).filter_map(|e| e.file_name().into_string().ok()).collect();
    let largest = largest_package_image(&names)?;
    resolve_accessible_path(images.join(largest).to_str()?)
}

/// The file of a KDE wallpaper package for the largest screen. They are named after its size (`5120x2880.png`); one
/// with another name is taken only when none is.
pub(crate) fn largest_package_image(names: &[String]) -> Option<&str> {
    let area = |name: &str| {
        let (width, height) = dotnet_stem(name).split_once('x')?;
        Some(u64::from(width.parse::<u32>().ok()?) * u64::from(height.parse::<u32>().ok()?))
    };
    names.iter().map(String::as_str).filter(|n| !n.starts_with('.')).max_by_key(|n| (area(n), std::cmp::Reverse(*n)))
}

/// Serialises conversions, so two lookups never write the same cache file at once (`WallpaperConversionLocks`).
static CONVERSION: Mutex<()> = Mutex::new(());

/// The folder of the converted wallpapers: in the user's own cache (`$XDG_CACHE_HOME`, else `~/.cache`), as everybody
/// shares the temporary folder, where another user could read them or put a picture of their own there first.
fn conversion_cache_folder(cache_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |path: Option<OsString>| path.map(PathBuf::from).filter(|p| p.is_absolute());
    let cache = absolute(cache_home).or_else(|| absolute(home).map(|h| h.join(".cache")))?;
    Some(cache.join("sharex").join("wallpapers"))
}

/// The wallpaper converted to PNG in the user's cache folder, reused while the source is unchanged
/// (`TryConvertWallpaper`).
fn convert(source: &Path) -> Option<PathBuf> {
    convert_in(&conversion_cache_folder(std::env::var_os("XDG_CACHE_HOME"), std::env::var_os("HOME"))?, source)
}

fn convert_in(dir: &Path, source: &Path) -> Option<PathBuf> {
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
    let written = write_png(source, &temporary_converted_path(&output), &output);
    written.inspect_err(|e| log::warn!("the wallpaper {} can't be converted: {e:#}", source.display())).ok().map(|()| output)
}

/// Writes the picture `source` to `temp` and moves it to `output`, so there is never half a PNG there.
fn write_png(source: &Path, temp: &Path, output: &Path) -> anyhow::Result<()> {
    let (width, height, pixels) = sharex_media::video::read_picture(source)?;
    let saved = image::save_buffer_with_format(temp, &pixels, width, height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png);
    let done = saved.map_err(anyhow::Error::from).and_then(|()| Ok(std::fs::rename(temp, output)?));
    if done.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    done
}

/// A file time in .NET ticks (`DateTime.Ticks`): 100 ns steps since 0001-01-01 UTC.
fn dotnet_ticks(t: std::time::SystemTime) -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => UNIX_EPOCH_TICKS + (d.as_nanos() / 100) as i64,
        Err(e) => UNIX_EPOCH_TICKS - (e.duration().as_nanos() / 100) as i64,
    }
}

/// A command's output when it exits with 0 (`TryReadCommandOutput`).
fn read_command(program: &str, args: &[&str]) -> Option<String> {
    crate::sys::process::run(program, args, COMMAND_TIMEOUT).filter(|r| r.success).map(|r| r.stdout)
}

fn resolve_command(command: &str) -> Option<String> {
    if command.trim().is_empty() {
        return None;
    }
    if command.starts_with('/') {
        return Path::new(command).is_file().then(|| command.to_string());
    }
    if let Some(path) = read_command("sh", &["-lc", &format!("command -v {command}")]).as_deref().and_then(first_line) {
        return Some(path);
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path_var)
        .filter(|d| !d.as_os_str().is_empty())
        .chain(COMMON_EXECUTABLE_DIRECTORIES.iter().map(PathBuf::from))
        .map(|d| d.join(command))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_comes_from_the_current_desktop_then_kde_then_the_session() {
        assert_eq!(detect_desktop(Some("ubuntu:GNOME"), None, None), Some("GNOME"));
        assert_eq!(detect_desktop(Some("X-Cinnamon"), None, None), Some("CINNAMON"));
        assert_eq!(detect_desktop(Some("KDE"), None, Some("gnome")), Some("KDE"));
        assert_eq!(detect_desktop(Some("XFCE"), None, None), Some("XFCE"));
        assert_eq!(detect_desktop(Some("LXQt"), None, None), Some("LXQT"));
        assert_eq!(detect_desktop(Some("LXDE"), None, None), Some("LXDE"));
        // Budgie names no token of its own; its session does.
        assert_eq!(detect_desktop(Some("Budgie:GNOME"), None, None), Some("GNOME"));
        // GNOME is checked first, so a value naming two desktops picks it.
        assert_eq!(detect_desktop(Some("MATE:GNOME"), None, None), Some("GNOME"));
        assert_eq!(detect_desktop(Some("Hyprland"), Some("TRUE"), None), Some("KDE"));
        assert_eq!(detect_desktop(Some("  "), None, Some("mate")), Some("MATE"));
        assert_eq!(detect_desktop(Some("sway"), Some("false"), Some("sway")), None);
        assert_eq!(detect_desktop(None, None, None), None);
    }

    #[test]
    fn the_running_desktop_is_asked_first_then_the_rest_in_order() {
        use Provider::*;
        assert_eq!(preferred_providers(None), vec![Gnome, Cinnamon, Mate, Xfce, Kde, Lxqt, Lxde]);
        assert_eq!(preferred_providers(Some("KDE")), vec![Kde, Gnome, Cinnamon, Mate, Xfce, Lxqt, Lxde]);
        assert_eq!(preferred_providers(Some("CINNAMON")), vec![Cinnamon, Gnome, Mate, Xfce, Kde, Lxqt, Lxde]);
        assert_eq!(preferred_providers(Some("LXDE")), vec![Lxde, Gnome, Cinnamon, Mate, Xfce, Kde, Lxqt]);
    }

    #[test]
    fn gsettings_values_lose_their_quotes_and_nothing_is_none() {
        assert_eq!(gsettings_value("'file:///usr/share/backgrounds/a.jpg'\n").as_deref(), Some("file:///usr/share/backgrounds/a.jpg"));
        assert_eq!(gsettings_value("\"zoom\"").as_deref(), Some("zoom"));
        assert_eq!(gsettings_value("''"), None);
        assert_eq!(gsettings_value("nothing"), None);
        assert_eq!(gsettings_value("'prefer-dark'").as_deref(), Some("prefer-dark"));
    }

    #[test]
    fn each_desktops_layout_names_map_as_sharex_maps_them() {
        use WallpaperLayout::*;
        for (v, l) in [("'wallpaper'", Tile), ("centered", Center), ("scaled", Fit), ("stretched", Stretch), ("zoom", Fill), ("spanned", Span), ("none", Fill), ("ZOOM", Fill)] {
            assert_eq!(gsettings_layout(v), l, "{v}");
        }
        for (v, l) in [("0", Fill), ("1", Center), ("2", Tile), ("3", Stretch), ("4", Fit), ("5", Fill), ("6", Span), (" 4\n", Fit), ("x", Fill)] {
            assert_eq!(xfce_layout(v), l, "{v}");
        }
        for (v, l) in [
            (Some("0"), Stretch),
            (Some("1"), Fit),
            (Some("2"), Fill),
            (Some("3"), Tile),
            (Some("4"), Tile),
            (Some("5"), Tile),
            (Some("6"), Center),
            (Some("7"), Fill),
            (Some("PreserveAspectFit"), Fit),
            (Some("preserveaspectcrop"), Fill),
            (Some("Stretch"), Stretch),
            (Some("Tile"), Tile),
            (Some("Pad"), Center),
            (None, Fill),
        ] {
            assert_eq!(kde_layout(v), l, "{v:?}");
        }
        for (v, l) in [
            (Some("center"), Center),
            (Some("tiled"), Tile),
            (Some("'stretch'"), Stretch),
            (Some("fit"), Fit),
            (Some("scaled"), Fit),
            (Some("crop"), Fill),
            (Some("zoom"), Fill),
            (Some("color"), Fill),
            (None, Fill),
        ] {
            assert_eq!(pcmanfm_layout(v), l, "{v:?}");
        }
    }

    #[test]
    fn wallpaper_settings_become_paths() {
        assert_eq!(parse_wallpaper_path("'file:///usr/share/backgrounds/My%20Wall.png'").as_deref(), Some("/usr/share/backgrounds/My Wall.png"));
        // A path whose seventh byte is inside a character is not a URI, and a stray `%` stays.
        assert_eq!(parse_wallpaper_path("/home/ééé.png").as_deref(), Some("/home/ééé.png"));
        assert_eq!(parse_wallpaper_path("file:///home/100%.png").as_deref(), Some("/home/100%.png"));
        assert_eq!(parse_wallpaper_path("FILE:///home/u/%C3%A9t%C3%A9.jpg").as_deref(), Some("/home/u/été.jpg"));
        assert_eq!(parse_wallpaper_path("file://localhost/etc/a.png").as_deref(), Some("/etc/a.png"));
        assert_eq!(parse_wallpaper_path("/home/u/pic.png").as_deref(), Some("/home/u/pic.png"));
        assert_eq!(parse_wallpaper_path(" \"/home/u/pic.png\" ").as_deref(), Some("/home/u/pic.png"));
        assert_eq!(parse_wallpaper_path("none"), None);
        assert_eq!(parse_wallpaper_path("''"), None);
        assert_eq!(parse_wallpaper_path("   "), None);
    }

    #[test]
    fn a_jpeg_xl_wallpaper_is_converted_once() {
        // FFmpeg's libraries for macOS can't read it, and Intel Macs have none.
        if cfg!(target_os = "macos") {
            return;
        }
        // 8 x 6 pixels, the left half red and the right half blue.
        const JXL: [u8; 35] = [
            0xff, 0x0a, 0x28, 0x30, 0x10, 0x09, 0x08, 0x00, 0x01, 0x00, 0x5c, 0x00, 0x4b, 0x18, 0x8b, 0x15, 0xc2, 0x49, 0x82, 0xe4, 0x05, 0x42, 0x00, 0xd8, 0xff, 0xfe,
            0xb7, 0xd9, 0x1f, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let dir = sharex_test_support::temp_dir("wallpaper-jxl");
        let source = dir.join("dü ne.jxl");
        std::fs::write(&source, JXL).unwrap();
        let cache = dir.join("cache").join("wallpapers");
        let png = convert_in(&cache, &source).unwrap();
        // A source on Windows has no `/` to take its name after.
        #[cfg(unix)]
        {
            assert_eq!(png.parent(), Some(cache.as_path()));
            assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&cache).unwrap().permissions()) & 0o777, 0o700);
        }
        let picture = image::open(&png).unwrap().to_rgba8();
        assert_eq!(picture.dimensions(), (8, 6));
        assert_eq!((picture.get_pixel(0, 0).0, picture.get_pixel(3, 5).0, picture.get_pixel(4, 0).0), ([255, 0, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255]));
        assert!(!temporary_converted_path(&png).exists());
        // The one that is there is taken, until the wallpaper changes.
        std::fs::write(&png, "kept").unwrap();
        assert_eq!(convert_in(&cache, &source).as_ref(), Some(&png));
        assert_eq!(std::fs::read(&png).unwrap(), b"kept");
        // One that is damaged gives none, and leaves nothing.
        std::fs::write(&source, &JXL[..12]).unwrap();
        assert_eq!(convert_in(&cache, &source), None);
    }

    #[test]
    fn converted_wallpapers_are_kept_in_the_users_cache() {
        let root = std::env::temp_dir();
        let (cache, home) = (root.join("cache"), root.join("home"));
        let folder = |cache: Option<&Path>, home: Option<&Path>| conversion_cache_folder(cache.map(|p| p.into()), home.map(|p| p.into()));
        assert_eq!(folder(Some(&cache), Some(&home)), Some(cache.join("sharex").join("wallpapers")));
        let in_home = Some(home.join(".cache").join("sharex").join("wallpapers"));
        assert_eq!(folder(None, Some(&home)), in_home);
        assert_eq!(folder(Some(Path::new("relative")), Some(&home)), in_home, "a relative path is to be ignored");
        assert_eq!(folder(None, None), None);
    }

    #[test]
    fn a_sandbox_also_looks_under_the_host_mirrors() {
        assert_eq!(accessible_path_candidates("/usr/share/backgrounds/a.png"), vec!["/usr/share/backgrounds/a.png", "/run/host/usr/share/backgrounds/a.png", "/var/run/host/usr/share/backgrounds/a.png"]);
        assert_eq!(accessible_path_candidates("/run/host/usr/a.png"), vec!["/run/host/usr/a.png"]);
        assert_eq!(accessible_path_candidates("/var/run/host"), vec!["/var/run/host"]);
        assert_eq!(accessible_path_candidates("relative/a.png"), vec!["relative/a.png"]);
        assert!(!is_sandbox_host_mirror_path("/run/hostile/a.png"));
        assert!(is_sandbox_host_mirror_path("/run/host/a.png"));
    }

    #[test]
    fn jpeg_xl_is_converted_into_a_named_cache_file() {
        assert!(requires_conversion("/a/b.JXL"));
        assert!(!requires_conversion("/a/b.png"));
        assert!(!requires_conversion("/a/jxl"));
        let name = conversion_cache_file_name("/usr/share/backgrounds/gnome/blobs-l.jxl", 1234, 638_000_000_000_000_000);
        assert!(name.starts_with("blobs-l-") && name.ends_with(".png") && name.len() == "blobs-l-".len() + 16 + 4, "{name}");
        assert_eq!(name, conversion_cache_file_name("/usr/share/backgrounds/gnome/blobs-l.jxl", 1234, 638_000_000_000_000_000));
        assert_ne!(name, conversion_cache_file_name("/usr/share/backgrounds/gnome/blobs-l.jxl", 1234, 638_000_000_000_000_001));
        assert_ne!(name, conversion_cache_file_name("/usr/share/backgrounds/gnome/blobs-l.jxl", 1235, 638_000_000_000_000_000));
        assert!(requires_conversion("/a/.jxl"));
        assert!(!requires_conversion("/a/b.jxl."));
        assert!(conversion_cache_file_name("/a/.jxl", 1, 1).starts_with("wallpaper-"));
        assert!(conversion_cache_file_name("/a/b.c.jxl", 1, 1).starts_with("b.c-"));
        assert_eq!(temporary_converted_path(Path::new("/tmp/cache/blobs-l-0123.png")), Path::new("/tmp/cache").join("blobs-l-0123.tmp.png"));
        assert_eq!(dotnet_ticks(std::time::UNIX_EPOCH + Duration::from_secs(1)), 621_355_968_010_000_000);
    }

    #[test]
    fn xfce_tries_workspace_zero_first_and_reads_the_style_beside_it() {
        let list = "/backdrop/screen0/monitoreDP-1/workspace1/last-image\n\
                    /backdrop/screen0/monitoreDP-1/workspace1/image-style\n\
                    /backdrop/screen0/monitoreDP-1/workspace0/last-image\n\
                    /backdrop/screen0/monitoreDP-1/workspace0/color-style\n\
                    /backdrop/screen0/monitor0/image-path\n\
                    /backdrop/single-workspace-mode\n";
        assert_eq!(
            xfce_candidate_properties(list),
            vec!["/backdrop/screen0/monitoreDP-1/workspace0/last-image", "/backdrop/screen0/monitor0/image-path", "/backdrop/screen0/monitoreDP-1/workspace1/last-image"]
        );
        assert_eq!(xfce_style_property("/backdrop/screen0/monitoreDP-1/workspace0/last-image"), "/backdrop/screen0/monitoreDP-1/workspace0/image-style");
        assert_eq!(xfce_style_property("/backdrop/screen0/monitor0/image-path"), "/backdrop/screen0/monitor0/image-style");
    }

    #[test]
    fn kde_reads_the_first_image_group_with_a_file() {
        let config = "[ActionPlugins][0]\nRightButton;NoModifier=org.kde.contextmenu\n\n\
                      [Containments][1][Wallpaper][org.kde.image][General]\nFillMode=1\nImage=file:///missing.png\n\n\
                      [Containments][2][Wallpaper][org.kde.image][General]\nImage=file:///home/u/Pictures/a%20b.jpg\n# Image=/commented.png\nPreviewImage=/x.png\n\n\
                      [Containments][3][Wallpaper][org.kde.image][General]\nFillMode=6\nImage=/home/u/later.png\n";
        let exists = |p: &str| (p != "/missing.png").then(|| p.to_string());
        // The fill mode of the earlier group carries over, as in ShareX.
        assert_eq!(kde_wallpaper(config, exists), Some(("/home/u/Pictures/a b.jpg".to_string(), WallpaperLayout::Fit)));
        assert_eq!(kde_wallpaper("[Containments][1][General]\nImage=/a.png\n", exists), None);
        assert_eq!(kde_wallpaper(config, |_| None), None);
    }

    #[test]
    fn a_kde_wallpaper_package_gives_its_largest_image() {
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(largest_package_image(&names(&["1920x1080.png", "5120x2880.png", "1440x2960.png", "readme.txt"])), Some("5120x2880.png"));
        assert_eq!(largest_package_image(&names(&["b.jpg", ".hidden", "a.jpg"])), Some("a.jpg"));
        assert_eq!(largest_package_image(&names(&[".directory"])), None);

        // As Plasma saves its own wallpapers: the package's folder, with a fragment for its dark variant.
        let package = sharex_test_support::temp_dir("kde-wallpaper").join("Next");
        std::fs::create_dir_all(package.join("contents/images")).unwrap();
        for name in ["1920x1080.png", "3840x2160.png"] {
            std::fs::write(package.join("contents/images").join(name), b"x").unwrap();
        }
        let path = package.to_str().unwrap();
        assert_eq!(resolve_accessible_path(path), None);
        let image = resolve_kde_package(path).expect("an image");
        assert_eq!(Path::new(&image), package.join("contents/images").join("3840x2160.png"));
        assert_eq!(resolve_kde_package("/nowhere"), None);
    }

    #[test]
    fn pcmanfm_reads_the_last_wallpaper_and_mode_in_the_file() {
        let config = "[*]\nwallpaper_mode=stretch\nwallpaper_common=1\nwallpaper=/usr/share/lxde/wallpapers/lxde_blue.jpg\n; wallpaper=/commented.png\n# wallpaper=/also.png\n";
        assert_eq!(pcmanfm_values(config), (Some("/usr/share/lxde/wallpapers/lxde_blue.jpg".into()), Some("stretch".into())));
        let qt = "[Desktop]\nWallpaper=/usr/share/lxqt/wallpapers/a.png\nWallpaperMode=zoom\n";
        assert_eq!(pcmanfm_values(qt), (Some("/usr/share/lxqt/wallpapers/a.png".into()), Some("zoom".into())));
        assert_eq!(pcmanfm_values("[x]\n=nothing\n"), (None, None));
    }

    #[test]
    fn command_and_schema_output_is_read_line_by_line() {
        assert_eq!(first_line("\n  /usr/bin/gsettings \n/bin/gsettings\n").as_deref(), Some("/usr/bin/gsettings"));
        assert_eq!(first_line(""), None);
        let schemas = "org.gnome.desktop.interface\norg.gnome.desktop.background\norg.mate.background.extra\n";
        assert!(schema_listed(schemas, "org.gnome.desktop.background"));
        assert!(!schema_listed(schemas, "org.mate.background"));
    }
}
