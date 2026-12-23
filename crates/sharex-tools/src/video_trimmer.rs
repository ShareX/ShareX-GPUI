//! The Video trimmer's export (`ShareX.Tools/Tools/VideoTrimmer/VideoTrimmerService.cs`) and its time fields
//! (`VideoTrimmerViewModel.FormatTime`, `TryParseTime`). Playback and the filmstrip are `sharex_media`'s; this is the
//! FFmpeg part: a lossless stream copy, or an exact H.264 / AAC re-encode, written to a temporary file first and moved
//! over the destination only when FFmpeg succeeded, so a cancelled or failed export leaves an existing file alone.

use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// `Timestamp`: seconds with up to six decimals and no trailing zeros (`0.######`).
pub fn timestamp(seconds: f64) -> String {
    let text = format!("{seconds:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}

/// `FormatTime`: `hh:mm:ss.fff`, with the hours counting past a day.
pub fn format_time(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).floor() as u64;
    let (h, m, s, f) = (ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000);
    format!("{h:02}:{m:02}:{s:02}.{f:03}")
}

/// `TryParseTime`: `h:mm:ss.fff`, with whole hours and minutes and the seconds below 60.
pub fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    let [hours, minutes, seconds] = parts[..] else { return None };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(hours) || !digits(minutes) {
        return None;
    }
    // `NumberStyles.AllowDecimalPoint`: digits with at most one point, no sign or exponent.
    if seconds.is_empty() || seconds == "." || !seconds.bytes().all(|b| b.is_ascii_digit() || b == b'.') || seconds.matches('.').count() > 1 {
        return None;
    }
    let (h, m, s) = (hours.parse::<u64>().ok()?, minutes.parse::<u64>().ok()?, seconds.parse::<f64>().ok()?);
    if m > 59 || !(0.0..60.0).contains(&s) {
        return None;
    }
    let total = h as f64 * 3600.0 + m as f64 * 60.0 + s;
    total.is_finite().then_some(total)
}

/// The extension the export must have: the source's for a stream copy, `.mp4` for a re-encode.
pub fn output_extension(input: &Path, precise: bool) -> String {
    if precise {
        return ".mp4".to_owned();
    }
    input.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
}

/// The name the save dialog suggests: `{name}-trimmed{ext}`.
pub fn suggested_name(input: &Path, precise: bool) -> String {
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{stem}-trimmed{}", output_extension(input, precise))
}

/// `BuildTrimArguments`. Without an `end` everything after `start` stays.
pub fn build_args(input: &Path, output: &Path, start: f64, end: Option<f64>, precise: bool) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-v", "error"].map(String::from).to_vec();
    args.extend(crate::FFMPEG_LOCAL_INPUT.map(String::from));
    args.push("-ss".into());
    args.push(timestamp(start));
    args.push("-i".into());
    args.push(input.to_string_lossy().into_owned());
    if let Some(end) = end {
        args.push("-t".into());
        args.push(timestamp(end - start));
    }
    args.extend(["-map", "0:V:0", "-map", "0:a?", "-map_chapters", "-1"].map(String::from));
    if precise {
        args.extend(
            [
                "-c:v", "libx264", "-preset", "fast", "-crf", "18", "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k",
                "-movflags", "+faststart",
            ]
            .map(String::from),
        );
    } else {
        args.extend(["-map", "0:s?", "-c", "copy", "-avoid_negative_ts", "make_zero"].map(String::from));
    }
    args.extend(["-progress", "pipe:1", "-nostats", "-n"].map(String::from));
    args.push(output.to_string_lossy().into_owned());
    args
}

/// `-progress pipe:1`: how far along the export is, in percent of `length` seconds.
pub fn parse_progress(line: &str, length: f64) -> Option<f64> {
    let us: i64 = line.strip_prefix("out_time_us=")?.trim().parse().ok()?;
    (length > 0.0).then(|| (us as f64 / 1_000_000.0 / length * 100.0).clamp(0.0, 100.0))
}

/// Why an export was refused or failed. The window words them (`VideoTrimmer_*`).
#[derive(Debug, PartialEq)]
pub enum TrimError {
    /// The range is not within the video.
    Range,
    /// The output is the source itself (`VideoTrimmer_SourceOverwrite`).
    SourceOverwrite,
    /// The output has to end in this extension (`VideoTrimmer_OutputExtension`).
    Extension(String),
    /// FFmpeg wrote nothing (`VideoTrimmer_EmptyOutput`).
    EmptyOutput,
    /// FFmpeg failed: its error output, or what went wrong around it.
    Failed(String),
}

impl std::fmt::Display for TrimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrimError::Range => f.write_str("the trim range is outside the video"),
            TrimError::SourceOverwrite => f.write_str("the trimmed video cannot replace the original"),
            TrimError::Extension(e) => write!(f, "use the {e} extension for this export mode"),
            TrimError::EmptyOutput => f.write_str("FFmpeg did not produce an output video"),
            TrimError::Failed(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for TrimError {}

/// How an export ended.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Saved,
    Cancelled,
}

/// `TrimAsync`'s same-file guard: `Path.GetFullPath` of both compared ignoring case on every system, or the same
/// file reached another way. A trim over its own source would delete the source when the result replaces it.
fn same_file(a: &Path, b: &Path) -> bool {
    crate::animated_gif_trimmer::same_path(a, b)
}

/// Checks a trim before FFmpeg runs (`TrimAsync`'s guards).
pub fn check(input: &Path, output: &Path, start: f64, end: f64, duration: f64, precise: bool) -> std::result::Result<(), TrimError> {
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start || end > duration {
        return Err(TrimError::Range);
    }
    if same_file(input, output) {
        return Err(TrimError::SourceOverwrite);
    }
    let extension = output_extension(input, precise);
    let actual = output.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    if !actual.eq_ignore_ascii_case(&extension) {
        return Err(TrimError::Extension(extension));
    }
    Ok(())
}

/// The temporary file next to `output` that FFmpeg writes (`.sharex-trim-{guid}{ext}`).
fn temporary_path(output: &Path, extension: &str) -> PathBuf {
    let folder = std::path::absolute(output).ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    folder.join(format!(".sharex-trim-{:x}{:x}{extension}", std::process::id(), unique))
}

/// Deletes the temporary file however the export ends.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// `TrimAsync`: cuts `start..end` of `input` into `output` with FFmpeg, reporting the percentage, until it ends or
/// `cancel` is set (FFmpeg is killed then, as `process.Kill`). An `end` at the video's leaves no length for FFmpeg to stop
/// at: its sound can go on a little after the last picture.
#[allow(clippy::too_many_arguments)]
pub fn trim(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    start: f64,
    end: f64,
    duration: f64,
    precise: bool,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(f64),
) -> std::result::Result<Outcome, TrimError> {
    check(input, output, start, end, duration, precise)?;
    let extension = output_extension(input, precise);
    let temporary = Temporary(temporary_path(output, &extension));
    let failed = |e: anyhow::Error| TrimError::Failed(format!("{e:#}"));
    let ended = run(ffmpeg, &build_args(input, &temporary.0, start, (end < duration).then_some(end), precise), end - start, &cancel, &mut progress).map_err(failed)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(Outcome::Cancelled);
    }
    if let Err(log) = ended {
        return Err(TrimError::Failed(log));
    }
    if std::fs::metadata(&temporary.0).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(TrimError::EmptyOutput);
    }
    // `File.Move(temporary, output, true)`: the rename replaces an existing file, which stays when it fails.
    std::fs::rename(&temporary.0, output).context("moving the trimmed video into place").map_err(failed)?;
    Ok(Outcome::Saved)
}

/// Runs FFmpeg; `Err` inside is its error output when it failed.
fn run(ffmpeg: &Path, args: &[String], length: f64, cancel: &AtomicBool, progress: &mut impl FnMut(f64)) -> Result<std::result::Result<(), String>> {
    let mut child = crate::sys::background_command(ffmpeg)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("starting FFmpeg")?;
    let stdout = child.stdout.take().context("FFmpeg's output")?;
    let mut stderr = child.stderr.take().context("FFmpeg's errors")?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let out_reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    // The last 32 KB of the error output.
    let err_reader = std::thread::spawn(move || {
        let mut log = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            log.extend_from_slice(&buf[..n]);
            if log.len() > 32768 {
                log.drain(..log.len() - 32768);
            }
        }
        String::from_utf8_lossy(&log).trim().to_owned()
    });
    let status = loop {
        while let Ok(line) = rx.try_recv() {
            if let Some(p) = parse_progress(&line, length) {
                progress(p);
            }
        }
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = out_reader.join();
    let log = err_reader.join().unwrap_or_default();
    while let Ok(line) = rx.try_recv() {
        if let Some(p) = parse_progress(&line, length) {
            progress(p);
        }
    }
    Ok(match status {
        Some(s) if !s.success() => Err(if log.is_empty() { format!("FFmpeg exited with {s}") } else { log }),
        _ => Ok(()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_reached_through_a_parent_folder_or_another_case_is_refused() {
        let dir = sharex_test_support::temp_path("trim-same");
        let source = dir.join("a.mp4");
        for output in [dir.join("x").join("..").join("a.mp4"), dir.join("A.MP4"), dir.join(".").join("a.mp4")] {
            assert_eq!(check(&source, &output, 0.0, 1.0, 2.0, false), Err(TrimError::SourceOverwrite), "{}", output.display());
        }
    }

    #[test]
    fn timestamps_drop_trailing_zeros() {
        assert_eq!(timestamp(0.0), "0");
        assert_eq!(timestamp(1.5), "1.5");
        assert_eq!(timestamp(12.0), "12");
        assert_eq!(timestamp(0.1234567), "0.123457");
        assert_eq!(timestamp(83.25), "83.25");
    }

    #[test]
    fn times_format_and_parse_like_the_fields() {
        assert_eq!(format_time(0.0), "00:00:00.000");
        assert_eq!(format_time(3725.5), "01:02:05.500");
        assert_eq!(format_time(-1.0), "00:00:00.000");
        assert_eq!(format_time(100.0 * 3600.0), "100:00:00.000");
        assert_eq!(parse_time("01:02:05.500"), Some(3725.5));
        assert_eq!(parse_time(" 0:0:7 "), Some(7.0));
        assert_eq!(parse_time("00:60:00.000"), None);
        assert_eq!(parse_time("00:00:60"), None);
        assert_eq!(parse_time("00:01"), None);
        assert_eq!(parse_time("-1:00:00"), None);
        assert_eq!(parse_time("00:00:1e1"), None);
        assert_eq!(parse_time("00:00:."), None);
        assert_eq!(parse_time("a:00:00"), None);
    }

    #[test]
    fn names_and_extensions_follow_the_mode() {
        let input = Path::new("C:/videos/clip.mkv");
        assert_eq!(output_extension(input, false), ".mkv");
        assert_eq!(output_extension(input, true), ".mp4");
        assert_eq!(suggested_name(input, false), "clip-trimmed.mkv");
        assert_eq!(suggested_name(input, true), "clip-trimmed.mp4");
    }

    #[test]
    fn arguments_match_the_service() {
        let args = build_args(Path::new("in.mp4"), Path::new("out.mp4"), 1.5, Some(4.0), false);
        assert_eq!(
            args.join(" "),
            "-hide_banner -nostdin -v error -protocol_whitelist file,pipe -ss 1.5 -i in.mp4 -t 2.5 -map 0:V:0 -map 0:a? -map_chapters -1 -map 0:s? -c copy \
             -avoid_negative_ts make_zero -progress pipe:1 -nostats -n out.mp4"
        );
        let args = build_args(Path::new("in.mkv"), Path::new("out.mp4"), 0.0, Some(2.0), true);
        assert_eq!(
            args.join(" "),
            "-hide_banner -nostdin -v error -protocol_whitelist file,pipe -ss 0 -i in.mkv -t 2 -map 0:V:0 -map 0:a? -map_chapters -1 -c:v libx264 -preset fast \
             -crf 18 -vf pad=ceil(iw/2)*2:ceil(ih/2)*2 -pix_fmt yuv420p -c:a aac -b:a 192k -movflags +faststart -progress pipe:1 \
             -nostats -n out.mp4"
        );
        let args = build_args(Path::new("in.mp4"), Path::new("out.mp4"), 1.5, None, false);
        assert!(!args.contains(&"-t".to_owned()), "{args:?}");
    }

    #[test]
    fn progress_reads_out_time() {
        assert_eq!(parse_progress("out_time_us=1000000", 4.0), Some(25.0));
        assert_eq!(parse_progress("out_time_us=9000000", 4.0), Some(100.0));
        assert_eq!(parse_progress("out_time_us=N/A", 4.0), None);
        assert_eq!(parse_progress("frame=10", 4.0), None);
    }

    #[test]
    fn checks_refuse_bad_exports() {
        let input = Path::new("dir/clip.mp4");
        assert_eq!(check(input, Path::new("dir/out.mp4"), 0.0, 1.0, 2.0, false), Ok(()));
        assert_eq!(check(input, Path::new("dir/out.mp4"), 1.0, 1.0, 2.0, false), Err(TrimError::Range));
        assert_eq!(check(input, Path::new("dir/out.mp4"), 0.0, 3.0, 2.0, false), Err(TrimError::Range));
        assert_eq!(check(input, Path::new("dir/clip.mp4"), 0.0, 1.0, 2.0, false), Err(TrimError::SourceOverwrite));
        assert_eq!(check(input, Path::new("dir/out.mkv"), 0.0, 1.0, 2.0, false), Err(TrimError::Extension(".mp4".into())));
        assert_eq!(check(Path::new("a.mkv"), Path::new("b.MP4"), 0.0, 1.0, 2.0, true), Ok(()));
    }
}
