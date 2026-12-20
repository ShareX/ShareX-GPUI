//! Moving the C# app's registrations to this app (#1764, D269). Someone who moves from the C# ShareX still has its
//! startup shortcut, Send To shortcut, Explorer context menus and browser extension host pointing at the C# app, and
//! this app shows those options as off: C# keeps starting at login and from Explorer, and both apps run and fight over
//! the hotkeys (D099). So the first start looks for them and, when any of them starts the C# app, asks once whether to
//! move them here. Nothing changes without a yes; the answer is kept in `CSharpIntegrationTakeover.json` in the personal
//! folder, so it is never asked again, and so is a first start that found nothing. Not in `ApplicationConfig.json`:
//! both apps use the same file in `Documents\ShareX`, and the C# app drops fields it doesn't know whenever it saves,
//! so the people who answered No and still run the C# app would be asked on every start. A yes turns on each found
//! option here through the same calls as the Integration page, which replace the C# app's entry (they share the names
//! and keys), and leaves the C# app's own files alone.
//!
//! The C# app is built for Windows only, so only Windows has anything to find (`sys::csharp_registrations`). What is
//! read goes through [`SystemReads`], so the detection is tested here without the real registry or shortcuts.
//!
//! A C# app is a `ShareX.exe` that is not this executable, with `ShareX.HelpersLib.dll` beside it: every C# build
//! (the Avalonia app and the WinForms ShareX before it) ships that library, and this app does not. An entry for an
//! executable that is gone, or for another copy of this app, is not offered.

use crate::integration::{self, eq_ordinal_ignore_case, AppLocation, Browser, ShellMenu};
use crate::message_box::{self, Buttons, DialogResult, Icon, MessageBox};
use crate::state::AppState;
use gpui::App;
use sharex_l10n::{main as m, tr};
use std::path::{Path, PathBuf};

/// One option of the Integration page whose registration can start the C# app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    /// "Run ShareX when Windows starts": `ShareX.lnk` in the Startup folder (`StartupManager`).
    Startup,
    /// An Explorer context menu entry (`IntegrationHelpers.CreateShellContextMenuButton` and the editor ones).
    ShellMenu(ShellMenu),
    /// "Show ShareX in Send to menu": `ShareX.lnk` in the Send To folder.
    SendTo,
    /// The browser extension's native messaging host (`CreateChromeExtensionSupport`, `CreateFirefoxAddonSupport`).
    Browser(Browser),
}

/// Every registration, in the Integration page's order.
pub const ALL: [Registration; 7] = [
    Registration::Startup,
    Registration::ShellMenu(ShellMenu::Upload),
    Registration::ShellMenu(ShellMenu::ImageEditor),
    Registration::ShellMenu(ShellMenu::PhotoEditor),
    Registration::SendTo,
    Registration::Browser(Browser::Chrome),
    Registration::Browser(Browser::Firefox),
];

/// What detection reads from the system: the current user's registry, shortcuts and files.
pub trait SystemReads {
    /// A `REG_SZ` value under `HKEY_CURRENT_USER` (`None` for the default value).
    fn registry_string(&self, path: &str, name: Option<&str>) -> Option<String>;
    /// The path a shortcut starts, or `None` when there is no shortcut or it can't be read.
    fn shortcut_target(&self, file: &Path) -> Option<String>;
    fn is_file(&self, path: &Path) -> bool;
    fn read_text(&self, path: &Path) -> Option<String>;
    /// `Environment.SpecialFolder.Startup`.
    fn startup_folder(&self) -> Option<PathBuf>;
    /// `Environment.SpecialFolder.SendTo`.
    fn send_to_folder(&self) -> Option<PathBuf>;
    /// Task Manager turned the Startup folder's `ShareX.lnk` off (`StartupApproved`).
    fn startup_disabled_by_user(&self) -> bool;
}

/// The shortcut both apps put in the Startup and Send To folders (`GetShortcutPath(folder, "ShareX")`).
const SHORTCUT: &str = "ShareX.lnk";
/// The C# app's executable.
const CSHARP_EXE: &str = "ShareX.exe";
/// A library every C# build ships beside its executable, and this app does not.
const CSHARP_LIBRARY: &str = "ShareX.HelpersLib.dll";

/// The folder part of a Windows path, with its trailing separator; empty when there is none. Split on either
/// separator, as [`AppLocation::new`] does, so the tests use the same paths on every system.
fn folder_of(path: &str) -> &str {
    path.rfind(['\\', '/']).map_or("", |i| &path[..=i])
}

fn file_name_of(path: &str) -> &str {
    path.rfind(['\\', '/']).map_or(path, |i| &path[i + 1..])
}

/// Whether `exe` is a C# ShareX other than `own`: see the module's description.
pub fn is_csharp_sharex(reads: &dyn SystemReads, exe: &str, own: &Path) -> bool {
    let exe = exe.trim();
    !exe.is_empty()
        && eq_ordinal_ignore_case(file_name_of(exe), CSHARP_EXE)
        && !eq_ordinal_ignore_case(exe, &own.to_string_lossy())
        && reads.is_file(Path::new(exe))
        && reads.is_file(Path::new(&format!("{}{CSHARP_LIBRARY}", folder_of(exe))))
}

/// The program a registered command line starts: its first quoted part (`"C:\...\ShareX.exe" "%1"`, as both apps
/// write it), else everything up to the first space.
pub fn command_program(command: &str) -> Option<&str> {
    let command = command.trim_start();
    let program = match command.strip_prefix('"') {
        Some(rest) => &rest[..rest.find('"')?],
        None => command.split(' ').next()?,
    };
    (!program.is_empty()).then_some(program)
}

/// Whether a shortcut starts a C# ShareX.
fn shortcut_starts_csharp(reads: &dyn SystemReads, file: &Path, own: &Path) -> bool {
    reads.shortcut_target(file).is_some_and(|target| is_csharp_sharex(reads, &target, own))
}

/// Whether the browser's host key names a manifest whose host program is the C# app's
/// (`ShareX_NativeMessagingHost.exe` beside a C# `ShareX.exe`). The manifest's `path` is relative to the manifest, as
/// the C# app ships it, or absolute.
fn browser_host_is_csharp(reads: &dyn SystemReads, browser: Browser, own: &Path) -> bool {
    let Some(manifest) = reads.registry_string(browser.registry_key(), None) else { return false };
    let Some(text) = reads.read_text(Path::new(&manifest)) else { return false };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(sharex_core::settings::strip_bom(&text)) else { return false };
    let Some(host) = json.get("path").and_then(|p| p.as_str()).filter(|p| !p.is_empty()) else { return false };
    let absolute = host.starts_with(['\\', '/']) || host.as_bytes().get(1) == Some(&b':');
    let host = if absolute { host.to_string() } else { format!("{}{host}", folder_of(&manifest)) };
    reads.is_file(Path::new(&host)) && is_csharp_sharex(reads, &format!("{}{CSHARP_EXE}", folder_of(&host)), own)
}

/// Whether the registration is on and starts a C# ShareX, as the C# app's own check would find it on.
pub fn starts_csharp(reads: &dyn SystemReads, registration: Registration, own: &Path) -> bool {
    match registration {
        // A shortcut Task Manager turned off is off in the C# app too (`StartupState.DisabledByUser`).
        Registration::Startup => {
            reads.startup_folder().is_some_and(|folder| shortcut_starts_csharp(reads, &folder.join(SHORTCUT), own)) && !reads.startup_disabled_by_user()
        }
        Registration::SendTo => reads.send_to_folder().is_some_and(|folder| shortcut_starts_csharp(reads, &integration::send_to_shortcut(&folder), own)),
        // The C# check: every command key of the entry (both for Upload, files and folders) starts it.
        Registration::ShellMenu(menu) => integration::shell_menu_entry(menu, &AppLocation::new(own), "").checks.iter().all(|check| {
            reads.registry_string(&check.path, check.name).as_deref().and_then(command_program).is_some_and(|program| is_csharp_sharex(reads, program, own))
        }),
        Registration::Browser(browser) => browser_host_is_csharp(reads, browser, own),
    }
}

/// The registrations that start a C# ShareX, in the Integration page's order.
pub fn detect(reads: &dyn SystemReads, own: &Path) -> Vec<Registration> {
    ALL.into_iter().filter(|&r| starts_csharp(reads, r, own)).collect()
}

/// The option's name on the Integration page, in the current language.
pub fn label(registration: Registration) -> String {
    match registration {
        Registration::Startup => crate::startup::label(),
        Registration::ShellMenu(menu) => tr(match menu {
            ShellMenu::Upload => m::ApplicationSettingsWindow_ShowUploadWithShareXButtonInWindowsExplorerContextMenu,
            ShellMenu::ImageEditor => m::ApplicationSettingsWindow_ShowEditWithShareXButtonInWindowsExplorerContextMenu,
            ShellMenu::PhotoEditor => m::ApplicationSettingsWindow_ShowEditWithShareXPhotoEditorButtonInWindowsExplorerContextMenu,
        })
        .to_string(),
        Registration::SendTo => tr(m::ApplicationSettingsWindow_ShowShareXInSendToMenu).to_string(),
        Registration::Browser(Browser::Chrome) => tr(m::ApplicationSettingsWindow_EnableChromeExtensionSupport).to_string(),
        Registration::Browser(Browser::Firefox) => tr(m::ApplicationSettingsWindow_EnableFirefoxAddonSupport).to_string(),
    }
}

/// The options as a list, one per line.
fn list(registrations: &[Registration]) -> String {
    registrations.iter().map(|&r| format!("• {}", label(r))).collect::<Vec<_>>().join("\n")
}

/// The question: the options found, then whether to move them.
pub fn question(found: &[Registration]) -> MessageBox {
    // `MessageBox.Show(text, "ShareX", MessageBoxButtons.YesNo, MessageBoxIcon.Question)`, as the C# app asks.
    MessageBox::new(tr(m::IntegrationTakeover_Message).replace("{0}", &list(found)), "ShareX", Buttons::YesNo).icon(Icon::Question)
}

/// The file in the personal folder that records the answer (Rust only, D269).
const ANSWER_FILE: &str = "CSharpIntegrationTakeover.json";

/// The answer kept in [`ANSWER_FILE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    /// The first start found nothing to move.
    NothingFound,
}

/// Whether the first start should look: not yet answered in `personal_folder`, and never in sandbox mode, which must
/// not change the system.
pub fn should_look(personal_folder: &Path, sandbox: bool) -> bool {
    !sandbox && !personal_folder.join(ANSWER_FILE).exists()
}

/// Keeps the answer in `personal_folder`, so it is never asked again.
pub fn record(personal_folder: &Path, answer: Answer) -> std::io::Result<()> {
    std::fs::create_dir_all(personal_folder)?;
    std::fs::write(personal_folder.join(ANSWER_FILE), format!("{{\"Answer\":\"{answer:?}\"}}\n"))
}

fn finish(answer: Answer, cx: &App) {
    let folder = AppState::get(cx).paths.personal_folder.clone();
    if let Err(e) = record(&folder, answer) {
        log::error!("cannot save the answer to moving the C# app's registrations: {e}");
    }
}

/// At startup: looks for the C# app's registrations on the first start, and asks once whether to move the ones found
/// to this app, over the main window when it is open. While the icon pack prompt is due it waits for that to close
/// ([`crate::icon_pack_prompt`] calls this again), so the two don't open at once.
pub fn offer_once(cx: &mut App) {
    let state = AppState::get(cx);
    if !should_look(&state.paths.personal_folder, state.paths.sandbox)
        || crate::icon_pack_prompt::should_show(&state.config, state.paths.sandbox)
    {
        return;
    }
    let Some(reads) = crate::sys::csharp_registrations::reads() else { return };
    let Ok(own) = std::env::current_exe() else { return };
    let started = std::time::Instant::now();
    let found = detect(&*reads, &own);
    log::info!("looked for the C# app's registrations in {:?}: {found:?}", started.elapsed());
    if found.is_empty() {
        finish(Answer::NothingFound, cx);
        return;
    }
    let owner = crate::main_window::handle(cx);
    message_box::show_over(
        owner,
        question(&found),
        move |result, _, cx| match result {
            DialogResult::Yes => {
                finish(Answer::Yes, cx);
                move_here(&found, cx);
            }
            DialogResult::No => finish(Answer::No, cx),
            // The box went without an answer (ShareX quit): asked again next time.
            _ => {}
        },
        cx,
    );
}

/// Turns each option on for this executable through the Integration page's own calls, which replace the C# app's
/// entry, then shows the page's boxes the new state and lists any that did not take.
fn move_here(found: &[Registration], cx: &mut App) {
    let failed: Vec<Registration> = found.iter().copied().filter(|&r| !move_one(r)).collect();
    crate::startup::refresh(cx);
    crate::app_settings::refresh_integration(cx);
    cx.refresh_windows();
    if failed.is_empty() {
        log::info!("moved the C# app's registrations here: {found:?}");
        return;
    }
    log::error!("could not move the C# app's registrations here: {failed:?}");
    let text = tr(m::IntegrationTakeover_Failed).replace("{0}", &list(&failed));
    let owner = crate::main_window::handle(cx);
    cx.defer(move |cx| message_box::show_over(owner, MessageBox::error(text), |_, _, _| {}, cx));
}

/// Moves one option here; whether it is on for this executable afterwards.
fn move_one(registration: Registration) -> bool {
    match registration {
        Registration::Startup => match crate::sys::startup::set(true) {
            Ok(()) => crate::sys::startup::state() == Ok(crate::sys::startup::StartupState::Enabled),
            Err(e) => {
                log::error!("startup entry: {e}");
                false
            }
        },
        Registration::ShellMenu(menu) => {
            integration::set_shell_menu(menu, true);
            integration::shell_menu_enabled(menu)
        }
        Registration::SendTo => integration::set_send_to(true).is_ok() && integration::send_to_enabled(),
        // Without this app's manifest beside it the host could not start, so the C# app's key is left as it is. The
        // manifest is looked for where the registration points: beside the launcher when one started this program.
        Registration::Browser(browser) => {
            let own = sharex_core::paths::effective_executable_path();
            if !own.is_some_and(|own| browser.manifest_path(&own).is_file()) {
                log::error!("{browser:?} native messaging host: no {} beside this executable", browser.manifest_file_name());
                return false;
            }
            integration::set_browser(browser, true).is_ok() && integration::browser_enabled(browser)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::tests::MemoryRegistry;
    use crate::integration::Registry as _;
    use std::collections::BTreeMap;

    /// A system in memory: the registry, the files (by lowercase path, with their text) and the shortcuts' targets.
    #[derive(Default)]
    struct Memory {
        registry: MemoryRegistry,
        files: BTreeMap<String, String>,
        shortcuts: BTreeMap<String, String>,
        startup_disabled: bool,
    }

    const STARTUP: &str = r"C:\Users\me\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup";
    const SEND_TO: &str = r"C:\Users\me\AppData\Roaming\Microsoft\Windows\SendTo";
    const CSHARP: &str = r"C:\Program Files\ShareX\ShareX.exe";
    const OWN: &str = r"C:\Users\me\ShareX Rust\sharex.exe";

    fn key(path: &Path) -> String {
        path.to_string_lossy().to_lowercase()
    }

    impl Memory {
        fn file(&mut self, path: &str, text: &str) {
            self.files.insert(key(Path::new(path)), text.into());
        }

        /// A C# app's folder: its executable and its library.
        fn csharp_app(&mut self, exe: &str) {
            self.file(exe, "");
            self.file(&format!("{}{CSHARP_LIBRARY}", folder_of(exe)), "");
        }

        fn shortcut(&mut self, folder: &str, target: &str) {
            self.shortcuts.insert(key(&Path::new(folder).join(SHORTCUT)), target.into());
        }
    }

    impl SystemReads for Memory {
        fn registry_string(&self, path: &str, name: Option<&str>) -> Option<String> {
            self.registry.get_string(path, name)
        }
        fn shortcut_target(&self, file: &Path) -> Option<String> {
            self.shortcuts.get(&key(file)).cloned()
        }
        fn is_file(&self, path: &Path) -> bool {
            self.files.contains_key(&key(path))
        }
        fn read_text(&self, path: &Path) -> Option<String> {
            self.files.get(&key(path)).cloned()
        }
        fn startup_folder(&self) -> Option<PathBuf> {
            Some(STARTUP.into())
        }
        fn send_to_folder(&self) -> Option<PathBuf> {
            Some(SEND_TO.into())
        }
        fn startup_disabled_by_user(&self) -> bool {
            self.startup_disabled
        }
    }

    fn own() -> &'static Path {
        Path::new(OWN)
    }

    /// A system where the C# app at `exe` registered all seven options, as it writes them.
    fn csharp_registered_everything(exe: &str) -> Memory {
        let mut sys = Memory::default();
        sys.csharp_app(exe);
        sys.shortcut(STARTUP, exe);
        sys.shortcut(SEND_TO, exe);
        let app = AppLocation::new(Path::new(exe));
        for menu in [ShellMenu::Upload, ShellMenu::ImageEditor, ShellMenu::PhotoEditor] {
            integration::set_registered(&mut sys.registry, &integration::shell_menu_entry(menu, &app, "Upload with ShareX"), true).unwrap();
        }
        let folder = folder_of(exe).to_string();
        sys.file(&format!("{folder}ShareX_NativeMessagingHost.exe"), "");
        for (browser, manifest) in [
            (Browser::Chrome, r#"{"name":"com.getsharex.sharex","path":"ShareX_NativeMessagingHost.exe","type":"stdio"}"#),
            (Browser::Firefox, "\u{feff}{\"name\":\"ShareX\",\"path\":\"ShareX_NativeMessagingHost.exe\",\"type\":\"stdio\"}"),
        ] {
            let path = format!("{folder}{}", browser.manifest_file_name());
            sys.file(&path, manifest);
            integration::set_registered(&mut sys.registry, &integration::browser_entry(browser, Path::new(&path)), true).unwrap();
        }
        sys
    }

    #[test]
    fn everything_the_csharp_app_registered_is_found_in_the_pages_order() {
        let sys = csharp_registered_everything(CSHARP);
        assert_eq!(detect(&sys, own()), ALL.to_vec());
    }

    #[test]
    fn nothing_registered_finds_nothing() {
        let mut sys = Memory::default();
        sys.csharp_app(CSHARP);
        assert!(detect(&sys, own()).is_empty());
    }

    #[test]
    fn this_apps_own_entries_and_another_copy_of_it_are_not_offered() {
        // Registered by this executable: the same `sharex.exe` name, ignoring case, as `ShareX.exe`.
        let mut sys = Memory::default();
        sys.file(OWN, "");
        sys.shortcut(STARTUP, &OWN.to_uppercase());
        let rust = AppLocation::new(own());
        integration::set_registered(&mut sys.registry, &integration::shell_menu_entry(ShellMenu::Upload, &rust, "Upload"), true).unwrap();
        assert!(detect(&sys, own()).is_empty());

        // Another copy of this app (no C# library beside it), with its own manifest naming its own host.
        let other = r"D:\Portable ShareX\sharex.exe";
        let mut sys = Memory::default();
        sys.file(other, "");
        sys.shortcut(SEND_TO, other);
        sys.file(r"D:\Portable ShareX\sharex-native-messaging-host.exe", "");
        sys.file(r"D:\Portable ShareX\host-manifest-chrome.json", r#"{"path":"sharex-native-messaging-host.exe"}"#);
        integration::set_registered(&mut sys.registry, &integration::browser_entry(Browser::Chrome, Path::new(r"D:\Portable ShareX\host-manifest-chrome.json")), true).unwrap();
        assert!(detect(&sys, own()).is_empty());
    }

    #[test]
    fn entries_for_a_csharp_app_that_is_gone_are_not_offered() {
        let mut sys = csharp_registered_everything(CSHARP);
        sys.files.clear();
        assert!(detect(&sys, own()).is_empty());
        // Its executable without the library is not taken for the C# app either.
        sys.file(CSHARP, "");
        assert!(detect(&sys, own()).is_empty());
    }

    #[test]
    fn a_startup_shortcut_task_manager_turned_off_is_not_offered() {
        let mut sys = csharp_registered_everything(CSHARP);
        sys.startup_disabled = true;
        assert!(!detect(&sys, own()).contains(&Registration::Startup));
        assert_eq!(detect(&sys, own()).len(), ALL.len() - 1);
    }

    #[test]
    fn upload_is_offered_only_when_both_its_file_and_folder_entries_start_the_csharp_app() {
        let mut sys = csharp_registered_everything(CSHARP);
        sys.registry.set_string(r"Software\Classes\Directory\shell\ShareX\command", None, &format!("\"{OWN}\" \"%1\"")).unwrap();
        let found = detect(&sys, own());
        assert!(!found.contains(&Registration::ShellMenu(ShellMenu::Upload)));
        assert!(found.contains(&Registration::ShellMenu(ShellMenu::ImageEditor)));
    }

    #[test]
    fn the_browser_host_follows_the_manifest_to_its_program() {
        // An absolute host path in a manifest kept elsewhere.
        let mut sys = Memory::default();
        sys.csharp_app(CSHARP);
        sys.file(r"C:\Program Files\ShareX\ShareX_NativeMessagingHost.exe", "");
        sys.file(r"C:\Manifests\chrome.json", r#"{"path":"C:\\Program Files\\ShareX\\ShareX_NativeMessagingHost.exe"}"#);
        integration::set_registered(&mut sys.registry, &integration::browser_entry(Browser::Chrome, Path::new(r"C:\Manifests\chrome.json")), true).unwrap();
        assert_eq!(detect(&sys, own()), vec![Registration::Browser(Browser::Chrome)]);
        // A manifest that is not JSON, has no path, or names a host that is gone.
        for text in ["not json", r#"{"name":"ShareX"}"#, r#"{"path":"C:\\Gone\\host.exe"}"#] {
            sys.file(r"C:\Manifests\chrome.json", text);
            assert!(detect(&sys, own()).is_empty(), "{text}");
        }
    }

    #[test]
    fn the_csharp_app_is_a_sharex_exe_with_its_library_beside_it() {
        let mut sys = Memory::default();
        sys.csharp_app(CSHARP);
        assert!(is_csharp_sharex(&sys, CSHARP, own()));
        assert!(is_csharp_sharex(&sys, r"c:\program files\sharex\SHAREX.EXE", own()), "paths compare ignoring case");
        assert!(!is_csharp_sharex(&sys, CSHARP, Path::new(CSHARP)), "not this executable");
        sys.file(r"C:\Program Files\ShareX\Other.exe", "");
        assert!(!is_csharp_sharex(&sys, r"C:\Program Files\ShareX\Other.exe", own()));
        assert!(!is_csharp_sharex(&sys, "", own()));
    }

    #[test]
    fn the_program_is_the_commands_first_part() {
        assert_eq!(command_program(r#""C:\Program Files\ShareX\ShareX.exe" "%1""#), Some(r"C:\Program Files\ShareX\ShareX.exe"));
        assert_eq!(command_program(r#""C:\Program Files\ShareX\ShareX.exe" -ImageEditor "%1""#), Some(r"C:\Program Files\ShareX\ShareX.exe"));
        assert_eq!(command_program(r#"C:\ShareX\ShareX.exe "%1""#), Some(r"C:\ShareX\ShareX.exe"));
        assert_eq!(command_program(r#""C:\unclosed"#), None);
        assert_eq!(command_program(""), None);
        assert_eq!(command_program(r#""" x"#), None);
    }

    #[test]
    fn asked_once_and_never_in_the_sandbox() {
        let folder = std::env::temp_dir().join(format!("sharex csharp takeover {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(should_look(&folder, false), "a new personal folder looks");
        assert!(!should_look(&folder, true), "never in the sandbox");
        for answer in [Answer::Yes, Answer::No, Answer::NothingFound] {
            record(&folder, answer).unwrap();
            assert!(!should_look(&folder, false), "{answer:?}");
            let text = std::fs::read_to_string(folder.join(ANSWER_FILE)).unwrap();
            assert_eq!(serde_json::from_str::<serde_json::Value>(&text).unwrap()["Answer"], format!("{answer:?}"));
            std::fs::remove_file(folder.join(ANSWER_FILE)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&folder);
        // The C# app rewrites ApplicationConfig.json without the fields it doesn't know, so the answer is not in it.
        let config = serde_json::to_string(&sharex_core::settings::ApplicationConfig::default()).unwrap();
        assert!(!config.contains("Takeover"), "{config}");
    }

    #[test]
    fn the_question_lists_the_options_as_the_integration_page_names_them() {
        let found = [Registration::Startup, Registration::SendTo, Registration::Browser(Browser::Firefox)];
        let mb = question(&found);
        assert_eq!(mb.buttons, Buttons::YesNo);
        assert_eq!(mb.icon, Icon::Question);
        assert_eq!(mb.caption, "ShareX");
        for r in found {
            assert!(mb.text.contains(&format!("• {}\n", label(r))), "{r:?}: {}", mb.text);
        }
        assert!(mb.text.contains("Enable Firefox addon support"), "{}", mb.text);
        assert!(mb.text.contains("Show ShareX in \"Send to\" menu"), "{}", mb.text);
        assert!(!mb.text.contains("{0}"));
    }
}
