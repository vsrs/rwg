//! `impl Canvas for Renderer`: the display-list commands as Direct2D calls.

use super::*;

impl Canvas for Renderer {
    fn size(&self) -> Size {
        self.size
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        if color.a == 0 {
            return;
        }
        self.set_brush(color);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe { self.rt.FillRectangle(&rectf(rect), &self.brush) }
    }

    fn fill_round_rect(&mut self, rect: Rect, corners: Corners, color: Color) {
        if color.a == 0 {
            return;
        }
        self.set_brush(color);
        if uniform_corners(corners) {
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            unsafe {
                self.rt
                    .FillRoundedRectangle(&rounded_rect(rect, corners.tl), &self.brush)
            }
        } else {
            let g = self.rounded_geometry(rect, corners);
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            unsafe { self.rt.FillGeometry(&g, &self.brush, None) }
        }
    }

    fn fill_gradient(&mut self, rect: Rect, corners: Corners, gradient: &Gradient) {
        let stops = match gradient {
            Gradient::Linear { stops, .. } => stops,
            Gradient::Radial(r) => &r.stops,
        };
        if stops.len() < 2 {
            return; // nothing to interpolate between
        }
        let d2d_stops: Vec<D2D1_GRADIENT_STOP> = stops
            .iter()
            .map(|s| D2D1_GRADIENT_STOP {
                position: s.offset,
                color: colf(s.color),
            })
            .collect();
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the stop slice is read during the call only
        unsafe {
            // CLAMP: past the first/last stop, hold that stop's colour flat -
            // CSS's own behaviour, and the only sane default (WRAP/MIRROR
            // would tile the gradient, which nothing here asked for).
            let collection = match self.rt.CreateGradientStopCollection(
                &d2d_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) {
                Ok(c) => c,
                Err(e) => {
                    self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                        rwg_diagnostics::DiagnosticLevel::Error,
                        "win.render",
                        format!("CreateGradientStopCollection failed: {e}"),
                    ));
                    return;
                }
            };
            // per-corner radii take a path; one radius the primitive
            let shape = (!uniform_corners(corners)).then(|| self.rounded_geometry(rect, corners));
            let rr = rounded_rect(rect, corners.tl);
            let fill = |brush: &ID2D1Brush| match &shape {
                Some(g) => self.rt.FillGeometry(g, brush, None),
                None => self.rt.FillRoundedRectangle(&rr, brush),
            };
            match gradient {
                Gradient::Linear {
                    angle_deg, corner, ..
                } => {
                    let angle = Gradient::linear_angle(*angle_deg, *corner, rect);
                    let (start, end) = linear_gradient_line(rect, angle);
                    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: point2(start.x, start.y),
                        endPoint: point2(end.x, end.y),
                    };
                    let brush = match self.rt.CreateLinearGradientBrush(&props, None, &collection) {
                        Ok(b) => b,
                        Err(e) => {
                            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                                rwg_diagnostics::DiagnosticLevel::Error,
                                "win.render",
                                format!("CreateLinearGradientBrush failed: {e}"),
                            ));
                            return;
                        }
                    };
                    fill(&brush.into());
                }
                Gradient::Radial(r) => {
                    // its shape, size and centre in this box (ADR-0234)
                    let (c, rx, ry) = r.geometry(rect);
                    let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: point2(c.x, c.y),
                        gradientOriginOffset: point2(0.0, 0.0),
                        radiusX: rx,
                        radiusY: ry,
                    };
                    let brush = match self.rt.CreateRadialGradientBrush(&props, None, &collection) {
                        Ok(b) => b,
                        Err(e) => {
                            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                                rwg_diagnostics::DiagnosticLevel::Error,
                                "win.render",
                                format!("CreateRadialGradientBrush failed: {e}"),
                            ));
                            return;
                        }
                    };
                    fill(&brush.into());
                }
            }
        }
    }

    fn draw_decoration_line(&mut self, line: DecorationLine) {
        if line.color.a == 0 || line.thickness <= 0.0 {
            return;
        }
        self.set_brush(line.color);
        let p0 = point2(line.p0.x, line.p0.y);
        let p1 = point2(line.p1.x, line.p1.y);
        match line.style {
            LineStyle::Solid | LineStyle::Dotted | LineStyle::Dashed => {
                let stroke_style = self.decoration_stroke_style(line.style);
                // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the
                // call (module docs, "Safety")
                unsafe {
                    self.rt
                        .DrawLine(p0, p1, &self.brush, line.thickness, stroke_style.as_ref());
                }
            }
            LineStyle::Double => {
                // Two solid strokes each a third of the total thickness, with
                // a matching gap between them -- CSS doesn't mandate an exact
                // ratio for `double`, this is the same kind of "close enough"
                // approximation other browsers make.
                let each = (line.thickness / 3.0).max(1.0);
                let off = each; // stroke + gap, both `each`
                // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the
                // call (module docs, "Safety")
                unsafe {
                    self.rt.DrawLine(
                        point2(p0.X, p0.Y - off),
                        point2(p1.X, p1.Y - off),
                        &self.brush,
                        each,
                        None,
                    );
                    self.rt.DrawLine(
                        point2(p0.X, p0.Y + off),
                        point2(p1.X, p1.Y + off),
                        &self.brush,
                        each,
                        None,
                    );
                }
            }
            LineStyle::Wavy => match self.wavy_path(
                p0,
                p1,
                line.thickness,
                line.wave_amplitude,
                line.wave_wavelength,
            ) {
                // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the
                // call (module docs, "Safety")
                Ok(geom) => unsafe {
                    self.rt
                        .DrawGeometry(&geom, &self.brush, line.thickness, None);
                },
                Err(e) => eprintln!("rwg-win: wavy_path failed: {e}"),
            },
        }
    }

    fn stroke_border(&mut self, outer: Rect, corners: Corners, b: &BorderSpec) {
        if rwg_gfx::paint_styled_border(self, outer, corners, b) {
            return;
        }
        let w = b.widths;
        let uniform_w = w.top == w.right && w.right == w.bottom && w.bottom == w.left;
        let uniform_c = b.color_top == b.color_right
            && b.color_right == b.color_bottom
            && b.color_bottom == b.color_left;

        // Fast path: one stroked rounded rectangle, centred on the box edge so
        // the stroke sits *inside* `outer` (CSS border is drawn inside the
        // border box). Radius is reduced to the stroke centre-line.
        if uniform_w
            && uniform_c
            && uniform_corners(corners)
            && w.top > 0.0
            && b.color_top.a > 0
            && !corners.is_zero()
        {
            let sw = w.top;
            let inset = Rect::from_ltrb(
                outer.left() + sw * 0.5,
                outer.top() + sw * 0.5,
                outer.right() - sw * 0.5,
                outer.bottom() - sw * 0.5,
            );
            self.set_brush(b.color_top);
            let rr = rounded_rect(inset, (corners.tl - sw * 0.5).max(0.0));
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            unsafe {
                self.rt.DrawRoundedRectangle(&rr, &self.brush, sw, None);
            }
            return;
        }

        // Rounded, with per-corner radii or per-side widths / colours: the
        // ring between the outer and the inner edge, filled - per side, the
        // part of it between the diagonals from the outer to the inner
        // corners, as browsers split it.
        if !corners.is_zero() {
            self.fill_rounded_border(outer, corners, b);
            return;
        }

        // Square corners: 4 filled edge rectangles.
        if w.top > 0.0 && b.color_top.a > 0 {
            self.fill_rect(Rect::new(outer.x, outer.y, outer.w, w.top), b.color_top);
        }
        if w.bottom > 0.0 && b.color_bottom.a > 0 {
            self.fill_rect(
                Rect::new(outer.x, outer.bottom() - w.bottom, outer.w, w.bottom),
                b.color_bottom,
            );
        }
        if w.left > 0.0 && b.color_left.a > 0 {
            self.fill_rect(
                Rect::new(outer.x, outer.y + w.top, w.left, outer.h - w.top - w.bottom),
                b.color_left,
            );
        }
        if w.right > 0.0 && b.color_right.a > 0 {
            self.fill_rect(
                Rect::new(
                    outer.right() - w.right,
                    outer.y + w.top,
                    w.right,
                    outer.h - w.top - w.bottom,
                ),
                b.color_right,
            );
        }
    }

    /// What was painted under the box, cleared to transparent where the
    /// window's backdrop - its frame extended over the whole window - shows
    /// through (ADR-0271): a transparent fill that replaces what's there
    /// (COPY) instead of blending over it, round by its corners. Inside an
    /// `opacity` group it clears the group's own layer only, so no
    /// material shows there, as on a Mac.
    fn material(&mut self, rect: Rect, corners: Corners, _names: &str) {
        let Ok(dc) = self.rt.cast::<ID2D1DeviceContext>() else {
            return;
        };
        let g = self.rounded_geometry(rect, corners);
        self.set_brush(Color::TRANSPARENT);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the blend goes back to the default before returning
        unsafe {
            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
            self.rt.FillGeometry(&g, &self.brush, None);
            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
        }
    }

    fn fill_path(&mut self, path: &Path, rule: FillRule, color: Color) {
        if color.a == 0 || path.is_empty() {
            return;
        }
        let Ok(g) = self.path_geometry(path, rule) else {
            return;
        };
        self.set_brush(color);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe { self.rt.FillGeometry(&g, &self.brush, None) }
    }

    fn stroke_path(&mut self, path: &Path, stroke: &Stroke, color: Color) {
        if color.a == 0 || path.is_empty() || stroke.width.is_nan() || stroke.width <= 0.0 {
            return;
        }
        let Ok(g) = self.path_geometry(path, FillRule::NonZero) else {
            return;
        };
        let style = self.path_stroke_style(stroke);
        self.set_brush(color);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe {
            self.rt
                .DrawGeometry(&g, &self.brush, stroke.width, style.as_ref())
        }
    }

    fn box_shadow(
        &mut self,
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    ) {
        if inset || color.a == 0 {
            return; // v1: outset only
        }
        let blur = blur.max(0.0);
        let sc = self.dpi_scale.max(0.01); // physical px per DIP
        // the shape the shadow traces: the border box grown by `spread`, its
        // corners growing with it. All DIPs.
        let shape = rect.inflate(rwg_geom::Edges::all(spread));
        if shape.w <= 0.0 || shape.h <= 0.0 {
            return;
        }
        let cr = [
            (corners.tl + spread).max(0.0),
            (corners.tr + spread).max(0.0),
            (corners.br + spread).max(0.0),
            (corners.bl + spread).max(0.0),
        ];

        // 9-slice fast path: uniform corners and a box wide/tall enough that
        // opposite corner falloffs don't meet. One `(r, blur, scale)` tile
        // serves every box size, so a resize never re-rasterises (fix for the
        // resize flicker). Non-uniform corners or a tiny box fall through to
        // the full-size mask below.
        let uniform = cr[0] == cr[1] && cr[1] == cr[2] && cr[2] == cr[3];
        let r = cr[0];
        if uniform && shape.w >= 2.0 * r + 2.0 && shape.h >= 2.0 * r + 2.0 {
            self.box_shadow_9slice(shape, r, color, offset, blur, sc);
            return;
        }

        // Fallback path (per-corner radii, or a box too small for 9-slice).
        // Snap the box size to an 8 px grid so a resize mostly reuses the
        // cached mask instead of rasterising a fresh one every drag step; the
        // <=8 px error is centred on the true box and lost in the blur.
        const Q: f32 = 8.0;
        let qw = (shape.w / Q).round().max(1.0) * Q;
        let qh = (shape.h / Q).round().max(1.0) * Q;
        let key = ShadowKey {
            w: qw as u32,
            h: qh as u32,
            tl: cr[0].round() as u32,
            tr: cr[1].round() as u32,
            br: cr[2].round() as u32,
            bl: cr[3].round() as u32,
            blur2: (blur * 2.0).round() as u32,
            scale_q: (sc * 100.0).round() as u32,
        };
        // guard: a huge blurred element would rasterise a huge mask (and the
        // mask is authored at physical resolution, so this grows with DPI) -
        // fall back to the cheap stacked approximation past a few megapixels.
        let pad_px = crate::shadow::reach_px(blur, sc) as u64;
        let mw = (qw * sc).ceil() as u64 + 2 * pad_px;
        let mh = (qh * sc).ceil() as u64 + 2 * pad_px;
        if mw * mh > 4_000_000 {
            return self.box_shadow_stacked(rect, corners, color, offset, blur, spread);
        }

        if !self.shadow_cache.contains_key(&key) {
            let m = crate::shadow::shadow_mask(qw, qh, cr, blur, sc);
            let Some(cs) = self.upload_shadow(&m, sc) else {
                return self.box_shadow_stacked(rect, corners, color, offset, blur, spread);
            };
            if self.shadow_cache.len() >= 256 {
                self.shadow_cache.clear();
            }
            self.shadow_cache.insert(key, cs);
        }

        let cs = self.shadow_cache.get(&key).unwrap().clone();
        // centre the snapped mask on the true box
        let dest = Rect::new(
            shape.x + (shape.w - cs.w) * 0.5 + offset.x,
            shape.y + (shape.h - cs.h) * 0.5 + offset.y,
            cs.w,
            cs.h,
        );
        let src = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: cs.w,
            bottom: cs.h,
        };
        self.set_brush(color);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); `cs` holds its own reference to the cached mask bitmap
        unsafe {
            // FillOpacityMask requires ALIASED; the softness lives in the mask.
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            self.rt.FillOpacityMask(
                &cs.bmp,
                &self.brush,
                D2D1_OPACITY_MASK_CONTENT_GRAPHICS,
                Some(&rectf(dest)),
                Some(&src),
            );
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    fn draw_text(&mut self, origin: Point, run: &TextRun) {
        if run.text.is_empty() || run.color.a == 0 {
            return;
        }
        let max_w = run.wrap_width.unwrap_or(self.size.w.max(1.0)).max(1.0);
        let max_h = (self.size.h - origin.y).max(run.line_height.max(1.0));
        let Ok(layout) = self.text.layout_run(run, max_w, max_h) else {
            return;
        };
        self.set_brush(run.color);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe {
            self.rt.DrawTextLayout(
                Vector2 {
                    X: origin.x,
                    Y: origin.y,
                },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }

    fn replay_cache_key(&self) -> Option<std::any::TypeId> {
        // DirectWrite design boxes depend only on the recorded faces and runs.
        Some(std::any::TypeId::of::<Self>())
    }

    fn glyph_bounds(&self, origin: Point, runs: &[GlyphRun]) -> Option<Rect> {
        use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_METRICS1, IDWriteFontFace2};

        // The font-wide box covers overhangs that advances alone miss.
        // Color layers can use other faces. Leave them to DirectWrite.
        let mut bounds = Rect::ZERO;
        let mut pen = origin.x;
        for run in runs {
            let face = run.face.0.downcast_ref::<IDWriteFontFace>()?;
            let face = face.cast::<IDWriteFontFace2>().ok()?;
            let mut metrics = DWRITE_FONT_METRICS1::default();
            // SAFETY: the queried face is live and metrics is a writable local.
            unsafe {
                if face.IsColorFont().as_bool() {
                    return None;
                }
                face.GetMetrics(&mut metrics);
            }
            if metrics.Base.designUnitsPerEm == 0
                || metrics.glyphBoxLeft >= metrics.glyphBoxRight
                || metrics.glyphBoxBottom >= metrics.glyphBoxTop
            {
                return None;
            }
            let scale = run.em / f32::from(metrics.Base.designUnitsPerEm);
            let (mut left, mut right) = (0.0f32, 0.0f32);
            let (mut top, mut bottom) = (0.0f32, 0.0f32);
            let mut x = 0.;
            for g in &run.glyphs {
                left = left.min(x + g.dx);
                right = right.max(x + g.dx);
                top = top.min(-g.dy);
                bottom = bottom.max(-g.dy);
                x += g.advance;
            }
            bounds = bounds.union(Rect::from_ltrb(
                pen + left + f32::from(metrics.glyphBoxLeft) * scale,
                origin.y + top - f32::from(metrics.glyphBoxTop) * scale,
                pen + right + f32::from(metrics.glyphBoxRight) * scale,
                origin.y + bottom - f32::from(metrics.glyphBoxBottom) * scale,
            ));
            pen += x;
        }
        Some(bounds)
    }

    fn draw_glyphs(&mut self, origin: Point, runs: &[GlyphRun], color: Color) {
        // ADR-0040: paint the runs shaping already produced - no re-shape.
        // `origin` is the baseline-left point; runs lay out left to right.
        if color.a == 0 {
            return;
        }
        self.set_brush(color);
        let mut pen_x = origin.x;
        // out of `self` while the runs draw (the draw calls borrow it); the
        // vectors' heap buffers don't move, so `dgr`'s pointers stay valid
        // for each call
        let mut s = std::mem::take(&mut self.glyph_scratch);
        for run in runs {
            let Some(face) = run.face.0.downcast_ref::<IDWriteFontFace>() else {
                continue;
            };
            let n = run.glyphs.len();
            if n == 0 {
                continue;
            }
            s.indices.clear();
            s.advances.clear();
            s.offsets.clear();
            for g in &run.glyphs {
                s.indices.push(g.id);
                s.advances.push(g.advance);
                s.offsets.push(DWRITE_GLYPH_OFFSET {
                    advanceOffset: g.dx,
                    ascenderOffset: g.dy,
                });
            }
            let (indices, advances, offsets) = (&s.indices, &s.advances, &s.offsets);
            let width: f32 = advances.iter().sum();

            let dgr = DWRITE_GLYPH_RUN {
                fontFace: std::mem::ManuallyDrop::new(Some(face.clone())),
                fontEmSize: run.em,
                glyphCount: n as u32,
                glyphIndices: indices.as_ptr(),
                glyphAdvances: advances.as_ptr(),
                glyphOffsets: offsets.as_ptr(),
                isSideways: windows::core::BOOL(0),
                bidiLevel: 0,
            };
            let baseline = Vector2 {
                X: pen_x,
                Y: origin.y,
            };
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); `dgr` points into the scratch `indices` / `advances` /
            // `offsets` vectors, held in `s` and not touched until the call returns
            unsafe {
                if !self.draw_color_glyph_run(&dgr, pen_x, origin.y, color) {
                    self.rt.DrawGlyphRun(
                        baseline,
                        &dgr,
                        &self.brush,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                // release the AddRef from `face.clone()`
                let _ = std::mem::ManuallyDrop::into_inner(dgr.fontFace);
            }
            pen_x += width;
        }
        self.glyph_scratch = s;
    }

    fn draw_image(&mut self, dst: Rect, image: ImageHandle, opacity: f32, tile: bool) {
        let Some(bmp) = self.image_bitmap(&image) else {
            return; // upload failed - draw nothing rather than a wrong image
        };
        if tile {
            // A bitmap brush with WRAP/WRAP tiles the image at its native
            // size - CSS's own default `background-repeat: repeat`. The
            // brush transform anchors the tiling at `dst`'s top-left
            // (`background-position: 0 0`, also the default). Neither
            // `-size` nor a non-default `-position`/`-repeat` is modelled
            // yet (ADR-0042; see `rwg-paint`).
            let bmp_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_WRAP,
                extendModeY: D2D1_EXTEND_MODE_WRAP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            };
            let brush_props = D2D1_BRUSH_PROPERTIES {
                opacity,
                transform: mat(Affine::translate(dst.x, dst.y)),
            };
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            unsafe {
                let brush =
                    match self
                        .rt
                        .CreateBitmapBrush(&bmp, Some(&bmp_props), Some(&brush_props))
                    {
                        Ok(b) => b,
                        Err(e) => {
                            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                                rwg_diagnostics::DiagnosticLevel::Error,
                                "win.render",
                                format!("CreateBitmapBrush failed: {e}"),
                            ));
                            return;
                        }
                    };
                self.rt.FillRectangle(&rectf(dst), &brush);
            }
        } else {
            // `<img>`'s default `object-fit: fill`: stretch the whole bitmap
            // to exactly cover `dst`, distorting the aspect ratio if `dst`'s
            // doesn't match the image's - same as every browser's default.
            // `object-fit: contain`/`cover`/`none` aren't modelled yet.
            let dst_rect = rectf(dst);
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            unsafe {
                self.rt.DrawBitmap(
                    &bmp,
                    Some(&dst_rect as *const _),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }

    fn push_clip_rect(&mut self, rect: Rect, corners: Corners) {
        if corners.is_zero() {
            // fast path - a plain rectangle clip
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); recorded on `layer_stack`, popped in `pop_clip`
            unsafe {
                self.rt
                    .PushAxisAlignedClip(&rectf(rect), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE)
            };
            self.layer_stack.push(Frame::AxisClip);
        } else {
            // rounded `overflow:hidden` / scroll frame - a layer masked to the
            // rounded-rect geometry so content is clipped at the corners.
            let mask = self.rounded_geometry(rect, corners);
            self.push_layer(1.0, Some(mask));
        }
    }
    fn pop_clip(&mut self) {
        match self.layer_stack.pop() {
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); `layer_stack` says this frame was pushed with
            // PushAxisAlignedClip
            Some(Frame::AxisClip) => unsafe { self.rt.PopAxisAlignedClip() },
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); `layer_stack` says this frame was pushed with PushLayer
            Some(Frame::Layer) => unsafe { self.rt.PopLayer() },
            None => {}
        }
    }

    fn push_opacity(&mut self, opacity: f32) {
        self.push_layer(opacity.clamp(0.0, 1.0), None);
    }
    fn pop_opacity(&mut self) {
        if let Some(Frame::Layer) = self.layer_stack.pop() {
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); `layer_stack` says this frame was pushed with PushLayer
            unsafe { self.rt.PopLayer() }
        }
    }

    fn push_transform(&mut self, m: Affine) {
        self.transform_stack.push(m);
        self.apply_transform();
    }
    fn pop_transform(&mut self) {
        self.transform_stack.pop();
        self.apply_transform();
    }
}
