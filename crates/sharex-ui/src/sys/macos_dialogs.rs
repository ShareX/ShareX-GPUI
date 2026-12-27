//! The open-file and folder picker ([`crate::open_dialog`]) and the save dialog with file types
//! ([`crate::save_dialog`]) on macOS: AppKit's `NSOpenPanel` and `NSSavePanel`, set up as Avalonia's macOS storage
//! provider sets them up from the C# options: the title (shown as the panel's message too, since the panels have no
//! title bar), the start folder, the kind of picker, and the file types. Each opens as a sheet on the active ShareX
//! window when it's on screen, else on its own as GPUI's prompts do.
//!
//! AppKit panels have no "Save as type" choice before macOS 15: the panel takes every type's extension, the starting
//! one's first, and a name typed without an extension gets that one. From macOS 15 (`showsContentTypes`, asked for
//! only when the panel answers to it) the save panel lists the types in a Format menu as the Windows dialog does. An
//! open panel shows the files of every listed type at once; when a type lists every file, or an extension has no
//! uniform type, it shows every file rather than hide some.

use super::dialog_types::{
    existing_directory, open_extensions, panel_name, save_extensions, with_default_extension, without_doubled_extension,
};
use crate::open_dialog::{OpenOptions, OpenReceiver};
use crate::save_dialog::{initial_type, FileType, SaveReceiver};
use block2::RcBlock;
use gpui::AppContext as _;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{class, msg_send, sel, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSModalResponse, NSModalResponseOK, NSOpenPanel, NSSavePanel, NSView, NSWindow,
};
use objc2_foundation::{NSArray, NSString, NSURL};
use objc2_uniform_type_identifiers::UTType;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::path::Path;

pub(crate) fn prompt_for_paths(options: OpenOptions, cx: &gpui::App) -> OpenReceiver {
    let (sender, receiver) = futures_channel::oneshot::channel();
    let owner = cx.active_window();
    cx.spawn(async move |cx| {
        let Some(mtm) = MainThreadMarker::new() else {
            let _ = sender.send(Err(anyhow::anyhow!("macOS open dialog must run on the main thread")));
            return;
        };
        let owner = owner_window(owner, mtm, cx);
        // `openPanel` can answer nil despite its annotation in `objc2-app-kit` 0.3 (GPUI asks for it the same way);
        // `mtm` proves this runs on the AppKit main thread.
        let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![class!(NSOpenPanel), openPanel] };
        let Some(panel) = panel else {
            let _ = sender.send(Err(anyhow::anyhow!("macOS could not create the open dialog")));
            return;
        };
        set_title(&panel, options.title.as_deref());
        if let Some(url) = options.existing_start_folder().and_then(NSURL::from_directory_path) {
            panel.setDirectoryURL(Some(&url));
        }
        panel.setCanChooseFiles(!options.folders);
        panel.setCanChooseDirectories(options.folders);
        panel.setAllowsMultipleSelection(options.multiple);
        panel.setCanCreateDirectories(true);
        panel.setResolvesAliases(false);
        if let Some(types) = open_extensions(&options).and_then(|e| content_types(&e, false, None)) {
            panel.setAllowedContentTypes(&types);
        }
        let sender = Cell::new(Some(sender));
        let handler = RcBlock::new({
            let panel = panel.clone();
            move |response: NSModalResponse| {
                let Some(sender) = sender.take() else { return };
                let result = (response == NSModalResponseOK)
                    .then(|| panel.URLs().iter().filter(|url| url.isFileURL()).filter_map(|url| url.to_file_path()).collect::<Vec<_>>())
                    .filter(|paths| !paths.is_empty());
                panel.orderOut(None);
                let _ = sender.send(Ok(result));
            }
        });
        match owner {
            Some(window) => panel.beginSheetModalForWindow_completionHandler(&window, &handler),
            None => panel.beginWithCompletionHandler(&handler),
        }
    })
    .detach();
    receiver
}

pub(crate) fn prompt_for_new_path(directory: &Path, suggested_name: Option<&str>, types: &[FileType], title: Option<&str>, cx: &gpui::App) -> SaveReceiver {
    let (sender, receiver) = futures_channel::oneshot::channel();
    let directory = directory.to_path_buf();
    let suggested_name = suggested_name.map(str::to_owned);
    let types = types.to_vec();
    let title = title.map(str::to_owned);
    let owner = cx.active_window();
    cx.spawn(async move |cx| {
        let Some(mtm) = MainThreadMarker::new() else {
            let _ = sender.send(Err(anyhow::anyhow!("macOS save dialog must run on the main thread")));
            return;
        };
        let owner = owner_window(owner, mtm, cx);
        // As for the open panel: `savePanel` can answer nil despite its annotation in `objc2-app-kit` 0.3.
        let panel: Option<Retained<NSSavePanel>> = unsafe { msg_send![class!(NSSavePanel), savePanel] };
        let Some(panel) = panel else {
            let _ = sender.send(Err(anyhow::anyhow!("macOS could not create the save dialog")));
            return;
        };
        if let Some(url) = existing_directory(&directory).and_then(NSURL::from_directory_path) {
            panel.setDirectoryURL(Some(&url));
        }
        let extensions = save_extensions(&types, suggested_name.as_deref());
        let content = (!extensions.is_empty()).then(|| content_types(&extensions, true, suggested_extension(suggested_name.as_deref()))).flatten();
        if let Some(name) = suggested_name.as_deref() {
            // The panel starts on the suggested name's type, which `content_types` keeps even when it is made up.
            let dynamic = content.is_some()
                && suggested_extension(Some(name)).and_then(|e| UTType::typeWithFilenameExtension(&NSString::from_str(e))).is_some_and(|t| t.isDynamic());
            panel.setNameFieldStringValue(&NSString::from_str(panel_name(name, &extensions, dynamic)));
        }
        set_title(&panel, title.as_deref());
        panel.setCanCreateDirectories(true);
        // macOS 15 and later: the Format menu (`showsContentTypes`, gated above our macOS 13.4 deployment target),
        // and the doubled extension its panel sometimes gives back.
        let macos_15 = panel.respondsToSelector(sel!(setShowsContentTypes:));
        if let Some(content) = content {
            panel.setAllowedContentTypes(&content);
            if macos_15 {
                panel.setShowsContentTypes(true);
            }
        }
        // A name typed with another extension keeps it (the panel asks which to use), as the Windows dialog keeps it.
        panel.setAllowsOtherFileTypes(true);
        let start = types.get(initial_type(&types, suggested_name.as_deref())).cloned();
        let sender = Cell::new(Some(sender));
        let handler = RcBlock::new({
            let panel = panel.clone();
            move |response: NSModalResponse| {
                let Some(sender) = sender.take() else { return };
                let result = (response == NSModalResponseOK)
                    .then(|| panel.URL().filter(|url| url.isFileURL()).and_then(|url| url.to_file_path()))
                    .flatten()
                    .map(|path| if macos_15 { without_doubled_extension(path, &extensions) } else { path })
                    .map(|path| with_default_extension(path, start.as_ref()));
                panel.orderOut(None);
                let _ = sender.send(Ok(result));
            }
        });
        match owner {
            Some(window) => panel.beginSheetModalForWindow_completionHandler(&window, &handler),
            None => panel.beginWithCompletionHandler(&handler),
        }
    })
    .detach();
    receiver
}

/// The C# title, as Avalonia sets it: the panel's title, and its message, which is what the panel shows of it.
fn set_title(panel: &NSSavePanel, title: Option<&str>) {
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        let title = NSString::from_str(title);
        panel.setTitle(Some(&title));
        panel.setMessage(Some(&title));
    }
}

/// The uniform types of `extensions`, each once in order; `None` when one of them has none, so that the panel isn't
/// limited to fewer types than the dialog lists. For a save panel (`for_save`, with the suggested name's extension) the
/// dynamic types macOS makes up for extensions it doesn't know (`.jfif` has one) are left out when declared types
/// remain: the Format menu would list each as its bare extension beside the type it belongs to ("JPEG image",
/// "jfif"). The suggested name's own one stays, so saving `shot.jfif` doesn't ask whether to keep `.jfif`; a name typed
/// with such an extension is still kept, after the panel asks (`allowsOtherFileTypes`).
fn content_types(extensions: &[String], for_save: bool, suggested_extension: Option<&str>) -> Option<Retained<NSArray<UTType>>> {
    let mut types: Vec<Retained<UTType>> = Vec::with_capacity(extensions.len());
    let mut suggested: Vec<bool> = Vec::with_capacity(extensions.len());
    for ext in extensions {
        let ut = UTType::typeWithFilenameExtension(&NSString::from_str(ext))?;
        let is_suggested = suggested_extension.is_some_and(|s| s.eq_ignore_ascii_case(ext));
        match types.iter().position(|t| *t == ut) {
            Some(i) => suggested[i] |= is_suggested,
            None => {
                types.push(ut);
                suggested.push(is_suggested);
            }
        }
    }
    if for_save {
        let dynamic: Vec<bool> = types.iter().map(|t| t.isDynamic()).collect();
        let keep = kept_types(&dynamic, &suggested);
        types = types.into_iter().zip(keep).filter_map(|(t, keep)| keep.then_some(t)).collect();
    }
    Some(NSArray::from_retained_slice(&types))
}

/// Which of the types (given whether each is dynamic, and whether it is the suggested name's) a save panel lists: the
/// declared ones and the suggested name's, or all of them when every one is dynamic.
fn kept_types(dynamic: &[bool], suggested: &[bool]) -> Vec<bool> {
    let any_declared = dynamic.iter().any(|d| !d);
    dynamic.iter().zip(suggested).map(|(d, s)| !d || *s || !any_declared).collect()
}

/// The extension of the name a save panel suggests, without its dot.
fn suggested_extension(name: Option<&str>) -> Option<&str> {
    name.and_then(|n| std::path::Path::new(n).extension()).and_then(|e| e.to_str())
}

/// The `NSWindow` of `owner` (else AppKit's key or main window), for the panel to open as a sheet on it; `None` when
/// there is no visible unminiaturised app window free of another sheet, and the panel opens on its own. A popup
/// (the tray menu, at `NSPopUpMenuWindowLevel`) is never the owner: GPUI lets every window become main, and the
/// sheet would close with the menu, so the tray's Upload file opened nothing.
fn owner_window(owner: Option<gpui::AnyWindowHandle>, mtm: MainThreadMarker, cx: &mut gpui::AsyncApp) -> Option<Retained<NSWindow>> {
    owner
        .and_then(|w| cx.update_window(w, |_, window, _| ns_window(window, mtm)).ok().flatten())
        .filter(|w| can_host_sheet(w))
        .or_else(|| {
            let app = NSApplication::sharedApplication(mtm);
            app.keyWindow().filter(|w| can_host_sheet(w)).or_else(|| app.mainWindow().filter(|w| can_host_sheet(w)))
        })
}

fn can_host_sheet(window: &NSWindow) -> bool {
    window.isVisible()
        && !window.isMiniaturized()
        && window.attachedSheet().is_none()
        && window.canBecomeMainWindow()
        && below_popup_level(window.level())
}

/// `NSPopUpMenuWindowLevel`, where GPUI puts `WindowKind::PopUp` windows.
const POPUP_LEVEL: isize = 101;

/// Whether a window at `level` is an ordinary or floating window (a pinned main window is floating) rather than a
/// popup that closes on its own.
fn below_popup_level(level: isize) -> bool {
    level < POPUP_LEVEL
}

pub(super) fn ns_window(window: &gpui::Window, mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    ns_view(window, mtm)?.window()
}

/// The view GPUI draws `window` in.
pub(super) fn ns_view(window: &gpui::Window, _mtm: MainThreadMarker) -> Option<Retained<NSView>> {
    // `Window` has a `window_handle` of its own (GPUI's handle), so the trait's is named.
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };
    // SAFETY: `_mtm` proves this runs on the AppKit main thread, and `handle.ns_view` comes from GPUI's live `Window`
    // borrow for the duration of this call, which retains it.
    unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Normal (0) and floating (3, a pinned window) windows can hold a panel's sheet; the tray menu's popup level
    /// (101) and anything above it can't.
    #[test]
    fn a_popup_never_holds_a_panel_sheet() {
        assert!(below_popup_level(0));
        assert!(below_popup_level(3));
        assert!(!below_popup_level(101));
        assert!(!below_popup_level(1000));
    }

    /// The save panel leaves out the made-up types of unknown extensions (`.jfif`) beside declared ones, but keeps a
    /// list of only made-up types, so a custom format still gets its Format entry.
    #[test]
    fn a_save_panel_lists_declared_types() {
        assert_eq!(kept_types(&[false, true, false], &[false, false, false]), vec![true, false, true]);
        assert_eq!(kept_types(&[true, true], &[false, false]), vec![true, true]);
        assert_eq!(kept_types(&[], &[]), Vec::<bool>::new());
        // `shot.jfif`: its made-up type stays, so the panel doesn't ask whether to keep `.jfif`.
        assert_eq!(kept_types(&[false, true, false], &[false, true, false]), vec![true, true, true]);
    }

    #[test]
    fn the_suggested_extension_is_the_names() {
        assert_eq!(suggested_extension(Some("shot.jfif")), Some("jfif"));
        assert_eq!(suggested_extension(Some("shot")), None);
        assert_eq!(suggested_extension(None), None);
    }

    /// The image types: `.jfif` has only a dynamic type on macOS, so the panel lists five formats, as the dialog does.
    #[test]
    fn the_image_types_have_one_format_each() {
        let extensions: Vec<String> = crate::save_dialog::image_types().iter().flat_map(|t| t.extensions.clone()).collect();
        let types = content_types(&extensions, true, Some("png")).expect("every image extension has a type");
        assert_eq!(types.count(), 5);
        let types = content_types(&extensions, true, Some("jfif")).expect("every image extension has a type");
        assert_eq!(types.count(), 6);
    }
}
