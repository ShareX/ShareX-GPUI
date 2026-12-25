//! What the launcher needs from Windows: the narrow DLL search path and the start of the program.

use sharex_updater::error::{Result, UpdaterError};
use std::path::{Path, PathBuf};

/// Narrows the folders a DLL may be loaded from.
///
/// `SetDefaultDllDirectories` is called before anything else happens: from then on a DLL is only loaded from
/// System32 or from the folder of the program itself, and not from the folder the launcher was started in, nor
/// from a folder of the PATH. The standard library does not do this, so the launcher has to.
pub fn restrict_dll_search_path() {
    use windows_sys::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR);
    }
}

/// Starts the program of the slot and waits for it.
///
/// The path of the program is absolute and is given to `CreateProcessW` as the program to run, so that the
/// program of the slot is the one that runs and not another program of the same name in the PATH or in the
/// folder the launcher was started in. The child starts in `folder`, and finds its own libraries next to its program.
///
/// The launcher waits for the program instead of returning at once, because it has to know whether the program
/// started well: a program that ended well makes its slot the active one.
pub fn run(program: &Path, arguments: &[String], folder: &Path, environment: &[(String, String)]) -> Result<i32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, TRUE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, GetExitCodeProcess, GetStartupInfoW, WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT,
        INFINITE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    };

    let application: Vec<u16> = program.as_os_str().encode_wide().chain(std::iter::once(0)).collect();

    // The command line starts with the program in quotes, so that a path with spaces is one program and not
    // several arguments.
    let mut command: Vec<u16> = Vec::new();
    command.push(u16::from(b'"'));
    command.extend(program.as_os_str().encode_wide());
    command.push(u16::from(b'"'));
    for argument in arguments {
        command.push(u16::from(b' '));
        command.extend(quote(argument));
    }
    command.push(0);

    let block = environment_block(environment);
    let current = wide(folder);

    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    // The output of ShareX goes where the launcher was told to send its own (a script that reads what a command of
    // ShareX prints), so the handles are inherited, and the ones the caller named are named again.
    let mut own: STARTUPINFOW = unsafe { std::mem::zeroed() };
    unsafe { GetStartupInfoW(&mut own) };
    if own.dwFlags & STARTF_USESTDHANDLES != 0 {
        startup.dwFlags = STARTF_USESTDHANDLES;
        startup.hStdInput = own.hStdInput;
        startup.hStdOutput = own.hStdOutput;
        startup.hStdError = own.hStdError;
    }
    let mut information: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    let started = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            TRUE,
            CREATE_UNICODE_ENVIRONMENT,
            block.as_ptr() as *const std::ffi::c_void,
            current.as_ptr(),
            &startup,
            &mut information,
        )
    };
    if started == 0 {
        return Err(UpdaterError::Io(format!(
            "starting {}: {}",
            program.display(),
            std::io::Error::last_os_error()
        )));
    }

    unsafe {
        let waited = WaitForSingleObject(information.hProcess, INFINITE);
        let mut code: u32 = 0;
        if waited != WAIT_OBJECT_0 || GetExitCodeProcess(information.hProcess, &mut code) == 0 {
            code = 1;
        }
        CloseHandle(information.hThread);
        CloseHandle(information.hProcess);
        Ok(code as i32)
    }
}

/// Checks that the program of the slot is signed by the publisher that signed the launcher.
///
/// A launcher whose own signature does not verify refuses to start anything: it was changed after it was signed.
/// A program whose signature does not verify is refused the same way.
pub fn check_signed_like_launcher(launcher: &Path, program: &Path) -> Result<()> {
    let Some(expected) = sharex_updater::sys::authenticode_signer(launcher)? else {
        return Ok(());
    };
    let signer = sharex_updater::sys::authenticode_signer(program)?;
    super::require_same_signer(program, Some(&expected), signer.as_ref())
}

/// The root of the slots is next to the launcher on Windows.
pub fn default_slot_root(_launcher: &Path) -> Option<PathBuf> {
    None
}

/// The environment of the child, as the block of names and values that Windows wants.
///
/// The block of a program with wide characters is sorted by name, and a name that is there already is replaced
/// whatever it was written as: the names of Windows are not case sensitive.
fn environment_block(overrides: &[(String, String)]) -> Vec<u16> {
    let mut variables: Vec<(String, String)> = std::env::vars_os()
        .map(|(name, value)| (name.to_string_lossy().into_owned(), value.to_string_lossy().into_owned()))
        .collect();
    for (name, value) in overrides {
        variables.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        variables.push((name.clone(), value.clone()));
    }
    variables.sort_by_key(|a| a.0.to_lowercase());

    let mut block: Vec<u16> = Vec::new();
    for (name, value) in variables {
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

/// One argument of the command line, in the form Windows reads.
///
/// The argument is in quotes, and the backslashes before a quote are doubled, so that the argument is one
/// argument and not two.
fn quote(argument: &str) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::new();
    out.push(u16::from(b'"'));
    let mut backslashes = 0usize;
    for character in argument.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..backslashes * 2 + 1 {
                    out.push(u16::from(b'\\'));
                }
                backslashes = 0;
                out.push(u16::from(b'"'));
            }
            _ => {
                for _ in 0..backslashes {
                    out.push(u16::from(b'\\'));
                }
                backslashes = 0;
                let mut buffer = [0u16; 2];
                out.extend_from_slice(character.encode_utf16(&mut buffer));
            }
        }
    }
    for _ in 0..backslashes * 2 {
        out.push(u16::from(b'\\'));
    }
    out.push(u16::from(b'"'));
    out
}

/// The bytes of a path, as the wide characters Windows wants, with the zero that ends them.
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}
