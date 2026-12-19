//! On Windows, ONNX Runtime's libraries are loaded only when they carry a valid Authenticode signature from Microsoft,
//! which signs every one of them in the NuGet packages the build takes them from. A library that was replaced in the
//! ShareX folder is then refused before any of its code runs, and OCR and the Background remover report it as they
//! report a missing library. A library signed with the same certificate as the running executable is accepted too, so a
//! release whose libraries were signed again with ShareX's own certificate still loads them.

use std::fs::{File, OpenOptions};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::anyhow;
use sharex_l10n::{tools as t, tr};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL,
    WTD_CHOICE_FILE, WTD_DISABLE_MD2_MD4, WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

/// The name Microsoft's code signing certificates carry.
const MICROSOFT: &str = "Microsoft Corporation";

/// The checked libraries, kept open until the process ends with only reading shared, so none can be changed or replaced
/// between its check and the moment it is loaded (DirectML only with the first GPU session). The loader only reads
/// them, which this allows.
static HELD: Mutex<Vec<File>> = Mutex::new(Vec::new());

/// Checks the library about to be loaded and the two it loads from its folder (the shared provider library, and
/// DirectML for the Background remover's GPU device) when they are there.
pub(crate) fn check_libraries(library: &Path) -> anyhow::Result<()> {
    let folder = library.parent().unwrap_or(Path::new("."));
    let libraries: [PathBuf; 3] =
        [library.to_path_buf(), folder.join("onnxruntime_providers_shared.dll"), folder.join("DirectML.dll")];
    // The executable's own signer is only looked up when a library is not Microsoft's.
    let mut own: Option<Option<String>> = None;
    let own_signer = || std::env::current_exe().ok().and_then(|exe| signer(&exe, &File::open(&exe).ok()?));
    let mut held = Vec::new();
    for path in libraries.iter().filter(|p| p.is_file()) {
        held.push(check(path, || own.get_or_insert_with(&own_signer).clone())?);
    }
    // A load that failed is checked again on the next try: the new handles take the place of the old ones (opened
    // before those close, so the files stay held), rather than piling up on every try.
    *HELD.lock().unwrap_or_else(|e| e.into_inner()) = held;
    Ok(())
}

/// The library, open so no one can change it, when it is signed by Microsoft or by the same signer as the running
/// executable (`own`).
pub(crate) fn check(path: &Path, own: impl FnOnce() -> Option<String>) -> anyhow::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| anyhow!("{}", tr(t::Onnx_RuntimeNotLoaded).replace("{0}", &format!("{}: {e}", path.display()))))?;
    let name = signer(path, &file);
    if name.as_deref() == Some(MICROSOFT) || (name.is_some() && own() == name) {
        return Ok(file);
    }
    Err(anyhow!("{}", tr(t::Onnx_RuntimeNotSigned).replace("{0}", &path.display().to_string())))
}

/// The name of the certificate that signed `file` (at `path`) when its embedded Authenticode signature is valid and
/// chains to a trusted root, else `None`. Revocation is not checked and nothing is fetched from the network: the check
/// runs on the first OCR or background removal and must not wait on a server or show a window.
fn signer(path: &Path, file: &File) -> Option<String> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        // The signature is checked in the file that is held open, not in whatever the path names a moment later.
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_NONE | WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `data` and the file information, path and handle it points to outlive both calls; the state data the
    // first call keeps is read before the second call frees it.
    unsafe {
        let status = WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast());
        let name = if status == 0 { leaf_name(data.hWVTStateData) } else { None };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast());
        name
    }
}

/// The simple display name (the common name) of the first signer's own certificate in the state `WinVerifyTrust` kept.
///
/// # Safety
/// `state` is the state data of a successful `WTD_STATEACTION_VERIFY` call that has not been closed yet.
unsafe fn leaf_name(state: HANDLE) -> Option<String> {
    // SAFETY: each pointer is checked before it is read, and they all live in `state`.
    unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() {
            return None;
        }
        let certificate = WTHelperGetProvCertFromChain(signer, 0);
        if certificate.is_null() || (*certificate).pCert.is_null() {
            return None;
        }
        let mut name = [0u16; 256];
        let len = CertGetNameStringW(
            (*certificate).pCert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            name.as_mut_ptr(),
            name.len() as u32,
        );
        // The length counts the terminating null; 1 is an empty name.
        (len > 1).then(|| String::from_utf16_lossy(&name[..len as usize - 1]))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_unsigned_library_is_refused() {
        let folder = std::env::temp_dir().join(format!("sharex-onnx-signature-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("onnxruntime.dll");
        std::fs::write(&path, b"MZ not a signed library").unwrap();
        // Even when the executable's own signer is Microsoft: an unsigned file has no signer to compare.
        let result = super::check(&path, || Some(super::MICROSOFT.to_owned())).map(drop);
        let all = super::check_libraries(&path);
        let _ = std::fs::remove_dir_all(&folder);
        let e = result.unwrap_err().to_string();
        assert!(e.starts_with("ONNX Runtime could not be loaded: ") && e.ends_with("is not signed by Microsoft."), "{e}");
        assert_eq!(all.unwrap_err().to_string(), e);
    }

    #[test]
    fn the_libraries_the_build_put_there_are_microsofts() {
        // The build copies them from Microsoft's packages (unless it could not download them).
        let library = super::super::library_path();
        if std::env::var_os("ORT_DYLIB_PATH").is_none() {
            let file = std::fs::File::open(&library).unwrap();
            assert_eq!(super::signer(&library, &file).as_deref(), Some(super::MICROSOFT), "{}", library.display());
            super::check_libraries(&library).unwrap();
        }
    }
}
