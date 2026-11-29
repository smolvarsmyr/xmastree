//! A virtual tree photographed by a virtual camera, for demos and end-to-end tests.
//!
//! The camera uses the same angle convention as [`super::reconstruct`]: at view angle `α` the
//! camera sits in direction `(sin α, -cos α)` from the trunk and its image x axis points
//! along `(cos α, sin α)`. LEDs on the far side can be hidden (branches) and some LEDs
//! produce a weaker reflection, so the detector's confidence logic gets exercised.

use crate::color::Rgb;

#[derive(Clone, Debug, PartialEq)]
pub struct SimCamera {
    pub width: usize,
    pub height: usize,
    /// Camera distance from the trunk divided by the tree height.
    pub distance_ratio: f32,
    pub fov_y_deg: f32,
    /// Camera height as a fraction of the tree height.
    pub cam_height: f32,
    /// Per-pixel noise amplitude (0–255).
    pub noise: f32,
    /// Background brightness (0–255).
    pub ambient: f32,
    /// Fraction of LEDs behind the trunk that are hidden by branches.
    pub occlusion: f32,
    /// Fraction of LEDs that also light up a nearby surface.
    pub reflections: f32,
    /// LED glow radius in tree units.
    pub led_size: f32,
}

impl Default for SimCamera {
    fn default() -> Self {
        Self {
            width: 640,
            height: 480,
            distance_ratio: 1.6,
            fov_y_deg: 55.0,
            cam_height: 0.5,
            noise: 6.0,
            ambient: 28.0,
            occlusion: 0.5,
            reflections: 0.02,
            led_size: 0.025,
        }
    }
}

pub struct VirtualTree {
    pub positions: Vec<[f32; 3]>,
    pub camera: SimCamera,
    pub seed: u64,
    height: f32,
    background: std::cell::RefCell<Option<(i64, Vec<u8>)>>,
}

/// Where an LED appears in a view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    pub u: f32,
    pub v: f32,
    /// Blob radius in pixels.
    pub sigma: f32,
    pub visible: bool,
}

fn hash(a: u64, b: u64) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

impl VirtualTree {
    pub fn new(positions: Vec<[f32; 3]>) -> Self {
        let height = positions.iter().map(|p| p[2]).fold(0.0f32, f32::max).max(0.1);
        Self {
            positions,
            camera: SimCamera::default(),
            seed: 1,
            height,
            background: std::cell::RefCell::new(None),
        }
    }

    pub fn led_count(&self) -> usize {
        self.positions.len()
    }

    fn focal(&self) -> f32 {
        0.5 / (self.camera.fov_y_deg.to_radians() / 2.0).tan()
    }

    pub fn project(&self, angle_deg: f32, led: usize) -> Option<Projection> {
        let p = *self.positions.get(led)?;
        let cam = &self.camera;
        let a = angle_deg.to_radians();
        let (ca, sa) = (a.cos(), a.sin());
        let dist = cam.distance_ratio * self.height;
        let lateral = p[0] * ca + p[1] * sa;
        let w = p[0] * sa - p[1] * ca;
        let depth = (dist - w).max(0.05);
        let f = self.focal();
        let aspect = cam.width as f32 / cam.height as f32;
        let u = 0.5 + f * lateral / depth / aspect;
        let v = 0.5 - f * (p[2] - cam.cam_height * self.height) / depth;
        let sigma = (cam.led_size * f * cam.height as f32 / depth).max(1.2);
        let behind = w < -0.25;
        let visible = !(behind && hash(led as u64 + self.seed * 7919, (angle_deg.round() as i64) as u64) < cam.occlusion);
        Some(Projection { u, v, sigma, visible })
    }

    fn background(&self, angle_deg: f32) -> Vec<u8> {
        let key = (angle_deg * 10.0).round() as i64;
        if let Some((k, bg)) = &*self.background.borrow() {
            if *k == key {
                return bg.clone();
            }
        }
        let cam = &self.camera;
        let (w, h) = (cam.width, cam.height);
        let f = self.focal();
        let dist = cam.distance_ratio * self.height;
        let aspect = w as f32 / h as f32;
        let ground_v = 0.5 + f * (cam.cam_height * self.height) / dist;
        let top_v = 0.5 - f * (self.height * 1.05 - cam.cam_height * self.height) / dist;
        let half_base = f * 1.05 / dist / aspect;
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            let vy = (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                let ux = (x as f32 + 0.5) / w as f32;
                let mut base = cam.ambient * (0.75 + 0.25 * (1.0 - vy));
                let mut rgb = [base * 0.95, base * 0.9, base * 0.85];
                if vy > ground_v {
                    base *= 0.6;
                    rgb = [base * 0.8, base * 0.7, base * 0.6];
                }
                // Tree silhouette: a cone from top_v to ground_v.
                if vy > top_v && vy < ground_v {
                    let t = (vy - top_v) / (ground_v - top_v);
                    if (ux - 0.5).abs() < half_base * t {
                        let tex = 0.7 + 0.3 * hash((x / 3) as u64, (y / 3) as u64);
                        rgb = [base * 0.25 * tex, base * 0.75 * tex, base * 0.3 * tex];
                    }
                }
                let i = (y * w + x) * 4;
                out[i] = rgb[0] as u8;
                out[i + 1] = rgb[1] as u8;
                out[i + 2] = rgb[2] as u8;
                out[i + 3] = 255;
            }
        }
        *self.background.borrow_mut() = Some((key, out.clone()));
        out
    }

    /// Render an RGBA frame of the tree from `angle_deg` with the given LED colours.
    pub fn render_rgba(&self, angle_deg: f32, lit: &[Rgb], frame_no: u64) -> Vec<u8> {
        let cam = &self.camera;
        let (w, h) = (cam.width, cam.height);
        let mut img = self.background(angle_deg);

        // Accumulate light in floating point, then add to the background.
        let mut light = vec![0f32; w * h * 3];
        for (i, c) in lit.iter().enumerate().take(self.positions.len()) {
            if c.is_black() {
                continue;
            }
            let Some(pr) = self.project(angle_deg, i) else { continue };
            if !pr.visible {
                continue;
            }
            let cx = pr.u * w as f32;
            let cy = pr.v * h as f32;
            let col = [c.r as f32, c.g as f32, c.b as f32];
            splat(&mut light, w, h, cx, cy, pr.sigma, 1.6, col);
            splat(&mut light, w, h, cx, cy, pr.sigma * 4.0, 0.12, col);
            if hash(i as u64 * 31 + self.seed, 99) < cam.reflections {
                let off = 0.06 * w as f32;
                splat(&mut light, w, h, cx + off, cy + off * 0.3, pr.sigma * 2.5, 0.45, col);
            }
        }

        let mut rng = self.seed.wrapping_mul(0x2545_F491_4F6C_DD1D) ^ frame_no.wrapping_mul(0x9E37_79B9);
        for (px, l) in img.chunks_exact_mut(4).zip(light.chunks_exact(3)) {
            for k in 0..3 {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                let n = ((rng >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 2.0 * cam.noise;
                px[k] = (px[k] as f32 + l[k] + n).clamp(0.0, 255.0) as u8;
            }
        }
        img
    }
}

/// A plausible hand-wound tree: one string of `n` LEDs with constant wire spacing, spiralling
/// up a cone and wandering in and out of the branches. Returned in GIFT coordinates.
pub fn synthetic_tree(n: usize, seed: u64) -> Vec<[f32; 3]> {
    if n == 0 {
        return Vec::new();
    }
    let turns = (n as f32 / 45.0).clamp(3.0, 14.0);
    let height = 3.0f32;
    let samples = (n * 40).max(400);
    let mut dense = Vec::with_capacity(samples + 1);
    for k in 0..=samples {
        let s = k as f32 / samples as f32;
        let wobble = crate::script::noise::simplex3(s as f64 * 25.0, seed as f64 * 13.7, 0.0) as f32;
        let r = (1.0 - 0.9 * s) * (0.78 + 0.22 * wobble);
        let a = s * turns * std::f32::consts::TAU + 0.15 * wobble;
        let z = s * height + 0.04 * crate::script::noise::simplex3(s as f64 * 40.0, 3.0, seed as f64) as f32;
        dense.push([r * a.cos(), r * a.sin(), z]);
    }
    let mut cum = vec![0.0f32; dense.len()];
    for k in 1..dense.len() {
        let (a, b) = (dense[k - 1], dense[k]);
        cum[k] = cum[k - 1] + ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
    }
    let total = *cum.last().unwrap();
    let mut out = Vec::with_capacity(n);
    let mut k = 0;
    for i in 0..n {
        let target = if n > 1 { total * i as f32 / (n - 1) as f32 } else { 0.0 };
        while k + 1 < cum.len() && cum[k + 1] < target {
            k += 1;
        }
        let j = (k + 1).min(dense.len() - 1);
        let span = (cum[j] - cum[k]).max(1e-9);
        let t = ((target - cum[k]) / span).clamp(0.0, 1.0);
        let (a, b) = (dense[k], dense[j]);
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]);
    }
    crate::layout::normalize_gift(&mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn splat(buf: &mut [f32], w: usize, h: usize, cx: f32, cy: f32, sigma: f32, gain: f32, col: [f32; 3]) {
    let r = (sigma * 3.0).ceil() as isize;
    let x0 = (cx as isize - r).max(0);
    let x1 = (cx as isize + r).min(w as isize - 1);
    let y0 = (cy as isize - r).max(0);
    let y1 = (cy as isize + r).min(h as isize - 1);
    let inv = 1.0 / (2.0 * sigma * sigma);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let g = gain * (-(dx * dx + dy * dy) * inv).exp();
            if g < 0.002 {
                continue;
            }
            let i = (y as usize * w + x as usize) * 3;
            buf[i] += col[0] * g;
            buf[i + 1] += col[1] * g;
            buf[i + 2] += col[2] * g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calib::image::GrayImage;
    use crate::calib::reconstruct::{SolveOptions, solve};
    use crate::calib::scan::{Phase, ScanSettings, Scanner};
    use crate::calib::ScanView;
    use crate::layout::Project;

    #[test]
    fn projection_matches_render() {
        let tree = VirtualTree::new(Project::matt_parker_2021().leds);
        let mut lit = vec![Rgb::BLACK; 500];
        lit[200] = Rgb::WHITE;
        let p = tree.project(0.0, 200).unwrap();
        let img = tree.render_rgba(0.0, &lit, 1);
        let dark = tree.render_rgba(0.0, &[], 2);
        let g = GrayImage::from_rgba(640, 480, &img, 640);
        let d = GrayImage::from_rgba(640, 480, &dark, 640);
        let det = crate::calib::detect::detect(&d, &g, &Default::default());
        if p.visible {
            let det = det.expect("visible LED detected");
            assert!((det.u - p.u).abs() < 0.003 && (det.v - p.v).abs() < 0.003, "{det:?} vs {p:?}");
        }
    }

    #[test]
    fn synthetic_tree_has_even_spacing() {
        let t = synthetic_tree(400, 3);
        assert_eq!(t.len(), 400);
        let gaps: Vec<f32> = t
            .windows(2)
            .map(|w| ((w[0][0] - w[1][0]).powi(2) + (w[0][1] - w[1][1]).powi(2) + (w[0][2] - w[1][2]).powi(2)).sqrt())
            .collect();
        let max = gaps.iter().cloned().fold(0.0, f32::max);
        let med = crate::calib::fix::typical_gap(&t, &[], None);
        assert!(max < med * 1.6, "max gap {max} vs median {med}");
        assert!(crate::calib::fix::find_outliers(&t, &[], 2.5).is_empty());
    }

    /// Scan one view like the app does: frames are captured at `fps`, show the lights as they
    /// were `latency` seconds earlier, and reach the scanner at the app's tick rate, stamped
    /// with the time they were polled (not when they were captured).
    fn scan_view(tree: &VirtualTree, angle: f32, settings: ScanSettings, latency: f64, seed: u64) -> ScanView {
        let n = tree.led_count();
        let (w, h) = (tree.camera.width, tree.camera.height);
        let mut sc = Scanner::new(ScanView::new(angle, w as f32 / h as f32, n), settings);
        sc.start((0..n).collect());
        let mut history: Vec<(f64, Vec<Rgb>)> = vec![(f64::NEG_INFINITY, vec![Rgb::BLACK; n])];
        let (tick, interval) = (0.05, 1.0 / 15.0);
        let (mut t, mut next_capture, mut frame) = (0.0, 0.0, 0u64);
        while sc.phase() != Phase::Done {
            if t >= next_capture {
                let capture = next_capture;
                while next_capture <= t {
                    next_capture += interval;
                }
                let shown = &history.iter().rev().find(|(ht, _)| *ht <= capture - latency).unwrap().1;
                let rgba = tree.render_rgba(angle, shown, frame + seed);
                sc.on_frame(&GrayImage::from_rgba(w, h, &rgba, 640), t);
                frame += 1;
            }
            if let Some(cmd) = sc.poll_command() {
                history.push((t, cmd.frame(n)));
                sc.command_applied(t);
            }
            if sc.phase() == Phase::Review {
                sc.accept(); // a user would look; here accept what was found
            }
            assert!(sc.phase() != Phase::Paused, "scan paused: {}", sc.status);
            t += tick;
            assert!(t < 3600.0, "scan did not finish");
        }
        // The scanner turns everything off at the end.
        if let Some(cmd) = sc.poll_command() {
            history.push((t, cmd.frame(n)));
        }
        assert!(history.last().unwrap().1.iter().all(|c| c.is_black()));
        sc.view
    }

    fn errors(r: &crate::calib::reconstruct::SolveResult, truth: &[[f32; 3]]) -> (f32, f32) {
        let mut errs: Vec<f32> = r
            .positions
            .iter()
            .zip(truth)
            .map(|(a, b)| ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt())
            .collect();
        errs.sort_by(|a, b| a.total_cmp(b));
        (errs[errs.len() / 2], errs[errs.len() * 9 / 10])
    }

    fn scan_all(tree: &VirtualTree, settings: &ScanSettings, latency: f64) -> Vec<ScanView> {
        [0.0f32, 90.0, 180.0, 270.0]
            .into_iter()
            .enumerate()
            .map(|(k, angle)| scan_view(tree, angle, settings.clone(), latency, k as u64 * 100_000))
            .collect()
    }

    /// Full pipeline with a slow (phone-like) camera: scanner + detector on simulated frames
    /// for four views, then the 3D solve.
    #[test]
    fn end_to_end_scan_and_solve() {
        let truth = synthetic_tree(250, 11);
        let mut tree = VirtualTree::new(truth.clone());
        tree.camera.width = 400;
        tree.camera.height = 300;
        let views = scan_all(&tree, &ScanSettings::default(), 0.3);
        let r = solve(&views, truth.len(), &SolveOptions::default()).unwrap();
        let (med, p90) = errors(&r, &truth);
        eprintln!(
            "e2e: found {:?}, median {med:.4} p90 {p90:.4} ratio {:?} measured {} partial {} interp {} fixed {} rejected {}",
            views.iter().map(|v| v.detected()).collect::<Vec<_>>(),
            r.camera_ratio,
            r.count(crate::calib::reconstruct::LedStatus::Measured),
            r.count(crate::calib::reconstruct::LedStatus::Partial),
            r.count(crate::calib::reconstruct::LedStatus::Interpolated),
            r.count(crate::calib::reconstruct::LedStatus::Fixed),
            r.rejected
        );
        assert!(med < 0.04, "median error {med}");
        assert!(p90 < 0.1, "p90 error {p90}");
        let ratio = r.camera_ratio.expect("perspective detected");
        assert!((ratio - 1.6).abs() < 0.25, "camera ratio {ratio}");
    }

    /// Even with the delay measurement off and a settle time shorter than the camera delay,
    /// the stale-frame guard keeps most LEDs right.
    #[test]
    fn stale_frame_guard_limits_damage() {
        let truth = synthetic_tree(120, 5);
        let mut tree = VirtualTree::new(truth.clone());
        tree.camera.width = 400;
        tree.camera.height = 300;
        let settings = ScanSettings { measure_latency: false, settle_ms: 200, ..Default::default() };
        let views = scan_all(&tree, &settings, 0.25);
        let r = solve(&views, truth.len(), &SolveOptions::default()).unwrap();
        let (med, p90) = errors(&r, &truth);
        eprintln!("stale guard: median {med:.4} p90 {p90:.4} rejected {}", r.rejected);
        assert!(med < 0.05, "median error {med}");
    }
}
