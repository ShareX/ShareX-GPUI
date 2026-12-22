//! Test videos whose pictures say which one they are.
#![allow(dead_code)]

use sharex_ffmpeg::{sys, AudioSettings, Encoder, Frame, Output, Rational, VideoSettings};
use std::path::{Path, PathBuf};

pub const RATE: u32 = 48_000;

/// Whether FFmpeg's libraries and a graphics device are there. The build puts the libraries on Windows and Linux; CI's
/// virtual machines may have no graphics device.
pub fn available() -> bool {
    match sharex_ffmpeg::init() {
        Ok(()) => {}
        Err(e) if e.is_missing_library() && cfg!(target_os = "macos") => return false,
        Err(e) => panic!("{e}"),
    }
    static GPU: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GPU.get_or_init(|| match sharex_video_editor::compositor::Compositor::new(Default::default()) {
        Ok(_) => true,
        Err(e) if cfg!(windows) => panic!("{e:#}"),
        Err(e) => {
            eprintln!("skipped: {e:#}");
            false
        }
    })
}

/// A folder that goes when the test ends.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sharex-video-editor-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The brightness (Y) of picture `n`: neighbours are 7 apart, so rounding can't mix them up.
pub fn luma(n: i64) -> u8 {
    30 + (n * 7 % 196) as u8
}

/// [`luma`] as an sRGB grey.
pub fn grey(n: i64) -> i32 {
    ((f64::from(luma(n)) - 16.0) * 255.0 / 219.0).round() as i32
}

pub struct Video {
    pub size: (u32, u32),
    pub fps: i32,
    pub frames: i64,
    pub key_interval: u32,
    /// A tone of this frequency, or no sound.
    pub tone: Option<f32>,
    /// How many samples after the first picture the sound begins.
    pub sound_from: i64,
    /// The video encoder.
    pub codec: &'static str,
    /// The kind of file.
    pub format: &'static str,
}

impl Default for Video {
    fn default() -> Self {
        Self { size: (640, 360), fps: 30, frames: 60, key_interval: 30, tone: Some(440.0), sound_from: 0, codec: "libx264", format: "mp4" }
    }
}

impl Video {
    pub fn write(&self, path: &Path) {
        let mut output = Output::create(path, self.format).unwrap();
        let (w, h) = self.size;
        let settings = VideoSettings {
            width: w,
            height: h,
            frame_rate: Rational::new(self.fps, 1),
            format: sys::AV_PIX_FMT_YUV420P,
            bit_rate: 0,
            key_interval: self.key_interval,
            // An encoder leaves what it doesn't know.
            options: &[("preset", "ultrafast".into()), ("crf", "8".into()), ("cpu-used", "8".into()), ("deadline", "realtime".into()), ("x265-params", "log-level=none".into())],
        };
        let mut video = Encoder::video(self.codec, &output, &settings).unwrap();
        let v = output.add(&video).unwrap();
        let mut audio = self.tone.map(|tone| {
            let e = Encoder::audio("aac", &output, sys::AV_SAMPLE_FMT_FLTP, AudioSettings { sample_rate: RATE, bit_rate: 192_000 }).unwrap();
            let a = output.add(&e).unwrap();
            (e, a, tone)
        });
        output.begin(&[]).unwrap();
        for n in 0..self.frames {
            let mut frame = Frame::video(sys::AV_PIX_FMT_YUV420P, w, h).unwrap();
            frame.plane_mut(0, h as usize).unwrap().fill(luma(n));
            frame.plane_mut(1, h as usize / 2).unwrap().fill(128);
            frame.plane_mut(2, h as usize / 2).unwrap().fill(128);
            frame.set_pts(n);
            video.encode(Some(&frame), &mut output, v).unwrap();
        }
        video.encode(None, &mut output, v).unwrap();
        if let Some((encoder, stream, tone)) = &mut audio {
            let size = encoder.frame_size().unwrap();
            let total = (self.frames * i64::from(RATE) / i64::from(self.fps)) as usize;
            for start in (0..total).step_by(size) {
                let samples: Vec<f32> = (start..start + size).flat_map(|i| [(i as f32 / RATE as f32 * *tone * std::f32::consts::TAU).sin() * 0.5; 2]).collect();
                let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLTP, RATE, size).unwrap();
                frame.fill_planar(&samples);
                frame.set_pts(self.sound_from + start as i64);
                encoder.encode(Some(&frame), &mut output, *stream).unwrap();
            }
            encoder.encode(None, &mut output, *stream).unwrap();
        }
        output.finish().unwrap();
    }
}

/// The colour of the pixel at a place in a picture (0 to 1), as red, green and blue.
pub fn pixel(image: &sharex_video_editor::compositor::Image, x: f64, y: f64) -> [i32; 3] {
    let (px, py) = ((x * f64::from(image.width)) as usize, (y * f64::from(image.height)) as usize);
    let p = &image.bgra[(py * image.width as usize + px) * 4..][..4];
    assert_eq!(p[3], 255, "a picture is opaque");
    [p[2], p[1], p[0]].map(i32::from)
}

pub fn near(a: [i32; 3], b: [i32; 3], by: i32) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by)
}
