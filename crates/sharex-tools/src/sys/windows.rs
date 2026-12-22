//! Windows: `IcmpSendEcho` (IP Helper), which .NET's `Ping` uses and which needs no administrator rights.

use crate::network_monitor::PingError;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY};

/// `Environment.NewLine`.
pub const LINE_ENDING: &str = "\r\n";

const IP_SUCCESS: u32 = 0;
const IP_REQ_TIMED_OUT: u32 = 11010;

/// Pings `host` once and returns the round trip in milliseconds.
pub fn ping(host: Ipv4Addr, timeout: Duration) -> Result<f64, PingError> {
    let data = [0x61u8; 32];
    // Room for one reply, its data and an ICMP error (the documented minimum), in u64s for the reply's alignment.
    let mut reply = vec![0u64; (size_of::<ICMP_ECHO_REPLY>() + data.len() + 8 + 8).div_ceil(8)];
    let started = Instant::now();
    // SAFETY: the handle is checked and closed; the request and reply buffers are valid for the sizes passed, and
    // the reply buffer is aligned for ICMP_ECHO_REPLY.
    let (count, error, echo) = unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE {
            return Err(PingError::Failed(std::io::Error::last_os_error().to_string()));
        }
        let count = IcmpSendEcho(
            handle,
            u32::from_ne_bytes(host.octets()),
            data.as_ptr().cast(),
            data.len() as u16,
            std::ptr::null(),
            reply.as_mut_ptr().cast(),
            (reply.len() * 8) as u32,
            timeout.as_millis().min(u128::from(u32::MAX)) as u32,
        );
        let error = GetLastError();
        let echo = std::ptr::read(reply.as_ptr().cast::<ICMP_ECHO_REPLY>());
        IcmpCloseHandle(handle);
        (count, error, echo)
    };
    let status = if count == 0 { error } else { echo.Status };
    match status {
        IP_SUCCESS if count > 0 => {
            Ok(if echo.RoundTripTime > 0 { f64::from(echo.RoundTripTime) } else { started.elapsed().as_secs_f64() * 1000.0 })
        }
        IP_REQ_TIMED_OUT => Err(PingError::TimedOut),
        status => Err(PingError::Failed(format!("IP status {status}"))),
    }
}

/// The Metadata stripper's `File.SetCreationTimeUtc` and `File.SetAttributes` after it replaced a file: the original's
/// creation time and attributes (read-only, hidden, system, archive) go back on the rewritten file.
pub fn restore_file_times_and_attributes(path: &std::path::Path, created: Option<std::time::SystemTime>, meta: &std::fs::Metadata) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{FileTimesExt, MetadataExt};
    if let Some(c) = created {
        let f = std::fs::File::options().write(true).open(path)?;
        f.set_times(std::fs::FileTimes::new().set_created(c))?;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call.
    if unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), meta.file_attributes()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// The Metadata stripper's `File.Replace(temporary, path, null, true)`: `ReplaceFileW` keeps the replaced file's
/// security descriptor, attributes and creation time. When it fails, the temporary file is copied over the original
/// and deleted, as legacy's `catch (IOException)` does.
pub fn replace_file(replacement: &std::path::Path, replaced: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_IGNORE_MERGE_ERRORS};
    let wide = |p: &std::path::Path| p.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (replaced_w, replacement_w) = (wide(replaced), wide(replacement));
    // SAFETY: both paths are NUL-terminated UTF-16 strings that outlive the call; the other pointers may be null.
    let ok = unsafe {
        ReplaceFileW(replaced_w.as_ptr(), replacement_w.as_ptr(), std::ptr::null(), REPLACEFILE_IGNORE_MERGE_ERRORS, std::ptr::null(), std::ptr::null())
    };
    if ok != 0 {
        return Ok(());
    }
    std::fs::copy(replacement, replaced)?;
    std::fs::remove_file(replacement)
}

/// The in-place metadata strippers' `new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)`: no
/// other process can open the file while its metadata is located and overwritten.
pub fn open_exclusive(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::File::options().read(true).write(true).share_mode(0).open(path)
}

/// A command for a console program (FFmpeg) that opens no console window (`CreateNoWindow = true`).
pub fn background_command(program: &std::path::Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Whether a directory entry is hidden (`FileAttributes.Hidden`), from its own metadata (not a link target's).
pub fn is_hidden(_name: &str, metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN != 0
}
