use crate::{Compositor, Os, SessionProfile, SessionType};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A platform feature with more than one way to do it (R002 P3's capability ladder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Feature {
    Capture,
    Record,
    Overlay,
    Hotkey,
    WindowList,
    Clipboard,
    Notifications,
    Tray,
}

impl Feature {
    pub const ALL: [Feature; 8] = [
        Feature::Capture,
        Feature::Record,
        Feature::Overlay,
        Feature::Hotkey,
        Feature::WindowList,
        Feature::Clipboard,
        Feature::Notifications,
        Feature::Tray,
    ];

    /// The suffix of the override variable: `SHAREX_BACKEND_<SUFFIX>`.
    pub fn env_suffix(self) -> &'static str {
        match self {
            Feature::Capture => "CAPTURE",
            Feature::Record => "RECORD",
            Feature::Overlay => "OVERLAY",
            Feature::Hotkey => "HOTKEY",
            Feature::WindowList => "WINDOW_LIST",
            Feature::Clipboard => "CLIPBOARD",
            Feature::Notifications => "NOTIFICATIONS",
            Feature::Tray => "TRAY",
        }
    }
}

/// One way to provide a feature. The platform crate that owns the feature implements the ones that apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Backend {
    /// The one backend of Windows and macOS: the OS API (Windows Graphics Capture, ScreenCaptureKit, Win32, AppKit).
    Native,

    // Capture
    ExtImageCopyCapture,
    WlrScreencopy,
    KwinScreenShot2,
    PortalScreenCast,
    PortalScreenshot,
    XShm,
    XGetImage,

    // Recording
    FfmpegCli,

    // Overlay surface
    LayerShell,
    XdgFullscreen,
    XdgFullscreenFocusedOutput,
    OverrideRedirect,
    NetWmFullscreen,

    // Hotkeys
    PortalGlobalShortcuts,
    /// A compositor keybinding that runs the trigger client (R003 §5.3).
    TriggerClient,
    XGrabKey,
    /// Tray menu and command line only.
    TrayAndCli,

    // Window list
    ExtForeignToplevelList,
    WlrForeignToplevelManagement,
    PortalWindowPicker,
    X11Ewmh,
    /// No window capture: region capture only.
    RegionOnly,

    // Clipboard, notifications, tray
    WlDataDevice,
    X11Selections,
    PortalClipboard,
    PortalNotification,
    FreedesktopNotifications,
    StatusNotifierItem,
    InAppFallback,
}

impl Backend {
    /// The name used in settings and in `SHAREX_BACKEND_<FEATURE>`, matched ignoring case, `-` and `_`.
    pub fn name(self) -> &'static str {
        match self {
            Backend::Native => "native",
            Backend::ExtImageCopyCapture => "ext-image-copy-capture",
            Backend::WlrScreencopy => "wlr-screencopy",
            Backend::KwinScreenShot2 => "kwin-screenshot2",
            Backend::PortalScreenCast => "portal-screencast",
            Backend::PortalScreenshot => "portal",
            Backend::XShm => "xshm",
            Backend::XGetImage => "xgetimage",
            Backend::FfmpegCli => "ffmpeg",
            Backend::LayerShell => "layer-shell",
            Backend::XdgFullscreen => "xdg-fullscreen",
            Backend::XdgFullscreenFocusedOutput => "xdg-fullscreen-focused",
            Backend::OverrideRedirect => "override-redirect",
            Backend::NetWmFullscreen => "net-wm-fullscreen",
            Backend::PortalGlobalShortcuts => "global-shortcuts",
            Backend::TriggerClient => "trigger-client",
            Backend::XGrabKey => "xgrabkey",
            Backend::TrayAndCli => "tray-and-cli",
            Backend::ExtForeignToplevelList => "ext-foreign-toplevel-list",
            Backend::WlrForeignToplevelManagement => "wlr-foreign-toplevel",
            Backend::PortalWindowPicker => "portal-window-picker",
            Backend::X11Ewmh => "ewmh",
            Backend::RegionOnly => "region-only",
            Backend::WlDataDevice => "wl-data-device",
            Backend::X11Selections => "x11-selections",
            Backend::PortalClipboard => "portal-clipboard",
            Backend::PortalNotification => "portal-notification",
            Backend::FreedesktopNotifications => "notifications",
            Backend::StatusNotifierItem => "status-notifier-item",
            Backend::InAppFallback => "in-app",
        }
    }

    /// The Wayland global this backend needs, if any. A backend whose global the compositor does not offer is left
    /// out of the plan when globals are known.
    fn wayland_global(self) -> Option<&'static str> {
        match self {
            Backend::ExtImageCopyCapture => Some("ext_image_copy_capture_manager_v1"),
            Backend::WlrScreencopy => Some("zwlr_screencopy_manager_v1"),
            Backend::LayerShell => Some("zwlr_layer_shell_v1"),
            Backend::ExtForeignToplevelList => Some("ext_foreign_toplevel_list_v1"),
            Backend::WlrForeignToplevelManagement => Some("zwlr_foreign_toplevel_manager_v1"),
            _ => None,
        }
    }

    fn matches(self, name: &str) -> bool {
        fn norm(s: &str) -> String {
            s.chars().filter(|c| !matches!(c, '-' | '_' | ' ')).flat_map(char::to_lowercase).collect()
        }
        norm(self.name()) == norm(name)
    }
}

/// What the user or the settings asked for, on top of the session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    /// Forced backends, by feature (`SHAREX_BACKEND_CAPTURE=portal` or the settings override). A forced backend must
    /// be one the feature has on this session; it replaces the plan for that feature. CI uses it to test every
    /// fallback (R002 P4).
    pub forced: BTreeMap<Feature, String>,
    /// Opt in to the warm xdg-desktop-portal ScreenCast session (R002 P3, "warm, opt-in"). Off by default: it needs a
    /// consent prompt and keeps a PipeWire stream open.
    pub warm_screencast: bool,
}

impl Overrides {
    pub fn from_process() -> Self {
        let mut forced = BTreeMap::new();
        for feature in Feature::ALL {
            match std::env::var(format!("SHAREX_BACKEND_{}", feature.env_suffix())) {
                Ok(value) if !value.trim().is_empty() => {
                    forced.insert(feature, value);
                }
                _ => {}
            }
        }
        Overrides { forced, warm_screencast: false }
    }
}

/// For each feature, the backends to try in order. The first that works wins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendPlan {
    pub rungs: BTreeMap<Feature, Vec<Backend>>,
    /// Why a rung was left out or an override was ignored, for `--diagnose`.
    pub notes: Vec<String>,
}

impl BackendPlan {
    pub fn get(&self, feature: Feature) -> &[Backend] {
        self.rungs.get(&feature).map(Vec::as_slice).unwrap_or(&[])
    }
}

/// The ladder for one feature on one session, before the profile removes rungs. Order is R002 P3's table.
fn ladder(profile: &SessionProfile, feature: Feature) -> Vec<Backend> {
    use Backend::*;
    match profile.os {
        Os::Windows | Os::MacOs => {
            return match feature {
                Feature::Record => vec![Native, FfmpegCli],
                _ => vec![Native],
            };
        }
        Os::Other => {
            return match feature {
                Feature::Record => vec![FfmpegCli],
                _ => vec![InAppFallback],
            };
        }
        Os::Linux => {}
    }
    match (profile.session_type, feature) {
        (SessionType::Wayland, Feature::Capture) => {
            vec![ExtImageCopyCapture, WlrScreencopy, KwinScreenShot2, PortalScreenCast, PortalScreenshot]
        }
        (SessionType::Wayland, Feature::Record) => {
            vec![PortalScreenCast, ExtImageCopyCapture, WlrScreencopy, FfmpegCli]
        }
        (SessionType::Wayland, Feature::Overlay) => vec![LayerShell, XdgFullscreen, XdgFullscreenFocusedOutput],
        (SessionType::Wayland, Feature::Hotkey) => vec![PortalGlobalShortcuts, TriggerClient, TrayAndCli],
        (SessionType::Wayland, Feature::WindowList) => {
            vec![ExtForeignToplevelList, WlrForeignToplevelManagement, PortalWindowPicker, RegionOnly]
        }
        (SessionType::Wayland, Feature::Clipboard) => vec![WlDataDevice, PortalClipboard, InAppFallback],
        (SessionType::X11, Feature::Capture) => vec![XShm, XGetImage],
        (SessionType::X11, Feature::Record) => vec![XShm, FfmpegCli],
        (SessionType::X11, Feature::Overlay) => vec![OverrideRedirect, NetWmFullscreen],
        (SessionType::X11, Feature::Hotkey) => vec![XGrabKey, TrayAndCli],
        (SessionType::X11, Feature::WindowList) => vec![X11Ewmh, RegionOnly],
        (SessionType::X11, Feature::Clipboard) => vec![X11Selections, InAppFallback],
        (_, Feature::Notifications) => vec![FreedesktopNotifications, PortalNotification, InAppFallback],
        (_, Feature::Tray) => vec![StatusNotifierItem, InAppFallback],
        // No display variables: nothing to draw on, so only the command line.
        (SessionType::Native | SessionType::Unknown, Feature::Hotkey) => vec![TrayAndCli],
        (SessionType::Native | SessionType::Unknown, Feature::Record) => vec![FfmpegCli],
        (SessionType::Native | SessionType::Unknown, _) => vec![InAppFallback],
    }
}

/// Chooses backends. Pure: no I/O, so every recorded desktop can be replayed in a test.
pub fn plan(profile: &SessionProfile, overrides: &Overrides) -> BackendPlan {
    let mut notes = Vec::new();
    let mut rungs = BTreeMap::new();
    for feature in Feature::ALL {
        // What this feature can use on this session at all. A forced backend is looked up here, before any rung is
        // removed, so an override can never name a backend the session cannot run.
        let full = ladder(profile, feature);
        let mut list = full.clone();

        // Compositor-private interface: KWin's ScreenShot2 exists on KDE only, and Flatpak and Snap hide private D-Bus
        // interfaces (R002 P3, Flatpak row). An AppImage is no sandbox: KWin decides whether to answer it.
        if feature == Feature::Capture && profile.session_type == SessionType::Wayland {
            if profile.compositor != Compositor::Kde {
                list.retain(|b| *b != Backend::KwinScreenShot2);
            } else if matches!(profile.sandbox, crate::Sandbox::Flatpak | crate::Sandbox::Snap) {
                list.retain(|b| *b != Backend::KwinScreenShot2);
                notes.push("KWin ScreenShot2 left out: a sandbox cannot reach private D-Bus interfaces".into());
            }
            if !overrides.warm_screencast {
                list.retain(|b| *b != Backend::PortalScreenCast);
            }
        }
        // Known gap (R002 P3): GNOME's compositor has no layer-shell. Only a guess while the globals are unknown: once
        // they are probed, the compositor's own list decides (a desktop named GNOME-something may not be Mutter).
        if feature == Feature::Overlay
            && profile.session_type == SessionType::Wayland
            && profile.compositor == Compositor::Gnome
            && profile.wayland_globals.is_none()
        {
            list.retain(|b| *b != Backend::LayerShell);
            notes.push("layer-shell left out: GNOME does not offer it (assumed until the Wayland globals are probed)".into());
        }
        // Capability first: drop rungs whose global the compositor did not offer.
        if profile.session_type == SessionType::Wayland {
            let before = list.clone();
            list.retain(|b| b.wayland_global().is_none_or(|g| profile.offers_global(g)));
            for dropped in before.iter().filter(|b| !list.contains(b)) {
                notes.push(format!("{} left out of {:?}: the compositor does not offer {}", dropped.name(), feature, dropped.wayland_global().unwrap_or("?")));
            }
        }

        if let Some(name) = overrides.forced.get(&feature) {
            match full.iter().copied().find(|b| b.matches(name)) {
                Some(forced) => {
                    notes.push(format!("{feature:?} forced to {} by override", forced.name()));
                    list = vec![forced];
                }
                None => notes.push(format!("override {name:?} for {feature:?} ignored: that backend is not available for it on this session")),
            }
        }
        rungs.insert(feature, list);
    }
    BackendPlan { rungs, notes }
}

/// Whether a capture method is offered on the current session.
///
/// `Available` reports that the underlying protocol or D-Bus interface is present, never that a capture
/// was executed or authorized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MethodAvailability {
    Available,
    NotAvailable,
    CouldNotCheck,
}

impl MethodAvailability {
    pub fn label(self) -> &'static str {
        match self {
            MethodAvailability::Available => "available",
            MethodAvailability::NotAvailable => "not available",
            MethodAvailability::CouldNotCheck => "could not check",
        }
    }
}

/// Diagnostic status for a single capture method.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureMethodCheck {
    pub backend: Backend,
    pub availability: MethodAvailability,
    pub reason: String,
}

/// Outcome of probing the Wayland compositor's registry globals (`interface -> highest version`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WaylandGlobalsSignal {
    #[default]
    NotProbed,
    Probed(BTreeMap<String, u32>),
    Failed(String),
}

/// Outcome of checking `org.freedesktop.portal.Desktop` on the session D-Bus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortalServiceSignal {
    #[default]
    NotChecked,
    Running,
    NotRunningActivatable,
    NotInstalled,
    Failed(String),
}

/// Outcome of reading a portal interface's read-only properties.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PortalIfaceSignal {
    #[default]
    NotChecked,
    Present(Option<u32>),
    Absent,
    Failed(String),
}

/// Outcome of introspecting `org.kde.KWin.ScreenShot2` on KDE Plasma.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KwinSignal {
    #[default]
    NotChecked,
    Sandboxed,
    Present(Option<u32>),
    Absent(String),
    Failed(String),
}

/// Outcome of checking the X11 server and MIT-SHM extension.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum X11DisplaySignal {
    #[default]
    NotChecked,
    Connected { mit_shm: bool },
    Failed(String),
}

/// Pure, I/O-free summary of live probe results fed into [`assess_capture_methods`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureMethodSignals {
    pub wayland_globals: WaylandGlobalsSignal,
    pub portal_service: PortalServiceSignal,
    pub portal_screenshot: PortalIfaceSignal,
    pub portal_screencast: PortalIfaceSignal,
    pub kwin_screenshot2: KwinSignal,
    pub x11_display: X11DisplaySignal,
}

/// Assesses each relevant capture method as available, not available, or could not check, with a short reason.
/// Pure function: never performs I/O and never claims that a capture succeeded or is authorized.
pub fn assess_capture_methods(profile: &SessionProfile, signals: &CaptureMethodSignals) -> Vec<CaptureMethodCheck> {
    match profile.os {
        Os::Windows | Os::MacOs => {
            return vec![CaptureMethodCheck {
                backend: Backend::Native,
                availability: MethodAvailability::Available,
                reason: "native OS capture API; capture not tested".into(),
            }];
        }
        Os::Other => {
            return vec![CaptureMethodCheck {
                backend: Backend::InAppFallback,
                availability: MethodAvailability::NotAvailable,
                reason: "unsupported operating system".into(),
            }];
        }
        Os::Linux => {}
    }

    match profile.session_type {
        SessionType::Wayland => {
            let mut checks = Vec::new();

            // 1. ext-image-copy-capture
            checks.push(match &signals.wayland_globals {
                WaylandGlobalsSignal::Probed(globals) => {
                    let mgr = globals.get("ext_image_copy_capture_manager_v1").copied();
                    let src = globals.get("ext_output_image_capture_source_manager_v1").copied();
                    match (mgr, src) {
                        (Some(v), Some(_)) => CaptureMethodCheck {
                            backend: Backend::ExtImageCopyCapture,
                            availability: MethodAvailability::Available,
                            reason: format!("offered by compositor (v{v}); capture not tested"),
                        },
                        (Some(_), None) => CaptureMethodCheck {
                            backend: Backend::ExtImageCopyCapture,
                            availability: MethodAvailability::NotAvailable,
                            reason: "compositor offers ext_image_copy_capture_manager_v1 without ext_output_image_capture_source_manager_v1".into(),
                        },
                        (None, _) => CaptureMethodCheck {
                            backend: Backend::ExtImageCopyCapture,
                            availability: MethodAvailability::NotAvailable,
                            reason: "compositor does not offer ext_image_copy_capture_manager_v1".into(),
                        },
                    }
                }
                WaylandGlobalsSignal::Failed(reason) => CaptureMethodCheck {
                    backend: Backend::ExtImageCopyCapture,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: format!("could not probe Wayland globals ({reason})"),
                },
                WaylandGlobalsSignal::NotProbed => CaptureMethodCheck {
                    backend: Backend::ExtImageCopyCapture,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: "Wayland globals were not probed".into(),
                },
            });

            // 2. wlr-screencopy
            checks.push(match &signals.wayland_globals {
                WaylandGlobalsSignal::Probed(globals) => match globals.get("zwlr_screencopy_manager_v1").copied() {
                    Some(v) if v >= 3 => CaptureMethodCheck {
                        backend: Backend::WlrScreencopy,
                        availability: MethodAvailability::Available,
                        reason: format!("offered by compositor (v{v}); capture not tested"),
                    },
                    Some(v) => CaptureMethodCheck {
                        backend: Backend::WlrScreencopy,
                        availability: MethodAvailability::Available,
                        reason: format!("offered by compositor (v{v}; fast path prefers v3+); capture not tested"),
                    },
                    None => CaptureMethodCheck {
                        backend: Backend::WlrScreencopy,
                        availability: MethodAvailability::NotAvailable,
                        reason: "compositor does not offer zwlr_screencopy_manager_v1".into(),
                    },
                },
                WaylandGlobalsSignal::Failed(reason) => CaptureMethodCheck {
                    backend: Backend::WlrScreencopy,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: format!("could not probe Wayland globals ({reason})"),
                },
                WaylandGlobalsSignal::NotProbed => CaptureMethodCheck {
                    backend: Backend::WlrScreencopy,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: "Wayland globals were not probed".into(),
                },
            });

            // 3. KWin ScreenShot2 (KDE Plasma only)
            if profile.compositor == Compositor::Kde {
                let kwin_check = if matches!(profile.sandbox, crate::Sandbox::Flatpak | crate::Sandbox::Snap)
                    || matches!(signals.kwin_screenshot2, KwinSignal::Sandboxed)
                {
                    CaptureMethodCheck {
                        backend: Backend::KwinScreenShot2,
                        availability: MethodAvailability::NotAvailable,
                        reason: "sandbox blocks private KWin D-Bus interface".into(),
                    }
                } else {
                    match &signals.kwin_screenshot2 {
                        KwinSignal::Present(Some(v)) => CaptureMethodCheck {
                            backend: Backend::KwinScreenShot2,
                            availability: MethodAvailability::Available,
                            reason: format!("org.kde.KWin.ScreenShot2 v{v} present on session bus; authorization not tested"),
                        },
                        KwinSignal::Present(None) => CaptureMethodCheck {
                            backend: Backend::KwinScreenShot2,
                            availability: MethodAvailability::Available,
                            reason: "org.kde.KWin.ScreenShot2 present on session bus; authorization not tested".into(),
                        },
                        KwinSignal::Absent(reason) => CaptureMethodCheck {
                            backend: Backend::KwinScreenShot2,
                            availability: MethodAvailability::NotAvailable,
                            reason: reason.clone(),
                        },
                        KwinSignal::Failed(reason) => CaptureMethodCheck {
                            backend: Backend::KwinScreenShot2,
                            availability: MethodAvailability::CouldNotCheck,
                            reason: reason.clone(),
                        },
                        KwinSignal::NotChecked | KwinSignal::Sandboxed => CaptureMethodCheck {
                            backend: Backend::KwinScreenShot2,
                            availability: MethodAvailability::CouldNotCheck,
                            reason: "org.kde.KWin.ScreenShot2 was not checked".into(),
                        },
                    }
                };
                checks.push(kwin_check);
            }

            // 4. Portal Screenshot
            checks.push(assess_portal_method(
                Backend::PortalScreenshot,
                &signals.portal_service,
                &signals.portal_screenshot,
                "org.freedesktop.portal.Screenshot",
                false,
            ));

            // 5. Portal ScreenCast
            checks.push(assess_portal_method(
                Backend::PortalScreenCast,
                &signals.portal_service,
                &signals.portal_screencast,
                "org.freedesktop.portal.ScreenCast",
                true,
            ));

            checks
        }
        SessionType::X11 => {
            let xshm = match &signals.x11_display {
                X11DisplaySignal::Connected { mit_shm: true } => CaptureMethodCheck {
                    backend: Backend::XShm,
                    availability: MethodAvailability::Available,
                    reason: "X11 display answered and offers MIT-SHM; capture not tested".into(),
                },
                X11DisplaySignal::Connected { mit_shm: false } => CaptureMethodCheck {
                    backend: Backend::XShm,
                    availability: MethodAvailability::NotAvailable,
                    reason: "X11 display answered without MIT-SHM extension".into(),
                },
                X11DisplaySignal::Failed(reason) => CaptureMethodCheck {
                    backend: Backend::XShm,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: format!("could not reach X11 display ({reason})"),
                },
                X11DisplaySignal::NotChecked => CaptureMethodCheck {
                    backend: Backend::XShm,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: "X11 display was not checked".into(),
                },
            };
            let xgetimage = match &signals.x11_display {
                X11DisplaySignal::Connected { .. } => CaptureMethodCheck {
                    backend: Backend::XGetImage,
                    availability: MethodAvailability::Available,
                    reason: "X11 display answered (core XGetImage); capture not tested".into(),
                },
                X11DisplaySignal::Failed(reason) => CaptureMethodCheck {
                    backend: Backend::XGetImage,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: format!("could not reach X11 display ({reason})"),
                },
                X11DisplaySignal::NotChecked => CaptureMethodCheck {
                    backend: Backend::XGetImage,
                    availability: MethodAvailability::CouldNotCheck,
                    reason: "X11 display was not checked".into(),
                },
            };
            vec![xshm, xgetimage]
        }
        SessionType::Native | SessionType::Unknown => {
            vec![CaptureMethodCheck {
                backend: Backend::InAppFallback,
                availability: MethodAvailability::NotAvailable,
                reason: "no Wayland or X11 display session detected".into(),
            }]
        }
    }
}

fn assess_portal_method(
    backend: Backend,
    service: &PortalServiceSignal,
    iface: &PortalIfaceSignal,
    iface_name: &str,
    check_persistence: bool,
) -> CaptureMethodCheck {
    match service {
        PortalServiceSignal::Running => match iface {
            PortalIfaceSignal::Present(version) => {
                let ver_text = version.map_or_else(String::new, |v| format!(" v{v}"));
                let persist_text = if check_persistence {
                    match version {
                        Some(v) if *v >= 4 => ", can remember permission",
                        Some(_) => ", cannot remember permission (needs v4+)",
                        None => "",
                    }
                } else {
                    ""
                };
                CaptureMethodCheck {
                    backend,
                    availability: MethodAvailability::Available,
                    reason: format!("{iface_name}{ver_text} present{persist_text}; permission not tested"),
                }
            }
            PortalIfaceSignal::Absent => CaptureMethodCheck {
                backend,
                availability: MethodAvailability::NotAvailable,
                reason: format!("desktop portal is running without {iface_name}"),
            },
            PortalIfaceSignal::Failed(reason) => CaptureMethodCheck {
                backend,
                availability: MethodAvailability::CouldNotCheck,
                reason: format!("could not query {iface_name} ({reason})"),
            },
            PortalIfaceSignal::NotChecked => CaptureMethodCheck {
                backend,
                availability: MethodAvailability::CouldNotCheck,
                reason: format!("{iface_name} was not queried"),
            },
        },
        PortalServiceSignal::NotRunningActivatable => CaptureMethodCheck {
            backend,
            availability: MethodAvailability::CouldNotCheck,
            reason: "desktop portal service is not running (activatable on D-Bus; not started)".into(),
        },
        PortalServiceSignal::NotInstalled => CaptureMethodCheck {
            backend,
            availability: MethodAvailability::NotAvailable,
            reason: "desktop portal service is not on the session bus".into(),
        },
        PortalServiceSignal::Failed(reason) => CaptureMethodCheck {
            backend,
            availability: MethodAvailability::CouldNotCheck,
            reason: format!("desktop portal check failed ({reason})"),
        },
        PortalServiceSignal::NotChecked => CaptureMethodCheck {
            backend,
            availability: MethodAvailability::CouldNotCheck,
            reason: "desktop portal was not checked".into(),
        },
    }
}
