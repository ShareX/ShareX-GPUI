//! Embeds the ShareX icon (resource 1, which GPUI uses for its windows) and the version information in the Windows
//! executable, and has the Windows loader take its imported DLLs from System32 only.

include!("../profile_dirs.rs");

fn main() {
    copy_file_icon();
    // The loader takes the DLLs the executable imports from System32 only (`/DEPENDENTLOADFLAG`,
    // `LOAD_LIBRARY_SEARCH_SYSTEM32`), not from its own folder or the PATH. Every DLL it imports is in System32, the
    // Visual C++ runtime included (ShareX does not ship it); the ONNX Runtime and FFmpeg DLLs next to it are loaded
    // later, by path. MSVC's `link.exe` and `lld-link` (LLVM 18 and later) take the flag; the GNU targets have no such flag.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        // FFmpeg's DLLs are linked but loaded on the first call into them, after `sharex_ffmpeg::init` has loaded them by
        // path from the executable's folder: ShareX starts without reading their 190 MB, and also when they are missing.
        for library in ["avutil-61", "swresample-7", "swscale-10", "avcodec-63", "avformat-63", "avfilter-12"] {
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{library}.dll");
        }
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
    // `winresource` is a build dependency of Windows hosts only; the resources go into Windows executables only.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = "../sharex-app/assets/ShareX.ico";
        println!("cargo:rerun-if-changed={icon}");
        // GPUI Fast (`gpui-fast-windows`, enabled by GPUI Kit 1.0) embeds the application manifest (Common Controls 6,
        // per-monitor v2 DPI awareness, Windows 10 compatibility and the segment heap), so do not embed a second one here.
        let mut res = winresource::WindowsResource::new();
        // The same company, product and copyright as the C# ShareX (`Directory.Build.props`) and the installer.
        res.set_icon(icon)
            .set("FileDescription", "ShareX")
            .set("ProductName", "ShareX")
            .set("CompanyName", "ShareX Team")
            .set("LegalCopyright", "Copyright (c) 2007-2026 ShareX Team")
            .set("OriginalFilename", "sharex.exe")
            .set("InternalName", "sharex");
        if let Err(e) = res.compile() {
            println!("cargo:warning=the Windows resources could not be compiled: {e}");
        }
    }
}

/// Puts `ShareX_File_Icon.ico` next to the Windows executable, where the `.sxcu` and `.sxie` file types point their
/// `DefaultIcon` (`IntegrationHelpers.FileIconPath`). Packaging (zip, installer) takes it from there with the exe.
fn copy_file_icon() {
    let icon = "assets/ShareX_File_Icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for profile_dir in profile_dirs() {
        // Copied again when the copy is deleted.
        println!("cargo:rerun-if-changed={}", profile_dir.join("ShareX_File_Icon.ico").display());
        if let Err(e) = std::fs::copy(icon, profile_dir.join("ShareX_File_Icon.ico")) {
            println!("cargo:warning=ShareX_File_Icon.ico could not be copied next to the executable: {e}");
        }
    }
}
