//! `TaskManager.UpdateProgressUI`: while tasks upload, the average upload percentage is shown in the main window's
//! title (`ShareX Rust 0.3.1 Dev Portable - 50.6%`), on the tray icon and in its tooltip, and on the main window's taskbar
//! button. When no task uploads they go back to the plain title, the ShareX icon and no taskbar progress.

use crate::state::AppState;
use crate::sys::TaskbarProgress;
use gpui::{App, Global};
use sharex_core::TaskStatus;

/// The title last shown (`MainWindowIntegration.SetTitle`).
struct ShownTitle(String);

impl Global for ShownTitle {}

/// An update is waiting to run.
struct UpdatePending;

impl Global for UpdatePending {}

/// The average upload percentage of the working tasks, or `None` when no task works. Working tasks without progress
/// yet are not averaged; with none reporting progress it is 0.
pub fn average_progress(tasks: impl IntoIterator<Item = (TaskStatus, Option<f64>)>) -> Option<f64> {
    let mut working = false;
    let (mut sum, mut count) = (0.0, 0);
    for (status, percentage) in tasks {
        if status == TaskStatus::Working {
            working = true;
            if let Some(p) = percentage {
                sum += p;
                count += 1;
            }
        }
    }
    working.then(|| if count == 0 { 0.0 } else { sum / count as f64 })
}

/// A percentage as .NET formats it with `{0:0.0}` in the system's regional format. Percentages are never negative.
fn format_percentage(value: f64) -> String {
    let value = if value.is_finite() { value.max(0.0) } else { 0.0 };
    sharex_core::locale::decimal(value, 1)
}

/// The main window's title: `{0} - {1:0.0}%` while tasks work, the plain title otherwise.
pub fn title(base: &str, average: Option<f64>) -> String {
    match average {
        Some(average) => format!("{base} - {}%", format_percentage(average)),
        None => base.to_string(),
    }
}

/// The taskbar button: the average truncated to a whole percent of 100 while tasks work (`SetProgressValue((int)
/// averageProgress)`, clamped to 0 to 100), no progress otherwise (`TaskbarProgressBarStatus.NoProgress`).
pub fn taskbar_progress(average: Option<f64>) -> TaskbarProgress {
    match average {
        Some(average) => TaskbarProgress::Value((average as i64).clamp(0, 100) as u64),
        None => TaskbarProgress::None,
    }
}

/// The title the main window and the tray icon's tooltip show now.
pub fn shown_title(cx: &App) -> String {
    cx.try_global::<ShownTitle>().map_or_else(|| crate::main_window::title(cx), |t| t.0.clone())
}

/// Updates the title, the tray icon and the taskbar button from the tasks. Called whenever the task list changes.
/// It runs once the current update ends: a menu item of the main window runs inside its click, where the window
/// cannot be updated, so its title and native handle are out of reach until then.
pub fn update(cx: &mut App) {
    if cx.has_global::<UpdatePending>() {
        return;
    }
    cx.set_global(UpdatePending);
    cx.defer(|cx| {
        cx.remove_global::<UpdatePending>();
        apply(cx);
    });
}

fn apply(cx: &mut App) {
    let state = AppState::get(cx);
    let average = average_progress(state.tasks.iter().map(|t| (t.status, t.progress.map(|p| p.percentage()))));
    let taskbar_enabled = state.config.taskbar_progress_enabled;
    let title = title(&crate::main_window::title(cx), average);
    if cx.try_global::<ShownTitle>().is_none_or(|t| t.0 != title) {
        crate::main_window::set_title(&title, cx);
        crate::tray::set_tooltip(&title, cx);
        cx.set_global(ShownTitle(title));
    }
    crate::tray::update_progress(average, cx);
    // It is set on every update, as ShareX does, so the button a window shown again from the tray gets picks up the
    // next one.
    let on_button = cx.default_global::<OnTaskbarButton>().0;
    if let Some(progress) = button_progress(taskbar_enabled, on_button, average)
        && let Some(handle) = crate::main_window::native_handle(cx)
    {
        crate::sys::set_taskbar_progress(handle, progress);
        cx.set_global(OnTaskbarButton(progress != TaskbarProgress::None));
    }
}

/// Whether the taskbar button shows a percentage.
#[derive(Default)]
struct OnTaskbarButton(bool);
impl Global for OnTaskbarButton {}

/// What to set on the taskbar button. With `TaskbarProgressEnabled` off nothing (`TaskbarManager.Enabled`), but what is
/// `on_button` from before is cleared: the C# app leaves it there for good.
fn button_progress(enabled: bool, on_button: bool, average: Option<f64>) -> Option<TaskbarProgress> {
    if enabled { Some(taskbar_progress(average)) } else { on_button.then_some(TaskbarProgress::None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_leaves_the_taskbar_button_when_it_is_turned_off() {
        assert_eq!(button_progress(true, false, Some(40.0)), Some(TaskbarProgress::Value(40)));
        assert_eq!(button_progress(true, true, None), Some(TaskbarProgress::None));
        assert_eq!(button_progress(false, true, Some(40.0)), Some(TaskbarProgress::None));
        assert_eq!(button_progress(false, false, Some(40.0)), None);
    }

    #[test]
    fn average_progress_follows_update_progress_ui() {
        use TaskStatus::*;
        // No working task: the plain title and the ShareX icon.
        assert_eq!(average_progress([]), None);
        assert_eq!(average_progress([(Completed, None), (Failed, Some(40.0))]), None);
        // A task that is still preparing (its after capture tasks, a Save with dialog) does not count.
        assert_eq!(average_progress([(Preparing, None), (InQueue, None)]), None);
        // Working without progress yet: 0%.
        assert_eq!(average_progress([(Working, None)]), Some(0.0));
        // Only working tasks with progress are averaged.
        assert_eq!(average_progress([(Working, Some(10.0)), (Working, Some(25.0)), (Working, None), (Completed, Some(100.0))]), Some(17.5));
    }

    #[test]
    fn percentage_formats_like_dotnet_0_0() {
        // Each expected string is what .NET's `string.Format("{0:0.0}", value)` gave for the same double, with the
        // region's decimal separator.
        let r = |s: &str| s.replace('.', &sharex_core::locale::decimal_separator());
        let f = format_percentage;
        assert_eq!(f(0.0), r("0.0"));
        assert_eq!(f(50.6), r("50.6"));
        assert_eq!(f(100.0), r("100.0"));
        assert_eq!(f(33.333333333), r("33.3"));
        assert_eq!(f(99.96), r("100.0"));
        assert_eq!(f(0.04), r("0.0"));
        assert_eq!(f(0.004), r("0.0"));
        // Halves go away from zero, where Rust's `{:.1}` goes to even (0.25) or follows the binary value (1.45, 0.35).
        assert_eq!(f(0.25), r("0.3"));
        assert_eq!(f(12.75), r("12.8"));
        assert_eq!(f(0.05), r("0.1"));
        assert_eq!(f(0.35), r("0.4"));
        assert_eq!(f(1.45), r("1.5"));
        assert_eq!(f(0.15), r("0.2"));
        assert_eq!(f(10.45), r("10.5"));
        assert_eq!(f(99.95), r("100.0"));
        assert_eq!(f(0.049999999999999996), r("0.1"));
        assert_eq!(f(2.0 / 3.0 * 100.0), r("66.7"));
    }

    #[test]
    fn title_shows_the_percentage_only_while_tasks_work() {
        let sep = sharex_core::locale::decimal_separator();
        assert_eq!(title("ShareX Rust 22.4 Dev Portable", Some(50.6)), format!("ShareX Rust 22.4 Dev Portable - 50{sep}6%"));
        assert_eq!(title("ShareX Rust 22.4 Dev", Some(0.0)), format!("ShareX Rust 22.4 Dev - 0{sep}0%"));
        assert_eq!(title("ShareX Rust 22.4 Dev", None), "ShareX Rust 22.4 Dev");
    }

    #[test]
    fn taskbar_shows_whole_percents_and_clears_when_idle() {
        assert_eq!(taskbar_progress(None), TaskbarProgress::None);
        assert_eq!(taskbar_progress(Some(0.0)), TaskbarProgress::Value(0));
        // Truncated like `(int)averageProgress`.
        assert_eq!(taskbar_progress(Some(50.9)), TaskbarProgress::Value(50));
        assert_eq!(taskbar_progress(Some(100.0)), TaskbarProgress::Value(100));
        // Clamped like `currentValue.Clamp(0, maximumValue)`.
        assert_eq!(taskbar_progress(Some(130.0)), TaskbarProgress::Value(100));
    }
}
