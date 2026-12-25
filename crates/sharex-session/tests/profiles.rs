//! Replays every recorded desktop in `tests/profiles/*.json` through `SessionProfile::from_environment` and `plan`
//! (R003 §3.2, "Testing"). To add a desktop, run `sharex --diagnose --export-profile` on it, then write what the
//! plan must be under `expect`.

use serde_json::{json, Value};
use sharex_session::{plan, Environment, Os, Overrides, SessionProfile};
use std::{collections::BTreeMap, fs, path::Path};

fn fixtures() -> Vec<(String, Environment, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/profiles");
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            let doc: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            let env: Environment = serde_json::from_value(doc["environment"].clone()).unwrap();
            out.push((path.file_stem().unwrap().to_string_lossy().into_owned(), env, doc["expect"].clone()));
        }
    }
    assert!(!out.is_empty(), "no profiles found");
    out
}

#[test]
fn every_recorded_desktop_gets_its_expected_profile_and_plan() {
    for (name, env, expect) in fixtures() {
        let profile = SessionProfile::from_environment(Os::Linux, &env);
        let got = serde_json::to_value(&profile).unwrap();
        for key in ["session_type", "compositor", "sandbox"] {
            if let Some(want) = expect.get(key) {
                assert_eq!(&got[key], want, "{name}: {key}");
            }
        }
        if let Some(distro) = expect.get("distro") {
            assert_eq!(&got["distro"]["id"], distro, "{name}: distro");
        }
        let planned = plan(&profile, &Overrides::default());
        let planned = serde_json::to_value(&planned.rungs).unwrap();
        for (feature, want) in expect.get("plan").and_then(Value::as_object).into_iter().flatten() {
            assert_eq!(&planned[feature], want, "{name}: plan for {feature}");
        }
    }
}

#[test]
fn a_forced_backend_replaces_the_plan_for_that_feature_only() {
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "hyprland-wayland").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let overrides = Overrides { forced: BTreeMap::from([(sharex_session::Feature::Capture, "Portal".to_string())]), ..Default::default() };
    let planned = plan(&profile, &overrides);
    assert_eq!(serde_json::to_value(planned.get(sharex_session::Feature::Capture)).unwrap(), json!(["PortalScreenshot"]));
    assert_eq!(planned.get(sharex_session::Feature::Overlay).first(), Some(&sharex_session::Backend::LayerShell));
}

#[test]
fn an_unknown_override_is_ignored_and_reported() {
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "xfce-x11").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let overrides = Overrides { forced: BTreeMap::from([(sharex_session::Feature::Capture, "nonsense".to_string())]), ..Default::default() };
    let planned = plan(&profile, &overrides);
    assert_eq!(planned.get(sharex_session::Feature::Capture).len(), 2);
    assert!(planned.notes.iter().any(|n| n.contains("nonsense")));
}

#[test]
fn windows_and_macos_have_one_native_backend_per_feature() {
    use sharex_session::{Backend, Feature};
    for os in [Os::Windows, Os::MacOs] {
        let profile = SessionProfile::from_environment(os, &Environment::default());
        let planned = plan(&profile, &Overrides::default());
        for (feature, rungs) in &planned.rungs {
            if *feature == Feature::Record {
                assert_eq!(rungs, &[Backend::Native, Backend::FfmpegCli]);
            } else {
                assert_eq!(rungs, &[Backend::Native]);
            }
        }
    }
}

#[test]
fn record_ladder_and_override_behaviour() {
    use sharex_session::{Backend, Feature};

    // Wayland without probed globals gets the full recording ladder.
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "hyprland-wayland").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let planned = plan(&profile, &Overrides::default());
    assert_eq!(
        planned.get(Feature::Record),
        &[Backend::PortalScreenCast, Backend::ExtImageCopyCapture, Backend::WlrScreencopy, Backend::FfmpegCli]
    );

    // Probed Wayland globals prune missing screencopy protocols while keeping portal & ffmpeg.
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "sway-wayland-probed-globals").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let planned = plan(&profile, &Overrides::default());
    assert_eq!(
        planned.get(Feature::Record),
        &[Backend::PortalScreenCast, Backend::WlrScreencopy, Backend::FfmpegCli]
    );

    // X11 gets XShm > FfmpegCli.
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "xfce-x11").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let planned = plan(&profile, &Overrides::default());
    assert_eq!(planned.get(Feature::Record), &[Backend::XShm, Backend::FfmpegCli]);

    // Unknown Linux session (no display vars) falls back to FfmpegCli.
    let profile = SessionProfile::from_environment(Os::Linux, &Environment::default());
    let planned = plan(&profile, &Overrides::default());
    assert_eq!(planned.get(Feature::Record), &[Backend::FfmpegCli]);

    // SHAREX_BACKEND_RECORD=ffmpeg forces FfmpegCli on Windows, macOS, and Linux.
    for (os, env) in [
        (Os::Windows, Environment::default()),
        (Os::MacOs, Environment::default()),
        (Os::Linux, Environment::default()),
    ] {
        let profile = SessionProfile::from_environment(os, &env);
        let forced = BTreeMap::from([(Feature::Record, "ffmpeg".to_string())]);
        let planned = plan(&profile, &Overrides { forced, ..Default::default() });
        assert_eq!(planned.get(Feature::Record), &[Backend::FfmpegCli]);
    }
    assert_eq!(Feature::Record.env_suffix(), "RECORD");
    assert_eq!(Backend::FfmpegCli.name(), "ffmpeg");
}

#[test]
fn an_override_must_belong_to_the_feature_and_the_session() {
    use sharex_session::Feature;
    // "portal" names the screenshot portal, so it must not leak into the clipboard feature.
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "hyprland-wayland").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let forced = BTreeMap::from([(Feature::Clipboard, "portal".to_string())]);
    let planned = plan(&profile, &Overrides { forced, ..Default::default() });
    assert_eq!(planned.get(Feature::Clipboard).first(), Some(&sharex_session::Backend::WlDataDevice));
    assert!(planned.notes.iter().any(|n| n.contains("ignored")));

    // An X11 backend cannot be forced on Windows, which would leave the feature with nothing to run.
    let profile = SessionProfile::from_environment(Os::Windows, &Environment::default());
    let forced = BTreeMap::from([(Feature::Capture, "xshm".to_string())]);
    let planned = plan(&profile, &Overrides { forced, ..Default::default() });
    assert_eq!(planned.get(Feature::Capture), &[sharex_session::Backend::Native]);
}

#[test]
fn the_warm_screencast_session_is_opt_in() {
    use sharex_session::{Backend, Feature};
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "hyprland-wayland").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    assert!(!plan(&profile, &Overrides::default()).get(Feature::Capture).contains(&Backend::PortalScreenCast));
    let opted_in = plan(&profile, &Overrides { warm_screencast: true, ..Default::default() });
    assert!(opted_in.get(Feature::Capture).contains(&Backend::PortalScreenCast));
}

#[test]
fn probed_globals_beat_the_compositor_name() {
    // A desktop named GNOME-something that does offer layer-shell keeps the layer-shell rung.
    use sharex_session::{Backend, Feature};
    let env = Environment {
        variables: BTreeMap::from([
            ("XDG_SESSION_TYPE".to_string(), "wayland".to_string()),
            ("XDG_CURRENT_DESKTOP".to_string(), "Budgie:GNOME".to_string()),
        ]),
        wayland_globals: Some(vec!["zwlr_layer_shell_v1".to_string()]),
        ..Default::default()
    };
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    assert_eq!(plan(&profile, &Overrides::default()).get(Feature::Overlay).first(), Some(&Backend::LayerShell));
}

#[test]
fn capture_method_assessment_handles_missing_timed_out_and_old_portals() {
    use sharex_session::{
        assess_capture_methods, Backend, CaptureMethodSignals, KwinSignal, MethodAvailability, PortalIfaceSignal,
        PortalServiceSignal, WaylandGlobalsSignal, X11DisplaySignal,
    };

    // Hyprland with ext-image-copy-capture + wlr-screencopy and an old portal (ScreenCast v3).
    let (_, env, _) = fixtures().into_iter().find(|(n, ..)| n == "hyprland-wayland").unwrap();
    let profile = SessionProfile::from_environment(Os::Linux, &env);
    let signals = CaptureMethodSignals {
        wayland_globals: WaylandGlobalsSignal::Probed(BTreeMap::from([
            ("ext_image_copy_capture_manager_v1".into(), 1),
            ("ext_output_image_capture_source_manager_v1".into(), 1),
            ("zwlr_screencopy_manager_v1".into(), 3),
        ])),
        portal_service: PortalServiceSignal::Running,
        portal_screenshot: PortalIfaceSignal::Present(Some(2)),
        portal_screencast: PortalIfaceSignal::Present(Some(3)),
        ..Default::default()
    };
    let checks = assess_capture_methods(&profile, &signals);
    assert_eq!(checks.len(), 4);
    assert!(checks.iter().all(|c| c.availability == MethodAvailability::Available));
    let sc = checks.iter().find(|c| c.backend == Backend::PortalScreenCast).unwrap();
    assert!(sc.reason.contains("cannot remember permission"), "{}", sc.reason);
    assert!(sc.reason.contains("permission not tested"), "{}", sc.reason);

    // Missing portal on GNOME Wayland (no screencopy protocols).
    let (_, gnome_env, _) = fixtures().into_iter().find(|(n, ..)| n == "gnome-wayland").unwrap();
    let gnome = SessionProfile::from_environment(Os::Linux, &gnome_env);
    let missing_portal = CaptureMethodSignals {
        wayland_globals: WaylandGlobalsSignal::Probed(BTreeMap::new()),
        portal_service: PortalServiceSignal::NotInstalled,
        ..Default::default()
    };
    let checks = assess_capture_methods(&gnome, &missing_portal);
    assert!(checks.iter().all(|c| c.availability == MethodAvailability::NotAvailable));

    // Timed-out Wayland and portal probes never panic and report CouldNotCheck.
    let timed_out = CaptureMethodSignals {
        wayland_globals: WaylandGlobalsSignal::Failed("timed out after 2s".into()),
        portal_service: PortalServiceSignal::Failed("timed out after 2s".into()),
        ..Default::default()
    };
    let checks = assess_capture_methods(&gnome, &timed_out);
    assert!(checks.iter().all(|c| c.availability == MethodAvailability::CouldNotCheck));
    assert!(checks.iter().all(|c| c.reason.contains("timed out")));

    // KDE native with KWin ScreenShot2 present: reports presence, never claims authorization succeeded.
    let (_, kde_env, _) = fixtures().into_iter().find(|(n, ..)| n == "kde-wayland").unwrap();
    let kde = SessionProfile::from_environment(Os::Linux, &kde_env);
    let kde_signals = CaptureMethodSignals {
        wayland_globals: WaylandGlobalsSignal::Probed(BTreeMap::new()),
        portal_service: PortalServiceSignal::Running,
        portal_screenshot: PortalIfaceSignal::Present(Some(2)),
        portal_screencast: PortalIfaceSignal::Present(Some(5)),
        kwin_screenshot2: KwinSignal::Present(Some(4)),
        ..Default::default()
    };
    let checks = assess_capture_methods(&kde, &kde_signals);
    let kwin = checks.iter().find(|c| c.backend == Backend::KwinScreenShot2).unwrap();
    assert_eq!(kwin.availability, MethodAvailability::Available);
    assert!(kwin.reason.contains("authorization not tested"), "{}", kwin.reason);
    let sc = checks.iter().find(|c| c.backend == Backend::PortalScreenCast).unwrap();
    assert!(sc.reason.contains("can remember permission"), "{}", sc.reason);

    // KDE Flatpak blocks KWin ScreenShot2 even if not probed.
    let (_, kde_fp_env, _) = fixtures().into_iter().find(|(n, ..)| n == "kde-wayland-flatpak").unwrap();
    let kde_fp = SessionProfile::from_environment(Os::Linux, &kde_fp_env);
    let checks = assess_capture_methods(&kde_fp, &CaptureMethodSignals::default());
    let kwin = checks.iter().find(|c| c.backend == Backend::KwinScreenShot2).unwrap();
    assert_eq!(kwin.availability, MethodAvailability::NotAvailable);
    assert!(kwin.reason.contains("sandbox"));

    // X11 with and without MIT-SHM.
    let (_, x11_env, _) = fixtures().into_iter().find(|(n, ..)| n == "xfce-x11").unwrap();
    let x11 = SessionProfile::from_environment(Os::Linux, &x11_env);
    let no_shm = CaptureMethodSignals {
        x11_display: X11DisplaySignal::Connected { mit_shm: false },
        ..Default::default()
    };
    let checks = assess_capture_methods(&x11, &no_shm);
    assert_eq!(checks[0].backend, Backend::XShm);
    assert_eq!(checks[0].availability, MethodAvailability::NotAvailable);
    assert_eq!(checks[1].backend, Backend::XGetImage);
    assert_eq!(checks[1].availability, MethodAvailability::Available);
}
