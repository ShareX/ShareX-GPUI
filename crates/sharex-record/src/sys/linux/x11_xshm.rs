//! Native X11 screen recording backend (`x11rb` MIT-SHM with `XGetImage` fallback + XFixes cursor).

use crate::sys::linux::pixel::{
    FrameFormat, composite_xfixes_cursor_bgra, convert_and_crop_to_bgra, fill_opaque_black,
};
use crate::{PixelRect, RecordingTarget};
use anyhow::{Context, Result, bail};
use x11rb::connection::Connection;
use x11rb::protocol::shm::ConnectionExt as ShmExt;
use x11rb::protocol::xfixes::ConnectionExt as XFixesExt;
use x11rb::protocol::xproto::{ConnectionExt as XProtoExt, ImageFormat};
use x11rb::rust_connection::RustConnection;

struct ShmSegment {
    seg_id: u32,
    ptr: *mut u8,
    len: usize,
    width: u16,
    height: u16,
}

// Raw pointer is exclusively owned by X11XShmCapturer (single capture thread) and detached on drop.
unsafe impl Send for ShmSegment {}

impl ShmSegment {
    fn create(conn: &RustConnection, width: u16, height: u16) -> Result<Self> {
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .filter(|&n| n > 0)
            .context("X11 SHM segment size overflow")?;

        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            bail!("shmget failed: {}", std::io::Error::last_os_error());
        }
        let ptr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
        // Mark for immediate automatic kernel cleanup once all processes detach (even on crash).
        unsafe {
            libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
        }
        if ptr == (-1isize) as *mut libc::c_void {
            bail!("shmat failed: {}", std::io::Error::last_os_error());
        }

        let seg_id = conn.generate_id()?;
        if let Err(err) = conn
            .shm_attach(seg_id, shmid as u32, false)
            .map_err(anyhow::Error::from)
            .and_then(|c| c.check().map_err(anyhow::Error::from))
        {
            unsafe {
                libc::shmdt(ptr);
            }
            return Err(err).context("X11 MIT-SHM attach failed");
        }

        Ok(Self {
            seg_id,
            ptr: ptr.cast::<u8>(),
            len,
            width,
            height,
        })
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    fn detach(self, conn: &RustConnection) {
        let _ = conn.shm_detach(self.seg_id);
        let _ = conn.flush();
        unsafe {
            libc::shmdt(self.ptr.cast::<libc::c_void>());
        }
    }
}

/// Live X11 frame capturer using MIT-SHM (`XShmGetImage`) with automatic `XGetImage` fallback
/// and `XFixesGetCursorImage` cursor compositing.
pub struct X11XShmCapturer {
    conn: RustConnection,
    root: u32,
    root_w: u16,
    root_h: u16,
    target: RecordingTarget,
    include_cursor: bool,
    has_shm: bool,
    has_xfixes: bool,
    shm_seg: Option<ShmSegment>,
}

impl X11XShmCapturer {
    pub fn open(target: RecordingTarget, include_cursor: bool) -> Result<Self> {
        let (conn, screen_num) =
            x11rb::connect(None).context("connecting to X11 display")?;
        let screen = &conn.setup().roots[screen_num];
        let root = screen.root;
        let root_w = screen.width_in_pixels;
        let root_h = screen.height_in_pixels;

        if let RecordingTarget::Window(xid) = target {
            conn.get_geometry(xid as u32)?
                .reply()
                .with_context(|| format!("querying X11 window 0x{xid:x}"))?;
        }

        let has_shm = conn
            .shm_query_version()
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();

        let has_xfixes = if include_cursor {
            conn.xfixes_query_version(5, 0)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some()
        } else {
            false
        };

        Ok(Self {
            conn,
            root,
            root_w,
            root_h,
            target,
            include_cursor,
            has_shm,
            has_xfixes,
            shm_seg: None,
        })
    }

    /// Queries initial physical capture dimensions (resolves window size for `RecordingTarget::Window`).
    pub fn target_dimensions(&self) -> Result<(u32, u32)> {
        match self.target {
            RecordingTarget::Region(r) => Ok((r.width, r.height)),
            RecordingTarget::Window(xid) => {
                let geom = self
                    .conn
                    .get_geometry(xid as u32)?
                    .reply()
                    .with_context(|| format!("getting geometry of X11 window 0x{xid:x}"))?;
                Ok((geom.width as u32, geom.height as u32))
            }
        }
    }

    /// Captures the current region (or target XID window) into tightly-packed BGRA8888 (`dst_w * dst_h * 4`).
    pub fn capture_frame(
        &mut self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
    ) -> Result<()> {
        let (capture_x, capture_y) = match self.target {
            RecordingTarget::Region(_) => (region.x, region.y),
            RecordingTarget::Window(xid) => {
                // Fails for a window that is gone, so no other round trip is needed to check for one.
                let pos = self
                    .conn
                    .translate_coordinates(xid as u32, self.root, 0, 0)?
                    .reply()
                    .context("translating X11 window coordinates to root")?;
                (pos.dst_x as i32, pos.dst_y as i32)
            }
        };

        // Clamp request rect strictly to the X11 root window so XGetImage/XShmGetImage never raises BadMatch.
        let req_left = capture_x.max(0).min(self.root_w as i32);
        let req_top = capture_y.max(0).min(self.root_h as i32);
        let req_right = capture_x
            .saturating_add(dst_w as i32)
            .clamp(req_left, self.root_w as i32);
        let req_bottom = capture_y
            .saturating_add(dst_h as i32)
            .clamp(req_top, self.root_h as i32);

        let req_w = (req_right - req_left) as u16;
        let req_h = (req_bottom - req_top) as u16;

        if req_w == 0 || req_h == 0 {
            fill_opaque_black(dst_bgra);
            return Ok(());
        }

        let crop_x = capture_x - req_left;
        let crop_y = capture_y - req_top;

        let mut captured_via_shm = false;
        if self.has_shm {
            let need_realloc = self
                .shm_seg
                .as_ref()
                .is_none_or(|s| s.width != req_w || s.height != req_h);
            if need_realloc {
                if let Some(old) = self.shm_seg.take() {
                    old.detach(&self.conn);
                }
                match ShmSegment::create(&self.conn, req_w, req_h) {
                    Ok(seg) => self.shm_seg = Some(seg),
                    Err(err) => {
                        log::debug!("X11 MIT-SHM allocation failed ({err:#}); falling back to XGetImage");
                        self.has_shm = false;
                    }
                }
            }

            if let Some(seg) = &self.shm_seg {
                match self
                    .conn
                    .shm_get_image(
                        self.root,
                        req_left as i16,
                        req_top as i16,
                        req_w,
                        req_h,
                        !0u32,
                        ImageFormat::Z_PIXMAP.into(),
                        seg.seg_id,
                        0,
                    )
                    .map_err(anyhow::Error::from)
                    .and_then(|c| c.reply().map_err(anyhow::Error::from))
                {
                    Ok(reply) => {
                        let fmt = x11_depth_to_format(reply.depth, seg.as_slice().len(), req_w, req_h);
                        let stride = (req_w as usize) * fmt.bytes_per_pixel();
                        convert_and_crop_to_bgra(
                            seg.as_slice(),
                            req_w as u32,
                            req_h as u32,
                            stride,
                            fmt,
                            false,
                            crop_x,
                            crop_y,
                            dst_w,
                            dst_h,
                            dst_bgra,
                        );
                        captured_via_shm = true;
                    }
                    Err(err) => {
                        log::debug!("XShmGetImage failed ({err:#}); falling back to XGetImage");
                        self.has_shm = false;
                        if let Some(seg) = self.shm_seg.take() {
                            seg.detach(&self.conn);
                        }
                    }
                }
            }
        }

        if !captured_via_shm {
            let reply = self
                .conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    self.root,
                    req_left as i16,
                    req_top as i16,
                    req_w,
                    req_h,
                    !0u32,
                )?
                .reply()
                .context("X11 XGetImage failed")?;
            let fmt = x11_depth_to_format(reply.depth, reply.data.len(), req_w, req_h);
            let stride = (req_w as usize) * fmt.bytes_per_pixel();
            convert_and_crop_to_bgra(
                &reply.data,
                req_w as u32,
                req_h as u32,
                stride,
                fmt,
                false,
                crop_x,
                crop_y,
                dst_w,
                dst_h,
                dst_bgra,
            );
        }

        if self.include_cursor
            && self.has_xfixes
            && let Ok(cookie) = self.conn.xfixes_get_cursor_image()
            && let Ok(cursor) = cookie.reply()
        {
            let rel_x = (cursor.x as i32) - (cursor.xhot as i32) - capture_x;
            let rel_y = (cursor.y as i32) - (cursor.yhot as i32) - capture_y;
            composite_xfixes_cursor_bgra(
                dst_bgra,
                dst_w,
                dst_h,
                &cursor.cursor_image,
                cursor.width as u32,
                cursor.height as u32,
                rel_x,
                rel_y,
            );
        }

        Ok(())
    }
}

impl Drop for X11XShmCapturer {
    fn drop(&mut self) {
        if let Some(seg) = self.shm_seg.take() {
            seg.detach(&self.conn);
        }
    }
}

fn x11_depth_to_format(depth: u8, data_len: usize, width: u16, height: u16) -> FrameFormat {
    let pixels = (width as usize).saturating_mul(height as usize);
    if pixels > 0 && data_len >= pixels * 4 {
        match depth {
            32 => FrameFormat::Bgra8,
            // `Option "DefaultDepth" "30"`, for monitors in 10 bit colour.
            30 => FrameFormat::Xrgb2101010,
            _ => FrameFormat::Bgrx8,
        }
    } else {
        FrameFormat::Bgr24
    }
}
