use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::imagetype::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResizeType {
    #[default]
    Fit,
    Fill,
    FillDown,
    Force,
    Auto,
}

impl ResizeType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "fit" => Self::Fit,
            "fill" => Self::Fill,
            "fill-down" => Self::FillDown,
            "force" => Self::Force,
            "auto" => Self::Auto,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Fill => "fill",
            Self::FillDown => "fill-down",
            Self::Force => "force",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GravityType {
    #[default]
    Center,
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
    Smart,
    Face,
    /// Focal point x:y in 0..1.
    Focus,
    /// Focal region l:t:r:b in 0..1.
    Region,
}

impl GravityType {
    pub fn parse(s: &str) -> Option<Self> {
        use GravityType::*;
        Some(match s {
            "ce" => Center,
            "no" => North,
            "so" => South,
            "ea" => East,
            "we" => West,
            "noea" => NorthEast,
            "nowe" => NorthWest,
            "soea" => SouthEast,
            "sowe" => SouthWest,
            "sm" => Smart,
            "face" => Face,
            "fp" => Focus,
            "fr" => Region,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        use GravityType::*;
        match self {
            Center => "ce",
            North => "no",
            South => "so",
            East => "ea",
            West => "we",
            NorthEast => "noea",
            NorthWest => "nowe",
            SouthEast => "soea",
            SouthWest => "sowe",
            Smart => "sm",
            Face => "face",
            Focus => "fp",
            Region => "fr",
        }
    }

    pub fn is_directional(self) -> bool {
        use GravityType::*;
        matches!(
            self,
            Center | North | South | East | West | NorthEast | NorthWest | SouthEast | SouthWest
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gravity {
    pub kind: GravityType,
    /// Offsets (directional, px) or focal point (fp, 0..1).
    pub x: f64,
    pub y: f64,
    /// Region for fr: left, top, right, bottom in 0..1.
    pub l: f64,
    pub t: f64,
    pub r: f64,
    pub b: f64,
}

impl Gravity {
    pub fn new(kind: GravityType) -> Self {
        Gravity {
            kind,
            ..Default::default()
        }
    }
    pub fn is_directional(&self) -> bool {
        self.kind.is_directional()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// 255 = opaque
    pub a: u8,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Watermark {
    /// Option present in the URL.
    pub set: bool,
    pub disabled: bool,
    pub opacity: f64,
    pub position: String,
    /// px, or a fraction of the result between -1 and 1; spacing for "re" and "ch".
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    /// Per-request text.
    pub text: String,
    /// Path in the site source.
    pub image: String,
    /// Box to fit in, 0 = auto.
    pub width: i32,
    pub height: i32,
    /// Clockwise degrees.
    pub rotate: f64,
    /// Blur sigma, 0 = none.
    pub shadow: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub resize_type: ResizeType,
    pub width: i32,
    pub height: i32,
    pub dpr: f64,
    pub enlarge: bool,
    pub extend: bool,
    pub extend_grav: Gravity,

    pub gravity: Gravity,
    pub gravity_set: bool,

    /// >1 px, <=1 fraction; 0 = full axis.
    pub crop_w: f64,
    pub crop_h: f64,
    pub crop_gravity: Gravity,
    pub crop_set: bool,

    pub trim_threshold: f64,
    pub trim_set: bool,

    pub pad_top: i32,
    pub pad_right: i32,
    pub pad_bottom: i32,
    pub pad_left: i32,

    pub rotate: i32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub background: Option<Color>,

    pub blur: f64,
    pub sharpen: f64,
    pub pixelate: i32,
    pub brightness: i32,
    pub contrast: f64,
    pub saturation: f64,
    pub grayscale: bool,
    pub round_radius: i32,

    pub watermark: Watermark,

    pub quality: i32,
    pub format_quality: BTreeMap<Type, i32>,
    pub max_bytes: i64,
    /// Unknown = negotiate.
    pub format: Type,
    pub strip_metadata: Option<bool>,

    pub raw: bool,
    pub expires: i64,
    /// Relative path in the site source.
    pub fallback: String,
    /// Seconds, -1 = unset.
    pub max_age: i64,
    pub cache_buster: String,

    /// PDF page, 1-based.
    pub page: i32,
    /// Seconds; <0 means percent stored in video_pct.
    pub video_time: f64,
    pub video_pct: f64,

    pub presets: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            resize_type: ResizeType::Fit,
            width: 0,
            height: 0,
            dpr: 1.0,
            enlarge: false,
            extend: false,
            extend_grav: Gravity::new(GravityType::Center),
            gravity: Gravity::new(GravityType::Center),
            gravity_set: false,
            crop_w: 0.0,
            crop_h: 0.0,
            crop_gravity: Gravity::default(),
            crop_set: false,
            trim_threshold: 0.0,
            trim_set: false,
            pad_top: 0,
            pad_right: 0,
            pad_bottom: 0,
            pad_left: 0,
            rotate: 0,
            flip_h: false,
            flip_v: false,
            background: None,
            blur: 0.0,
            sharpen: 0.0,
            pixelate: 0,
            brightness: 0,
            contrast: 0.0,
            saturation: 0.0,
            grayscale: false,
            round_radius: 0,
            watermark: Watermark::default(),
            quality: 0,
            format_quality: BTreeMap::new(),
            max_bytes: 0,
            format: Type::Unknown,
            strip_metadata: None,
            raw: false,
            expires: 0,
            fallback: String::new(),
            max_age: -1,
            cache_buster: String::new(),
            page: 1,
            video_time: -1.0,
            video_pct: 0.0,
            presets: Vec::new(),
        }
    }
}

fn grav(g: &Gravity) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}",
        g.kind.as_str(),
        g.x,
        g.y,
        g.l,
        g.t,
        g.r,
        g.b
    )
}

impl Options {
    /// A stable string of the effective options, for cache keys and ETags.
    pub fn canonical(&self) -> String {
        let mut b = String::with_capacity(256);
        let _ = write!(
            b,
            "rs:{}:{}:{}:{}:{}:{}|dpr:{}|g:{}|",
            self.resize_type.as_str(),
            self.width,
            self.height,
            self.enlarge,
            self.extend,
            grav(&self.extend_grav),
            self.dpr,
            grav(&self.gravity)
        );
        if self.crop_set {
            let _ = write!(
                b,
                "c:{}:{}:{}|",
                self.crop_w,
                self.crop_h,
                grav(&self.crop_gravity)
            );
        }
        if self.trim_set {
            let _ = write!(b, "t:{}|", self.trim_threshold);
        }
        let _ = write!(
            b,
            "pd:{}:{}:{}:{}|rt:{}|fl:{}:{}|",
            self.pad_top,
            self.pad_right,
            self.pad_bottom,
            self.pad_left,
            self.rotate,
            self.flip_h,
            self.flip_v
        );
        if let Some(c) = self.background {
            let _ = write!(b, "bg:{}:{}:{}:{}|", c.r, c.g, c.b, c.a);
        }
        let _ = write!(
            b,
            "f:{}:{}:{}:{}:{}:{}:{}:{}|",
            self.blur,
            self.sharpen,
            self.pixelate,
            self.brightness,
            self.contrast,
            self.saturation,
            self.grayscale,
            self.round_radius
        );
        let w = &self.watermark;
        let _ = write!(
            b,
            "wm:{}:{}:{}:{}:{}:{}:{}:{:?}:{:?}:{}:{}:{}:{}|q:{}|fq:",
            w.set,
            w.disabled,
            w.opacity,
            w.position,
            w.x,
            w.y,
            w.scale,
            w.text,
            w.image,
            w.width,
            w.height,
            w.rotate,
            w.shadow,
            self.quality
        );
        for (t, q) in &self.format_quality {
            let _ = write!(b, "{t}={q},");
        }
        let sm = match self.strip_metadata {
            None => "-",
            Some(true) => "true",
            Some(false) => "false",
        };
        let _ = write!(
            b,
            "|mb:{}|sm:{}|pg:{}|vt:{}:{}",
            self.max_bytes, sm, self.page, self.video_time, self.video_pct
        );
        b
    }
}
