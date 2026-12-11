//! Pixel intensity comparison cascade, ported from pigo (github.com/esimov/pigo, MIT, Endre Simo).
//! Only the upright detector and clustering that Tiamat uses.

pub struct Pigo {
    tree_depth: u32,
    tree_num: usize,
    tree_codes: Vec<i8>,
    tree_pred: Vec<f32>,
    tree_threshold: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    pub row: i32,
    pub col: i32,
    pub scale: i32,
    pub q: f32,
}

pub struct CascadeParams<'a> {
    pub min_size: i32,
    pub max_size: i32,
    pub shift_factor: f64,
    pub scale_factor: f64,
    pub pixels: &'a [u8],
    pub rows: i32,
    pub cols: i32,
    pub dim: i32,
}

fn u32_at(b: &[u8], pos: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(pos..pos + 4)?.try_into().ok()?))
}

impl Pigo {
    /// Unpacks a binary cascade file.
    pub fn unpack(packet: &[u8]) -> Result<Pigo, String> {
        let bad = || "truncated cascade".to_string();
        // The first 8 bytes are skipped.
        let mut pos = 8;
        let tree_depth = u32_at(packet, pos).ok_or_else(bad)?;
        pos += 4;
        let tree_num = u32_at(packet, pos).ok_or_else(bad)? as usize;
        pos += 4;
        if tree_depth > 16 {
            return Err("invalid cascade depth".into());
        }
        let leaves = 1usize << tree_depth;
        let code_len = 4 * leaves - 4;
        let mut tree_codes = Vec::with_capacity(tree_num * 4 * leaves);
        let mut tree_pred = Vec::with_capacity(tree_num * leaves);
        let mut tree_threshold = Vec::with_capacity(tree_num);
        for _ in 0..tree_num {
            tree_codes.extend_from_slice(&[0, 0, 0, 0]);
            let code = packet.get(pos..pos + code_len).ok_or_else(bad)?;
            tree_codes.extend(code.iter().map(|&b| b as i8));
            pos += code_len;
            for _ in 0..leaves {
                tree_pred.push(f32::from_bits(u32_at(packet, pos).ok_or_else(bad)?));
                pos += 4;
            }
            tree_threshold.push(f32::from_bits(u32_at(packet, pos).ok_or_else(bad)?));
            pos += 4;
        }
        Ok(Pigo {
            tree_depth,
            tree_num,
            tree_codes,
            tree_pred,
            tree_threshold,
        })
    }

    fn classify_region(&self, r: i32, c: i32, s: i32, pixels: &[u8], dim: i32) -> f32 {
        if self.tree_num == 0 {
            return 0.0;
        }
        let leaves = 1usize << self.tree_depth;
        let (r, c) = (r * 256, c * 256);
        let codes = &self.tree_codes;
        let mut root = 0usize;
        let mut out = 0f32;
        for i in 0..self.tree_num {
            let mut idx = 1usize;
            for _ in 0..self.tree_depth {
                let k = root + 4 * idx;
                let x1 =
                    ((r + codes[k] as i32 * s) >> 8) * dim + ((c + codes[k + 1] as i32 * s) >> 8);
                let x2 = ((r + codes[k + 2] as i32 * s) >> 8) * dim
                    + ((c + codes[k + 3] as i32 * s) >> 8);
                // The window stays inside the image (offset = scale/2+1), so indexes are in bounds.
                idx = 2 * idx + (pixels[x1 as usize] <= pixels[x2 as usize]) as usize;
            }
            out += self.tree_pred[leaves * i + idx - leaves];
            if out <= self.tree_threshold[i] {
                return -1.0;
            }
            root += 4 * leaves;
        }
        out - self.tree_threshold[self.tree_num - 1]
    }

    /// Slides the detection window over the image at every scale.
    pub fn run_cascade(&self, cp: &CascadeParams) -> Vec<Detection> {
        let mut detections = Vec::new();
        let mut scale = cp.min_size;
        while scale <= cp.max_size {
            let step = (cp.shift_factor * scale as f64).max(1.0) as i32;
            let offset = scale / 2 + 1;
            let mut row = offset;
            while row <= cp.rows - offset {
                let mut col = offset;
                while col <= cp.cols - offset {
                    let q = self.classify_region(row, col, scale, cp.pixels, cp.dim);
                    if q > 0.0 {
                        detections.push(Detection { row, col, scale, q });
                    }
                    col += step;
                }
                row += step;
            }
            // Avoid an endless loop when scale*factor rounds back to scale.
            scale = (scale as f64 + 2f64.max(scale as f64 * cp.scale_factor - scale as f64)) as i32;
        }
        detections
    }

    /// Merges overlapping detections (intersection over union above the threshold).
    pub fn cluster_detections(
        &self,
        mut dets: Vec<Detection>,
        iou_threshold: f64,
    ) -> Vec<Detection> {
        dets.sort_by(|a, b| a.q.total_cmp(&b.q));
        let iou = |a: &Detection, b: &Detection| {
            let (r1, c1, s1) = (a.row as f64, a.col as f64, a.scale as f64);
            let (r2, c2, s2) = (b.row as f64, b.col as f64, b.scale as f64);
            let over_r =
                0f64.max((r1 + s1 / 2.0).min(r2 + s2 / 2.0) - (r1 - s1 / 2.0).max(r2 - s2 / 2.0));
            let over_c =
                0f64.max((c1 + s1 / 2.0).min(c2 + s2 / 2.0) - (c1 - s1 / 2.0).max(c2 - s2 / 2.0));
            over_r * over_c / (s1 * s1 + s2 * s2 - over_r * over_c)
        };
        let mut assigned = vec![false; dets.len()];
        let mut clusters = Vec::new();
        for i in 0..dets.len() {
            if assigned[i] {
                continue;
            }
            let (mut r, mut c, mut s, mut n) = (0i32, 0i32, 0i32, 0i32);
            let mut q = 0f32;
            for j in 0..dets.len() {
                if iou(&dets[i], &dets[j]) > iou_threshold {
                    assigned[j] = true;
                    r += dets[j].row;
                    c += dets[j].col;
                    s += dets[j].scale;
                    q += dets[j].q;
                    n += 1;
                }
            }
            if n > 0 {
                clusters.push(Detection {
                    row: r / n,
                    col: c / n,
                    scale: s / n,
                    q,
                });
            }
        }
        clusters
    }
}
