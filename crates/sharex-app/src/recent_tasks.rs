//! The recent tasks (`RecentTaskManager`, `RecentTask`): the last finished tasks' files and links, kept between runs
//! with "Save recent tasks" (`ApplicationConfig.RecentTasks`), listed again in the main window at startup and in the
//! tray menu's Recent items.
//!
//! The list is kept in the settings' unknown keys, as C# writes it (each item with its get-only `FileName` and
//! `TrayMenuText`), so a file C# reads back is unchanged.

use std::collections::VecDeque;
use std::path::PathBuf;

use gpui::{App, Global};
use serde_json::{json, Value};
use sharex_core::TaskStatus;
use sharex_l10n::{main as m, tr};
use sharex_ui::flyout::FlyoutEntry;

use crate::state::AppState;
use crate::tasks::TaskItem;

const KEY: &str = "RecentTasks";

/// `RecentTask`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentTask {
    pub file_path: String,
    pub url: String,
    pub thumbnail_url: String,
    pub deletion_url: String,
    pub shortened_url: String,
    /// `Time`, as Json.NET writes a local `DateTime` (`2026-12-02T14:05:06.1234567+01:00`).
    pub time: String,
}

impl RecentTask {
    /// `ToString`: the shortened URL, else the URL, else the file path.
    pub fn text(&self) -> &str {
        [&self.shortened_url, &self.url, &self.file_path].into_iter().find(|s| !s.is_empty()).map_or("", String::as_str)
    }

    /// `FileName`: the last part of the file path, else of the URL (`FileHelpers.GetFileNameSafe`).
    pub fn file_name(&self) -> String {
        let text = if !self.file_path.is_empty() { &self.file_path } else { &self.url };
        let pos = text.rfind('\\').or_else(|| text.rfind('/'));
        pos.map_or_else(|| text.clone(), |p| text[p + 1..].to_string())
    }

    /// `TrayMenuText`: `[HH:mm:ss] ` and the text, cut to its last 47 characters after `...` when it is longer than 50
    /// (`Truncate(50, "...", false)`). The time is local, as `SettingsBase` reads it.
    pub fn tray_menu_text(&self) -> String {
        self.tray_menu_text_in(&chrono::Local)
    }

    /// [`Self::tray_menu_text`] with the time in the zone `tz`.
    fn tray_menu_text_in<Tz: chrono::TimeZone>(&self, tz: &Tz) -> String {
        let text = self.text();
        let count = text.chars().count();
        let text = if count > 50 { format!("...{}", text.chars().skip(count - 47).collect::<String>()) } else { text.to_string() };
        let time = time_in(&self.time, tz).map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_default();
        format!("[{time}] {text}")
    }

    fn to_json(&self) -> Value {
        let opt = |s: &str| if s.is_empty() { Value::Null } else { Value::String(s.to_string()) };
        let file_name = self.file_name();
        json!({
            "FilePath": opt(&self.file_path),
            "FileName": opt(&file_name),
            "URL": opt(&self.url),
            "ThumbnailURL": opt(&self.thumbnail_url),
            "DeletionURL": opt(&self.deletion_url),
            "ShortenedURL": opt(&self.shortened_url),
            "Time": self.time,
            "TrayMenuText": self.tray_menu_text(),
        })
    }

    fn from_json(v: &Value) -> Option<RecentTask> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        v.is_object().then(|| RecentTask {
            file_path: s("FilePath"),
            url: s("URL"),
            thumbnail_url: s("ThumbnailURL"),
            deletion_url: s("DeletionURL"),
            shortened_url: s("ShortenedURL"),
            time: s("Time"),
        })
    }

    /// `Open`: the shortened URL, else the URL, else the file.
    fn open(&self, cx: &mut App) {
        if !self.shortened_url.is_empty() {
            sharex_core::shell::open_url(&self.shortened_url);
        } else if !self.url.is_empty() {
            sharex_core::shell::open_url(&self.url);
        } else if !self.file_path.is_empty() {
            crate::tasks::open_file(std::path::Path::new(&self.file_path), cx);
        }
    }
}

/// `Time` as `SettingsBase` reads it (`DateTimeZoneHandling.Local`), in the zone `tz`: a time with an offset (C# writes
/// UTC, `...Z`) is moved into `tz`, and one without is taken as it is.
fn time_in<Tz: chrono::TimeZone>(time: &str, tz: &Tz) -> Option<chrono::NaiveDateTime> {
    match chrono::DateTime::parse_from_rfc3339(time) {
        Ok(t) => Some(t.with_timezone(tz).naive_local()),
        Err(_) => chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H:%M:%S%.f").ok(),
    }
}

/// `RecentTaskManager.Tasks`, oldest first.
#[derive(Default)]
struct Recent(VecDeque<RecentTask>);

impl Global for Recent {}

/// `MaxCount`: `RecentTasksMaxCount`, from 1 to 100.
fn max_count(cx: &App) -> usize {
    AppState::get(cx).config.recent_tasks_max_count.clamp(1, 100) as usize
}

fn saved(cx: &App) -> Vec<RecentTask> {
    AppState::get(cx).config.other.get(KEY).and_then(Value::as_array).map(|a| a.iter().filter_map(RecentTask::from_json).collect()).unwrap_or_default()
}

/// `ApplicationState.Settings.RecentTasks`: the list when "Save recent tasks" is on, else null.
fn store(cx: &mut App) {
    let list = cx.default_global::<Recent>().0.iter().map(RecentTask::to_json).collect::<Vec<_>>();
    let config = &mut AppState::get_mut(cx).config;
    let value = if config.recent_tasks_save { Value::Array(list) } else { Value::Null };
    config.other.insert(KEY.into(), value);
}

/// `InitItems`, at startup: the saved list, and with "Show in main window" its tasks listed there as history.
pub fn init(cx: &mut App) {
    let max = max_count(cx);
    // Oldest first, so the ones over the maximum are at the front.
    let saved = saved(cx);
    let over = saved.len().saturating_sub(max);
    let items: VecDeque<RecentTask> = saved.into_iter().skip(over).collect();
    let state = AppState::get(cx);
    // `UpdateMainWindowList` and `AddRecentTasksToMainWindow`: only into an empty list.
    let list = state.config.recent_tasks_save && state.config.recent_tasks_show_in_main_window && state.tasks.is_empty();
    if list {
        for task in &items {
            let state = AppState::get_mut(cx);
            let id = state.alloc_task_id();
            state.tasks.push(history_task(id, task));
        }
        crate::tasks::trim_task_list(cx);
    }
    cx.set_global(Recent(items));
}

/// `WorkerTask.CreateHistoryTask`: a finished task's row, with its file and links.
fn history_task(id: u64, task: &RecentTask) -> TaskItem {
    let file_path = (!task.file_path.is_empty()).then(|| PathBuf::from(&task.file_path));
    let kind = if file_path.as_deref().is_some_and(sharex_core::files::is_image_file) { sharex_uploaders::DataKind::Image } else { sharex_uploaders::DataKind::File };
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let ended = time_in(&task.time, &chrono::Local).and_then(|t| t.and_local_timezone(chrono::Local).earliest()).unwrap_or_else(chrono::Local::now);
    TaskItem {
        id,
        file_name: task.file_name(),
        file_path,
        url: opt(&task.url),
        status: TaskStatus::History,
        error: None,
        image: None,
        kept_image: None,
        thumbnail_file: None,
        started: ended,
        data_kind: kind,
        host: String::new(),
        thumbnail_url: opt(&task.thumbnail_url),
        deletion_url: opt(&task.deletion_url),
        shortened_url: opt(&task.shortened_url),
        progress: None,
        upload_cancel: None,
        downloading: false,
        upload_result: None,
    }
}

/// `Add(WorkerTask)`, when a task ends with a file or a link: the oldest goes once the list holds `MaxCount`.
pub fn add(item: &TaskItem, cx: &mut App) {
    let task = RecentTask {
        file_path: item.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        url: item.url.clone().unwrap_or_default(),
        thumbnail_url: item.thumbnail_url.clone().unwrap_or_default(),
        deletion_url: item.deletion_url.clone().unwrap_or_default(),
        shortened_url: item.shortened_url.clone().unwrap_or_default(),
        time: json_time(chrono::Local::now()),
    };
    if !task.text().is_empty() {
        let max = max_count(cx);
        let list = &mut cx.default_global::<Recent>().0;
        while list.len() >= max {
            list.pop_front();
        }
        list.push_back(task);
    }
    store(cx);
}

/// A time as Json.NET writes a local `DateTime`: seven fraction digits (100 ns ticks), which chrono's `%.f` forms
/// can't give, and the offset.
fn json_time<Tz: chrono::TimeZone>(t: chrono::DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    use chrono::Timelike;
    format!("{}.{:07}{}", t.format("%Y-%m-%dT%H:%M:%S"), t.nanosecond() % 1_000_000_000 / 100, t.format("%:z"))
}

/// `Remove(WorkerTask)`: the removed tasks' entries, matched by file and URL.
pub fn remove(items: &[TaskItem], cx: &mut App) {
    let keys: Vec<(String, String)> = items.iter().map(|t| (t.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(), t.url.clone().unwrap_or_default())).collect();
    cx.default_global::<Recent>().0.retain(|r| !keys.iter().any(|(path, url)| *path == r.file_path && *url == r.url));
    if AppState::get(cx).config.recent_tasks_save {
        store(cx);
    }
}

/// `Clear`, with the task list: the list goes, saved or not.
pub fn clear(cx: &mut App) {
    cx.default_global::<Recent>().0.clear();
    AppState::get_mut(cx).config.other.insert(KEY.into(), Value::Null);
}

/// The tray menu's Recent items (`BuildRecentItemsMenu`): one entry a task, most recent first when the setting says so,
/// each with Copy and Open. `None` when it is hidden: "Save recent tasks" or "Show in tray menu" off, or no tasks.
pub fn tray_entry(cx: &App) -> Option<FlyoutEntry> {
    let config = &AppState::get(cx).config;
    let has = cx.try_global::<Recent>().is_some_and(|r| !r.0.is_empty());
    (config.recent_tasks_save && config.recent_tasks_show_in_tray_menu && has).then(|| {
        FlyoutEntry::parent(tr(m::MainMenuBuilder_RecentItems), sharex_icons::app::RECENT_ITEMS, |cx| {
            let mut tasks: Vec<RecentTask> = cx.try_global::<Recent>().map(|r| r.0.iter().cloned().collect()).unwrap_or_default();
            if AppState::get(cx).config.recent_tasks_tray_menu_most_recent_first {
                tasks.reverse();
            }
            tasks
                .into_iter()
                .map(|task| {
                    let icon = icon(&task);
                    FlyoutEntry::parent(task.tray_menu_text(), icon, move |_| {
                        let (copy, open) = (task.clone(), task.clone());
                        vec![
                            FlyoutEntry::item(tr(m::MainMenuBuilder_Copy), sharex_icons::app::COPY, move |_| {
                                crate::tasks::log_copy_failure(crate::tasks::copy_text(copy.text()));
                            }),
                            FlyoutEntry::item(tr(m::MainMenuBuilder_Open), sharex_icons::app::EXTERNAL_LINK, move |cx| open.open(cx)),
                        ]
                    })
                })
                .collect()
        })
    })
}

/// `GetRecentTaskIcon`: a link, else the file's kind.
fn icon(task: &RecentTask) -> &'static str {
    use sharex_icons::app as i;
    let path = std::path::Path::new(&task.file_path);
    if !task.shortened_url.is_empty() || !task.url.is_empty() {
        i::LINK
    } else if sharex_core::files::is_audio_file(path) {
        i::AUDIO
    } else if sharex_core::files::is_video_file(path) {
        i::FILE_VIDEO
    } else if sharex_core::files::is_text_file(path) {
        i::FILE_TEXT
    } else if sharex_core::files::is_image_file(path) {
        i::FILE_IMAGE
    } else {
        i::FILE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(path: &str, url: &str) -> RecentTask {
        RecentTask { file_path: path.into(), url: url.into(), time: "2026-12-02T14:05:06.1234567+01:00".into(), ..Default::default() }
    }

    fn plus_one() -> chrono::FixedOffset {
        chrono::FixedOffset::east_opt(3600).unwrap()
    }

    #[test]
    fn a_recent_task_reads_as_csharp_shows_it() {
        let t = task(r"C:\Shots\a.png", "https://i.example/a.png");
        assert_eq!(t.text(), "https://i.example/a.png");
        assert_eq!(t.file_name(), "a.png");
        assert_eq!(t.tray_menu_text_in(&plus_one()), "[14:05:06] https://i.example/a.png");
        let t = RecentTask { shortened_url: "https://s.example/x".into(), ..t };
        assert_eq!(t.text(), "https://s.example/x");
        // Over 50 characters: `...` and the last 47.
        let long = task(&format!("C:/Shots/{}", "x".repeat(60)), "");
        assert_eq!(long.tray_menu_text_in(&plus_one()), format!("[14:05:06] ...{}", &long.file_path[long.file_path.len() - 47..]));
        assert_eq!(task("", "https://e.example/dir/file.txt").file_name(), "file.txt");
    }

    #[test]
    fn the_tray_menu_shows_the_time_in_the_local_zone() {
        // C# saves the time in UTC and reads it back as local time (`DateTimeZoneHandling.Local`).
        let t = RecentTask { url: "https://i.example/a.png".into(), time: "2025-03-04T13:00:07Z".into(), ..Default::default() };
        let plus_two = chrono::FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(t.tray_menu_text_in(&plus_two), "[15:00:07] https://i.example/a.png");
        assert_eq!(t.tray_menu_text_in(&chrono::Utc), "[13:00:07] https://i.example/a.png");
        let local = chrono::DateTime::parse_from_rfc3339(&t.time).unwrap().with_timezone(&chrono::Local);
        assert_eq!(t.tray_menu_text(), format!("[{}] https://i.example/a.png", local.format("%H:%M:%S")));
        // A time this port wrote, with the local offset, and one without an offset, which is local already.
        let t = RecentTask { time: "2026-12-02T14:05:06.1234567+01:00".into(), ..t };
        assert_eq!(t.tray_menu_text_in(&chrono::Utc), "[13:05:06] https://i.example/a.png");
        let t = RecentTask { time: "2026-12-02T14:05:06.1234567".into(), ..t };
        assert_eq!(t.tray_menu_text_in(&plus_two), "[14:05:06] https://i.example/a.png");
    }

    #[test]
    fn the_time_has_json_nets_seven_fraction_digits() {
        let t = chrono::DateTime::parse_from_rfc3339("2026-12-02T14:05:06.123456789+01:00").unwrap();
        assert_eq!(json_time(t), "2026-12-02T14:05:06.1234567+01:00");
        let now = json_time(chrono::Local::now());
        assert!(chrono::DateTime::parse_from_rfc3339(&now).is_ok(), "{now}");
        assert_eq!(now.split('.').nth(1).unwrap().chars().take_while(char::is_ascii_digit).count(), 7);
    }

    #[test]
    fn the_saved_list_keeps_csharps_keys() {
        let t = task(r"C:\Shots\a.png", "");
        let v = t.to_json();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["FilePath", "FileName", "URL", "ThumbnailURL", "DeletionURL", "ShortenedURL", "Time", "TrayMenuText"]);
        assert_eq!(v["URL"], Value::Null);
        assert_eq!(v["FileName"], "a.png");
        assert_eq!(RecentTask::from_json(&v), Some(t));
    }
}
