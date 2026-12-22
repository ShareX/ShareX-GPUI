//! `HotkeysConfig.json`: the hotkeys and their workflows.

use super::task::TaskSettings;
use crate::enums::HotkeyType;
use crate::input_key::{HotkeyInfo, InputKey};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Names a hotkey while ShareX runs, wherever it moves in the list. It is not saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotkeyId(u64);

impl HotkeyId {
    fn next() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// The hotkey task settings come from, or none. It is no part of the settings: any two are equal.
#[derive(Clone, Copy, Debug, Default)]
pub struct HotkeyOrigin(Option<HotkeyId>);

impl PartialEq for HotkeyOrigin {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl HotkeyOrigin {
    fn new() -> Self {
        Self(Some(HotkeyId::next()))
    }

    pub fn id(self) -> Option<HotkeyId> {
        self.0
    }
}

/// One `Hotkeys` entry. `HotkeyInfo` stays small and `Copy` for the running hotkey system, so the
/// unknown fields of its JSON object are kept here instead of inside it: `other` holds the entry's
/// own unknown fields and `hotkey_info_other` the ones nested in `HotkeyInfo`, so a save drops
/// nothing ShareX wrote (SC-01).
#[derive(Clone, Debug, PartialEq)]
pub struct HotkeySettings {
    pub hotkey_info: HotkeyInfo,
    pub task_settings: TaskSettings,
    /// Hotkey fields this port does not model, kept so saving does not drop them (SC-01).
    pub other: Map<String, Value>,
    /// Fields inside the `HotkeyInfo` object this port does not model, kept so saving does not drop
    /// them (SC-01).
    pub hotkey_info_other: Map<String, Value>,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        Self {
            hotkey_info: HotkeyInfo::default(),
            task_settings: TaskSettings { origin: HotkeyOrigin::new(), ..TaskSettings::for_job(HotkeyType::None) },
            other: Map::new(),
            hotkey_info_other: Map::new(),
        }
    }
}

impl HotkeySettings {
    pub fn id(&self) -> Option<HotkeyId> {
        self.task_settings.origin.id()
    }

    /// `Duplicate`: the task and its settings, without the key and without the watched folders, which only one hotkey
    /// can upload from.
    pub fn duplicate(&self) -> Self {
        let mut copy = Self { hotkey_info: HotkeyInfo::default(), ..self.clone() };
        copy.task_settings.origin = HotkeyOrigin::new();
        copy.task_settings.watch_folder_enabled = false;
        copy.task_settings.watch_folder_list.clear();
        copy
    }

    pub fn new(job: HotkeyType, key: InputKey) -> Self {
        Self {
            hotkey_info: HotkeyInfo::new(key),
            task_settings: TaskSettings { origin: HotkeyOrigin::new(), ..TaskSettings::for_job(job) },
            other: Map::new(),
            hotkey_info_other: Map::new(),
        }
    }
}

impl<'de> Deserialize<'de> for HotkeySettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        /// The JSON shape of one `Hotkeys` entry, with the same flatten pattern as `other` (SC-01).
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase", default)]
        struct Raw {
            hotkey_info: RawHotkeyInfo,
            task_settings: TaskSettings,
            #[serde(flatten)]
            other: Map<String, Value>,
        }

        /// A missing `TaskSettings` gets the same default as `HotkeySettings::default`.
        impl Default for Raw {
            fn default() -> Self {
                Self {
                    hotkey_info: RawHotkeyInfo::default(),
                    task_settings: TaskSettings::for_job(HotkeyType::None),
                    other: Map::new(),
                }
            }
        }

        /// `HotkeyInfo`'s JSON shape; unlike `HotkeyInfo` it keeps unknown fields (SC-01).
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "PascalCase", default)]
        struct RawHotkeyInfo {
            hotkey: InputKey,
            win: bool,
            #[serde(flatten)]
            other: Map<String, Value>,
        }

        let raw = Raw::deserialize(d)?;
        Ok(Self {
            hotkey_info: HotkeyInfo {
                hotkey: raw.hotkey_info.hotkey,
                win: raw.hotkey_info.win,
            },
            task_settings: TaskSettings { origin: HotkeyOrigin::new(), ..raw.task_settings },
            other: raw.other,
            hotkey_info_other: raw.hotkey_info.other,
        })
    }
}

impl Serialize for HotkeySettings {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        /// The JSON shape of one `Hotkeys` entry, mirroring `Deserialize` above (SC-01).
        #[derive(Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct Raw<'a> {
            hotkey_info: RawHotkeyInfo<'a>,
            task_settings: &'a TaskSettings,
            #[serde(flatten)]
            other: &'a Map<String, Value>,
        }

        /// `HotkeyInfo`'s JSON shape, with its unknown fields flattened back in (SC-01).
        #[derive(Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct RawHotkeyInfo<'a> {
            hotkey: &'a InputKey,
            win: &'a bool,
            #[serde(flatten)]
            other: &'a Map<String, Value>,
        }

        Raw {
            hotkey_info: RawHotkeyInfo {
                hotkey: &self.hotkey_info.hotkey,
                win: &self.hotkey_info.win,
                other: &self.hotkey_info_other,
            },
            task_settings: &self.task_settings,
            other: &self.other,
        }
        .serialize(s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct HotkeysConfig {
    pub hotkeys: Vec<HotkeySettings>,
    pub application_version: String,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl HotkeysConfig {
    /// Where the hotkey `id` is in the list now; `None` once it is removed.
    pub fn position(&self, id: HotkeyId) -> Option<usize> {
        self.hotkeys.iter().position(|h| h.id() == Some(id))
    }

    pub fn by_id(&self, id: HotkeyId) -> Option<&HotkeySettings> {
        self.position(id).map(|i| &self.hotkeys[i])
    }

    pub fn by_id_mut(&mut self, id: HotkeyId) -> Option<&mut HotkeySettings> {
        self.position(id).map(|i| &mut self.hotkeys[i])
    }
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            hotkeys: default_hotkeys(),
            application_version: String::new(),
            other: Map::new(),
        }
    }
}

/// `HotkeyManager.GetDefaultHotkeyList`.
pub fn default_hotkeys() -> Vec<HotkeySettings> {
    let ps = InputKey::PRINT_SCREEN;
    vec![
        HotkeySettings::new(
            HotkeyType::RectangleRegion,
            InputKey::new(ps, true, false, false),
        ),
        HotkeySettings::new(
            HotkeyType::PrintScreen,
            InputKey::new(ps, false, false, false),
        ),
        HotkeySettings::new(
            HotkeyType::ActiveWindow,
            InputKey::new(ps, false, false, true),
        ),
        HotkeySettings::new(
            HotkeyType::ScreenRecorder,
            InputKey::new(ps, false, true, false),
        ),
        HotkeySettings::new(
            HotkeyType::ScreenRecorderGIF,
            InputKey::new(ps, true, true, false),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hotkey_is_found_wherever_it_moves() {
        let mut config: HotkeysConfig = serde_json::from_str(r#"{"Hotkeys":[{"TaskSettings":{"Job":"OCR"}},{"TaskSettings":{"Job":"OCR"}}]}"#).unwrap();
        let ids: Vec<_> = config.hotkeys.iter().map(|h| h.id().unwrap()).collect();
        assert_ne!(ids[0], ids[1]);
        assert_eq!(config.hotkeys[0], config.hotkeys[1], "the id is no part of the settings");
        config.hotkeys.swap(0, 1);
        assert_eq!((config.position(ids[0]), config.position(ids[1])), (Some(1), Some(0)));
        // A setting changed by its path is still the hotkey's.
        config.hotkeys[1].task_settings.set_path("Description", "text".into());
        assert_eq!(config.hotkeys[1].task_settings.description, "text");
        assert_eq!(config.position(ids[0]), Some(1));
        // A task's copy still says where it came from.
        assert_eq!(config.hotkeys[1].task_settings.clone().origin.id(), Some(ids[0]));
        config.hotkeys.remove(1);
        assert!(config.by_id(ids[0]).is_none());
        assert!(!serde_json::to_string(&config).unwrap().contains("rigin"));
    }

    #[test]
    fn a_duplicate_has_no_key_and_watches_nothing() {
        let mut hotkey = HotkeySettings::new(HotkeyType::OCR, InputKey::NONE);
        hotkey.task_settings.description = "text".into();
        hotkey.task_settings.watch_folder_enabled = true;
        hotkey.task_settings.watch_folder_list.push(Default::default());
        let copy = hotkey.duplicate();
        assert_eq!(copy.task_settings.description, "text");
        assert!(!copy.task_settings.watch_folder_enabled && copy.task_settings.watch_folder_list.is_empty());
        assert_ne!(copy.id(), hotkey.id());
    }
}
