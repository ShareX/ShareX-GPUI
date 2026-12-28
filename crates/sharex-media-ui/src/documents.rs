//! A window's project as a file: saving it, the question about unsaved changes, and what is said when a file can't be
//! read or written.

use gpui::{Context, Render, Window};
use sharex_l10n::{photo_editor as ph, tr, video_editor as v};
use sharex_media::project_file::Newer;
use sharex_ui::message_box::{self, Buttons, DialogResult, MessageBox};
use std::path::{Path, PathBuf};

/// The file of a window's project.
#[derive(Default)]
pub struct Document {
    /// Once it has one.
    pub path: Option<PathBuf>,
    /// The question about unsaved changes was answered: the window may close.
    closing: bool,
}

/// What is done once a project is saved.
type Then<V> = Box<dyn FnOnce(&mut V, &mut Window, &mut Context<V>)>;

/// A window with a project that is saved to a file.
pub trait HasDocument: Render + Sized {
    /// The extension of its project files.
    const EXTENSION: &'static str;

    /// What the window is called.
    fn window_title() -> &'static str;
    /// What its project files are called.
    fn file_type() -> &'static str;
    fn document(&self) -> &Document;
    fn document_mut(&mut self) -> &mut Document;
    fn is_saved(&self) -> bool;
    /// Writes the project, which is saved then.
    fn write(&mut self, path: &Path) -> anyhow::Result<()>;
    /// The file that a project without a file of its own is named after.
    fn first_file(&self) -> Option<&Path>;
    /// Keeps what is typed in a box that hears of it only when it loses the keyboard, which the title bar's close button
    /// doesn't take.
    fn finish_typing(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    /// Where the dialogs start.
    fn default_folder(&self) -> Option<PathBuf>;

    /// The project's name: its file's, or its first media file's.
    fn name(&self) -> String {
        let path = self.document().path.as_deref().or(self.first_file());
        path.and_then(Path::file_stem).map_or_else(|| tr(ph::NewDocumentDialog_Untitled).to_owned(), |s| s.to_string_lossy().into_owned())
    }

    /// The folder that what is made of the project goes to: the one it is in.
    fn folder(&self) -> PathBuf {
        self.document().path.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| self.default_folder()).unwrap_or_default()
    }

    fn show_error(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let handle = window.window_handle();
        cx.defer(move |cx| {
            let mb = MessageBox::new(text, Self::window_title(), Buttons::Ok).icon(message_box::Icon::Error);
            message_box::show_over(Some(handle), mb, |_, _, _| {}, cx);
        });
    }

    /// Runs `then` once the changes are saved or given up; not at all when the user cancels.
    fn after_saving(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.is_saved() {
            return then(self, window, cx);
        }
        let question = tr(ph::PhotoEditorWindow_SaveChangesPrompt).replace("{0}", &self.name());
        let mb = MessageBox::new(question, Self::window_title(), Buttons::YesNoCancel).icon(message_box::Icon::Warning);
        let (view, handle) = (cx.entity().downgrade(), window.window_handle());
        cx.defer(move |cx| {
            message_box::show_over(
                Some(handle),
                mb,
                move |answer, _, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = view.update(cx, |this, cx| match answer {
                            DialogResult::Yes => this.save(false, window, cx, then),
                            DialogResult::No => then(this, window, cx),
                            _ => {}
                        });
                    });
                },
                cx,
            );
        });
    }

    /// Whether the window may close now. If not, it asks and closes itself.
    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if message_box::blocks(window.window_handle(), cx) {
            return false;
        }
        self.finish_typing(window, cx);
        if self.document().closing || self.is_saved() {
            return true;
        }
        self.after_saving(window, cx, |this, window, _| {
            this.document_mut().closing = true;
            window.remove_window();
        });
        false
    }

    /// Closes the window as its caption button does: after the question about unsaved changes.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }

    /// Saves the project, asking where when it has no file yet or `elsewhere`; then runs `then`.
    fn save(&mut self, elsewhere: bool, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if let Some(path) = self.document().path.clone().filter(|_| !elsewhere) {
            return self.save_to(path, window, cx, Box::new(then));
        }
        let name = format!("{}.{}", self.name(), Self::EXTENSION);
        let types = [sharex_ui::save_dialog::FileType::new(Self::file_type(), &[Self::EXTENSION])];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&self.folder(), Some(&name), &types, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.save_to(path, window, cx, Box::new(then)));
            }
        })
        .detach();
    }

    fn save_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>, then: Then<Self>) {
        match self.write(&path) {
            Ok(()) => {
                self.document_mut().path = Some(path);
                cx.notify();
                then(self, window, cx);
            }
            Err(e) => {
                let text = tr(ph::EditorCommands_CouldNotSaveFile).replace("{0}", &file_name(&path)).replace("{1}", &format!("{e:#}"));
                self.show_error(text, window, cx);
            }
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Why a file could not be opened, for the user.
pub fn describe_failure(path: &Path, e: &anyhow::Error) -> String {
    let missing = e.chain().filter_map(|c| c.downcast_ref::<sharex_ffmpeg::Error>()).find(|e| e.is_missing_library());
    if missing.is_some_and(sharex_ffmpeg::Error::is_old_system) {
        return tr(v::LibrariesNeedMacOS).replace("{0}", &sharex_ffmpeg::OLDEST_MACOS.to_string());
    }
    if missing.is_some() {
        return tr(v::LibrariesMissing).replace("{0}", &format!("{e:#}"));
    }
    if e.is::<Newer>() {
        return tr(v::NewerProject).to_owned();
    }
    tr(v::CannotOpen).replace("{0}", &file_name(path)).replace("{1}", &format!("{e:#}"))
}
