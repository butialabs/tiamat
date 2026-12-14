//! The image pipeline. Process runs on a blocking thread; it checks the request context
//! between steps and lets the context abort libvips mid-evaluation.

mod geometry;
mod gif;
mod pipeline;

use std::sync::Arc;

use serde::Serialize;

use crate::config;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::imagetype::Type;
use crate::log;
use crate::media::FFmpeg;
use crate::provenance::{self, Label};
use crate::smart::{self, FaceCache, Rect};
use crate::urlopts::Options;
use crate::vips::{self, Image, LoadOptions, SaveOptions, keep};

use geometry::{jpeg_shrink, target_scale};
use pipeline::FrameProcessor;
pub use pipeline::WatermarkSpec;

pub(crate) fn bad_source(msg: impl std::fmt::Display) -> Error {
    Error::BadSource(msg.to_string())
}

fn limit(msg: impl Into<String>) -> Error {
    Error::SourceLimit(msg.into())
}

pub struct Params<'a> {
    pub opts: &'a Options,
    pub site: &'a config::Options,
    pub src_type: Type,
    /// Accepted formats in order (used when opts.format is Unknown).
    pub accept: &'a [Type],
    pub watermark: Option<WatermarkSpec>,
    pub faces: Option<&'a FaceCache>,
    /// Cache key prefix identifying the source version.
    pub face_key: String,
    pub ffmpeg: Option<Arc<FFmpeg>>,
    /// AI label found in the source, if any.
    pub ai: Option<Label>,
    pub ctx: Ctx,
}

impl<'a> Params<'a> {
    pub fn new(opts: &'a Options, site: &'a config::Options, src_type: Type, ctx: Ctx) -> Self {
        Params {
            opts,
            site,
            src_type,
            accept: &[],
            watermark: None,
            faces: None,
            face_key: String::new(),
            ffmpeg: None,
            ai: None,
            ctx,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessResult {
    pub data: Vec<u8>,
    pub kind: Type,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub format: String,
    pub width: i32,
    pub height: i32,
    pub pages: i32,
    pub orientation: i32,
    pub has_alpha: bool,
    pub size: usize,
    pub faces: Vec<Rect>,
    #[serde(
        skip_serializing_if = "is_zero",
        serialize_with = "crate::json::whole_f64"
    )]
    pub duration: f64,
    pub ai: Label,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cache_tag: String,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn load_header(data: &[u8], t: Type, page: i32) -> Result<Image> {
    Image::load(
        t,
        data,
        LoadOptions {
            page,
            ..Default::default()
        },
    )
    .map_err(|e| bad_source(e.0))
}

/// Rejects zip bombs from header values, before decoding.
fn check_limits(img: &Image, t: Type, s: &config::Options) -> Result<()> {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let pages = if matches!(t, Type::Gif | Type::WebP | Type::Pdf) {
        img.pages()
    } else {
        1
    };
    if s.max_src_megapixels > 0.0 && w * h > s.max_src_megapixels * 1e6 {
        return Err(limit(format!(
            "{}x{} is over {:.0} megapixels",
            w, h, s.max_src_megapixels
        )));
    }
    if t == Type::Pdf {
        if s.max_pdf_pages > 0 && pages > s.max_pdf_pages {
            return Err(limit(format!("{pages} pages")));
        }
    } else if s.max_frames > 0 && pages > s.max_frames {
        return Err(limit(format!("{pages} frames")));
    }
    // Animations decode every frame.
    if t != Type::Pdf
        && pages > 1
        && s.max_animation_mp > 0.0
        && w * h * pages as f64 > s.max_animation_mp * 1e6
    {
        return Err(limit(format!(
            "{pages} frames of {w}x{h} exceed {:.0} megapixels in total",
            s.max_animation_mp
        )));
    }
    Ok(())
}

pub fn describe(data: &[u8], t: Type, s: &config::Options) -> Result<Info> {
    let img = load_header(data, t, 0)?;
    check_limits(&img, t, s)?;
    let mut info = Info {
        format: t.to_string(),
        width: img.width(),
        height: img.height(),
        pages: img.pages(),
        orientation: img.orientation(),
        has_alpha: img.has_alpha(),
        size: data.len(),
        faces: Vec::new(),
        duration: 0.0,
        ai: Label::default(),
        cache_tag: String::new(),
    };
    let ph = img.page_height();
    if info.pages > 1 && ph > 0 && t != Type::Pdf {
        info.height = ph;
    }
    if let Ok(f) = smart::detect_faces(&img) {
        info.faces = f;
    }
    Ok(info)
}

pub fn process(data: &[u8], p: &Params) -> Result<ProcessResult> {
    let (o, s) = (p.opts, p.site);
    let page = if p.src_type == Type::Pdf {
        o.page - 1
    } else {
        0
    };
    let head = load_header(data, p.src_type, page)?;
    check_limits(&head, p.src_type, s)?;
    if p.src_type == Type::Pdf && o.page > head.pages() {
        return Err(bad_source(format!("page {} does not exist", o.page)));
    }

    let mut animated = matches!(p.src_type, Type::Gif | Type::WebP) && head.pages() > 1;
    let out = choose_format(p, animated, head.has_alpha());
    if animated && !out.supports_animation() {
        animated = false;
    }

    // Source dimensions as displayed (EXIF orientation 5-8 swaps axes).
    let (mut src_w, mut src_h) = (head.width(), head.height());
    if animated {
        src_h = head.page_height();
    }
    if s.auto_rotate && head.orientation() >= 5 {
        (src_w, src_h) = (src_h, src_w);
    }
    let pages = head.pages().max(1);
    drop(head);

    if p.src_type == Type::Gif
        && out == Type::Gif
        && let Some(r) = gifsicle(data, p, src_w, src_h, pages)?
    {
        return Ok(r);
    }

    let mut lo = LoadOptions {
        page,
        n: if animated { -1 } else { 1 },
        ..Default::default()
    };
    if !o.trim_set && !o.crop_set {
        let scale = target_scale(o, src_w, src_h);
        if p.src_type == Type::Jpeg && !animated {
            lo.shrink = jpeg_shrink(scale);
        } else if p.src_type.is_vector() {
            // Render vectors at target size, capped by the megapixel limit.
            lo.scale = scale.min(16.0);
            if s.max_src_megapixels > 0.0 {
                lo.scale = lo
                    .scale
                    .min((s.max_src_megapixels * 1e6 / (src_w as f64 * src_h as f64)).sqrt());
            }
            if lo.scale <= 0.0 || !lo.scale.is_finite() {
                lo.scale = 1.0;
            }
        }
    }
    let mut img = Image::load(p.src_type, data, lo).map_err(|e| bad_source(e.0))?;

    if s.auto_rotate && !animated {
        img.auto_rotate()?;
    }
    // Loaded/source ratio, for pixel crops after shrink-on-load.
    let prescale = img.width() as f64 / src_w as f64;
    img.to_srgb()?;
    p.ctx.err()?;

    let mut fp = FrameProcessor {
        p,
        out,
        prescale,
        lock_crop: false,
        crop_off: None,
        overlay: None,
    };
    if animated {
        img = fp.animated(&img)?;
    } else {
        fp.frame(&mut img)?;
    }
    check_result(&img, p, src_w, src_h, animated)?;

    if out.is_video() {
        return encode_video(p, &img, animated, out);
    }
    encode(&mut img, out, p)
}

/// GIF to GIF through gifsicle when the request is geometry only. Ok(None) means libvips
/// does it: gifsicle is missing, the options need libvips, or gifsicle refused the file.
fn gifsicle(
    data: &[u8],
    p: &Params,
    src_w: i32,
    src_h: i32,
    pages: i32,
) -> Result<Option<ProcessResult>> {
    let Some(ff) = p.ffmpeg.as_ref().filter(|f| f.gifsicle.is_some()) else {
        return Ok(None);
    };
    // libvips writes the AI label; gifsicle would only copy what the source has.
    if p.watermark.is_some() || p.ai.as_ref().is_some_and(|a| a.generated) {
        return Ok(None);
    }
    let strip = p.opts.strip_metadata.unwrap_or(p.site.strip_metadata);
    let Some(ops) = gif::plan(p.opts, src_w, src_h, strip) else {
        return Ok(None);
    };
    check_dims(
        p,
        src_w,
        src_h,
        ops.width,
        ops.height,
        ops.height * pages,
        pages > 1,
    )?;
    match block_on(ff.gifsicle(&p.ctx, data, &ops)) {
        Ok(d) if !d.is_empty() => Ok(Some(ProcessResult {
            data: d,
            kind: Type::Gif,
            width: ops.width,
            height: ops.height,
        })),
        Ok(_) => Ok(None),
        Err(e) => {
            p.ctx.err()?;
            log::debug(
                "gifsicle failed, using libvips",
                &[("err", e.to_string().into())],
            );
            Ok(None)
        }
    }
}

/// Runs a media future from the blocking thread the pipeline runs on.
fn block_on<T>(fut: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    match tokio::runtime::Handle::try_current() {
        Ok(h) => h.block_on(fut),
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(fut),
    }
}

/// Bounds the output canvas (max_result_dim or source size, plus padding, and the
/// animation budget) before evaluation.
fn check_result(img: &Image, p: &Params, src_w: i32, src_h: i32, animated: bool) -> Result<()> {
    let mut h = img.height();
    if animated && img.page_height() > 0 {
        h = img.page_height();
    }
    check_dims(p, src_w, src_h, img.width(), h, img.height(), animated)
}

/// w x h is one frame; total_h counts every frame.
fn check_dims(
    p: &Params,
    src_w: i32,
    src_h: i32,
    w: i32,
    h: i32,
    total_h: i32,
    animated: bool,
) -> Result<()> {
    let (s, o) = (p.site, p.opts);
    let md = s.max_result_dim;
    if md > 0 {
        let base = md.max(src_w).max(src_h);
        // The padding allowance is capped at max_result_dim, as in parse.
        let max_w = base + md.min(((o.pad_left + o.pad_right) as f64 * o.dpr).ceil() as i32);
        let max_h = base + md.min(((o.pad_top + o.pad_bottom) as f64 * o.dpr).ceil() as i32);
        if w > max_w || h > max_h {
            return Err(limit(format!(
                "result {w}x{h} exceeds max_result_dim ({md})"
            )));
        }
    }
    if animated && s.max_animation_mp > 0.0 && w as f64 * total_h as f64 > s.max_animation_mp * 1e6
    {
        return Err(limit(format!(
            "animated result exceeds {:.0} megapixels in total",
            s.max_animation_mp
        )));
    }
    Ok(())
}

fn choose_format(p: &Params, animated: bool, alpha: bool) -> Type {
    if p.opts.format != Type::Unknown {
        return p.opts.format;
    }
    if let Some(t) = p
        .accept
        .iter()
        .copied()
        .find(|t| !animated || t.supports_animation())
    {
        return t;
    }
    match p.src_type {
        Type::Jpeg | Type::Png | Type::WebP | Type::Gif => p.src_type,
        _ if alpha => Type::Png,
        _ => Type::Jpeg,
    }
}

fn quality(p: &Params, t: Type) -> i32 {
    if let Some(&q) = p.opts.format_quality.get(&t) {
        return q;
    }
    if p.opts.quality > 0 {
        return p.opts.quality;
    }
    if let Some(&q) = p.site.format_quality.get(t.name()) {
        return q;
    }
    p.site.quality
}

/// Saves with the context watching, so a deadline aborts the encoder.
fn save(img: &Image, t: Type, so: SaveOptions, ctx: &Ctx) -> Result<Vec<u8>> {
    let guard = ctx.watch(img);
    let r = img.save(t, so);
    drop(guard);
    ctx.err()?;
    Ok(r?)
}

fn encode(img: &mut Image, out: Type, p: &Params) -> Result<ProcessResult> {
    if out == Type::Svg {
        return Err(bad_source("only SVG sources can be served as SVG"));
    }
    let strip = p.opts.strip_metadata.unwrap_or(p.site.strip_metadata);
    let mut kept = keep::ALL;
    if strip {
        let keep_icc = !p.site.strip_icc;
        img.strip(p.site.keep_copyright, keep_icc)?;
        kept = keep::NONE;
        if keep_icc {
            kept |= keep::ICC;
        }
        let mut copyright = String::new();
        if p.site.keep_copyright {
            if let Some(c) = img.get_string("exif-ifd0-Copyright") {
                kept |= keep::EXIF;
                // libvips formats EXIF strings as "value (value, ASCII, N components, N bytes)".
                copyright = c.split(" (").next().unwrap_or_default().to_owned();
            } else if img.get_string("exif-ifd0-Artist").is_some() {
                kept |= keep::EXIF;
            }
        }
        // C2PA cannot survive resizing; keep the AI label as minimal XMP.
        if let Some(ai) = &p.ai
            && ai.generated
            && p.site.ai_label == "keep"
        {
            img.set_blob("xmp-data", &provenance::xmp(ai, &copyright));
            kept |= keep::XMP;
        }
    }

    let mut so = SaveOptions {
        quality: quality(p, out),
        keep: kept,
        progressive: p.site.jpeg_progressive,
        palette: out == Type::Png
            && p.site.png_quantize
            && (p.src_type == Type::Gif || img.get_int("palette", 0) != 0),
        effort: p.site.webp_effort,
        subsample: p.site.webp_subsample,
        speed: p.site.avif_speed,
        gif_effort: p.site.gif_effort,
        gif_dither: p.site.gif_dither,
    };
    let mut data = save(img, out, so, &p.ctx)?;

    // max_bytes: binary search on quality, at most 6 extra encodes.
    let mb = p.opts.max_bytes as usize;
    if mb > 0 && data.len() > mb && out.supports_quality() {
        let (mut lo, mut hi) = (5, so.quality - 1);
        let mut best = std::mem::take(&mut data);
        for _ in 0..6 {
            if lo > hi {
                break;
            }
            so.quality = (lo + hi) / 2;
            let d = save(img, out, so, &p.ctx)?;
            if d.len() <= mb {
                best = d;
                lo = so.quality + 1;
            } else {
                if d.len() < best.len() {
                    best = d;
                }
                hi = so.quality - 1;
            }
        }
        data = best;
    }

    let mut h = img.height();
    let ph = img.page_height();
    if ph > 0 && ph < h {
        h = ph;
    }
    Ok(ProcessResult {
        data,
        kind: out,
        width: img.width(),
        height: h,
    })
}

fn encode_video(p: &Params, img: &Image, animated: bool, kind: Type) -> Result<ProcessResult> {
    let Some(ff) = p.ffmpeg.clone() else {
        return Err(Error::Internal("ffmpeg is not available".into()));
    };
    let frame_h = if animated && img.page_height() > 0 {
        img.page_height()
    } else {
        img.height()
    };
    if img.bands() != 3 {
        return Err(Error::Internal(format!(
            "unexpected band count {} for video",
            img.bands()
        )));
    }
    let raw = {
        let _g = p.ctx.watch(img);
        img.raw_bytes()
    };
    p.ctx.err()?;
    let raw = raw?;
    let d = img.delays();
    let mut fps = 10.0;
    if !d.is_empty() {
        // Browsers treat tiny GIF delays as 100ms.
        let total: i32 = d.iter().map(|&v| if v <= 10 { 100 } else { v }).sum();
        fps = 1000.0 / (total as f64 / d.len() as f64);
    }
    let fps = fps.clamp(1.0, 60.0);
    let width = img.width();
    let fut = ff.encode_video(&p.ctx, kind, &raw, width, frame_h, fps);
    let data = block_on(fut)?;
    Ok(ProcessResult {
        data,
        kind,
        width,
        height: frame_h,
    })
}

/// Loads an image for the watermark (sRGB, kept for the lifetime of the site).
pub fn load_watermark(data: &[u8], s: &config::Options) -> Result<vips::SharedImage> {
    let t = Type::detect(data);
    if t == Type::Unknown || t.is_video() {
        return Err(Error::Unsupported);
    }
    let mut img = load_header(data, t, 0)?;
    check_limits(&img, t, s)?;
    img.auto_rotate()?;
    img.to_srgb()?;
    Ok(vips::SharedImage::new(img))
}

#[cfg(test)]
mod tests;
