// Included by the build script: FFmpeg's libraries for macOS, for which BtbN has no builds.
//
// Homebrew's packages ("bottles") of the same FFmpeg version, with every library it needs, for macOS 15 and later on
// Apple silicon. Homebrew itself isn't used and need not be installed. The libraries name each other by the folders
// Homebrew installs them in; here they are all in one folder, next to the executables, so those names are changed, which
// takes a new signature.

/// The FFmpeg program, which screen recording can use. It is in FFmpeg's own package and uses the same libraries, with
/// `libavdevice`, which only it needs.
const PROGRAM: &str = "ffmpeg";

/// A package: its name on Homebrew's server, its archive's SHA-256, the libraries taken from it and its licences.
struct Bottle {
    name: &'static str,
    sha256: &'static str,
    libraries: &'static [&'static str],
    licenses: &'static [&'static str],
}

/// The `arm64_sequoia` files of <https://formulae.brew.sh/api/formula/ffmpeg.json> and of the packages it depends on, as
/// far as the libraries need them.
const BOTTLES: [Bottle; 12] = [
    Bottle {
        name: "ffmpeg",
        sha256: "ea595af930edd643ed39dc46f0f7bc216268dc3b21a3982405612e7f48ac6566",
        libraries: &["libavutil.61.dylib", "libswresample.7.dylib", "libswscale.10.dylib", "libavcodec.63.dylib", "libavformat.63.dylib", "libavfilter.12.dylib", "libavdevice.63.dylib"],
        licenses: &["LICENSE.md", "COPYING.GPLv3"],
    },
    Bottle {
        name: "openssl/4",
        sha256: "5113ce59c9aa7434c1bc3fd30e0c6d8d37454e345d1dba5fbe2d0492a88fc8b9",
        libraries: &["libcrypto.4.dylib", "libssl.4.dylib"],
        licenses: &["LICENSE.txt"],
    },
    Bottle {
        name: "libvpx",
        sha256: "dd7924c0a05fa5f840f17ab9f5fac72d8672d75b2a7d44dbbf811274f70d17d6",
        libraries: &["libvpx.12.dylib"],
        licenses: &["LICENSE"],
    },
    Bottle {
        name: "xz",
        sha256: "b0519a63e2489668884ccf7260a35a8357f65c72b44659ef993f424bcdd428bd",
        libraries: &["liblzma.5.dylib"],
        licenses: &["COPYING", "COPYING.0BSD"],
    },
    Bottle {
        name: "dav1d",
        sha256: "124de4128aa6941a5e4b85a0014f09f1653be1ca7a861122a27a6314ef19e902",
        libraries: &["libdav1d.7.dylib"],
        licenses: &["COPYING"],
    },
    Bottle {
        name: "lame",
        sha256: "e8734fa6582fcb12a485d7dcbdaded755d8b010d3b4b304b7ad5c3c54ad4952e",
        libraries: &["libmp3lame.0.dylib"],
        licenses: &["LICENSE", "COPYING"],
    },
    Bottle {
        name: "mpg123",
        sha256: "1321f639d916fffc2475b9f08eaf8b40676032677c23e284e691de6a7fc3fd17",
        libraries: &["libmpg123.0.dylib"],
        licenses: &["COPYING"],
    },
    Bottle {
        name: "opus",
        sha256: "85d6f1e885117016478e468f92033f648d9bab05210708fe195cacefe5be8266",
        libraries: &["libopus.0.dylib"],
        licenses: &["COPYING"],
    },
    Bottle {
        name: "svt-av1",
        sha256: "99c39895e407e8a344ceb3d4139b102cab2c35e1b380051b19b3896ad82975bc",
        libraries: &["libSvtAv1Enc.4.dylib"],
        licenses: &["LICENSE.md", "LICENSE-BSD2.md"],
    },
    Bottle {
        name: "x264",
        sha256: "a613d44ead5d3999270970f41283eadfad8001061faf063945def6b8fb5145f4",
        libraries: &["libx264.165.dylib"],
        licenses: &["COPYING"],
    },
    Bottle {
        name: "x265",
        sha256: "7268266dd001db61227e5d26196f2271398340de502672dea5867fc8b9844555",
        libraries: &["libx265.224.dylib"],
        licenses: &["COPYING"],
    },
    Bottle {
        name: "libvmaf",
        sha256: "d3cf35724639ceb6d9d92ee25a7fa4953f7ff952dc4be90aa83eb006910248b4",
        libraries: &["libvmaf.3.dylib"],
        licenses: &["LICENSE"],
    },
];

fn bottled_libraries() -> impl Iterator<Item = &'static str> {
    BOTTLES.iter().flat_map(|b| b.libraries).copied()
}

/// Every library and the program, ready to be put next to an executable, and all the licences as one file.
fn read_bottles(cache: &Path, offline: bool) -> Result<Files, String> {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("bottles");
    let _ = fs::remove_dir_all(&out);
    let (mut files, mut licenses) = (Vec::new(), String::new());
    for bottle in &BOTTLES {
        let short = bottle.name.replace('/', "-");
        let archive = cache.join(format!("{short}-{}.arm64_sequoia.bottle.tar.gz", &bottle.sha256[..12]));
        let url = format!("https://ghcr.io/v2/homebrew/core/{}/blobs/sha256:{}", bottle.name, bottle.sha256);
        checked_download(&format!("Homebrew's {short}"), &url, bottle.sha256, &archive, offline)?;
        let folder = out.join(&short);
        unpack(&archive, &folder, &[])?;
        // `<name>/<version>`, the only folder in the archive.
        let root = only_folder(&only_folder(&folder)?)?;
        let read = |path: PathBuf| fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
        for &name in bottle.libraries {
            // The names with only a major version are links to the library; reading follows them.
            let bytes = load_from_own_folder(read(root.join("lib").join(name))?).map_err(|e| format!("{name}: {e}"))?;
            files.push((name.to_owned(), sign(&bytes, &out.join(name))?));
        }
        if bottle.name == "ffmpeg" {
            let bytes = load_from_own_folder(read(root.join("bin").join(PROGRAM))?).map_err(|e| format!("{PROGRAM}: {e}"))?;
            files.push((PROGRAM.to_owned(), sign(&bytes, &out.join("program"))?));
        }
        for license in bottle.licenses {
            let version = root.file_name().unwrap_or_default().to_string_lossy();
            licenses += &format!("======== {short} {version}: {license} ========\n\n{}\n\n", String::from_utf8_lossy(&read(root.join(license))?).trim_end());
        }
    }
    files.push((LICENSE.to_owned(), licenses.into_bytes()));
    let _ = fs::remove_dir_all(&out);
    Ok(files)
}

fn only_folder(folder: &Path) -> Result<PathBuf, String> {
    let entries = fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut folders = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir());
    folders.next().filter(|_| folders.next().is_none()).ok_or_else(|| format!("{} does not hold one folder", folder.display()))
}

/// Changes a library's own name and those of the libraries it loads to `@loader_path/<file>`: beside itself. Only the
/// system's and those of [`BOTTLES`] may be named, so nothing is ever loaded from another folder.
fn load_from_own_folder(mut library: Vec<u8>) -> Result<Vec<u8>, String> {
    const MAGIC_64: u32 = 0xfeed_facf;
    const LOAD_DYLIB: u32 = 0xc;
    const ID_DYLIB: u32 = 0xd;
    const LOAD_WEAK_DYLIB: u32 = 0x8000_0018;
    const REEXPORT_DYLIB: u32 = 0x8000_001f;
    let number = |bytes: &[u8], at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or("the file breaks off");
    if number(&library, 0)? != MAGIC_64 {
        return Err("not a 64-bit Mach-O file".into());
    }
    let mut at = 32;
    for _ in 0..number(&library, 16)? {
        let (command, size) = (number(&library, at)?, number(&library, at + 4)? as usize);
        let end = at.checked_add(size).filter(|&end| size >= 8 && end <= library.len()).ok_or("a load command is damaged")?;
        match command {
            LOAD_DYLIB | ID_DYLIB | LOAD_WEAK_DYLIB | REEXPORT_DYLIB => {
                let start = at + number(&library, at + 8)? as usize;
                let field = library.get_mut(start..end).ok_or("a load command is damaged")?;
                let name = String::from_utf8_lossy(field.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
                if !name.starts_with("/usr/lib/") && !name.starts_with("/System/Library/") {
                    let file = name.rsplit('/').next().unwrap_or_default();
                    if !bottled_libraries().any(|l| l == file) {
                        return Err(format!("it needs {name}, which is not in the list"));
                    }
                    let own = format!("@loader_path/{file}");
                    // With the NUL at its end.
                    if own.len() >= field.len() {
                        return Err(format!("no room to change {name}"));
                    }
                    field.fill(0);
                    field[..own.len()].copy_from_slice(own.as_bytes());
                }
            }
            // A search path (`LC_RPATH`) can stay: it is only for names that begin with `@rpath`, and none is left.
            _ => {}
        }
        at = end;
    }
    Ok(library)
}

/// A library or program with a signature again, which Apple silicon needs to load it. The package signs it with ShareX's.
fn sign(library: &[u8], path: &Path) -> Result<Vec<u8>, String> {
    fs::write(path, library).map_err(|e| format!("{}: {e}", path.display()))?;
    let signed = std::process::Command::new("codesign").args(["--force", "--sign", "-"]).arg(path).output();
    let signed = signed.map_err(|e| format!("codesign, which only a Mac has: {e}"))?;
    if !signed.status.success() {
        return Err(format!("codesign: {}", String::from_utf8_lossy(&signed.stderr).trim()));
    }
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}
