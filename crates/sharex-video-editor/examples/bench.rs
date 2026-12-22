//! How long the preview and the export take: `cargo run --profile release-fast -p sharex-video-editor --example bench -- <video>`.

use sharex_ffmpeg::{sys, DecodeOptions, Frame};
use sharex_video_editor::compositor::Compositor;
use sharex_video_editor::export::{export, ExportSettings};
use sharex_video_editor::model::Project;
use sharex_video_editor::probe::probe;
use sharex_video_editor::time::Time;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn main() {
    let path = std::env::args_os().nth(1).expect("a video file");
    let media = probe(path.as_ref()).unwrap();
    println!("{}x{} {:?} {:.1} s", media.width, media.height, media.rate, media.duration.seconds());
    let mut p = Project::default();
    p.adopt_canvas(&media);
    let m = p.add_media(media);
    let clip = p.new_clip(m).unwrap();
    p.insert(p.main_track().unwrap(), clip, Time::ZERO).unwrap();
    let rate = p.canvas.rate;
    let frames = rate.frame_at(p.duration()).min(300);
    for hardware in [false, true] {
        let mut c = Compositor::new(DecodeOptions { threads: 0, hardware }).unwrap();
        let mut run = |what: &str, times: &mut dyn Iterator<Item = i64>, c: &mut Compositor, draw: &mut dyn FnMut(&mut Compositor, Time)| {
            let mut took: Vec<f64> = times
                .map(|n| {
                    let start = Instant::now();
                    draw(c, rate.time_of(n));
                    start.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            took.sort_by(f64::total_cmp);
            let mean = took.iter().sum::<f64>() / took.len() as f64;
            println!("hardware {hardware}: {what}: mean {mean:.1} ms, 95% {:.1} ms, worst {:.1} ms", took[took.len() * 95 / 100], took[took.len() - 1]);
        };
        run("play at 1280x720", &mut (0..frames), &mut c, &mut |c, t| drop(c.render(&p, t, (1280, 720)).unwrap()));
        let mut nv12 = Frame::video(sys::AV_PIX_FMT_NV12, p.canvas.width, p.canvas.height).unwrap();
        run("draw for the encoder", &mut (0..frames), &mut c, &mut |c, t| c.render_nv12(&p, t, &mut nv12).unwrap());
        run("jump", &mut (0..40).map(|i| i * 7919 % frames), &mut c, &mut |c, t| drop(c.render(&p, t, (1280, 720)).unwrap()));
    }
    let out = std::env::temp_dir().join(format!("sharex-bench-{}.mp4", std::process::id()));
    for hardware in [false, true] {
        let start = Instant::now();
        export(&p, &ExportSettings { hardware, ..Default::default() }, &out, &AtomicBool::new(false), |_| {}).unwrap();
        let took = start.elapsed().as_secs_f64();
        println!("export, hardware {hardware}: {took:.1} s, {:.0} fps", rate.frame_at(p.duration()) as f64 / took);
    }
    let _ = std::fs::remove_file(out);
}
