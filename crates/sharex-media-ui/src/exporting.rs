//! The export, in a dialog over the window: what is asked first, then the progress and how it went.

use crate::controls::accent_button;
use gpui::{div, prelude::FluentBuilder, px, relative, AnyElement, App, Context, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Window};
use sharex_icons::app as i;
use sharex_l10n::{main as mn, photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_theme::Palette;
use sharex_media::save::{Outcome, Refused};
use sharex_media::time::{format_time, Time};
use sharex_ui::{dialog, hsla};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const WIDTH: f32 = 400.0;

pub enum ExportDialog {
    Settings,
    Running { cancel: Arc<AtomicBool>, progress: f64, since: Instant },
    Done(PathBuf),
    Failed(String),
}

impl Drop for ExportDialog {
    /// An export stops with its window.
    fn drop(&mut self) {
        if let Self::Running { cancel, .. } = self {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// What the application does with an exported file.
#[derive(Clone, Default)]
pub struct ExportServices {
    /// Uploads it.
    pub upload_file: Option<Rc<dyn Fn(PathBuf, &mut App)>>,
    /// Runs when an export is done (the sound ShareX plays).
    pub on_exported: Option<Rc<dyn Fn(&mut App)>>,
}

/// Tells how far an export is, 0 to 1.
pub type Progress = Box<dyn FnMut(f64) + Send>;

/// The words for an export that went wrong.
pub fn export_message(e: &anyhow::Error) -> String {
    match e.downcast_ref() {
        Some(Refused::UsedFile) => tr(v::ExportUsesFile).to_owned(),
        Some(Refused::Missing(path)) => format!("{}\n{}", tr(v::MissingFile), path.display()),
        Some(Refused::Unreadable(path, reason)) => format!("{}\n{}\n{reason}", tr(v::MissingFile), path.display()),
        None => format!("{e:#}"),
    }
}

/// A window that exports what it edits.
pub trait Exports: Render + Sized {
    fn export(&self) -> Option<&ExportDialog>;
    fn export_mut(&mut self) -> &mut Option<ExportDialog>;
    fn export_services(&self) -> &ExportServices;
    fn export_title(&self) -> &'static str;
    /// What is asked before.
    fn export_settings(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement>;
    /// Asks where to save, then runs the export ([`Self::run_export`]).
    fn start_export(&mut self, window: &mut Window, cx: &mut Context<Self>);
    fn export_closed(&mut self) {}

    /// Closes the dialog; a running export has to be cancelled first.
    fn close_export(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.export(), Some(ExportDialog::Running { .. })) {
            *self.export_mut() = None;
            self.export_closed();
            cx.notify();
        }
    }

    /// Runs `work` on a thread of its own, to write `path`.
    fn run_export(&mut self, path: PathBuf, cx: &mut Context<Self>, work: impl FnOnce(&Path, &Arc<AtomicBool>, Progress) -> Result<Outcome, String> + Send + 'static) {
        // Asked for twice before the first place was chosen: one at a time.
        if matches!(self.export(), Some(ExportDialog::Running { .. })) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.export_mut() = Some(ExportDialog::Running { cancel: cancel.clone(), progress: 0.0, since: Instant::now() });
        cx.notify();
        let (tx, rx) = async_channel::bounded::<f64>(1);
        let target = path.clone();
        let work = sharex_ui::large_stack::spawn("editor-export", move || {
            work(&target, &cancel, Box::new(move |p| {
                let _ = tx.force_send(p);
            }))
        });
        cx.spawn(async move |this, cx| {
            while let Ok(done) = rx.recv().await {
                let shown = this.update(cx, |this, cx| {
                    if let Some(ExportDialog::Running { progress, .. }) = this.export_mut() {
                        *progress = done;
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                *this.export_mut() = Some(match result {
                    Ok(Ok(Outcome::Saved)) => {
                        if let Some(done) = this.export_services().on_exported.clone() {
                            done(cx);
                        }
                        ExportDialog::Done(path)
                    }
                    Ok(Ok(Outcome::Cancelled)) => ExportDialog::Settings,
                    Ok(Err(e)) => {
                        log::warn!("the export failed: {e}");
                        ExportDialog::Failed(e)
                    }
                    Err(e) => ExportDialog::Failed(e.to_string()),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn render_export(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.export()?;
        let button = |id: &'static str, label: &'static str, p: &Palette| sharex_ui::focus::tab_stop(sharex_photo_editor_ui::controls::button(id, label, None), true, p).px(px(14.0));
        let primary = |id: &'static str, label: &'static str, p: &Palette| accent_button(id, label, true, p).h(px(24.0)).px(px(16.0)).child(label);
        let buttons = || div().flex().justify_end().gap(px(8.0)).pt(px(6.0));
        let body = div().p(px(14.0)).flex().flex_col().gap(px(8.0));
        let body = match state {
            ExportDialog::Settings => body.children(self.export_settings(p, window, cx)).child(
                buttons()
                    .child(button("ve-export-cancel", tr(ph::DialogBuilder_Cancel), p).on_click(cx.listener(|this, _, _, cx| this.close_export(cx))))
                    .child(primary("ve-export-start", tr(ph::EditorCommands_Export), p).on_click(cx.listener(|this, _, w, cx| this.start_export(w, cx)))),
            ),
            ExportDialog::Running { cancel, progress, since } => {
                let track = p.text.with_alpha(0x30);
                let taken = since.elapsed().as_secs_f64();
                // The time left, once there is something to judge it by.
                let left = (*progress > 0.03 && taken > 1.0).then(|| Time::from_seconds(taken / progress * (1.0 - progress)));
                let cancel = cancel.clone();
                body.child(
                    div()
                        .flex()
                        .justify_between()
                        .child(tr(v::Exporting).replace("{0}", &format!("{:.0}", progress * 100.0)))
                        .when_some(left, |d, left| d.child(format_time(left).split('.').next().unwrap_or_default().to_owned())),
                )
                .child(div().h(px(6.0)).w_full().rounded(px(3.0)).bg(hsla(track)).overflow_hidden().child(div().h_full().w(relative(*progress as f32)).bg(sharex_ui::accent_gradient(p))))
                .child(buttons().child(button("ve-export-stop", tr(ph::DialogBuilder_Cancel), p).on_click(move |_, _, _| cancel.store(true, Ordering::Relaxed))))
            }
            ExportDialog::Done(path) => {
                let (show, open, upload) = (path.clone(), path.clone(), path.clone());
                let uploader = self.export_services().upload_file.clone();
                body.child(div().flex().items_center().gap(px(10.0)).child(sharex_ui::icon(i::CIRCLE_CHECK, 22.0, p.status_success)).child(div().flex_1().min_w_0().child(tr(v::Exported).replace("{0}", &path.display().to_string())))).child(
                    buttons()
                        .when_some(uploader, |d, uploader| {
                            d.child(button("ve-export-upload", tr(mn::ApplicationSettingsWindow_Upload), p).on_click(cx.listener(move |this, _, _, cx| {
                                uploader(upload.clone(), cx);
                                this.close_export(cx);
                            })))
                        })
                        .child(button("ve-export-show", tr(v::ShowFile), p).on_click(move |_, _, _| {
                            sharex_core::shell::show_in_explorer(&show);
                        }))
                        .child(button("ve-export-open", tr(t::AnimatedGifTrimmer_Play), p).on_click(move |_, _, _| {
                            sharex_core::shell::open_path(&open);
                        }))
                        .child(primary("ve-export-done", tr(ph::ToolbarCustomizeDialog_Done), p).on_click(cx.listener(|this, _, _, cx| this.close_export(cx)))),
                )
            }
            ExportDialog::Failed(message) => body
                .child(div().flex().items_center().gap(px(10.0)).child(sharex_ui::icon(i::CIRCLE_X, 22.0, p.status_error)).child(div().flex_1().min_w_0().child(tr(v::ExportFailed).replace("{0}", message))))
                .child(buttons().child(button("ve-export-back", tr(ph::EditorCommands_Close), p).on_click(cx.listener(|this, _, _, cx| {
                    *this.export_mut() = Some(ExportDialog::Settings);
                    cx.notify();
                })))),
        };
        let close = || {
            let view = cx.entity().downgrade();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.close_export(cx));
            }
        };
        let frame = crate::frame::dialog(self.export_title(), WIDTH, body, close());
        Some(dialog::modal(frame, p, close()).into_any_element())
    }
}
