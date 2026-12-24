//! Windows: a named pipe `\\.\pipe\ShareX-<session>-<key>`. The first instance creates it with
//! `FILE_FLAG_FIRST_PIPE_INSTANCE`, which is the instance lock: nobody else can create the name while it exists, and the
//! system removes it when the process dies, so there is no stale state. The pipe's DACL grants access to the current user's
//! SID only and remote clients are rejected. The client opens it with `SECURITY_IDENTIFICATION` (the server can learn who
//! it is but cannot act as it) and, once connected, checks that the server process runs as the same user, so a squatter
//! that got the name first is not given the arguments.

use crate::Location;
use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::{GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT};
use windows_sys::Win32::System::IO::CancelIoEx;
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

/// There is no directory: the pipe namespace is global.
pub fn default_dir() -> io::Result<PathBuf> {
    Ok(PathBuf::new())
}

/// Who the channel belongs to: the user's SID.
pub fn user_id() -> String {
    user_sid().unwrap_or_default()
}

fn session_id() -> u32 {
    let mut session = 0u32;
    // SAFETY: a plain query of the current process.
    unsafe {
        if ProcessIdToSessionId(GetCurrentProcessId(), &mut session) == 0 {
            return 0;
        }
    }
    session
}

fn pipe_name(loc: &Location) -> Vec<u16> {
    format!("\\\\.\\pipe\\ShareX-{}-{}", session_id(), loc.key).encode_utf16().chain([0]).collect()
}

/// The user SID, as text, of the process with this handle (`S-1-5-21-...`).
fn process_sid(process: HANDLE) -> io::Result<String> {
    // SAFETY: plain Win32 calls with buffers sized by the API's own answer; every handle and allocation is released.
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
        let mut buffer = vec![0u8; needed as usize];
        let ok = GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed);
        let error = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(error);
        }
        let user = std::ptr::read_unaligned(buffer.as_ptr() as *const TOKEN_USER);
        let mut text: *mut u16 = null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

/// The current user's SID as text.
fn user_sid() -> io::Result<String> {
    static SID: OnceLock<String> = OnceLock::new();
    if let Some(sid) = SID.get() {
        return Ok(sid.clone());
    }
    // SAFETY: the pseudo handle of the current process needs no closing.
    let sid = process_sid(unsafe { GetCurrentProcess() })?;
    Ok(SID.get_or_init(|| sid).clone())
}

/// Creates one instance of the pipe, reachable by the current user only.
fn create_instance(name: &[u16], first: bool) -> io::Result<File> {
    let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})", user_sid()?).encode_utf16().chain([0]).collect();
    // SAFETY: the descriptor is allocated by the call, used only for the creation and freed after it.
    unsafe {
        let mut descriptor: *mut c_void = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
        let open_mode = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let handle = CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            &attributes,
        );
        let error = io::Error::last_os_error();
        LocalFree(descriptor);
        if handle == INVALID_HANDLE_VALUE {
            return Err(error);
        }
        Ok(File::from_raw_handle(handle as RawHandle))
    }
}

pub struct Listener {
    name: Vec<u16>,
    /// The instance waiting for the next client; `None` after a failure to create it, which the next `accept` retries.
    next: Option<File>,
}

impl Listener {
    /// Becomes the first instance by creating the first pipe instance. `Ok(None)` when the name is taken (a running instance,
    /// or somebody else squatting on it: `connect` tells which by checking who serves it).
    pub fn bind(loc: &Location) -> io::Result<Option<Listener>> {
        let name = pipe_name(loc);
        match create_instance(&name, true) {
            Ok(next) => Ok(Some(Listener { name, next: Some(next) })),
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        if self.next.is_none() {
            self.next = Some(create_instance(&self.name, false)?);
        }
        let waiting = self.next.as_ref().expect("just created");
        // SAFETY: the handle belongs to `waiting`, which is alive; no OVERLAPPED, so the call blocks.
        let connected = unsafe { ConnectNamedPipe(waiting.as_raw_handle() as HANDLE, null_mut()) };
        if connected == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
            let error = io::Error::last_os_error();
            // This instance is no good any more; the next call makes a new one.
            self.next = None;
            return Err(error);
        }
        let client = self.next.take().expect("connected");
        // A failure here is not the client's: it is handed over, and the next `accept` tries again.
        self.next = create_instance(&self.name, false).map_err(|e| log::warn!("single instance: cannot create the next pipe instance: {e}")).ok();
        Ok(Stream::new(client))
    }
}

/// Connects to the running instance and checks that its server runs as the current user.
pub fn connect(loc: &Location) -> io::Result<Stream> {
    let name = pipe_name(loc);
    // SAFETY: `name` is NUL terminated; the handle is wrapped into a `File` that closes it.
    let file = unsafe {
        let handle = CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                // Every instance is serving someone: not ready, so callers try again shortly (`WouldBlock`, as Unix
                // reports a socket that is not ready). `ConnectionRefused` made `send` say ShareX was not running.
                Some(code) if code == ERROR_PIPE_BUSY as i32 => io::Error::from(io::ErrorKind::WouldBlock),
                // The pipe exists and is not ours to open: not our instance.
                Some(code) if code == ERROR_ACCESS_DENIED as i32 => io::Error::new(io::ErrorKind::PermissionDenied, "access to the pipe is denied"),
                _ => e,
            });
        }
        File::from_raw_handle(handle as RawHandle)
    };
    let server = verify_server(&file)?;
    // Only the foreground process may bring a window to the front; the windows of others flash in the taskbar. This
    // process was usually started by the foreground one (Explorer, say), so it hands that right on to the running
    // ShareX, whose window opens for it (`AllowFirstInstanceToSetForeground`). Without the right to give, it fails.
    unsafe { AllowSetForegroundWindow(server) };
    Ok(Stream::new(file))
}

/// The process that serves the pipe, refused when it belongs to another user.
fn verify_server(pipe: &File) -> io::Result<u32> {
    let denied = |message: String| io::Error::new(io::ErrorKind::PermissionDenied, message);
    let mut pid = 0u32;
    // SAFETY: the handle is the open pipe; the process handle is closed before returning.
    let server = unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle() as HANDLE, &mut pid) == 0 {
            return Err(denied(format!("cannot tell who serves the pipe: {}", io::Error::last_os_error())));
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(denied(format!("cannot open the process {pid} that serves the pipe: {}", io::Error::last_os_error())));
        }
        let sid = process_sid(process);
        CloseHandle(process);
        sid
    };
    match server {
        Ok(sid) if user_sid().is_ok_and(|ours| ours == sid) => Ok(pid),
        Ok(sid) => Err(denied(format!("the pipe is served by another user ({sid})"))),
        Err(e) => Err(denied(format!("cannot tell which user serves the pipe: {e}"))),
    }
}

pub struct Stream {
    file: Arc<File>,
    /// Ends the watchdog when the stream is dropped.
    watchdog: Option<mpsc::Sender<()>>,
}

impl Stream {
    fn new(file: File) -> Stream {
        Stream { file: Arc::new(file), watchdog: None }
    }

    /// A pipe read cannot time out by itself: the first call starts a watchdog that, once the time is up (the deadline of
    /// the exchange as a whole), cancels the stream's I/O again and again until the stream is dropped, so no read or write
    /// can block past it.
    pub fn set_timeout(&mut self, timeout: Duration) -> io::Result<()> {
        if self.watchdog.is_some() {
            return Ok(());
        }
        let (stop, stopped) = mpsc::channel::<()>();
        self.watchdog = Some(stop);
        // The watchdog holds the file too, so the handle it cancels on cannot be closed and reused meanwhile.
        let file = self.file.clone();
        std::thread::Builder::new().name("single-instance-watchdog".into()).spawn(move || {
            let mut wait = timeout;
            // Dropping the stream drops the sender, which ends the wait at once.
            while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(wait) {
                // SAFETY: the handle is open as long as `file` is.
                unsafe {
                    CancelIoEx(file.as_raw_handle() as HANDLE, null());
                }
                wait = Duration::from_millis(50);
            }
        })?;
        Ok(())
    }

    /// The server's end of an exchange: waits (within the deadline) for the client to close after reading the reply, then
    /// closes. Closing first could drop the reply; `FlushFileBuffers` would wait without a limit.
    pub fn finish(mut self) {
        let _ = self.set_timeout(crate::TIMEOUT);
        let mut buf = [0u8; 256];
        loop {
            match (&*self.file).read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    }
}

/// Nothing to clean up: the system removes the pipe with its last handle.
pub struct Cleanup;

impl Listener {
    pub fn cleanup(&self) -> Cleanup {
        Cleanup
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.file).read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.file).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One argument of a command line as Windows programs read it (`CommandLineToArgvW`): in quotes when it is empty or
/// holds white space or a quote, with a backslash before every quote in it and before the backslashes in front of one.
fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        return argument.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in argument.chars() {
        if c == '"' {
            out.push_str(&"\\".repeat(backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        out.push(c);
    }
    out.push_str(&"\\".repeat(backslashes));
    out.push('"');
    out
}

/// Starts `exe` with `args` (`ShellExecute`), with the `runas` verb when `as_admin` (the elevation prompt).
pub fn start_process(exe: &std::path::Path, args: &[String], as_admin: bool) -> io::Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let params = args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
    let verb = wide(if as_admin { "runas" } else { "open" });
    let file = wide(&exe.to_string_lossy());
    let params = wide(&params);
    let result = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), params.as_ptr(), null(), SW_SHOWNORMAL) };
    // Anything above 32 is success.
    if result as isize > 32 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Waits up to `timeout` for process `pid` to exit (`-restart-after`).
pub fn wait_for_exit(pid: u32, timeout: Duration) {
    use windows_sys::Win32::System::Threading::{PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return;
        }
        WaitForSingleObject(process, timeout.as_millis().min(u32::MAX as u128) as u32);
        CloseHandle(process);
    }
}

/// The Rust app's mutex, the installer's `MyAppMutex`. It differs from the C# app's (`ApplicationInfo.MutexName`): the C#
/// app takes its own mutex to decide whether it is the first C# instance, so sharing it would make a C# ShareX started next
/// to the Rust one forward its arguments to a pipe that the Rust app does not listen on.
pub const APP_MUTEX_NAME: &str = "7BCB0962-F856-4D12-9CBA-C6844B669DD2";

/// Creates the app mutex and keeps it until the process exits, so the installer's `AppMutex` and `CheckForMutexes`
/// find a running Rust ShareX. Single instance itself is the named pipe; this mutex only tells others that ShareX runs.
pub fn hold_app_mutex() {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = APP_MUTEX_NAME.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    // Never closed: the system closes it when the process exits.
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if handle.is_null() {
        log::warn!("cannot create the app mutex: {}", io::Error::last_os_error());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

    #[test]
    fn an_argument_reads_back_as_it_was() {
        assert_eq!(quote("-silent"), "-silent");
        assert_eq!(quote(""), r#""""#);
        assert_eq!(quote(r"C:\shots\a.png"), r"C:\shots\a.png");
        // A backslash before the closing quote would make it part of the argument.
        assert_eq!(quote(r"C:\my shots\"), r#""C:\my shots\\""#);
        assert_eq!(quote(r#"a\"b"#), r#""a\\\"b""#);
    }

    #[test]
    fn the_app_mutex_exists_while_the_app_runs() {
        hold_app_mutex();
        let name = APP_MUTEX_NAME.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
        assert!(!handle.is_null(), "the installer's CheckForMutexes would not find it");
        unsafe { CloseHandle(handle) };
    }
}
