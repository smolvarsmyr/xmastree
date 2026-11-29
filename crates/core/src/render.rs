//! A small software renderer that draws the tree's LEDs as glowing points. Used to give AI
//! assistants (over MCP) and the CLI a picture of what a pattern looks like.

use crate::color::Rgb;
use crate::layout::Bounds;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewOptions {
    pub width: u32,
    pub height: u32,
    /// Direction the camera looks from, in degrees around the trunk (0 = from -y, like scan view 0).
    pub azimuth_deg: f32,
    /// Degrees above the horizon.
    pub elevation_deg: f32,
    /// Draw unlit LEDs as faint dots so the tree shape stays visible.
    pub show_unlit: bool,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            width: 240,
            height: 320,
            azimuth_deg: 0.0,
            elevation_deg: 12.0,
            show_unlit: true,
        }
    }
}

/// Camera basis for a view: returns a projection closure `p -> (sx, sy, depth)`.
pub struct Camera {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    focal: f32,
    cx: f32,
    cy: f32,
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Camera {
    /// Frame `bounds` in a `width × height` image from the given direction.
    pub fn framing(bounds: &Bounds, width: f32, height: f32, azimuth_deg: f32, elevation_deg: f32) -> Self {
        let c = bounds.center();
        let half_h = (bounds.max[2] - bounds.min[2]).max(0.1) * 0.5;
        let half_w = (bounds.max[0] - bounds.min[0]).max(bounds.max[1] - bounds.min[1]).max(0.1) * 0.5;
        let az = azimuth_deg.to_radians();
        let el = elevation_deg.to_radians();
        // Direction from the target towards the camera.
        let to_cam = [az.sin() * el.cos(), -az.cos() * el.cos(), el.sin()];
        let dist = (half_h.max(half_w) * 3.2).max(1.0);
        let eye = [c[0] + to_cam[0] * dist, c[1] + to_cam[1] * dist, c[2] + to_cam[2] * dist];
        let fwd = [-to_cam[0], -to_cam[1], -to_cam[2]];
        let right = [az.cos(), az.sin(), 0.0];
        // up = right × fwd
        let up = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];
        let fit_v = height * 0.46 * (dist - half_w) / half_h.max(1e-3);
        let fit_h = width * 0.46 * (dist - half_w) / half_w.max(1e-3);
        Self {
            eye,
            right,
            up,
            fwd,
            focal: fit_v.min(fit_h),
            cx: width * 0.5,
            cy: height * 0.5,
        }
    }

    /// Screen position and depth (distance along the view direction).
    pub fn project(&self, p: [f32; 3]) -> Option<(f32, f32, f32)> {
        let rel = [p[0] - self.eye[0], p[1] - self.eye[1], p[2] - self.eye[2]];
        let depth = dot(rel, self.fwd);
        if depth <= 0.01 {
            return None;
        }
        let x = dot(rel, self.right);
        let y = dot(rel, self.up);
        Some((self.cx + self.focal * x / depth, self.cy - self.focal * y / depth, depth))
    }
}

/// Render one view as RGB bytes.
pub fn render_view(positions: &[[f32; 3]], colors: &[Rgb], opts: &ViewOptions) -> Vec<u8> {
    let (w, h) = (opts.width as usize, opts.height as usize);
    let bounds = Bounds::of(positions);
    let cam = Camera::framing(&bounds, w as f32, h as f32, opts.azimuth_deg, opts.elevation_deg);
    let mut acc = vec![0f32; w * h * 3];
    let size = (w.min(h) as f32 / 160.0).max(0.8);

    // Faint dots for unlit LEDs first (normal blending into the background).
    let mut base = vec![[10u8, 12, 18]; w * h];
    if opts.show_unlit {
        for (i, p) in positions.iter().enumerate() {
            let lit = colors.get(i).is_some_and(|c| !c.is_black());
            if lit {
                continue;
            }
            if let Some((sx, sy, _)) = cam.project(*p) {
                let (x, y) = (sx as isize, sy as isize);
                if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                    base[y as usize * w + x as usize] = [46, 48, 58];
                }
            }
        }
    }

    for (i, p) in positions.iter().enumerate() {
        let Some(c) = colors.get(i) else { continue };
        if c.is_black() {
            continue;
        }
        let Some((sx, sy, depth)) = cam.project(*p) else { continue };
        let scale = (cam.focal / depth / 120.0).clamp(0.5, 2.0);
        let col = [c.r as f32, c.g as f32, c.b as f32];
        splat(&mut acc, w, h, sx, sy, 1.1 * size * scale, 1.0, col);
        splat(&mut acc, w, h, sx, sy, 3.5 * size * scale, 0.18, col);
    }

    let mut out = Vec::with_capacity(w * h * 3);
    for (b, a) in base.iter().zip(acc.chunks_exact(3)) {
        for k in 0..3 {
            out.push((b[k] as f32 + a[k]).min(255.0) as u8);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn splat(buf: &mut [f32], w: usize, h: usize, cx: f32, cy: f32, sigma: f32, gain: f32, col: [f32; 3]) {
    let r = (sigma * 3.0).ceil() as isize;
    let inv = 1.0 / (2.0 * sigma * sigma);
    for y in (cy as isize - r).max(0)..=(cy as isize + r).min(h as isize - 1) {
        for x in (cx as isize - r).max(0)..=(cx as isize + r).min(w as isize - 1) {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let g = gain * (-(dx * dx + dy * dy) * inv).exp();
            let i = (y as usize * w + x as usize) * 3;
            buf[i] += col[0] * g;
            buf[i + 1] += col[1] * g;
            buf[i + 2] += col[2] * g;
        }
    }
}

/// Lay out equally sized RGB tiles in a grid with a gap between them.
pub fn montage(tiles: &[Vec<u8>], tile_w: u32, tile_h: u32, cols: u32) -> (Vec<u8>, u32, u32) {
    let cols = cols.max(1);
    let rows = (tiles.len() as u32).div_ceil(cols).max(1);
    let gap = 4u32;
    let w = cols * tile_w + (cols - 1) * gap;
    let h = rows * tile_h + (rows - 1) * gap;
    let mut out = vec![0u8; (w * h * 3) as usize];
    for px in out.chunks_exact_mut(3) {
        px.copy_from_slice(&[60, 60, 70]);
    }
    for (k, tile) in tiles.iter().enumerate() {
        let (c, r) = (k as u32 % cols, k as u32 / cols);
        let ox = c * (tile_w + gap);
        let oy = r * (tile_h + gap);
        for y in 0..tile_h {
            let src = (y * tile_w * 3) as usize;
            let dst = (((oy + y) * w + ox) * 3) as usize;
            let len = (tile_w * 3) as usize;
            if src + len <= tile.len() {
                out[dst..dst + len].copy_from_slice(&tile[src..src + len]);
            }
        }
    }
    (out, w, h)
}

/// Encode RGB bytes as PNG.
pub fn encode_png(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgb).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Project;

    #[test]
    fn renders_and_encodes() {
        let tree = Project::matt_parker_2021().leds;
        let mut colors = vec![Rgb::BLACK; tree.len()];
        colors[100] = Rgb::new(255, 0, 0);
        let img = render_view(&tree, &colors, &ViewOptions::default());
        assert_eq!(img.len(), 240 * 320 * 3);
        assert!(img.chunks_exact(3).any(|p| p[0] > 200 && p[1] < 100));
        let (m, w, h) = montage(&[img.clone(), img], 240, 320, 2);
        assert_eq!((w, h), (484, 320));
        let png = encode_png(&m, w, h).unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }

    #[test]
    fn camera_orientation() {
        // From the front (azimuth 0), +x is to the right and +z is up.
        let b = Bounds { min: [-1.0, -1.0, 0.0], max: [1.0, 1.0, 3.0] };
        let cam = Camera::framing(&b, 200.0, 300.0, 0.0, 0.0);
        let (x1, _, _) = cam.project([1.0, 0.0, 1.5]).unwrap();
        let (x0, _, _) = cam.project([-1.0, 0.0, 1.5]).unwrap();
        let (_, ytop, _) = cam.project([0.0, 0.0, 3.0]).unwrap();
        let (_, ybot, _) = cam.project([0.0, 0.0, 0.0]).unwrap();
        assert!(x1 > x0 && ytop < ybot);
    }
}
