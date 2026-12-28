//! Showing a file in the desktop's file manager on Linux.

use ashpd::zbus;
use std::path::Path;
use std::time::Duration;

const NAME: &str = "org.freedesktop.FileManager1";
const PATH: &str = "/org/freedesktop/FileManager1";
/// How long the file manager may take to answer: the call starts it when it isn't running.
const TIMEOUT: Duration = Duration::from_secs(10);

/// Asks the file manager to open the folder of `path` with the file selected (`org.freedesktop.FileManager1`, which the
/// common ones answer to). Blocks until it has answered.
pub fn show_file(path: &Path) -> anyhow::Result<()> {
    let uri = super::file_clipboard::file_uri(&std::path::absolute(path)?);
    Ok(futures_lite::future::block_on(show(&uri))?)
}

async fn show(uri: &str) -> zbus::Result<()> {
    let connection = zbus::connection::Builder::session().method_timeout(TIMEOUT).build().await?;
    // The files, and the startup id, of which there is none.
    connection.call_method(Some(NAME), PATH, Some(NAME), "ShowItems", &([uri].as_slice(), "")).await?;
    Ok(())
}
