use std::sync::Arc;

use super::geometry::*;
use super::{Params, bad_source};
use crate::error::Result;
use crate::imagetype::Type;
use crate::provenance::escape_html;
use crate::smart::{self, Rect};
use crate::urlopts::{self, Gravity, GravityType};
use crate::vips::{BlendMode, Color, Image, LoadOptions, SharedImage};

/// The resolved watermark for one request.
#[derive(Clone)]
pub struct WatermarkSpec {
    /// Shared, sRGB; cloned before use. None when text is set.
    pub image: Option<Arc<SharedImage>>,
    pub text: String,
    pub font: String,
    pub color: urlopts::Color,
    pub opacity: f64,
    pub position: String,
    /// Offsets; spacing for "re" and "ch".
    pub x: f64,
    pub y: f64,
    /// Fraction of the result width; 0 = use width and height.
    pub scale: f64,
    /// Box to fit in, 0 = auto.
    pub width: i32,
    pub height: i32,
    /// Clockwise degrees.
    pub rotate: f64,
    /// Blur sigma, 0 = none.
    pub shadow: f64,
}

pub(super) struct Overlay {
    w: i32,
    h: i32,
    img: Image,
    x: i32,
    y: i32,
}

pub(super) struct FrameProcessor<'a, 'p> {
    pub p: &'a Params<'p>,
    pub out: Type,
    pub prescale: f64,
    /// Reuse the first frame's crop so framing does not jitter.
    pub lock_crop: bool,
    pub crop_off: Option<(i32, i32)>,
    /// Reused by frames of the same size.
    pub overlay: Option<Overlay>,
}

impl FrameProcessor<'_, '_> {
    pub fn animated(&mut self, img: &Image) -> Result<Image> {
        let mut ph = img.page_height();
        if ph <= 0 || img.height() % ph != 0 {
            ph = img.height();
        }
        let n = img.height() / ph;
        let delays = img.delays();
        let looping = img.get_int("loop", 0);
        self.lock_crop = true;

        let mut frames = Vec::with_capacity(n as usize);
        for i in 0..n {
            let mut fr = img.try_clone()?;
            fr.extract(0, i * ph, img.width(), ph)?;
            self.frame(&mut fr)?;
            frames.push(fr);
        }
        let mut joined = Image::array_join(&frames)?;
        joined.set_int("page-height", frames[0].height());
        joined.set_int("loop", looping);
        if delays.len() == n as usize {
            joined.set_delays(&delays);
        }
        Ok(joined)
    }

    /// The per-frame pipeline, in place.
    pub fn frame(&mut self, img: &mut Image) -> Result<()> {
        type Step<'a, 'p> = fn(&mut FrameProcessor<'a, 'p>, &mut Image) -> Result<()>;
        let steps: [Step; 11] = [
            Self::trim,
            Self::crop,
            Self::resize,
            Self::fill,
            Self::rotate_flip,
            Self::filters,
            Self::extend,
            Self::padding,
            Self::flatten,
            Self::watermark,
            Self::even_for_video,
        ];
        for step in steps {
            self.p.ctx.err()?;
            step(self, img)?;
        }
        Ok(())
    }

    fn trim(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        if !o.trim_set {
            return Ok(());
        }
        let (l, t, w, h) = img.find_trim(o.trim_threshold)?;
        if w <= 0 || h <= 0 || (w == img.width() && h == img.height()) {
            return Ok(());
        }
        Ok(img.extract(l, t, w, h)?)
    }

    fn crop(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        if !o.crop_set {
            return Ok(());
        }
        let cw = crop_dim(o.crop_w, img.width(), self.prescale);
        let ch = crop_dim(o.crop_h, img.height(), self.prescale);
        if cw == img.width() && ch == img.height() {
            return Ok(());
        }
        self.crop_to(img, o.crop_gravity, cw, ch, false)
    }

    fn resize(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        let (_, hs, vs) = resize_scales(
            o,
            img.width(),
            img.height(),
            o.enlarge || self.p.src_type.is_vector(),
        );
        if (hs - 1.0).abs() < 1e-6 && (vs - 1.0).abs() < 1e-6 {
            return Ok(());
        }
        Ok(img.resize(hs, vs)?)
    }

    fn fill(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        let rt = resolve_type(o, img.width(), img.height());
        let (cw, ch, need) = fill_crop(o, rt, img.width(), img.height());
        if !need {
            return Ok(());
        }
        let reuse = self.lock_crop;
        self.crop_to(img, o.gravity, cw, ch, reuse)
    }

    /// Extracts a cw x ch window positioned by gravity.
    fn crop_to(
        &mut self,
        img: &mut Image,
        g: Gravity,
        cw: i32,
        ch: i32,
        reuse: bool,
    ) -> Result<()> {
        if reuse && let Some((x, y)) = self.crop_off {
            let x = x.clamp(0, (img.width() - cw).max(0));
            let y = y.clamp(0, (img.height() - ch).max(0));
            return Ok(img.extract(x, y, cw, ch)?);
        }
        let (w, h) = (img.width(), img.height());
        let attention = |img: &Image| -> Result<(i32, i32)> {
            let (ax, ay) = img.attention(cw, ch)?;
            Ok(smart::focus_offset(w, h, cw, ch, ax as f64, ay as f64))
        };
        let (x, y) = match g.kind {
            GravityType::Smart => attention(img)?,
            GravityType::Face => match smart::centroid(&self.faces(img)) {
                Some((cx, cy)) => smart::focus_offset(w, h, cw, ch, cx * w as f64, cy * h as f64),
                None => attention(img)?,
            },
            GravityType::Focus => smart::focus_offset(w, h, cw, ch, g.x * w as f64, g.y * h as f64),
            GravityType::Region => smart::focus_offset(
                w,
                h,
                cw,
                ch,
                (g.l + g.r) / 2.0 * w as f64,
                (g.t + g.b) / 2.0 * h as f64,
            ),
            _ => {
                let dpr = self.p.opts.dpr;
                directional(
                    g.kind,
                    w,
                    h,
                    cw,
                    ch,
                    offset_px(g.x, w, dpr),
                    offset_px(g.y, h, dpr),
                )
            }
        };
        if reuse {
            self.crop_off = Some((x, y));
        }
        Ok(img.extract(x, y, cw, ch)?)
    }

    /// Runs the detector once per source version and geometry.
    fn faces(&self, img: &Image) -> Vec<Rect> {
        let o = self.p.opts;
        let cache = self.p.faces.filter(|_| !self.p.face_key.is_empty());
        let key = cache.map(|_| {
            format!(
                "{}|t:{}:{}|c:{}:{}:{}:{:?}",
                self.p.face_key,
                o.trim_set,
                o.trim_threshold,
                o.crop_set,
                o.crop_w,
                o.crop_h,
                o.crop_gravity
            )
        });
        if let (Some(c), Some(k)) = (cache, &key)
            && let Some(f) = c.get(k)
        {
            return f;
        }
        let Ok(faces) = smart::detect_faces(img) else {
            return Vec::new();
        };
        if let (Some(c), Some(k)) = (cache, key) {
            c.put(k, faces.clone());
        }
        faces
    }

    fn rotate_flip(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        if o.rotate != 0 {
            img.rotate(o.rotate)?;
        }
        if o.flip_h {
            img.flip(true)?;
        }
        if o.flip_v {
            img.flip(false)?;
        }
        Ok(())
    }

    fn filters(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        if o.blur > 0.0 {
            img.blur(o.blur * o.dpr)?;
        }
        if o.sharpen > 0.0 {
            img.sharpen(o.sharpen)?;
        }
        if o.pixelate > 1 {
            img.pixelate(2.max((o.pixelate as f64 * o.dpr).round() as i32))?;
        }
        let contrast = if o.contrast == 0.0 { 1.0 } else { o.contrast };
        if o.brightness != 0 || contrast != 1.0 {
            img.brightness_contrast(o.brightness as f64, contrast)?;
        }
        if o.saturation != 0.0 && o.saturation != 1.0 {
            img.saturation(o.saturation)?;
        }
        if o.grayscale {
            img.grayscale()?;
        }
        if o.round_radius > 0 {
            return self.round_corners(img, (o.round_radius as f64 * o.dpr).round() as i32);
        }
        Ok(())
    }

    fn round_corners(&mut self, img: &mut Image, r: i32) -> Result<()> {
        let (w, h) = (img.width(), img.height());
        let r = r.min(w / 2).min(h / 2);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="{w}" height="{h}" rx="{r}" ry="{r}" fill="#fff"/></svg>"##
        );
        let mask = Image::load(Type::Svg, svg.as_bytes(), LoadOptions::default())?;
        img.ensure_alpha()?;
        Ok(img.composite(&mask, 0, 0, BlendMode::DestIn)?)
    }

    /// Explicit bg, transparent with alpha, else white.
    fn background(&self) -> Color {
        if let Some(c) = self.p.opts.background {
            return Color {
                r: c.r as f64,
                g: c.g as f64,
                b: c.b as f64,
                a: c.a as f64,
            };
        }
        if self.out.supports_alpha() {
            return Color::default();
        }
        Color {
            r: 255.0,
            g: 255.0,
            b: 255.0,
            a: 255.0,
        }
    }

    fn embed(&self, img: &mut Image, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        let bg = self.background();
        if bg.a < 255.0 {
            img.ensure_alpha()?;
        }
        Ok(img.embed(x, y, w, h, bg)?)
    }

    fn extend(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        if !o.extend || o.width == 0 || o.height == 0 {
            return Ok(());
        }
        let tw = (o.width as f64 * o.dpr).round() as i32;
        let th = (o.height as f64 * o.dpr).round() as i32;
        let (w, h) = (img.width(), img.height());
        if w >= tw && h >= th {
            return Ok(());
        }
        let (cw, ch) = (w.max(tw), h.max(th));
        let g = o.extend_grav;
        let (x, y) = directional(
            g.kind,
            cw,
            ch,
            w,
            h,
            offset_px(g.x, cw, o.dpr),
            offset_px(g.y, ch, o.dpr),
        );
        self.embed(img, x, y, cw, ch)
    }

    fn padding(&mut self, img: &mut Image) -> Result<()> {
        let o = self.p.opts;
        if o.pad_top == 0 && o.pad_right == 0 && o.pad_bottom == 0 && o.pad_left == 0 {
            return Ok(());
        }
        let s = |v: i32| (v as f64 * o.dpr).round() as i32;
        let (t, r, b, l) = (s(o.pad_top), s(o.pad_right), s(o.pad_bottom), s(o.pad_left));
        let (w, h) = (img.width() + l + r, img.height() + t + b);
        self.embed(img, l, t, w, h)
    }

    fn flatten(&mut self, img: &mut Image) -> Result<()> {
        if !img.has_alpha() {
            return Ok(());
        }
        let bg = self.p.opts.background;
        if self.out.supports_alpha() && bg.is_none_or(|c| c.a < 255) {
            return Ok(());
        }
        let c = bg.map_or(
            Color {
                r: 255.0,
                g: 255.0,
                b: 255.0,
                a: 0.0,
            },
            |c| Color {
                r: c.r as f64,
                g: c.g as f64,
                b: c.b as f64,
                a: 0.0,
            },
        );
        Ok(img.flatten(c)?)
    }

    fn watermark(&mut self, img: &mut Image) -> Result<()> {
        let Some(spec) = &self.p.watermark else {
            return Ok(());
        };
        let (w, h) = (img.width(), img.height());
        if self.overlay.as_ref().is_none_or(|o| (o.w, o.h) != (w, h)) {
            let mut o = self.build_overlay(spec, w, h)?;
            if self.lock_crop {
                o.img.render()?;
            }
            self.overlay = Some(o);
        }
        let Some(o) = &self.overlay else {
            return Ok(());
        };
        let had_alpha = img.has_alpha();
        img.composite(&o.img, o.x, o.y, BlendMode::Over)?;
        if !had_alpha {
            img.drop_alpha()?;
        }
        Ok(())
    }

    fn build_overlay(&self, spec: &WatermarkSpec, w: i32, h: i32) -> Result<Overlay> {
        let dpr = self.p.opts.dpr;
        let mut wm = match &spec.image {
            Some(i) if spec.text.is_empty() => i.try_clone()?,
            _ => {
                let markup = format!(
                    r##"<span foreground="#{:02x}{:02x}{:02x}">{}</span>"##,
                    spec.color.r,
                    spec.color.g,
                    spec.color.b,
                    escape_html(&spec.text)
                );
                Image::text(&markup, &spec.font, (72.0 * dpr).round() as i32)?
            }
        };
        wm.ensure_alpha()?;

        let long = w.max(h);
        let grows = spec.rotate != 0.0 || spec.shadow > 0.0;
        let (max_w, max_h) = if grows { (long, long) } else { (w, h) };
        let (mw, mh) = (wm.width() as f64, wm.height() as f64);
        let mut s = 1.0;
        if spec.scale > 0.0 {
            s = spec.scale * w as f64 / mw;
        } else if spec.width > 0 || spec.height > 0 {
            let side = |v: i32, m: f64| match v {
                0 => f64::INFINITY,
                v => v as f64 * dpr / m,
            };
            s = side(spec.width, mw).min(side(spec.height, mh));
        }
        scale_by(&mut wm, s.min(max_w as f64 / mw).min(max_h as f64 / mh))?;

        if spec.rotate % 90.0 != 0.0 {
            wm.rotate_any(spec.rotate)?;
        } else if spec.rotate != 0.0 {
            wm.rotate(spec.rotate as i32)?;
        }
        if spec.shadow > 0.0 {
            wm.shadow((spec.shadow * dpr).min(long as f64 / 4.0))?;
        }
        let fit = (w as f64 / wm.width() as f64).min(h as f64 / wm.height() as f64);
        scale_by(&mut wm, fit.min(1.0))?;

        let (ox, oy) = (offset_px(spec.x, w, dpr), offset_px(spec.y, h, dpr));
        let (mut x, mut y) = (0, 0);
        if matches!(spec.position.as_str(), "re" | "ch") {
            let (mut tw, mut th) = (wm.width() + ox.clamp(0, w), wm.height() + oy.clamp(0, h));
            if spec.position == "ch" {
                let mark = wm.try_clone()?;
                wm.embed(0, 0, 2 * tw, 2 * th, Color::default())?;
                wm.composite(&mark, tw, th, BlendMode::Over)?;
                (tw, th) = (2 * tw, 2 * th);
            } else if (tw, th) != (wm.width(), wm.height()) {
                wm.embed(0, 0, tw, th, Color::default())?;
            }
            wm.replicate((w + tw - 1) / tw, (h + th - 1) / th)?;
            wm.extract(0, 0, w, h)?;
        } else {
            let g = GravityType::parse(&spec.position).unwrap_or_default();
            (x, y) = directional(g, w, h, wm.width(), wm.height(), ox, oy);
        }
        wm.opacity(spec.opacity)?;
        Ok(Overlay {
            w,
            h,
            img: wm,
            x,
            y,
        })
    }

    /// Video frames are opaque with even dimensions (yuv420p).
    fn even_for_video(&mut self, img: &mut Image) -> Result<()> {
        if !self.out.is_video() {
            return Ok(());
        }
        if img.has_alpha() {
            img.flatten(Color {
                r: 255.0,
                g: 255.0,
                b: 255.0,
                a: 0.0,
            })?;
        }
        let (w, h) = (img.width() & !1, img.height() & !1);
        if w < 2 || h < 2 {
            return Err(bad_source("image too small for video"));
        }
        if w != img.width() || h != img.height() {
            img.extract(0, 0, w, h)?;
        }
        Ok(())
    }
}

/// Resizes to at least 1 px per side.
fn scale_by(img: &mut Image, s: f64) -> Result<()> {
    if (s - 1.0).abs() < 1e-6 {
        return Ok(());
    }
    let (hs, vs) = (
        s.max(1.0 / img.width() as f64),
        s.max(1.0 / img.height() as f64),
    );
    Ok(img.resize(hs, vs)?)
}
