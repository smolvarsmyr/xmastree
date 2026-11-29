//! Turn 2D detections from several views into 3D positions.
//!
//! ## Model
//!
//! Image coordinates are converted to square units of image height: `p = u * aspect`
//! (rightwards) and `q = -v` (upwards). For a view taken from angle `α` the right-pointing
//! image axis is the horizontal direction `(cos α, sin α)` and the direction towards the
//! camera is `(sin α, -cos α)`, so an LED at `(x, y, z)` has
//!
//! ```text
//! lateral a = x cos α + y sin α        depth w = x sin α - y cos α   (towards the camera)
//! p = δ + s · a · g                    q = q_h + (s · z + c - q_h) · g
//! ```
//!
//! where `s` is the view's scale, `δ` the image column of the trunk, `c` a vertical offset,
//! `q_h` the horizon (image centre) and `g = D / (D - w)` the perspective magnification for a
//! camera at distance `D` (`g = 1` for an orthographic camera).
//!
//! The reference view (most detections) fixes the gauge with `s = 1, c = 0`. Heights, view
//! scales, horizontal positions and trunk offsets are then solved by alternating least
//! squares, with robust outlier rejection between rounds. LEDs seen only from parallel
//! directions (e.g. 0° and 180°) get their missing horizontal component from their neighbours
//! along the string. The camera distance can be estimated automatically: with views from
//! opposite sides, only the right distance makes them agree.

use serde::{Deserialize, Serialize};

use super::ScanView;
use super::fix;
use crate::layout::normalize_gift;

const Q_H: f64 = -0.5;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Perspective {
    /// Orthographic camera (fine for a far-away camera with a zoom lens).
    Off,
    /// Estimate the camera distance from the data.
    Auto,
    /// Camera distance divided by the tree height.
    Ratio(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SolveOptions {
    pub perspective: Perspective,
    /// Observations further than this many robust standard deviations are discarded.
    pub outlier_sigma: f32,
    /// First global index of every strip after the first.
    pub chain_breaks: Vec<usize>,
    /// Repair positions that are far from both neighbours along the string.
    pub fix_gaps: bool,
    pub gap_factor: f32,
}

impl Default for SolveOptions {
    fn default() -> Self {
        Self {
            perspective: Perspective::Auto,
            outlier_sigma: 3.5,
            chain_breaks: Vec::new(),
            fix_gaps: true,
            gap_factor: 2.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedStatus {
    /// Seen from at least two sufficiently different directions.
    Measured,
    /// Seen, but only from parallel directions; one horizontal component was interpolated.
    Partial,
    /// Never seen; interpolated from neighbours.
    Interpolated,
    /// Moved by the neighbour-gap repair.
    Fixed,
}

#[derive(Clone, Debug)]
pub struct SolveResult {
    /// GIFT-normalised positions for every LED.
    pub positions: Vec<[f32; 3]>,
    pub status: Vec<LedStatus>,
    /// RMS reprojection error in units of image height.
    pub rms: f32,
    /// Per-LED RMS reprojection error (0 if not observed).
    pub led_error: Vec<f32>,
    /// Camera distance ÷ tree height used (None = orthographic).
    pub camera_ratio: Option<f32>,
    /// Observations rejected as outliers.
    pub rejected: usize,
    pub warnings: Vec<String>,
}

impl SolveResult {
    /// LEDs whose position was not directly measured.
    pub fn uncertain(&self) -> Vec<usize> {
        self.status
            .iter()
            .enumerate()
            .filter(|(_, s)| **s != LedStatus::Measured)
            .map(|(i, _)| i)
            .collect()
    }

    pub fn count(&self, status: LedStatus) -> usize {
        self.status.iter().filter(|s| **s == status).count()
    }
}

#[derive(Clone, Copy, Debug)]
struct Obs {
    led: usize,
    view: usize,
    p: f64,
    q: f64,
    wt: f64,
    active: bool,
    g: f64,
}

#[derive(Clone, Copy, Debug)]
struct View {
    ca: f64,
    sa: f64,
    s: f64,
    c: f64,
    delta: f64,
}

#[derive(Clone)]
struct Model {
    n: usize,
    obs: Vec<Obs>,
    views: Vec<View>,
    reference: usize,
    xyz: Vec<[f64; 3]>,
    has_v: Vec<bool>,
    has_h: Vec<bool>,
    prior: Vec<Option<[f64; 2]>>,
    /// Camera distance divided by tree height (None = orthographic).
    ratio: Option<f64>,
    breaks: Vec<usize>,
}

impl Model {
    fn new(views: &[ScanView], n: usize, breaks: &[usize]) -> Self {
        let mut obs = Vec::new();
        for (k, v) in views.iter().enumerate() {
            for (led, p) in v.points.iter().enumerate().take(n) {
                if let Some(p) = p {
                    let wt = if p.manual { 1.5 } else { (p.confidence as f64).clamp(0.2, 1.0) };
                    obs.push(Obs {
                        led,
                        view: k,
                        p: p.u as f64 * v.aspect.max(0.01) as f64,
                        q: -(p.v as f64),
                        wt,
                        active: true,
                        g: 1.0,
                    });
                }
            }
        }
        let counts: Vec<usize> = (0..views.len()).map(|k| obs.iter().filter(|o| o.view == k).count()).collect();
        let reference = counts.iter().enumerate().max_by_key(|(_, c)| **c).map(|(k, _)| k).unwrap_or(0);
        let view_params = views
            .iter()
            .enumerate()
            .map(|(k, v)| {
                let a = (v.angle as f64).to_radians();
                let mut ps: Vec<f64> = obs.iter().filter(|o| o.view == k).map(|o| o.p).collect();
                ps.sort_by(|a, b| a.total_cmp(b));
                let delta = ps.get(ps.len() / 2).copied().unwrap_or(0.5 * v.aspect as f64);
                View {
                    ca: a.cos(),
                    sa: a.sin(),
                    s: 1.0,
                    c: 0.0,
                    delta,
                }
            })
            .collect();
        Self {
            n,
            obs,
            views: view_params,
            reference,
            xyz: vec![[0.0; 3]; n],
            has_v: vec![false; n],
            has_h: vec![false; n],
            prior: vec![None; n],
            ratio: None,
            breaks: breaks.to_vec(),
        }
    }

    fn corrected_q(&self, o: &Obs) -> f64 {
        (o.q - Q_H) / o.g + Q_H
    }

    fn solve_vertical(&mut self) {
        for _ in 0..4 {
            let mut acc = vec![(0.0f64, 0.0f64); self.n];
            for o in self.obs.iter().filter(|o| o.active) {
                let v = self.views[o.view];
                let z = (self.corrected_q(o) - v.c) / v.s;
                acc[o.led].0 += z * o.wt;
                acc[o.led].1 += o.wt;
            }
            for i in 0..self.n {
                self.has_v[i] = acc[i].1 > 0.0;
                if self.has_v[i] {
                    self.xyz[i][2] = acc[i].0 / acc[i].1;
                }
            }
            for k in 0..self.views.len() {
                if k == self.reference {
                    continue;
                }
                let (mut sw, mut sz, mut sq, mut szz, mut szq) = (0.0, 0.0, 0.0, 0.0, 0.0);
                let mut count = 0;
                for o in self.obs.iter().filter(|o| o.active && o.view == k && self.has_v[o.led]) {
                    let z = self.xyz[o.led][2];
                    let q = self.corrected_q(o);
                    sw += o.wt;
                    sz += o.wt * z;
                    sq += o.wt * q;
                    szz += o.wt * z * z;
                    szq += o.wt * z * q;
                    count += 1;
                }
                if count < 4 {
                    continue;
                }
                let det = sw * szz - sz * sz;
                if det.abs() < 1e-12 {
                    continue;
                }
                let s = (sw * szq - sz * sq) / det;
                let c = (sq - s * sz) / sw;
                if s > 0.05 && s.is_finite() && c.is_finite() {
                    self.views[k].s = s;
                    self.views[k].c = c;
                }
            }
        }
    }

    fn solve_horizontal(&mut self, iters: usize) {
        for _ in 0..iters {
            // Per-LED normal equations.
            let mut a11 = vec![0.0f64; self.n];
            let mut a12 = vec![0.0f64; self.n];
            let mut a22 = vec![0.0f64; self.n];
            let mut b1 = vec![0.0f64; self.n];
            let mut b2 = vec![0.0f64; self.n];
            for o in self.obs.iter().filter(|o| o.active) {
                let v = self.views[o.view];
                let a = (o.p - v.delta) / (v.s * o.g);
                a11[o.led] += o.wt * v.ca * v.ca;
                a12[o.led] += o.wt * v.ca * v.sa;
                a22[o.led] += o.wt * v.sa * v.sa;
                b1[o.led] += o.wt * v.ca * a;
                b2[o.led] += o.wt * v.sa * a;
            }
            for i in 0..self.n {
                let tr = a11[i] + a22[i];
                if tr <= 0.0 {
                    self.has_h[i] = false;
                    continue;
                }
                let disc = ((a11[i] - a22[i]).powi(2) + 4.0 * a12[i] * a12[i]).sqrt();
                let lmin = 0.5 * (tr - disc);
                self.has_h[i] = lmin >= 0.1 * tr;
                let (lambda, px, py) = if self.has_h[i] {
                    (1e-9 * tr, 0.0, 0.0)
                } else {
                    match self.prior[i] {
                        Some(p) => (0.05 * tr, p[0], p[1]),
                        None => (1e-3 * tr, 0.0, 0.0),
                    }
                };
                let m11 = a11[i] + lambda;
                let m22 = a22[i] + lambda;
                let m12 = a12[i];
                let r1 = b1[i] + lambda * px;
                let r2 = b2[i] + lambda * py;
                let det = m11 * m22 - m12 * m12;
                if det.abs() < 1e-15 {
                    continue;
                }
                self.xyz[i][0] = (r1 * m22 - r2 * m12) / det;
                self.xyz[i][1] = (m11 * r2 - m12 * r1) / det;
            }
            // Re-centre the free translation on the well-measured LEDs.
            let (mut mx, mut my, mut cnt) = (0.0, 0.0, 0.0);
            for i in 0..self.n {
                if self.has_h[i] {
                    mx += self.xyz[i][0];
                    my += self.xyz[i][1];
                    cnt += 1.0;
                }
            }
            if cnt > 0.0 {
                mx /= cnt;
                my /= cnt;
                for p in self.xyz.iter_mut() {
                    p[0] -= mx;
                    p[1] -= my;
                }
                for p in self.prior.iter_mut().flatten() {
                    p[0] -= mx;
                    p[1] -= my;
                }
            }
            // Trunk column of every view.
            let mut acc = vec![(0.0f64, 0.0f64); self.views.len()];
            for o in self.obs.iter().filter(|o| o.active) {
                let v = self.views[o.view];
                let p = self.xyz[o.led];
                let a = p[0] * v.ca + p[1] * v.sa;
                acc[o.view].0 += o.wt * (o.p - v.s * a * o.g);
                acc[o.view].1 += o.wt;
            }
            for (v, (s, w)) in self.views.iter_mut().zip(acc) {
                if w > 0.0 {
                    v.delta = s / w;
                }
            }
        }
    }

    fn tree_height(&self) -> f64 {
        let mut zs: Vec<f64> = (0..self.n).filter(|&i| self.has_v[i]).map(|i| self.xyz[i][2]).collect();
        if zs.len() < 2 {
            return 1.0;
        }
        zs.sort_by(|a, b| a.total_cmp(b));
        let lo = zs[zs.len() / 100];
        let hi = zs[zs.len() - 1 - zs.len() / 100];
        (hi - lo).max(1e-3)
    }

    fn update_perspective(&mut self) {
        let dist = self.ratio.map(|r| r * self.tree_height());
        for o in self.obs.iter_mut() {
            o.g = match dist {
                Some(d) => {
                    let v = self.views[o.view];
                    let p = self.xyz[o.led];
                    let w = p[0] * v.sa - p[1] * v.ca;
                    d / (d - w).max(0.2 * d)
                }
                None => 1.0,
            };
        }
    }

    fn residual(&self, o: &Obs) -> (f64, f64) {
        let v = self.views[o.view];
        let p = self.xyz[o.led];
        let a = p[0] * v.ca + p[1] * v.sa;
        let ep = o.p - (v.delta + v.s * a * o.g);
        let eq = o.q - (Q_H + (v.s * p[2] + v.c - Q_H) * o.g);
        (ep, eq)
    }

    fn reject_outliers(&mut self, sigma: f64) -> usize {
        let mut mags: Vec<f64> = Vec::new();
        for o in self.obs.iter().filter(|o| o.active) {
            let (ep, eq) = self.residual(o);
            mags.push(ep.abs());
            mags.push(eq.abs());
        }
        if mags.len() < 10 {
            return 0;
        }
        mags.sort_by(|a, b| a.total_cmp(b));
        let robust = 1.4826 * mags[mags.len() / 2];
        let limit = (sigma * robust).max(0.004);
        let mut rejected = 0;
        for i in 0..self.obs.len() {
            if !self.obs[i].active {
                continue;
            }
            let (ep, eq) = self.residual(&self.obs[i]);
            if ep.abs().max(eq.abs()) > limit {
                self.obs[i].active = false;
                rejected += 1;
            }
        }
        rejected
    }

    fn update_priors(&mut self) {
        let bad: Vec<bool> = self.has_h.iter().map(|h| !h).collect();
        let mut pts: Vec<[f32; 3]> = self.xyz.iter().map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
        if !bad.iter().any(|b| *b) || bad.iter().all(|b| *b) {
            return;
        }
        fix::interpolate(&mut pts, &bad, &self.breaks);
        for i in 0..self.n {
            self.prior[i] = if bad[i] { Some([pts[i][0] as f64, pts[i][1] as f64]) } else { None };
        }
    }

    fn run(&mut self, sigma: f64) -> usize {
        let mut rejected = 0;
        for outer in 0..8 {
            self.solve_vertical();
            self.solve_horizontal(if outer == 0 { 30 } else { 12 });
            self.update_perspective();
            if outer == 2 || outer == 4 {
                rejected += self.reject_outliers(sigma);
            }
            if outer >= 1 {
                self.update_priors();
            }
        }
        self.solve_vertical();
        self.solve_horizontal(10);
        rejected
    }

    /// Robust (capped) error, comparable between models with different outlier sets.
    fn robust_cost(&self) -> f64 {
        let cap = 0.02f64;
        let mut sum = 0.0;
        let mut cnt = 0.0;
        for o in &self.obs {
            let (ep, eq) = self.residual(o);
            sum += (ep * ep).min(cap * cap) + (eq * eq).min(cap * cap);
            cnt += 1.0;
        }
        if cnt > 0.0 { (sum / cnt).sqrt() } else { 0.0 }
    }

    fn rms(&self) -> f64 {
        let mut sum = 0.0;
        let mut cnt = 0.0;
        for o in self.obs.iter().filter(|o| o.active) {
            let (ep, eq) = self.residual(o);
            sum += ep * ep + eq * eq;
            cnt += 2.0;
        }
        if cnt > 0.0 { (sum / cnt).sqrt() } else { 0.0 }
    }
}

/// Reconstruct GIFT coordinates for `led_count` LEDs from the views.
pub fn solve(views: &[ScanView], led_count: usize, opts: &SolveOptions) -> Result<SolveResult, String> {
    let usable: Vec<ScanView> = views.iter().filter(|v| v.detected() >= 3).cloned().collect();
    let mut warnings = Vec::new();
    if usable.len() < views.len() {
        warnings.push(format!("{} view(s) with fewer than 3 detections were ignored", views.len() - usable.len()));
    }
    if usable.len() < 2 {
        return Err("Need at least two scanned views from different angles (for example 0° and 90°).".into());
    }
    let distinct = usable.iter().any(|a| {
        usable.iter().any(|b| {
            let d = ((a.angle - b.angle).to_radians()).sin().abs();
            d > 0.5
        })
    });
    if !distinct {
        return Err(
            "All views are from the same or opposite directions, so depth cannot be measured. \
             Add a view turned by about 90°."
                .into(),
        );
    }
    if led_count == 0 {
        return Err("No LEDs to reconstruct".into());
    }

    let sigma = opts.outlier_sigma.max(1.5) as f64;
    let base = Model::new(&usable, led_count, &opts.chain_breaks);

    let solve_with = |ratio: Option<f64>| {
        let mut m = base.clone();
        m.ratio = ratio;
        let rejected = m.run(sigma);
        (m, rejected)
    };

    let (model, rejected) = match opts.perspective {
        Perspective::Off => solve_with(None),
        Perspective::Ratio(r) if r > 0.0 => solve_with(Some(r as f64)),
        Perspective::Ratio(_) => solve_with(None),
        Perspective::Auto => {
            // Search over kappa = tree height / camera distance (0 = orthographic).
            let eval = |kappa: f64| {
                let (m, r) = solve_with(if kappa <= 1e-6 { None } else { Some(1.0 / kappa) });
                (m.robust_cost(), m, r)
            };
            let candidates = [0.0, 0.12, 0.2, 0.28, 0.36, 0.45, 0.55, 0.7];
            let mut results: Vec<(f64, Model, usize)> = candidates.iter().map(|&k| eval(k)).collect();
            let best_i = (0..results.len())
                .min_by(|&a, &b| results[a].0.total_cmp(&results[b].0))
                .unwrap_or(0);
            let ortho_cost = results[0].0;
            if best_i == 0 {
                let (_, m, r) = results.swap_remove(0);
                (m, r)
            } else {
                // Golden-section refinement between the neighbouring candidates.
                let mut lo = candidates[best_i - 1];
                let mut hi = candidates[(best_i + 1).min(candidates.len() - 1)];
                if best_i == candidates.len() - 1 {
                    hi = candidates[best_i] + 0.15;
                }
                let gr = 0.618_033_988_75;
                let mut x1 = hi - gr * (hi - lo);
                let mut x2 = lo + gr * (hi - lo);
                let mut f1 = eval(x1);
                let mut f2 = eval(x2);
                for _ in 0..8 {
                    if f1.0 < f2.0 {
                        hi = x2;
                        x2 = x1;
                        f2 = f1;
                        x1 = hi - gr * (hi - lo);
                        f1 = eval(x1);
                    } else {
                        lo = x1;
                        x1 = x2;
                        f1 = f2;
                        x2 = lo + gr * (hi - lo);
                        f2 = eval(x2);
                    }
                }
                let best = if f1.0 < f2.0 { f1 } else { f2 };
                let (best_cost, m, r) = if best.0 < results[best_i].0 {
                    best
                } else {
                    results.swap_remove(best_i)
                };
                if best_cost > ortho_cost * 0.97 {
                    // Not convincingly better than orthographic; keep it simple.
                    let (_, m0, r0) = eval(0.0);
                    (m0, r0)
                } else {
                    (m, r)
                }
            }
        }
    };

    // Assemble positions and statuses.
    let n = led_count;
    let mut positions: Vec<[f32; 3]> =
        model.xyz.iter().map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect();
    let mut status: Vec<LedStatus> = (0..n)
        .map(|i| match (model.has_v[i], model.has_h[i]) {
            (true, true) => LedStatus::Measured,
            (true, false) => LedStatus::Partial,
            _ => LedStatus::Interpolated,
        })
        .collect();
    let missing: Vec<bool> = status.iter().map(|s| *s == LedStatus::Interpolated).collect();
    if missing.iter().all(|m| *m) {
        return Err("No LED was measured; check that the views contain detections".into());
    }
    if !fix::interpolate(&mut positions, &missing, &opts.chain_breaks) {
        warnings.push("A strip had no detected LEDs at all; its positions are placeholders".into());
    }

    if opts.fix_gaps {
        for i in fix::fix_outliers(&mut positions, &opts.chain_breaks, opts.gap_factor.max(1.5)) {
            if status[i] != LedStatus::Interpolated {
                status[i] = LedStatus::Fixed;
            }
        }
    }

    let mut led_error = vec![0.0f32; n];
    let mut counts = vec![0.0f32; n];
    for o in model.obs.iter().filter(|o| o.active) {
        let (ep, eq) = model.residual(o);
        led_error[o.led] += (ep * ep + eq * eq) as f32;
        counts[o.led] += 2.0;
    }
    for i in 0..n {
        if counts[i] > 0.0 {
            led_error[i] = (led_error[i] / counts[i]).sqrt();
        }
    }

    normalize_gift(&mut positions);

    let measured = status.iter().filter(|s| **s == LedStatus::Measured).count();
    if measured * 2 < n {
        warnings.push(format!(
            "Only {measured} of {n} LEDs were seen from two different directions; consider scanning another view"
        ));
    }
    Ok(SolveResult {
        positions,
        status,
        rms: model.rms() as f32,
        led_error,
        camera_ratio: model.ratio.map(|r| r as f32),
        rejected,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calib::ScanPoint;
    use crate::layout::Project;

    /// Project ground-truth positions into views with a pinhole camera.
    fn synth_views(truth: &[[f32; 3]], angles: &[f32], dist: f32, hide_back: bool) -> Vec<ScanView> {
        let fov = 50f32.to_radians();
        let aspect = 0.75;
        let cam_h = 1.6;
        angles
            .iter()
            .map(|&ang| {
                let a = ang.to_radians();
                let (ca, sa) = (a.cos(), a.sin());
                let mut v = ScanView::new(ang, aspect, truth.len());
                for (i, p) in truth.iter().enumerate() {
                    let lateral = p[0] * ca + p[1] * sa;
                    let w = p[0] * sa - p[1] * ca;
                    if hide_back && w < -0.4 && i % 3 != 0 {
                        continue;
                    }
                    let depth = dist - w;
                    let f = 0.5 / (fov / 2.0).tan();
                    let u = 0.5 + f * lateral / depth / aspect;
                    let vv = 0.5 - f * (p[2] - cam_h) / depth;
                    v.points[i] = Some(ScanPoint { u, v: vv, confidence: 1.0, manual: false });
                }
                v
            })
            .collect()
    }

    fn errors(a: &[[f32; 3]], b: &[[f32; 3]]) -> (f32, f32) {
        let mut e: Vec<f32> = a
            .iter()
            .zip(b)
            .map(|(p, q)| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt())
            .collect();
        e.sort_by(|x, y| x.total_cmp(y));
        (e[e.len() / 2], e[e.len() * 95 / 100])
    }

    #[test]
    fn orthographic_far_camera_is_exact() {
        let truth = Project::matt_parker_2021().leds;
        let views = synth_views(&truth, &[0.0, 90.0, 180.0, 270.0], 400.0, false);
        let r = solve(&views, truth.len(), &SolveOptions { perspective: Perspective::Off, fix_gaps: false, ..Default::default() }).unwrap();
        let (med, p95) = errors(&r.positions, &truth);
        assert!(med < 0.01 && p95 < 0.02, "median {med} p95 {p95}");
    }

    #[test]
    fn perspective_is_estimated() {
        let truth = Project::matt_parker_2021().leds;
        let views = synth_views(&truth, &[0.0, 90.0, 180.0, 270.0], 5.0, true);
        let ortho = solve(&views, truth.len(), &SolveOptions { perspective: Perspective::Off, fix_gaps: false, ..Default::default() }).unwrap();
        let auto = solve(&views, truth.len(), &SolveOptions { fix_gaps: false, ..Default::default() }).unwrap();
        let (m0, p0) = errors(&ortho.positions, &truth);
        let (m1, p1) = errors(&auto.positions, &truth);
        eprintln!("ortho median {m0:.4} p95 {p0:.4}; auto median {m1:.4} p95 {p1:.4} ratio {:?}", auto.camera_ratio);
        assert!(m1 < m0 * 0.6, "perspective should help: {m1} vs {m0}");
        assert!(m1 < 0.03, "median error {m1}");
        let ratio = auto.camera_ratio.expect("perspective chosen");
        assert!((ratio - 5.0 / 3.234).abs() < 0.3, "ratio {ratio}");
    }

    #[test]
    fn two_views_and_outliers() {
        let truth = crate::calib::sim::synthetic_tree(500, 5);
        let mut views = synth_views(&truth, &[0.0, 90.0], 400.0, false);
        // Corrupt a few detections (reflections) in one view.
        for i in [10usize, 200, 333] {
            if let Some(p) = views[1].points[i].as_mut() {
                p.u = (p.u + 0.3).min(1.0);
            }
        }
        // Hide some LEDs entirely.
        for v in views.iter_mut() {
            v.points[50] = None;
            v.points[51] = None;
        }
        let r = solve(&views, truth.len(), &SolveOptions { perspective: Perspective::Off, ..Default::default() }).unwrap();
        assert_eq!(r.status[50], LedStatus::Interpolated);
        let (med, _) = errors(&r.positions, &truth);
        assert!(med < 0.02, "median {med}");
        for i in [10usize, 200, 333] {
            let e = (0..3).map(|k| (r.positions[i][k] - truth[i][k]).powi(2)).sum::<f32>().sqrt();
            assert!(e < 0.35, "LED {i} error {e} status {:?}", r.status[i]);
        }
    }

    #[test]
    fn rejects_degenerate_views() {
        let truth = Project::matt_parker_2021().leds;
        let views = synth_views(&truth, &[0.0, 180.0], 100.0, false);
        assert!(solve(&views, truth.len(), &SolveOptions::default()).is_err());
        assert!(solve(&views[..1], truth.len(), &SolveOptions::default()).is_err());
    }
}
