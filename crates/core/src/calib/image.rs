//! Minimal grayscale image type used for LED detection.

/// A single-channel image with values nominally in `0..=255`.
#[derive(Clone, Debug, PartialEq)]
pub struct GrayImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl GrayImage {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0.0; width * height],
        }
    }

    /// Convert RGBA bytes to grayscale using the brightest channel (works for any LED
    /// colour), box-downsampling by an integer factor so the width is at most `max_width`.
    pub fn from_rgba(width: usize, height: usize, rgba: &[u8], max_width: usize) -> Self {
        Self::from_pixels(width, height, rgba, 4, max_width)
    }

    pub fn from_rgb(width: usize, height: usize, rgb: &[u8], max_width: usize) -> Self {
        Self::from_pixels(width, height, rgb, 3, max_width)
    }

    fn from_pixels(width: usize, height: usize, px: &[u8], stride: usize, max_width: usize) -> Self {
        if width == 0 || height == 0 || px.len() < width * height * stride {
            return Self::new(width.max(1), height.max(1));
        }
        let k = width.div_ceil(max_width.max(1)).max(1);
        let w = width / k;
        let h = height / k;
        let mut out = Self::new(w.max(1), h.max(1));
        let norm = 1.0 / (k * k) as f32;
        for oy in 0..h {
            for ox in 0..w {
                let mut acc = 0u32;
                for dy in 0..k {
                    let row = (oy * k + dy) * width;
                    for dx in 0..k {
                        let i = (row + ox * k + dx) * stride;
                        acc += px[i].max(px[i + 1]).max(px[i + 2]) as u32;
                    }
                }
                out.data[oy * w + ox] = acc as f32 * norm;
            }
        }
        out
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.width + x]
    }

    pub fn same_size(&self, o: &GrayImage) -> bool {
        self.width == o.width && self.height == o.height
    }

    /// Separable box blur with the given radius (0 = no-op).
    pub fn box_blur(&self, radius: usize) -> GrayImage {
        if radius == 0 {
            return self.clone();
        }
        let (w, h) = (self.width, self.height);
        let mut tmp = vec![0.0f32; w * h];
        let mut out = GrayImage::new(w, h);
        for y in 0..h {
            let row = &self.data[y * w..(y + 1) * w];
            let mut acc = 0.0;
            let mut count = 0usize;
            for x in 0..radius.min(w) {
                acc += row[x];
                count += 1;
            }
            for x in 0..w {
                if x + radius < w {
                    acc += row[x + radius];
                    count += 1;
                }
                if x > radius {
                    acc -= row[x - radius - 1];
                    count -= 1;
                }
                tmp[y * w + x] = acc / count as f32;
            }
        }
        for x in 0..w {
            let mut acc = 0.0;
            let mut count = 0usize;
            for y in 0..radius.min(h) {
                acc += tmp[y * w + x];
                count += 1;
            }
            for y in 0..h {
                if y + radius < h {
                    acc += tmp[(y + radius) * w + x];
                    count += 1;
                }
                if y > radius {
                    acc -= tmp[(y - radius - 1) * w + x];
                    count -= 1;
                }
                out.data[y * w + x] = acc / count as f32;
            }
        }
        out
    }

    /// Pixel-wise `max(0, self - other)`.
    pub fn positive_diff(&self, other: &GrayImage) -> GrayImage {
        let mut out = GrayImage::new(self.width, self.height);
        if self.same_size(other) {
            for (o, (a, b)) in out.data.iter_mut().zip(self.data.iter().zip(&other.data)) {
                *o = (a - b).max(0.0);
            }
        } else {
            out.data.copy_from_slice(&self.data);
        }
        out
    }

    /// Average of several frames (all must be the same size).
    pub fn average(frames: &[GrayImage]) -> Option<GrayImage> {
        let first = frames.first()?;
        let mut out = GrayImage::new(first.width, first.height);
        let mut n = 0.0;
        for f in frames.iter().filter(|f| f.same_size(first)) {
            for (o, v) in out.data.iter_mut().zip(&f.data) {
                *o += v;
            }
            n += 1.0;
        }
        out.data.iter_mut().for_each(|v| *v /= n);
        Some(out)
    }

    /// Expand to RGBA bytes for display, scaling values by `gain`.
    pub fn to_rgba(&self, gain: f32) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.data.len() * 4);
        for &v in &self.data {
            let g = (v * gain).clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[g, g, g, 255]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsample_uses_max_channel() {
        // 4x2 image, every pixel (10, 200, 30, 255) -> 200
        let px: Vec<u8> = (0..8).flat_map(|_| [10u8, 200, 30, 255]).collect();
        let g = GrayImage::from_rgba(4, 2, &px, 2);
        assert_eq!((g.width, g.height), (2, 1));
        assert!(g.data.iter().all(|&v| (v - 200.0).abs() < 1e-3));
    }

    #[test]
    fn blur_preserves_constant() {
        let mut g = GrayImage::new(9, 7);
        g.data.iter_mut().for_each(|v| *v = 5.0);
        let b = g.box_blur(2);
        assert!(b.data.iter().all(|&v| (v - 5.0).abs() < 1e-4));
        let mut p = GrayImage::new(9, 9);
        p.data[4 * 9 + 4] = 9.0;
        let b = p.box_blur(1);
        assert!((b.get(4, 4) - 1.0).abs() < 1e-5);
        assert!((b.get(3, 3) - 1.0).abs() < 1e-5);
        assert_eq!(b.get(2, 2), 0.0);
    }
}
