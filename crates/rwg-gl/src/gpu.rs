use super::{Instance, Region};
use glow::{self as gl, HasContext as _};

pub struct Pipeline {
    pub program: gl::Program,
    pub vao: gl::VertexArray,
    pub buffer: gl::Buffer,
    pub viewport: gl::UniformLocation,
    pub matrix: gl::UniformLocation,
    pub effects: [Option<gl::UniformLocation>; 5],
}

impl Pipeline {
    pub fn new(g: &gl::Context) -> Result<Self, String> {
        // SAFETY: all objects are created and used on the current GL context.
        unsafe {
            let program = g.create_program()?;
            for (kind, source) in [
                (gl::VERTEX_SHADER, include_str!("quad.vert")),
                (gl::FRAGMENT_SHADER, include_str!("quad.frag")),
            ] {
                let shader = g.create_shader(kind)?;
                g.shader_source(shader, source);
                g.compile_shader(shader);
                if !g.get_shader_compile_status(shader) {
                    let log = g.get_shader_info_log(shader);
                    g.delete_shader(shader);
                    g.delete_program(program);
                    return Err(log);
                }
                g.attach_shader(program, shader);
                g.delete_shader(shader);
            }
            g.link_program(program);
            if !g.get_program_link_status(program) {
                let log = g.get_program_info_log(program);
                g.delete_program(program);
                return Err(log);
            }
            let viewport = g
                .get_uniform_location(program, "viewport")
                .ok_or("viewport")?;
            let matrix = g.get_uniform_location(program, "matrix").ok_or("matrix")?;
            let vao = g.create_vertex_array()?;
            let buffer = g.create_buffer()?;
            g.bind_vertex_array(Some(vao));
            g.bind_buffer(gl::ARRAY_BUFFER, Some(buffer));
            for (i, n, ty, off) in [
                (0, 4, gl::FLOAT, 0),
                (1, 4, gl::FLOAT, 16),
                (3, 4, gl::UNSIGNED_BYTE, 32),
                (4, 2, gl::FLOAT, 36),
            ] {
                g.enable_vertex_attrib_array(i);
                g.vertex_attrib_divisor(i, 1);
                g.vertex_attrib_pointer_f32(i, n, ty, i == 3, size_of::<Instance>() as i32, off);
            }
            Ok(Self {
                program,
                vao,
                buffer,
                viewport,
                matrix,
                effects: ["edges", "sides[0]", "shadow", "original", "radii"]
                    .map(|s| g.get_uniform_location(program, s)),
            })
        }
    }

    pub fn delete(&self, g: &gl::Context) {
        // SAFETY: all handles are owned by this renderer.
        unsafe {
            g.delete_buffer(self.buffer);
            g.delete_vertex_array(self.vao);
            g.delete_program(self.program);
        }
    }
}

pub struct Target {
    pub fbo: gl::Framebuffer,
    pub color: gl::Texture,
    // Opacity targets are transparent outside this physical rectangle.
    // A new texture has undefined contents until its first clear.
    pub(super) dirty: Region,
}

pub fn texture(
    g: &gl::Context,
    w: i32,
    h: i32,
    format: u32,
    bytes: Option<&[u8]>,
) -> Result<gl::Texture, String> {
    let mask = format == gl::RED;
    let size = w as usize * h as usize * if mask { 1 } else { 4 };
    if bytes.is_some_and(|b| b.len() != size) {
        return Err("invalid texture length".into());
    }
    // SAFETY: tightly packed, length-checked R8 or RGBA8 pixels.
    unsafe {
        let tex = g.create_texture()?;
        g.bind_texture(gl::TEXTURE_2D, Some(tex));
        g.pixel_store_i32(gl::UNPACK_ALIGNMENT, 1);
        for p in [gl::TEXTURE_MIN_FILTER, gl::TEXTURE_MAG_FILTER] {
            g.tex_parameter_i32(gl::TEXTURE_2D, p, gl::LINEAR as i32);
        }
        for p in [gl::TEXTURE_WRAP_S, gl::TEXTURE_WRAP_T] {
            g.tex_parameter_i32(gl::TEXTURE_2D, p, gl::CLAMP_TO_EDGE as i32);
        }
        g.tex_image_2d(
            gl::TEXTURE_2D,
            0,
            if mask { gl::R8 } else { gl::RGBA8 } as i32,
            w,
            h,
            0,
            format,
            gl::UNSIGNED_BYTE,
            gl::PixelUnpackData::Slice(bytes),
        );
        Ok(tex)
    }
}

impl Target {
    pub fn new(
        g: &gl::Context,
        w: i32,
        h: i32,
        stencil: Option<gl::Renderbuffer>,
    ) -> Result<Self, String> {
        let color = texture(g, w, h, gl::RGBA, None)?;
        // SAFETY: matching sizes and one common stencil for nested groups.
        unsafe {
            let fbo = g.create_framebuffer()?;
            g.bind_framebuffer(gl::FRAMEBUFFER, Some(fbo));
            g.framebuffer_texture_2d(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::TEXTURE_2D,
                Some(color),
                0,
            );
            g.framebuffer_renderbuffer(
                gl::FRAMEBUFFER,
                gl::DEPTH_STENCIL_ATTACHMENT,
                gl::RENDERBUFFER,
                stencil,
            );
            let t = Self {
                fbo,
                color,
                dirty: Region { x: 0, y: 0, w, h },
            };
            if g.check_framebuffer_status(gl::FRAMEBUFFER) != gl::FRAMEBUFFER_COMPLETE {
                t.delete(g);
                return Err("incomplete framebuffer".into());
            }
            Ok(t)
        }
    }
    pub fn delete(self, g: &gl::Context) {
        // SAFETY: owned resources, stencil belongs to the surface.
        unsafe {
            g.delete_framebuffer(self.fbo);
            g.delete_texture(self.color)
        }
    }
}
