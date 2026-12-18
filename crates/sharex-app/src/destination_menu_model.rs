//! The Destinations menu as plain data (`BuildDestinationsMenu`'s model): a pure function of the task
//! settings, with no gpui types, so it can be unit tested and reused (the Task page can build the same menu).
//!
//! `menus.rs` maps this model onto flyout entries. Headers are the `TaskSettingsForm_UpdateUploaderMenuNames_*`
//! strings with `{0}` replaced by the selected destination's label, exactly as the C# app's
//! `UpdateUploaderMenuNames` does.

use sharex_core::destinations::{self, DestinationList};
use sharex_core::settings::TaskSettings;
use sharex_l10n::{main as m, tr, Key};

/// One of the five destination categories of the Destinations menu, in menu order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestinationSectionKind {
    Image,
    Text,
    File,
    UrlShortener,
    UrlSharing,
}

/// A destination: the enum value as stored in the task settings, with its display label and radio state.
/// `children` carries the file destinations under the image and text sections' "FileUploader" entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationMenuItem {
    pub label: String,
    /// The enum value name written back to the task settings when the item is picked ("Imgur").
    pub value: String,
    pub selected: bool,
    pub children: Vec<DestinationMenuItem>,
}

/// One category submenu: its header and its destinations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationSection {
    pub kind: DestinationSectionKind,
    /// `TaskSettingsForm_UpdateUploaderMenuNames_*` with `{0}` replaced by `accent`.
    pub header: String,
    /// The selected destination's label, drawn in the accent color.
    pub accent: String,
    pub items: Vec<DestinationMenuItem>,
}

/// The whole Destinations menu: the five category submenus, then "Destination settings...".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationsMenuModel {
    pub sections: Vec<DestinationSection>,
    /// The "Destination settings..." item's label.
    pub settings_item: String,
}

/// Whether the Task page's "Override destinations" check is on (`OverrideValue`): always for the default
/// task settings, otherwise the inverse of the target's `use_default_destinations`.
pub fn destinations_overridden(is_default: bool, use_default_destinations: bool) -> bool {
    is_default || !use_default_destinations
}

/// The check box's setter: override on means the target stops using the default destinations. Going on
/// starts from the current defaults (C# `SetDefaultSettings` copies the seven destination fields while
/// `UseDefaultDestinations` is true), so the effective destinations do not change; going off keeps the
/// stored values.
pub fn set_destinations_overridden(task: &mut TaskSettings, overridden: bool, defaults: &TaskSettings) {
    if overridden && task.use_default_destinations {
        task.image_destination = defaults.image_destination.clone();
        task.image_file_destination = defaults.image_file_destination.clone();
        task.text_destination = defaults.text_destination.clone();
        task.text_file_destination = defaults.text_file_destination.clone();
        task.file_destination = defaults.file_destination.clone();
        task.url_shortener_destination = defaults.url_shortener_destination.clone();
        task.url_sharing_service_destination = defaults.url_sharing_service_destination.clone();
    }
    task.use_default_destinations = !overridden;
}

/// `BuildDestinationsMenu`: the uploaders of each data type, with the selected one marked. Built from the
/// same task settings, lists and strings the flyout menu in `menus.rs` reads, so mapping this model
/// reproduces that menu item for item.
pub fn destinations_menu_model(task: &TaskSettings) -> DestinationsMenuModel {
    let image_name = if task.image_destination == "FileUploader" {
        destinations::FILE_DESTINATIONS.describe(&task.image_file_destination)
    } else {
        destinations::IMAGE_DESTINATIONS.describe(&task.image_destination)
    };
    let text_name = if task.text_destination == "FileUploader" {
        destinations::FILE_DESTINATIONS.describe(&task.text_file_destination)
    } else {
        destinations::TEXT_DESTINATIONS.describe(&task.text_destination)
    };
    DestinationsMenuModel {
        sections: vec![
            section(
                DestinationSectionKind::Image,
                m::TaskSettingsForm_UpdateUploaderMenuNames_Image_uploader___0_,
                &destinations::IMAGE_DESTINATIONS,
                &task.image_destination,
                Some(&task.image_file_destination),
                image_name,
            ),
            section(
                DestinationSectionKind::Text,
                m::TaskSettingsForm_UpdateUploaderMenuNames_Text_uploader___0_,
                &destinations::TEXT_DESTINATIONS,
                &task.text_destination,
                Some(&task.text_file_destination),
                text_name,
            ),
            section(
                DestinationSectionKind::File,
                m::TaskSettingsForm_UpdateUploaderMenuNames_File_uploader___0_,
                &destinations::FILE_DESTINATIONS,
                &task.file_destination,
                None,
                destinations::FILE_DESTINATIONS.describe(&task.file_destination),
            ),
            section(
                DestinationSectionKind::UrlShortener,
                m::TaskSettingsForm_UpdateUploaderMenuNames_URL_shortener___0_,
                &destinations::URL_SHORTENERS,
                &task.url_shortener_destination,
                None,
                destinations::URL_SHORTENERS.describe(&task.url_shortener_destination),
            ),
            section(
                DestinationSectionKind::UrlSharing,
                m::TaskSettingsForm_UpdateUploaderMenuNames_URL_sharing_service___0_,
                &destinations::URL_SHARING_SERVICES,
                &task.url_sharing_service_destination,
                None,
                destinations::URL_SHARING_SERVICES.describe(&task.url_sharing_service_destination),
            ),
        ],
        settings_item: tr(m::MainMenuBuilder_DestinationSettings).into(),
    }
}

/// One category submenu. `file_selected` is the image or text task's file destination: the "FileUploader"
/// entry carries the file destinations as nested children.
fn section(
    kind: DestinationSectionKind,
    key: Key,
    list: &'static DestinationList,
    selected: &str,
    file_selected: Option<&str>,
    accent: &'static str,
) -> DestinationSection {
    DestinationSection {
        kind,
        header: tr(key).replace("{0}", accent),
        accent: accent.into(),
        items: list
            .names()
            .map(|name| DestinationMenuItem {
                label: list.describe(name).into(),
                value: name.into(),
                selected: selected == name,
                children: if name == "FileUploader" {
                    file_selected.map(file_items).unwrap_or_default()
                } else {
                    Vec::new()
                },
            })
            .collect(),
    }
}

/// The file destinations under "File uploader", with `selected` marked.
fn file_items(selected: &str) -> Vec<DestinationMenuItem> {
    destinations::FILE_DESTINATIONS
        .names()
        .map(|name| DestinationMenuItem {
            label: destinations::FILE_DESTINATIONS.describe(name).into(),
            value: name.into(),
            selected: selected == name,
            children: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_section(model: &DestinationsMenuModel, kind: DestinationSectionKind) -> &DestinationSection {
        model.sections.iter().find(|s| s.kind == kind).unwrap()
    }

    fn selected_values(items: &[DestinationMenuItem]) -> Vec<&str> {
        items.iter().filter(|i| i.selected).map(|i| i.value.as_str()).collect()
    }

    /// `tr` reads the generated catalogs directly (English until `set_language` runs), so the tests assert
    /// the exact English strings; no window or translation context is involved.
    #[test]
    fn headers_replace_the_placeholder_with_the_selected_destination() {
        let model = destinations_menu_model(&TaskSettings::default());
        assert_eq!(find_section(&model, DestinationSectionKind::Image).header, "Image uploader: Imgur");
        assert_eq!(find_section(&model, DestinationSectionKind::Text).header, "Text uploader: Pastebin");
        assert_eq!(find_section(&model, DestinationSectionKind::File).header, "File uploader: Dropbox");
        assert_eq!(find_section(&model, DestinationSectionKind::UrlShortener).header, "URL shortener: bit.ly");
        assert_eq!(find_section(&model, DestinationSectionKind::UrlSharing).header, "URL sharing service: Email");
        for s in &model.sections {
            assert!(!s.header.contains("{0}"), "placeholder left in {}", s.header);
            assert!(s.header.contains(s.accent.as_str()), "header does not show the accent {}", s.accent);
        }
    }

    #[test]
    fn exactly_one_selected_item_per_category() {
        let model = destinations_menu_model(&TaskSettings::default());
        for s in &model.sections {
            assert_eq!(selected_values(&s.items).len(), 1, "{:?} has one selected destination", s.kind);
            for item in &s.items {
                if !item.children.is_empty() {
                    assert_eq!(selected_values(&item.children).len(), 1, "{:?}'s File uploader children have one selected destination", s.kind);
                }
            }
        }
    }

    #[test]
    fn selection_follows_the_passed_destination() {
        let mut task = TaskSettings::default();
        task.image_destination = "Flickr".into();
        task.text_destination = "Gist".into();
        task.url_shortener_destination = "TINYURL".into();
        let model = destinations_menu_model(&task);

        let image = find_section(&model, DestinationSectionKind::Image);
        assert_eq!(image.header, "Image uploader: Flickr");
        assert_eq!(image.accent, "Flickr");
        assert_eq!(selected_values(&image.items), vec!["Flickr"]);

        let text = find_section(&model, DestinationSectionKind::Text);
        assert_eq!(text.header, "Text uploader: GitHub Gist");
        assert_eq!(text.accent, "GitHub Gist");
        assert_eq!(selected_values(&text.items), vec!["Gist"]);

        let shortener = find_section(&model, DestinationSectionKind::UrlShortener);
        assert_eq!(shortener.header, "URL shortener: tinyurl.com");
        assert_eq!(shortener.accent, "tinyurl.com");
        assert_eq!(selected_values(&shortener.items), vec!["TINYURL"]);
    }

    #[test]
    fn file_uploader_children_under_the_image_and_text_sections() {
        let mut task = TaskSettings::default();
        task.image_destination = "FileUploader".into();
        task.image_file_destination = "AmazonS3".into();
        task.text_file_destination = "FTP".into();
        let model = destinations_menu_model(&task);

        // With "File uploader" selected, the header shows the file destination's label.
        let image = find_section(&model, DestinationSectionKind::Image);
        assert_eq!(image.header, "Image uploader: Amazon S3");
        assert_eq!(image.accent, "Amazon S3");
        let file_uploader = image.items.iter().find(|i| i.value == "FileUploader").unwrap();
        assert_eq!(file_uploader.label, "File uploader");
        assert!(file_uploader.selected);
        assert_eq!(selected_values(&file_uploader.children), vec!["AmazonS3"]);
        assert_eq!(file_uploader.children.iter().find(|c| c.value == "AmazonS3").unwrap().label, "Amazon S3");

        // The text section's "File uploader" is unselected (Pastebin is) but still carries the children,
        // with the task's text file destination marked.
        let text = find_section(&model, DestinationSectionKind::Text);
        assert_eq!(text.header, "Text uploader: Pastebin");
        let text_file_uploader = text.items.iter().find(|i| i.value == "FileUploader").unwrap();
        assert!(!text_file_uploader.selected);
        assert_eq!(selected_values(&text_file_uploader.children), vec!["FTP"]);
    }

    #[test]
    fn settings_item_is_destination_settings() {
        let model = destinations_menu_model(&TaskSettings::default());
        assert_eq!(model.settings_item, "Destination settings...");
    }

    #[test]
    fn every_destination_appears_exactly_once() {
        let model = destinations_menu_model(&TaskSettings::default());
        let lists = [
            (DestinationSectionKind::Image, &destinations::IMAGE_DESTINATIONS),
            (DestinationSectionKind::Text, &destinations::TEXT_DESTINATIONS),
            (DestinationSectionKind::File, &destinations::FILE_DESTINATIONS),
            (DestinationSectionKind::UrlShortener, &destinations::URL_SHORTENERS),
            (DestinationSectionKind::UrlSharing, &destinations::URL_SHARING_SERVICES),
        ];
        for (kind, list) in lists {
            let s = find_section(&model, kind);
            assert_eq!(s.items.len(), list.values.len(), "{kind:?} lists every value");
            for name in list.names() {
                assert_eq!(s.items.iter().filter(|i| i.value == name).count(), 1, "{kind:?} lists {name} once");
                assert_eq!(s.items.iter().find(|i| i.value == name).unwrap().label, list.describe(name), "{kind:?} labels {name}");
            }
        }
        // The file destinations also appear exactly once as the children of "File uploader" in the image
        // and text sections.
        for kind in [DestinationSectionKind::Image, DestinationSectionKind::Text] {
            let file_uploader = find_section(&model, kind).items.iter().find(|i| i.value == "FileUploader").unwrap();
            assert_eq!(file_uploader.children.len(), destinations::FILE_DESTINATIONS.values.len(), "{kind:?}'s File uploader lists every file destination");
            for name in destinations::FILE_DESTINATIONS.names() {
                assert_eq!(file_uploader.children.iter().filter(|c| c.value == name).count(), 1, "{kind:?}'s File uploader lists {name} once");
            }
        }
    }

    #[test]
    fn override_maps_to_the_inverse_of_use_default_destinations() {
        // Default page: always on, whatever the flag says.
        assert!(destinations_overridden(true, true));
        assert!(destinations_overridden(true, false));
        // Hotkey page: override on = use_default_destinations false.
        assert!(!destinations_overridden(false, true));
        assert!(destinations_overridden(false, false));

        let defaults = TaskSettings::default();
        let mut task = TaskSettings::default();
        assert!(task.use_default_destinations);
        set_destinations_overridden(&mut task, true, &defaults);
        assert!(!task.use_default_destinations);
        assert!(destinations_overridden(false, task.use_default_destinations));
        set_destinations_overridden(&mut task, false, &defaults);
        assert!(task.use_default_destinations);
    }

    fn custom_defaults() -> TaskSettings {
        let mut d = TaskSettings::default();
        d.image_destination = "Flickr".into();
        d.image_file_destination = "AmazonS3".into();
        d.text_destination = "Gist".into();
        d.text_file_destination = "FTP".into();
        d.file_destination = "OneDrive".into();
        d.url_shortener_destination = "TINYURL".into();
        d.url_sharing_service_destination = "Twitter".into();
        d
    }

    fn destination_fields(t: &TaskSettings) -> [&str; 7] {
        [
            &t.image_destination,
            &t.image_file_destination,
            &t.text_destination,
            &t.text_file_destination,
            &t.file_destination,
            &t.url_shortener_destination,
            &t.url_sharing_service_destination,
        ]
        .map(|s| s.as_str())
    }

    #[test]
    fn ticking_override_copies_the_defaults_so_the_effective_destinations_do_not_change() {
        let defaults = custom_defaults();
        // A hotkey with different stored values (built-in defaults or old data) still using the defaults.
        let mut hotkey = TaskSettings::default();
        assert!(hotkey.use_default_destinations);
        assert_ne!(destination_fields(&hotkey), destination_fields(&defaults));
        set_destinations_overridden(&mut hotkey, true, &defaults);
        assert!(!hotkey.use_default_destinations);
        assert_eq!(destination_fields(&hotkey), destination_fields(&defaults));
    }

    #[test]
    fn unticking_leaves_the_stored_values() {
        let defaults = custom_defaults();
        let mut hotkey = TaskSettings::default();
        hotkey.use_default_destinations = false;
        hotkey.image_destination = "Gist".into();
        hotkey.file_destination = "FTP".into();
        let before = hotkey.clone();
        set_destinations_overridden(&mut hotkey, false, &defaults);
        assert!(hotkey.use_default_destinations);
        assert_eq!(destination_fields(&hotkey), destination_fields(&before));
    }

    #[test]
    fn ticking_when_already_overridden_keeps_the_own_values() {
        let defaults = custom_defaults();
        let mut hotkey = TaskSettings::default();
        hotkey.use_default_destinations = false;
        hotkey.image_destination = "Gist".into();
        set_destinations_overridden(&mut hotkey, true, &defaults);
        assert_eq!(hotkey.image_destination, "Gist");
    }
}
