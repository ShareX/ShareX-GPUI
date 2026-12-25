//! Knowing the system (R003 §3.2).
//!
//! [`SessionProfile::detect`] probes the system once. [`plan`] is a pure function from that profile to the ordered
//! list of backends to try for every platform feature (R002 P3's capability ladder). Platform crates follow the
//! plan and still verify that their first choice works before committing to it (R002 P4).
//!
//! Rules this crate follows:
//! - Capability first, identity second: the plan uses Wayland globals when they are known. The compositor's name only
//!   decides compositor-private rungs (KWin) and known gaps (GNOME has no layer-shell).
//! - Unknown systems still work: they get the standard protocols first, then the portal.
//! - No I/O in [`plan`] and no async runtime anywhere. [`Environment::from_process`] is the only code that reads the
//!   process environment and the file system, so every other function is tested with fixtures.

mod environment;
mod plan;
mod profile;

pub use environment::{own_appimage, Environment};
pub use plan::{
    assess_capture_methods, plan, Backend, BackendPlan, CaptureMethodCheck, CaptureMethodSignals, Feature, KwinSignal,
    MethodAvailability, Overrides, PortalIfaceSignal, PortalServiceSignal, WaylandGlobalsSignal, X11DisplaySignal,
};
pub use profile::{Compositor, Distro, Os, Sandbox, SessionProfile, SessionType};
