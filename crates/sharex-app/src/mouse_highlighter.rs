//! The Mouse highlighter while it runs (`MouseHighlighterManager`, `MouseHighlighterService`): the mouse hook, an
//! overlay per monitor and a 60 fps frame loop on the UI thread that reads the hook's input, ages the effects and
//! redraws the overlays. The effects and their drawing are `sharex_tools::mouse_highlighter`.

use gpui::{App, Global, Task};
use sharex_core::settings::{MouseHighlightMode, MouseHighlighterOptions};
use sharex_l10n::{tools as t, tr};
use sharex_tools::mouse_highlighter::{self as mh, ButtonEvent, Highlighter, MouseInput, Overlay, Rect};
use std::time::{Duration, Instant};

/// `new DispatcherTimer { Interval = 1000 / 60 }`.
const FRAME: Duration = Duration::from_micros(16_667);
/// How often the monitors are checked for a change (`Screens.Changed`), in frames.
const MONITOR_CHECK_FRAMES: u32 = 60;

/// The options of the tools crate from the settings.
pub fn to_options(o: &MouseHighlighterOptions) -> mh::Options {
    let c = |c: &sharex_core::drawing::DColor| [c.0.r, c.0.g, c.0.b, c.0.a];
    mh::Options {
        mode: match o.mode {
            MouseHighlightMode::Circle => mh::Mode::Circle,
            MouseHighlightMode::Ripple => mh::Mode::Ripple,
        },
        highlight_primary_clicks: o.highlight_primary_clicks,
        primary_color: c(&o.primary_color),
        show_primary_release_crosshairs: o.show_primary_release_crosshairs,
        highlight_secondary_clicks: o.highlight_secondary_clicks,
        secondary_color: c(&o.secondary_color),
        show_secondary_release_crosshairs: o.show_secondary_release_crosshairs,
        highlight_middle_clicks: o.highlight_middle_clicks,
        middle_color: c(&o.middle_color),
        show_middle_release_crosshairs: o.show_middle_release_crosshairs,
        always_color: c(&o.always_color),
        radius: o.radius,
        fade_delay: o.fade_delay,
        fade_duration: o.fade_duration,
        ripple_size: o.ripple_size,
        ripple_intensity: o.ripple_intensity,
        ripple_duration: o.ripple_duration,
        follow_cursor_while_held: o.follow_cursor_while_held,
    }
}

/// The running highlighter (`MouseHighlighterService`).
struct Service {
    highlighter: Highlighter,
    input: MouseInput,
    overlays: Vec<Overlay>,
    monitors: Vec<Rect>,
    start: Instant,
    frames: u32,
}

impl Service {
    fn start(options: &MouseHighlighterOptions) -> anyhow::Result<Service> {
        let input = MouseInput::start()?;
        let highlighter = Highlighter::new(to_options(options), input.position());
        let monitors = monitor_rects()?;
        let overlays = monitors.iter().map(|m| Overlay::new(*m)).collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Service { highlighter, input, overlays, monitors, start: Instant::now(), frames: 0 })
    }

    fn time(&self, at: Instant) -> f64 {
        at.saturating_duration_since(self.start).as_secs_f64() * 1000.0
    }

    /// `OnTick`: the input since the last frame, the effects aged, every overlay redrawn.
    fn frame(&mut self) -> anyhow::Result<()> {
        if let Some(failure) = self.input.failure() {
            anyhow::bail!("{failure}");
        }
        let now = self.time(Instant::now());
        let (overflow, events) = self.input.drain();
        if overflow {
            // `ConsumeOverflow`: start over from the buttons held now.
            self.highlighter.reset(self.input.position(), self.input.pressed(), now);
        } else {
            for e in events {
                let time = self.time(e.at);
                self.highlighter.input(ButtonEvent { button: e.button, pressed: e.pressed, position: e.position, time });
            }
        }
        self.highlighter.move_cursor(self.input.position());
        self.highlighter.tick(now);
        self.frames = self.frames.wrapping_add(1);
        if self.frames.is_multiple_of(MONITOR_CHECK_FRAMES) {
            // A failed check keeps the overlays as they are; the next one tries again.
            if let Ok(monitors) = monitor_rects()
                && monitors != self.monitors
            {
                // `OnScreensChanged`: an overlay per monitor again.
                self.overlays.clear();
                self.overlays = monitors.iter().map(|m| Overlay::new(*m)).collect::<anyhow::Result<Vec<_>>>()?;
                self.monitors = monitors;
            }
        }
        for overlay in &mut self.overlays {
            let frame = self.highlighter.effect_bounds(overlay.screen()).and_then(|b| self.highlighter.render(b, now).map(|p| (b, p)));
            overlay.show(frame.as_ref().map(|(b, p)| (*b, p)))?;
        }
        Ok(())
    }
}

/// The monitors in desktop pixels; an error when there are none to draw on.
fn monitor_rects() -> anyhow::Result<Vec<Rect>> {
    let rects: Vec<Rect> = sharex_capture::monitors()?.iter().map(|m| Rect::new(m.bounds.x, m.bounds.y, m.bounds.width as i32, m.bounds.height as i32)).collect();
    anyhow::ensure!(!rects.is_empty(), "no monitors were found");
    Ok(rects)
}

/// `MouseHighlighterManager`'s state: the highlighting the user turned on (`_manualOptions`) and the one a screen
/// recording holds while it records (`_recordingSession`), each with its options. The overlay runs while either is on,
/// with the recording's options first (`ApplyState`).
#[derive(Default)]
struct MouseHighlighterGlobal {
    service: Option<Service>,
    frames: Option<Task<()>>,
    manual: Option<MouseHighlighterOptions>,
    recording: Option<MouseHighlighterOptions>,
}

impl Global for MouseHighlighterGlobal {}

/// Whether the user turned it on (`IsManuallyActive`).
pub fn is_active(cx: &App) -> bool {
    cx.try_global::<MouseHighlighterGlobal>().is_some_and(|g| g.manual.is_some())
}

/// Whether a screen recording holds it (`IsRecordingActive`).
pub fn is_recording_active(cx: &App) -> bool {
    cx.try_global::<MouseHighlighterGlobal>().is_some_and(|g| g.recording.is_some())
}

/// `MouseHighlighterManager.Toggle`: turns the user's highlighting on with `options`, or off (`SetManualActive`).
/// While a recording holds the highlighter, this only decides whether it stays on after the recording. A failure to
/// start says why and leaves it off.
pub fn toggle(options: &MouseHighlighterOptions, cx: &mut App) {
    let global = cx.default_global::<MouseHighlighterGlobal>();
    let previous = global.manual.take();
    if previous.is_none() {
        global.manual = Some(options.clone());
    }
    if let Err(e) = apply_state(cx) {
        cx.default_global::<MouseHighlighterGlobal>().manual = previous;
        log::warn!("could not start mouse highlighting: {e:#}");
        start_failed(&e, cx);
    }
    // `StateChanged`: the settings window's button follows.
    cx.refresh_windows();
}

/// `BeginRecordingAsync`: a screen recording holds the highlighter with `options` until [`end_recording`]. A failure to
/// start says why; the recording goes on without it.
pub fn begin_recording(options: &MouseHighlighterOptions, cx: &mut App) {
    cx.default_global::<MouseHighlighterGlobal>().recording = Some(options.clone());
    if let Err(e) = apply_state(cx) {
        cx.default_global::<MouseHighlighterGlobal>().recording = None;
        log::warn!("could not start mouse highlighting for the recording: {e:#}");
        start_failed(&e, cx);
    }
    // `StateChanged`: the settings window's button says what it does while the recording holds it.
    cx.refresh_windows();
}

/// The recording's hold ends (its lease disposed): the highlighter goes on only if the user turned it on.
pub fn end_recording(cx: &mut App) {
    let global = cx.default_global::<MouseHighlighterGlobal>();
    if global.recording.take().is_some() {
        // Stopping can't fail; keeping on the user's highlighting only updates the running overlay's options.
        let _ = apply_state(cx);
        cx.refresh_windows();
    }
}

/// `ApplyState`: the overlay runs with the recording's options, else the user's, and stops without either.
fn apply_state(cx: &mut App) -> anyhow::Result<()> {
    let global = cx.default_global::<MouseHighlighterGlobal>();
    let Some(options) = global.recording.clone().or_else(|| global.manual.clone()) else {
        global.service = None;
        global.frames = None;
        return Ok(());
    };
    if let Some(service) = global.service.as_mut() {
        service.highlighter.update_options(to_options(&options));
        return Ok(());
    }
    let service = Service::start(&options)?;
    let frames = cx.spawn(async move |cx| loop {
        cx.background_executor().timer(FRAME).await;
        let alive = cx.update(|cx| {
            let result = match cx.default_global::<MouseHighlighterGlobal>().service.as_mut() {
                Some(service) => service.frame(),
                None => return false,
            };
            if let Err(e) = result {
                // `StopOnError`: both the user's highlighting and the recording's hold end.
                log::warn!("mouse highlighting failed: {e:#}");
                stop(cx);
                cx.refresh_windows();
                start_failed(&e, cx);
                return false;
            }
            true
        });
        if !alive {
            break;
        }
    });
    let global = cx.default_global::<MouseHighlighterGlobal>();
    global.service = Some(service);
    global.frames = Some(frames);
    Ok(())
}

/// `RefreshOptions`: the settings window changed the user's options. They apply to the running overlay unless a
/// recording holds it with its own.
pub fn refresh_options(options: &MouseHighlighterOptions, cx: &mut App) {
    let global = cx.default_global::<MouseHighlighterGlobal>();
    if global.manual.is_some() {
        global.manual = Some(options.clone());
    }
    if global.recording.is_some() {
        return;
    }
    if let Some(service) = global.service.as_mut() {
        service.highlighter.update_options(to_options(options));
        // `DiscardPendingEvents`: presses from before the change don't come back with the new options.
        let _ = service.input.drain();
    }
}

/// Stops it all, the user's highlighting and a recording's hold: the hook is removed and the overlays closed
/// (`Shutdown`).
pub fn stop(cx: &mut App) {
    let global = cx.default_global::<MouseHighlighterGlobal>();
    global.manual = None;
    global.recording = None;
    global.service = None;
    global.frames = None;
}

/// `ActivateOnStartup`: on at startup with Auto activate.
pub fn activate_on_startup(options: &MouseHighlighterOptions, cx: &mut App) {
    if options.auto_activate {
        toggle(options, cx);
    }
}

fn start_failed(e: &anyhow::Error, cx: &mut App) {
    let text = format!("{} {}", tr(t::MouseHighlighter_StartFailed), sharex_core::text::sentence(&e.to_string()));
    sharex_ui::message_box::show_error(text, "ShareX".into(), |_| {}, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_map_to_the_effects_options() {
        let s = MouseHighlighterOptions { mode: MouseHighlightMode::Circle, radius: 33, ..Default::default() };
        let o = to_options(&s);
        assert_eq!(o.mode, mh::Mode::Circle);
        assert_eq!(o.radius, 33);
        assert_eq!(o.primary_color, [0x36, 0xA9, 0xE1, 0xA6]);
        assert_eq!(o.always_color[3], 0);
        assert_eq!(to_options(&MouseHighlighterOptions::default()), mh::Options::default());
    }
}
