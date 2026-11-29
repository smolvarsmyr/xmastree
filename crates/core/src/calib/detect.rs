//! Find the single lit LED in a frame.
//!
//! The frame is compared against a "dark" reference taken with all LEDs off, so ambient
//! light, the tree and the room cancel out. The brightest blob of the difference image is
//! located with sub-pixel precision (intensity-weighted centroid above half maximum) and
//! scored: a weak peak or a second bright spot elsewhere (a reflection, a person moving)
//! lowers the confidence so the scanner can ask the user.

use super::image::GrayImage;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetectOptions {
    /// Blur radius applied to the difference image (pixels, at processing resolution).
    pub blur_radius: usize,
    /// Minimum brightness increase (0–255) for an LED to count as visible.
    pub min_peak: f32,
    /// Radius of the centroid window as a fraction of the image width.
    pub window: f32,
}

impl Default for DetectOptions {
    fn default() -> Self {
        Self {
            blur_radius: 1,
            min_peak: 25.0,
            window: 0.025,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detection {
    /// Normalised position (0..1 across, 0..1 down).
    pub u: f32,
    pub v: f32,
    /// Brightness increase at the peak (0–255).
    pub peak: f32,
    /// Second-brightest spot outside the blob, relative to the peak (0..1).
    pub second_ratio: f32,
    /// Pixels above half maximum.
    pub area: usize,
    /// Overall score 0..1.
    pub confidence: f32,
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Detect the LED that is lit in `lit` but not in `dark`. Returns `None` when nothing
/// bright enough changed.
pub fn detect(dark: &GrayImage, lit: &GrayImage, opts: &DetectOptions) -> Option<Detection> {
    if !dark.same_size(lit) || lit.width < 4 || lit.height < 4 {
        return None;
    }
    let diff = lit.positive_diff(dark).box_blur(opts.blur_radius);
    let (w, h) = (diff.width, diff.height);

    let (mut peak, mut px, mut py) = (0.0f32, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            let v = diff.data[y * w + x];
            if v > peak {
                peak = v;
                px = x;
                py = y;
            }
        }
    }
    if peak < opts.min_peak {
        return None;
    }

    let r = ((opts.window * w as f32).ceil() as isize).max(3);
    let half = peak * 0.5;
    let (mut sx, mut sy, mut sw, mut area) = (0.0f64, 0.0f64, 0.0f64, 0usize);
    let x0 = (px as isize - r).max(0) as usize;
    let x1 = ((px as isize + r) as usize).min(w - 1);
    let y0 = (py as isize - r).max(0) as usize;
    let y1 = ((py as isize + r) as usize).min(h - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let v = diff.data[y * w + x] - half;
            if v > 0.0 {
                sx += x as f64 * v as f64;
                sy += y as f64 * v as f64;
                sw += v as f64;
                area += 1;
            }
        }
    }
    let (cx, cy) = if sw > 0.0 { (sx / sw, sy / sw) } else { (px as f64, py as f64) };

    // Brightest point well away from the blob.
    let exclude = (r * 2) as f64;
    let mut second = 0.0f32;
    for y in 0..h {
        let dy = y as f64 - cy;
        for x in 0..w {
            let dx = x as f64 - cx;
            if dx * dx + dy * dy > exclude * exclude {
                second = second.max(diff.data[y * w + x]);
            }
        }
    }
    let second_ratio = second / peak;
    let c_peak = smoothstep(opts.min_peak, opts.min_peak * 3.0, peak);
    let c_unique = 1.0 - smoothstep(0.3, 0.75, second_ratio);
    Some(Detection {
        u: ((cx + 0.5) / w as f64) as f32,
        v: ((cy + 0.5) / h as f64) as f32,
        peak,
        second_ratio,
        area,
        confidence: (c_peak * c_unique).clamp(0.0, 1.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(img: &mut GrayImage, cx: f32, cy: f32, sigma: f32, amp: f32) {
        for y in 0..img.height {
            for x in 0..img.width {
                let d2 = (x as f32 - cx).powi(2) + (y as f32 - cy).powi(2);
                img.data[y * img.width + x] += amp * (-d2 / (2.0 * sigma * sigma)).exp();
            }
        }
    }

    fn base() -> GrayImage {
        let mut g = GrayImage::new(160, 120);
        for (i, v) in g.data.iter_mut().enumerate() {
            *v = 20.0 + (i % 7) as f32; // textured background
        }
        g
    }

    #[test]
    fn finds_subpixel_centre() {
        let dark = base();
        let mut lit = dark.clone();
        blob(&mut lit, 50.3, 70.6, 2.5, 180.0);
        let d = detect(&dark, &lit, &DetectOptions::default()).unwrap();
        assert!((d.u * 160.0 - 0.5 - 50.3).abs() < 0.3, "{d:?}");
        assert!((d.v * 120.0 - 0.5 - 70.6).abs() < 0.3, "{d:?}");
        assert!(d.confidence > 0.95);
    }

    #[test]
    fn nothing_lit() {
        let dark = base();
        assert!(detect(&dark, &dark.clone(), &DetectOptions::default()).is_none());
    }

    #[test]
    fn reflection_lowers_confidence() {
        let dark = base();
        let mut lit = dark.clone();
        blob(&mut lit, 30.0, 30.0, 2.0, 150.0);
        blob(&mut lit, 120.0, 90.0, 2.0, 120.0);
        let d = detect(&dark, &lit, &DetectOptions::default()).unwrap();
        assert!(d.confidence < 0.3, "{d:?}");
    }
}
