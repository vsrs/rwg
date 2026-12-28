//! Instanced GL 3.3 rendering. The host owns the context and presentation.
//! Framebuffers use physical pixels. Canvas and damage use logical pixels.
mod atlas;
mod canvas;
mod gpu;
mod paths;
pub use atlas::{Bitmap, Fonts};
use glow::{self as gl, HasContext as _};
use gpu::{Pipeline, Target};
use rwg_geom::{Affine, Rect, Size};
use rwg_gfx::Corners;
use rwg_value::Color;

#[repr(C)]
#[derive(Default, Copy, Clone)]
struct Instance {
    rect: [f32; 4],
    // UVs, the last path vertex, or four corner radii. Gradients use
    // both UVs and radii, but already have an isolated draw and uniforms.
    data: [f32; 4],
    color: [u8; 4],
    kind: f32,
    width: f32,
}
const _: () = assert!(size_of::<Instance>() == 44);

#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub draws: usize,
    pub quads: usize,
    pub bytes: usize,
    pub uploads: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Region {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Region {
    fn empty(self) -> bool {
        self.w == 0 || self.h == 0
    }
    fn intersection(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            w: ((self.x + self.w).min(other.x + other.w) - x).max(0),
            h: ((self.y + self.h).min(other.y + other.h) - y).max(0),
        }
    }
    fn include(&mut self, other: Self) {
        if other.empty() {
            return;
        }
        if self.empty() {
            *self = other;
            return;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        self.w = (self.x + self.w).max(other.x + other.w) - x;
        self.h = (self.y + self.h).max(other.y + other.h) - y;
        self.x = x;
        self.y = y;
    }
    fn pixels(r: Rect, scale: f32, w: i32, h: i32) -> Self {
        if r.is_empty() {
            return Self::default();
        }
        let x = ((r.x * scale).floor() as i32).clamp(0, w);
        let y = ((r.y * scale).floor() as i32).clamp(0, h);
        let x2 = ((r.right() * scale).ceil() as i32).clamp(x, w);
        let y2 = ((r.bottom() * scale).ceil() as i32).clamp(y, h);
        Self {
            x,
            y,
            w: x2 - x,
            h: y2 - y,
        }
    }
    fn rect(self, scale: f32) -> Rect {
        Rect::new(
            self.x as f32 / scale,
            self.y as f32 / scale,
            self.w as f32 / scale,
            self.h as f32 / scale,
        )
    }
}

pub struct Renderer {
    lost: std::cell::Cell<bool>,
    gl: gl::Context,
    pipe: Pipeline,
    targets: Vec<Target>,
    stencil: Option<gl::Renderbuffer>,
    w: i32,
    h: i32,
    scale: f32,
    invalid: bool,
    clip: Region,
    transform: Affine,
    batch_clip: Region,
    batch_transform: Affine,
    instances: Vec<Instance>,
    stats: Stats,
    atlas: atlas::Atlas,
    fonts: Option<Box<dyn Fonts>>,
    fault: Option<String>,
    state: canvas::State,
    sample: Option<gl::Texture>,
}

impl Renderer {
    /// # Safety
    /// The caller must keep a dedicated, current GL 3.3+ context alive on this
    /// thread through Drop or until calling `abandon`. The loader must return valid GL procedure pointers.
    pub unsafe fn new(load: impl FnMut(&str) -> *const std::ffi::c_void) -> Result<Self, String> {
        // SAFETY: context requirements are part of the constructor contract.
        let gl = unsafe { gl::Context::from_loader_function(load) };
        let version = gl.version();
        if version.is_embedded || (version.major, version.minor) < (3, 3) {
            return Err("desktop OpenGL 3.3 required".into());
        }
        let pipe = Pipeline::new(&gl)?;
        Ok(Self {
            lost: Default::default(),
            gl,
            pipe,
            stencil: None,
            targets: vec![],
            w: 0,
            h: 0,
            scale: 1.,
            invalid: true,
            clip: Region::default(),
            transform: Affine::IDENTITY,
            batch_clip: Region::default(),
            batch_transform: Affine::IDENTITY,
            instances: vec![],
            stats: Stats::default(),
            atlas: Default::default(),
            fonts: None,
            fault: None,
            state: Default::default(),
            sample: None,
        })
    }
    /// True after GL reported a lost context. The host can recreate it and
    /// replay the current display list without running a new document frame.
    pub fn context_lost(&self) -> bool {
        self.lost.get()
    }
    /// Release CPU allocations without issuing GL calls. The host must
    /// destroy the old dedicated context to reclaim its GPU resources.
    pub fn abandon(mut self) -> Option<Box<dyn Fonts>> {
        self.lost.set(true);
        self.fonts.take()
    }
    /// Physical target dimensions and logical scale for device recovery.
    pub fn target_size(&self) -> (i32, i32, f32) {
        (self.w, self.h, self.scale)
    }
    pub fn driver(&self) -> String {
        // SAFETY: current context.
        unsafe { self.gl.get_parameter_string(gl::RENDERER) }
    }
    pub fn size(&self) -> Size {
        Size::new(self.w as f32 / self.scale, self.h as f32 / self.scale)
    }
    /// Physical atlas side and whether a shared stencil buffer is resident.
    pub fn storage(&self) -> (i32, bool) {
        (self.atlas.side, self.stencil.is_some())
    }
    /// Zero size suspends painting and releases full-window buffers.
    pub fn resize(&mut self, w: i32, h: i32, scale: f32) -> Result<(), String> {
        if w < 0 || h < 0 || !scale.is_finite() || scale <= 0. {
            return Err("invalid size or scale".into());
        }
        if (w, h, scale) == (self.w, self.h, self.scale) {
            return Ok(());
        }
        self.invalid = true;
        self.scale = scale;
        if (w, h) == (self.w, self.h) {
            return Ok(());
        }
        let g = &self.gl;
        // SAFETY: validate dimensions before allocating the backing store.
        unsafe {
            let limit = g
                .get_parameter_i32(gl::MAX_RENDERBUFFER_SIZE)
                .min(g.get_parameter_i32(gl::MAX_TEXTURE_SIZE));
            if w > limit || h > limit {
                return Err("surface too large".into());
            }
            for t in self.targets.drain(..) {
                t.delete(g)
            }
            self.w = 0;
            self.h = 0;
            if let Some(old) = self.stencil.take() {
                g.delete_renderbuffer(old);
            }
            if w > 0 && h > 0 {
                self.targets.push(Target::new(g, w, h, self.stencil)?);
            }
        }
        self.w = w;
        self.h = h;
        self.check()
    }
    /// Synchronize for serialized measurements. Presentation need not call this.
    pub fn finish(&self) -> Result<(), String> {
        // SAFETY: the renderer owns the current GL context.
        unsafe { self.gl.finish() }
        self.check()
    }
    fn check(&self) -> Result<(), String> {
        // SAFETY: current context.
        let err = unsafe { self.gl.get_error() };
        if err == gl::NO_ERROR {
            Ok(())
        } else {
            if err == gl::CONTEXT_LOST {
                self.lost.set(true);
            }
            Err(format!("GL error {err:#x}"))
        }
    }
    /// Repaint the physical pixels touched by damage. Always repaint after resize.
    pub fn paint(
        &mut self,
        damage: Option<Rect>,
        background: Color,
        draw: impl FnOnce(&mut Self, Rect),
    ) -> Result<Stats, String> {
        self.stats = Stats::default();
        if self.targets.is_empty() {
            return Ok(self.stats);
        }
        let full = Region {
            x: 0,
            y: 0,
            w: self.w,
            h: self.h,
        };
        self.clip = if self.invalid {
            full
        } else {
            damage.map_or(full, |r| Region::pixels(r, self.scale, self.w, self.h))
        };
        if self.clip.empty() {
            return Ok(self.stats);
        }
        self.invalid = true;
        self.transform = Affine::IDENTITY;
        self.state.begin();
        let g = &self.gl;
        // SAFETY: target, viewport and pipeline belong to this context.
        unsafe {
            g.bind_framebuffer(gl::FRAMEBUFFER, Some(self.targets[0].fbo));
            g.viewport(0, 0, self.w, self.h);
            g.use_program(Some(self.pipe.program));
            g.uniform_2_f32(Some(&self.pipe.viewport), self.size().w, self.size().h);
            self.pipe.stream.bind(g);
            g.enable(gl::BLEND);
            g.blend_func(gl::ONE, gl::ONE_MINUS_SRC_ALPHA);
            g.disable(gl::DITHER);
            g.disable(gl::STENCIL_TEST);
            g.enable(gl::SCISSOR_TEST);
            self.scissor(self.clip);
            let a = background.a as f32 / 255.;
            let c = |v: u8| v as f32 / 255. * a;
            g.clear_color(c(background.r), c(background.g), c(background.b), a);
            g.stencil_mask(255);
            g.clear(
                gl::COLOR_BUFFER_BIT
                    | if self.stencil.is_some() {
                        gl::STENCIL_BUFFER_BIT
                    } else {
                        0
                    },
            );
        }
        draw(self, self.clip.rect(self.scale));
        self.flush();
        if !self.state.balanced() {
            return Err("unbalanced canvas stack".into());
        }
        if let Some(err) = self.fault.take() {
            return Err(err);
        }
        self.check()?;
        self.invalid = false;
        Ok(self.stats)
    }
    fn scissor(&self, r: Region) {
        // SAFETY: clipped to the framebuffer.
        unsafe { self.gl.scissor(r.x, self.h - r.y - r.h, r.w, r.h) }
    }
    pub fn rect(&mut self, r: Rect, k: Corners, color: Color, width: f32) {
        self.put(r, k, color, width, 0., [0.; 4]);
    }
    // Clip and transform scopes without any visible geometry must not
    // interrupt a batch. Snapshot their state at the first visible primitive.
    fn batch(&mut self, transform: Affine) {
        if self.batch_clip != self.clip || self.batch_transform != transform {
            self.flush();
            self.batch_clip = self.clip;
            self.batch_transform = transform;
        }
    }
    fn put(&mut self, mut r: Rect, k: Corners, c: Color, width: f32, kind: f32, data: [f32; 4]) {
        if c.a == 0 || r.is_empty() || self.clip.empty() {
            return;
        }
        let mut m = self.transform;
        let bounds = if m.is_translation() {
            r.x += m.tx;
            r.y += m.ty;
            m = Affine::IDENTITY;
            r
        } else {
            m.transform_rect_bounds(r)
        };
        if !bounds.intersects(self.clip.rect(self.scale)) {
            return;
        }
        // The stencil mask (kind 6) has color writes disabled. All other
        // quads include the actual rasterized glyphs and shadow extents.
        if self.state.depth != 0 && kind != 6. {
            let ink = bounds.inflate(rwg_geom::Edges::all(1. / self.scale));
            let pixels = Region::pixels(ink, self.scale, self.w, self.h);
            self.targets[self.state.depth]
                .dirty
                .include(self.clip.intersection(pixels));
        }
        self.batch(m);
        let data = if kind == 0. || kind >= 6. {
            let k = k.clamped_to(r);
            [k.tl, k.tr, k.br, k.bl]
        } else {
            data
        };
        self.instances.push(Instance {
            rect: [r.x, r.y, r.w, r.h],
            data,
            color: [c.r, c.g, c.b, c.a],
            width,
            kind,
        });
    }
    fn flush(&mut self) {
        if self.instances.is_empty() {
            return;
        }
        self.scissor(self.batch_clip);
        let count = self.upload_instances();
        self.draw_instances(self.batch_transform, count);
    }
    fn upload_instances(&mut self) -> usize {
        let g = &self.gl;
        let count = self.instances.len();
        let bytes = count * size_of::<Instance>();
        // SAFETY: repr(C), no padding (size asserted above), all fields initialized.
        unsafe {
            let data = std::slice::from_raw_parts(self.instances.as_ptr().cast(), bytes);
            g.buffer_data_u8_slice(gl::ARRAY_BUFFER, data, gl::STREAM_DRAW);
        }
        self.instances.clear();
        self.stats.bytes += bytes;
        count
    }
    fn draw_instances(&mut self, m: Affine, count: usize) {
        let g = &self.gl;
        // SAFETY: the active stream contains count uploaded instances.
        unsafe {
            g.bind_texture(gl::TEXTURE_2D, self.sample.or(self.atlas.texture));
            g.uniform_matrix_3_f32_slice(
                Some(&self.pipe.matrix),
                false,
                // GL consumes columns. rwg's x equation uses a*x + b*y.
                &[m.a, m.c, 0., m.b, m.d, 0., m.tx, m.ty, 1.],
            );
            g.draw_arrays_instanced(gl::TRIANGLE_STRIP, 0, 4, count as i32);
        }
        self.stats.draws += 1;
        self.stats.quads += count;
    }
    /// Blit the retained image to the default framebuffer before swapping.
    pub fn present(&self) -> Result<(), String> {
        if self.targets.is_empty() {
            return Ok(());
        }
        // SAFETY: caller provides a matching default framebuffer.
        unsafe {
            let g = &self.gl;
            g.disable(gl::SCISSOR_TEST);
            g.bind_framebuffer(gl::READ_FRAMEBUFFER, Some(self.targets[0].fbo));
            g.bind_framebuffer(gl::DRAW_FRAMEBUFFER, None);
            g.blit_framebuffer(
                0,
                0,
                self.w,
                self.h,
                0,
                0,
                self.w,
                self.h,
                gl::COLOR_BUFFER_BIT,
                gl::NEAREST,
            );
        }
        self.check()
    }
    pub fn pixels(&self) -> Result<Vec<u8>, String> {
        if self.targets.is_empty() {
            return Ok(vec![]);
        }
        let stride = self.w as usize * 4;
        let mut pixels = vec![0; stride * self.h as usize];
        // SAFETY: RGBA rows have four-byte alignment and fit the output.
        unsafe {
            self.gl
                .bind_framebuffer(gl::READ_FRAMEBUFFER, Some(self.targets[0].fbo));
            self.gl.read_pixels(
                0,
                0,
                self.w,
                self.h,
                gl::RGBA,
                gl::UNSIGNED_BYTE,
                gl::PixelPackData::Slice(Some(&mut pixels)),
            );
        }
        self.check()?;
        for i in 0..self.h as usize / 2 {
            let (top, bottom) = pixels.split_at_mut((self.h as usize - i - 1) * stride);
            top[i * stride..][..stride].swap_with_slice(&mut bottom[..stride]);
        }
        Ok(pixels)
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if self.lost.get() {
            return;
        }
        self.atlas.release(&self.gl);
        self.state.release(&self.gl);
        for t in self.targets.drain(..) {
            t.delete(&self.gl)
        }
        self.pipe.delete(&self.gl);
        // SAFETY: the owner drops the renderer before releasing the context.
        if let Some(s) = self.stencil {
            unsafe { self.gl.delete_renderbuffer(s) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn damage_rounds_out() {
        assert_eq!(
            Region::pixels(Rect::new(-1., 1.1, 4., 1.), 1.5, 4, 8),
            Region {
                x: 0,
                y: 1,
                w: 4,
                h: 3
            }
        );
    }
}
