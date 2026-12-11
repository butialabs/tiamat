use crate::urlopts::{GravityType, Options, ResizeType};

/// Turns "auto" into fill or fit depending on orientations.
pub fn resolve_type(o: &Options, w: i32, h: i32) -> ResizeType {
    if o.resize_type != ResizeType::Auto {
        return o.resize_type;
    }
    if o.width == 0 || o.height == 0 {
        return ResizeType::Fit;
    }
    if (w >= h) == (o.width >= o.height) {
        ResizeType::Fill
    } else {
        ResizeType::Fit
    }
}

/// The x/y scale for a w x h image, before any fill crop.
pub fn resize_scales(o: &Options, w: i32, h: i32, enlarge: bool) -> (ResizeType, f64, f64) {
    let rt = resolve_type(o, w, h);
    let (tw, th) = (o.width as f64 * o.dpr, o.height as f64 * o.dpr);
    if tw == 0.0 && th == 0.0 {
        return (rt, 1.0, 1.0);
    }
    let (wr, hr) = (tw / w as f64, th / h as f64);
    let (mut hs, mut vs) = match rt {
        ResizeType::Force => (
            if tw == 0.0 { hr } else { wr },
            if th == 0.0 { wr } else { hr },
        ),
        _ if tw == 0.0 => (hr, hr),
        _ if th == 0.0 => (wr, wr),
        ResizeType::Fill | ResizeType::FillDown => {
            let s = wr.max(hr);
            (s, s)
        }
        _ => {
            let s = wr.min(hr);
            (s, s)
        }
    };
    if !enlarge {
        hs = hs.min(1.0);
        vs = vs.min(1.0);
    }
    // Never produce an empty axis.
    (rt, hs.max(1.0 / w as f64), vs.max(1.0 / h as f64))
}

/// Estimates the final scale for shrink-on-load decisions.
pub fn target_scale(o: &Options, w: i32, h: i32) -> f64 {
    let (_, hs, vs) = resize_scales(o, w, h, true);
    hs.max(vs)
}

/// The crop window after a fill resize.
pub fn fill_crop(o: &Options, rt: ResizeType, w: i32, h: i32) -> (i32, i32, bool) {
    if !matches!(rt, ResizeType::Fill | ResizeType::FillDown) || o.width == 0 || o.height == 0 {
        return (w, h, false);
    }
    let tw = (o.width as f64 * o.dpr).round() as i32;
    let th = (o.height as f64 * o.dpr).round() as i32;
    let (mut cw, mut ch) = (tw.min(w), th.min(h));
    if rt == ResizeType::FillDown && (tw > w || th > h) {
        // The image is smaller than requested: keep the requested aspect ratio.
        let ratio = tw as f64 / th as f64;
        if w as f64 / h as f64 > ratio {
            (ch, cw) = (h, (h as f64 * ratio).round() as i32);
        } else {
            (cw, ch) = (w, (w as f64 / ratio).round() as i32);
        }
    }
    let (cw, ch) = (cw.max(1), ch.max(1));
    (cw, ch, cw < w || ch < h)
}

/// 0 = full axis, <=1 fraction, >1 source pixels (scaled by prescale).
pub fn crop_dim(v: f64, full: i32, prescale: f64) -> i32 {
    if v <= 0.0 {
        full
    } else if v <= 1.0 {
        ((v * full as f64).round() as i32).clamp(1, full.max(1))
    } else {
        ((v * prescale).round() as i32).clamp(1, full.max(1))
    }
}

/// Values in (-1, 1) are fractions, others pixels scaled by dpr.
pub fn offset_px(v: f64, axis: i32, dpr: f64) -> i32 {
    if v != 0.0 && v.abs() < 1.0 {
        (v * axis as f64).round() as i32
    } else {
        (v * dpr).round() as i32
    }
}

/// Places an iw x ih box inside ow x oh by compass gravity.
pub fn directional(
    t: GravityType,
    ow: i32,
    oh: i32,
    iw: i32,
    ih: i32,
    ox: i32,
    oy: i32,
) -> (i32, i32) {
    use GravityType::*;
    let (cx, cy) = ((ow - iw) / 2, (oh - ih) / 2);
    let (right, bottom) = (ow - iw, oh - ih);
    let (x, y) = match t {
        North => (cx + ox, oy),
        South => (cx + ox, bottom - oy),
        East => (right - ox, cy + oy),
        West => (ox, cy + oy),
        NorthEast => (right - ox, oy),
        NorthWest => (ox, oy),
        SouthEast => (right - ox, bottom - oy),
        SouthWest => (ox, bottom - oy),
        _ => (cx + ox, cy + oy),
    };
    (x.clamp(0, right.max(0)), y.clamp(0, bottom.max(0)))
}

/// The largest DCT shrink that keeps the target resolution.
pub fn jpeg_shrink(scale: f64) -> i32 {
    if scale <= 0.0 || scale >= 1.0 {
        return 1;
    }
    [8, 4, 2]
        .into_iter()
        .find(|&s| 1.0 / scale >= s as f64)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(rt: ResizeType, w: i32, h: i32, enlarge: bool) -> Options {
        Options {
            resize_type: rt,
            width: w,
            height: h,
            enlarge,
            ..Default::default()
        }
    }

    #[test]
    fn scales() {
        use ResizeType::*;
        let cases = [
            (opts(Fit, 400, 400, false), 800, 400, 0.5, 0.5),
            (opts(Fill, 400, 400, false), 800, 400, 1.0, 1.0),
            (opts(Fill, 200, 200, false), 800, 400, 0.5, 0.5),
            (opts(Fit, 1600, 0, false), 800, 400, 1.0, 1.0),
            (opts(Fit, 1600, 0, true), 800, 400, 2.0, 2.0),
            (opts(Force, 400, 400, false), 800, 400, 0.5, 1.0),
            (opts(Fit, 0, 0, false), 800, 400, 1.0, 1.0),
        ];
        for (i, (o, w, h, hs, vs)) in cases.into_iter().enumerate() {
            let (_, ghs, gvs) = resize_scales(&o, w, h, o.enlarge);
            assert_eq!((ghs, gvs), (hs, vs), "#{i}");
        }
    }

    #[test]
    fn fill() {
        let o = opts(ResizeType::Fill, 300, 200, false);
        assert_eq!(fill_crop(&o, ResizeType::Fill, 400, 200), (300, 200, true));
        // fill-down on a small image keeps the requested aspect ratio.
        let o = opts(ResizeType::FillDown, 600, 300, false);
        let (w, h, _) = fill_crop(&o, ResizeType::FillDown, 200, 200);
        assert_eq!((w, h), (200, 100));
    }

    #[test]
    fn compass() {
        use GravityType::*;
        for (g, want) in [
            (Center, (50, 25)),
            (NorthWest, (0, 0)),
            (SouthEast, (100, 50)),
            (East, (100, 25)),
        ] {
            assert_eq!(directional(g, 200, 100, 100, 50, 0, 0), want, "{g:?}");
        }
        // Offsets push inwards from the anchored edge and are clamped.
        assert_eq!(directional(SouthEast, 200, 100, 100, 50, 10, 500), (90, 0));
    }

    #[test]
    fn shrink() {
        for (scale, want) in [(1.0, 1), (0.6, 1), (0.5, 2), (0.2, 4), (0.05, 8)] {
            assert_eq!(jpeg_shrink(scale), want, "{scale}");
        }
    }
}
