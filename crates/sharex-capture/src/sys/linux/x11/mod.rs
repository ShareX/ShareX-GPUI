//! X11 backends, one module per rung (not implemented yet: xcap covers X11 capture), Scrolling capture's input, the
//! pointer's position, and the cursor's image (XFixes).

pub(crate) mod cursor;
pub(crate) mod input;
pub(crate) mod pointer;

pub(crate) mod xgetimage;
pub(crate) mod xshm;
