//! What the Video editor asks before an export.

use crate::controls::{check_row, row};
use crate::exporting::{ExportDialog, ExportServices, Exports};
use crate::inspector::rate_text;
use crate::host::PlaysVideo as _;
use crate::window::VideoEditorWindow;
use gpui::{AnyElement, Context, IntoElement, SharedString, Window};
use sharex_l10n::{main as mn, tools as t, tr, video_editor as v};
use sharex_theme::Palette;
use sharex_video_editor::export::{export, ExportSettings, Format, Quality, Refused};
use sharex_video_editor::time::FrameRate;
use std::path::Path;

const COMBO: f32 = 210.0;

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

/// The words for an export that went wrong.
fn export_message(e: &anyhow::Error) -> String {
    match e.downcast_ref() {
        Some(Refused::UsedFile) => tr(v::ExportUsesFile).to_owned(),
        Some(Refused::Missing(path)) => format!("{}\n{}", tr(v::MissingFile), path.display()),
        Some(Refused::Unreadable(path, reason)) => format!("{}\n{}\n{reason}", tr(v::MissingFile), path.display()),
        None => format!("{e:#}"),
    }
}

impl VideoEditorWindow {
    pub(crate) fn open_export(&mut self, cx: &mut Context<Self>) {
        if !self.project().is_empty() && self.export.is_none() {
            self.viewer.player.pause();
            self.export_settings.keep_below(&self.history.project().canvas);
            self.export = Some(ExportDialog::Settings);
            cx.notify();
        }
    }
}

impl Exports for VideoEditorWindow {
    fn export(&self) -> Option<&ExportDialog> {
        self.export.as_ref()
    }

    fn export_mut(&mut self) -> &mut Option<ExportDialog> {
        &mut self.export
    }

    fn export_services(&self) -> &ExportServices {
        &self.services.export
    }

    fn export_title(&self) -> &'static str {
        tr(v::ExportVideo)
    }

    fn export_settings(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.export_rows(p, window, cx)
    }

    fn export_closed(&mut self) {
        self.open_combo = None;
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
                let _ = this.update(cx, |this, cx| {
                    let (project, settings) = (this.project().clone(), this.export_settings.clone());
                    this.run_export(path, cx, move |path, cancel, progress| export(&project, &settings, path, cancel, progress).map_err(|e| export_message(&e)));
                });
            }
        })
        .detach();
    }
}

impl VideoEditorWindow {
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
