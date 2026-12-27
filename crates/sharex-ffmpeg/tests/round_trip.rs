//! Writes a small video with sound and reads it back.

use sharex_ffmpeg::{sys, AudioSettings, DecodeOptions, Decoder, Encoder, FilterGraph, Frame, Input, Kind, Output, Packet, Rational, Resampler, Scaler, VideoSettings};
use std::path::{Path, PathBuf};

const FRAMES: i64 = 45;
const RATE: u32 = 48_000;

/// Whether the libraries are there. They are on every system ShareX has a pinned build for; Intel Macs have none.
fn available() -> bool {
    match sharex_ffmpeg::init() {
        Ok(()) => true,
        Err(e) if e.is_missing_library() && cfg!(all(target_os = "macos", target_arch = "x86_64")) => false,
        Err(e) => panic!("{e}"),
    }
}

fn file(name: &str) -> PathBuf {
    sharex_test_support::temp_path(format!("ffmpeg-{name}"))
}

/// 1.5 s at 30 fps, each picture a grey that says its number, and a 440 Hz tone.
fn write(path: &Path) {
    let mut output = Output::create(path, "mp4").unwrap();
    let settings = VideoSettings {
        width: 320,
        height: 180,
        frame_rate: Rational::new(30, 1),
        format: sys::AV_PIX_FMT_YUV420P,
        bit_rate: 0,
        key_interval: 15,
        options: &[("preset", "ultrafast".to_owned()), ("crf", "10".to_owned())],
    };
    let mut video = Encoder::video("libx264", &output, &settings).unwrap();
    let mut audio = Encoder::audio("aac", &output, sys::AV_SAMPLE_FMT_FLTP, AudioSettings { sample_rate: RATE, bit_rate: 128_000, ..Default::default() }).unwrap();
    let (v, a) = (output.add(&video).unwrap(), output.add(&audio).unwrap());
    output.begin(&[("movflags", "+faststart")]).unwrap();
    for n in 0..FRAMES {
        let mut frame = Frame::video(sys::AV_PIX_FMT_YUV420P, 320, 180).unwrap();
        frame.plane_mut(0, 180).unwrap().fill(20 + n as u8 * 4);
        frame.plane_mut(1, 90).unwrap().fill(128);
        frame.plane_mut(2, 90).unwrap().fill(128);
        frame.set_pts(n);
        video.encode(Some(&frame), &mut output, v).unwrap();
    }
    video.encode(None, &mut output, v).unwrap();
    let size = audio.frame_size().unwrap();
    let mut graph = FilterGraph::audio(RATE, "anull").unwrap();
    for block in 0..(RATE as usize * 3 / 2 / size) {
        let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLT, RATE, size).unwrap();
        for (i, s) in frame.stereo_mut().unwrap().as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let t = (block * size + i) as f32 / RATE as f32;
            *s = [(t * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2];
        }
        frame.set_pts((block * size) as i64);
        graph.push(Some(&frame)).unwrap();
        while let Some(same) = graph.pull().unwrap() {
            assert_eq!(same.stereo().unwrap(), frame.stereo().unwrap());
        }
        // The AAC encoder takes each channel in a plane of its own.
        let mut split = Frame::audio(sys::AV_SAMPLE_FMT_FLTP, RATE, size).unwrap();
        split.fill(frame.stereo().unwrap());
        split.set_pts((block * size) as i64);
        audio.encode(Some(&split), &mut output, a).unwrap();
    }
    audio.encode(None, &mut output, a).unwrap();
    output.finish().unwrap();
}

fn decode_from(input: &mut Input, stream: usize, options: DecodeOptions) -> Vec<Frame> {
    let mut decoder = Decoder::open(input, stream, options).unwrap();
    let (mut packet, mut frames) = (Packet::new().unwrap(), Vec::new());
    loop {
        let more = input.read(&mut packet).unwrap();
        if more && packet.stream() != stream {
            continue;
        }
        assert!(decoder.send(more.then_some(&packet)).unwrap());
        while let Some(frame) = decoder.receive().unwrap() {
            frames.push(frame);
        }
        if !more {
            return frames;
        }
    }
}

#[test]
fn a_written_file_reads_back() {
    if !available() {
        return;
    }
    // Letters outside the system's code page are fine in a name.
    let path = file("çalışma 動画.mp4");
    write(&path);
    let mut input = Input::open(&path).unwrap();
    let video = input.best(Kind::Video).unwrap().clone();
    let audio = input.best(Kind::Audio).unwrap().clone();
    assert_eq!((video.width, video.height, video.rotation, video.codec.as_str()), (320, 180, 0, "h264"));
    assert_eq!(video.frame_rate, Some(Rational::new(30, 1)));
    assert!((video.duration.unwrap() - 1.5).abs() < 0.01);
    assert_eq!((audio.sample_rate, audio.channels), (RATE, 2));

    for hardware in [false, true] {
        let mut input = Input::open(&path).unwrap();
        let frames = decode_from(&mut input, video.index, DecodeOptions { threads: 2, hardware });
        assert_eq!(frames.len() as i64, FRAMES, "hardware {hardware}");
        for (n, frame) in frames.iter().enumerate() {
            let expected = 20 + n as i32 * 4;
            let grey = i32::from(frame.plane(0, 180).unwrap()[90 * frame.stride(0) as usize + 160]);
            assert!((grey - expected).abs() <= 3, "frame {n} is {grey}, not {expected}");
            let seconds = (frame.timestamp() - video.start) as f64 * video.time_base.as_f64();
            assert!((seconds - n as f64 / 30.0).abs() < 0.001, "frame {n} is at {seconds}");
        }
    }

    // A seek lands on the key frame before.
    let target = video.start + sharex_ffmpeg::rescale(20, Rational::new(1, 30), video.time_base);
    input.seek(video.index, target).unwrap();
    let first = &decode_from(&mut input, video.index, DecodeOptions::default())[0];
    let n = sharex_ffmpeg::rescale(first.timestamp() - video.start, video.time_base, Rational::new(1, 30));
    assert_eq!(n, 15);

    // To RGB: a grey stays a grey, of the brightness the limited range means.
    let rgb = Scaler::default().convert(first, sys::AV_PIX_FMT_BGRA, 160, 90).unwrap();
    let pixel = &rgb.plane(0, 90).unwrap()[45 * rgb.stride(0) as usize + 80 * 4..][..4];
    let expected = (f64::from(20 + 15 * 4 - 16) * 255.0 / 219.0).round() as i32;
    assert!(pixel[..3].iter().all(|&c| (i32::from(c) - expected).abs() <= 4), "{pixel:?}, not {expected}");
    assert_eq!(pixel[3], 255);

    // The sound, at another rate.
    drop(input);
    let mut input = Input::open(&path).unwrap();
    let (mut resampler, mut samples) = (Resampler::new(44_100), Vec::new());
    for frame in decode_from(&mut input, audio.index, DecodeOptions::default()) {
        resampler.push(&frame, &mut samples).unwrap();
    }
    resampler.finish(&mut samples).unwrap();
    let seconds = samples.len() as f64 / 2.0 / 44_100.0;
    assert!((seconds - 1.5).abs() < 0.06, "{seconds}");
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 0.5).abs() < 0.1, "{peak}");
    drop(input);
    std::fs::remove_file(&path).unwrap();
}

/// Three seconds of silence, then two of noise: an encoder that spends its bits as they are needed makes the first part small.
fn write_uneven(path: &Path, format: &str, codec: &str, options: &[(&str, &str)]) {
    let mut output = Output::create(path, format).unwrap();
    let samples_as = if codec == "libopus" { sys::AV_SAMPLE_FMT_FLT } else { sys::AV_SAMPLE_FMT_FLTP };
    let mut audio = Encoder::audio(codec, &output, samples_as, AudioSettings { sample_rate: RATE, bit_rate: 128_000, ..Default::default() }).unwrap();
    let stream = output.add(&audio).unwrap();
    output.begin(options).unwrap();
    let size = audio.frame_size().unwrap();
    let mut seed = 1u32;
    for block in 0..RATE as usize * 5 / size {
        let samples: Vec<f32> = (0..size * 2)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if block * size < RATE as usize * 3 { 0.0 } else { (seed >> 8) as f32 / (1 << 24) as f32 - 0.5 }
            })
            .collect();
        let mut frame = Frame::audio(samples_as, RATE, size).unwrap();
        frame.fill(&samples);
        frame.set_pts((block * size) as i64);
        audio.encode(Some(&frame), &mut output, stream).unwrap();
    }
    audio.encode(None, &mut output, stream).unwrap();
    output.finish().unwrap();
}

#[test]
fn the_length_is_found_when_the_file_does_not_say() {
    if !available() {
        return;
    }
    for (name, format, codec, options) in [("a.aac", "adts", "aac", &[][..]), ("a.webm", "webm", "libopus", &[("live", "1")][..]), ("a.m4a", "ipod", "aac", &[][..])] {
        let path = file(name);
        write_uneven(&path, format, codec, options);
        let mut input = Input::open(&path).unwrap();
        let sound = input.best(Kind::Audio).unwrap().clone();
        assert_eq!(sound.duration.is_some(), name == "a.m4a", "{name}: {:?}", sound.duration);
        let length = input.length(sound.index).unwrap().unwrap();
        assert!((length - 5.0).abs() < 0.06, "{name}: {length}");
        drop(input);
        std::fs::remove_file(&path).unwrap();
    }
}

#[test]
fn faster_sound_is_shorter() {
    if !available() {
        return;
    }
    let mut graph = FilterGraph::audio(RATE, "atempo=2").unwrap();
    let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLT, RATE, RATE as usize).unwrap();
    frame.stereo_mut().unwrap().fill(0.25);
    frame.set_pts(0);
    graph.push(Some(&frame)).unwrap();
    graph.push(None).unwrap();
    let mut samples = 0;
    while let Some(out) = graph.pull().unwrap() {
        samples += out.samples();
    }
    assert!((samples as i64 - 24_000).abs() < 1_500, "{samples}");
}

#[test]
fn a_file_that_is_not_media_is_an_error() {
    if !available() {
        return;
    }
    let path = file("text.mp4");
    std::fs::write(&path, "not a video").unwrap();
    assert!(Input::open(&path).is_err());
    std::fs::remove_file(&path).unwrap();
    let missing = Input::open(&path).err().unwrap();
    assert!(missing.to_string().contains("No such file"), "{missing}");
    assert!(!missing.is_missing_library());
}
