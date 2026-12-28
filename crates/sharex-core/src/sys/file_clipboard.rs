//! Putting files on the Linux clipboard so that every file manager pastes them. arboard offers the list as
//! `text/uri-list` alone, which Dolphin and new versions of GNOME's Files read; Nemo, Caja, Thunar and older versions of
//! Files paste only `x-special/gnome-copied-files`.

use anyhow::{Context as _, Result, ensure};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use x11rb::connection::{Connection, RequestConnection as _};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const URI_LIST: &str = "text/uri-list";
const COPIED_FILES: &str = "x-special/gnome-copied-files";

/// The two forms of a list of files.
#[derive(Clone)]
struct Files {
    uri_list: Vec<u8>,
    copied_files: Vec<u8>,
}

impl Files {
    fn of(paths: &[&Path]) -> Result<Self> {
        let uris: Vec<String> = paths.iter().filter_map(|path| path.canonicalize().ok()).map(|path| file_uri(&path)).collect();
        ensure!(!uris.is_empty(), "none of the files is there");
        Ok(Self { uri_list: uris.join("\r\n").into_bytes(), copied_files: format!("copy\n{}", uris.join("\n")).into_bytes() })
    }
}

/// `file://` and the path, with every byte but the plainest as `%XX`.
pub(super) fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// Puts the files that exist of `paths` on the clipboard: through the data-control protocol on Wayland, else, also where
/// the compositor lacks it, as an X client.
pub fn copy_files(paths: &[&Path]) -> Result<()> {
    let files = Files::of(paths)?;
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        match copy_on_wayland(&files) {
            Ok(()) => return Ok(()),
            Err(e) => log::debug!("the files can't be copied through data-control: {e}"),
        }
    }
    copy_on_x11(None, files)
}

fn copy_on_wayland(files: &Files) -> Result<(), wl_clipboard_rs::copy::Error> {
    use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};
    let source = |bytes: &[u8], mime: &str| MimeSource { source: Source::Bytes(bytes.into()), mime_type: MimeType::Specific(mime.into()) };
    Options::new().copy_multi(vec![source(&files.uri_list, URI_LIST), source(&files.copied_files, COPIED_FILES)])
}

/// Takes the X server's clipboard with `files` and serves them from a thread until another program, or ShareX's next copy,
/// takes it.
fn copy_on_x11(display: Option<&str>, files: Files) -> Result<()> {
    let (connection, screen) = x11rb::connect(display)?;
    // Longer lists would have to be handed over in parts.
    ensure!(files.uri_list.len().max(files.copied_files.len()) + 1024 < connection.maximum_request_bytes(), "too many files");
    let screen = &connection.setup().roots[screen];
    let window = connection.generate_id()?;
    let depth = x11rb::COPY_DEPTH_FROM_PARENT;
    connection.create_window(depth, window, screen.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, x11rb::COPY_FROM_PARENT, &CreateWindowAux::new())?.check()?;
    let atoms = Atoms::new(&connection)?;
    connection.set_selection_owner(window, atoms.clipboard, x11rb::CURRENT_TIME)?.check()?;
    ensure!(connection.get_selection_owner(atoms.clipboard)?.reply()?.owner == window, "another program has the clipboard");
    std::thread::Builder::new()
        .name("sharex-file-clipboard".into())
        .spawn(move || {
            if let Err(e) = serve(&connection, &atoms, &files) {
                log::debug!("the copied files are no longer served: {e:#}");
            }
        })
        .context("starting the clipboard thread")?;
    Ok(())
}

struct Atoms {
    clipboard: u32,
    targets: u32,
    uri_list: u32,
    copied_files: u32,
}

impl Atoms {
    fn new(connection: &RustConnection) -> Result<Self> {
        let atom = |name: &str| -> Result<u32> { Ok(connection.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        Ok(Self { clipboard: atom("CLIPBOARD")?, targets: atom("TARGETS")?, uri_list: atom(URI_LIST)?, copied_files: atom(COPIED_FILES)? })
    }
}

fn serve(connection: &RustConnection, atoms: &Atoms, files: &Files) -> Result<()> {
    loop {
        match connection.wait_for_event()? {
            Event::SelectionRequest(request) => answer(connection, atoms, files, &request)?,
            Event::SelectionClear(cleared) if cleared.selection == atoms.clipboard => return Ok(()),
            _ => {}
        }
    }
}

/// Gives a program what it asks for, or says that it isn't there (ICCCM 2.2).
fn answer(connection: &RustConnection, atoms: &Atoms, files: &Files, request: &SelectionRequestEvent) -> Result<()> {
    // Old clients name no property and mean the target's name.
    let property = if request.property == x11rb::NONE { request.target } else { request.property };
    let (to, target) = (request.requestor, request.target);
    let given = if target == atoms.targets {
        connection.change_property32(PropMode::REPLACE, to, property, AtomEnum::ATOM, &[atoms.targets, atoms.uri_list, atoms.copied_files])?;
        true
    } else if let Some(bytes) = [(atoms.uri_list, &files.uri_list), (atoms.copied_files, &files.copied_files)].into_iter().find(|(a, _)| *a == target).map(|(_, b)| b) {
        connection.change_property8(PropMode::REPLACE, to, property, target, bytes)?;
        true
    } else {
        false
    };
    let event = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: request.time,
        requestor: to,
        selection: request.selection,
        target,
        property: if given { property } else { x11rb::NONE },
    };
    connection.send_event(false, to, EventMask::NO_EVENT, event)?;
    connection.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_a_uri_of_plain_characters() {
        assert_eq!(file_uri(Path::new("/home/me/Shot 1 (é).png")), "file:///home/me/Shot%201%20%28%C3%A9%29.png");
    }

    #[test]
    fn both_forms_list_the_files_that_are_there() {
        let dir = sharex_test_support::temp_dir("file-clipboard").canonicalize().unwrap();
        let (a, b) = (dir.join("a.png"), dir.join("b c.png"));
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let files = Files::of(&[&a, &dir.join("gone.png"), &b]).unwrap();
        let (a, b) = (file_uri(&a), file_uri(&b));
        assert_eq!(files.uri_list, format!("{a}\r\n{b}").into_bytes());
        assert_eq!(files.copied_files, format!("copy\n{a}\n{b}").into_bytes());
        assert!(Files::of(&[&dir.join("gone.png")]).is_err());
    }

    /// What a program that pastes gets of `target`.
    fn paste(connection: &RustConnection, window: u32, target: &str) -> Option<Vec<u8>> {
        let atom = |name: &str| connection.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let (clipboard, target, property) = (atom("CLIPBOARD"), atom(target), atom("PASTED"));
        connection.convert_selection(window, clipboard, target, property, x11rb::CURRENT_TIME).unwrap().check().unwrap();
        loop {
            if let Event::SelectionNotify(notify) = connection.wait_for_event().unwrap() {
                if notify.property == x11rb::NONE {
                    return None;
                }
                return Some(connection.get_property(true, window, property, AtomEnum::ANY, 0, u32::MAX / 4).unwrap().reply().unwrap().value);
            }
        }
    }

    #[test]
    fn a_program_on_x11_pastes_either_form_until_the_next_copy() {
        let Some(server) = sharex_test_support::Xvfb::start() else { return };
        let list = |name: &str| Files { uri_list: format!("file:///{name}").into_bytes(), copied_files: format!("copy\nfile:///{name}").into_bytes() };
        copy_on_x11(Some(&server.display), list("first")).unwrap();
        let (connection, screen) = x11rb::connect(Some(&server.display)).unwrap();
        let root = connection.setup().roots[screen].root;
        let window = connection.generate_id().unwrap();
        connection.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new()).unwrap().check().unwrap();
        assert_eq!(paste(&connection, window, "TARGETS").unwrap().len(), 3 * 4);
        assert_eq!(paste(&connection, window, URI_LIST).unwrap(), b"file:///first");
        assert_eq!(paste(&connection, window, COPIED_FILES).unwrap(), b"copy\nfile:///first");
        assert_eq!(paste(&connection, window, "UTF8_STRING"), None);
        copy_on_x11(Some(&server.display), list("second")).unwrap();
        assert_eq!(paste(&connection, window, COPIED_FILES).unwrap(), b"copy\nfile:///second");
    }
}
