//! Notification sounds (`TaskHelpers.PlayNotificationSoundAsync`): after a capture, after a task completed, after an
//! action (a tool's result), and after an error. Each plays ShareX's own sound, or the task's custom sound file when
//! "Use custom ... sound" is on and a path is set (Task settings, Notifications). The sound plays on a thread of its
//! own (`Task.Run` with `SoundPlayer.PlaySync`), so nothing waits for it.
//!
//! Windows only, as in the reference, whose `SoundPlayer` is Windows only ([`crate::sys::sound`]).

use sharex_core::settings::task::TaskSettingsGeneral;
use sharex_core::settings::TaskSettings;
use sharex_core::NotificationSound;
use std::path::PathBuf;

static CAPTURE: &[u8] = include_bytes!("../assets/sounds/CaptureSound.wav");
static TASK_COMPLETED: &[u8] = include_bytes!("../assets/sounds/TaskCompletedSound.wav");
static ACTION_COMPLETED: &[u8] = include_bytes!("../assets/sounds/ActionCompletedSound.wav");
static ERROR: &[u8] = include_bytes!("../assets/sounds/ErrorSound.wav");

/// What to play for a notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    /// One of ShareX's own sounds (`Resources.*Sound`).
    Builtin(NotificationSound),
    /// The custom sound file (`Helpers.PlaySoundAsync(path)`, which plays nothing when the file is missing).
    File(PathBuf),
}

/// What `PlayNotificationSoundAsync` plays for `sound` with the task's settings, or nothing when its "Play sound
/// after ..." is off. An error plays when "Play sound after task is completed" is on (`PlaySoundAfterUpload`).
pub fn choose(sound: NotificationSound, g: &TaskSettingsGeneral) -> Option<Sound> {
    let (enabled, custom, path) = match sound {
        NotificationSound::Capture => (g.play_sound_after_capture, g.use_custom_capture_sound, &g.custom_capture_sound_path),
        NotificationSound::TaskCompleted => (g.play_sound_after_upload, g.use_custom_task_completed_sound, &g.custom_task_completed_sound_path),
        NotificationSound::ActionCompleted => (g.play_sound_after_action, g.use_custom_action_completed_sound, &g.custom_action_completed_sound_path),
        NotificationSound::Error => (g.play_sound_after_upload, g.use_custom_error_sound, &g.custom_error_sound_path),
    };
    if !enabled {
        return None;
    }
    Some(if custom && !path.is_empty() { Sound::File(PathBuf::from(path)) } else { Sound::Builtin(sound) })
}

fn builtin(sound: NotificationSound) -> &'static [u8] {
    match sound {
        NotificationSound::Capture => CAPTURE,
        NotificationSound::TaskCompleted => TASK_COMPLETED,
        NotificationSound::ActionCompleted => ACTION_COMPLETED,
        NotificationSound::Error => ERROR,
    }
}

/// `PlayNotificationSoundAsync(sound, taskSettings)`.
pub fn play(sound: NotificationSound, task: &TaskSettings) {
    play_general(sound, &task.general());
}

/// [`play`] with the default task settings (`PlayNotificationSoundAsync(sound)` without task settings).
pub fn play_default(sound: NotificationSound, cx: &gpui::App) {
    play_general(sound, &crate::state::AppState::get(cx).config.default_task_settings.general());
}

/// [`play`] with the task's general settings.
pub fn play_general(sound: NotificationSound, general: &TaskSettingsGeneral) {
    if !crate::sys::sound::AVAILABLE {
        return;
    }
    let Some(choice) = choose(sound, general) else { return };
    // A custom file that is missing plays nothing (`File.Exists`).
    if let Sound::File(path) = &choice
        && !path.is_file()
    {
        return;
    }
    let spawned = std::thread::Builder::new().name("sharex-sound".into()).spawn(move || {
        let played = match &choice {
            Sound::Builtin(s) => crate::sys::sound::play_wav(builtin(*s)),
            Sound::File(path) => crate::sys::sound::play_file(path),
        };
        if !played {
            log::warn!("playing the notification sound failed: {choice:?}");
        }
    });
    if let Err(e) = spawned {
        log::warn!("cannot play the notification sound: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::settings::task::TaskSettingsGeneral;

    fn general(task: &mut TaskSettings) -> &mut TaskSettingsGeneral {
        task.general_settings.get_or_insert_with(Default::default)
    }

    #[test]
    fn each_sound_follows_its_setting() {
        let mut task = TaskSettings::default();
        // On by default, with ShareX's own sounds.
        for s in [NotificationSound::Capture, NotificationSound::TaskCompleted, NotificationSound::ActionCompleted, NotificationSound::Error] {
            assert_eq!(choose(s, &task.general()), Some(Sound::Builtin(s)));
        }
        general(&mut task).play_sound_after_capture = false;
        assert_eq!(choose(NotificationSound::Capture, &task.general()), None);
        // An error follows "Play sound after task is completed".
        general(&mut task).play_sound_after_upload = false;
        assert_eq!(choose(NotificationSound::Error, &task.general()), None);
        assert_eq!(choose(NotificationSound::TaskCompleted, &task.general()), None);
        assert!(choose(NotificationSound::ActionCompleted, &task.general()).is_some());
    }

    #[test]
    fn a_custom_sound_needs_its_check_box_and_a_path() {
        let mut task = TaskSettings::default();
        general(&mut task).custom_action_completed_sound_path = "C:\\sounds\\done.wav".into();
        assert_eq!(choose(NotificationSound::ActionCompleted, &task.general()), Some(Sound::Builtin(NotificationSound::ActionCompleted)));
        general(&mut task).use_custom_action_completed_sound = true;
        assert_eq!(choose(NotificationSound::ActionCompleted, &task.general()), Some(Sound::File(PathBuf::from("C:\\sounds\\done.wav"))));
        general(&mut task).custom_action_completed_sound_path.clear();
        assert_eq!(choose(NotificationSound::ActionCompleted, &task.general()), Some(Sound::Builtin(NotificationSound::ActionCompleted)));
    }

    #[test]
    fn the_sounds_are_wav_files() {
        for data in [CAPTURE, TASK_COMPLETED, ACTION_COMPLETED, ERROR] {
            assert_eq!(&data[..4], b"RIFF");
            assert_eq!(&data[8..12], b"WAVE");
        }
    }
}
