use super::*;
use rwg_geom::Point;
use rwg_gfx::{FontFace, GlyphRun, TextRun};
use std::collections::HashMap;
use std::sync::Arc;

const SIDE: i32 = 1024;
pub struct Bitmap {
    pub color: bool,
    pub ratio: f32,
    pub left: i32,
    pub top: i32,
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}
pub trait Fonts {
    fn rasterize(&mut self, face: &FontFace, id: u16, px: f32) -> Result<Bitmap, String>;
    fn shape_run(&mut self, run: &TextRun) -> (f32, Vec<GlyphRun>);
}

#[derive(Clone, Copy, Default)]
struct Slot {
    color: bool,
    ratio: f32,
    left: i32,
    top: i32,
    w: i32,
    h: i32,
    uv: [f32; 4],
}
type Key = (usize, u16, u32);
#[derive(Default)]
pub(super) struct Atlas {
    pub(super) side: i32,
    pub(super) texture: Option<gl::Texture>,
    icons: Option<gl::Texture>,
    // Retain the face to prevent pointer reuse while its slots are valid.
    entries: HashMap<Key, (Slot, FontFace)>,
    x: i32,
    y: i32,
    row: i32,
}
impl Atlas {
    pub fn release(&mut self, g: &gl::Context) {
        if let Some(t) = self.icons.take() {
            // SAFETY: this optional color page belongs to the same renderer.
            unsafe { g.delete_texture(t) }
        }
        if let Some(t) = self.texture.take() {
            // SAFETY: this texture belongs to the current renderer.
            unsafe { g.delete_texture(t) }
        }
        self.entries.clear();
    }
}

impl Renderer {
    pub fn set_fonts(&mut self, fonts: Box<dyn Fonts>) {
        self.fonts = Some(fonts);
        self.state.labels.clear();
        self.atlas.release(&self.gl);
        self.atlas = Atlas::default();
        self.invalid = true;
    }
    fn slot(&mut self, face: &FontFace, id: u16, px: f32) -> Result<Slot, String> {
        let key = (Arc::as_ptr(&face.0) as *const () as usize, id, px.to_bits());
        if let Some((s, _)) = self.atlas.entries.get(&key) {
            return Ok(*s);
        }
        let b = self
            .fonts
            .as_mut()
            .ok_or("no font rasterizer")?
            .rasterize(face, id, px)?;
        let channels = if b.color { 4 } else { 1 };
        if !(0..=SIDE - 2).contains(&b.w)
            || !(0..=SIDE - 2).contains(&b.h)
            || b.data.len() != (b.w * b.h) as usize * channels
        {
            return Err("invalid or oversized glyph".into());
        }
        let a = &mut self.atlas;
        a.side = a.side.max(256);
        if a.x + b.w + 2 > a.side {
            a.x = 0;
            a.y += a.row;
            a.row = 0
        }
        if b.w + 2 > a.side || a.y + b.h + 2 > a.side || a.entries.len() >= 16384 {
            // Complete pending instances before reclaiming their atlas slots.
            self.flush();
            if self.atlas.side < SIDE {
                self.atlas.release(&self.gl);
                self.atlas.side = (self.atlas.side * 2).max(b.w + 2).max(b.h + 2).min(SIDE);
            }
            self.atlas.entries.clear();
            self.atlas.x = 0;
            self.atlas.y = 0;
            self.atlas.row = 0;
        }
        let a = &mut self.atlas;
        let g = &self.gl;
        let (page, format) = if b.color {
            (&mut a.icons, gl::RGBA)
        } else {
            (&mut a.texture, gl::RED)
        };
        if page.is_none() {
            *page = Some(gpu::texture(g, a.side, a.side, format, None)?);
        }
        let (x, y) = (a.x + 1, a.y + 1);
        if b.w > 0 && b.h > 0 {
            // A transparent gutter keeps linear sampling local under transforms.
            let stride = (b.w + 2) as usize * channels;
            let mut padded = vec![0; stride * (b.h + 2) as usize];
            for (i, row) in b.data.chunks_exact(b.w as usize * channels).enumerate() {
                let j = (i + 1) * stride + channels;
                padded[j..j + row.len()].copy_from_slice(row);
            }
            // SAFETY: storage and tightly packed upload dimensions checked above.
            unsafe {
                g.bind_texture(gl::TEXTURE_2D, *page);
                g.tex_sub_image_2d(
                    gl::TEXTURE_2D,
                    0,
                    x - 1,
                    y - 1,
                    b.w + 2,
                    b.h + 2,
                    format,
                    gl::UNSIGNED_BYTE,
                    gl::PixelUnpackData::Slice(Some(&padded)),
                );
            }
            self.stats.uploads += padded.len();
        }
        let uv = [x, y, b.w, b.h].map(|n| n as f32 / a.side as f32);
        let s = Slot {
            color: b.color,
            ratio: b.ratio,
            left: b.left,
            top: b.top,
            w: b.w,
            h: b.h,
            uv,
        };
        a.entries.insert(key, (s, face.clone()));
        a.x += b.w + 2;
        a.row = a.row.max(b.h + 2);
        Ok(s)
    }
    pub fn glyphs(&mut self, p: Point, runs: &[GlyphRun], c: Color) {
        if c.a == 0 || self.clip.w == 0 || self.clip.h == 0 {
            return;
        }
        let mut x = p.x;
        let scale = self.scale;
        for run in runs {
            for glyph in &run.glyphs {
                let s = match self.slot(&run.face, glyph.id, run.em * scale) {
                    Ok(s) => s,
                    Err(e) => {
                        self.fault = Some(e);
                        return;
                    }
                };
                let r = Rect::new(
                    (((x + glyph.dx) * scale).round() + s.left as f32 * s.ratio) / scale,
                    (((p.y - glyph.dy) * scale).round() - s.top as f32 * s.ratio) / scale,
                    s.w as f32 * s.ratio / scale,
                    s.h as f32 * s.ratio / scale,
                );
                if s.color {
                    self.flush();
                    self.sample = self.atlas.icons;
                    self.put(r, Corners::ZERO, c, 0., 2., s.uv);
                    self.flush();
                    self.sample = None;
                } else {
                    self.put(r, Corners::ZERO, c, 0., 1., s.uv);
                }
                x += glyph.advance;
            }
        }
    }
}
