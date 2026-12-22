//! The host's work, without the system calls: the browser's message framing (`NativeMessagingHost.Read` and
//! `Write` in `ShareX.HelpersLib`), the temp file and the order of the steps (`ShareX.NativeMessagingHost.Program`).
//!
//! A message is a 32-bit length in the system's byte order followed by that many bytes of UTF-8 JSON, in both
//! directions. The browser sends one message per start for `sendNativeMessage` and reads one reply.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The text shown when the host is started without arguments.
pub const ABOUT_TEXT: &str = "This executable is used to receive data from browser addon and send it to ShareX.";
pub const ABOUT_TITLE: &str = "ShareX NativeMessagingHost";
/// `"ShareX - " + Strings.Error`, the title `Exception.ShowError` gives its box.
pub const ERROR_TITLE: &str = "ShareX - Error";

/// The capacity reserved before a message's bytes arrive. The buffer grows with what is actually read, so a length
/// that promises more than the browser sends does not reserve it all up front.
const INITIAL_CAPACITY: usize = 64 * 1024;

/// Reads one message (`NativeMessagingHost.Read`). `None` when the length is zero or negative, as the C# host reads
/// nothing then. A stream that ends inside the length or the message is an error (`Stream.ReadExactly` throws).
/// Bytes that are not UTF-8 become U+FFFD, as `Encoding.UTF8.GetString` decodes them.
pub fn read_message(input: &mut impl Read) -> io::Result<Option<String>> {
    let mut header = [0u8; 4];
    input.read_exact(&mut header).map_err(|e| context(e, "Reading the message length from the browser failed"))?;
    // `BitConverter.ToInt32`: the system's byte order, which is what the browsers write.
    let length = i32::from_ne_bytes(header);
    if length <= 0 {
        return Ok(None);
    }
    let length = length as usize;
    let mut body = Vec::with_capacity(length.min(INITIAL_CAPACITY));
    input.take(length as u64).read_to_end(&mut body).map_err(|e| context(e, "Reading the message from the browser failed"))?;
    if body.len() < length {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("The message from the browser ended after {} of {length} bytes.", body.len())));
    }
    Ok(Some(String::from_utf8(body).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())))
}

/// Writes one message (`NativeMessagingHost.Write`): the length in the system's byte order, the UTF-8 bytes, a flush.
pub fn write_message(output: &mut impl Write, data: &str) -> io::Result<()> {
    let bytes = data.as_bytes();
    let length = i32::try_from(bytes.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "The reply to the browser is too long."))?;
    output.write_all(&length.to_ne_bytes())?;
    output.write_all(bytes)?;
    output.flush()
}

fn context(e: io::Error, what: &str) -> io::Error {
    io::Error::new(e.kind(), format!("{what}: {e}"))
}

/// What [`handle`] did with the message.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The message was empty, so nothing was written or started.
    Empty,
    /// ShareX was started with the message in this file.
    Started(PathBuf),
    /// ShareX could not be started; the file was deleted. The C# host ignores `CreateProcess`'s result too.
    NotStarted,
}

/// `Program.Main` once the browser started the host: reads the message; if there is one, echoes it back as the reply,
/// saves it to a new `.json` file in `temp_dir` and calls `start` with that file.
pub fn handle(input: &mut impl Read, output: &mut impl Write, temp_dir: &Path, start: impl FnOnce(&Path) -> bool) -> io::Result<Outcome> {
    let Some(message) = read_message(input)? else { return Ok(Outcome::Empty) };
    write_message(output, &message).map_err(|e| context(e, "Replying to the browser failed"))?;
    let file = write_temp_file(temp_dir, &message).map_err(|e| context(e, "Saving the message failed"))?;
    if start(&file) {
        Ok(Outcome::Started(file))
    } else {
        let _ = std::fs::remove_file(&file);
        Ok(Outcome::NotStarted)
    }
}

/// `FileHelpers.GetTempFilePath("json")` and `File.WriteAllText(path, input, Encoding.UTF8)`: a new file in the temp
/// folder holding the message as UTF-8 with a byte order mark. ShareX deletes it once read.
pub fn write_temp_file(temp_dir: &Path, message: &str) -> io::Result<PathBuf> {
    let (path, mut file) = create_unique(temp_dir)?;
    let written = file.write_all(b"\xEF\xBB\xBF").and_then(|()| file.write_all(message.as_bytes()));
    if let Err(e) = written {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

/// Creates a file that did not exist before (`create_new`), so an existing file is never written over. ShareX deletes
/// a message file once read only when it is named this way, directly in the temp folder (`is_host_message_file` in
/// `sharex-app`), so a change to the name is a change there too.
fn create_unique(dir: &Path) -> io::Result<(PathBuf, File)> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut last = io::Error::new(io::ErrorKind::AlreadyExists, "no free temp file name");
    for attempt in 0..100u32 {
        let path = dir.join(format!("sharex-native-messaging-{}-{nanos:x}-{attempt}.json", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// ShareX's executable, in the host's folder (`FileHelpers.GetAbsolutePath("ShareX.exe")`).
///
/// With slots the host starts the launcher and not the copy of the program in a slot: the launcher is the one that
/// knows which version is the good one, and starting a copy of the program would run a second ShareX beside the one
/// that is running.
pub fn sharex_path(host: &Path) -> PathBuf {
    let launcher = host.with_file_name(format!("sharex-launcher{}", std::env::consts::EXE_SUFFIX));
    if launcher.is_file() {
        return launcher;
    }
    host.with_file_name(format!("sharex{}", std::env::consts::EXE_SUFFIX))
}

/// The host as the browser starts it.
pub fn run(input: &mut impl Read, output: &mut impl Write) -> io::Result<()> {
    let sharex = sharex_path(&std::env::current_exe()?);
    handle(input, output, &std::env::temp_dir(), |file| crate::sys::start_sharex(&sharex, file)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn framed(body: &[u8]) -> Vec<u8> {
        let mut v = (body.len() as i32).to_ne_bytes().to_vec();
        v.extend_from_slice(body);
        v
    }

    fn temp_dir(test: &str) -> PathBuf {
        sharex_test_support::temp_dir(format!("nmh-{test}"))
    }

    #[test]
    fn a_message_is_read_after_its_length_in_the_systems_byte_order() {
        let body = br#"{"Action":1,"URL":"https://example.com/a.png"}"#;
        let mut input = Cursor::new(framed(body));
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some(std::str::from_utf8(body).unwrap()));
        // Only the one message is read; anything after it stays in the stream.
        let mut input = Cursor::new([framed(b"\"a\""), framed(b"\"b\"")].concat());
        assert_eq!(read_message(&mut input).unwrap().as_deref(), Some("\"a\""));
        assert_eq!(input.position(), 7);
    }

    #[test]
    fn a_zero_or_negative_length_reads_nothing() {
        assert_eq!(read_message(&mut Cursor::new(0i32.to_ne_bytes())).unwrap(), None);
        assert_eq!(read_message(&mut Cursor::new((-1i32).to_ne_bytes())).unwrap(), None);
        // 0xFFFFFFFF and every length from 2^31 up are negative as an `int`.
        assert_eq!(read_message(&mut Cursor::new([i32::MIN.to_ne_bytes(), *b"rest"].concat())).unwrap(), None);
    }

    #[test]
    fn a_stream_that_ends_early_is_an_error() {
        for input in [Vec::new(), vec![5, 0]] {
            let e = read_message(&mut Cursor::new(input)).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        }
        let mut short = 10i32.to_ne_bytes().to_vec();
        short.extend_from_slice(b"abc");
        let e = read_message(&mut Cursor::new(short)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        assert!(e.to_string().contains("3 of 10"), "{e}");
    }

    #[test]
    fn a_length_promising_more_than_arrives_does_not_reserve_it() {
        // i32::MAX bytes promised, 3 sent: an error, without a 2 GB allocation first.
        let mut input = i32::MAX.to_ne_bytes().to_vec();
        input.extend_from_slice(b"abc");
        assert_eq!(read_message(&mut Cursor::new(input)).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn bytes_that_are_not_utf8_become_replacement_characters() {
        assert_eq!(read_message(&mut Cursor::new(framed(b"a\xFFb"))).unwrap().as_deref(), Some("a\u{FFFD}b"));
    }

    #[test]
    fn a_reply_is_its_length_then_its_utf8_bytes() {
        let mut out = Vec::new();
        write_message(&mut out, "é\"x\"").unwrap();
        assert_eq!(out, framed("é\"x\"".as_bytes()));
        let mut out = Vec::new();
        write_message(&mut out, "").unwrap();
        assert_eq!(out, 0i32.to_ne_bytes());
    }

    #[test]
    fn the_message_is_echoed_saved_with_a_bom_and_handed_to_sharex() {
        let dir = temp_dir("handle");
        let message = r#"{"Action":4,"Text":"héllo"}"#;
        let mut output = Vec::new();
        let mut started = None;
        let outcome = handle(&mut Cursor::new(framed(message.as_bytes())), &mut output, &dir, |file| {
            started = Some(file.to_path_buf());
            true
        })
        .unwrap();
        let Outcome::Started(file) = outcome else { panic!("{outcome:?}") };
        assert_eq!(started.as_deref(), Some(file.as_path()));
        assert_eq!(output, framed(message.as_bytes()));
        assert_eq!(file.parent(), Some(dir.as_path()));
        assert!(file.extension().is_some_and(|e| e == "json"), "{}", file.display());
        assert_eq!(std::fs::read(&file).unwrap(), [b"\xEF\xBB\xBF".as_slice(), message.as_bytes()].concat());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nothing_is_echoed_or_started_for_an_empty_message() {
        let dir = temp_dir("empty");
        let mut output = Vec::new();
        let outcome = handle(&mut Cursor::new(0i32.to_ne_bytes()), &mut output, &dir, |_| panic!("started")).unwrap();
        assert_eq!(outcome, Outcome::Empty);
        assert!(output.is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_message_starts_nothing_and_leaves_no_file() {
        let dir = temp_dir("broken");
        let mut output = Vec::new();
        assert!(handle(&mut Cursor::new(vec![9, 0, 0, 0, b'x']), &mut output, &dir, |_| panic!("started")).is_err());
        assert!(output.is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_is_deleted_when_sharex_cannot_be_started() {
        let dir = temp_dir("not-started");
        let outcome = handle(&mut Cursor::new(framed(b"{}")), &mut Vec::new(), &dir, |_| false).unwrap();
        assert_eq!(outcome, Outcome::NotStarted);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reply_that_cannot_be_written_starts_nothing() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let dir = temp_dir("closed");
        let e = handle(&mut Cursor::new(framed(b"{}")), &mut Closed, &dir, |_| panic!("started")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_files_never_replace_each_other() {
        let dir = temp_dir("unique");
        let a = write_temp_file(&dir, "a").unwrap();
        let b = write_temp_file(&dir, "b").unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).unwrap(), b"\xEF\xBB\xBFa");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sharex_is_started_from_the_hosts_folder() {
        let host = Path::new("C:/Program Files/ShareX/sharex-native-messaging-host.exe");
        assert_eq!(sharex_path(host), Path::new("C:/Program Files/ShareX").join(format!("sharex{}", std::env::consts::EXE_SUFFIX)));
    }

    #[test]
    fn the_launcher_next_to_the_host_is_started_when_it_is_there() {
        let dir = temp_dir("launcher");
        let host = dir.join(format!("sharex-native-messaging-host{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&host, b"").expect("the host is written");

        // Without the launcher the program itself is started.
        assert_eq!(sharex_path(&host), dir.join(format!("sharex{}", std::env::consts::EXE_SUFFIX)));

        // With the launcher next to it the launcher is started: it is the one that knows which version is good.
        let launcher = dir.join(format!("sharex-launcher{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&launcher, b"").expect("the launcher is written");
        assert_eq!(sharex_path(&host), launcher);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The manifests the Integration page registers: the C# app's, naming this host.
    #[test]
    fn the_manifests_name_this_host_and_the_sharex_extensions() {
        let read = |name: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(name)).unwrap()).unwrap()
        };
        let chrome = read("host-manifest-chrome.json");
        assert_eq!(
            chrome,
            serde_json::json!({
                "name": "com.getsharex.sharex",
                "description": "ShareX",
                "path": "sharex-native-messaging-host.exe",
                "type": "stdio",
                "allowed_origins": ["chrome-extension://nlkoigbdolhchiicbonbihbphgamnaoc/"]
            })
        );
        let firefox = read("host-manifest-firefox.json");
        assert_eq!(
            firefox,
            serde_json::json!({
                "name": "ShareX",
                "description": "ShareX",
                "path": "sharex-native-messaging-host.exe",
                "type": "stdio",
                "allowed_extensions": ["firefox@getsharex.com"]
            })
        );
        // The path is this binary's file name on Windows, relative to the manifest's folder.
        assert_eq!(chrome["path"], format!("{}.exe", env!("CARGO_PKG_NAME")));
    }
}
