//! GIF to GIF through gifsicle. Resizing inside the palette costs a fraction of decoding every
//! frame, resizing it in RGB and quantising it again, and the files come out smaller.

use super::geometry::{directional, fill_crop, offset_px, resize_scales};
use crate::media::GifOps;
use crate::smart;
use crate::urlopts::{GravityType, Options};

/// The gifsicle run that gives the same geometry as the pipeline, or None when the
/// request needs something only libvips does (filters, padding, trim, smart crop...).
pub fn plan(o: &Options, w: i32, h: i32, strip: bool) -> Option<GifOps> {
    let geometry_only = !o.trim_set
        && !o.crop_set
        && !o.extend
        && o.rotate == 0
        && o.background.is_none()
        && (o.pad_top, o.pad_right, o.pad_bottom, o.pad_left) == (0, 0, 0, 0)
        && o.blur == 0.0
        && o.sharpen == 0.0
        && o.pixelate <= 1
        && o.brightness == 0
        && (o.contrast == 0.0 || o.contrast == 1.0)
        && (o.saturation == 0.0 || o.saturation == 1.0)
        && !o.grayscale
        && o.round_radius == 0;
    if !geometry_only || w <= 0 || h <= 0 {
        return None;
    }
    let (rt, hs, vs) = resize_scales(o, w, h, o.enlarge);
    let rw = ((w as f64 * hs).round() as i32).max(1);
    let rh = ((h as f64 * vs).round() as i32).max(1);
    let (cw, ch, need) = fill_crop(o, rt, rw, rh);
    let mut crop = None;
    if need {
        let g = o.gravity;
        let (x, y) = match g.kind {
            GravityType::Smart | GravityType::Face => return None,
            GravityType::Focus => {
                smart::focus_offset(rw, rh, cw, ch, g.x * rw as f64, g.y * rh as f64)
            }
            GravityType::Region => smart::focus_offset(
                rw,
                rh,
                cw,
                ch,
                (g.l + g.r) / 2.0 * rw as f64,
                (g.t + g.b) / 2.0 * rh as f64,
            ),
            k => directional(
                k,
                rw,
                rh,
                cw,
                ch,
                offset_px(g.x, rw, o.dpr),
                offset_px(g.y, rh, o.dpr),
            ),
        };
        // gifsicle crops before it resizes: map the window back to source pixels.
        let sx = ((x as f64 / hs).round() as i32).clamp(0, w - 1);
        let sy = ((y as f64 / vs).round() as i32).clamp(0, h - 1);
        let sw = ((cw as f64 / hs).round() as i32).clamp(1, w - sx);
        let sh = ((ch as f64 / vs).round() as i32).clamp(1, h - sy);
        crop = Some((sx, sy, sw, sh));
    }
    Some(GifOps {
        crop,
        width: cw,
        height: ch,
        flip_h: o.flip_h,
        flip_v: o.flip_v,
        strip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::urlopts::{Rules, parse};

    fn opts(path: &str) -> Options {
        parse(path, &Rules::default()).unwrap().options
    }

    #[test]
    fn geometry() {
        // (url, source size, crop, output size)
        let cases = [
            ("w:200/a.gif", (400, 400), None, (200, 200)),
            ("rs:fit:200:0/a.gif", (400, 300), None, (200, 150)),
            (
                "rs:fill:200:100/a.gif",
                (400, 400),
                Some((0, 100, 400, 200)),
                (200, 100),
            ),
            (
                "rs:fill:200:100/g:no/a.gif",
                (400, 400),
                Some((0, 0, 400, 200)),
                (200, 100),
            ),
            ("rs:force:100:300/a.gif", (400, 400), None, (100, 300)),
            // No enlargement unless asked.
            ("w:800/a.gif", (400, 400), None, (400, 400)),
            ("w:800/el:1/a.gif", (400, 400), None, (800, 800)),
            ("w:100/dpr:2/a.gif", (400, 400), None, (200, 200)),
            (
                "rs:fill:100:100/g:fp:0:0/a.gif",
                (400, 200),
                Some((0, 0, 200, 200)),
                (100, 100),
            ),
        ];
        for (url, (w, h), crop, size) in cases {
            let p = plan(&opts(url), w, h, true).unwrap_or_else(|| panic!("{url}: no plan"));
            assert_eq!((p.crop, (p.width, p.height)), (crop, size), "{url}");
        }
    }

    #[test]
    fn libvips_only() {
        for url in [
            "rs:fill:100:100/g:sm/a.gif",
            "rs:fill:100:100/g:face/a.gif",
            "w:100/bl:2/a.gif",
            "w:100/pd:10/a.gif",
            "w:100/rot:90/a.gif",
            "w:100/t:10/a.gif",
            "w:100/c:0.5:0.5/a.gif",
            "w:100/rc:10/a.gif",
            "w:100/gs:1/a.gif",
            "w:100/bg:ff0000/a.gif",
        ] {
            assert!(plan(&opts(url), 400, 200, true).is_none(), "{url}");
        }
        // A fill that needs no crop still goes through gifsicle; flips too.
        let p = plan(&opts("rs:fill:400:400/fl:1/a.gif"), 400, 400, false).unwrap();
        assert!(p.flip_h && p.crop.is_none());
    }

    #[test]
    fn args() {
        let p = plan(&opts("rs:fill:200:100/a.gif"), 400, 400, true).unwrap();
        let a = p.args();
        assert!(a.contains(&"--crop=0,100+400x200".to_string()), "{a:?}");
        assert!(a.contains(&"--resize=200x100".to_string()), "{a:?}");
        assert!(a.contains(&"--no-extensions".to_string()), "{a:?}");
        assert_eq!(a.last().map(String::as_str), Some("-"));
    }
}
