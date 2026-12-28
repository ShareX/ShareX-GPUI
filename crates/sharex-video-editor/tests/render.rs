//! The pictures the compositor draws, from real files.

mod support;

use sharex_ffmpeg::{sys, DecodeOptions, Frame};
use sharex_video_editor::compositor::{Compositor, Image};
use sharex_video_editor::model::{Backdrop, Clip, Color, Content, Grade, Id, Insets, Look, MediaKind, Placement, Project, Region, RegionKind, Shape, Side, Text, TrackKind, Transition, TransitionKind, Zoom};
use sharex_video_editor::player::Player;
use sharex_video_editor::probe::probe;
use sharex_video_editor::scene::hit_test;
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
        assert_eq!((source.distance(Time::from_seconds(100.0)), source.distance(frame(3))), (Some(Time::ZERO), None));
        assert_eq!(source.picture_at(frame(59)).unwrap().time, frame(59));
        assert_eq!(source.picture_at(frame(3)).unwrap().time, frame(3));
    }
}

#[test]
fn a_damaged_video_shows_what_is_left() {
    if !available() {
        return;
    }
    let folder = Folder::new("damaged");
    for codec in ["libx264", "libx265", "libvpx-vp9"] {
        damaged(&folder.file("a.mp4"), codec);
    }
}

fn damaged(path: &std::path::Path, codec: &'static str) {
    Video { frames: 120, tone: None, codec, ..Default::default() }.write(path);
    let mut bytes = std::fs::read(path).unwrap();
    // The pictures' data starts after this name; two stretches of it are overwritten, and then its end.
    let data = bytes.windows(4).position(|w| w == b"mdat").unwrap();
    let length = u32::from_be_bytes(bytes[data - 4..data].try_into().unwrap()) as usize;
    let mut cut = bytes.clone();
    cut[data + length - 4 - length / 6..][..length / 6].fill(0xA5);
    for part in [length / 4, length / 2] {
        bytes[data + part..][..length / 12].fill(0xA5);
    }
    std::fs::write(path, cut).unwrap();
    for threads in [1, 0] {
        let mut source = VideoSource::open(path, DecodeOptions { threads, hardware: false }).unwrap();
        for n in (0..120).chain([119, 5]) {
            source.picture_at(frame(n)).unwrap_or_else(|e| panic!("{codec}, picture {n} with {threads} threads: {e:#}"));
        }
    }
    std::fs::write(path, bytes).unwrap();
    for threads in [1, 0] {
        let mut source = VideoSource::open(path, DecodeOptions { threads, hardware: false }).unwrap();
        for n in 0..120 {
            source.picture_at(frame(n)).unwrap_or_else(|e| panic!("{codec}, picture {n} with {threads} threads: {e:#}"));
        }
        let picture = source.picture_at(frame(119)).unwrap();
        let y = picture.frame.plane(0, 1).unwrap()[10];
        assert!(picture.time == frame(119) && y.abs_diff(support::luma(119)) <= 2, "{codec}: the last picture is at {:?}, {y}", picture.time);
    }
}

/// As a browser records: no length and no index, as neither was known when the file began.
#[test]
fn a_video_that_does_not_say_its_length_opens() {
    if !available() {
        return;
    }
    let folder = Folder::new("live");
    let path = folder.file("a.webm");
    Video { frames: 120, tone: None, codec: "libvpx-vp9", format: "webm", options: &[("live", "1")], ..Default::default() }.write(&path);
    let length = probe(&path).unwrap().duration.seconds();
    assert!((length - 4.0).abs() < 0.05, "{length}");
    let mut source = VideoSource::open(&path, DecodeOptions::default()).unwrap();
    for n in [0, 100, 3, 119, 50] {
        let y = source.picture_at(frame(n)).unwrap().frame.plane(0, 1).unwrap()[10];
        assert!(y.abs_diff(support::luma(n)) <= 2, "picture {n} is {y}");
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
    assert_eq!(hit_test(&p, Time::ZERO, (0.5, 0.5), None), Some(over));
    assert_eq!(hit_test(&p, Time::ZERO, (0.05, 0.5), None), Some(right));
    // A hidden track isn't drawn.
    p.tracks[0].hidden = true;
    let image = c.render(&p, Time::ZERO, (640, 360)).unwrap();
    assert!(near(pixel(&image, 0.5, 0.5), [g; 3], 3));
    assert_eq!(hit_test(&p, Time::ZERO, (0.5, 0.5), None), Some(right));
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

/// A project with a 200 x 100 image on its main track: a red left half and a blue right half.
fn halves(folder: &Folder) -> (Project, Id) {
    let path = folder.file("halves.png");
    image::RgbaImage::from_fn(200, 100, |x, _| image::Rgba(if x < 100 { [200, 0, 0, 255] } else { [0, 0, 200, 255] })).save(&path).unwrap();
    let mut p = Project::default();
    let media = probe(&path).unwrap();
    p.adopt_canvas(&media);
    let m = p.add_media(media);
    let clip = p.new_clip(m).unwrap();
    let id = clip.id;
    p.insert(p.main_track().unwrap(), clip, Time::ZERO).unwrap();
    (p, id)
}

/// Adds `content` over the main track from the start, with nothing of its own but its place.
fn over(p: &mut Project, content: Content, placement: Placement) -> Id {
    let id = p.add_content(content, Time::ZERO);
    let clip: &mut Clip = p.clip_mut(id).unwrap();
    (clip.entry, clip.exit, clip.placement) = (None, None, placement);
    id
}

const RED: [i32; 3] = [200, 0, 0];
const BLUE: [i32; 3] = [0, 0, 200];

#[test]
fn regions_change_what_is_below_them() {
    if !available() {
        return;
    }
    let folder = Folder::new("regions");
    let (mut p, _) = halves(&folder);
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    let region = Region { width: 0.8, height: 0.8, feather: 0.0, round: 0.0, strength: 0.6, ..Default::default() };
    let id = over(&mut p, Content::Region(region), Placement::default());
    let mut kind = |kind, strength| {
        let mut p = p.clone();
        p.clip_mut(id).unwrap().content = Content::Region(Region { kind, strength, ..region });
        c.render(&p, frame(5), (400, 200)).unwrap()
    };
    // The region is 160 pixels large, from (120, 20) to (280, 180); the colours meet at 200.
    let at = |i: &_, x: f64, y: f64| pixel(i, x / 400.0, y / 200.0);
    let blurred = kind(RegionKind::Blur, 0.6);
    let near_edge = at(&blurred, 194.0, 100.0);
    assert!(near_edge[0] < 170 && near_edge[2] > 30 && near_edge[1] == 0, "{near_edge:?} is mixed");
    assert_eq!(at(&blurred, 190.0, 10.0), RED, "above it nothing changes");
    assert!(near(at(&blurred, 122.0, 100.0), RED, 4), "far from the colours' edge blurring changes nothing: {:?}", at(&blurred, 122.0, 100.0));
    let more = at(&kind(RegionKind::Blur, 1.0), 188.0, 100.0);
    assert!(more[2] > at(&blurred, 188.0, 100.0)[2], "stronger reaches further");

    let squares = kind(RegionKind::Pixelate, 1.0);
    // Squares of 12 pixels from the middle out: the same colour all over one.
    assert_eq!(at(&squares, 201.0, 101.0), at(&squares, 210.0, 110.0));
    assert!(near(at(&squares, 190.0, 100.0), RED, 2) && near(at(&squares, 210.0, 100.0), BLUE, 2));

    let spot = kind(RegionKind::Spotlight, 1.0);
    assert_eq!((at(&spot, 130.0, 100.0), at(&spot, 270.0, 100.0)), (RED, BLUE));
    assert!(at(&spot, 60.0, 100.0)[0] < 20 && at(&spot, 200.0, 5.0)[0] < 20, "{:?}", at(&spot, 60.0, 100.0));
}

#[test]
fn a_drag_shows_every_picture_drawn() {
    use std::time::Duration;
    if !available() {
        return;
    }
    let mut p = Project::default();
    let shape = Shape { width: 0.2, height: 0.2, stroke: 0.0, fill: Color([0, 255, 0, 255]), shadow: false, ..Default::default() };
    let id = over(&mut p, Content::Shape(shape), Placement::default());
    let mut moved = |x: f64| {
        p.clip_mut(id).unwrap().placement.x = x;
        std::sync::Arc::new(p.clone())
    };
    let long = Duration::from_secs(20);
    let (tx, drawn) = std::sync::mpsc::channel();
    let player = Player::new(moved(0.0), move || {
        let _ = tx.send(());
    });
    // Without a size there is nothing to wait for.
    assert!(player.take_picture_within(long).is_none());
    player.set_size((400, 200));
    let green_at = |image: Option<Image>, x: f64| near(pixel(&image.expect("a picture"), 0.5 + x, 0.5), [0, 255, 0], 3);
    assert!(green_at(player.take_picture_within(long), 0.0));
    drawn.recv_timeout(long).unwrap();

    // The pointer moves on before the window takes the picture of the last move: it shows that one, not nothing.
    player.set_project(moved(-0.3));
    drawn.recv_timeout(long).unwrap();
    player.set_project(moved(0.3));
    let first = player.take_picture().expect("the picture drawn before the last move");
    assert!(green_at(Some(first.clone()), -0.3) || green_at(Some(first.clone()), 0.3));
    // With a wait, it is the last move's.
    player.set_project(moved(0.1));
    assert!(green_at(player.take_picture_within(long), 0.1));
}

#[test]
fn text_shapes_and_zooms_are_drawn() {
    if !available() {
        return;
    }
    let folder = Folder::new("overlays");
    let (mut p, _) = halves(&folder);
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    let shape = Shape { width: 0.4, height: 0.4, stroke: 0.0, fill: Color([0, 255, 0, 255]), shadow: false, ..Default::default() };
    over(&mut p, Content::Shape(shape), Placement { x: -0.25, ..Default::default() });
    let green = |i: &_, x: f64, y: f64| near(pixel(i, x, y), [0, 255, 0], 3);
    let image = c.render(&p, frame(5), (400, 200)).unwrap();
    // 80 pixels large around (100, 100).
    assert!(green(&image, 0.25, 0.5) && green(&image, 0.16, 0.32) && !green(&image, 0.14, 0.5) && !green(&image, 0.25, 0.28));
    // Twice as large around the shape's middle, which stays in the middle of the picture.
    let zoom = over(&mut p, Content::Zoom(Zoom { amount: 2.0, x: 0.25, y: 0.5, ease: frame(1), follow: false }), Placement::default());
    let image = c.render(&p, frame(20), (400, 200)).unwrap();
    assert!(green(&image, 0.5, 0.5) && green(&image, 0.32, 0.15) && !green(&image, 0.28, 0.5));
    c.set_bypass(Some(zoom));
    assert!(!green(&c.render(&p, frame(20), (400, 200)).unwrap(), 0.5, 0.5));

    // White text: some of it is there, inside its place only.
    let (mut p, _) = halves(&folder);
    over(&mut p, Content::Text(Text { text: "Hello".into(), size: 0.3, shadow: false, ..Default::default() }), Placement::default());
    let image = c.render(&p, frame(5), (400, 200)).unwrap();
    let white = |rows: std::ops::Range<usize>| image.bgra.as_chunks::<4>().0.iter().enumerate().filter(|(i, px)| rows.contains(&(i / 400)) && px[..3] == [255, 255, 255]).count();
    assert!(white(60..140) > 500 && white(0..50) == 0 && white(150..200) == 0);
}

/// Numbers the window never sets (a damaged or hand-made project) still draw: the picture is made on the player's thread,
/// which a panic would end.
#[test]
fn a_project_with_absurd_numbers_still_draws() {
    if !available() {
        return;
    }
    let folder = Folder::new("absurd");
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    for v in [-1.0, 0.0, 1e-9, 1e9, -1e9, 1e300, -1e300] {
        let look = Look { radius: 0.1, border: 0.1, shadow: 0.5, ..Default::default() };
        let changes: [(&str, &dyn Fn(&mut Clip)); 5] = [
            ("scale", &|c| c.placement.scale = v),
            ("place", &|c| (c.placement.x, c.placement.rotation) = (v, v)),
            ("look", &|c| c.look = Look { radius: v, border: v, shadow: v, ..look }),
            ("crop", &|c| c.placement.crop = Insets { left: v, top: v, right: v, bottom: v }),
            ("colour", &|c| c.color = Grade { exposure: v, contrast: v, saturation: v, temperature: v, vignette: v }),
        ];
        for (name, change) in changes {
            println!("{name} {v}");
            let (mut p, _) = halves(&folder);
            let clip = p.tracks.iter().flat_map(|t| &t.clips).next().unwrap().id;
            p.clip_mut(clip).unwrap().look = look;
            change(p.clip_mut(clip).unwrap());
            c.render(&p, frame(5), (64, 36)).unwrap();
        }
        let shape = Shape { width: v, height: 0.4, stroke: v, ..Default::default() };
        let region = Region { width: v, strength: v, feather: v, round: v, ..Default::default() };
        let zoom = Zoom { amount: v, x: v, y: v, ..Default::default() };
        let text = Text { text: "Hello".into(), size: v, ..Default::default() };
        for content in [Content::Shape(shape), Content::Region(region), Content::Zoom(zoom), Content::Text(text)] {
            println!("{content:?}");
            let (mut p, _) = halves(&folder);
            over(&mut p, content, Placement::default());
            c.render(&p, frame(5), (64, 36)).unwrap();
        }
    }
}

#[test]
fn looks_and_colours_change_a_clip() {
    if !available() {
        return;
    }
    let folder = Folder::new("looks");
    let (mut p, id) = halves(&folder);
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    p.canvas.backdrop = Backdrop::Color(Color::WHITE);
    let clip = p.clip_mut(id).unwrap();
    clip.placement.scale = 0.5;
    clip.look = Look { radius: 0.1, border: 0.02, border_color: Color([0, 255, 0, 255]), shadow: 1.0 };
    let image = c.render(&p, Time::ZERO, (800, 400)).unwrap();
    let at = |x: f64, y: f64| pixel(&image, x / 800.0, y / 400.0);
    // 400 x 200 from (200, 100), with corners of 20 pixels and a border of 8.
    assert!(near(at(204.0, 200.0), [0, 255, 0], 3) && near(at(212.0, 200.0), RED, 3), "{:?} {:?}", at(204.0, 200.0), at(212.0, 200.0));
    assert_eq!(at(60.0, 60.0), [255; 3]);
    let corner = at(202.0, 298.0);
    assert!(corner[0] == corner[1] && corner[0] < 240, "{corner:?}: the round corner shows the shadow on white");
    assert!(at(400.0, 304.0)[0] < 160, "{:?}: the shadow under it", at(400.0, 304.0));

    let mut graded = |color: Grade| {
        let mut p = p.clone();
        let clip = p.clip_mut(id).unwrap();
        (clip.color, clip.look, clip.placement) = (color, Look::default(), Placement::default());
        let i = c.render(&p, Time::ZERO, (400, 200)).unwrap();
        (pixel(&i, 0.25, 0.5), pixel(&i, 0.01, 0.02))
    };
    let (gray, _) = graded(Grade { saturation: -1.0, ..Default::default() });
    assert!(gray[0] == gray[1] && gray[1] == gray[2] && (gray[0] - 43).abs() < 3, "{gray:?}");
    assert_eq!(graded(Grade { exposure: 0.5, ..Default::default() }).0[0], 255);
    let (middle, corner) = graded(Grade { vignette: 1.0, ..Default::default() });
    assert!(near(middle, RED, 25) && corner[0] < 40, "{middle:?} {corner:?}");
    assert_eq!(graded(Grade::default()).0, RED);

    // Behind it: a gradient from the top down, an image, the clip itself.
    p.clip_mut(id).unwrap().look = Look::default();
    p.canvas.backdrop = Backdrop::Gradient { from: Color([0, 0, 0, 255]), to: Color([0, 250, 0, 255]), angle: 0.0 };
    let image = c.render(&p, Time::ZERO, (400, 200)).unwrap();
    let green = |y: f64| pixel(&image, 0.1, y)[1];
    assert!(green(0.02) < 10 && (green(0.5) - 125).abs() < 5 && green(0.98) > 240, "{} {} {}", green(0.02), green(0.5), green(0.98));
    p.canvas.backdrop = Backdrop::Image { path: folder.file("halves.png") };
    let image = c.render(&p, Time::ZERO, (400, 200)).unwrap();
    assert_eq!((pixel(&image, 0.05, 0.05), pixel(&image, 0.95, 0.05)), (RED, BLUE));
    p.canvas.backdrop = Backdrop::Blur { strength: 0.5 };
    let image = c.render(&p, Time::ZERO, (400, 200)).unwrap();
    let (left, middle) = (pixel(&image, 0.05, 0.05), pixel(&image, 0.5, 0.05));
    assert!((left[0] - 140).abs() < 6 && left[2] < 5, "{left:?}: darker, and far from the edge as it was");
    assert!(middle[0] > 40 && middle[2] > 40, "{middle:?} is mixed");
    // A crop keeps its shape: of 150 x 50 with a red third, twice as large, the middle 200 are seen.
    p.canvas.backdrop = Backdrop::Blur { strength: 0.05 };
    p.clip_mut(id).unwrap().placement.crop = Insets { left: 0.25, top: 0.5, ..Default::default() };
    let image = c.render(&p, Time::ZERO, (400, 200)).unwrap();
    let (left, right) = (pixel(&image, 0.2, 0.05), pixel(&image, 0.3, 0.05));
    assert!(left[0] > 100 && left[2] < 30 && right[2] > 100 && right[0] < 30, "{left:?} {right:?}");
    assert!(c.broken().is_empty());
}

#[test]
fn a_transition_mixes_two_clips() {
    if !available() {
        return;
    }
    let folder = Folder::new("transition");
    let mut p = Project::default();
    (p.canvas.width, p.canvas.height) = (200, 100);
    let main = p.main_track().unwrap();
    let ids = [("red.png", RED), ("blue.png", BLUE)].map(|(name, c)| {
        let path = folder.file(name);
        image::RgbaImage::from_pixel(200, 100, image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])).save(&path).unwrap();
        let m = p.add_media(probe(&path).unwrap());
        let clip = p.new_clip(m).unwrap();
        let id = clip.id;
        p.insert(main, clip, Time::MAX).unwrap();
        id
    });
    let cut = p.clip(ids[1]).unwrap().start;
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    let mut halfway = |kind, from| {
        p.clip_mut(ids[1]).unwrap().entry = Some(Transition { kind, from, length: frame(20) });
        c.render(&p, cut + frame(10), (400, 200)).unwrap()
    };
    let mixed = pixel(&halfway(TransitionKind::Fade, Side::Right), 0.5, 0.5);
    assert!(near(mixed, [100, 0, 100], 3), "{mixed:?}");
    for kind in [TransitionKind::Slide, TransitionKind::Push, TransitionKind::Wipe] {
        for (from, new, old) in [(Side::Left, (0.2, 0.5), (0.8, 0.5)), (Side::Right, (0.8, 0.5), (0.2, 0.5)), (Side::Top, (0.5, 0.2), (0.5, 0.8)), (Side::Bottom, (0.5, 0.8), (0.5, 0.2))] {
            let i = halfway(kind, from);
            assert_eq!((pixel(&i, new.0, new.1), pixel(&i, old.0, old.1)), (BLUE, RED), "{kind:?} from {from:?}");
        }
    }
    let i = halfway(TransitionKind::Grow, Side::Right);
    assert_eq!(pixel(&i, 0.02, 0.5), RED);
    assert!(pixel(&i, 0.5, 0.5)[2] > 150);
}

#[test]
fn the_pointer_is_drawn_and_followed() {
    if !available() {
        return;
    }
    let folder = Folder::new("pointer");
    let path = folder.file("a.mp4");
    Video { tone: None, ..Default::default() }.write(&path);
    let mut media = probe(&path).unwrap();
    // It rests on the left, clicks there at 0.5 s, and is on the right from 1 s on.
    let mut track = sharex_video_editor::pointer::PointerTrack::default();
    for at in 0..100u32 {
        track.moved(at * 20, if at < 50 { 0.25 } else { 0.75 }, 0.5);
    }
    track.clicks.push((500, 0.25, 0.5));
    media.pointer = Some(track.into());
    let mut p = Project::default();
    p.adopt_canvas(&media);
    let m = p.add_media(media);
    let clip = p.new_clip(m).unwrap();
    let id = clip.id;
    p.insert(p.main_track().unwrap(), clip, Time::ZERO).unwrap();
    let mut c = Compositor::new(DecodeOptions::default()).unwrap();
    let background = |n: i64| [grey(n); 3];
    let mut at = |p: &Project, n: i64, x: f64, y: f64| pixel(&c.render(p, frame(n), (640, 360)).unwrap(), x, y);
    assert!(near(at(&p, 18, 0.25, 0.5), background(18), 3), "nothing unless it is asked for");
    let look = &mut p.clip_mut(id).unwrap().pointer;
    (look.clicks, look.click_color) = (true, Color([255, 0, 0, 255]));
    assert!(near(at(&p, 14, 0.25, 0.5), background(14), 3), "before the click");
    let ring = at(&p, 18, 0.25, 0.5);
    assert!(ring[0] > ring[1] + 40, "{ring:?}");
    assert!(near(at(&p, 18, 0.4, 0.5), background(18), 3) && near(at(&p, 35, 0.25, 0.5), background(35), 3), "it is small, and goes");
    let look = &mut p.clip_mut(id).unwrap().pointer;
    (look.clicks, look.show, look.size, look.smooth) = (false, true, 0.2, 0.0);
    // White a little inside its tip, and the tip is where the pointer was.
    let (dx, dy) = (0.2 * 360.0 * 0.08 / 640.0, 0.2 * 0.3);
    assert!(near(at(&p, 10, 0.25 + dx, 0.5 + dy), [255; 3], 3), "{:?}", at(&p, 10, 0.25 + dx, 0.5 + dy));
    assert!(near(at(&p, 45, 0.75 + dx, 0.5 + dy), [255; 3], 3) && near(at(&p, 45, 0.25 + dx, 0.5 + dy), background(45), 3));
    assert!(near(at(&p, 10, 0.24, 0.5 - 0.02), background(10), 40));
    // A wipe from the right hides it with the picture.
    let mut wiped = p.clone();
    wiped.clip_mut(id).unwrap().entry = Some(Transition { kind: TransitionKind::Wipe, from: Side::Right, length: frame(20) });
    assert_eq!(at(&wiped, 10, 0.25 + dx, 0.5 + dy), [0; 3]);
    // A zoom that goes along keeps it in the middle, at twice the size.
    let zoom = Zoom { amount: 2.0, x: 0.5, y: 0.5, ease: Time::ZERO, follow: true };
    p.add_content(Content::Zoom(zoom), Time::ZERO);
    assert!(near(at(&p, 50, 0.5 + dx * 2.0, 0.5 + dy * 2.0), [255; 3], 3));
    assert!(near(at(&p, 5, 0.5 + dx * 2.0, 0.5 + dy * 2.0), [255; 3], 3));
}
