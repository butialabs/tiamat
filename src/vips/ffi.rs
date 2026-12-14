//! Raw declarations for the C shim in vips/vips.c and the few libvips/glib calls used directly.

use libc::{c_char, c_double, c_int, c_void, size_t};

#[repr(C)]
pub struct VipsImage {
    _private: [u8; 0],
}

// enum TmType in vips.h
pub const TM_JPEG: c_int = 1;
pub const TM_PNG: c_int = 2;
pub const TM_WEBP: c_int = 3;
pub const TM_GIF: c_int = 4;
pub const TM_AVIF: c_int = 5;
pub const TM_HEIC: c_int = 6;
pub const TM_JXL: c_int = 7;
pub const TM_SVG: c_int = 8;
pub const TM_ICO: c_int = 9;
pub const TM_BMP: c_int = 10;
pub const TM_TIFF: c_int = 11;
pub const TM_PDF: c_int = 12;
pub const TM_PSD: c_int = 13;

type Img = *mut VipsImage;
type Out = *mut *mut VipsImage;

unsafe extern "C" {
    pub fn tm_init() -> c_int;
    pub fn vips_version_string() -> *const c_char;
    pub fn vips_error_buffer() -> *const c_char;
    pub fn vips_error_clear();
    pub fn g_free(p: *mut c_void);

    pub fn tm_load(
        t: c_int,
        buf: *mut c_void,
        len: size_t,
        shrink: c_int,
        scale: c_double,
        page: c_int,
        n: c_int,
        out: Out,
    ) -> c_int;

    pub fn tm_width(i: Img) -> c_int;
    pub fn tm_height(i: Img) -> c_int;
    pub fn tm_bands(i: Img) -> c_int;
    pub fn tm_ref(i: Img);
    pub fn tm_unref(i: Img);
    pub fn tm_has_alpha(i: Img) -> c_int;
    pub fn tm_n_pages(i: Img) -> c_int;
    pub fn tm_page_height(i: Img) -> c_int;
    pub fn tm_orientation(i: Img) -> c_int;
    pub fn tm_get_int(i: Img, name: *const c_char, def: c_int) -> c_int;
    pub fn tm_set_int(i: Img, name: *const c_char, v: c_int);
    pub fn tm_get_delays(i: Img, out: *mut *mut c_int, n: *mut c_int) -> c_int;
    pub fn tm_set_delays(i: Img, delays: *mut c_int, n: c_int);
    pub fn tm_get_string(i: Img, name: *const c_char, out: *mut *const c_char) -> c_int;
    pub fn tm_set_blob(i: Img, name: *const c_char, data: *const c_void, len: size_t);
    pub fn tm_set_kill(i: Img);

    pub fn tm_copy(i: Img, out: Out) -> c_int;
    pub fn tm_resize(i: Img, out: Out, h: c_double, v: c_double) -> c_int;
    pub fn tm_extract(i: Img, out: Out, l: c_int, t: c_int, w: c_int, h: c_int) -> c_int;
    pub fn tm_smartcrop(
        i: Img,
        out: Out,
        w: c_int,
        h: c_int,
        x: *mut c_int,
        y: *mut c_int,
    ) -> c_int;
    pub fn tm_autorot(i: Img, out: Out) -> c_int;
    pub fn tm_rot(i: Img, out: Out, angle: c_int) -> c_int;
    pub fn tm_flip(i: Img, out: Out, horizontal: c_int) -> c_int;
    pub fn tm_find_trim(
        i: Img,
        threshold: c_double,
        l: *mut c_int,
        t: *mut c_int,
        w: *mut c_int,
        h: *mut c_int,
    ) -> c_int;
    #[allow(clippy::too_many_arguments)]
    pub fn tm_embed(
        i: Img,
        out: Out,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        r: c_double,
        g: c_double,
        b: c_double,
        a: c_double,
    ) -> c_int;
    pub fn tm_flatten(i: Img, out: Out, r: c_double, g: c_double, b: c_double) -> c_int;
    pub fn tm_ensure_alpha(i: Img, out: Out) -> c_int;
    pub fn tm_drop_alpha(i: Img, out: Out) -> c_int;
    pub fn tm_blur(i: Img, out: Out, sigma: c_double) -> c_int;
    pub fn tm_sharpen(i: Img, out: Out, sigma: c_double) -> c_int;
    pub fn tm_pixelate(i: Img, out: Out, size: c_int) -> c_int;
    pub fn tm_brightness_contrast(i: Img, out: Out, b: c_double, c: c_double) -> c_int;
    pub fn tm_saturation(i: Img, out: Out, s: c_double) -> c_int;
    pub fn tm_grayscale(i: Img, out: Out) -> c_int;
    pub fn tm_to_srgb(i: Img, out: Out) -> c_int;
    pub fn tm_opacity(i: Img, out: Out, o: c_double) -> c_int;
    pub fn tm_composite(
        base: Img,
        overlay: Img,
        out: Out,
        x: c_int,
        y: c_int,
        mode: c_int,
    ) -> c_int;
    pub fn tm_rotate(i: Img, out: Out, angle: c_double) -> c_int;
    pub fn tm_shadow(i: Img, out: Out, sigma: c_double) -> c_int;
    pub fn tm_copy_memory(i: Img, out: Out) -> c_int;
    pub fn tm_replicate(i: Img, out: Out, across: c_int, down: c_int) -> c_int;
    pub fn tm_text(out: Out, markup: *const c_char, font: *const c_char, dpi: c_int) -> c_int;
    pub fn tm_arrayjoin(i: *mut Img, n: c_int, out: Out) -> c_int;
    pub fn tm_gray_bytes(
        i: Img,
        buf: *mut *mut c_void,
        len: *mut size_t,
        w: *mut c_int,
        h: *mut c_int,
    ) -> c_int;
    pub fn tm_rgb_bytes(i: Img, buf: *mut *mut c_void, len: *mut size_t) -> c_int;
    pub fn tm_strip(i: Img, out: Out, keep_copyright: c_int, keep_icc: c_int) -> c_int;
    #[allow(clippy::too_many_arguments)]
    pub fn tm_save(
        i: Img,
        t: c_int,
        buf: *mut *mut c_void,
        len: *mut size_t,
        quality: c_int,
        keep: c_int,
        opt1: c_int,
        opt2: c_int,
    ) -> c_int;
}
