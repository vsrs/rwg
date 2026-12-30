use super::*;
use rwg_geom::{Edges, Point};
use rwg_gfx::*;
use std::collections::VecDeque;
use std::rc::Rc;

struct Clip {
    prev: Region,
    mask: Option<(Rect, Corners)>,
}
#[derive(Default)]
pub(super) struct State {
    clips: Vec<Clip>,
    transforms: Vec<Affine>,
    layers: Vec<Option<u8>>,
    pub(super) depth: usize,
    level: i32,
    images: VecDeque<(ImageHandle, gl::Texture)>,
    image_bytes: usize,
    gradients: VecDeque<(Vec<GradientStop>, gl::Texture)>,
    pub(super) labels: VecDeque<(TextRun, f32, Rc<Vec<GlyphRun>>)>,
    paths: crate::paths::Meshes,
    path_mask: Option<(Target, gpu::Stream)>,
}

impl State {
    pub fn begin(&mut self) {
        self.clips.clear();
        self.transforms.clear();
        self.layers.clear();
        self.level = 0;
        self.depth = 0;
    }
    pub fn balanced(&self) -> bool {
        self.clips.is_empty() && self.transforms.is_empty() && self.layers.is_empty()
    }
    pub fn release(&mut self, g: &gl::Context) {
        if let Some((t, stream)) = self.path_mask.take() {
            stream.delete(g);
            t.delete(g);
        }
        // SAFETY: cached textures are private to this renderer.
        unsafe {
            for (_, t) in self.images.drain(..) {
                g.delete_texture(t)
            }
            for (_, t) in self.gradients.drain(..) {
                g.delete_texture(t)
            }
        }
    }
}

fn opacity(a: f32) -> Color {
    Color {
        r: 255,
        g: 255,
        b: 255,
        a: (a.clamp(0., 1.) * 255.).round() as u8,
    }
}
const WHITE: Color = Color::rgb(255, 255, 255);

impl Renderer {
    pub fn rect(&mut self, r: Rect, k: Corners, color: Color, width: f32) {
        let draw = |this: &mut Self| this.put(r, k, color, width, 0., [0.; 4]);
        if width > 0. {
            self.perimeter(r, k, width, None, draw);
        } else if color.a == 255 && self.state.level == 0 && self.state.depth == 0 {
            self.perimeter(r, k, 0., Some(color), draw);
        } else {
            draw(self)
        }
    }

    // Large rounded fills, strokes and outset shadows have constant coverage
    // inside the original box. Keep the original quad and its coordinates for
    // the edges so blur, fractional positions and antialiasing are unchanged.
    fn perimeter(
        &mut self,
        mut r: Rect,
        k: Corners,
        width: f32,
        solid: Option<Color>,
        draw: impl Fn(&mut Self),
    ) {
        // Splitting breaks batching. Require at least 256 x 256 visible
        // physical pixels of savings before paying for the extra draws.
        const MIN_PIXELS: i32 = 256 * 256;
        if !self.transform.is_translation()
            || r.w * r.h * self.scale * self.scale < MIN_PIXELS as f32
        {
            return draw(self);
        }
        r.x += self.transform.tx;
        r.y += self.transform.ty;
        // Leave room for outward pixel rounding and the shader's fwidth.
        let radius = k.tl.max(k.tr).max(k.br).max(k.bl).max(0.);
        let inset = radius + width + 4. / self.scale;
        let clip = self.clip;
        let inner = Region::pixels(r.inflate(Edges::all(-inset)), self.scale, self.w, self.h)
            .intersection(clip);
        if inner.w.saturating_mul(inner.h) < MIN_PIXELS {
            return draw(self);
        }
        if let Some(c) = solid {
            self.flush();
            self.scissor(inner);
            // SAFETY: opaque fill on the root target with no stencil clip.
            unsafe {
                self.gl
                    .clear_color(c.r as f32 / 255., c.g as f32 / 255., c.b as f32 / 255., 1.);
                self.gl.clear(gl::COLOR_BUFFER_BIT);
            }
        }
        for strip in [
            Region {
                h: inner.y - clip.y,
                ..clip
            },
            Region {
                y: inner.y + inner.h,
                h: clip.y + clip.h - inner.y - inner.h,
                ..clip
            },
            Region {
                x: clip.x,
                w: inner.x - clip.x,
                ..inner
            },
            Region {
                x: inner.x + inner.w,
                w: clip.x + clip.w - inner.x - inner.w,
                ..inner
            },
        ] {
            if !strip.empty() {
                self.clip = strip;
                draw(self);
            }
        }
        self.clip = clip;
    }

    pub fn replay(
        &mut self,
        list: &DisplayList,
        damage: Option<Rect>,
        background: Color,
    ) -> Result<Stats, String> {
        self.paint(damage, background, |r, clip| list.replay_clipped(r, clip))
    }
    // All opacity layers share the same clip stack. Attach the first mask
    // to existing targets too, including a parent entered before this clip.
    fn ensure_stencil(&mut self) -> Result<(), String> {
        if self.stencil.is_some() {
            return Ok(());
        }
        self.flush();
        let g = &self.gl;
        // SAFETY: all targets are live, identically sized and context-local.
        unsafe {
            let s = g.create_renderbuffer()?;
            g.bind_renderbuffer(gl::RENDERBUFFER, Some(s));
            g.renderbuffer_storage(gl::RENDERBUFFER, gl::DEPTH24_STENCIL8, self.w, self.h);
            if let Err(e) = self.check() {
                g.delete_renderbuffer(s);
                return Err(e);
            }
            self.stencil = Some(s);
            for t in &self.targets {
                g.bind_framebuffer(gl::FRAMEBUFFER, Some(t.fbo));
                g.framebuffer_renderbuffer(
                    gl::FRAMEBUFFER,
                    gl::DEPTH_STENCIL_ATTACHMENT,
                    gl::RENDERBUFFER,
                    Some(s),
                );
            }
            g.bind_framebuffer(gl::FRAMEBUFFER, Some(self.targets[self.state.depth].fbo));
            g.disable(gl::SCISSOR_TEST);
            g.clear(gl::STENCIL_BUFFER_BIT);
            g.enable(gl::SCISSOR_TEST);
        }
        self.check()
    }
    fn mask(&mut self, r: Rect, k: Corners, push: bool) {
        self.flush();
        // SAFETY: the stencil is shared by the root and all opacity targets.
        unsafe {
            let g = &self.gl;
            g.enable(gl::STENCIL_TEST);
            g.color_mask(false, false, false, false);
            g.stencil_func(gl::EQUAL, self.state.level, 255);
            g.stencil_op(gl::KEEP, gl::KEEP, if push { gl::INCR } else { gl::DECR });
        }
        self.put(r, k, WHITE, 0., 6., [0.; 4]);
        self.flush();
        self.state.level += if push { 1 } else { -1 };
        // SAFETY: restore color writes and compare against the new nesting level.
        unsafe {
            let g = &self.gl;
            g.color_mask(true, true, true, true);
            g.stencil_op(gl::KEEP, gl::KEEP, gl::KEEP);
            g.stencil_func(gl::EQUAL, self.state.level, 255);
            if self.state.level == 0 {
                g.disable(gl::STENCIL_TEST)
            }
        }
    }
    // Supersample only the path's ink. An R8 scratch target stores the
    // union of all triangles, so translucent strokes are blended once at
    // joins. One linear sample at the centre averages four subpixels.
    fn path(&mut self, p: &Path, rule: FillRule, stroke: Option<Stroke>, color: Color) {
        const TILE: i32 = 256;
        const SIDE: i32 = TILE * 2;
        if p.is_empty() || color.a == 0 {
            return;
        }
        let ink = self.transform.transform_rect_bounds(p.ink(stroke.as_ref()));
        let area = Region::pixels(ink, self.scale, self.w, self.h).intersection(self.clip);
        if area.empty() {
            return;
        }
        self.flush();
        if self.state.path_mask.is_none() {
            let g = &self.gl;
            let mask = Target::mask(g, SIDE).and_then(|t| match gpu::Stream::new(g) {
                Ok(stream) => Ok((t, stream)),
                Err(err) => {
                    t.delete(g);
                    Err(err)
                }
            });
            match mask {
                Ok(mask) => self.state.path_mask = Some(mask),
                Err(err) => {
                    // SAFETY: restore the active layer even on allocation failure.
                    unsafe {
                        self.gl.bind_framebuffer(
                            gl::FRAMEBUFFER,
                            Some(self.targets[self.state.depth].fbo),
                        );
                    }
                    self.fault = Some(err);
                    return;
                }
            }
        }
        // Upload the triangles once. Compositing a tile uses the normal
        // quad stream and leaves the path buffer intact for the next tile.
        self.state
            .paths
            .emit(&mut self.instances, p, rule, stroke, WHITE, &mut self.fault);
        let (mask, stream) = self.state.path_mask.as_ref().unwrap();
        let stream = *stream;
        let (fbo, tex) = (mask.fbo, mask.color);
        if self.instances.is_empty() {
            self.pipe.stream.bind(&self.gl);
            return;
        }
        stream.bind(&self.gl);
        let count = self.upload_instances();
        let transform = std::mem::take(&mut self.transform);
        let clip = self.clip;
        // Anchor tiles in physical screen space so a partial repaint samples
        // exactly the same grid as a full one at a fractional scale.
        for y in (area.y / TILE * TILE..area.y + area.h).step_by(TILE as usize) {
            for x in (area.x / TILE * TILE..area.x + area.w).step_by(TILE as usize) {
                let tile = Region {
                    x,
                    y,
                    w: TILE,
                    h: TILE,
                };
                let dirty = tile.intersection(area);
                let r = tile.rect(self.scale);
                // SAFETY: the mask has its own FBO and no stencil. Restore
                // the parent's viewport and stencil before compositing.
                unsafe {
                    let g = &self.gl;
                    g.bind_framebuffer(gl::FRAMEBUFFER, Some(fbo));
                    g.disable(gl::STENCIL_TEST);
                    g.viewport(0, 0, SIDE, SIDE);
                    g.uniform_2_f32(Some(&self.pipe.viewport), r.w, r.h);
                    g.scissor(
                        (dirty.x - x) * 2,
                        SIDE - (dirty.y - y + dirty.h) * 2,
                        dirty.w * 2,
                        dirty.h * 2,
                    );
                    g.clear_color(0., 0., 0., 0.);
                    g.clear(gl::COLOR_BUFFER_BIT);
                    stream.bind(g);
                    self.draw_instances(transform.then(Affine::translate(-r.x, -r.y)), count);
                    self.pipe.stream.bind(&self.gl);
                    let g = &self.gl;
                    g.bind_framebuffer(gl::FRAMEBUFFER, Some(self.targets[self.state.depth].fbo));
                    g.viewport(0, 0, self.w, self.h);
                    g.uniform_2_f32(Some(&self.pipe.viewport), self.size().w, self.size().h);
                    if self.state.level > 0 {
                        g.enable(gl::STENCIL_TEST);
                    }
                }
                self.clip = dirty;
                self.sampled(tex, r, Corners::ZERO, color, 1., [0., 1., 1., -1.]);
            }
        }
        self.transform = transform;
        self.clip = clip;
    }
    fn sampled(
        &mut self,
        tex: gl::Texture,
        r: Rect,
        k: Corners,
        alpha: Color,
        kind: f32,
        uv: [f32; 4],
    ) {
        self.flush();
        self.sample = Some(tex);
        self.put(r, k, alpha, 0., kind, uv);
        self.flush();
        self.sample = None;
    }
    fn image_texture(&mut self, image: ImageHandle) -> Result<gl::Texture, String> {
        let s = &mut self.state;
        if let Some(i) = s.images.iter().position(|(im, _)| *im == image) {
            let hit = s.images.remove(i).unwrap();
            let t = hit.1;
            s.images.push_back(hit);
            return Ok(t);
        }
        let im = &image.0;
        let size = im.rgba.len();
        if im.width == 0
            || im.height == 0
            || im.width > 16384
            || im.height > 16384
            || size != im.width as usize * im.height as usize * 4
        {
            return Err("invalid image dimensions".into());
        }
        const LIMIT: usize = 32 * 1024 * 1024;
        if size > LIMIT {
            return Err("image exceeds 32 MiB texture budget".into());
        }
        while s.image_bytes + size > LIMIT || s.images.len() >= 256 {
            let (old, t) = s.images.pop_front().unwrap();
            s.image_bytes -= old.0.rgba.len();
            // SAFETY: previous image draws have been submitted.
            unsafe { self.gl.delete_texture(t) }
        }
        let mut pixels = im.rgba.clone();
        for p in pixels.as_chunks_mut::<4>().0 {
            let a = p[3] as u16;
            for v in &mut p[..3] {
                *v = ((*v as u16 * a + 127) / 255) as u8
            }
        }
        let t = gpu::texture(
            &self.gl,
            im.width as _,
            im.height as _,
            gl::RGBA,
            Some(&pixels),
        )?;
        self.stats.uploads += size;
        s.image_bytes += size;
        s.images.push_back((image, t));
        Ok(t)
    }
    fn ramp(&mut self, stops: &[GradientStop]) -> Result<gl::Texture, String> {
        let cache = &mut self.state.gradients;
        if let Some((_, t)) = cache.iter().find(|(k, _)| k == stops) {
            return Ok(*t);
        }
        if cache.len() >= 64 {
            let (_, old) = cache.pop_front().unwrap();
            // SAFETY: gradient draws are flushed immediately.
            unsafe { self.gl.delete_texture(old) }
        }
        let mut pixels = [0u8; 512 * 4];
        let mut i = 0;
        for (j, p) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = j as f32 / 511.;
            while i + 1 < stops.len() && stops[i + 1].offset <= x {
                i += 1
            }
            let a = stops[i];
            let b = stops.get(i + 1).copied().unwrap_or(a);
            let f = ((x - a.offset) / (b.offset - a.offset).max(f32::EPSILON)).clamp(0., 1.);
            let mix = |a: u8, b: u8| (a as f32 * (1. - f) + b as f32 * f).round() as u8;
            let (a, b) = (a.color, b.color);
            *p = [mix(a.r, b.r), mix(a.g, b.g), mix(a.b, b.b), mix(a.a, b.a)];
        }
        let t = gpu::texture(&self.gl, 512, 1, gl::RGBA, Some(&pixels))?;
        self.stats.uploads += pixels.len();
        cache.push_back((stops.to_vec(), t));
        Ok(t)
    }
    fn effect(&self, index: usize, data: &[f32]) {
        // SAFETY: each shader parameter takes one vec4 or four side colors.
        unsafe {
            self.gl
                .uniform_4_f32_slice(self.pipe.effects[index].as_ref(), data)
        }
    }
}

impl Canvas for Renderer {
    fn size(&self) -> Size {
        Renderer::size(self)
    }
    fn replay_cache_key(&self) -> Option<std::any::TypeId> {
        Some(std::any::TypeId::of::<Self>())
    }
    fn fill_rect(&mut self, r: Rect, c: Color) {
        self.rect(r, Corners::ZERO, c, 0.)
    }
    fn fill_round_rect(&mut self, r: Rect, k: Corners, c: Color) {
        self.rect(r, k, c, 0.)
    }
    fn stroke_border(&mut self, r: Rect, k: Corners, b: &BorderSpec) {
        let e = b.widths;
        if b.is_empty() {
            return;
        }
        let colors = [b.color_top, b.color_right, b.color_bottom, b.color_left];
        if e == Edges::all(e.top) && colors == [b.color_top; 4] {
            self.rect(r, k, b.color_top, e.top);
            return;
        }
        if k.is_zero() {
            self.fill_rect(Rect::new(r.x, r.y, r.w, e.top), colors[0]);
            self.fill_rect(
                Rect::new(
                    r.right() - e.right,
                    r.y + e.top,
                    e.right,
                    r.h - e.vertical(),
                ),
                colors[1],
            );
            self.fill_rect(
                Rect::new(r.x, r.bottom() - e.bottom, r.w, e.bottom),
                colors[2],
            );
            self.fill_rect(
                Rect::new(r.x, r.y + e.top, e.left, r.h - e.vertical()),
                colors[3],
            );
            return;
        }
        self.flush();
        self.effect(0, &[e.top, e.right, e.bottom, e.left]);
        let rgba = colors.map(|c| [c.r, c.g, c.b, c.a].map(|v| v as f32 / 255.));
        self.effect(1, rgba.as_flattened());
        self.put(r, k, WHITE, 0., 10., [0.; 4]);
        self.flush()
    }
    fn fill_gradient(&mut self, r: Rect, k: Corners, g: &Gradient) {
        let (kind, uv, stops) = match g {
            Gradient::Linear {
                angle_deg,
                corner,
                stops,
            } => {
                let (x, y) = Gradient::linear_angle(*angle_deg, *corner, r)
                    .to_radians()
                    .sin_cos();
                let (dx, dy) = (x * r.w, -y * r.h);
                let l = (dx.abs() + dy.abs()).max(0.0001);
                (3., [0.5 - (dx + dy) * 0.5 / l, 0., dx / l, dy / l], stops)
            }
            Gradient::Radial(rad) => {
                let (c, x, y) = rad.geometry(r);
                let (x, y) = (x.max(0.0001), y.max(0.0001));
                (
                    4.,
                    [(r.x - c.x) / x, (r.y - c.y) / y, r.w / x, r.h / y],
                    &rad.stops,
                )
            }
        };
        if stops.is_empty() {
            return;
        }
        match self.ramp(stops) {
            Ok(t) => {
                self.flush();
                let k = k.clamped_to(r);
                self.effect(4, &[k.tl, k.tr, k.br, k.bl]);
                self.sampled(t, r, k, WHITE, kind, uv)
            }
            Err(e) => self.fault = Some(e),
        }
    }
    fn draw_image(&mut self, r: Rect, image: ImageHandle, a: f32, tile: bool) {
        let uv = if tile {
            [
                0.,
                0.,
                r.w / image.0.width as f32,
                r.h / image.0.height as f32,
            ]
        } else {
            [0., 0., 1., 1.]
        };
        let t = match self.image_texture(image) {
            Ok(t) => t,
            Err(e) => {
                self.fault = Some(e);
                return;
            }
        };
        // SAFETY: wrap mode belongs to this cached texture.
        unsafe {
            self.gl.bind_texture(gl::TEXTURE_2D, Some(t));
            for p in [gl::TEXTURE_WRAP_S, gl::TEXTURE_WRAP_T] {
                self.gl.tex_parameter_i32(
                    gl::TEXTURE_2D,
                    p,
                    if tile { gl::REPEAT } else { gl::CLAMP_TO_EDGE } as i32,
                );
            }
        }
        self.sampled(t, r, Corners::ZERO, opacity(a), 2., uv)
    }
    fn box_shadow(
        &mut self,
        r: Rect,
        k: Corners,
        c: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    ) {
        let ext = if inset { -spread } else { spread };
        let shape = r.inflate(Edges::all(ext)).translate(offset);
        let area = if inset {
            r
        } else {
            shape.inflate(Edges::all(blur.max(0.) * 1.5 + 1.))
        };
        let relative = |v: Rect| {
            [
                v.center().x - area.center().x,
                v.center().y - area.center().y,
                v.w * 0.5,
                v.h * 0.5,
            ]
        };
        self.flush();
        self.effect(2, &relative(shape));
        self.effect(3, &relative(r));
        self.effect(4, &[k.tl, k.tr, k.br, k.bl]);
        let radius = |v: f32| if v == 0. { 0. } else { (v + ext).max(0.) };
        let outer = Corners {
            tl: radius(k.tl),
            tr: radius(k.tr),
            br: radius(k.br),
            bl: radius(k.bl),
        };
        let draw = |this: &mut Self| {
            this.put(
                area,
                outer,
                c,
                blur.max(0.) * 1.5,
                if inset { 9. } else { 8. },
                [0.; 4],
            )
        };
        if inset {
            draw(self);
        } else {
            self.perimeter(r, k, 0., None, draw);
        }
        self.flush()
    }
    fn draw_glyphs(&mut self, p: Point, runs: &[GlyphRun], c: Color) {
        self.glyphs(p, runs, c)
    }
    fn draw_text(&mut self, p: Point, r: &TextRun) {
        let (asc, run) = if let Some((_, a, g)) = self.state.labels.iter().find(|(k, _, _)| k == r)
        {
            (*a, g.clone())
        } else {
            let Some(fonts) = self.fonts.as_mut() else {
                self.fault = Some("missing fonts".into());
                return;
            };
            let (a, g) = fonts.shape_run(r);
            let g = Rc::new(g);
            if self.state.labels.len() >= 128 {
                self.state.labels.pop_front();
            }
            self.state.labels.push_back((r.clone(), a, g.clone()));
            (a, g)
        };
        let width = run.iter().map(GlyphRun::width).sum::<f32>();
        let spare = r.wrap_width.map_or(0., |w| (w - width).max(0.));
        let x = p.x
            + match r.align {
                1 => spare / 2.,
                2 => spare,
                _ => 0.,
            };
        let y = p.y + asc;
        self.glyphs(Point::new(x, y), &run, r.color);
        for (show, dy) in [(r.underline, 1.), (r.line_through, -asc * 0.35)] {
            if show {
                self.fill_rect(Rect::new(x, y + dy, width, 1.), r.color)
            }
        }
    }
    fn push_transform(&mut self, m: Affine) {
        self.state.transforms.push(self.transform);
        self.transform = m.then(self.transform)
    }
    fn pop_transform(&mut self) {
        self.transform = self.state.transforms.pop().unwrap()
    }
    fn push_clip_rect(&mut self, r: Rect, k: Corners) {
        let prev = self.clip;
        let bounds = self.transform.transform_rect_bounds(r);
        let b = Region::pixels(bounds, self.scale, self.w, self.h);
        let clip = prev.intersection(b);
        self.clip = clip;
        let mut mask = None;
        if !clip.empty() && (!k.is_zero() || self.transform.b != 0. || self.transform.c != 0.) {
            if self.state.level == 255 {
                self.fault = Some("stencil depth exceeded".into())
            } else if let Err(err) = self.ensure_stencil() {
                self.fault = Some(err);
            } else {
                self.mask(r, k, true);
                mask = Some((r, k))
            }
        }
        self.state.clips.push(Clip { prev, mask })
    }
    fn pop_clip(&mut self) {
        let Clip { prev, mask } = self.state.clips.pop().unwrap();
        if let Some((r, k)) = mask {
            self.mask(r, k, false)
        }
        self.clip = prev;
    }
    fn push_opacity(&mut self, a: f32) {
        if a >= 1. {
            self.state.layers.push(None);
            return;
        }
        self.flush();
        let depth = self.state.depth + 1;
        if depth >= self.targets.len() {
            let bytes = self.w as usize * self.h as usize * 4;
            if depth > 16 || depth * bytes > 128 * 1024 * 1024 {
                self.fault = Some("opacity layer budget exhausted".into());
                self.state.layers.push(None);
                return;
            }
            match Target::new(&self.gl, self.w, self.h, self.stencil) {
                Ok(t) => self.targets.push(t),
                Err(e) => {
                    self.fault = Some(e);
                    self.state.layers.push(None);
                    return;
                }
            }
        }
        self.state.layers.push(Some(opacity(a).a));
        self.state.depth = depth;
        // Clear all previous ink, even outside the new damage rectangle.
        // This leaves a transparent surface for a group anywhere on screen.
        let previous = std::mem::take(&mut self.targets[depth].dirty);
        // SAFETY: layer has the same dimensions and shares stencil state.
        unsafe {
            self.gl
                .bind_framebuffer(gl::FRAMEBUFFER, Some(self.targets[depth].fbo));
            if !previous.empty() {
                self.scissor(previous);
                self.gl.clear_color(0., 0., 0., 0.);
                self.gl.clear(gl::COLOR_BUFFER_BIT);
            }
        }
    }
    fn pop_opacity(&mut self) {
        let Some(a) = self.state.layers.pop().unwrap() else {
            return;
        };
        self.flush();
        let layer = &self.targets[self.state.depth];
        let tex = layer.color;
        let area = self.clip.intersection(layer.dirty);
        self.state.depth -= 1;
        // SAFETY: parent target remains alive and does not sample itself.
        unsafe {
            self.gl
                .bind_framebuffer(gl::FRAMEBUFFER, Some(self.targets[self.state.depth].fbo))
        }
        if area.empty() {
            return;
        }
        // Keep the original UV mapping at fractional scales. The scissor
        // also bounds the contribution to an enclosing opacity group.
        let clip = std::mem::replace(&mut self.clip, area);
        let saved = std::mem::take(&mut self.transform);
        let size = self.size();
        self.sampled(
            tex,
            Rect::new(0., 0., size.w, size.h),
            Corners::ZERO,
            Color { a, ..WHITE },
            5.,
            [0., 1., 1., -1.],
        );
        self.transform = saved;
        self.clip = clip;
    }
    fn fill_path(&mut self, p: &Path, rule: FillRule, c: Color) {
        self.path(p, rule, None, c)
    }
    fn stroke_path(&mut self, p: &Path, s: &Stroke, c: Color) {
        self.path(p, FillRule::NonZero, Some(*s), c)
    }
    fn draw_decoration_line(&mut self, l: DecorationLine) {
        let t = l.thickness.max(0.5);
        let w = l.p1.x - l.p0.x;
        let y = l.p0.y - t * 0.5;
        match l.style {
            LineStyle::Solid => self.fill_rect(Rect::new(l.p0.x, y, w, t), l.color),
            LineStyle::Double => {
                for offset in [-t, t] {
                    self.fill_rect(Rect::new(l.p0.x, y + offset, w, t), l.color)
                }
            }
            LineStyle::Dashed | LineStyle::Dotted => {
                let dot = l.style == LineStyle::Dotted;
                let dash = if dot { t } else { 3. * t };
                for i in 0..(w / (dash + t)).ceil().min(100_000.) as usize {
                    let dx = i as f32 * (dash + t);
                    self.fill_round_rect(
                        Rect::new(l.p0.x + dx, y, dash.min(w - dx), t),
                        Corners::uniform(if dot { t / 2. } else { 0. }),
                        l.color,
                    );
                }
            }
            LineStyle::Wavy => {
                let amp = l.wave_amplitude.unwrap_or(t * 1.5);
                let period = l.wave_wavelength.unwrap_or(t * 6.).max(1.);
                let mut path = PathBuilder::new();
                path.move_to(l.p0);
                for i in 1..=(w * 8. / period).ceil().min(100_000.) as usize {
                    let dx = (i as f32 * period / 8.).min(w);
                    path.line_to(Point::new(
                        l.p0.x + dx,
                        l.p0.y + amp * (std::f32::consts::TAU * dx / period).sin(),
                    ));
                }
                self.stroke_path(&path.build(), &Stroke::new(t), l.color)
            }
        }
    }
}
