// Fixed-signature wrappers around variadic libvips calls, so Rust binds plain C functions.
#include "vips.h"
#include <string.h>

int tm_init(void) {
  if (VIPS_INIT("tiamat"))
    return 1;
  // Tiamat's workers provide parallelism; the operation cache is useless here.
  vips_concurrency_set(1);
  vips_cache_set_max(0);
  vips_cache_set_max_mem(0);
  vips_cache_set_max_files(0);
  return 0;
}

static void free_buf(VipsImage *image, gpointer data) { free(data); }

// tm_load owns buf. The loader is chosen from the sniffed type, never guessed.
int tm_load(int type, void *buf, size_t len, int shrink, double scale, int page, int n, VipsImage **out) {
  int r = 1;
  *out = NULL;
  switch (type) {
  case TM_JPEG:
    r = vips_jpegload_buffer(buf, len, out, "shrink", shrink, NULL);
    break;
  case TM_PNG:
    r = vips_pngload_buffer(buf, len, out, NULL);
    break;
  case TM_WEBP:
    r = vips_webpload_buffer(buf, len, out, "n", n, "scale", scale, NULL);
    break;
  case TM_GIF:
    r = vips_gifload_buffer(buf, len, out, "n", n, NULL);
    break;
  case TM_AVIF:
  case TM_HEIC:
    r = vips_heifload_buffer(buf, len, out, NULL);
    break;
  case TM_JXL:
    r = vips_jxlload_buffer(buf, len, out, NULL);
    break;
  case TM_SVG:
    r = vips_svgload_buffer(buf, len, out, "scale", scale, NULL);
    break;
  case TM_PDF:
    r = vips_pdfload_buffer(buf, len, out, "page", page, "n", 1, "scale", scale, NULL);
    break;
  case TM_TIFF:
    r = vips_tiffload_buffer(buf, len, out, NULL);
    break;
  case TM_PSD:
  case TM_BMP:
  case TM_ICO:
    r = vips_magickload_buffer(buf, len, out, NULL);
    break;
  default:
    vips_error("tiamat", "unsupported type %d", type);
  }
  if (r) {
    free(buf);
    return r;
  }
  g_signal_connect(*out, "postclose", G_CALLBACK(free_buf), buf);
  return 0;
}

// Accessors for bindings that do not see the VipsImage struct (Rust).
int tm_width(VipsImage *in) { return in->Xsize; }
int tm_height(VipsImage *in) { return in->Ysize; }
int tm_bands(VipsImage *in) { return in->Bands; }
void tm_ref(VipsImage *in) { g_object_ref(in); }
void tm_unref(VipsImage *in) { g_object_unref(in); }

// The Rust binding hardcodes these enum values.
_Static_assert(VIPS_BLEND_MODE_OVER == 2, "VIPS_BLEND_MODE_OVER");
_Static_assert(VIPS_BLEND_MODE_DEST_IN == 8, "VIPS_BLEND_MODE_DEST_IN");
_Static_assert(VIPS_FOREIGN_KEEP_NONE == 0, "VIPS_FOREIGN_KEEP_NONE");
_Static_assert(VIPS_FOREIGN_KEEP_EXIF == 1, "VIPS_FOREIGN_KEEP_EXIF");
_Static_assert(VIPS_FOREIGN_KEEP_XMP == 2, "VIPS_FOREIGN_KEEP_XMP");
_Static_assert(VIPS_FOREIGN_KEEP_ICC == 8, "VIPS_FOREIGN_KEEP_ICC");
_Static_assert(VIPS_FOREIGN_KEEP_ALL == 31, "VIPS_FOREIGN_KEEP_ALL");

int tm_has_alpha(VipsImage *in) { return vips_image_hasalpha(in); }
int tm_n_pages(VipsImage *in) { return vips_image_get_n_pages(in); }
int tm_page_height(VipsImage *in) { return vips_image_get_page_height(in); }
int tm_orientation(VipsImage *in) { return vips_image_get_orientation(in); }

int tm_get_int(VipsImage *in, const char *name, int def) {
  int v;
  if (vips_image_get_typeof(in, name) && !vips_image_get_int(in, name, &v))
    return v;
  return def;
}

void tm_set_int(VipsImage *in, const char *name, int v) { vips_image_set_int(in, name, v); }

int tm_get_delays(VipsImage *in, int **out, int *n) {
  *out = NULL;
  *n = 0;
  if (!vips_image_get_typeof(in, "delay"))
    return 0;
  return vips_image_get_array_int(in, "delay", out, n);
}

void tm_set_delays(VipsImage *in, int *delays, int n) { vips_image_set_array_int(in, "delay", delays, n); }

int tm_get_string(VipsImage *in, const char *name, const char **out) {
  *out = NULL;
  if (!vips_image_get_typeof(in, name))
    return 1;
  return vips_image_get_string(in, name, out);
}

int tm_copy(VipsImage *in, VipsImage **out) { return vips_copy(in, out, NULL); }

int tm_resize(VipsImage *in, VipsImage **out, double hscale, double vscale) {
  return vips_resize(in, out, hscale, "vscale", vscale, "kernel", VIPS_KERNEL_LANCZOS3, NULL);
}

int tm_extract(VipsImage *in, VipsImage **out, int left, int top, int width, int height) {
  return vips_extract_area(in, out, left, top, width, height, NULL);
}

int tm_smartcrop(VipsImage *in, VipsImage **out, int width, int height, int *x, int *y) {
  *x = 0;
  *y = 0;
  return vips_smartcrop(in, out, width, height, "interesting", VIPS_INTERESTING_ATTENTION,
                        "attention_x", x, "attention_y", y, NULL);
}

int tm_autorot(VipsImage *in, VipsImage **out) { return vips_autorot(in, out, NULL); }

int tm_rot(VipsImage *in, VipsImage **out, int angle) {
  VipsAngle a = VIPS_ANGLE_D0;
  switch (angle) {
  case 90: a = VIPS_ANGLE_D90; break;
  case 180: a = VIPS_ANGLE_D180; break;
  case 270: a = VIPS_ANGLE_D270; break;
  }
  return vips_rot(in, out, a, NULL);
}

int tm_flip(VipsImage *in, VipsImage **out, int horizontal) {
  return vips_flip(in, out, horizontal ? VIPS_DIRECTION_HORIZONTAL : VIPS_DIRECTION_VERTICAL, NULL);
}

int tm_find_trim(VipsImage *in, double threshold, int *left, int *top, int *width, int *height) {
  return vips_find_trim(in, left, top, width, height, "threshold", threshold, NULL);
}

static VipsArrayDouble *bg_array(VipsImage *in, double r, double g, double b, double a, int with_alpha) {
  double v[4];
  int n;
  if (in->Bands <= 2) {
    v[0] = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    v[1] = a;
    n = with_alpha ? in->Bands : 1;
  } else {
    v[0] = r;
    v[1] = g;
    v[2] = b;
    v[3] = a;
    n = with_alpha ? VIPS_MIN(in->Bands, 4) : 3;
  }
  return vips_array_double_new(v, n);
}

int tm_embed(VipsImage *in, VipsImage **out, int x, int y, int width, int height, double r, double g, double b, double a) {
  VipsArrayDouble *bg = bg_array(in, r, g, b, a, 1);
  int res = vips_embed(in, out, x, y, width, height, "extend", VIPS_EXTEND_BACKGROUND, "background", bg, NULL);
  vips_area_unref(VIPS_AREA(bg));
  return res;
}

int tm_flatten(VipsImage *in, VipsImage **out, double r, double g, double b) {
  VipsArrayDouble *bg = bg_array(in, r, g, b, 255, 0);
  int res = vips_flatten(in, out, "background", bg, NULL);
  vips_area_unref(VIPS_AREA(bg));
  return res;
}

int tm_ensure_alpha(VipsImage *in, VipsImage **out) {
  if (vips_image_hasalpha(in))
    return vips_copy(in, out, NULL);
  return vips_bandjoin_const1(in, out, 255, NULL);
}

int tm_drop_alpha(VipsImage *in, VipsImage **out) {
  if (!vips_image_hasalpha(in))
    return vips_copy(in, out, NULL);
  return vips_extract_band(in, out, 0, "n", in->Bands - 1, NULL);
}

int tm_blur(VipsImage *in, VipsImage **out, double sigma) { return vips_gaussblur(in, out, sigma, NULL); }

int tm_sharpen(VipsImage *in, VipsImage **out, double sigma) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 1);
  // sharpen works in LabS; convert back so later steps see sRGB again.
  int r = vips_sharpen(in, &t[0], "sigma", sigma, NULL) ||
          vips_colourspace(t[0], out, VIPS_INTERPRETATION_sRGB, NULL);
  g_object_unref(base);
  return r;
}

int tm_pixelate(VipsImage *in, VipsImage **out, int size) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 1);
  int r = vips_shrink(in, &t[0], size, size, NULL) ||
          vips_resize(t[0], out, (double)in->Xsize / t[0]->Xsize, "vscale", (double)in->Ysize / t[0]->Ysize,
                      "kernel", VIPS_KERNEL_NEAREST, NULL);
  g_object_unref(base);
  return r;
}

// out = in*contrast + 128*(1-contrast) + brightness, alpha untouched.
int tm_brightness_contrast(VipsImage *in, VipsImage **out, double brightness, double contrast) {
  double a[4], b[4];
  int n = VIPS_MIN(in->Bands, 4);
  int alpha = vips_image_hasalpha(in);
  for (int i = 0; i < n; i++) {
    if (alpha && i == n - 1) {
      a[i] = 1;
      b[i] = 0;
    } else {
      a[i] = contrast;
      b[i] = 128 * (1 - contrast) + brightness;
    }
  }
  return vips_linear(in, out, a, b, n, "uchar", TRUE, NULL);
}

int tm_saturation(VipsImage *in, VipsImage **out, double sat) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 2);
  double a[4] = {1, sat, 1, 1}, b[4] = {0, 0, 0, 0};
  int r = vips_colourspace(in, &t[0], VIPS_INTERPRETATION_LCH, NULL) ||
          vips_linear(t[0], &t[1], a, b, VIPS_MIN(t[0]->Bands, 4), NULL) ||
          vips_colourspace(t[1], out, VIPS_INTERPRETATION_sRGB, NULL);
  g_object_unref(base);
  return r;
}

int tm_grayscale(VipsImage *in, VipsImage **out) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 1);
  int r = vips_colourspace(in, &t[0], VIPS_INTERPRETATION_B_W, NULL) ||
          vips_colourspace(t[0], out, VIPS_INTERPRETATION_sRGB, NULL);
  g_object_unref(base);
  return r;
}

// Spots the IEC 61966-2.1 sRGB profile (device "IEC " / "sRGB" in
// the ICC header) that most cameras and editors embed. Converting it to sRGB is a no-op.
static int is_srgb_profile(VipsImage *in) {
  const void *data;
  size_t len;
  if (vips_image_get_blob(in, VIPS_META_ICC_NAME, &data, &len) || len < 128)
    return 0;
  const unsigned char *p = data;
  return !memcmp(p + 16, "RGB ", 4) && !memcmp(p + 48, "IEC sRGB", 8);
}

// Converts any input to 8-bit sRGB.
int tm_to_srgb(VipsImage *in, VipsImage **out) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 2);
  VipsImage *cur = in;
  int r = 0;

  if (vips_image_get_typeof(cur, VIPS_META_ICC_NAME) && !is_srgb_profile(cur)) {
    if (vips_icc_transform(cur, &t[0], "srgb", "embedded", TRUE, "intent", VIPS_INTENT_PERCEPTUAL, "depth", 8, NULL))
      vips_error_clear(); // broken profile: fall back to a plain conversion
    else
      cur = t[0];
  }
  if (vips_image_guess_interpretation(cur) != VIPS_INTERPRETATION_sRGB || cur->BandFmt != VIPS_FORMAT_UCHAR)
    r = vips_colourspace(cur, out, VIPS_INTERPRETATION_sRGB, NULL);
  else
    r = vips_copy(cur, out, NULL);
  g_object_unref(base);
  return r;
}

int tm_opacity(VipsImage *in, VipsImage **out, double opacity) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 1);
  double a[4] = {1, 1, 1, 1}, b[4] = {0, 0, 0, 0};
  int r = tm_ensure_alpha(in, &t[0]);
  if (!r) {
    int n = VIPS_MIN(t[0]->Bands, 4);
    a[n - 1] = opacity;
    r = vips_linear(t[0], out, a, b, n, "uchar", TRUE, NULL);
  }
  g_object_unref(base);
  return r;
}

int tm_composite(VipsImage *base, VipsImage *overlay, VipsImage **out, int x, int y, int mode) {
  return vips_composite2(base, overlay, out, (VipsBlendMode)mode, "x", x, "y", y, NULL);
}

// vips_rotate premultiplies by itself.
int tm_rotate(VipsImage *in, VipsImage **out, double angle) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 2);
  int r = tm_ensure_alpha(in, &t[0]) ||
          vips_rotate(t[0], &t[1], angle, NULL) ||
          vips_cast_uchar(t[1], out, NULL);
  g_object_unref(base);
  return r;
}

// Expects sRGB.
int tm_shadow(VipsImage *in, VipsImage **out, double sigma) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 8);
  int pad = (int)(3 * sigma + 1);
  int w = in->Xsize + 2 * pad, h = in->Ysize + 2 * pad;
  int r = tm_ensure_alpha(in, &t[0]) ||
          vips_embed(t[0], &t[1], pad, pad, w, h, NULL) ||
          vips_extract_band(t[1], &t[2], t[1]->Bands - 1, NULL) ||
          vips_gaussblur(t[2], &t[3], sigma, NULL) ||
          vips_black(&t[4], w, h, "bands", 3, NULL) ||
          vips_bandjoin2(t[4], t[3], &t[5], NULL) ||
          vips_copy(t[5], &t[6], "interpretation", VIPS_INTERPRETATION_sRGB, NULL) ||
          vips_composite2(t[6], t[1], &t[7], VIPS_BLEND_MODE_OVER, NULL) ||
          vips_cast_uchar(t[7], out, NULL);
  g_object_unref(base);
  return r;
}

int tm_copy_memory(VipsImage *in, VipsImage **out) {
  *out = vips_image_copy_memory(in);
  return *out == NULL;
}

int tm_replicate(VipsImage *in, VipsImage **out, int across, int down) {
  return vips_replicate(in, out, across, down, NULL);
}

int tm_text(VipsImage **out, const char *markup, const char *font, int dpi) {
  return vips_text(out, markup, "font", font, "dpi", dpi, "rgba", TRUE, NULL);
}

int tm_arrayjoin(VipsImage **in, int n, VipsImage **out) {
  return vips_arrayjoin(in, out, n, "across", 1, NULL);
}

int tm_gray_bytes(VipsImage *in, void **buf, size_t *len, int *w, int *h) {
  VipsImage *base = vips_image_new();
  VipsImage **t = (VipsImage **)vips_object_local_array(VIPS_OBJECT(base), 3);
  int r = vips_colourspace(in, &t[0], VIPS_INTERPRETATION_B_W, NULL) ||
          vips_extract_band(t[0], &t[1], 0, NULL) ||
          vips_cast_uchar(t[1], &t[2], NULL);
  if (!r) {
    *buf = vips_image_write_to_memory(t[2], len);
    *w = t[2]->Xsize;
    *h = t[2]->Ysize;
    r = *buf == NULL;
  }
  g_object_unref(base);
  return r;
}

int tm_rgb_bytes(VipsImage *in, void **buf, size_t *len) {
  *buf = vips_image_write_to_memory(in, len);
  return *buf == NULL;
}

static int is_copyright_field(const char *f) {
  return !strcmp(f, "exif-ifd0-Copyright") || !strcmp(f, "exif-ifd0-Artist");
}

// Removes metadata; keep_copyright keeps copyright/artist EXIF.
int tm_strip(VipsImage *in, VipsImage **out, int keep_copyright, int keep_icc) {
  if (vips_copy(in, out, NULL))
    return 1;
  gchar **fields = vips_image_get_fields(*out);
  for (int i = 0; fields[i]; i++) {
    const char *f = fields[i];
    if (!strcmp(f, VIPS_META_ICC_NAME)) {
      if (!keep_icc)
        vips_image_remove(*out, f);
      continue;
    }
    if (keep_copyright && is_copyright_field(f))
      continue;
    if (vips_isprefix("exif-", f) || !strcmp(f, VIPS_META_XMP_NAME) || !strcmp(f, VIPS_META_IPTC_NAME) ||
        !strcmp(f, VIPS_META_PHOTOSHOP_NAME) || !strcmp(f, VIPS_META_ORIENTATION) ||
        !strcmp(f, "gif-comment") || vips_isprefix("png-comment", f))
      vips_image_remove(*out, f);
  }
  g_strfreev(fields);
  return 0;
}

int tm_save(VipsImage *in, int type, void **buf, size_t *len, int quality, int keep, int opt1, int opt2) {
  *buf = NULL;
  *len = 0;
  switch (type) {
  case TM_JPEG:
    return vips_jpegsave_buffer(in, buf, len, "Q", quality, "interlace", opt1, "optimize_coding", TRUE,
                                "trellis_quant", TRUE, "overshoot_deringing", TRUE, "optimize_scans", TRUE,
                                "quant_table", 3, "keep", keep, NULL);
  case TM_PNG:
    return vips_pngsave_buffer(in, buf, len, "compression", 6, "palette", opt1, "keep", keep, NULL);
  case TM_WEBP:
    return vips_webpsave_buffer(in, buf, len, "Q", quality, "effort", opt1, "smart_subsample", opt2,
                                "keep", keep, NULL);
  case TM_AVIF:
    return vips_heifsave_buffer(in, buf, len, "Q", quality, "compression", VIPS_FOREIGN_HEIF_COMPRESSION_AV1,
                                "effort", VIPS_CLIP(0, 9 - opt1, 9), "bitdepth", 8, "keep", keep, NULL);
  case TM_JXL:
    return vips_jxlsave_buffer(in, buf, len, "Q", quality, "effort", 4, "keep", keep, NULL);
  case TM_GIF:
    // effort drives libimagequant, which dominates the cost of a GIF.
    return vips_gifsave_buffer(in, buf, len, "effort", VIPS_CLIP(1, opt1, 10), "dither", opt2 ? 1.0 : 0.0,
                               "keep", keep, NULL);
  }
  vips_error("tiamat", "cannot save type %d", type);
  return 1;
}

void tm_set_blob(VipsImage *in, const char *name, const void *data, size_t len) {
  vips_image_set_blob_copy(in, name, data, len);
}

void tm_set_kill(VipsImage *in) { vips_image_set_kill(in, TRUE); }
