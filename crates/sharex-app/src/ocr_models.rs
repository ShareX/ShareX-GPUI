//! Downloads the OCR script models that are not part of the install (`sharex_ocr::DownloadableModel`), only when the
//! user clicks for one. They go to the user's `Models` folder, which follows portable mode and stays writable across
//! updates. The state is shared, so every OCR window shows the same download.

use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, ensure, Context as _};
use gpui::{App, Global};
use sha2::{Digest, Sha256};
use sharex_ocr::{DownloadableModel, ModelFile};
use sharex_uploaders::http::{self, Job};

use crate::state::AppState;

/// How long one file may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How often the windows are told how far a download is.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

/// One model's download, while it runs or after it failed.
pub enum Download {
    Running { received: Arc<AtomicUsize>, cancel: Arc<AtomicBool> },
    Failed,
}

#[derive(Default)]
pub struct Downloads {
    models: HashMap<&'static str, Download>,
    /// Counts the models installed, so a window knows to read its image again.
    pub installed: u64,
}

impl Global for Downloads {}

impl Downloads {
    pub fn get(&self, model: &DownloadableModel) -> Option<&Download> {
        self.models.get(model.name)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// Forgets the downloads that failed.
    pub fn clear_failures(&mut self) {
        self.models.retain(|_, download| matches!(download, Download::Running { .. }));
    }
}

/// Stops the model's download. Nothing of it is kept.
pub fn cancel(model: &DownloadableModel, cx: &mut App) {
    if let Some(Download::Running { cancel, .. }) = cx.default_global::<Downloads>().models.remove(model.name) {
        cancel.store(true, Ordering::Relaxed);
    }
}

/// Downloads the model through the app's proxy, unless it is being downloaded already.
pub fn start(model: &'static DownloadableModel, cx: &mut App) {
    if matches!(cx.default_global::<Downloads>().get(model), Some(Download::Running { .. })) {
        return;
    }
    let state = AppState::get(cx);
    if state.paths.sandbox {
        return;
    }
    let root = state.paths.models_folder();
    let (received, cancel) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let job = Job { proxy: crate::upload::job_proxy(&state.config), cancel: cancel.clone(), ..Job::default() };
    cx.default_global::<Downloads>().models.insert(model.name, Download::Running { received: received.clone(), cancel: cancel.clone() });
    let work = sharex_ui::large_stack::spawn_fallible("ocr-model-download", move || {
        install(model, &root, &job.cancel, &received, &|file, progress| {
            http::download_bytes_with_progress(&job, &model.url(file), file.size as usize, DOWNLOAD_TIMEOUT, progress)
        })
    });
    let current = {
        let cancel = cancel.clone();
        move |downloads: &Downloads| matches!(downloads.get(model), Some(Download::Running { cancel: c, .. }) if Arc::ptr_eq(c, &cancel))
    };
    let running = current.clone();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(PROGRESS_INTERVAL).await;
            // Taking the global for writing tells its observers, which draw the progress.
            if !cx.update(|cx| running(cx.default_global::<Downloads>())) {
                break;
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let downloads = cx.default_global::<Downloads>();
            // Cancelled, or another download took its place.
            if !current(downloads) {
                return;
            }
            match result {
                Ok(()) => {
                    downloads.models.remove(model.name);
                    downloads.installed += 1;
                }
                Err(e) => {
                    log::warn!("downloading the OCR model {} failed: {e:#}", model.name);
                    downloads.models.insert(model.name, Download::Failed);
                }
            }
        });
    })
    .detach();
}

/// Gets one file's bytes, telling how many are read.
type Fetch<'a> = dyn Fn(&ModelFile, &mut dyn FnMut(usize)) -> anyhow::Result<Vec<u8>> + 'a;

/// Puts the model into `root`. Both files are fetched into a folder of their own and checked against their size and
/// SHA-256, and only then is that folder renamed into place, so there is never half a model.
fn install(model: &DownloadableModel, root: &Path, cancel: &AtomicBool, received: &AtomicUsize, fetch: &Fetch) -> anyhow::Result<()> {
    if model.is_installed(root) {
        return Ok(());
    }
    std::fs::create_dir_all(root).with_context(|| format!("can't create {}", root.display()))?;
    // Held until this returns: another ShareX with the same folder waits, then finds the model installed.
    let _lock = lock(model, root, cancel)?;
    if model.is_installed(root) {
        return Ok(());
    }
    let prefix = format!(".download-{}-", model.name);
    // Only the holder of the lock makes these, so any there now was left behind by a ShareX that was closed.
    for entry in std::fs::read_dir(root)?.filter_map(Result::ok) {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let staging = root.join(format!("{prefix}{}", std::process::id()));
    let result = fill(model, &staging, cancel, received, fetch).and_then(|()| move_into_place(model, &staging, &root.join(model.name)));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// The file that is locked while the model is installed.
fn lock_path(model: &DownloadableModel, root: &Path) -> std::path::PathBuf {
    root.join(format!(".download-{}.lock", model.name))
}

fn lock(model: &DownloadableModel, root: &Path, cancel: &AtomicBool) -> anyhow::Result<File> {
    let path = lock_path(model, root);
    let file = File::options().create(true).truncate(false).write(true).open(&path).with_context(|| format!("can't open {}", path.display()))?;
    loop {
        ensure!(!cancel.load(Ordering::Relaxed), "the download was cancelled");
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(PROGRESS_INTERVAL),
            Err(TryLockError::Error(e)) => return Err(e).with_context(|| format!("can't lock {}", path.display())),
        }
    }
}

fn fill(model: &DownloadableModel, staging: &Path, cancel: &AtomicBool, received: &AtomicUsize, fetch: &Fetch) -> anyhow::Result<()> {
    let cancelled = || cancel.load(Ordering::Relaxed);
    std::fs::create_dir_all(staging).with_context(|| format!("can't create {}", staging.display()))?;
    let mut done = 0;
    for file in &model.files {
        ensure!(!cancelled(), "the download was cancelled");
        let bytes = fetch(file, &mut |read| received.store(done + read, Ordering::Relaxed))?;
        ensure!(bytes.len() as u64 == file.size, "{} is {} bytes, not the expected {}", file.name, bytes.len(), file.size);
        let hash: String = Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        ensure!(hash == file.sha256, "{} does not match its expected SHA-256 checksum", file.name);
        // On the disk before it is put into place, where a file that is there counts as whole.
        let write = |mut to: File| to.write_all(&bytes).and_then(|()| to.sync_all());
        File::create(staging.join(file.name)).and_then(write).with_context(|| format!("can't write {}", file.name))?;
        done += bytes.len();
    }
    ensure!(!cancelled(), "the download was cancelled");
    Ok(())
}

fn move_into_place(model: &DownloadableModel, staging: &Path, target: &Path) -> anyhow::Result<()> {
    if target.exists() {
        // An incomplete model is of no use, but anything else there is the user's: then nothing is removed. That
        // includes a link, which would take the removal into the folder it points to.
        let metadata = std::fs::symlink_metadata(target).with_context(|| format!("can't replace {}", target.display()))?;
        ensure!(metadata.is_dir(), "{} is not a folder, move it and try again", target.display());
        for entry in std::fs::read_dir(target).with_context(|| format!("can't replace {}", target.display()))? {
            let entry = entry?;
            let ours = model.files.iter().any(|file| entry.file_name() == file.name) && entry.file_type()?.is_file();
            ensure!(ours, "{} holds other files, move them and try again", target.display());
        }
        for file in &model.files {
            match std::fs::remove_file(target.join(file.name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => bail!("can't replace {}: {e}", target.display()),
                _ => {}
            }
        }
        std::fs::remove_dir(target).with_context(|| format!("can't replace {}, remove it and try again", target.display()))?;
    }
    std::fs::rename(staging, target).with_context(|| format!("can't create {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files hold `abc` and `hello`.
    const MODEL: DownloadableModel = DownloadableModel {
        name: "test_model",
        repository: "test/test",
        revision: "0",
        files: [
            ModelFile { name: "inference.onnx", size: 3, sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" },
            ModelFile { name: "inference.yml", size: 5, sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824" },
        ],
    };

    fn good(file: &ModelFile, progress: &mut dyn FnMut(usize)) -> anyhow::Result<Vec<u8>> {
        let bytes = if file.name == "inference.onnx" { b"abc".to_vec() } else { b"hello".to_vec() };
        progress(bytes.len());
        Ok(bytes)
    }

    fn run(root: &Path, fetch: &Fetch) -> anyhow::Result<()> {
        install(&MODEL, root, &AtomicBool::new(false), &AtomicUsize::new(0), fetch)
    }

    /// What is in the folder, apart from the lock.
    fn entries(root: &Path) -> usize {
        std::fs::read_dir(root).unwrap().filter(|entry| entry.as_ref().unwrap().path() != lock_path(&MODEL, root)).count()
    }

    #[test]
    fn the_model_is_found_after_the_download() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        assert!(!MODEL.is_installed(&root));
        let received = AtomicUsize::new(0);
        install(&MODEL, &root, &AtomicBool::new(false), &received, &good).unwrap();
        assert!(MODEL.is_installed(&root));
        assert_eq!(received.load(Ordering::Relaxed), 8);
        assert_eq!(entries(&root), 1);
        // There already: nothing is fetched.
        run(&root, &|_, _| bail!("must not be fetched")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_wrong_hash_size_or_a_broken_download_leaves_nothing() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        for (second, message) in [(Ok(b"HELLO".to_vec()), "SHA-256"), (Ok(b"hell".to_vec()), "bytes"), (Err("no network"), "no network")] {
            let error = run(&root, &|file, progress| {
                if file.name == "inference.onnx" {
                    return good(file, progress);
                }
                second.clone().map_err(anyhow::Error::msg)
            })
            .unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(!MODEL.is_installed(&root));
            assert_eq!(entries(&root), 0);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancelled_download_leaves_nothing() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        let cancel = AtomicBool::new(false);
        let error = install(&MODEL, &root, &cancel, &AtomicUsize::new(0), &|file, progress| {
            // Cancelled as the last file arrives.
            cancel.store(file.name == "inference.yml", Ordering::Relaxed);
            good(file, progress)
        })
        .unwrap_err();
        assert!(error.to_string().contains("cancelled"), "{error}");
        assert_eq!(entries(&root), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_half_finished_folder_is_replaced_and_old_downloads_are_removed() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        std::fs::create_dir_all(root.join(MODEL.name)).unwrap();
        std::fs::write(root.join(MODEL.name).join("inference.onnx"), "a").unwrap();
        std::fs::create_dir_all(root.join(".download-test_model-0-0")).unwrap();
        assert!(!MODEL.is_installed(&root));
        run(&root, &good).unwrap();
        assert!(MODEL.is_installed(&root));
        assert_eq!(std::fs::read(root.join(MODEL.name).join("inference.onnx")).unwrap(), b"abc");
        assert_eq!(entries(&root), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn files_the_user_put_beside_an_incomplete_model_are_kept() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        std::fs::create_dir_all(root.join(MODEL.name)).unwrap();
        std::fs::write(root.join(MODEL.name).join("notes.txt"), "mine").unwrap();
        std::fs::write(root.join(MODEL.name).join("inference.onnx"), "a").unwrap();
        assert!(run(&root, &good).is_err());
        assert_eq!(std::fs::read(root.join(MODEL.name).join("inference.onnx")).unwrap(), b"a");
        assert!(root.join(MODEL.name).join("notes.txt").is_file());
        assert_eq!(entries(&root), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_is_removed_from_a_folder_with_a_folder_in_it() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        std::fs::create_dir_all(root.join(MODEL.name).join("inference.yml")).unwrap();
        std::fs::write(root.join(MODEL.name).join("inference.onnx"), "a").unwrap();
        assert!(run(&root, &good).is_err());
        assert_eq!(std::fs::read(root.join(MODEL.name).join("inference.onnx")).unwrap(), b"a");
        assert_eq!(entries(&root), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_removed_through_a_linked_folder() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        let elsewhere = sharex_test_support::temp_dir("ocr-model-elsewhere");
        std::fs::write(elsewhere.join("inference.onnx"), "a").unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join(MODEL.name)).unwrap();
        assert!(run(&root, &good).is_err());
        assert_eq!(std::fs::read(elsewhere.join("inference.onnx")).unwrap(), b"a");
        assert_eq!(entries(&root), 1);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    #[test]
    fn a_second_download_waits_and_leaves_the_first_alone() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        let other = root.join(".download-test_model-0");
        std::fs::create_dir_all(&other).unwrap();
        let held = lock(&MODEL, &root, &AtomicBool::new(false)).unwrap();
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| install(&MODEL, &root, &cancel, &AtomicUsize::new(0), &|_, _| bail!("must not be fetched")));
            std::thread::sleep(PROGRESS_INTERVAL * 2);
            assert!(!waiting.is_finished());
            assert!(other.is_dir());
            cancel.store(true, Ordering::Relaxed);
            assert!(waiting.join().unwrap().unwrap_err().to_string().contains("cancelled"));
        });
        drop(held);
        run(&root, &good).unwrap();
        assert!(!other.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn with_no_model_installed_both_are_missing() {
        let root = sharex_test_support::temp_dir("ocr-model-download");
        let names: Vec<_> = sharex_ocr::missing_models(&root).iter().map(|model| model.name).collect();
        assert_eq!(names, [sharex_ocr::CYRILLIC_MODEL.name, sharex_ocr::KOREAN_MODEL.name]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
