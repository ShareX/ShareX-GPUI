//! Localized names of enum values (`EnumExtensions.GetLocalizedDescription`): `{Type}_{Value}` in the
//! HelpersLib catalog, falling back to the value's name.

use crate::enums::*;

fn describe(type_name: &str, value: &'static str) -> &'static str {
    describe_on(type_name, value, crate::sys::MACOS_LABELS)
}

fn describe_on(type_name: &str, value: &'static str, macos: bool) -> &'static str {
    override_for_platform(type_name, value, sharex_l10n::enum_description(type_name, value, value), macos)
}

/// Names the Finder, not Windows' Explorer, in "Show file in explorer" on macOS (D168), in every language.
fn override_for_platform(type_name: &str, value: &'static str, label: &'static str, macos: bool) -> &'static str {
    if macos && type_name == "AfterCaptureTasks" && value == "ShowInExplorer" {
        return sharex_l10n::tr(sharex_l10n::helpers::AfterCaptureTasks_ShowInExplorer_macOS);
    }
    label
}

pub fn hotkey_type_description(v: HotkeyType) -> &'static str {
    describe("HotkeyType", v.name())
}

pub fn after_capture_task_description(v: AfterCaptureTasks) -> &'static str {
    describe("AfterCaptureTasks", AfterCaptureTasks::name_of(v))
}

pub fn after_upload_task_description(v: AfterUploadTasks) -> &'static str {
    describe("AfterUploadTasks", AfterUploadTasks::name_of(v))
}

/// Any named enum, given its C# type name.
pub fn enum_description(type_name: &str, value: &'static str) -> &'static str {
    describe(type_name, value)
}

/// `text` as a sentence of its own, its first letter upper case: an error's message (written as a clause, `not
/// available on this platform`) after a translated sentence that ends with a full stop.
pub fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clause_after_a_full_stop_starts_a_sentence() {
        assert_eq!(sentence("not available on this platform"), "Not available on this platform");
        assert_eq!(sentence("Already upper"), "Already upper");
        assert_eq!(sentence("éclair"), "Éclair");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn show_in_explorer_names_finder_on_macos() {
        assert_eq!(describe_on("AfterCaptureTasks", "ShowInExplorer", true), "Show file in Finder");
        assert_eq!(describe_on("AfterCaptureTasks", "ShowInExplorer", false), "Show file in explorer");
        assert_eq!(describe_on("AfterCaptureTasks", "SaveImageToFile", true), "Save image to file");
        let expected = describe_on("AfterCaptureTasks", "ShowInExplorer", crate::sys::MACOS_LABELS);
        assert_eq!(after_capture_task_description(AfterCaptureTasks::ShowInExplorer), expected);
        assert_eq!(enum_description("AfterCaptureTasks", "ShowInExplorer"), expected);
        let quick_task = crate::settings::QuickTaskInfo {
            name: None,
            after_capture_tasks: AfterCaptureTasks::ShowInExplorer,
            after_upload_tasks: AfterUploadTasks::None,
        };
        assert_eq!(quick_task.label(), expected);
    }
}
