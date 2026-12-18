//! Region Capture over a synthetic screen, for trying and screenshotting it without showing what is really on the
//! screen. `cargo run -p sharex-region --example region_demo [multi] [shapes] [crosshair]`.

use sharex_annotate::{EditorOptions, ToolbarItemOptions};
use sharex_capture::{PixelRect, Screenshot, WindowInfo, WindowKind};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = move |a: &str| args.iter().any(|x| x == a);
    sharex_ui::run(move |cx| {
        gpui::init(cx);
        sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        if has("transparent") {
            let monitors = sharex_capture::monitors().expect("monitors");
            let screen = monitors.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b)).expect("a monitor");
            sharex_region::select_transparent_region(screen, false, cx, |rect, cx| {
                println!("transparent {rect:?}");
                cx.quit();
            })
            .expect("transparent selection");
            return;
        }
        let monitors = sharex_capture::monitors().expect("monitors");
        let bounds = monitors.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b)).expect("a monitor");
        // A gradient with a few "windows" to hover.
        let image = image::RgbaImage::from_fn(bounds.width, bounds.height, |x, y| {
            let fx = x as f32 / bounds.width as f32;
            let fy = y as f32 / bounds.height as f32;
            image::Rgba([(40.0 + 120.0 * fx) as u8, (60.0 + 100.0 * fy) as u8, 140, 255])
        });
        let mut image = image;
        let mut windows = Vec::new();
        for (i, (x, y, w, h)) in [(120, 140, 640, 420), (900, 200, 500, 600), (300, 700, 420, 260)].into_iter().enumerate() {
            let r = PixelRect { x: bounds.x + x, y: bounds.y + y, width: w, height: h };
            for py in 0..h {
                for px in 0..w {
                    let c = if py < 32 { [32, 32, 36, 255] } else { [230 - 30 * i as u8, 230, 225, 255] };
                    if let Some(p) = image.get_pixel_mut_checked(x as u32 + px, y as u32 + py) {
                        p.0 = c;
                    }
                }
            }
            windows.push(WindowInfo { title: format!("Demo window {}", i + 1), app_name: "demo".into(), pid: 0, bounds: r, handle: 0, kind: WindowKind::Window });
        }
        let screenshot = Screenshot { image, bgra: None, origin: (bounds.x, bounds.y), monitors, windows, pointer: None };
        let mut options = sharex_region::RegionOptions { allow_multiple_regions: true, ..Default::default() };
        if has("multi") {
            options.multi_region_mode = true;
        }
        if has("crosshair") {
            options.show_screen_crosshair = true;
        }
        if has("cursor") {
            options.cursor = sharex_capture::cursor_image(None);
        }
        if has("fps") {
            options.show_fps = true;
        }
        if has("compact") {
            options.compact_toolbar = true;
        }
        if has("noquick") {
            options.quick_capture = false;
        }
        if has("shapes") {
            options.toolbar_items = ["RegionRectangle", "RegionEllipse", "RegionFreehand"]
                .into_iter()
                .map(|id| ToolbarItemOptions { id: id.into(), hotkey: if id == "RegionRectangle" { "Tab".into() } else { String::new() }, ..Default::default() })
                .collect();
        }
        sharex_region::start(screenshot, options, EditorOptions::default(), cx, |result, _, cx| {
            match result {
                sharex_region::RegionResult::Captured { image, rect, regions, window, .. } => {
                    println!("captured {}x{} at {:?}, {} region(s), window {:?}", image.width(), image.height(), rect, regions.len(), window.map(|w| w.title));
                }
                sharex_region::RegionResult::Cancelled => println!("cancelled"),
            }
            cx.quit();
        })
        .expect("region capture");
    });
}
