//! Interactive 3D view of the tree: LEDs drawn as glowing sprites.
//!
//! Glow uses additive blending for free: egui blends premultiplied colours as
//! `src + dst * (1 - src_alpha)`, so a vertex colour with alpha 0 simply adds light.

use egui::{Color32, Mesh, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use xmastree_core::Rgb;
use xmastree_core::layout::Bounds;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Viewer {
    /// Radians around the trunk; 0 looks at the tree from -y (scan view 0).
    pub yaw: f32,
    /// Radians above the horizon.
    pub pitch: f32,
    pub zoom: f32,
    pub auto_rotate: bool,
    pub show_unlit: bool,
    pub glow: f32,
    #[serde(skip)]
    texture: Option<TextureHandle>,
    #[serde(skip)]
    pub hovered: Option<usize>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            yaw: 0.35,
            pitch: 0.18,
            zoom: 1.0,
            auto_rotate: true,
            show_unlit: true,
            glow: 1.0,
            texture: None,
            hovered: None,
        }
    }
}

/// Extra things to draw on top of the LEDs.
#[derive(Default)]
pub struct Overlay<'a> {
    /// LEDs to mark with a ring (e.g. uncertain positions).
    pub marked: &'a [usize],
    pub selected: Option<usize>,
    /// Text in the top-left corner.
    pub caption: Option<String>,
}

pub struct ViewerResponse {
    pub clicked: Option<usize>,
}

struct Projector {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    focal: f32,
    center: Pos2,
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Projector {
    fn new(bounds: &Bounds, rect: Rect, yaw: f32, pitch: f32, zoom: f32) -> Self {
        let c = bounds.center();
        let half_h = ((bounds.max[2] - bounds.min[2]) * 0.5).max(0.1);
        let half_w = ((bounds.max[0] - bounds.min[0]).max(bounds.max[1] - bounds.min[1]) * 0.5).max(0.1);
        let to_cam = [yaw.sin() * pitch.cos(), -yaw.cos() * pitch.cos(), pitch.sin()];
        let dist = half_h.max(half_w) * 3.4;
        let eye = [c[0] + to_cam[0] * dist, c[1] + to_cam[1] * dist, c[2] + to_cam[2] * dist];
        let fwd = [-to_cam[0], -to_cam[1], -to_cam[2]];
        let right = [yaw.cos(), yaw.sin(), 0.0];
        let up = [
            right[1] * fwd[2] - right[2] * fwd[1],
            right[2] * fwd[0] - right[0] * fwd[2],
            right[0] * fwd[1] - right[1] * fwd[0],
        ];
        // Fit the tree's height and width, with the tilt taken into account roughly.
        let extent_v = half_h * pitch.cos().abs() + half_w * pitch.sin().abs();
        let fit_v = rect.height() * 0.45 * (dist - half_w) / extent_v.max(1e-3);
        let fit_h = rect.width() * 0.45 * (dist - half_w) / half_w;
        Self {
            eye,
            right,
            up,
            fwd,
            focal: fit_v.min(fit_h) * zoom,
            center: rect.center(),
        }
    }

    /// Screen position and a perspective scale factor (1 at the tree centre).
    fn project(&self, p: [f32; 3], ref_depth: f32) -> Option<(Pos2, f32)> {
        let rel = [p[0] - self.eye[0], p[1] - self.eye[1], p[2] - self.eye[2]];
        let depth = dot(rel, self.fwd);
        if depth <= 0.05 {
            return None;
        }
        let x = dot(rel, self.right);
        let y = dot(rel, self.up);
        Some((
            self.center + vec2(self.focal * x / depth, -self.focal * y / depth),
            ref_depth / depth,
        ))
    }
}

fn glow_texture(ui: &Ui) -> TextureHandle {
    let n = 64usize;
    let mut px = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let dx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r2 = dx * dx + dy * dy;
            let v = (0.9 * (-r2 / (2.0 * 0.09 * 0.09)).exp() + 0.32 * (-r2 / (2.0 * 0.33 * 0.33)).exp()).min(1.0);
            let v = if r2 >= 1.0 { 0.0 } else { v * (1.0 - r2).powf(0.5) };
            let b = (v * 255.0) as u8;
            px.extend_from_slice(&[b, b, b, b]);
        }
    }
    let img = egui::ColorImage::from_rgba_premultiplied([n, n], &px);
    ui.ctx().load_texture("led-glow", img, TextureOptions::LINEAR)
}

impl Viewer {
    pub fn reset_view(&mut self) {
        let keep = (self.auto_rotate, self.show_unlit, self.glow);
        *self = Viewer::default();
        (self.auto_rotate, self.show_unlit, self.glow) = keep;
    }

    pub fn set_view(&mut self, yaw_deg: f32, pitch_deg: f32) {
        self.yaw = yaw_deg.to_radians();
        self.pitch = pitch_deg.to_radians();
        self.auto_rotate = false;
    }

    pub fn show(&mut self, ui: &mut Ui, positions: &[[f32; 3]], colors: &[Rgb], overlay: &Overlay) -> ViewerResponse {
        let size = ui.available_size().max(vec2(64.0, 64.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let tex = self.texture.get_or_insert_with(|| glow_texture(ui)).id();

        // Input.
        if response.dragged() {
            let d = response.drag_delta();
            self.yaw -= d.x * 0.008;
            self.pitch = (self.pitch + d.y * 0.008).clamp(-1.2, 1.45);
            self.auto_rotate = false;
        }
        if response.hovered() {
            let (zoom, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta().y));
            let factor = zoom * (scroll * 0.0025).exp();
            if (factor - 1.0).abs() > 1e-4 {
                self.zoom = (self.zoom * factor).clamp(0.3, 8.0);
            }
        }
        if response.double_clicked() {
            self.reset_view();
        }
        if self.auto_rotate {
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            self.yaw += dt * 0.3;
            ui.ctx().request_repaint();
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(9, 11, 18));
        if positions.is_empty() {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "No LEDs", egui::FontId::proportional(16.0), Color32::GRAY);
            return ViewerResponse { clicked: None };
        }

        let bounds = Bounds::of(positions);
        let proj = Projector::new(&bounds, rect, self.yaw, self.pitch, self.zoom);
        let c = bounds.center();
        let ref_depth = dot(
            [c[0] - proj.eye[0], c[1] - proj.eye[1], c[2] - proj.eye[2]],
            proj.fwd,
        );

        // Floor ring and trunk for orientation.
        let radius = Bounds::radius_of(positions).max(0.2);
        let ring: Vec<Pos2> = (0..=48)
            .filter_map(|k| {
                let a = k as f32 / 48.0 * std::f32::consts::TAU;
                proj.project([radius * a.cos(), radius * a.sin(), bounds.min[2]], ref_depth).map(|p| p.0)
            })
            .collect();
        painter.add(Shape::line(ring, Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 130, 160, 40))));
        if let (Some((a, _)), Some((b, _))) = (
            proj.project([0.0, 0.0, bounds.min[2]], ref_depth),
            proj.project([0.0, 0.0, bounds.max[2]], ref_depth),
        ) {
            painter.line_segment([a, b], Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 100, 80, 35)));
        }

        let base = (rect.height().min(rect.width()) / 26.0).clamp(7.0, 46.0) * self.zoom.sqrt() * self.glow;
        let mut mesh = Mesh::with_texture(tex);
        let mut screen: Vec<Option<Pos2>> = Vec::with_capacity(positions.len());
        for (i, p) in positions.iter().enumerate() {
            let Some((s, scale)) = proj.project(*p, ref_depth) else {
                screen.push(None);
                continue;
            };
            screen.push(Some(s));
            let col = colors.get(i).copied().unwrap_or_default();
            if col.is_black() {
                if self.show_unlit {
                    painter.circle_filled(s, (1.6 * scale).clamp(1.0, 3.0), Color32::from_rgb(58, 62, 74));
                }
                continue;
            }
            let half = base * scale * 0.5;
            let r = Rect::from_center_size(s, Vec2::splat(half * 2.0));
            mesh.add_rect_with_uv(
                r,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::from_rgba_premultiplied(col.r, col.g, col.b, 0),
            );
        }
        painter.add(Shape::mesh(mesh));

        for &i in overlay.marked {
            if let Some(Some(s)) = screen.get(i) {
                painter.circle_stroke(*s, 5.0, Stroke::new(1.2, Color32::from_rgb(255, 150, 40)));
            }
        }
        if let Some(sel) = overlay.selected {
            if let Some(Some(s)) = screen.get(sel) {
                painter.circle_stroke(*s, 9.0, Stroke::new(2.0, Color32::from_rgb(90, 200, 255)));
            }
        }

        // Hover / click picking.
        self.hovered = None;
        let mut clicked = None;
        if let Some(pointer) = response.hover_pos() {
            let mut best = (12.0f32 * 12.0, None);
            for (i, s) in screen.iter().enumerate() {
                if let Some(s) = s {
                    let d = (*s - pointer).length_sq();
                    if d < best.0 {
                        best = (d, Some(i));
                    }
                }
            }
            self.hovered = best.1;
        }
        if let Some(h) = self.hovered {
            if let Some(Some(s)) = screen.get(h) {
                painter.circle_stroke(*s, 7.0, Stroke::new(1.0, Color32::WHITE));
                let p = positions[h];
                let col = colors.get(h).copied().unwrap_or_default();
                let text = format!("LED {h}\n({:.2}, {:.2}, {:.2})\nrgb({}, {}, {})", p[0], p[1], p[2], col.r, col.g, col.b);
                painter.text(
                    *s + vec2(12.0, -12.0),
                    egui::Align2::LEFT_BOTTOM,
                    text,
                    egui::FontId::monospace(11.0),
                    Color32::from_rgb(220, 225, 235),
                );
            }
            if response.clicked() {
                clicked = Some(h);
            }
        }
        if let Some(caption) = &overlay.caption {
            painter.text(
                rect.left_top() + vec2(10.0, 8.0),
                egui::Align2::LEFT_TOP,
                caption,
                egui::FontId::proportional(13.0),
                Color32::from_rgb(170, 178, 195),
            );
        }
        ViewerResponse { clicked }
    }
}
