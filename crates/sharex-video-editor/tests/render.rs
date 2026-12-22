//! The pictures the compositor draws, from real files.

mod support;

use sharex_ffmpeg::{sys, DecodeOptions, Frame};
use sharex_video_editor::compositor::{hit_test, Compositor};
use sharex_video_editor::model::{Insets, MediaKind, Placement, Project, TrackKind};
use sharex_video_editor::probe::probe;
use sharex_video_editor::source::VideoSource;
use sharex_video_editor::time::{FrameRate, Time};
use support::{available, grey, near, pixel, Folder, Video};

fn frame(n: i64) -> Time {
    FrameRate::FPS_30.time_of(n)
}

#[test]
fn every_picture_is_the_right_one() {
    if !available() {
        return;
    }
    let folder = Folder::new("exact");
    let path = folder.file("a.mp4");
    Video::default().write(&path);
    for hardware in [false, true] {
        let mut source = VideoSource::open(&path, DecodeOptions { threads: 0, hardware }).unwrap();
        // Forward, back, far, near a key frame, between two pictures, before the start and past the end.
        for n in [0, 1, 2, 3, 30, 31, 29, 28, 5, 59, 0, 44, 45, 12] {
            let picture = source.picture_at(frame(n)).unwrap();
            assert_eq!(picture.time, frame(n), "hardware {hardware}");
            let y = i32::from(picture.frame.plane(0, 1).unwrap()[10]);
            assert!((y - i32::from(support::luma(n))).abs() <= 2, "picture {n} is {y}");
        }
        assert_eq!(source.picture_at(frame(7) + Time::from_seconds(0.02)).unwrap().time, frame(7));
        assert_eq!(source.picture_at(Time::from_seconds(-1.0)).unwrap().time, Time::ZERO);
        assert_eq!(source.picture_at(Time::from_seconds(100.0)).unwrap().time, frame(59));
        assert_eq!(source.picture_at(frame(59)).unwrap().time, frame(59));
        assert_eq!(source.picture_at(frame(3)).unwrap().time, frame(3));
    }
}

#[test]
fn a_project_draws_its_clips() {
    if !available() {
        return;
    }
    let folder = Folder::new("project");
    let (video, logo) = (folder.file("a.mp4"), folder.file("logo.png"));
    Video::default().write(&video);
    image::RgbaImage::from_fn(100, 100, |x, y| if y >= 50 { image::Rgba([0, 0, 255, 255]) } else if x < 50 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 255, 0, 128]) }).save(&logo).unwrap();

    let (video, logo) = (probe(&video).unwrap(), probe(&logo).unwrap());
    assert_eq!((video.kind, video.width, video.height, video.has_audio), (MediaKind::Video, 640, 360, true));
    assert_eq!((video.duration, video.rate), (Time::from_seconds(2.0), Some(FrameRate::FPS_30)));
    assert_eq!((logo.kind, logo.width, logo.height, logo.has_audio), (MediaKind::Image, 100, 100, false));

    let mut p = Project::default();
    p.adopt_canvas(&video);
    assert_eq!((p.canvas.width, p.canvas.height), (640, 360));
    let main = p.main_track().unwrap();
    let m = p.add_media(video);
    let clip = p.new_clip(m).unwrap();
    let id = clip.id;
    p.insert(main, clip, Time::ZERO).unwrap();
    // The first second goes, the rest plays twice as fast.
    let right = p.split(frame(30), &[])[0];
    p.delete(&[id]);
    p.set_speed(right, 2.0);
    assert_eq!(p.duration(), Time::from_seconds(0.5));

    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    for n in [0, 3, 14, 7] {
        let image = c.render(&p, frame(n), (320, 180)).unwrap();
        let g = grey(30 + n * 2);
        assert!(near(pixel(&image, 0.5, 0.5), [g; 3], 3), "frame {n}: {:?}, not {g}", pixel(&image, 0.5, 0.5));
        assert!(near(pixel(&image, 0.002, 0.002), [g; 3], 3), "it reaches the corner");
    }
    let after = c.render(&p, frame(20), (320, 180)).unwrap();
    assert_eq!(pixel(&after, 0.5, 0.5), [0; 3], "nothing plays after the end");

    // An image over it, half its fitting size, in the lower right quarter.
    let l = p.add_media(logo);
    let track = p.add_track(TrackKind::Visual);
    let clip = p.new_clip(l).unwrap();
    let over = clip.id;
    p.insert(track, clip, Time::ZERO).unwrap();
    p.clip_mut(over).unwrap().placement = Placement { x: 0.25, y: 0.25, scale: 0.5, ..Default::default() };
    let image = c.render(&p, Time::ZERO, (640, 360)).unwrap();
    let g = grey(30);
    // It is 180 pixels large, around (480, 270).
    let at = |image, x: f64, y: f64| pixel(image, (480.0 + x) / 640.0, (270.0 + y) / 360.0);
    assert!(near(at(&image, -45.0, -45.0), [255, 0, 0], 2));
    assert!(near(at(&image, 45.0, -45.0), [g / 2, (255 + g) / 2, g / 2], 4), "{:?}", at(&image, 45.0, -45.0));
    assert!(near(at(&image, 0.0, 45.0), [0, 0, 255], 2));
    assert!(near(at(&image, -95.0, 0.0), [g; 3], 3) && near(at(&image, 0.0, -95.0), [g; 3], 3), "it has the right size");

    // A quarter turn clockwise puts red at the upper right, a flip puts it at the upper left again.
    p.clip_mut(over).unwrap().placement.rotation = 90.0;
    let image = c.render(&p, Time::ZERO, (640, 360)).unwrap();
    assert!(near(at(&image, 45.0, -45.0), [255, 0, 0], 2) && near(at(&image, -45.0, 0.0), [0, 0, 255], 2));
    p.clip_mut(over).unwrap().placement.rotation = 0.0;
    p.clip_mut(over).unwrap().placement.flip_x = true;
    let image = c.render(&p, Time::ZERO, (640, 360)).unwrap();
    assert!(near(at(&image, 45.0, -45.0), [255, 0, 0], 2));
    // The lower half alone, at the same scale: 320 x 160, blue to its very edge.
    p.clip_mut(over).unwrap().placement = Placement { x: 0.0, y: 0.0, scale: 0.5, crop: Insets { top: 0.5, ..Default::default() }, ..Default::default() };
    let image = c.render(&p, Time::ZERO, (640, 360)).unwrap();
    let blue = |x: f64, y: f64| near(pixel(&image, x / 640.0, y / 360.0), [0, 0, 255], 2);
    assert!(blue(320.0, 180.0) && blue(161.0, 101.0) && blue(478.0, 258.0) && !blue(158.0, 180.0) && !blue(320.0, 98.0), "the crop fits the canvas by its own size");

    // A click finds the topmost clip.
    assert_eq!(hit_test(&p, Time::ZERO, (0.5, 0.5)), Some(over));
    assert_eq!(hit_test(&p, Time::ZERO, (0.05, 0.5)), Some(right));
    // A hidden track isn't drawn.
    p.tracks[0].hidden = true;
    let image = c.render(&p, Time::ZERO, (640, 360)).unwrap();
    assert!(near(pixel(&image, 0.5, 0.5), [g; 3], 3));
    assert_eq!(hit_test(&p, Time::ZERO, (0.5, 0.5)), Some(right));
    assert!(c.broken().is_empty());
}

#[test]
fn the_encoder_gets_the_same_colours() {
    if !available() {
        return;
    }
    let folder = Folder::new("nv12");
    let path = folder.file("red.png");
    image::RgbaImage::from_pixel(64, 64, image::Rgba([200, 60, 20, 255])).save(&path).unwrap();
    let mut p = Project::default();
    let media = probe(&path).unwrap();
    p.adopt_canvas(&media);
    let m = p.add_media(media);
    let clip = p.new_clip(m).unwrap();
    p.insert(p.main_track().unwrap(), clip, Time::ZERO).unwrap();
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    let mut frame = Frame::video(sys::AV_PIX_FMT_NV12, 64, 64).unwrap();
    c.render_nv12(&p, Time::ZERO, &mut frame).unwrap();
    // BT.709: Y = 16 + 219 * (0.2126 * 200 + 0.7152 * 60 + 0.0722 * 20) / 255.
    let y = i32::from(frame.plane(0, 64).unwrap()[33 * frame.stride(0) as usize + 32]);
    let uv = &frame.plane(1, 32).unwrap()[16 * frame.stride(1) as usize + 32..][..2];
    let luma = 0.2126 * 200.0 + 0.7152 * 60.0 + 0.0722 * 20.0;
    let expected = [16.0 + 219.0 * luma / 255.0, 128.0 + 224.0 * (20.0 - luma) / 1.8556 / 255.0, 128.0 + 224.0 * (200.0 - luma) / 1.5748 / 255.0].map(|v: f64| v.round() as i32);
    assert!(near([y, uv[0].into(), uv[1].into()], expected, 1), "{y} {uv:?}, not {expected:?}");
}

#[test]
fn a_missing_file_leaves_the_rest() {
    if !available() {
        return;
    }
    let folder = Folder::new("missing");
    let path = folder.file("a.png");
    image::RgbaImage::from_pixel(32, 32, image::Rgba([9, 9, 9, 255])).save(&path).unwrap();
    let mut p = Project::default();
    let m = p.add_media(probe(&path).unwrap());
    let clip = p.new_clip(m).unwrap();
    p.insert(p.main_track().unwrap(), clip, Time::ZERO).unwrap();
    std::fs::rename(&path, folder.file("b.png")).unwrap();
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    assert_eq!(pixel(&c.render(&p, Time::ZERO, (64, 64)).unwrap(), 0.5, 0.5), [0; 3]);
    assert!(c.broken().contains_key(&path));
    std::fs::rename(folder.file("b.png"), &path).unwrap();
    c.forget_broken();
    assert_eq!(pixel(&c.render(&p, Time::ZERO, (64, 64)).unwrap(), 0.5, 0.5), [9; 3]);
}
