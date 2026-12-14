//! Minimal libvips binding over the C shim. Methods replace the receiver's image in place.

mod ffi;

use std::ffi::{CStr, CString};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

use libc::{c_int, c_void, size_t};

use crate::imagetype::Type;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

static INIT: OnceLock<std::result::Result<(), String>> = OnceLock::new();

/// Starts libvips once per process.
pub fn init() -> Result<()> {
    INIT.get_or_init(|| {
        // SAFETY: tm_init has no preconditions; OnceLock serialises the call.
        if unsafe { ffi::tm_init() } != 0 {
            Err(format!("vips init: {}", last_error().0))
        } else {
            Ok(())
        }
    })
    .clone()
    .map_err(Error)
}

pub fn version() -> String {
    // SAFETY: returns a static string.
    unsafe { CStr::from_ptr(ffi::vips_version_string()) }
        .to_string_lossy()
        .into_owned()
}

fn last_error() -> Error {
    // SAFETY: the error buffer is a NUL-terminated per-thread string owned by libvips.
    let msg = unsafe {
        let m = CStr::from_ptr(ffi::vips_error_buffer())
            .to_string_lossy()
            .trim()
            .to_owned();
        ffi::vips_error_clear();
        m
    };
    Error(if msg.is_empty() {
        "unknown libvips error".into()
    } else {
        msg
    })
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("NUL removed")
}

fn ctype(t: Type) -> Option<c_int> {
    Some(match t {
        Type::Jpeg => ffi::TM_JPEG,
        Type::Png => ffi::TM_PNG,
        Type::WebP => ffi::TM_WEBP,
        Type::Gif => ffi::TM_GIF,
        Type::Avif => ffi::TM_AVIF,
        Type::Heic => ffi::TM_HEIC,
        Type::Jxl => ffi::TM_JXL,
        Type::Svg => ffi::TM_SVG,
        Type::Ico => ffi::TM_ICO,
        Type::Bmp => ffi::TM_BMP,
        Type::Tiff => ffi::TM_TIFF,
        Type::Pdf => ffi::TM_PDF,
        Type::Psd => ffi::TM_PSD,
        _ => return None,
    })
}

/// Copies a glib-allocated buffer into a Vec and frees it.
///
/// # Safety
/// `buf` must be NULL or a g_malloc'd buffer of `len` bytes that the caller owns.
unsafe fn take_gbuf(buf: *mut c_void, len: size_t) -> Vec<u8> {
    if buf.is_null() {
        return Vec::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        let v = std::slice::from_raw_parts(buf as *const u8, len).to_vec();
        ffi::g_free(buf);
        v
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LoadOptions {
    /// JPEG shrink-on-load: 1, 2, 4, 8.
    pub shrink: i32,
    /// WebP/SVG/PDF render scale.
    pub scale: f64,
    /// PDF page, 0-based.
    pub page: i32,
    /// Pages to load for animations (-1 = all).
    pub n: i32,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            shrink: 1,
            scale: 1.0,
            page: 0,
            n: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendMode {
    Over = 2,
    DestIn = 8,
}

/// Keep flags for [`Image::save`], mirroring VipsForeignKeep.
pub mod keep {
    pub const NONE: i32 = 0;
    pub const EXIF: i32 = 1;
    pub const XMP: i32 = 2;
    pub const ICC: i32 = 8;
    pub const ALL: i32 = 31;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SaveOptions {
    pub quality: i32,
    pub keep: i32,
    /// JPEG
    pub progressive: bool,
    /// PNG
    pub palette: bool,
    /// WebP
    pub effort: i32,
    /// WebP smart subsampling
    pub subsample: bool,
    /// AVIF
    pub speed: i32,
    /// GIF quantisation, 1 fast .. 10 best
    pub gif_effort: i32,
    /// GIF error diffusion
    pub gif_dither: bool,
}

/// An owned reference to a libvips image.
pub struct Image {
    p: NonNull<ffi::VipsImage>,
}

// SAFETY: VipsImage reference counting is atomic and an Image is only used by one thread at a
// time (&mut for changes); libvips allows images to move between threads.
unsafe impl Send for Image {}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: we own one reference.
        unsafe { ffi::tm_unref(self.p.as_ptr()) }
    }
}

macro_rules! op {
    ($(#[$m:meta])* $name:ident ( $($arg:ident : $ty:ty),* ) => $f:ident ( $($carg:expr),* )) => {
        $(#[$m])*
        pub fn $name(&mut self $(, $arg: $ty)*) -> Result<()> {
            let mut out = ptr::null_mut();
            // SAFETY: self.p is valid; out receives a new reference on success.
            let r = unsafe { ffi::$f(self.p.as_ptr(), &mut out $(, $carg)*) };
            self.swap(r, out)
        }
    };
}

impl Image {
    fn wrap(r: c_int, out: *mut ffi::VipsImage) -> Result<Image> {
        match NonNull::new(out) {
            Some(p) if r == 0 => Ok(Image { p }),
            _ => Err(last_error()),
        }
    }

    fn swap(&mut self, r: c_int, out: *mut ffi::VipsImage) -> Result<()> {
        let new = Image::wrap(r, out)?;
        *self = new; // drops the old reference
        Ok(())
    }

    fn raw(&self) -> *mut ffi::VipsImage {
        self.p.as_ptr()
    }

    /// Decodes a copy of `data` with the loader for `t`.
    pub fn load(t: Type, data: &[u8], o: LoadOptions) -> Result<Image> {
        let ct = ctype(t).ok_or_else(|| Error(format!("unsupported source type {t}")))?;
        if data.is_empty() {
            return Err(Error("empty source".into()));
        }
        // SAFETY: tm_load takes ownership of a malloc'd buffer and frees it with free().
        unsafe {
            let buf = libc::malloc(data.len());
            if buf.is_null() {
                return Err(Error("out of memory".into()));
            }
            ptr::copy_nonoverlapping(data.as_ptr(), buf as *mut u8, data.len());
            let mut out = ptr::null_mut();
            let r = ffi::tm_load(
                ct,
                buf,
                data.len(),
                o.shrink.max(1),
                if o.scale > 0.0 { o.scale } else { 1.0 },
                o.page,
                if o.n == 0 { 1 } else { o.n },
                &mut out,
            );
            Image::wrap(r, out)
        }
    }

    /// An independent handle (a cheap vips_copy sharing pixels).
    pub fn try_clone(&self) -> Result<Image> {
        let mut out = ptr::null_mut();
        // SAFETY: self.p is valid.
        let r = unsafe { ffi::tm_copy(self.raw(), &mut out) };
        Image::wrap(r, out)
    }

    pub fn width(&self) -> i32 {
        unsafe { ffi::tm_width(self.raw()) }
    }
    pub fn height(&self) -> i32 {
        unsafe { ffi::tm_height(self.raw()) }
    }
    pub fn bands(&self) -> i32 {
        unsafe { ffi::tm_bands(self.raw()) }
    }
    pub fn has_alpha(&self) -> bool {
        unsafe { ffi::tm_has_alpha(self.raw()) != 0 }
    }
    pub fn pages(&self) -> i32 {
        unsafe { ffi::tm_n_pages(self.raw()) }
    }
    pub fn page_height(&self) -> i32 {
        unsafe { ffi::tm_page_height(self.raw()) }
    }
    pub fn orientation(&self) -> i32 {
        unsafe { ffi::tm_orientation(self.raw()) }
    }

    pub fn get_int(&self, name: &str, def: i32) -> i32 {
        let n = cstr(name);
        unsafe { ffi::tm_get_int(self.raw(), n.as_ptr(), def) }
    }

    /// Sets metadata. Call it only on an image you own (e.g. after try_clone).
    pub fn set_int(&mut self, name: &str, v: i32) {
        let n = cstr(name);
        unsafe { ffi::tm_set_int(self.raw(), n.as_ptr(), v) }
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let n = cstr(name);
        let mut out = ptr::null();
        // SAFETY: out points into the image's metadata and is copied before returning.
        unsafe {
            if ffi::tm_get_string(self.raw(), n.as_ptr(), &mut out) != 0 || out.is_null() {
                ffi::vips_error_clear();
                return None;
            }
            Some(CStr::from_ptr(out).to_string_lossy().into_owned())
        }
    }

    /// Attaches binary metadata (e.g. "xmp-data"), copying data.
    pub fn set_blob(&mut self, name: &str, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let n = cstr(name);
        unsafe {
            ffi::tm_set_blob(
                self.raw(),
                n.as_ptr(),
                data.as_ptr() as *const c_void,
                data.len(),
            )
        }
    }

    pub fn delays(&self) -> Vec<i32> {
        let mut arr = ptr::null_mut();
        let mut n = 0;
        // SAFETY: arr is borrowed from the image's metadata.
        unsafe {
            if ffi::tm_get_delays(self.raw(), &mut arr, &mut n) != 0 || n == 0 || arr.is_null() {
                ffi::vips_error_clear();
                return Vec::new();
            }
            std::slice::from_raw_parts(arr, n as usize).to_vec()
        }
    }

    pub fn set_delays(&mut self, d: &[i32]) {
        if d.is_empty() {
            return;
        }
        let mut v = d.to_vec();
        unsafe { ffi::tm_set_delays(self.raw(), v.as_mut_ptr(), v.len() as c_int) }
    }

    op!(resize(hscale: f64, vscale: f64) => tm_resize(hscale, vscale));
    op!(extract(left: i32, top: i32, width: i32, height: i32) => tm_extract(left, top, width, height));
    op!(auto_rotate() => tm_autorot());
    op!(rotate(angle: i32) => tm_rot(angle));
    op!(flip(horizontal: bool) => tm_flip(horizontal as c_int));
    op!(embed(x: i32, y: i32, width: i32, height: i32, bg: Color) => tm_embed(x, y, width, height, bg.r, bg.g, bg.b, bg.a));
    op!(flatten(bg: Color) => tm_flatten(bg.r, bg.g, bg.b));
    op!(ensure_alpha() => tm_ensure_alpha());
    op!(drop_alpha() => tm_drop_alpha());
    op!(blur(sigma: f64) => tm_blur(sigma));
    op!(sharpen(sigma: f64) => tm_sharpen(sigma));
    op!(pixelate(size: i32) => tm_pixelate(size));
    op!(brightness_contrast(brightness: f64, contrast: f64) => tm_brightness_contrast(brightness, contrast));
    op!(saturation(s: f64) => tm_saturation(s));
    op!(grayscale() => tm_grayscale());
    op!(to_srgb() => tm_to_srgb());
    op!(opacity(o: f64) => tm_opacity(o));
    op!(
        /// Any clockwise angle; the canvas grows.
        rotate_any(angle: f64) => tm_rotate(angle)
    );
    op!(
        /// Blurred black copy behind the image; the canvas grows.
        shadow(sigma: f64) => tm_shadow(sigma)
    );
    op!(
        /// Evaluates the pipeline now, once.
        render() => tm_copy_memory()
    );
    op!(replicate(across: i32, down: i32) => tm_replicate(across, down));
    op!(
        /// Removes metadata, optionally keeping copyright tags and the ICC profile.
        strip(keep_copyright: bool, keep_icc: bool) => tm_strip(keep_copyright as c_int, keep_icc as c_int)
    );

    /// Centre of the most interesting width x height area.
    pub fn attention(&self, width: i32, height: i32) -> Result<(i32, i32)> {
        let mut out = ptr::null_mut();
        let (mut x, mut y) = (0, 0);
        let r = unsafe { ffi::tm_smartcrop(self.raw(), &mut out, width, height, &mut x, &mut y) };
        Image::wrap(r, out)?; // dropped right away
        Ok((x, y))
    }

    pub fn find_trim(&self, threshold: f64) -> Result<(i32, i32, i32, i32)> {
        let (mut l, mut t, mut w, mut h) = (0, 0, 0, 0);
        if unsafe { ffi::tm_find_trim(self.raw(), threshold, &mut l, &mut t, &mut w, &mut h) } != 0
        {
            return Err(last_error());
        }
        Ok((l, t, w, h))
    }

    pub fn composite(&mut self, overlay: &Image, x: i32, y: i32, mode: BlendMode) -> Result<()> {
        let mut out = ptr::null_mut();
        let r =
            unsafe { ffi::tm_composite(self.raw(), overlay.raw(), &mut out, x, y, mode as c_int) };
        self.swap(r, out)
    }

    /// Renders Pango markup to an RGBA image.
    pub fn text(markup: &str, font: &str, dpi: i32) -> Result<Image> {
        let (m, f) = (cstr(markup), cstr(font));
        let mut out = ptr::null_mut();
        let r = unsafe { ffi::tm_text(&mut out, m.as_ptr(), f.as_ptr(), dpi) };
        Image::wrap(r, out)
    }

    /// Stacks frames vertically; the caller keeps ownership of the frames.
    pub fn array_join(frames: &[Image]) -> Result<Image> {
        let mut ptrs: Vec<*mut ffi::VipsImage> = frames.iter().map(Image::raw).collect();
        let mut out = ptr::null_mut();
        let r = unsafe { ffi::tm_arrayjoin(ptrs.as_mut_ptr(), ptrs.len() as c_int, &mut out) };
        Image::wrap(r, out)
    }

    /// 8-bit luminance pixels (row-major) with their width and height.
    pub fn gray_bytes(&self) -> Result<(Vec<u8>, i32, i32)> {
        let (mut buf, mut n, mut w, mut h) = (ptr::null_mut(), 0, 0, 0);
        if unsafe { ffi::tm_gray_bytes(self.raw(), &mut buf, &mut n, &mut w, &mut h) } != 0 {
            return Err(last_error());
        }
        Ok((unsafe { take_gbuf(buf, n) }, w, h))
    }

    pub fn raw_bytes(&self) -> Result<Vec<u8>> {
        let (mut buf, mut n) = (ptr::null_mut(), 0);
        if unsafe { ffi::tm_rgb_bytes(self.raw(), &mut buf, &mut n) } != 0 {
            return Err(last_error());
        }
        Ok(unsafe { take_gbuf(buf, n) })
    }

    pub fn save(&self, t: Type, o: SaveOptions) -> Result<Vec<u8>> {
        let ct = match t {
            Type::Jpeg | Type::Png | Type::WebP | Type::Avif | Type::Jxl | Type::Gif => {
                ctype(t).unwrap()
            }
            _ => return Err(Error(format!("cannot save as {t}"))),
        };
        let (opt1, opt2) = match t {
            Type::Jpeg => (o.progressive as c_int, 0),
            Type::Png => (o.palette as c_int, 0),
            Type::WebP => (o.effort, o.subsample as c_int),
            Type::Avif => (o.speed, 0),
            Type::Gif => (o.gif_effort, o.gif_dither as c_int),
            _ => (0, 0),
        };
        let (mut buf, mut n) = (ptr::null_mut(), 0);
        if unsafe {
            ffi::tm_save(
                self.raw(),
                ct,
                &mut buf,
                &mut n,
                o.quality,
                o.keep,
                opt1,
                opt2,
            )
        } != 0
        {
            return Err(last_error());
        }
        Ok(unsafe { take_gbuf(buf, n) })
    }

    /// A handle that can abort evaluation of this image from another thread.
    pub fn kill_handle(&self) -> KillHandle {
        unsafe { ffi::tm_ref(self.raw()) };
        KillHandle { p: self.p }
    }
}

/// A read-only image shared between threads (e.g. a site's watermark). Only cheap
/// copies come out of it, so concurrent use never mutates the shared VipsImage.
pub struct SharedImage(Image);

// SAFETY: the only operation is vips_copy, which reads the input and is thread-safe.
unsafe impl Sync for SharedImage {}

impl SharedImage {
    pub fn new(img: Image) -> Self {
        SharedImage(img)
    }
    pub fn try_clone(&self) -> Result<Image> {
        self.0.try_clone()
    }
    pub fn width(&self) -> i32 {
        self.0.width()
    }
    pub fn height(&self) -> i32 {
        self.0.height()
    }
}

/// Holds its own reference, so it stays valid however long the image lives.
pub struct KillHandle {
    p: NonNull<ffi::VipsImage>,
}

// SAFETY: vips_image_set_kill only sets a flag and is meant to be called from any thread.
unsafe impl Send for KillHandle {}
unsafe impl Sync for KillHandle {}

impl KillHandle {
    pub fn kill(&self) {
        unsafe { ffi::tm_set_kill(self.p.as_ptr()) }
    }
}

impl Drop for KillHandle {
    fn drop(&mut self) {
        unsafe { ffi::tm_unref(self.p.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/testdata/site-local/samples/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn load_resize_save() {
        init().unwrap();
        let data = fixture("example.jpg");
        let mut img = Image::load(Type::Jpeg, &data, LoadOptions::default()).unwrap();
        let (w, h) = (img.width(), img.height());
        assert!(w > 0 && h > 0);
        img.resize(0.5, 0.5).unwrap();
        assert_eq!(img.width(), (w as f64 * 0.5).round() as i32);
        let out = img
            .save(
                Type::WebP,
                SaveOptions {
                    quality: 80,
                    effort: 4,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(Type::detect(&out), Type::WebP);
    }

    #[test]
    fn animated_gif_pages_and_delays() {
        init().unwrap();
        let data = fixture("earth.gif");
        let img = Image::load(
            Type::Gif,
            &data,
            LoadOptions {
                n: -1,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(img.pages() > 1);
        assert_eq!(img.delays().len(), img.pages() as usize);
        assert_eq!(img.height(), img.page_height() * img.pages());
    }

    #[test]
    fn errors_carry_libvips_message() {
        init().unwrap();
        let err = Image::load(
            Type::Png,
            b"\x89PNG\r\n\x1a\nbroken",
            LoadOptions::default(),
        )
        .err()
        .unwrap();
        assert!(!err.0.is_empty());
    }

    #[test]
    fn kill_aborts_save() {
        init().unwrap();
        let data = fixture("example.jpg");
        let img = Image::load(Type::Jpeg, &data, LoadOptions::default()).unwrap();
        img.kill_handle().kill();
        assert!(img.save(Type::Png, SaveOptions::default()).is_err());
    }
}
