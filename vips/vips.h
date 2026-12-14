#include <stdlib.h>
#include <vips/vips.h>

enum TmType {
  TM_JPEG = 1, TM_PNG, TM_WEBP, TM_GIF, TM_AVIF, TM_HEIC, TM_JXL, TM_SVG,
  TM_ICO, TM_BMP, TM_TIFF, TM_PDF, TM_PSD
};

int tm_init(void);
const char *tm_error(void);

int tm_load(int type, void *buf, size_t len, int shrink, double scale, int page, int n, VipsImage **out);

int tm_width(VipsImage *in);
int tm_height(VipsImage *in);
int tm_bands(VipsImage *in);
void tm_ref(VipsImage *in);
void tm_unref(VipsImage *in);
int tm_has_alpha(VipsImage *in);
int tm_n_pages(VipsImage *in);
int tm_page_height(VipsImage *in);
int tm_orientation(VipsImage *in);
int tm_get_int(VipsImage *in, const char *name, int def);
void tm_set_int(VipsImage *in, const char *name, int v);
int tm_get_delays(VipsImage *in, int **out, int *n);
void tm_set_delays(VipsImage *in, int *delays, int n);
int tm_get_string(VipsImage *in, const char *name, const char **out);
void tm_set_blob(VipsImage *in, const char *name, const void *data, size_t len);
void tm_set_kill(VipsImage *in);

int tm_copy(VipsImage *in, VipsImage **out);
int tm_resize(VipsImage *in, VipsImage **out, double hscale, double vscale);
int tm_extract(VipsImage *in, VipsImage **out, int left, int top, int width, int height);
int tm_smartcrop(VipsImage *in, VipsImage **out, int width, int height, int *x, int *y);
int tm_autorot(VipsImage *in, VipsImage **out);
int tm_rot(VipsImage *in, VipsImage **out, int angle);
int tm_flip(VipsImage *in, VipsImage **out, int horizontal);
int tm_find_trim(VipsImage *in, double threshold, int *left, int *top, int *width, int *height);
int tm_embed(VipsImage *in, VipsImage **out, int x, int y, int width, int height, double r, double g, double b, double a);
int tm_flatten(VipsImage *in, VipsImage **out, double r, double g, double b);
int tm_ensure_alpha(VipsImage *in, VipsImage **out);
int tm_drop_alpha(VipsImage *in, VipsImage **out);
int tm_blur(VipsImage *in, VipsImage **out, double sigma);
int tm_sharpen(VipsImage *in, VipsImage **out, double sigma);
int tm_pixelate(VipsImage *in, VipsImage **out, int size);
int tm_brightness_contrast(VipsImage *in, VipsImage **out, double brightness, double contrast);
int tm_saturation(VipsImage *in, VipsImage **out, double sat);
int tm_grayscale(VipsImage *in, VipsImage **out);
int tm_to_srgb(VipsImage *in, VipsImage **out);
int tm_opacity(VipsImage *in, VipsImage **out, double opacity);
int tm_composite(VipsImage *base, VipsImage *overlay, VipsImage **out, int x, int y, int mode);
int tm_rotate(VipsImage *in, VipsImage **out, double angle);
int tm_shadow(VipsImage *in, VipsImage **out, double sigma);
int tm_copy_memory(VipsImage *in, VipsImage **out);
int tm_replicate(VipsImage *in, VipsImage **out, int across, int down);
int tm_text(VipsImage **out, const char *markup, const char *font, int dpi);
int tm_arrayjoin(VipsImage **in, int n, VipsImage **out);
int tm_gray_bytes(VipsImage *in, void **buf, size_t *len, int *w, int *h);
int tm_rgb_bytes(VipsImage *in, void **buf, size_t *len);
int tm_strip(VipsImage *in, VipsImage **out, int keep_copyright, int keep_icc);

int tm_save(VipsImage *in, int type, void **buf, size_t *len, int quality, int keep, int opt1, int opt2);
