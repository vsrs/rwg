// Keep native object layouts and platform-specific FT_Long inside C.
#include <stdlib.h>
#include <string.h>
#include <fontconfig/fontconfig.h>
#include <hb-ft.h>

typedef struct {
    FT_Library library;
    FT_Face ft;
    hb_font_t *hb;
    hb_buffer_t *buffer;
    float ratio;
    int shaped_px64;
} Face;

void rw_close(Face *f) {
    if (f->buffer) hb_buffer_destroy(f->buffer);
    if (f->hb) hb_font_destroy(f->hb);
    if (f->ft) FT_Done_Face(f->ft);
    if (f->library) FT_Done_FreeType(f->library);
    free(f);
}

static int match(FT_Library lib, FT_Face *face, const char *family,
                 int weight, int italic, unsigned cp) {
    FcPattern *p = FcPatternCreate();
    if (!p) return 0;
    // The Rust side supplies an ordered list with an empty terminator.
    while (*family) {
        FcPatternAddString(p, FC_FAMILY, (const FcChar8 *)family);
        family += strlen(family) + 1;
    }
    FcPatternAddInteger(p, FC_WEIGHT, FcWeightFromOpenType(weight));
    FcPatternAddInteger(p, FC_SLANT, italic ? FC_SLANT_ITALIC : FC_SLANT_ROMAN);
    if (cp) {
        FcCharSet *set = FcCharSetCreate();
        FcCharSetAddChar(set, cp);
        FcPatternAddCharSet(p, FC_CHARSET, set);
        FcCharSetDestroy(set);
    } else {
        FcPatternAddBool(p, FC_SCALABLE, FcTrue);
    }
    FcConfigSubstitute(NULL, p, FcMatchPattern);
    FcDefaultSubstitute(p);
    FcResult result;
    FcPattern *m = FcFontMatch(NULL, p, &result);
    FcPatternDestroy(p);
    if (!m) return 0;
    FcChar8 *file;
    int index = 0;
    FcPatternGetInteger(m, FC_INDEX, 0, &index);
    int ok = FcPatternGetString(m, FC_FILE, 0, &file) == FcResultMatch &&
             !FT_New_Face(lib, (const char *)file, index, face);
    FcPatternDestroy(m);
    return ok;
}

void rw_add_fonts(const char *dir) {
    FcConfigAppFontAddDir(FcConfigGetCurrent(), (const FcChar8 *)dir);
}

unsigned rw_script(unsigned cp) {
    hb_script_t s = hb_unicode_script(hb_unicode_funcs_get_default(), cp);
    return s == HB_SCRIPT_COMMON || s == HB_SCRIPT_INHERITED ||
           s == HB_SCRIPT_UNKNOWN ? 0 : (unsigned)s;
}

int rw_has(Face *f, unsigned cp) {
    return FT_Get_Char_Index(f->ft, cp) != 0;
}

Face *rw_open(const char *family, const char *path, int weight, int italic, unsigned cp) {
    Face *f = calloc(1, sizeof(Face));
    if (!f) return NULL;
    if (FT_Init_FreeType(&f->library) ||
        (path ? FT_New_Face(f->library, path, 0, &f->ft) :
                !match(f->library, &f->ft, family, weight, italic, cp))) {
        rw_close(f);
        return NULL;
    }
    f->hb = hb_ft_font_create_referenced(f->ft);
    f->buffer = hb_buffer_create();
    hb_ft_font_set_load_flags(f->hb, FT_IS_SCALABLE(f->ft) ?
                              FT_LOAD_NO_HINTING | FT_LOAD_NO_BITMAP : FT_LOAD_DEFAULT);
    return f;
}

static float height(FT_Face f, char c) {
    if (FT_Load_Char(f, c, FT_LOAD_NO_SCALE)) return 0;
    return f->glyph->metrics.horiBearingY;
}

void rw_metrics(Face *f, float *out) {
    FT_Face a = f->ft;
    float em = a->units_per_EM ? a->units_per_EM : 1;
    out[0] = a->ascender / em;
    out[1] = -a->descender / em;
    out[2] = (a->height - a->ascender + a->descender) / em;
    out[3] = height(a, 'x') / em;
    out[4] = height(a, 'H') / em;
}

static int set_size(Face *f, int px64) {
    // Bitmap requests share the FT face. Even a failed size change
    // invalidates the last size synchronized with HarfBuzz.
    f->shaped_px64 = 0;
    f->ratio = 1;
    if (FT_IS_SCALABLE(f->ft)) return FT_Set_Char_Size(f->ft, 0, px64, 72, 72);
    if (FT_Select_Size(f->ft, 0) || !f->ft->size->metrics.y_ppem) return 1;
    f->ratio = px64 / (64.0f * f->ft->size->metrics.y_ppem);
    return 0;
}

unsigned rw_shape(Face *f, int px64, const char *text, int len, int rtl) {
    // Repeating hb_ft_font_changed discards cached glyph advances.
    // Zero is reserved for a new or invalidated face (px64 >= 1).
    if (f->shaped_px64 != px64 || !px64) {
        if (set_size(f, px64)) return 0;
        hb_ft_font_changed(f->hb);
        f->shaped_px64 = px64;
    }
    hb_buffer_reset(f->buffer);
    hb_buffer_add_utf8(f->buffer, text, len, 0, len);
    hb_buffer_set_direction(f->buffer, rtl ? HB_DIRECTION_RTL : HB_DIRECTION_LTR);
    hb_buffer_guess_segment_properties(f->buffer);
    hb_shape(f->hb, f->buffer, NULL, 0);
    return hb_buffer_get_length(f->buffer);
}

typedef struct { unsigned id, cluster; int advance, dx, dy; } Item;
void rw_items(Face *f, Item *out, unsigned count) {
    hb_glyph_info_t *info = hb_buffer_get_glyph_infos(f->buffer, NULL);
    hb_glyph_position_t *pos = hb_buffer_get_glyph_positions(f->buffer, NULL);
    for (unsigned i = 0; i < count; ++i) {
        out[i] = (Item){info[i].codepoint, info[i].cluster,
                       pos[i].x_advance*f->ratio, pos[i].x_offset*f->ratio,
                       pos[i].y_offset*f->ratio};
    }
}

const unsigned char *rw_bitmap(Face *f, int px64, unsigned id, int *out) {
    if (set_size(f, px64) ||
        FT_Load_Glyph(f->ft, id, FT_LOAD_RENDER | FT_LOAD_COLOR | FT_LOAD_TARGET_LIGHT))
        return NULL;
    FT_GlyphSlot s = f->ft->glyph;
    FT_Bitmap b = s->bitmap;
    int channels = b.pixel_mode == FT_PIXEL_MODE_BGRA ? 4 : 1;
    if ((channels == 1 && b.pixel_mode != FT_PIXEL_MODE_GRAY) ||
        b.pitch < (int)b.width * channels) return NULL;
    out[0] = s->bitmap_left;
    out[1] = s->bitmap_top;
    out[2] = b.width;
    out[3] = b.rows;
    out[4] = b.pitch;
    out[5] = channels;
    out[6] = FT_IS_SCALABLE(f->ft) ? px64 : f->ft->size->metrics.y_ppem * 64;
    return b.buffer ? b.buffer : (const unsigned char *)"";
}
