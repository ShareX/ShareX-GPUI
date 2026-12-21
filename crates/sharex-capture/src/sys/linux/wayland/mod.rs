//! Wayland backends, one module per protocol or interface. [`ext_copy`] (ext-image-copy-capture, else
//! wlr-screencopy) and [`wlr_screencopy`] grab the outputs directly where the compositor offers it; everything else
//! still reaches Wayland through xcap and the portal, the last rung of the ladder.

pub(crate) mod ext_copy;
pub(crate) mod hyprland_ipc;
pub(crate) mod kwin;
pub(crate) mod portal;
pub(crate) mod wlr_screencopy;
pub(crate) mod xdg_output;
