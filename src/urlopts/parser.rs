use std::collections::{HashMap, HashSet};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

use super::origin::is_absolute;
use super::{
    Color, Error, Gravity, GravityType, Options, Origin, ResizeType, decrypt, invalid,
    path_unescape,
};
use crate::imagetype::Type;

#[derive(Debug, Clone, Default)]
pub struct Rules {
    pub presets: HashMap<String, String>,
    pub only_presets: bool,
    /// Canonical names; empty = all.
    pub allowed_options: HashSet<String>,
    /// Empty = any.
    pub allowed_sizes: HashSet<(i32, i32)>,
    pub default_gravity: String,
    pub max_result_dim: i32,
    pub encryption_key: Vec<u8>,
    pub require_encrypted: bool,
    /// Where absolute source URLs may point; None refuses them.
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone)]
pub struct Parsed {
    pub options: Options,
    /// Relative source path, unescaped.
    pub path: String,
    pub encrypted: bool,
}

type Res<T = ()> = Result<T, String>;

/// Long name for an option or alias.
pub fn canonical_name(n: &str) -> Option<&'static str> {
    Some(match n {
        "resize" | "rs" => "resize",
        "size" | "s" => "size",
        "resizing_type" | "rt" => "resizing_type",
        "width" | "w" => "width",
        "height" | "h" => "height",
        "dpr" => "dpr",
        "enlarge" | "el" => "enlarge",
        "extend" | "ex" => "extend",
        "gravity" | "g" => "gravity",
        "crop" | "c" => "crop",
        "trim" | "t" => "trim",
        "padding" | "pd" => "padding",
        "rotate" | "rot" => "rotate",
        "flip" | "fl" => "flip",
        "background" | "bg" => "background",
        "blur" | "bl" => "blur",
        "sharpen" | "sh" => "sharpen",
        "pixelate" | "pix" => "pixelate",
        "brightness" | "br" => "brightness",
        "contrast" | "co" => "contrast",
        "saturation" | "sa" => "saturation",
        "grayscale" | "gs" => "grayscale",
        "round_corner" | "rc" => "round_corner",
        "watermark" | "wm" => "watermark",
        "watermark_text" | "wmt" => "watermark_text",
        "watermark_url" | "wmu" => "watermark_url",
        "watermark_size" | "wms" => "watermark_size",
        "watermark_rotate" | "wm_rot" | "wmr" => "watermark_rotate",
        "watermark_shadow" | "wmsh" => "watermark_shadow",
        "quality" | "q" => "quality",
        "format_quality" | "fq" => "format_quality",
        "max_bytes" | "mb" => "max_bytes",
        "format" | "f" | "ext" => "format",
        "strip_metadata" | "sm" => "strip_metadata",
        "preset" | "pr" => "preset",
        "raw" => "raw",
        "expires" | "exp" => "expires",
        "fallback" | "fb" => "fallback",
        "max_age" | "ma" => "max_age",
        "cachebuster" | "cb" => "cachebuster",
        "page" | "pg" => "page",
        "video_time" | "vt" => "video_time",
        _ => return None,
    })
}

/// Options allowed when only_presets is enabled.
fn preset_mode_option(name: &str) -> bool {
    matches!(name, "preset" | "format" | "cachebuster" | "expires")
}

/// `^[a-z_]+:`
fn looks_like_option(seg: &str) -> bool {
    match seg.find(':') {
        Some(i) if i > 0 => seg[..i]
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c == b'_'),
        _ => false,
    }
}

/// Parses the escaped path after the signature: "rs:fill:300:200/a.jpg@webp".
pub fn parse(rest: &str, r: &Rules) -> Result<Parsed, Error> {
    let mut o = Options::default();
    if !r.default_gravity.is_empty() {
        let a: Vec<&str> = r.default_gravity.split(':').collect();
        parse_gravity_into(&mut o.gravity, &a)
            .map_err(|e| invalid(format!("default_gravity: {e}")))?;
    }
    if r.presets.contains_key("default") {
        apply_preset(&mut o, r, "default", 0)?;
    }

    let segs: Vec<&str> = rest.split('/').collect();
    let mut i = 0;
    while i < segs.len() {
        let seg = segs[i];
        if seg == "plain" || seg == "enc" || !looks_like_option(seg) {
            break;
        }
        apply_option(&mut o, r, seg, 0, false)?;
        i += 1;
    }
    if i >= segs.len() {
        return Err(invalid("missing source path"));
    }
    if is_absolute(&o.watermark.image) {
        o.watermark.image = from_origin(r, &o.watermark.image)?;
    }

    let (path, encrypted, fmt) = if segs[i] == "enc" {
        if r.encryption_key.is_empty() {
            return Err(invalid("encrypted paths are not enabled for this site"));
        }
        let enc = segs[i + 1..].join("/");
        let (enc, f) = split_format(&enc);
        let dec =
            decrypt(&r.encryption_key, enc).map_err(|_| invalid("cannot decrypt source path"))?;
        (dec, true, f)
    } else {
        let plain = segs[i] == "plain";
        if plain {
            i += 1;
        }
        if r.require_encrypted {
            return Err(invalid("this site only accepts encrypted source paths"));
        }
        let joined = segs[i..].join("/");
        let (path, f) = match base64_source(&joined).filter(|_| !plain) {
            Some((src, ext)) => (src, parse_ext(ext)?),
            None => {
                let (raw, f) = split_format(&joined);
                let path = path_unescape(raw).ok_or_else(|| invalid("bad path escaping"))?;
                (path, f)
            }
        };
        let path = if is_absolute(&path) {
            from_origin(r, &path)?
        } else {
            path
        };
        (path, false, f)
    };
    if fmt != Type::Unknown {
        o.format = fmt;
    }
    if path.is_empty() {
        return Err(invalid("missing source path"));
    }

    if !r.allowed_sizes.is_empty()
        && (o.width != 0 || o.height != 0)
        && !r.allowed_sizes.contains(&(o.width, o.height))
    {
        return Err(invalid(format!(
            "size {}x{} is not allowed",
            o.width, o.height
        )));
    }
    if r.max_result_dim > 0 {
        let md = r.max_result_dim as f64;
        if o.width as f64 * o.dpr > md || o.height as f64 * o.dpr > md {
            return Err(invalid(format!(
                "requested size exceeds max_result_dim ({})",
                r.max_result_dim
            )));
        }
        // Padding grows the canvas after resizing, so it counts too.
        if (o.width + o.pad_left + o.pad_right) as f64 * o.dpr > md
            || (o.height + o.pad_top + o.pad_bottom) as f64 * o.dpr > md
        {
            return Err(invalid(format!(
                "padding exceeds max_result_dim ({})",
                r.max_result_dim
            )));
        }
    }
    Ok(Parsed {
        options: o,
        path,
        encrypted,
    })
}

/// Absolute source URL to site source path.
fn from_origin(r: &Rules, src: &str) -> Result<String, Error> {
    r.origin
        .as_ref()
        .ok_or_else(|| invalid("absolute source URLs are not enabled"))?
        .relative(src)
}

/// Decodes imgproxy's "{base64url URL}[.ext]", which may be split by '/'. Only absolute URLs
/// count, so a file name that happens to be valid base64 stays a path.
fn base64_source(s: &str) -> Option<(String, Option<&str>)> {
    let (b64, ext) = match s.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (s, None),
    };
    let src = String::from_utf8(b64_arg(&b64.replace('/', ""))?).ok()?;
    is_absolute(&src).then_some((src, ext))
}

fn parse_ext(ext: Option<&str>) -> Result<Type, Error> {
    let Some(ext) = ext else {
        return Ok(Type::Unknown);
    };
    let t = Type::parse(ext);
    if !t.can_save() {
        return Err(invalid(format!("unsupported output format {ext:?}")));
    }
    Ok(t)
}

/// Separates a trailing "@fmt" from the path.
fn split_format(s: &str) -> (&str, Type) {
    let Some(at) = s.rfind('@') else {
        return (s, Type::Unknown);
    };
    if s[at..].contains('/') {
        return (s, Type::Unknown);
    }
    let t = Type::parse(&s[at + 1..]);
    if t == Type::Unknown || !t.can_save() {
        return (s, Type::Unknown);
    }
    (&s[..at], t)
}

fn apply_option(
    o: &mut Options,
    r: &Rules,
    seg: &str,
    depth: u32,
    from_preset: bool,
) -> Result<(), Error> {
    let parts: Vec<&str> = seg.split(':').collect();
    let name = canonical_name(parts[0])
        .ok_or_else(|| invalid(format!("unknown option {:?}", parts[0])))?;
    if !from_preset {
        if r.only_presets && !preset_mode_option(name) {
            return Err(invalid(format!(
                "option {:?} not allowed: only presets are accepted",
                parts[0]
            )));
        }
        if !r.allowed_options.is_empty() && !r.allowed_options.contains(name) && name != "preset" {
            return Err(invalid(format!(
                "option {:?} is not allowed for this site",
                parts[0]
            )));
        }
        if r.require_encrypted && name == "watermark_url" {
            return Err(invalid("this site only accepts encrypted source paths"));
        }
    }
    if name == "preset" {
        for p in &parts[1..] {
            apply_preset(o, r, p, depth + 1)?;
        }
        return Ok(());
    }
    let args: Vec<String> = parts[1..]
        .iter()
        .map(|a| path_unescape(a).unwrap_or_else(|| (*a).to_owned()))
        .collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_option(o, name, &args).map_err(|e| invalid(format!("option {:?}: {e}", parts[0])))
}

fn apply_preset(o: &mut Options, r: &Rules, name: &str, depth: u32) -> Result<(), Error> {
    if depth > 4 {
        return Err(invalid("preset nesting too deep"));
    }
    let def = r
        .presets
        .get(name)
        .ok_or_else(|| invalid(format!("unknown preset {name:?}")))?;
    for seg in def.split('/').filter(|s| !s.is_empty()) {
        apply_option(o, r, seg, depth, true)?;
    }
    o.presets.push(name.to_owned());
    Ok(())
}

fn arg_int(a: &[&str], i: usize) -> Res<i32> {
    match a.get(i) {
        None | Some(&"") => Ok(0),
        Some(s) => s.parse().map_err(|_| format!("invalid integer {s:?}")),
    }
}

fn arg_float(a: &[&str], i: usize) -> Res<f64> {
    match a.get(i) {
        None | Some(&"") => Ok(0.0),
        Some(s) => match s.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(v),
            _ => Err(format!("invalid number {s:?}")),
        },
    }
}

fn arg_bool(a: &[&str], i: usize) -> Res<bool> {
    match a.get(i) {
        None | Some(&"") => Ok(false),
        Some(&("1" | "t" | "true")) => Ok(true),
        Some(&("0" | "f" | "false")) => Ok(false),
        Some(s) => Err(format!("invalid boolean {s:?}")),
    }
}

fn need(a: &[&str], min: usize, max: usize) -> Res {
    if a.len() < min || a.len() > max {
        return Err(format!(
            "expected {min} to {max} arguments, got {}",
            a.len()
        ));
    }
    Ok(())
}

fn non_neg(v: Res<i32>) -> Res<i32> {
    match v {
        Ok(v) if v < 0 => Err("must not be negative".into()),
        v => v,
    }
}

fn float_in(a: &[&str], min: f64, max: f64) -> Res<f64> {
    need(a, 1, 1)?;
    let v = arg_float(a, 0)?;
    if v < min || v > max {
        return Err(format!("value must be in [{min}, {max}]"));
    }
    Ok(v)
}

fn b64_arg(s: &str) -> Option<Vec<u8>> {
    B64.decode(s.trim_end_matches('=')).ok()
}

fn run_option(o: &mut Options, name: &str, a: &[&str]) -> Res {
    match name {
        "resize" => opt_resize(o, a)?,
        "size" => opt_size(o, a)?,
        "resizing_type" => opt_resizing_type(o, a)?,
        "width" => {
            need(a, 1, 1)?;
            o.width = non_neg(arg_int(a, 0))?;
        }
        "height" => {
            need(a, 1, 1)?;
            o.height = non_neg(arg_int(a, 0))?;
        }
        "dpr" => {
            need(a, 1, 1)?;
            o.dpr = arg_float(a, 0)?;
            if o.dpr <= 0.0 || o.dpr > 8.0 {
                return Err("dpr must be in (0, 8]".into());
            }
        }
        "enlarge" => {
            need(a, 1, 1)?;
            o.enlarge = arg_bool(a, 0)?;
        }
        "extend" => {
            need(a, 1, 4)?;
            o.extend = arg_bool(a, 0)?;
            if a.len() > 1 {
                parse_gravity_into(&mut o.extend_grav, &a[1..])?;
            }
        }
        "gravity" => {
            o.gravity_set = true;
            parse_gravity_into(&mut o.gravity, a)?;
        }
        "crop" => opt_crop(o, a)?,
        "trim" => {
            need(a, 1, 1)?;
            o.trim_threshold = arg_float(a, 0)?;
            o.trim_set = o.trim_threshold > 0.0;
        }
        "padding" => opt_padding(o, a)?,
        "rotate" => {
            need(a, 1, 1)?;
            let r = arg_int(a, 0)?;
            if r % 90 != 0 {
                return Err("rotation must be a multiple of 90".into());
            }
            o.rotate = r.rem_euclid(360);
        }
        "flip" => {
            need(a, 1, 2)?;
            o.flip_h = arg_bool(a, 0)?;
            o.flip_v = arg_bool(a, 1)?;
        }
        "background" => o.background = Some(parse_color(a)?),
        "blur" => o.blur = float_in(a, 0.0, 100.0)?,
        "sharpen" => o.sharpen = float_in(a, 0.0, 20.0)?,
        "pixelate" => {
            need(a, 1, 1)?;
            o.pixelate = non_neg(arg_int(a, 0))?;
        }
        "brightness" => {
            need(a, 1, 1)?;
            o.brightness = arg_int(a, 0)?;
            if !(-255..=255).contains(&o.brightness) {
                return Err("brightness must be in [-255, 255]".into());
            }
        }
        "contrast" => o.contrast = float_in(a, 0.0, 10.0)?,
        "saturation" => o.saturation = float_in(a, 0.0, 10.0)?,
        "grayscale" => {
            need(a, 0, 1)?;
            o.grayscale = a.is_empty() || arg_bool(a, 0)?;
        }
        "round_corner" => {
            need(a, 1, 1)?;
            o.round_radius = non_neg(arg_int(a, 0))?;
        }
        "watermark" => opt_watermark(o, a)?,
        "watermark_text" => {
            need(a, 1, 1)?;
            match b64_arg(a[0]).and_then(|t| String::from_utf8(t).ok()) {
                Some(t) if t.len() <= 256 => o.watermark.text = t,
                _ => return Err("text must be base64url (max 256 bytes)".into()),
            }
        }
        "watermark_url" => {
            need(a, 1, 1)?;
            o.watermark.image = b64_arg(a[0])
                .and_then(|p| String::from_utf8(p).ok())
                .ok_or("watermark must be a base64url encoded path or URL")?;
        }
        "watermark_size" => {
            need(a, 1, 2)?;
            o.watermark.width = non_neg(arg_int(a, 0))?;
            o.watermark.height = non_neg(arg_int(a, 1))?;
        }
        "watermark_rotate" => {
            need(a, 1, 1)?;
            o.watermark.rotate = arg_float(a, 0)?.rem_euclid(360.0);
        }
        "watermark_shadow" => o.watermark.shadow = float_in(a, 0.0, 100.0)?,
        "quality" => {
            need(a, 1, 1)?;
            o.quality = arg_int(a, 0)?;
            if !(0..=100).contains(&o.quality) {
                return Err("quality must be in [0, 100]".into());
            }
        }
        "format_quality" => opt_format_quality(o, a)?,
        "max_bytes" => {
            need(a, 1, 1)?;
            o.max_bytes = non_neg(arg_int(a, 0))? as i64;
        }
        "format" => {
            need(a, 1, 1)?;
            let t = Type::parse(a[0]);
            if !t.can_save() {
                return Err(format!("unsupported output format {:?}", a[0]));
            }
            o.format = t;
        }
        "strip_metadata" => {
            need(a, 1, 1)?;
            o.strip_metadata = Some(arg_bool(a, 0)?);
        }
        "raw" => {
            need(a, 1, 1)?;
            o.raw = arg_bool(a, 0)?;
        }
        "expires" => {
            need(a, 1, 1)?;
            o.expires = a[0]
                .parse()
                .map_err(|_| format!("invalid integer {:?}", a[0]))?;
            if o.expires <= 0 {
                // 0 or negative would silently disable expiry.
                return Err("expiry must be a positive unix timestamp".into());
            }
        }
        "fallback" => {
            need(a, 1, 1)?;
            o.fallback = b64_arg(a[0])
                .and_then(|p| String::from_utf8(p).ok())
                .ok_or("fallback must be a base64url encoded path")?;
        }
        "max_age" => {
            need(a, 1, 1)?;
            o.max_age = non_neg(arg_int(a, 0))? as i64;
        }
        "cachebuster" => {
            need(a, 1, 1)?;
            o.cache_buster = a[0].to_owned();
        }
        "page" => {
            need(a, 1, 1)?;
            o.page = arg_int(a, 0)?;
            if o.page < 1 {
                return Err("page starts at 1".into());
            }
        }
        "video_time" => opt_video_time(o, a)?,
        _ => return Err(format!("unknown option {name:?}")),
    }
    Ok(())
}

fn opt_resizing_type(o: &mut Options, a: &[&str]) -> Res {
    need(a, 1, 1)?;
    o.resize_type =
        ResizeType::parse(a[0]).ok_or_else(|| format!("unknown resizing type {:?}", a[0]))?;
    Ok(())
}

/// resize:type:width:height:enlarge:extend
fn opt_resize(o: &mut Options, a: &[&str]) -> Res {
    need(a, 1, 5)?;
    if !a[0].is_empty() {
        opt_resizing_type(o, &a[..1])?;
    }
    if a.len() > 1 {
        opt_size(o, &a[1..])?;
    }
    Ok(())
}

/// size:width:height:enlarge:extend
fn opt_size(o: &mut Options, a: &[&str]) -> Res {
    need(a, 1, 4)?;
    if !a[0].is_empty() {
        o.width = non_neg(arg_int(a, 0))?;
    }
    if a.len() > 1 && !a[1].is_empty() {
        o.height = non_neg(arg_int(a, 1))?;
    }
    if a.len() > 2 && !a[2].is_empty() {
        o.enlarge = arg_bool(a, 2)?;
    }
    if a.len() > 3 && !a[3].is_empty() {
        o.extend = arg_bool(a, 3)?;
    }
    Ok(())
}

pub(crate) fn parse_gravity_into(g: &mut Gravity, a: &[&str]) -> Res {
    if a.is_empty() || a[0].is_empty() {
        return Err("gravity type required".into());
    }
    let t = GravityType::parse(a[0]).ok_or_else(|| format!("unknown gravity {:?}", a[0]))?;
    match t {
        _ if t.is_directional() => {
            need(a, 1, 3)?;
            let x = arg_float(a, 1)?;
            let y = arg_float(a, 2)?;
            *g = Gravity {
                kind: t,
                x,
                y,
                ..Default::default()
            };
        }
        GravityType::Smart | GravityType::Face => {
            need(a, 1, 1)?;
            *g = Gravity::new(t);
        }
        GravityType::Focus => {
            need(a, 3, 3)?;
            let x = arg_float(a, 1)?;
            let y = arg_float(a, 2)?;
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return Err("focal point coordinates must be in [0, 1]".into());
            }
            *g = Gravity {
                kind: t,
                x,
                y,
                ..Default::default()
            };
        }
        _ => {
            need(a, 5, 5)?;
            let mut v = [0.0; 4];
            for (i, slot) in v.iter_mut().enumerate() {
                let f = arg_float(a, i + 1)?;
                if !(0.0..=1.0).contains(&f) {
                    return Err("focal region coordinates must be in [0, 1]".into());
                }
                *slot = f;
            }
            if v[2] <= v[0] || v[3] <= v[1] {
                return Err("focal region must have right>left and bottom>top".into());
            }
            *g = Gravity {
                kind: t,
                l: v[0],
                t: v[1],
                r: v[2],
                b: v[3],
                ..Default::default()
            };
        }
    }
    Ok(())
}

/// crop:width:height[:gravity...]
fn opt_crop(o: &mut Options, a: &[&str]) -> Res {
    if a.len() < 2 {
        return Err("crop needs width and height".into());
    }
    let w = arg_float(a, 0)?;
    let h = arg_float(a, 1)?;
    if w < 0.0 || h < 0.0 {
        return Err("crop size must not be negative".into());
    }
    o.crop_w = w;
    o.crop_h = h;
    o.crop_set = w > 0.0 || h > 0.0;
    o.crop_gravity = Gravity::new(GravityType::Center);
    if a.len() > 2 {
        parse_gravity_into(&mut o.crop_gravity, &a[2..])?;
    }
    Ok(())
}

/// padding:top[:right[:bottom[:left]]], CSS shorthand semantics.
fn opt_padding(o: &mut Options, a: &[&str]) -> Res {
    need(a, 1, 4)?;
    let mut v = [0; 4];
    for (i, slot) in v.iter_mut().enumerate().take(a.len()) {
        *slot = non_neg(arg_int(a, i))?;
    }
    match a.len() {
        1 => (v[1], v[2], v[3]) = (v[0], v[0], v[0]),
        2 => (v[2], v[3]) = (v[0], v[1]),
        3 => v[3] = v[1],
        _ => {}
    }
    (o.pad_top, o.pad_right, o.pad_bottom, o.pad_left) = (v[0], v[1], v[2], v[3]);
    Ok(())
}

pub(crate) fn valid_watermark_position(p: &str) -> bool {
    matches!(p, "re" | "ch") || GravityType::parse(p).is_some_and(GravityType::is_directional)
}

/// watermark:opacity:position:x:y:scale; opacity 0 disables it.
fn opt_watermark(o: &mut Options, a: &[&str]) -> Res {
    need(a, 1, 5)?;
    let w = &mut o.watermark;
    w.set = true;
    w.opacity = arg_float(a, 0)?;
    if !(0.0..=1.0).contains(&w.opacity) {
        return Err("opacity must be in [0, 1]".into());
    }
    w.disabled = w.opacity == 0.0;
    if a.len() > 1 && !a[1].is_empty() {
        w.position = a[1].to_owned();
        if !valid_watermark_position(&w.position) {
            return Err(format!("unknown watermark position {:?}", w.position));
        }
    }
    w.x = arg_float(a, 2)?;
    w.y = arg_float(a, 3)?;
    w.scale = arg_float(a, 4)?;
    if !(0.0..=1.0).contains(&w.scale) {
        return Err("scale must be in [0, 1]".into());
    }
    Ok(())
}

/// format_quality:avif:60:webp:75
fn opt_format_quality(o: &mut Options, a: &[&str]) -> Res {
    if a.is_empty() || !a.len().is_multiple_of(2) {
        return Err("expected format:quality pairs".into());
    }
    for pair in a.chunks(2) {
        let t = Type::parse(pair[0]);
        if !t.supports_quality() {
            return Err(format!("format {:?} has no quality setting", pair[0]));
        }
        match pair[1].parse::<i32>() {
            Ok(q) if (1..=100).contains(&q) => {
                o.format_quality.insert(t, q);
            }
            _ => return Err(format!("invalid quality {:?}", pair[1])),
        }
    }
    Ok(())
}

/// video_time:5 (seconds) or video_time:p:10 (percent of duration).
fn opt_video_time(o: &mut Options, a: &[&str]) -> Res {
    need(a, 1, 2)?;
    if a[0] == "p" {
        if a.len() != 2 {
            return Err("percent value required".into());
        }
        match a[1].parse::<f64>() {
            Ok(v) if (0.0..=100.0).contains(&v) => {
                (o.video_pct, o.video_time) = (v, -1.0);
                Ok(())
            }
            _ => Err("percent must be in [0, 100]".into()),
        }
    } else {
        match a[0].parse::<f64>() {
            Ok(v) if v >= 0.0 && v.is_finite() => {
                (o.video_time, o.video_pct) = (v, 0.0);
                Ok(())
            }
            _ => Err("seconds must be a non-negative number".into()),
        }
    }
}

fn parse_color(a: &[&str]) -> Res<Color> {
    match a.len() {
        1 => parse_hex_color(a[0]),
        3 | 4 => {
            let mut v = [0u8, 0, 0, 255];
            for (i, s) in a.iter().enumerate() {
                v[i] = s
                    .parse::<u8>()
                    .map_err(|_| format!("invalid color component {s:?}"))?;
            }
            Ok(Color {
                r: v[0],
                g: v[1],
                b: v[2],
                a: v[3],
            })
        }
        _ => Err("color must be hex (rrggbb[aa]) or r:g:b[:a]".into()),
    }
}

pub fn parse_hex_color(s: &str) -> Res<Color> {
    let s = s.strip_prefix('#').unwrap_or(s);
    let bad = || format!("invalid hex color {s:?}");
    if (s.len() != 6 && s.len() != 8) || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let mut v = u32::from_str_radix(s, 16).map_err(|_| bad())?;
    if s.len() == 6 {
        v = (v << 8) | 0xff;
    }
    Ok(Color {
        r: (v >> 24) as u8,
        g: (v >> 16) as u8,
        b: (v >> 8) as u8,
        a: v as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::urlopts::encrypt;

    fn key() -> Vec<u8> {
        hex::decode("a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90").unwrap()
    }

    fn presets(p: &[(&str, &str)]) -> HashMap<String, String> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn parse_cases() {
        let rules = Rules {
            presets: presets(&[("thumb", "rs:fill:300:200/q:70"), ("sq", "w:50/h:50")]),
            ..Default::default()
        };
        #[allow(clippy::type_complexity)]
        let cases: Vec<(&str, Box<dyn Fn(&Parsed) -> bool>)> = vec![
            (
                "rs:fill:300:200:1/g:sm/samples/a.jpg",
                Box::new(|p| {
                    let o = &p.options;
                    o.resize_type == ResizeType::Fill
                        && o.width == 300
                        && o.height == 200
                        && o.enlarge
                        && o.gravity.kind == GravityType::Smart
                        && p.path == "samples/a.jpg"
                }),
            ),
            (
                "w:100/samples/a.jpg@webp",
                Box::new(|p| p.options.format == Type::WebP && p.path == "samples/a.jpg"),
            ),
            (
                "w:100/samples/user@example.jpg",
                Box::new(|p| p.path == "samples/user@example.jpg"),
            ),
            (
                "pr:thumb/a.jpg",
                Box::new(|p| p.options.width == 300 && p.options.quality == 70),
            ),
            (
                "pr:thumb:sq/a.jpg",
                Box::new(|p| p.options.width == 50 && p.options.quality == 70),
            ),
            (
                "plain/rs:weird/name.jpg",
                Box::new(|p| p.path == "rs:weird/name.jpg"),
            ),
            (
                "g:fp:0.25:0.75/a.jpg",
                Box::new(|p| {
                    p.options.gravity.kind == GravityType::Focus && p.options.gravity.y == 0.75
                }),
            ),
            (
                "g:fr:0.1:0.2:0.3:0.4/a.jpg",
                Box::new(|p| p.options.gravity.r == 0.3),
            ),
            (
                "pd:10:20/a.jpg",
                Box::new(|p| {
                    let o = &p.options;
                    o.pad_top == 10 && o.pad_right == 20 && o.pad_bottom == 10 && o.pad_left == 20
                }),
            ),
            (
                "samples/caf%C3%A9.jpg",
                Box::new(|p| p.path == "samples/café.jpg"),
            ),
            (
                "vt:p:25/v.mp4",
                Box::new(|p| p.options.video_pct == 25.0 && p.options.video_time == -1.0),
            ),
            (
                "bg:ff000080/a.png",
                Box::new(|p| {
                    p.options.background
                        == Some(Color {
                            r: 255,
                            g: 0,
                            b: 0,
                            a: 128,
                        })
                }),
            ),
            (
                "fq:avif:50:webp:70/a.jpg",
                Box::new(|p| p.options.format_quality.get(&Type::Avif) == Some(&50)),
            ),
        ];
        for (input, check) in cases {
            let p = parse(input, &rules).unwrap_or_else(|e| panic!("parse({input}): {e}"));
            assert!(check(&p), "parse({input}): unexpected {p:?}");
        }
        for bad in [
            "bogus:1/a.jpg",
            "w:abc/a.jpg",
            "g:fp:2:0/a.jpg",
            "rot:45/a.jpg",
            "q:101/a.jpg",
            "w:100",
            "pr:nope/a.jpg",
            "f:exe/a.jpg",
            "dpr:0/a.jpg",
        ] {
            assert!(
                matches!(parse(bad, &rules), Err(Error::InvalidUrl(_))),
                "{bad} should fail"
            );
        }
    }

    #[test]
    fn parse_rules() {
        let r = Rules {
            only_presets: true,
            presets: presets(&[("thumb", "w:100")]),
            ..Default::default()
        };
        assert!(parse("pr:thumb/a.jpg", &r).is_ok());
        assert!(parse("w:100/a.jpg", &r).is_err());

        let r = Rules {
            allowed_options: ["width".to_string()].into(),
            ..Default::default()
        };
        assert!(parse("w:100/a.jpg", &r).is_ok());
        assert!(parse("bl:5/a.jpg", &r).is_err());

        let r = Rules {
            allowed_sizes: [(300, 200)].into(),
            ..Default::default()
        };
        assert!(parse("rs:fill:300:200/a.jpg", &r).is_ok());
        assert!(parse("rs:fill:301:200/a.jpg", &r).is_err());

        let r = Rules {
            max_result_dim: 1000,
            ..Default::default()
        };
        assert!(parse("w:600/dpr:2/a.jpg", &r).is_err());

        let enc = encrypt(&key(), "secret/dir/a.jpg").unwrap();
        let r = Rules {
            encryption_key: key(),
            require_encrypted: true,
            ..Default::default()
        };
        let p = parse(&format!("w:100/enc/{enc}@png"), &r).unwrap();
        assert_eq!(p.path, "secret/dir/a.jpg");
        assert!(p.encrypted);
        assert_eq!(p.options.format, Type::Png);
        assert!(parse("w:100/secret/dir/a.jpg", &r).is_err());
    }

    #[test]
    fn absolute_sources() {
        let r = Rules {
            origin: Some(Origin::Http(
                url::Url::parse("https://a.com/media").unwrap(),
            )),
            ..Default::default()
        };
        let b64 = B64.encode("https://a.com/media/dir/a.jpg");
        let (b1, b2) = b64.split_at(16);
        for (input, format) in [
            (
                "w:100/plain/https://a.com/media/dir/a.jpg".into(),
                Type::Unknown,
            ),
            (
                "w:100/plain/https://a.com/media/dir/a.jpg@webp".into(),
                Type::WebP,
            ),
            (
                "w:100/plain/https%3A%2F%2Fa.com%2Fmedia%2Fdir%2Fa.jpg@webp".into(),
                Type::WebP,
            ),
            (format!("w:100/{b64}"), Type::Unknown),
            (format!("w:100/{b1}/{b2}"), Type::Unknown),
            (format!("w:100/{b1}/{b2}.webp"), Type::WebP),
        ] {
            let p = parse(&input, &r).unwrap_or_else(|e| panic!("parse({input}): {e}"));
            assert_eq!(p.path, "dir/a.jpg", "{input}");
            assert_eq!(p.options.format, format, "{input}");
        }

        let outside = B64.encode("https://evil.com/media/a.jpg");
        let no_origin = Rules::default();
        let enc_only = Rules {
            require_encrypted: true,
            ..r.clone()
        };
        for (input, rules) in [
            (outside, &r),
            (format!("{b64}.exe"), &r),
            (b64.clone(), &no_origin),
            (b64.clone(), &enc_only),
            ("plain/https://a.com/media/a.jpg".into(), &enc_only),
        ] {
            assert!(
                matches!(parse(&input, rules), Err(Error::InvalidUrl(_))),
                "{input} should fail"
            );
        }

        for input in ["photos/cats", "YS5qcGc.jpg"] {
            assert_eq!(parse(input, &r).unwrap().path, input);
        }
        assert_eq!(parse(&format!("plain/{b64}"), &r).unwrap().path, b64);
    }

    #[test]
    fn watermark_options() {
        let r = Rules {
            origin: Some(Origin::Http(
                url::Url::parse("https://a.com/media").unwrap(),
            )),
            ..Default::default()
        };
        let wm = |s: &str| {
            parse(&format!("{s}/a.jpg"), &r)
                .unwrap_or_else(|e| panic!("{s}: {e}"))
                .options
                .watermark
        };
        let w = wm("wm:0.5:ch:0.05:-10:0.2");
        assert_eq!((w.position.as_str(), w.x, w.y), ("ch", 0.05, -10.0));
        for src in ["wm/logo.png", "https://a.com/media/wm/logo.png"] {
            for name in ["wmu", "watermark_url"] {
                let w = wm(&format!("{name}:{}", B64.encode(src)));
                assert_eq!(w.image, "wm/logo.png", "{src}");
            }
        }
        let w = wm("wms:100");
        assert_eq!((w.width, w.height), (100, 0));
        let w = wm("watermark_size::50");
        assert_eq!((w.width, w.height), (0, 50));
        for name in ["wmr", "wm_rot", "watermark_rotate"] {
            assert_eq!(wm(&format!("{name}:-45")).rotate, 315.0, "{name}");
        }
        assert_eq!(wm("wmsh:2.5").shadow, 2.5);

        let outside = format!("wmu:{}", B64.encode("https://evil.com/media/a.png"));
        for bad in [
            outside.as_str(),
            "wmu:***",
            "wms:-1:0",
            "wmr:x",
            "wmsh:-1",
            "wmsh:101",
            "wm:0.5:xx",
        ] {
            assert!(
                matches!(
                    parse(&format!("{bad}/a.jpg"), &r),
                    Err(Error::InvalidUrl(_))
                ),
                "{bad} should fail"
            );
        }

        let mut seen = HashSet::new();
        for s in ["wmu:YQ", "wmu:Yg", "wms:1:0", "wms:0:1", "wmr:1", "wmsh:1"] {
            let o = parse(&format!("{s}/a.jpg"), &r).unwrap().options;
            assert!(seen.insert(o.canonical()), "{s} collides");
        }
    }

    #[test]
    fn watermark_url_rules() {
        let url = format!("wmu:{}", B64.encode("wm/logo.png"));
        let enc = encrypt(&key(), "a.jpg").unwrap();
        let r = Rules {
            encryption_key: key(),
            require_encrypted: true,
            presets: presets(&[("mark", &url)]),
            ..Default::default()
        };
        assert!(parse(&format!("{url}/enc/{enc}"), &r).is_err());
        let p = parse(&format!("pr:mark/enc/{enc}"), &r).unwrap();
        assert_eq!(p.options.watermark.image, "wm/logo.png");

        let r = Rules {
            allowed_options: ["watermark".to_string()].into(),
            ..Default::default()
        };
        assert!(parse("wm:1/a.jpg", &r).is_ok());
        assert!(parse(&format!("{url}/a.jpg"), &r).is_err());
    }

    #[test]
    fn canonical_stable() {
        let a = parse("w:300/h:200/q:80/a.jpg", &Rules::default()).unwrap();
        let b = parse("q:80/s:300:200/a.jpg", &Rules::default()).unwrap();
        assert_eq!(a.options.canonical(), b.options.canonical());
        let c = parse("q:81/s:300:200/a.jpg", &Rules::default()).unwrap();
        assert_ne!(a.options.canonical(), c.options.canonical());
    }

    #[test]
    fn padding_counts_towards_max_result_dim() {
        let r = Rules {
            max_result_dim: 1000,
            ..Default::default()
        };
        for ok in ["pd:100/a.png", "w:800/pd:100/a.png", "pd:200/dpr:2/a.png"] {
            assert!(parse(ok, &r).is_ok(), "{ok}");
        }
        for bad in [
            "pd:501/a.png",
            "pd:0:600/a.png",
            "w:900/pd:0:60/a.png",
            "pd:300/dpr:2/a.png",
        ] {
            assert!(matches!(parse(bad, &r), Err(Error::InvalidUrl(_))), "{bad}");
        }
    }

    #[test]
    fn expiry_must_be_positive() {
        for bad in ["exp:0/a.png", "exp:-1/a.png"] {
            assert!(
                matches!(parse(bad, &Rules::default()), Err(Error::InvalidUrl(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn non_finite_numbers_rejected() {
        for bad in ["bl:NaN/a.png", "g:ce:inf:0/a.png", "dpr:nan/a.png"] {
            assert!(parse(bad, &Rules::default()).is_err(), "{bad}");
        }
    }
}
