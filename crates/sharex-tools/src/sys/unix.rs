//! macOS and Linux: an ICMP datagram socket, which needs no privileges on macOS, and none on Linux when
//! `net.ipv4.ping_group_range` includes the user (the default of most distributions). Where the socket is refused,
//! the system's `ping` command, as .NET's `Ping` does.

use super::icmp;
use crate::network_monitor::PingError;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::mem::MaybeUninit;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

/// `Environment.NewLine`.
pub const LINE_ENDING: &str = "\n";

static SEQUENCE: AtomicU16 = AtomicU16::new(0);

/// Pings `host` once and returns the round trip in milliseconds.
pub fn ping(host: Ipv4Addr, timeout: Duration) -> Result<f64, PingError> {
    match Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4)) {
        Ok(socket) => ping_socket(&socket, host, timeout),
        Err(_) => ping_command(host, timeout),
    }
}

fn ping_socket(socket: &Socket, host: Ipv4Addr, timeout: Duration) -> Result<f64, PingError> {
    let failed = |e: std::io::Error| PingError::Failed(e.to_string());
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let request = icmp::echo_request(std::process::id() as u16, sequence);
    let started = Instant::now();
    socket.send_to(&request, &SockAddr::from(SocketAddrV4::new(host, 0))).map_err(failed)?;
    let deadline = started + timeout;
    let mut buffer = [MaybeUninit::<u8>::uninit(); 1500];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(PingError::TimedOut);
        }
        socket.set_read_timeout(Some(left)).map_err(failed)?;
        match socket.recv_from(&mut buffer) {
            Ok((length, from)) => {
                // SAFETY: recv_from initialised the first `length` bytes.
                let datagram = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), length) };
                if from.as_socket_ipv4().is_some_and(|a| *a.ip() == host) && icmp::is_echo_reply(datagram, sequence) {
                    return Ok(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err(PingError::TimedOut),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(failed(e)),
        }
    }
}

/// `ping -c 1`, with the reply's `time=` when it prints one, else the time the command took.
fn ping_command(host: Ipv4Addr, timeout: Duration) -> Result<f64, PingError> {
    let seconds = timeout.as_secs().max(1).to_string();
    let mut command = Command::new("ping");
    command.args(["-n", "-c", "1"]);
    // The wait for a reply is -W in seconds on Linux (iputils, BusyBox) and -t on macOS, where -W is milliseconds.
    #[cfg(target_os = "macos")]
    command.args(["-t", &seconds]);
    #[cfg(not(target_os = "macos"))]
    command.args(["-W", &seconds]);
    command.arg(host.to_string()).env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let started = Instant::now();
    let output = command.output().map_err(|e| PingError::Failed(e.to_string()))?;
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    if output.status.success() {
        return Ok(reply_time(&String::from_utf8_lossy(&output.stdout)).unwrap_or(elapsed));
    }
    // "No reply" is 1 on Linux (iputils, BusyBox) and 2 on macOS; anything else is an error the command explains.
    match output.status.code() {
        Some(1) => Err(PingError::TimedOut),
        Some(2) if cfg!(target_os = "macos") => Err(PingError::TimedOut),
        _ => Err(PingError::Failed(String::from_utf8_lossy(&output.stderr).trim().to_string())),
    }
}

/// The `time=12.3` (or `time<1`) of a reply line.
fn reply_time(output: &str) -> Option<f64> {
    let rest = &output[output.find("time")? + 4..];
    let rest = rest.strip_prefix('=').or_else(|| rest.strip_prefix('<'))?;
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::reply_time;

    #[test]
    fn reads_the_reply_time() {
        assert_eq!(reply_time("64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.3 ms\n"), Some(12.3));
        assert_eq!(reply_time("64 bytes from 127.0.0.1: seq=0 ttl=64 time<1 ms"), Some(1.0));
        assert_eq!(reply_time("PING 1.1.1.1 (1.1.1.1): 56 data bytes"), None);
    }
}

/// The Metadata stripper's `File.SetAttributes` after it replaced a file: the original's permissions. A creation time
/// cannot be set on macOS or Linux through the standard library, and .NET does not set it there either.
pub fn restore_file_times_and_attributes(path: &std::path::Path, _created: Option<std::time::SystemTime>, meta: &std::fs::Metadata) -> std::io::Result<()> {
    std::fs::set_permissions(path, meta.permissions())
}

/// The Metadata stripper's `File.Replace(temporary, path, null, true)`: a rename over the original, which .NET also
/// does outside Windows.
pub fn replace_file(replacement: &std::path::Path, replaced: &std::path::Path) -> std::io::Result<()> {
    std::fs::rename(replacement, replaced)
}

/// The in-place metadata strippers' `FileShare.None` open. Outside Windows .NET takes a non-blocking advisory lock
/// (`flock(LOCK_EX | LOCK_NB)`): a file another process holds locked fails to open, and where the file system has no
/// locks the open goes ahead. The lock lasts as long as the returned file.
pub fn open_exclusive(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::File::options().read(true).write(true).open(path)?;
    match file.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(std::io::Error::new(std::io::ErrorKind::WouldBlock, "The file is being used by another process."))
        }
        Ok(()) | Err(std::fs::TryLockError::Error(_)) => Ok(file),
    }
}

/// Whether a directory entry is hidden: .NET reports `FileAttributes.Hidden` for names that begin with a dot.
pub fn is_hidden(name: &str, _metadata: &std::fs::Metadata) -> bool {
    name.starts_with('.')
}

/// A command for a console program (FFmpeg); there is no console window to hide here.
pub fn background_command(program: &std::path::Path) -> std::process::Command {
    std::process::Command::new(program)
}
