//! Crop focus: face detection (pigo cascade) and focal points.

mod pigo;

use std::num::NonZeroUsize;
use std::sync::{Mutex, OnceLock};

use lru::LruCache;
use serde::Serialize;

use crate::vips::{Image, Result};
use pigo::{CascadeParams, Pigo};

/// The pigo frontal face cascade (MIT, Endre Simo).
static CASCADE: &[u8] = include_bytes!("../../smart/facefinder");

fn classifier() -> &'static Pigo {
    static C: OnceLock<Pigo> = OnceLock::new();
    C.get_or_init(|| Pigo::unpack(CASCADE).expect("embedded cascade is valid"))
}

/// A face box in normalized coordinates (0..1 of the analysed image).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    #[serde(serialize_with = "crate::json::whole_f64")]
    pub x: f64,
    #[serde(serialize_with = "crate::json::whole_f64")]
    pub y: f64,
    #[serde(serialize_with = "crate::json::whole_f64")]
    pub w: f64,
    #[serde(serialize_with = "crate::json::whole_f64")]
    pub h: f64,
}

const DETECT_SIZE: f64 = 480.0;

/// Face boxes normalized to img's dimensions.
pub fn detect_faces(img: &Image) -> Result<Vec<Rect>> {
    let mut small = img.try_clone()?;
    let s = DETECT_SIZE / img.width().max(img.height()) as f64;
    if s < 1.0 {
        small.resize(s, s)?;
    }
    let (px, w, h) = small.gray_bytes()?;
    Ok(detect_in_gray(&px, w, h))
}

fn detect_in_gray(px: &[u8], w: i32, h: i32) -> Vec<Rect> {
    if w <= 0 || h <= 0 || px.len() < (w * h) as usize {
        return Vec::new();
    }
    let c = classifier();
    let dets = c.run_cascade(&CascadeParams {
        min_size: 20.max(w.min(h) / 20),
        max_size: w.min(h),
        shift_factor: 0.1,
        scale_factor: 1.1,
        pixels: px,
        rows: h,
        cols: w,
        dim: w,
    });
    c.cluster_detections(dets, 0.2)
        .into_iter()
        .filter(|d| d.q >= 5.0)
        .map(|d| {
            let s = d.scale as f64;
            Rect {
                x: (d.col as f64 - s / 2.0) / w as f64,
                y: (d.row as f64 - s / 2.0) / h as f64,
                w: s / w as f64,
                h: s / h as f64,
            }
        })
        .collect()
}

/// Area-weighted face centre; None without faces.
pub fn centroid(faces: &[Rect]) -> Option<(f64, f64)> {
    let (mut sx, mut sy, mut total) = (0.0, 0.0, 0.0);
    for f in faces {
        let a = f.w * f.h;
        sx += (f.x + f.w / 2.0) * a;
        sy += (f.y + f.h / 2.0) * a;
        total += a;
    }
    if total == 0.0 {
        None
    } else {
        Some((sx / total, sy / total))
    }
}

/// Centres a crop_w x crop_h window on (cx, cy), clamped to the image.
pub fn focus_offset(
    img_w: i32,
    img_h: i32,
    crop_w: i32,
    crop_h: i32,
    cx: f64,
    cy: f64,
) -> (i32, i32) {
    let x = (cx - crop_w as f64 / 2.0).round() as i32;
    let y = (cy - crop_h as f64 / 2.0).round() as i32;
    (clamp(x, 0, img_w - crop_w), clamp(y, 0, img_h - crop_h))
}

fn clamp(v: i32, lo: i32, hi: i32) -> i32 {
    if hi < lo { lo } else { v.clamp(lo, hi) }
}

/// A small LRU of detection results.
pub struct FaceCache(Mutex<LruCache<String, Vec<Rect>>>);

impl FaceCache {
    pub fn new(size: usize) -> Self {
        FaceCache(Mutex::new(LruCache::new(
            NonZeroUsize::new(size.max(1)).unwrap(),
        )))
    }
    pub fn get(&self, key: &str) -> Option<Vec<Rect>> {
        self.0.lock().unwrap().get(key).cloned()
    }
    pub fn put(&self, key: String, faces: Vec<Rect>) {
        self.0.lock().unwrap().put(key, faces);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imagetype::Type;
    use crate::vips::{self, LoadOptions};

    fn load(name: &str) -> Image {
        vips::init().unwrap();
        let data = std::fs::read(format!(
            "{}/testdata/site-local/samples/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let mut img = Image::load(Type::detect(&data), &data, LoadOptions::default()).unwrap();
        img.to_srgb().unwrap();
        img
    }

    #[test]
    fn finds_face_in_portrait() {
        let faces = detect_faces(&load("person.jpg")).unwrap();
        assert!(!faces.is_empty(), "no face found in person.jpg");
        let (x, y) = centroid(&faces).unwrap();
        assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y));
    }

    #[test]
    fn no_face_in_landscape() {
        assert!(detect_faces(&load("noface.jpg")).unwrap().is_empty());
    }

    #[test]
    fn focus_offset_clamps() {
        assert_eq!(focus_offset(100, 100, 50, 50, 0.0, 0.0), (0, 0));
        assert_eq!(focus_offset(100, 100, 50, 50, 100.0, 100.0), (50, 50));
        assert_eq!(focus_offset(100, 100, 50, 50, 50.0, 50.0), (25, 25));
        assert_eq!(focus_offset(40, 40, 50, 50, 20.0, 20.0), (0, 0));
    }

    #[test]
    fn face_cache_evicts() {
        let c = FaceCache::new(1);
        c.put("a".into(), vec![]);
        c.put("b".into(), vec![]);
        assert!(c.get("a").is_none());
        assert!(c.get("b").is_some());
    }
}
