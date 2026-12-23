//! The export: its settings, then its progress, over the editor.

use crate::controls::{accent_button, check_row, row};
use crate::inspector::rate_text;
use crate::window::VideoEditorWindow;
use gpui::{div, prelude::FluentBuilder, px, relative, AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_icons::app as i;
use sharex_l10n::{main as mn, photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_theme::Palette;
use sharex_ui::{dialog, hsla};
use sharex_video_editor::export::{export, ExportSettings, Format, Outcome, Quality};
use sharex_video_editor::time::{format_time, FrameRate, Time};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const WIDTH: f32 = 400.0;
const COMBO: f32 = 210.0;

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

fn format_name(f: Format) -> &'static str {
    match f {
        Format::Mp4 => "MP4 (H.264)",
        Format::Hevc => "MP4 (HEVC)",
        Format::WebM => "WebM (VP9)",
        Format::Gif => "GIF",
    }
}

fn quality_name(q: Quality) -> &'static str {
    tr(match q {
        Quality::Small => v::QualitySmall,
        Quality::Balanced => v::QualityBalanced,
        Quality::High => v::QualityHigh,
    })
}

impl VideoEditorWindow {
    pub(crate) fn open_export(&mut self, cx: &mut Context<Self>) {
        if !self.project().is_empty() && self.export.is_none() {
            self.player.pause();
            self.export_settings.keep_below(&self.history.project().canvas);
            self.export = Some(ExportDialog::Settings);
            cx.notify();
        }
    }

    /// Closes the dialog; a running export has to be cancelled first.
    pub(crate) fn close_export(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.export, Some(ExportDialog::Running { .. })) {
            self.export = None;
            self.open_combo = None;
            cx.notify();
        }
    }

    /// Asks where to save, then exports.
    fn start_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let extension = self.export_settings.format.extension();
        let folder = self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(|| self.services.default_folder.clone()).unwrap_or_default();
        // Not the name of a file the project reads.
        let taken = |name: &str| self.project().media.iter().any(|m| m.path == folder.join(name));
        let mut name = format!("{}.{extension}", self.name());
        let mut number = 2;
        while taken(&name) {
            name = format!("{} ({number}).{extension}", self.name());
            number += 1;
        }
        let types = [sharex_ui::save_dialog::FileType::new(tr(t::VideoTrimmer_VideoFiles), &[extension])];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&folder, Some(&name), &types, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update(cx, |this, cx| this.run_export(path, cx));
            }
        })
        .detach();
    }

    fn run_export(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // Asked for twice before the first place was chosen: one at a time.
        if matches!(self.export, Some(ExportDialog::Running { .. })) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.export = Some(ExportDialog::Running { cancel: cancel.clone(), progress: 0.0, since: Instant::now() });
        cx.notify();
        let (project, settings) = (self.project().clone(), self.export_settings.clone());
        let (tx, rx) = async_channel::bounded::<f64>(1);
        let target = path.clone();
        let work = sharex_ui::large_stack::spawn("video-editor-export", move || export(&project, &settings, &target, &cancel, |p| {
                let _ = tx.force_send(p);
            }));
        cx.spawn(async move |this, cx| {
            while let Ok(done) = rx.recv().await {
                let shown = this.update(cx, |this, cx| {
                    if let Some(ExportDialog::Running { progress, .. }) = &mut this.export {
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
                this.export = match result {
                    Ok(Ok(Outcome::Saved)) => {
                        if let Some(done) = this.services.on_exported.clone() {
                            done(cx);
                        }
                        Some(ExportDialog::Done(path))
                    }
                    Ok(Ok(Outcome::Cancelled)) => Some(ExportDialog::Settings),
                    Ok(Err(e)) => {
                        log::warn!("exporting a video failed: {e:#}");
                        Some(ExportDialog::Failed(format!("{e:#}")))
                    }
                    Err(e) => Some(ExportDialog::Failed(e.to_string())),
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_export(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.export.as_ref()?;
        let button = |id: &'static str, label: &'static str, p: &Palette| sharex_ui::focus::tab_stop(sharex_photo_editor_ui::controls::button(id, label, None), true, p).px(px(14.0));
        let primary = |id: &'static str, label: &'static str, p: &Palette| accent_button(id, label, true, p).h(px(24.0)).px(px(16.0)).child(label);
        let buttons = || div().flex().justify_end().gap(px(8.0)).pt(px(6.0));
        let body = div().p(px(14.0)).flex().flex_col().gap(px(8.0));
        let body = match state {
            ExportDialog::Settings => {
                let rows = self.export_rows(p, window, cx);
                body.children(rows).child(
                    buttons()
                        .child(button("ve-export-cancel", tr(ph::DialogBuilder_Cancel), p).on_click(cx.listener(|this, _, _, cx| this.close_export(cx))))
                        .child(primary("ve-export-start", tr(ph::EditorCommands_Export), p).on_click(cx.listener(|this, _, w, cx| this.start_export(w, cx)))),
                )
            }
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
                let uploader = self.services.upload_file.clone();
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
                    this.export = Some(ExportDialog::Settings);
                    cx.notify();
                })))),
        };
        let close = || {
            let view = cx.entity().downgrade();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = view.update(cx, |this, cx| this.close_export(cx));
            }
        };
        let frame = crate::chrome::dialog(tr(v::ExportVideo), WIDTH, body, close());
        Some(dialog::modal(frame, p, close()).into_any_element())
    }

    fn export_rows(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = self.export_settings.clone();
        let canvas = self.project().canvas.clone();
        let text = |t: &str| SharedString::from(t.to_owned());
        let mut rows = Vec::new();

        let formats = Format::ALL.iter().map(|&f| text(format_name(f))).collect();
        let combo = self.combo("ve-export-format", tr(mn::ApplicationSettingsWindow_Format), formats, Format::ALL.iter().position(|&f| f == s.format), COMBO, window, cx, |this, i, _, _| this.export_settings.format = Format::ALL[i]);
        rows.push(row(tr(mn::ApplicationSettingsWindow_Format), combo).into_any_element());

        // The canvas's own height, then the usual ones below it.
        let size = |height| {
            let (w, h) = ExportSettings { height, ..s.clone() }.size(&canvas);
            text(&format!("{w} × {h}"))
        };
        let heights: Vec<Option<u32>> = std::iter::once(None).chain([2160, 1440, 1080, 720, 480, 360].into_iter().filter(|&h| h < canvas.height).map(Some)).collect();
        let combo = self.combo("ve-export-size", tr(t::VideoConverterWindow_Resolution), heights.iter().map(|&h| size(h)).collect(), heights.iter().position(|&h| h == s.height).or(Some(0)), COMBO, window, cx, move |this, i, _, _| {
            this.export_settings.height = heights[i];
        });
        rows.push(row(tr(t::VideoConverterWindow_Resolution), combo).into_any_element());

        // The canvas's own rate, or the most the format has, then the usual ones below it.
        let most = ExportSettings { rate: None, ..s.clone() }.frame_rate(&canvas);
        let rates: Vec<Option<FrameRate>> = std::iter::once(None).chain([60, 50, 30, 25, 20, 15, 10].into_iter().filter(|&r| f64::from(r) < most.as_f64()).map(|r| FrameRate::new(r, 1))).collect();
        let names = rates.iter().map(|r| text(&rate_text(r.unwrap_or(most)))).collect();
        let combo = self.combo("ve-export-rate", tr(v::FrameRate), names, rates.iter().position(|&r| r == s.rate).or(Some(0)), COMBO, window, cx, move |this, i, _, _| this.export_settings.rate = rates[i]);
        rows.push(row(tr(v::FrameRate), combo).into_any_element());

        if s.format != Format::Gif {
            let names = Quality::ALL.iter().map(|&q| text(quality_name(q))).collect();
            let combo = self.combo("ve-export-quality", tr(t::VideoConverterWindow_Quality), names, Quality::ALL.iter().position(|&q| q == s.quality), COMBO, window, cx, |this, i, _, _| this.export_settings.quality = Quality::ALL[i]);
            rows.push(row(tr(t::VideoConverterWindow_Quality), combo).into_any_element());
        }
        if s.format.has_hardware() {
            rows.push(
                check_row("ve-export-hardware", tr(v::UseGraphicsCard), s.hardware, true, p, cx.listener(|this, _, _, cx| {
                    this.export_settings.hardware = !this.export_settings.hardware;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        rows
    }
}
