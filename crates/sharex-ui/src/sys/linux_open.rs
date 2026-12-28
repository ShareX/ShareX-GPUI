//! The open-file and folder picker ([`crate::open_dialog`]) on Linux: the XDG desktop portal's FileChooser, which GPUI's
//! own picker asks too, set up as Avalonia's `DBusSystemDialog` sets it up: its title (`Title`, else GPUI's "Open File"
//! or "Open Folder"), its file types when any are given (the first one chosen), and its start folder. No `accept_label`
//! is sent, so the portal's own button text stays (#1046). Like GPUI's picker, it opens over the active ShareX window.
//! When the portal can't be asked, GPUI's picker opens instead, which reports what is missing.

use super::linux_portal::{any_case_filter, owner_identifier};
use crate::file_uri::file_uri_path;
use crate::open_dialog::{OpenOptions, OpenReceiver};
use ashpd::desktop::file_chooser::{FileFilter, OpenFileRequest};
use ashpd::WindowIdentifier;
use std::path::PathBuf;

pub(crate) fn prompt_for_paths(options: OpenOptions, cx: &gpui::App) -> OpenReceiver {
    let (sender, receiver) = futures_channel::oneshot::channel();
    let owner = cx.active_window();
    cx.spawn(async move |cx| {
        let parent = owner_identifier(owner, cx).await;
        let result = match ask(parent, &options).await {
            Ok(Some(uris)) => local_paths(&uris),
            Ok(None) => Ok(None),
            Err(e) => {
                log::warn!("the desktop portal's open dialog failed, using GPUI's: {e}");
                let fallback = cx.update(|cx| cx.prompt_for_paths(options.to_gpui()));
                fallback.await.unwrap_or_else(|_| Err(anyhow::anyhow!("the open dialog closed without an answer")))
            }
        };
        let _ = sender.send(result);
    })
    .detach();
    receiver
}

/// The portal's title for the picker: the C# one, else GPUI's.
fn title(options: &OpenOptions) -> &str {
    match options.title.as_deref() {
        Some(title) if !title.is_empty() => title,
        _ if options.folders => sharex_l10n::tr(sharex_l10n::ui::FileDialog_Open_folder),
        _ => sharex_l10n::tr(sharex_l10n::ui::FileDialog_Open_file),
    }
}

/// The portal's filters for the picker, the first one chosen: none for a folder picker or a file picker with no filter
/// (as Avalonia's `DBusSystemDialog` omits `filters` when `FileTypeFilter` is unset).
fn filters(options: &OpenOptions) -> Vec<FileFilter> {
    if options.folders {
        Vec::new()
    } else {
        options.file_types.iter().map(any_case_filter).collect()
    }
}

/// Asks the portal, over `parent` when there is one; the chosen URIs, or `None` when the picker was cancelled.
async fn ask(parent: Option<WindowIdentifier>, options: &OpenOptions) -> anyhow::Result<Option<Vec<String>>> {
    let filters = filters(options);
    let mut request = OpenFileRequest::default()
        .identifier(parent)
        .modal(true)
        .title(title(options))
        .multiple(options.multiple)
        .directory(options.folders);
    if !filters.is_empty() {
        request = request.current_filter(filters.first().cloned()).filters(filters);
    }
    if let Some(folder) = options.existing_start_folder() {
        request = request.current_folder(folder)?;
    }
    let response = request.send().await?;
    match response.response() {
        Ok(files) => Ok(Some(files.uris().iter().map(|u| u.as_str().to_owned()).collect())),
        Err(ashpd::Error::Response(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The local paths of the chosen URIs; one that isn't a local file is left out, as GPUI's picker leaves it out, and
/// none at all is an error.
fn local_paths(uris: &[String]) -> anyhow::Result<Option<Vec<PathBuf>>> {
    let paths: Vec<PathBuf> = uris.iter().filter_map(|uri| file_uri_path(uri)).collect();
    match (paths.is_empty(), uris.first()) {
        (true, Some(uri)) => Err(anyhow::anyhow!("the open dialog answered with a location that is not a local file: {uri}")),
        (true, None) => Ok(None),
        (false, _) => Ok(Some(paths)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_dialog::FileType;

    #[test]
    fn the_picker_has_the_c_sharp_title_else_gpuis() {
        assert_eq!(title(&OpenOptions::file().title("Select image")), "Select image");
        assert_eq!(title(&OpenOptions::file()), "Open File");
        assert_eq!(title(&OpenOptions::folder()), "Open Folder");
        assert_eq!(title(&OpenOptions::folder().title("")), "Open Folder");
    }

    #[test]
    fn a_file_picker_sends_filters_only_when_given_and_never_for_folders() {
        let images = OpenOptions::file().file_types(vec![FileType::new("Images", &["png", "jpg"]), FileType::all("All")]);
        let f = filters(&images);
        assert_eq!(f.iter().map(|f| f.label()).collect::<Vec<_>>(), ["Images", "All"]);
        assert_eq!(f[0].pattern_filters(), ["*.[pP][nN][gG]", "*.[jJ][pP][gG]"]);
        assert!(filters(&OpenOptions::file()).is_empty());
        assert!(filters(&OpenOptions::folder().file_types(vec![FileType::new("PNG", &["png"])])).is_empty());
    }

    #[test]
    fn the_chosen_uris_are_local_paths() {
        let uris = ["file:///tmp/a%20b.png".to_owned(), "https://example.com/c.png".to_owned(), "file:///tmp/d".to_owned()];
        assert_eq!(local_paths(&uris).unwrap(), Some(vec![PathBuf::from("/tmp/a b.png"), PathBuf::from("/tmp/d")]));
        assert!(local_paths(&["sftp://host/a.png".to_owned()]).is_err());
        assert_eq!(local_paths(&[]).unwrap(), None);
    }
}
