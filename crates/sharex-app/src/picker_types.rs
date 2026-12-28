//! The file types and start folders the C# app gives its open-file pickers (`FilePickerOpenOptions.FileTypeFilter`,
//! `SuggestedStartLocation`), in one place so the windows that share a list do not each carry a copy of it (#1047).
//! The shared image types and the folder helpers are in `sharex_ui::open_dialog`.

use sharex_l10n::{main as m, tools as t, tr};
use sharex_ui::open_dialog::{all_files, type_and_all};
use sharex_ui::save_dialog::FileType;

/// The animated GIF trimmer's Open: GIF files, then "All files" (`VideoTrimmer_AllFiles`).
pub(crate) fn gif_trimmer_types() -> Vec<FileType> {
    vec![FileType::new(tr(t::AnimatedGifTrimmer_GifFiles), &["gif"]), FileType::all(tr(t::VideoTrimmer_AllFiles))]
}

/// The video converter's input: video and animation files, then every file.
pub(crate) fn video_converter_types() -> Vec<FileType> {
    type_and_all(tr(t::VideoConverterWindow_Video_animation_files), &["mp4", "mkv", "webm", "avi", "mov", "m4v", "wmv", "gif", "webp", "png", "apng"])
}

/// The video thumbnailer's video: video files, then every file.
pub(crate) fn video_thumbnailer_types() -> Vec<FileType> {
    type_and_all(tr(t::VideoThumbnailerWindow_Video_files), &["mp4", "mkv", "webm", "avi", "mov", "wmv", "m4v", "mpg", "mpeg", "flv"])
}

/// The directory indexer's CSS file: CSS files, then every file.
pub(crate) fn css_types() -> Vec<FileType> {
    type_and_all(tr(t::DirectoryIndexerWindow_CSS_files), &["css"])
}

/// The backup to import (`*.sxb`).
pub(crate) fn backup_types() -> Vec<FileType> {
    vec![FileType::new(tr(m::ApplicationSettingsWindow_ShareXBackup), &["sxb"])]
}

/// The custom uploaders to import (`*.sxcu`).
pub(crate) fn custom_uploader_types() -> Vec<FileType> {
    vec![FileType::new(tr(m::CustomUploaderSettingsWindow_CustomUploaderFileType), &["sxcu"])]
}

/// A custom sound (`PickFileAsync(ChooseAudioFile, WaveAudio, "*.wav")`).
pub(crate) fn wave_types() -> Vec<FileType> {
    vec![FileType::new(tr(m::TaskSettingsWindow_WaveAudio), &["wav"])]
}

/// Every file (`FilePickerFileTypes.All`), as a list.
pub(crate) fn every_file_types() -> Vec<FileType> {
    vec![all_files()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(types: &[FileType], index: usize) -> String {
        types[index].pattern()
    }

    #[test]
    fn the_gif_trimmer_lists_gifs_then_all_files() {
        let gif = gif_trimmer_types();
        assert_eq!(pattern(&gif, 0), "*.gif");
        assert_eq!(gif[1], FileType::all(tr(t::VideoTrimmer_AllFiles)));
    }

    #[test]
    fn the_video_tools_list_their_own_videos_then_all() {
        let converter = video_converter_types();
        assert_eq!(pattern(&converter, 0), "*.mp4;*.mkv;*.webm;*.avi;*.mov;*.m4v;*.wmv;*.gif;*.webp;*.png;*.apng");
        assert_eq!(converter[1], all_files());
        let thumbnailer = video_thumbnailer_types();
        assert_eq!(pattern(&thumbnailer, 0), "*.mp4;*.mkv;*.webm;*.avi;*.mov;*.wmv;*.m4v;*.mpg;*.mpeg;*.flv");
        assert_eq!(thumbnailer[1], all_files());
    }

    #[test]
    fn the_single_format_pickers_list_only_their_format() {
        assert_eq!(css_types().iter().map(FileType::pattern).collect::<Vec<_>>(), ["*.css", "*.*"]);
        assert_eq!(pattern(&backup_types(), 0), "*.sxb");
        assert_eq!(backup_types().len(), 1);
        assert_eq!(pattern(&custom_uploader_types(), 0), "*.sxcu");
        assert_eq!(pattern(&wave_types(), 0), "*.wav");
        assert_eq!(every_file_types(), vec![all_files()]);
    }

}
