//! Wayland backends, one module per protocol or interface. [`ext_copy`] (ext-image-copy-capture, else
//! wlr-screencopy) and [`wlr_screencopy`] grab the outputs directly where the compositor offers it, and
//! [`kwin`] and [`portal`] grab the whole desktop on KDE; everything else still reaches Wayland through xcap.

pub(crate) mod ext_copy;
pub(crate) mod hyprland_ipc;
pub(crate) mod kde_windows;
pub(crate) mod kwin;
pub(crate) mod kwin_entry;
pub(crate) mod portal;
pub(crate) mod sway_ipc;
pub(crate) mod wlr_screencopy;
pub(crate) mod xdg_output;
