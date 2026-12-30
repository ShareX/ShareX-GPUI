//! The save dialog with file types ([`crate::save_dialog`]) on Linux: the XDG desktop portal's FileChooser, which GPUI's
//! own save prompt asks too, with a filter for each type, starting on the suggested name's. A name typed without an
//! extension gets the starting type's: the portal's answer doesn't say which type was chosen. Like GPUI's prompt, it
//! opens over the active ShareX window, with the caller's title or else "Save File" as GPUI's has. When the portal can't
//! be asked, GPUI's prompt opens instead, which reports what is missing.

use super::dialog_types::{existing_directory, with_default_extension};
use super::linux_portal::{filter, owner_identifier};
use crate::file_uri::file_uri_path;
use crate::save_dialog::{initial_type, FileType, SaveReceiver};
use ashpd::desktop::file_chooser::{FileFilter, SaveFileRequest};
use ashpd::WindowIdentifier;
use std::path::Path;

pub(crate) fn prompt_for_new_path(directory: &Path, suggested_name: Option<&str>, types: &[FileType], title: Option<&str>, cx: &gpui::App) -> SaveReceiver {
    let (sender, receiver) = futures_channel::oneshot::channel();
    let mut directory = directory.to_path_buf();
    let mut suggested_name = suggested_name.map(str::to_owned);
    let types = types.to_vec();
    let title = title.unwrap_or(sharex_l10n::tr(sharex_l10n::ui::FileDialog_Save_file)).to_owned();
    let owner = cx.active_window();
    cx.spawn(async move |cx| {
        let result = loop {
            let parent = owner_identifier(owner, cx).await;
            let start = initial_type(&types, suggested_name.as_deref());
            break match ask(parent, &title, &directory, suggested_name.as_deref(), &types, start).await {
                Ok(Some(uri)) => match file_uri_path(&uri) {
                    Some(path) => {
                        let named = with_default_extension(path.clone(), types.get(start));
                        // The portal asked about replacing `path` only: the dialog opens again on the whole name, so that
                        // it asks about the file that would be replaced.
                        if named != path && named.exists() {
                            directory = named.parent().map(Path::to_path_buf).unwrap_or_default();
                            suggested_name = named.file_name().map(|n| n.to_string_lossy().into_owned());
                            continue;
                        }
                        Ok(Some(named))
                    }
                    None => Err(anyhow::anyhow!("the save dialog answered with a location that is not a local file: {uri}")),
                },
                Ok(None) => Ok(None),
                Err(e) => {
                    log::warn!("the desktop portal's save dialog failed, using GPUI's: {e}");
                    let fallback = cx.update(|cx| cx.prompt_for_new_path(&directory, suggested_name.as_deref()));
                    fallback.await.unwrap_or_else(|_| Err(anyhow::anyhow!("the save dialog closed without an answer")))
                }
            };
        };
        let _ = sender.send(result);
    })
    .detach();
    receiver
}

/// Asks the portal, over `parent` when there is one; the chosen file's URI, or `None` when the dialog was cancelled.
async fn ask(parent: Option<WindowIdentifier>, title: &str, directory: &Path, suggested_name: Option<&str>, types: &[FileType], start: usize) -> anyhow::Result<Option<String>> {
    let filters: Vec<FileFilter> = types.iter().map(filter).collect();
    let mut request = SaveFileRequest::default().identifier(parent).modal(true).title(title).filters(filters.clone());
    if let Some(folder) = existing_directory(directory) {
        request = request.current_folder(folder)?;
    }
    if let Some(current) = filters.get(start) {
        request = request.current_filter(current.clone());
    }
    if let Some(name) = suggested_name {
        request = request.current_name(name);
    }
    let response = request.send().await?;
    match response.response() {
        Ok(files) => Ok(files.uris().first().map(|u| u.as_str().to_owned())),
        Err(ashpd::Error::Response(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
