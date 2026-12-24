//! What the Audio editor asks before an export.

use crate::window::AudioEditorWindow;
use gpui::{AnyElement, Context, IntoElement, SharedString, Window};
use sharex_audio_editor::export::{export, Depth, ExportSettings, Format, Quality};
use sharex_l10n::{audio_editor as a, main as mn, tools as t, tr, video_editor as v};
use sharex_media_ui::controls::{check_row, row};
use sharex_media_ui::documents::HasDocument as _;
use sharex_media_ui::exporting::{export_message, ExportDialog, ExportServices, Exports};
use sharex_media_ui::lists::HasLists as _;
use sharex_theme::Palette;

const COMBO: f32 = 210.0;

fn format_name(f: Format) -> &'static str {
    match f {
        Format::Mp3 => "MP3",
        Format::M4a => "M4A (AAC)",
        Format::Wav => "WAV",
        Format::Flac => "FLAC",
        Format::Ogg => "OGG (Vorbis)",
        Format::Opus => "Opus",
    }
}

fn depth_name(d: Depth) -> String {
    match d {
        Depth::Bits16 => tr(a::Bits).replace("{0}", "16"),
        Depth::Bits24 => tr(a::Bits).replace("{0}", "24"),
        Depth::Float => tr(a::BitsFloat).replace("{0}", "32"),
    }
}

/// A quality with what it comes to in this format.
fn quality_name(q: Quality, settings: &ExportSettings) -> String {
    let name = tr(match q {
        Quality::Small => v::QualitySmall,
        Quality::Balanced => v::QualityBalanced,
        Quality::High => v::QualityHigh,
    });
    let rate = ExportSettings { quality: q, ..settings.clone() }.bit_rate() / 1000;
    format!("{name} ({})", tr(a::KilobitsPerSecond).replace("{0}", &rate.to_string()))
}

impl AudioEditorWindow {
    pub(crate) fn open_export(&mut self, cx: &mut Context<Self>) {
        if !self.project().is_empty() && self.export.is_none() && self.recording.is_none() {
            self.player.pause();
            self.export = Some(ExportDialog::Settings);
            cx.notify();
        }
    }

    fn export_rows(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let s = self.export_settings.clone();
        let mut rows = Vec::new();
        let formats = Format::ALL.iter().map(|&f| SharedString::from(format_name(f))).collect();
        let combo = self.combo("ae-export-format", tr(mn::ApplicationSettingsWindow_Format), formats, Format::ALL.iter().position(|&f| f == s.format), COMBO, window, cx, |this, i, _, _| this.export_settings.format = Format::ALL[i]);
        rows.push(row(tr(mn::ApplicationSettingsWindow_Format), combo).into_any_element());

        if s.format.is_lossless() {
            let depths = s.format.depths();
            let combo = self.combo("ae-export-depth", tr(a::BitDepth), depths.iter().map(|&d| depth_name(d).into()).collect(), depths.iter().position(|&d| d == s.sample_depth()), COMBO, window, cx, move |this, i, _, _| {
                this.export_settings.depth = depths[i];
            });
            rows.push(row(tr(a::BitDepth), combo).into_any_element());
        } else {
            let names = Quality::ALL.iter().map(|&q| quality_name(q, &s).into()).collect();
            let combo = self.combo("ae-export-quality", tr(t::VideoConverterWindow_Quality), names, Quality::ALL.iter().position(|&q| q == s.quality), COMBO, window, cx, |this, i, _, _| this.export_settings.quality = Quality::ALL[i]);
            rows.push(row(tr(t::VideoConverterWindow_Quality), combo).into_any_element());
        }

        let rates = s.format.rates();
        let now = s.sample_rate(self.project());
        let names = rates.iter().map(|r| SharedString::from(tr(a::Hertz).replace("{0}", &r.to_string()))).collect();
        let combo = self.combo("ae-export-rate", tr(a::SampleRate), names, rates.iter().position(|&r| r == now), COMBO, window, cx, move |this, i, _, _| this.export_settings.rate = Some(rates[i]));
        rows.push(row(tr(a::SampleRate), combo).into_any_element());

        rows.push(
            check_row("ae-export-mono", tr(a::Mono), s.mono, true, p, cx.listener(|this, _, _, cx| {
                this.export_settings.mono = !this.export_settings.mono;
                cx.notify();
            }))
            .into_any_element(),
        );
        if self.selection.range().is_some() {
            rows.push(
                check_row("ae-export-selection", tr(a::OnlySelection), self.export_selection, true, p, cx.listener(|this, _, _, cx| {
                    this.export_selection = !this.export_selection;
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        rows
    }
}

impl Exports for AudioEditorWindow {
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
        tr(a::ExportAudio)
    }

    fn export_settings(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.export_rows(p, window, cx)
    }

    fn export_closed(&mut self) {
        self.lists.open_combo = None;
    }

    /// Asks where to save, then exports.
    fn start_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let extension = self.export_settings.format.extension();
        let folder = self.folder();
        // Not the name of a file the project reads.
        let taken = |name: &str| self.project().sources.iter().any(|s| s.path == folder.join(name));
        let mut name = format!("{}.{extension}", self.name());
        let mut number = 2;
        while taken(&name) {
            name = format!("{} ({number}).{extension}", self.name());
            number += 1;
        }
        let types = [sharex_ui::save_dialog::FileType::new(tr(a::AudioFiles), &[extension])];
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&folder, Some(&name), &types, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update(cx, |this, cx| {
                    let range = this.selection.range().filter(|_| this.export_selection);
                    let settings = ExportSettings { range, ..this.export_settings.clone() };
                    let (project, library, measures) = (this.project().clone(), this.library.clone(), this.player.measures().clone());
                    this.run_export(path, cx, move |path, cancel, progress| export(&project, &library, &measures, &settings, path, cancel, progress).map_err(|e| export_message(&e)));
                });
            }
        })
        .detach();
    }
}
