//! Keeping the desktop awake during a recording.

use ashpd::zbus;
use std::sync::mpsc;
use std::time::Duration;

const NAME: &str = "org.freedesktop.ScreenSaver";
const PATH: &str = "/org/freedesktop/ScreenSaver";
const TIMEOUT: Duration = Duration::from_secs(5);

/// Asks the desktop not to go idle (`org.freedesktop.ScreenSaver`, which GNOME, KDE, Xfce, Cinnamon and hypridle answer
/// to, as browsers do while a video plays): then it neither turns the screen off nor sleeps. The desktop forgets it when
/// the connection it was asked on goes, also after a crash.
pub(crate) struct KeepAwake {
    /// The thread that holds the connection ends when this goes.
    _ended: mpsc::Sender<()>,
}

impl KeepAwake {
    pub(crate) fn start(reason: &str) -> anyhow::Result<Self> {
        let (ended, end) = mpsc::channel();
        let reason = reason.to_owned();
        // A thread of its own: a desktop that doesn't answer must not hold up the recording.
        std::thread::Builder::new().name("sharex-keep-awake".into()).spawn(move || {
            if let Err(e) = futures_lite::future::block_on(hold(&reason, &end)) {
                log::debug!("the desktop can't be kept awake: {e}");
            }
        })?;
        Ok(Self { _ended: ended })
    }
}

async fn hold(reason: &str, end: &mpsc::Receiver<()>) -> zbus::Result<()> {
    let connection = zbus::connection::Builder::session().method_timeout(TIMEOUT).build().await?;
    let reply = connection.call_method(Some(NAME), PATH, Some(NAME), "Inhibit", &("ShareX", reason)).await?;
    let cookie: u32 = reply.body().deserialize()?;
    let _ = end.recv();
    connection.call_method(Some(NAME), PATH, Some(NAME), "UnInhibit", &(cookie,)).await?;
    Ok(())
}
