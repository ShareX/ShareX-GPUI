//! Fills a History.db with sample items for testing the history windows:
//! `cargo run -p sharex-history --example seed -- <History.db> <image folder>`.

use chrono::{Duration, Local, TimeZone};
use sharex_history::{History, HistoryItem};
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let db = PathBuf::from(args.next().expect("History.db path"));
    let folder = PathBuf::from(args.next().expect("image folder"));
    std::fs::create_dir_all(&folder)?;

    let colors = [[0x3a, 0x7b, 0xd5], [0xd5, 0x5a, 0x3a], [0x3a, 0xb0, 0x6e], [0x9b, 0x59, 0xb6], [0xe6, 0xb0, 0x2e]];
    let start = Local.with_ymd_and_hms(2026, 11, 1, 9, 30, 0).single().unwrap();
    let hosts = ["Imgur", "Amazon S3", "Google Drive", "", "Dropbox"];
    let processes = ["explorer", "firefox", "code", "notepad", "chrome"];
    let mut items = Vec::new();
    for i in 0..40usize {
        let date = start + Duration::hours(i as i64 * 7) + Duration::minutes(i as i64 * 13);
        let name = format!("Sample_{:02}", i + 1);
        let mut item = HistoryItem { date_time: Some(date.fixed_offset()), ..Default::default() };
        match i % 5 {
            0..=2 => {
                let (w, h) = (320 + (i as u32 % 4) * 120, 200 + (i as u32 % 3) * 90);
                let c = colors[i % colors.len()];
                let img = image::RgbImage::from_fn(w, h, |x, y| {
                    let t = (x + y) as f32 / (w + h) as f32;
                    image::Rgb([(c[0] as f32 * (1.0 - t * 0.5)) as u8, (c[1] as f32 * (1.0 - t * 0.3)) as u8, (c[2] as f32 * (0.6 + t * 0.4)) as u8])
                });
                let path = folder.join(format!("{name}.png"));
                img.save(&path)?;
                item.file_name = format!("{name}.png");
                item.file_path = path.to_string_lossy().into_owned();
                item.kind = "Image".into();
            }
            3 => {
                item.file_name = format!("{name}.txt");
                item.kind = "Text".into();
            }
            _ => {
                item.file_name = format!("{name}.zip");
                item.kind = "File".into();
            }
        }
        let host = hosts[i % hosts.len()];
        if !host.is_empty() {
            item.host = host.into();
            item.url = format!("https://example.com/{}/{}", i + 1, item.file_name);
            if i % 3 == 0 {
                item.shortened_url = format!("https://exm.pl/{:x}", 0x1000 + i);
            }
            if item.kind == "Image" {
                item.thumbnail_url = format!("https://example.com/{}/thumb.png", i + 1);
            }
        }
        item.tags.insert("ProcessName".into(), Some(processes[i % processes.len()].into()));
        item.tags.insert("WindowTitle".into(), Some(format!("Window {}", i + 1)));
        if i % 7 == 0 {
            item.set_favorite(true);
        }
        items.push(item);
    }
    let mut history = History::open(&db)?;
    history.append(&mut items)?;
    println!("added {} items to {}", items.len(), db.display());
    Ok(())
}
