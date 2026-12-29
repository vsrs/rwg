use super::*;
use std::os::fd::FromRawFd;
wayland_client::delegate_noop!(State:ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(State:ignore wl_shm_pool::WlShmPool);

pub(super) struct Icon {
    pub surface: WlSurface,
    buffer: wl_buffer::WlBuffer,
    offset: (i32, i32),
}

impl Icon {
    pub fn new(s: &State, w: Window, request: &mut Request) -> Option<Self> {
        let views = s.host.views.borrow();
        let view = views.get(&w)?.borrow();
        let (factor, scale) = (view.factor, view.scale);
        drop(view);
        drop(views);
        let q = &s.host.qh;
        let (width, height, rgba, hot) =
            crate::drag_image::pixels(w, scale, request, |width, height, scale, list| {
                // A temporary drawable for the recorded span only. No swap or
                // buffer attach on this surface, and no change to the main frame.
                let scratch = s.host.compositor.create_surface(q, ());
                let pixels = (|| {
                    let mut target =
                        egl::Target::new(s.host.display.clone(), &scratch, width as _, height as _)
                            .ok()?;
                    target.resize(width as _, height as _, scale).ok()?;
                    target.drag_pixels(list).ok()
                })();
                scratch.destroy();
                pixels
            })?;
        // Limit even explicit bitmaps. wl_shm ARGB is native-endian and
        // premultiplied. Pad the buffer to an integer multiple of scale.
        let step = width.max(height).div_ceil(512);
        let align = |n: u32| n.div_ceil(step).next_multiple_of(factor as u32);
        let (bw, bh) = (align(width), align(height));
        let mut pixels = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..height.div_ceil(step) {
            for x in 0..width.div_ceil(step) {
                let from = ((y * width + x) * step * 4) as usize;
                let p = &rgba[from..from + 4];
                let a = u32::from(p[3]) * 3 / 4;
                let channel = |i: usize| u32::from(p[i]) * a / 255;
                let argb = (a << 24) | (channel(0) << 16) | (channel(1) << 8) | channel(2);
                let to = ((y * bw + x) * 4) as usize;
                pixels[to..to + 4].copy_from_slice(&argb.to_ne_bytes());
            }
        }
        // SAFETY: static C string. On success we own the returned descriptor.
        let fd = unsafe { libc::memfd_create(c"rwg drag".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        // SAFETY: fd was created above and has no other owner.
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(&pixels).ok()?;
        let pool = s.shm.create_pool(file.as_fd(), pixels.len() as i32, q, ());
        let buffer = pool.create_buffer(
            0,
            bw as _,
            bh as _,
            (bw * 4) as _,
            wl_shm::Format::Argb8888,
            q,
            (),
        );
        pool.destroy();
        let surface = s.host.compositor.create_surface(q, ());
        surface.set_buffer_scale(factor);
        let offset = |n: f32, limit: u32| -((n as u32 / step).min(limit - 1) as i32 / factor);
        Some(Self {
            surface,
            buffer,
            offset: (offset(hot.x, bw), offset(hot.y, bh)),
        })
    }
    pub fn show(&self) {
        let (x, y) = self.offset;
        if self.surface.version() >= 5 {
            self.surface.offset(x, y);
            self.surface.attach(Some(&self.buffer), 0, 0);
        } else {
            self.surface.attach(Some(&self.buffer), x, y);
        }
        self.surface.damage(0, 0, i32::MAX, i32::MAX);
        self.surface.commit();
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        self.surface.destroy();
        self.buffer.destroy();
    }
}
