//! Writes sound in every format the editors use and reads it back.

use sharex_ffmpeg::{sys, AudioSettings, Output};
use sharex_media::sound::{SoundReader, SoundWriter};
use std::path::Path;

/// Whether the libraries are there. They are on every system ShareX has a pinned build for; Intel Macs have none.
fn available() -> bool {
    match sharex_ffmpeg::init() {
        Ok(()) => true,
        Err(e) if e.is_missing_library() && cfg!(all(target_os = "macos", target_arch = "x86_64")) => false,
        Err(e) => panic!("{e}"),
    }
}

/// Half a second of a tone, in one channel or in two that differ.
fn tone(rate: u32, channels: u8) -> Vec<f32> {
    (0..rate / 2).flat_map(|i| (0..channels).map(move |c| (i as f32 * 0.05 * f32::from(c + 1)).sin() * 0.5)).collect()
}

fn write(path: &Path, container: &str, encoder: &str, format: sys::AVSampleFormat, settings: AudioSettings, samples: &[f32]) {
    let mut output = Output::create(path, container).unwrap();
    let mut writer = SoundWriter::open(encoder, format, settings, &mut output).unwrap();
    output.begin(&[]).unwrap();
    // In parts that don't match the frames.
    for part in samples.chunks(1000 * usize::from(settings.channels)) {
        writer.write(part, &mut output).unwrap();
    }
    writer.finish(&mut output).unwrap();
    output.finish().unwrap();
}

fn read(path: &Path, rate: u32, channels: Option<u8>) -> (Vec<f32>, u8) {
    let mut reader = SoundReader::open(path, rate, channels).unwrap();
    let mut out = Vec::new();
    while reader.read(&mut out).unwrap() {}
    (out, reader.channels())
}

#[test]
fn what_loses_nothing_reads_back_the_same() {
    if !available() {
        return;
    }
    let folder = sharex_test_support::temp_dir("media-sound");
    for (container, encoder, format, bits, step) in [
        ("wav", "pcm_s16le", sys::AV_SAMPLE_FMT_S16, 0, 1.0 / 32_768.0),
        ("wav", "pcm_s24le", sys::AV_SAMPLE_FMT_S32, 0, 1.0 / 8_388_608.0),
        ("wav", "pcm_f32le", sys::AV_SAMPLE_FMT_FLT, 0, 0.0),
        ("flac", "flac", sys::AV_SAMPLE_FMT_S16, 16, 1.0 / 32_768.0),
        ("flac", "flac", sys::AV_SAMPLE_FMT_S32, 24, 1.0 / 8_388_608.0),
    ] {
        for (rate, channels) in [(44_100, 2), (48_000, 1)] {
            let path = folder.join(format!("{encoder}-{bits}-{channels}.{container}"));
            let samples = tone(rate, channels);
            write(&path, container, encoder, format, AudioSettings { sample_rate: rate, bit_rate: 0, channels, bits, quality: None }, &samples);
            let (back, has) = read(&path, rate, None);
            assert_eq!((has, back.len()), (channels, samples.len()), "{encoder}");
            let off = back.iter().zip(&samples).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(off <= step, "{encoder}: {off}");
        }
    }
}

#[test]
fn small_files_sound_nearly_the_same() {
    if !available() {
        return;
    }
    let folder = sharex_test_support::temp_dir("media-sound-small");
    let samples = tone(48_000, 2);
    let loud = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
    for (container, encoder, format) in [
        ("mp3", "libmp3lame", sys::AV_SAMPLE_FMT_FLTP),
        ("ogg", "libvorbis", sys::AV_SAMPLE_FMT_FLTP),
        ("opus", "libopus", sys::AV_SAMPLE_FMT_FLT),
        ("ipod", "aac", sys::AV_SAMPLE_FMT_FLTP),
    ] {
        // FFmpeg's libraries for macOS are without it.
        if encoder == "libvorbis" && cfg!(target_os = "macos") {
            continue;
        }
        let path = folder.join(format!("a.{encoder}"));
        write(&path, container, encoder, format, AudioSettings { sample_rate: 48_000, bit_rate: 192_000, ..Default::default() }, &samples);
        let (back, channels) = read(&path, 48_000, None);
        assert_eq!(channels, 2);
        assert!(back.len().abs_diff(samples.len()) < 4096 * 2, "{encoder}: {} and {}", back.len(), samples.len());
        assert!((loud(&back) / loud(&samples) - 1.0).abs() < 0.05, "{encoder}: {} and {}", loud(&back), loud(&samples));
    }
}
