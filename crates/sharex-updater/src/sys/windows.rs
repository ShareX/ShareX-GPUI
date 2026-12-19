//! What the updater needs from Windows: the atomic rename, the folders of the user, the writable
//! folders.
//!
//! Windows has no Unix mode, so the modes of the files are not set here. What a Unix mode says about the slot root
//! is read from the owner and the access list of the folder instead: a folder outside the profile of the user, such
//! as one at the top of a second drive, often lets every signed-in user write into it.

use crate::error::{Result, UpdaterError};
use std::fs::File;
use std::path::{Path, PathBuf};

/// Creates a file only the user may read, and fails when it is already there.
pub fn open_private(path: &Path) -> Result<File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| UpdaterError::Io(format!("creating {}: {error}", path.display())))
}

/// Sets the mode of a file or a folder.
///
/// Windows has no mode to set; the access list of the account is what keeps a file private.
pub fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

/// Flushes a folder.
///
/// Windows does not let a folder be opened for flushing, so the rename is flushed by the file that is written before
/// it, which is the part that matters.
pub fn sync_dir(_path: &Path) -> Result<()> {
    Ok(())
}

/// The folder of the user.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|path| !path.as_os_str().is_empty())
}

/// The folder where the system keeps the data of the user.
pub fn xdg_data_home() -> Option<PathBuf> {
    local_app_data()
}

/// The folder of the local data of the user.
pub fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|path| !path.as_os_str().is_empty())
}

/// The folder Windows keeps its programs in.
pub fn program_files() -> Option<PathBuf> {
    std::env::var_os("ProgramFiles").map(PathBuf::from).filter(|path| !path.as_os_str().is_empty())
}

/// The 32-bit Program Files folder on Windows.
pub fn program_files_x86() -> Option<PathBuf> {
    std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).filter(|path| !path.as_os_str().is_empty())
}

/// An AppImage is a Linux thing.
pub fn appimage_path() -> Option<PathBuf> {
    None
}

/// A Flatpak is a Linux thing.
pub fn is_flatpak() -> bool {
    false
}

/// A Snap is a Linux thing.
pub fn is_snap() -> bool {
    false
}

/// The Apple team the bundle is signed with. macOS is not Windows.
pub fn macos_team_id() -> Option<String> {
    None
}

/// Whether the file or folder is a reparse point.
///
/// A junction and a mount point of Windows are links that the standard library does not name links: the attribute
/// of the file is what says so, and it is read here.
pub fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Whether the folder can be written by the user.
///
/// The access list of a folder may name the user through a group, so the only sure way to know is to try: a file
/// is made in it and taken away again. The file is made only when it is not there yet, under a name nothing else
/// uses, so that the probe never empties a file that is already there.
pub fn is_writable_dir(path: &Path) -> Result<bool> {
    if !path.is_dir() {
        return Ok(false);
    }
    for _ in 0..4 {
        let probe = path.join(probe_name());
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(file) => {
                drop(file);
                let _ = std::fs::remove_file(&probe);
                return Ok(true);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Ok(false),
        }
    }
    Ok(false)
}

/// A name for the probe of a folder that no other file has.
///
/// The process, the time and a counter make the name. It does not have to be secret, only new.
fn probe_name() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(".sharex-updater-probe-{}-{nanos:x}-{count}", std::process::id())
}

/// The rights that let somebody change a folder or what is in it: write and add files and folders, change the
/// attributes, delete, and change the access list or the owner. The generic rights that hold them count too.
const WRITE_RIGHTS: u32 = {
    use windows_sys::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, WRITE_DAC,
        WRITE_OWNER,
    };

    FILE_WRITE_DATA
        | FILE_APPEND_DATA
        | FILE_WRITE_EA
        | FILE_WRITE_ATTRIBUTES
        | DELETE
        | FILE_DELETE_CHILD
        | WRITE_DAC
        | WRITE_OWNER
        | GENERIC_WRITE
        | GENERIC_ALL
};

/// The accounts of the system that may own and write a folder of the user: LocalSystem, the Administrators group and
/// TrustedInstaller. They may replace any file of the computer anyway, so a right they hold on the folder is no
/// right that somebody gains.
const SYSTEM_SIDS: [&str; 3] = [
    "S-1-5-18",
    "S-1-5-32-544",
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",
];

/// CREATOR OWNER. In an access list it only says what the creator of a new file or folder inside gets; an entry for
/// it that applies to the folder itself matches nobody.
const CREATOR_OWNER_SID: &str = "S-1-3-0";

/// One entry of an access list that gives rights, as far as the rules of the slot root need it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AllowEntry {
    /// The rights the entry gives.
    mask: u32,
    /// Whether the entry is only handed down to what is made inside, and does not apply to the folder itself.
    inherit_only: bool,
    /// Who the entry is for, or nothing when that could not be read.
    sid: Option<String>,
}

/// Whether the account is the user or one of the accounts of the system.
fn is_trusted_sid(sid: &str, user: &str) -> bool {
    sid == user || SYSTEM_SIDS.contains(&sid)
}

/// Whether the entries let anybody but the user and the system change the folder.
///
/// An entry that cannot be read is somebody else's, and a missing access list (a NULL DACL) lets everybody in. The
/// entries that take rights away are not counted, so a folder may be refused that a deny entry actually protects:
/// the rule errs on the side of refusing.
fn grants_write_to_others(entries: Option<&[AllowEntry]>, user: &str) -> bool {
    let Some(entries) = entries else {
        return true;
    };
    entries.iter().any(|entry| {
        !entry.inherit_only
            && entry.mask & WRITE_RIGHTS != 0
            && !entry
                .sid
                .as_deref()
                .is_some_and(|sid| sid == CREATOR_OWNER_SID || is_trusted_sid(sid, user))
    })
}

/// The owner and the access list of a file or a folder, as Windows hands them over.
struct SecurityInfo {
    descriptor: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR,
    owner: windows_sys::Win32::Security::PSID,
    dacl: *mut windows_sys::Win32::Security::ACL,
}

impl SecurityInfo {
    /// Reads the owner and the access list of the path, following a link the way opening the path would.
    fn read(path: &Path) -> Result<SecurityInfo> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION};

        let name: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut info = SecurityInfo {
            descriptor: std::ptr::null_mut(),
            owner: std::ptr::null_mut(),
            dacl: std::ptr::null_mut(),
        };
        let status = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut info.owner,
                std::ptr::null_mut(),
                &mut info.dacl,
                std::ptr::null_mut(),
                &mut info.descriptor,
            )
        };
        if status != 0 {
            return Err(UpdaterError::Io(format!(
                "reading the access list of {}: {}",
                path.display(),
                std::io::Error::from_raw_os_error(status as i32)
            )));
        }
        Ok(info)
    }

    /// The entries of the access list that give rights, or nothing when the folder has no access list at all.
    fn allow_entries(&self) -> Result<Option<Vec<AllowEntry>>> {
        use windows_sys::Win32::Security::{GetAce, ACCESS_ALLOWED_ACE, ACE_HEADER, INHERIT_ONLY_ACE};
        use windows_sys::Win32::System::SystemServices::{
            ACCESS_ALLOWED_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_ACE_TYPE, ACCESS_ALLOWED_CALLBACK_OBJECT_ACE_TYPE,
            ACCESS_ALLOWED_OBJECT_ACE_TYPE,
        };

        if self.dacl.is_null() {
            return Ok(None);
        }
        let count = unsafe { (*self.dacl).AceCount };
        let mut entries = Vec::new();
        for index in 0..u32::from(count) {
            let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
            if unsafe { GetAce(self.dacl, index, &mut ace) } == 0 || ace.is_null() {
                return Err(UpdaterError::Io(format!(
                    "reading the access list: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let header = unsafe { &*(ace as *const ACE_HEADER) };
            let inherit_only = u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0;
            match u32::from(header.AceType) {
                // These two share one layout: the header, the rights, and the account right after them.
                ACCESS_ALLOWED_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_ACE_TYPE => {
                    let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
                    let sid = std::ptr::addr_of!(allowed.SidStart) as windows_sys::Win32::Security::PSID;
                    entries.push(AllowEntry {
                        mask: allowed.Mask,
                        inherit_only,
                        sid: unsafe { sid_string(sid) },
                    });
                }
                // An object entry belongs to Active Directory and is not expected on a file. Its account is not
                // read, so it counts as somebody else's when it gives a right to write.
                ACCESS_ALLOWED_OBJECT_ACE_TYPE | ACCESS_ALLOWED_CALLBACK_OBJECT_ACE_TYPE => {
                    let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
                    entries.push(AllowEntry {
                        mask: allowed.Mask,
                        inherit_only,
                        sid: None,
                    });
                }
                // The other entries take rights away or audit them, and give none.
                _ => {}
            }
        }
        Ok(Some(entries))
    }

    /// The account that owns the path, or nothing when it has none or it cannot be read.
    fn owner(&self) -> Option<String> {
        if self.owner.is_null() {
            return None;
        }
        unsafe { sid_string(self.owner) }
    }
}

impl Drop for SecurityInfo {
    fn drop(&mut self) {
        if !self.descriptor.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.descriptor);
            }
        }
    }
}

/// The account as text, such as `S-1-5-18`.
///
/// # Safety
///
/// `sid` has to point at a valid account for the length of the call.
unsafe fn sid_string(sid: windows_sys::Win32::Security::PSID) -> Option<String> {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;

    let mut text: *mut u16 = std::ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 || text.is_null() {
        return None;
    }
    let mut length = 0usize;
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
    unsafe {
        windows_sys::Win32::Foundation::LocalFree(text.cast());
    }
    Some(value)
}

/// The account of the user that runs the updater, as text.
pub(crate) fn current_user_sid() -> Result<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let failed = |what: &str| UpdaterError::Io(format!("{what}: {}", std::io::Error::last_os_error()));

    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(failed("opening the token of the process"));
    }
    let result = (|| {
        let mut needed: u32 = 0;
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return Err(failed("reading the user of the process"));
        }
        // The buffer is made of u64 so that the TOKEN_USER at its start is aligned.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        if unsafe { GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed) } == 0 {
            return Err(failed("reading the user of the process"));
        }
        let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
        unsafe { sid_string(user.User.Sid) }.ok_or_else(|| failed("reading the account of the user"))
    })();
    unsafe {
        CloseHandle(token);
    }
    result
}

/// Whether the folder may be written by anybody else as well.
///
/// The access list is read: the folder is shared when an entry that applies to the folder itself gives a right to
/// write, delete or change its access to an account that is neither the user nor one of the system (LocalSystem,
/// the Administrators group, TrustedInstaller), or when the folder has no access list at all.
pub fn is_world_writable(path: &Path) -> Result<bool> {
    let user = current_user_sid()?;
    let info = SecurityInfo::read(path)?;
    let entries = info.allow_entries()?;
    Ok(grants_write_to_others(entries.as_deref(), &user))
}

/// Whether the file or folder belongs to the user that runs the updater.
///
/// The owner may always change the access list, so it has to be the user or one of the system: a folder made by an
/// elevated administrator is owned by the Administrators group, and the folders of Windows by TrustedInstaller.
pub fn is_owned_by_user(path: &Path) -> Result<bool> {
    let user = current_user_sid()?;
    let info = SecurityInfo::read(path)?;
    Ok(info.owner().is_some_and(|owner| is_trusted_sid(&owner, &user)))
}

/// Whether the folder is on a mount that is read only.
pub fn is_read_only_mount(_path: &Path) -> bool {
    false
}

/// Starts the installer of a release, when its bytes are the ones expected.
///
/// The installer is opened once, with a handle that lets others read it but not write, rename or delete it, and it
/// is hashed through that handle. The handle stays open until `ShellExecuteExW` has returned, which with
/// `SEE_MASK_NOASYNC` is after the installer was started (and after the UAC prompt, when there is one): the file
/// that was hashed is the file that runs. A link is refused, so that the name and the handle are one file.
///
/// `ShellExecuteExW` lets Windows honour the installer's UAC manifest and prompt for elevation when updating an
/// install under Program Files instead of failing with `ERROR_ELEVATION_REQUIRED`. The installer starts in
/// System32, a folder the user may not write, and not in the folder of the updates, so that nothing next to the
/// download is found in its working folder. The switches make the installer silent, close the ShareX that is
/// running and start it again when it is done.
pub fn launch_installer(path: &Path, expected_sha256: &crate::manifest::Digest) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| UpdaterError::Io(format!("opening {}: {error}", path.display())))?;
    let metadata = file
        .metadata()
        .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", path.display())))?;
    if is_reparse_point(&metadata) || !metadata.is_file() {
        return Err(UpdaterError::State(format!("{} is not a file of its own", path.display())));
    }
    crate::sys::check_digest_of_open_file(&mut file, path, expected_sha256)?;
    // While the installer is locked against writes/renames/deletes by `file`, require its Authenticode signer
    // to match the running ShareX executable (unsigned dev builds are allowed).
    let running = crate::sys::current_executable()?;
    check_installer_signed_like_running(&running, path)?;

    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let target: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let parameters: Vec<u16> = crate::sys::WINDOWS_INSTALLER_SWITCHES
        .join(" ")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let directory = system_directory()?;

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = target.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.lpDirectory = directory.as_ptr();
    info.nShow = SW_SHOWNORMAL;

    let started = unsafe { ShellExecuteExW(&mut info) };
    let error = std::io::Error::last_os_error();
    // The installer has started (or failed to): only now may the file be changed again.
    drop(file);
    if started == 0 {
        return Err(UpdaterError::Io(format!("starting {}: {error}", path.display())));
    }
    Ok(())
}

/// Checks that the downloaded installer is signed by the same Authenticode publisher as the running program.
///
/// A running program whose own signature does not verify refuses to start anything. An unsigned developer build
/// allows any installer.
fn check_installer_signed_like_running(running: &Path, installer: &Path) -> Result<()> {
    let Some(expected) = authenticode_signer(running)? else {
        return Ok(());
    };
    let signer = authenticode_signer(installer)?;
    crate::sys::require_same_signer(installer, "the running program", Some(&expected), signer.as_ref())
}

/// The signer of a program, when its Authenticode signature verifies.
///
/// `WinVerifyTrust` checks the signature over the file and the chain of its certificate up to a root Windows trusts,
/// without asking the user anything and without checking revocation, so that a start is never held up by the
/// network. The certificate of the signer is then read from the state of that check: its subject and its issuer
/// are what two programs of the same publisher share.
pub fn authenticode_signer(path: &Path) -> Result<Option<crate::sys::AuthenticodeSigner>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{TRUST_E_NOSIGNATURE, TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN};
    use windows_sys::Win32::Security::WinTrust::{
        WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
        WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let name: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut file: WINTRUST_FILE_INFO = unsafe { std::mem::zeroed() };
    file.cbStruct = std::mem::size_of::<WINTRUST_FILE_INFO>() as u32;
    file.pcwszFilePath = name.as_ptr();

    let mut data: WINTRUST_DATA = unsafe { std::mem::zeroed() };
    data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous.pFile = &mut file;
    data.dwStateAction = WTD_STATEACTION_VERIFY;

    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, (&mut data as *mut WINTRUST_DATA).cast()) };
    let result = match status {
        0 => unsafe { signer_of_state(data.hWVTStateData) }
            .map(Some)
            .ok_or_else(|| UpdaterError::State(format!("the signer of {} cannot be read", path.display()))),
        TRUST_E_NOSIGNATURE | TRUST_E_SUBJECT_FORM_UNKNOWN | TRUST_E_PROVIDER_UNKNOWN => Ok(None),
        _ => Err(UpdaterError::State(format!(
            "the signature of {} does not verify: {}",
            path.display(),
            std::io::Error::from_raw_os_error(status)
        ))),
    };

    // The state of the check is let go of whatever the answer was.
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        WinVerifyTrust(std::ptr::null_mut(), &mut action, (&mut data as *mut WINTRUST_DATA).cast());
    }
    result
}

/// The subject and the issuer of the certificate of the first signer, from the state of a check that passed.
///
/// # Safety
///
/// `state` has to be the state of a `WinVerifyTrust` check that verified and is not closed yet.
unsafe fn signer_of_state(state: windows_sys::Win32::Foundation::HANDLE) -> Option<crate::sys::AuthenticodeSigner> {
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData,
    };

    let provider = unsafe { WTHelperProvDataFromStateData(state) };
    if provider.is_null() {
        return None;
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, 0, 0) };
    if signer.is_null() {
        return None;
    }
    // The first certificate of the chain of the signer is its own; the others are the authorities above it.
    let certificate = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
    if certificate.is_null() {
        return None;
    }
    let context = unsafe { (*certificate).pCert };
    if context.is_null() || unsafe { (*context).pCertInfo }.is_null() {
        return None;
    }
    let info = unsafe { &*(*context).pCertInfo };
    Some(crate::sys::AuthenticodeSigner {
        subject: unsafe { x500_name(&info.Subject) }?,
        issuer: unsafe { x500_name(&info.Issuer) }?,
    })
}

/// A name of a certificate as text, such as `CN=ShareX, O=ShareX, C=US`.
///
/// # Safety
///
/// `name` has to be an encoded name of a certificate that stays alive for the length of the call.
unsafe fn x500_name(name: &windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{CertNameToStrW, CERT_X500_NAME_STR, X509_ASN_ENCODING};

    // The length that is needed is asked first; it counts the zero that ends the text.
    let needed = unsafe { CertNameToStrW(X509_ASN_ENCODING, name, CERT_X500_NAME_STR, std::ptr::null_mut(), 0) };
    if needed <= 1 {
        return None;
    }
    let mut buffer = vec![0u16; needed as usize];
    let written = unsafe { CertNameToStrW(X509_ASN_ENCODING, name, CERT_X500_NAME_STR, buffer.as_mut_ptr(), needed) };
    if written <= 1 {
        return None;
    }
    buffer.truncate(written as usize - 1);
    Some(String::from_utf16_lossy(&buffer))
}

/// The System32 folder of Windows, as the wide characters Windows wants, with the zero that ends them.
fn system_directory() -> Result<Vec<u16>> {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

    let mut buffer = vec![0u16; 260];
    loop {
        let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if length == 0 {
            return Err(UpdaterError::Io(format!(
                "reading the folder of the system: {}",
                std::io::Error::last_os_error()
            )));
        }
        // A buffer that is too small is answered with the length it needs, the ending zero counted.
        if length >= buffer.len() {
            buffer = vec![0u16; length];
            continue;
        }
        buffer.truncate(length);
        buffer.push(0);
        return Ok(buffer);
    }
}

/// Exchanges two paths in one step. Only macOS can do this.
pub fn rename_swap(a: &Path, b: &Path) -> Result<()> {
    let _ = (a, b);
    Err(UpdaterError::State("only macOS can exchange two paths in one step".into()))
}

/// Whether the bundle verifies with the codesign of macOS.
pub fn macos_verify_signature(app: &Path) -> Result<()> {
    let _ = app;
    Err(UpdaterError::State("only macOS can verify the signature of a bundle".into()))
}

/// The Apple team the bundle is signed with.
pub fn macos_team_id_of(app: &Path) -> Result<Option<String>> {
    let _ = app;
    Err(UpdaterError::State("only macOS can tell the team of a bundle".into()))
}

/// Whether the bundle is notarized.
pub fn macos_verify_notarization(app: &Path) -> Result<()> {
    let _ = app;
    Err(UpdaterError::State("only macOS can tell whether a bundle is notarized".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the tests, made fresh in the temporary folder of the profile of the user.
    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("sharex-updater-acl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the folder is made");
        crate::test_support::make_private(&path);
        path
    }

    /// Changes the access list of a folder with the icacls of the system, called by its full path.
    fn icacls(path: &Path, arguments: &[&str]) {
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let status = std::process::Command::new(windows.join("System32").join("icacls.exe"))
            .arg(path)
            .args(arguments)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("icacls runs");
        assert!(status.success(), "icacls {arguments:?} failed");
    }

    #[test]
    fn a_new_folder_of_the_user_is_owned_and_private() {
        let folder = temp_dir("private");
        assert!(is_owned_by_user(&folder).expect("the owner is read"));
        assert!(!is_world_writable(&folder).expect("the access list is read"));
        assert!(is_writable_dir(&folder).expect("the folder is probed"));
        // The probe takes its file away again.
        assert_eq!(std::fs::read_dir(&folder).expect("the folder is read").count(), 0);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_folder_everybody_may_write_is_world_writable() {
        let folder = temp_dir("everyone");
        icacls(&folder, &["/grant", "*S-1-1-0:(OI)(CI)M"]);
        assert!(is_world_writable(&folder).expect("the access list is read"));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_entry_that_is_only_handed_down_does_not_count() {
        let folder = temp_dir("inherit-only");
        icacls(&folder, &["/grant", "*S-1-1-0:(OI)(CI)(IO)M"]);
        assert!(!is_world_writable(&folder).expect("the access list is read"));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_rule_of_the_access_list() {
        let user = "S-1-5-21-1-2-3-1001";
        let entry = |sid: Option<&str>, mask: u32, inherit_only: bool| AllowEntry {
            mask,
            inherit_only,
            sid: sid.map(str::to_string),
        };
        const READ: u32 = 0x0012_0089;
        const MODIFY: u32 = 0x0013_01bf;

        // The user, the system, the administrators and TrustedInstaller may write.
        let private = [
            entry(Some(user), MODIFY, false),
            entry(Some("S-1-5-18"), MODIFY, false),
            entry(Some("S-1-5-32-544"), MODIFY, false),
            entry(Some("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"), MODIFY, false),
            entry(Some("S-1-3-0"), MODIFY, false),
            entry(Some("S-1-5-32-545"), READ, false),
        ];
        assert!(!grants_write_to_others(Some(&private), user));

        // Everybody else may not, and neither may an account that cannot be read.
        for sid in [Some("S-1-1-0"), Some("S-1-5-11"), Some("S-1-5-32-545"), Some("S-1-5-21-1-2-3-1002"), None] {
            assert!(grants_write_to_others(Some(&[entry(sid, MODIFY, false)]), user), "{sid:?}");
            assert!(grants_write_to_others(Some(&[entry(sid, 0x4000_0000, false)]), user), "{sid:?}");
            assert!(grants_write_to_others(Some(&[entry(sid, 0x0004_0000, false)]), user), "{sid:?}");
            assert!(!grants_write_to_others(Some(&[entry(sid, MODIFY, true)]), user), "{sid:?}");
        }

        // A folder without an access list lets everybody in.
        assert!(grants_write_to_others(None, user));
    }

    #[test]
    fn a_program_without_a_signature_has_no_signer() {
        // The test program is built here and carries no signature.
        let program = std::env::current_exe().expect("the test program is known");
        assert_eq!(authenticode_signer(&program).expect("the signature is read"), None);

        // A file that is not a program has no signature either.
        let folder = std::env::temp_dir().join(format!("sharex-updater-authenticode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("the folder is made");
        let text = folder.join("notes.txt");
        std::fs::write(&text, b"not a program").expect("the file is written");
        assert_eq!(authenticode_signer(&text).expect("the signature is read"), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_installer_that_does_not_hash_right_is_not_started_and_not_kept_locked() {
        let folder = std::env::temp_dir().join(format!("sharex-updater-installer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("the folder is made");
        let path = folder.join("ShareX-0.3.0-setup-x64.exe");
        std::fs::write(&path, b"the installer").expect("the installer is written");

        let expected = crate::manifest::Digest::from_bytes([0; 32]);
        let error = launch_installer(&path, &expected).expect_err("the installer is not the one expected");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        // The handle is let go of when the call returns.
        std::fs::remove_file(&path).expect("the installer may be deleted again");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_installer_starts_in_the_folder_of_the_system() {
        let directory = system_directory().expect("the folder of the system is known");
        assert_eq!(directory.last(), Some(&0));
        let directory = String::from_utf16_lossy(&directory[..directory.len() - 1]);
        assert!(directory.to_ascii_lowercase().ends_with(r"\system32"), "{directory}");
    }
}
