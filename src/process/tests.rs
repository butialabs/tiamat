use std::time::{Duration, Instant};

use super::*;
use crate::urlopts::{Rules, parse};

fn init() {
    vips::init().unwrap();
}

fn svg_color(w: i32, h: i32, rgb: u32) -> Vec<u8> {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="{w}" height="{h}" fill="#{rgb:06x}"/></svg>"##
    )
    .into_bytes()
}

fn svg(w: i32, h: i32) -> Vec<u8> {
    svg_color(w, h, 0xcc0000)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/testdata/site-local/samples/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn run_ctx(
    ctx: Ctx,
    data: &[u8],
    t: Type,
    path: &str,
    site: &config::Options,
) -> Result<ProcessResult> {
    let parsed = parse(path, &Rules::default()).unwrap();
    process(data, &Params::new(&parsed.options, site, t, ctx))
}

fn run(data: &[u8], t: Type, path: &str, site: &config::Options) -> Result<ProcessResult> {
    run_ctx(Ctx::background(), data, t, path, site)
}

fn animated_gif(w: i32, h: i32, frames: u32) -> Vec<u8> {
    init();
    // Distinct colours so the GIF encoder cannot merge identical frames.
    let fs: Vec<Image> = (0..frames)
        .map(|i| {
            Image::load(
                Type::Svg,
                &svg_color(w, h, 0x101010 * (i + 1)),
                LoadOptions::default(),
            )
            .unwrap()
        })
        .collect();
    let mut img = Image::array_join(&fs).unwrap();
    img.set_int("page-height", h);
    img.save(Type::Gif, SaveOptions::default()).unwrap()
}

// Vectors stay under max_src_megapixels; results over max_result_dim fail before evaluation.
#[test]
fn vector_render_is_bounded() {
    init();
    let site = config::Options {
        max_src_megapixels: 1.0,
        ..Default::default()
    };
    let start = Instant::now();
    let err = run(&svg(256, 3000), Type::Svg, "w:4096/a.svg@png", &site).unwrap_err();
    assert!(matches!(err, Error::SourceLimit(_)), "{err:?}");
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "render was not avoided"
    );

    let res = run(
        &svg(400, 2000),
        Type::Svg,
        "rs:force:4096:300/a.svg@png",
        &site,
    )
    .unwrap();
    assert_eq!((res.width, res.height), (4096, 300));
}

#[test]
fn animation_aggregate_limit() {
    let site = config::Options {
        max_animation_mp: 0.5,
        gif_to_mp4: true,
        ..Default::default()
    };
    run(
        &animated_gif(300, 300, 3),
        Type::Gif,
        "w:100/a.gif@webp",
        &site,
    )
    .expect("0.27 MP animation rejected");
    let err = run(
        &animated_gif(300, 300, 10),
        Type::Gif,
        "w:100/a.gif@webp",
        &site,
    )
    .unwrap_err();
    assert!(
        matches!(err, Error::SourceLimit(_)),
        "0.9 MP animation accepted: {err:?}"
    );
    // Enlarging a small animation must not exceed the total budget either.
    let err = run(
        &animated_gif(20, 20, 5),
        Type::Gif,
        "rs:fit:1000:1000/el:1/a.gif@webp",
        &site,
    )
    .unwrap_err();
    assert!(matches!(err, Error::SourceLimit(_)), "{err:?}");
}

#[test]
fn padding_result_bounded() {
    init();
    let site = config::Options {
        max_result_dim: 100,
        ..Default::default()
    };
    let err = run(&svg(10, 10), Type::Svg, "pd:200/a.svg@png", &site).unwrap_err();
    assert!(matches!(err, Error::SourceLimit(_)), "{err:?}");
}

// The deadline aborts libvips mid-evaluation.
#[test]
fn deadline_aborts_evaluation() {
    init();
    let site = config::Options {
        max_result_dim: 0,
        ..Default::default()
    };
    let ctx = Ctx::new(Some(Duration::from_millis(30)));
    // Without a runtime, a thread drives the deadline.
    let c2 = ctx.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        c2.time_out();
    });
    let start = Instant::now();
    let err = run_ctx(ctx, &svg(1, 1), Type::Svg, "pd:4000/a.svg@png", &site).unwrap_err();
    let elapsed = start.elapsed();
    assert_eq!(err, Error::Timeout, "after {elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(600),
        "evaluation ran {elapsed:?} past a 30ms deadline"
    );
}

#[test]
fn formats_and_sizes() {
    init();
    let site = config::Options::default();
    let jpg = fixture("example.jpg");
    for (path, t, w, h) in [
        ("rs:fill:300:200/a.jpg@jpg", Type::Jpeg, 300, 200),
        ("rs:fill:300:200/g:sm/a.jpg@webp", Type::WebP, 300, 200),
        ("rs:fit:200:200/a.jpg@avif", Type::Avif, 0, 0),
        (
            "rs:fill:100:100/pd:10/bg:ff0000/a.jpg@png",
            Type::Png,
            120,
            120,
        ),
        ("rs:fill:120:80/rot:90/a.jpg@jpg", Type::Jpeg, 80, 120),
        ("rs:fill:100:100/rc:20/a.jpg@png", Type::Png, 100, 100),
    ] {
        let r = run(&jpg, Type::Jpeg, path, &site).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(r.kind, t, "{path}");
        assert_eq!(Type::detect(&r.data), t, "{path}");
        if w > 0 {
            assert_eq!((r.width, r.height), (w, h), "{path}");
        }
    }
}

#[test]
fn animated_gif_stays_animated() {
    init();
    let site = config::Options::default();
    let r = run(
        &fixture("earth.gif"),
        Type::Gif,
        "rs:fit:100:0/a.gif",
        &site,
    )
    .unwrap();
    assert_eq!(r.kind, Type::Gif);
    let back = Image::load(
        Type::Gif,
        &r.data,
        LoadOptions {
            n: -1,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(back.pages() > 1);
    assert_eq!(back.width(), 100);
}

#[test]
fn max_bytes_lowers_quality() {
    init();
    let site = config::Options::default();
    let jpg = fixture("person.jpg");
    let full = run(&jpg, Type::Jpeg, "w:800/q:95/a.jpg@jpg", &site).unwrap();
    let limited = run(
        &jpg,
        Type::Jpeg,
        &format!("w:800/q:95/mb:{}/a.jpg@jpg", full.data.len() / 3),
        &site,
    )
    .unwrap();
    assert!(limited.data.len() < full.data.len());
}

#[test]
fn describe_reports_faces() {
    init();
    let info = describe(
        &fixture("person.jpg"),
        Type::Jpeg,
        &config::Options::default(),
    )
    .unwrap();
    assert!(!info.faces.is_empty());
    assert_eq!(info.format, "jpeg");
}

#[test]
fn watermark_text_and_image() {
    init();
    let site = config::Options::default();
    let parsed = parse("rs:fill:300:200/a.jpg@png", &Rules::default()).unwrap();
    let jpg = fixture("example.jpg");
    let logo = load_watermark(&fixture("../wm/logo.png"), &site).unwrap();
    for spec in [
        WatermarkSpec {
            image: None,
            text: "Tiamat".into(),
            font: "sans 12".into(),
            color: crate::urlopts::Color {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            },
            opacity: 0.5,
            position: "soea".into(),
            x: 0.0,
            y: 0.0,
            scale: 0.0,
            width: 0,
            height: 0,
            rotate: 0.0,
            shadow: 0.0,
        },
        WatermarkSpec {
            image: Some(std::sync::Arc::new(logo)),
            text: String::new(),
            font: String::new(),
            color: crate::urlopts::Color {
                r: 0,
                g: 0,
                b: 0,
                a: 255,
            },
            opacity: 1.0,
            position: "re".into(),
            x: 0.0,
            y: 0.0,
            scale: 0.2,
            width: 0,
            height: 0,
            rotate: 0.0,
            shadow: 0.0,
        },
    ] {
        let mut p = Params::new(&parsed.options, &site, Type::Jpeg, Ctx::background());
        p.watermark = Some(spec);
        let r = process(&jpg, &p).unwrap();
        assert_eq!((r.width, r.height), (300, 200));
    }
}

/// Opaque blue mark at the top left.
fn blue_mark(w: i32, h: i32) -> WatermarkSpec {
    init();
    let img = load_watermark(&svg_color(w, h, 0x0000ff), &config::Options::default()).unwrap();
    WatermarkSpec {
        image: Some(Arc::new(img)),
        text: String::new(),
        font: String::new(),
        color: crate::urlopts::Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        },
        opacity: 1.0,
        position: "nowe".into(),
        x: 0.0,
        y: 0.0,
        scale: 0.0,
        width: 0,
        height: 0,
        rotate: 0.0,
        shadow: 0.0,
    }
}

/// Marks a 200x100 white PNG and returns a pixel reader.
fn marked(w: i32, h: i32, edit: impl Fn(&mut WatermarkSpec)) -> impl Fn(i32, i32) -> [u8; 3] {
    let mut spec = blue_mark(w, h);
    edit(&mut spec);
    let site = config::Options::default();
    let o = parse("f:png/a.svg", &Rules::default()).unwrap().options;
    let mut p = Params::new(&o, &site, Type::Svg, Ctx::background());
    p.watermark = Some(spec);
    let r = process(&svg_color(200, 100, 0xffffff), &p).unwrap();
    assert_eq!((r.width, r.height), (200, 100));
    let mut img = Image::load(Type::Png, &r.data, LoadOptions::default()).unwrap();
    img.drop_alpha().unwrap();
    let px = img.raw_bytes().unwrap();
    move |x, y| {
        let i = ((y * 200 + x) * 3) as usize;
        [px[i], px[i + 1], px[i + 2]]
    }
}

const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255, 255, 255];

#[test]
fn watermark_tiles() {
    // 20x10 marks, 20 px (10%) and 10 px apart.
    let at = marked(20, 10, |s| {
        (s.position, s.x, s.y) = ("re".into(), 0.1, 10.0);
    });
    for (x, y, want) in [
        (10, 5, BLUE),
        (30, 5, WHITE),
        (50, 5, BLUE),
        (10, 15, WHITE),
        (10, 25, BLUE),
    ] {
        assert_eq!(at(x, y), want, "re {x},{y}");
    }
    let at = marked(20, 10, |s| s.position = "ch".into());
    for (x, y, want) in [
        (10, 5, BLUE),
        (30, 5, WHITE),
        (10, 15, WHITE),
        (30, 15, BLUE),
        (50, 5, BLUE),
        (190, 95, BLUE),
    ] {
        assert_eq!(at(x, y), want, "ch {x},{y}");
    }
}

#[test]
fn watermark_size_and_offsets() {
    let at = marked(20, 10, |s| s.width = 80);
    assert_eq!((at(75, 35), at(85, 5), at(5, 45)), (BLUE, WHITE, WHITE));
    // Bounded by the canvas.
    let at = marked(10, 10, |s| s.width = i32::MAX);
    assert_eq!((at(95, 95), at(105, 50)), (BLUE, WHITE));
    let _ = marked(200, 2, |s| s.width = 1);
    let at = marked(20, 10, |s| (s.x, s.y) = (0.5, 0.5));
    assert_eq!((at(110, 55), at(90, 55)), (BLUE, WHITE));
}

#[test]
fn watermark_rotation_and_shadow() {
    let at = marked(60, 20, |s| s.rotate = 90.0);
    assert_eq!((at(10, 55), at(30, 10)), (BLUE, WHITE));

    let at = marked(40, 40, |s| {
        (s.position, s.rotate) = ("ce".into(), 45.0);
    });
    assert_eq!((at(100, 50), at(75, 25)), (BLUE, WHITE));
    // A dark fringe would lower the blue channel.
    for y in 0..100 {
        for x in 0..200 {
            assert!(at(x, y)[2] >= 250, "fringe at {x},{y}: {:?}", at(x, y));
        }
    }

    let at = marked(40, 40, |s| {
        (s.position, s.shadow) = ("ce".into(), 4.0);
    });
    assert_eq!((at(100, 50), at(60, 50)), (BLUE, WHITE));
    let [r, g, b] = at(78, 50);
    assert!(r == g && g == b && r < 230, "no shadow: {r},{g},{b}");
}

#[test]
fn watermark_on_every_frame() {
    let gif = animated_gif(100, 100, 3);
    let site = config::Options::default();
    let o = parse("a.gif@webp", &Rules::default()).unwrap().options;
    let mut p = Params::new(&o, &site, Type::Gif, Ctx::background());
    p.watermark = Some(WatermarkSpec {
        position: "ce".into(),
        rotate: 30.0,
        shadow: 2.0,
        ..blue_mark(30, 30)
    });
    let r = process(&gif, &p).unwrap();
    let all = LoadOptions {
        n: -1,
        ..Default::default()
    };
    let mut img = Image::load(Type::WebP, &r.data, all).unwrap();
    assert_eq!(img.pages(), 3);
    img.drop_alpha().unwrap();
    let px = img.raw_bytes().unwrap();
    for frame in 0..3 {
        let i = ((frame * 100 + 50) * 100 + 50) * 3;
        assert!(
            px[i + 2] > 200 && px[i] < 60,
            "frame {frame}: {:?}",
            &px[i..i + 3]
        );
    }
}

// GIF to GIF through gifsicle keeps every frame and the pipeline's geometry.
#[test]
fn gif_through_gifsicle() {
    init();
    let tmp = std::env::temp_dir().display().to_string();
    let ff = Arc::new(FFmpeg::new("ffmpeg", "ffprobe", &tmp, 1).with_gifsicle("gifsicle"));
    if ff.gifsicle.is_none() {
        eprintln!("gifsicle not installed, skipping");
        return;
    }
    let data = fixture("earth.gif");
    let site = config::Options::default();
    for (path, want) in [
        ("rs:fill:200:100/a.gif@gif", (200, 100)),
        ("w:150/fl:1/a.gif@gif", (150, 150)),
        ("rs:fill:120:120/g:sm/a.gif@gif", (120, 120)), // libvips: smart crop
    ] {
        let o = parse(path, &Rules::default()).unwrap().options;
        let mut p = Params::new(&o, &site, Type::Gif, Ctx::background());
        p.ffmpeg = Some(ff.clone());
        let r = process(&data, &p).unwrap();
        let img = Image::load(
            Type::Gif,
            &r.data,
            LoadOptions {
                n: -1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            (img.width(), img.page_height(), img.pages()),
            (want.0, want.1, 44),
            "{path}"
        );
        assert_eq!((r.width, r.height), want, "{path}");
        let v = process(&data, &Params::new(&o, &site, Type::Gif, Ctx::background())).unwrap();
        assert_eq!((v.width, v.height), want, "{path}: libvips geometry");
    }
    // The animation budget still applies before gifsicle runs.
    let small = config::Options {
        max_animation_mp: 0.5,
        ..Default::default()
    };
    let o = parse("w:200/a.gif@gif", &Rules::default()).unwrap().options;
    let mut p = Params::new(&o, &small, Type::Gif, Ctx::background());
    p.ffmpeg = Some(ff);
    assert!(matches!(process(&data, &p), Err(Error::SourceLimit(_))));
}
