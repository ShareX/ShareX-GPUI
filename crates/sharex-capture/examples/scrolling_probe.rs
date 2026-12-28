//! Runs a scrolling capture of the foreground window's client area after a few seconds, or of the window whose title
//! contains the first argument, and saves the result: `cargo run -p sharex-capture --example scrolling_probe --
//! [title] [wheel|down|pagedown|message] [out.png]`. For checking input and stitching on a real desktop.

use sharex_capture::scrolling::{self, ScreenTarget, ScrollMethod, ScrollingOptions};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let title = args.first().cloned().unwrap_or_default();
    let method = match args.get(1).map(String::as_str) {
        Some("down") => ScrollMethod::DownArrow,
        Some("pagedown") => ScrollMethod::PageDown,
        Some("message") => ScrollMethod::ScrollMessage,
        _ => ScrollMethod::MouseWheel,
    };
    let out = args.get(2).cloned().unwrap_or_else(|| "scrolling-probe.png".into());
    let window = if title.is_empty() {
        std::thread::sleep(Duration::from_secs(3));
        sharex_capture::active_window()
    } else {
        sharex_capture::windows().into_iter().find(|w| w.title.contains(&title)).map(|w| (w.clone(), w.bounds))
    };
    let Some((window, rect)) = window else { anyhow::bail!("no window") };
    // The middle of the window, away from title bars and status bars.
    let rect = sharex_capture::PixelRect { x: rect.x + 8, y: rect.y + rect.height as i32 / 4, width: rect.width.saturating_sub(16), height: rect.height / 2 };
    println!("window {:?} handle {:#x}, region {rect:?}, {method:?}", window.title, window.handle);
    let mut target = ScreenTarget { rect, window: window.handle, hdr: false };
    if method == ScrollMethod::MouseWheel {
        sharex_capture::set_cursor_position(rect.x + rect.width as i32 / 2, rect.y + rect.height as i32 / 2);
    }
    let options = ScrollingOptions { scroll_method: method, auto_scroll_top: true, ..Default::default() };
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let mut frames = 0;
    let (status, result) = scrolling::run(&mut target, &options, &stop, |_| frames += 1);
    println!("{status:?} after {frames} frames in {:?}", started.elapsed());
    if let Some(image) = result {
        println!("result {}x{}", image.width(), image.height());
        image.save(&out)?;
        println!("saved {out}");
    }
    Ok(())
}
