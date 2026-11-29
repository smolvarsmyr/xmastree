//! The "Scan" tab: locate every LED with a camera from several sides and solve for 3D.

use egui::{Color32, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use xmastree_core::calib::reconstruct::{LedStatus, Perspective, SolveOptions, solve};
use xmastree_core::calib::scan::{Phase, ScanSettings, Scanner};
use xmastree_core::calib::{ScanData, ScanView};
use xmastree_core::{Rgb, layout::normalize_gift};

use crate::app::{PerspectiveMode, Tab, XmasApp};
use crate::camera::{CameraChoice, list_devices};
use crate::viewer::Overlay;

impl XmasApp {
    pub fn scan_tab(&mut self, ui: &mut Ui) {
        self.scan_shortcuts(ui);
        if self.narrow {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let h = (ui.ctx().content_rect().height() * 0.45).max(220.0);
                    ui.allocate_ui(vec2(ui.available_width(), h), |ui| self.scan_center(ui));
                    // Scan buttons right under the picture, where your thumb is.
                    self.scanner_ui(ui);
                    ui.add_space(6.0);
                    self.scan_controls(ui);
                });
            });
        } else {
            egui::Panel::left("scan_panel").resizable(true).default_size(380.0).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.scan_controls(ui));
            });
            egui::CentralPanel::default().show(ui, |ui| {
                if self.scan.scanner.is_some() {
                    egui::Panel::bottom("scan_bar").show(ui, |ui| {
                        ui.add_space(4.0);
                        self.scanner_ui(ui);
                        ui.add_space(2.0);
                    });
                }
                self.scan_center(ui);
            });
        }
    }

    fn scan_shortcuts(&mut self, ui: &Ui) {
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let Some(sc) = &mut self.scan.scanner else { return };
        ui.input(|i| {
            if i.key_pressed(Key::Enter) {
                sc.accept();
            }
            if i.key_pressed(Key::S) {
                sc.skip();
            }
            if i.key_pressed(Key::R) {
                sc.retry();
            }
            if i.key_pressed(Key::B) || i.key_pressed(Key::Backspace) {
                sc.back();
            }
            if i.key_pressed(Key::Space) {
                if sc.phase() == Phase::Paused {
                    sc.resume();
                } else {
                    sc.pause();
                }
            }
        });
    }

    fn scan_controls(&mut self, ui: &mut Ui) {
        let n = self.project.controller_led_count();
        ui.heading("1. Camera");
        if n == 0 {
            ui.label(RichText::new("Add your light controllers in the Tree tab first (or a simulated tree to try it out).").color(Color32::from_rgb(255, 180, 80)));
            if ui.button("Go to the Tree tab").clicked() {
                self.s.tab = Tab::Tree;
            }
        }
        self.camera_picker(ui);
        ui.add_space(10.0);

        ui.heading("2. Scan each side");
        ui.label(
            RichText::new(
                "Keep the camera still and the room fairly dark. Scan a view, then turn the tree 90° clockwise \
                 (seen from above) — or walk 90° counter-clockwise around it — and scan the next. Four views \
                 (0°, 90°, 180°, 270°) find almost every LED.",
            )
            .weak(),
        );
        self.views_ui(ui, n);
        ui.add_space(6.0);
        ui.add_space(6.0);
        egui::CollapsingHeader::new("Scan settings").show(ui, |ui| scan_settings_ui(ui, &mut self.s.scan));
        ui.add_space(10.0);

        ui.heading("3. Compute 3D positions");
        self.solve_ui(ui, n);
    }

    fn camera_picker(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let current = self.s.camera.label();
            let mut choice = self.s.camera.clone();
            egui::ComboBox::from_id_salt("camera").selected_text(current).width(220.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, CameraChoice::Simulated, "Simulated tree (demo)");
                ui.selectable_value(&mut choice, CameraChoice::default(), "Default camera");
                for (id, name) in &self.scan.devices {
                    let c = CameraChoice::Device { id: Some(id.clone()), name: name.clone() };
                    ui.selectable_value(&mut choice, c, name);
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let net = CameraChoice::Network { url: self.s.network_camera_url.clone() };
                    ui.selectable_value(&mut choice, net, "Network / phone camera (URL)");
                }
            });
            if ui.small_button("⟳").on_hover_text("Look for cameras").clicked() {
                self.scan.devices = list_devices();
                #[cfg(target_arch = "wasm32")]
                crate::camera::web::refresh_devices(self.ctx.clone());
            }
            if choice != self.s.camera {
                self.s.camera = choice;
                if self.scan.camera.is_some() {
                    self.open_camera();
                }
            }
        });
        #[cfg(target_arch = "wasm32")]
        {
            let known = list_devices();
            if known.len() != self.scan.devices.len() {
                self.scan.devices = known;
            }
        }
        if let CameraChoice::Network { url } = &mut self.s.camera {
            ui.horizontal(|ui| {
                ui.label("URL");
                if ui.text_edit_singleline(url).lost_focus() {
                    self.s.network_camera_url = url.clone();
                }
            });
            ui.label(
                RichText::new(
                    "A JPEG snapshot or MJPEG stream from a phone camera app, e.g. http://PHONE-IP:8080/shot.jpg (IP Webcam) \
                     or http://PHONE-IP:4747/video (DroidCam).",
                )
                .weak()
                .small(),
            );
        }
        ui.horizontal(|ui| {
            if self.scan.camera.is_none() {
                if ui.button("▶ Start camera").clicked() {
                    if let CameraChoice::Network { url } = &self.s.camera {
                        self.s.network_camera_url = url.clone();
                    }
                    self.open_camera();
                    if self.scan.devices.is_empty() {
                        self.scan.devices = list_devices();
                    }
                }
            } else if ui.button("⏹ Stop camera").clicked() {
                self.close_camera();
            }
            if let Some(cam) = &self.scan.camera {
                ui.label(RichText::new(cam.status()).weak());
            }
        });
    }

    fn views_ui(&mut self, ui: &mut Ui, n: usize) {
        let scanning_idx = self.scan.scanner.as_ref().filter(|s| s.is_active()).and(self.scan.view_index);
        let views: Vec<(f32, usize, usize)> = self
            .project
            .scan
            .as_ref()
            .map(|s| s.views.iter().map(|v| (v.angle, v.detected(), v.points.len())).collect())
            .unwrap_or_default();
        let mut start: Option<(usize, bool)> = None;
        let mut remove: Option<usize> = None;
        for (i, (angle, found, total)) in views.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                let active = scanning_idx == Some(i);
                let label = format!("View {}: {:.0}°", i + 1, angle);
                ui.label(if active { RichText::new(label).strong().color(Color32::from_rgb(120, 200, 255)) } else { RichText::new(label).strong() });
                ui.label(format!("{found}/{} found", (*total).max(n)));
                ui.add_enabled_ui(scanning_idx.is_none() && n > 0, |ui| {
                    if ui.small_button("Scan").on_hover_text("Scan all LEDs again from this side").clicked() {
                        start = Some((i, false));
                    }
                    if ui.small_button("Scan missing").on_hover_text("Only the LEDs not found yet").clicked() {
                        start = Some((i, true));
                    }
                    if ui.small_button("🗑").clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            if let Some(s) = &mut self.project.scan {
                s.views.remove(i);
            }
        }
        if let Some((i, missing)) = start {
            self.start_scan(i, missing, None);
        }
        ui.horizontal(|ui| {
            ui.label("New view at");
            ui.add(egui::DragValue::new(&mut self.scan.new_view_angle).range(0.0..=359.0).suffix("°").speed(1.0));
            let can = scanning_idx.is_none() && n > 0;
            if ui.add_enabled(can, egui::Button::new("➕ Scan new view")).clicked() {
                let aspect = if self.scan.frame_size[1] > 0 { self.scan.frame_size[0] as f32 / self.scan.frame_size[1] as f32 } else { 16.0 / 9.0 };
                let scan = self.project.scan.get_or_insert_with(ScanData::default);
                scan.views.push(ScanView::new(self.scan.new_view_angle, aspect, n));
                let idx = scan.views.len() - 1;
                self.scan.new_view_angle = (self.scan.new_view_angle + 90.0) % 360.0;
                self.start_scan(idx, false, None);
            }
        });
    }

    /// Begin scanning view `idx`: all LEDs, only missing ones, or an explicit list.
    pub fn start_scan(&mut self, idx: usize, only_missing: bool, leds: Option<Vec<usize>>) {
        let n = self.project.controller_led_count();
        if n == 0 {
            return self.toast_error("Add a light controller first (Tree tab)");
        }
        if self.scan.camera.is_none() {
            self.open_camera();
        }
        let Some(view) = self.project.scan.as_mut().and_then(|s| s.views.get_mut(idx)) else { return };
        if view.points.len() < n {
            view.points.resize(n, None);
        }
        let mut settings = self.s.scan.clone();
        let order: Vec<usize> = match leds {
            Some(list) => {
                settings.auto_advance = false;
                list
            }
            None if only_missing => (0..n).filter(|&i| view.points[i].is_none()).collect(),
            None => (0..n).collect(),
        };
        let mut sc = Scanner::new(view.clone(), settings);
        sc.start(order);
        self.scan.scanner = Some(sc);
        self.scan.view_index = Some(idx);
        self.scan.last_progress = 0;
        self.scan.result = None;
    }

    fn scanner_ui(&mut self, ui: &mut Ui) {
        let Some(sc) = &mut self.scan.scanner else { return };
        egui::Frame::group(ui.style()).show(ui, |ui| {
            let (done, total) = sc.progress();
            let phase = sc.phase();
            ui.add(egui::ProgressBar::new(if total == 0 { 1.0 } else { done as f32 / total as f32 }).text(format!("{done} / {total}")));
            ui.label(&sc.status);
            if self.scan.pending_gen.is_some() && self.now - self.scan.pending_since > 3.0 {
                ui.label(
                    RichText::new("Waiting for the lights to respond… check the controller connection in the Tree tab.")
                        .color(Color32::from_rgb(255, 180, 80)),
                );
            }
            // Short labels on phones; keyboard shortcuts only matter on desktop.
            let narrow = self.narrow;
            let label = |long: &'static str, short: &'static str| if narrow { short } else { long };
            ui.horizontal_wrapped(|ui| {
                let review = phase == Phase::Review;
                let active = sc.is_active();
                let accept = egui::Button::new(RichText::new(label("✔ Accept (Enter)", "✔ Accept")).strong());
                if ui.add_enabled(review, accept).clicked() {
                    sc.accept();
                }
                if ui.add_enabled(active, egui::Button::new(label("⏭ Skip / hidden (S)", "⏭ Skip"))).clicked() {
                    sc.skip();
                }
                if ui.add_enabled(active, egui::Button::new(label("⟳ Retry (R)", "⟳ Retry"))).clicked() {
                    sc.retry();
                }
                if ui.add_enabled(active || phase == Phase::Done, egui::Button::new(label("⏮ Back (B)", "⏮ Back"))).clicked() {
                    sc.back();
                }
                match phase {
                    Phase::Paused => {
                        if ui.button(label("▶ Resume (Space)", "▶ Resume")).clicked() {
                            sc.resume();
                        }
                    }
                    _ if active => {
                        if ui.button(label("⏸ Pause (Space)", "⏸ Pause")).clicked() {
                            sc.pause();
                        }
                    }
                    _ => {}
                }
                if (active || phase == Phase::Paused) && ui.button("⏹ Stop").clicked() {
                    sc.stop();
                }
            });
            if matches!(phase, Phase::Review | Phase::Lit) {
                ui.label(RichText::new(if narrow { "Tap the LED in the picture to place it by hand." } else { "Click the LED in the camera image to place it by hand." }).weak());
            }
            ui.checkbox(&mut self.scan.show_diff, "Show what changed (difference image)");
        });
    }

    fn solve_ui(&mut self, ui: &mut Ui, n: usize) {
        let views = self.project.scan.as_ref().map_or(0, |s| s.views.iter().filter(|v| v.detected() > 0).count());
        ui.horizontal_wrapped(|ui| {
            ui.label("Perspective");
            egui::ComboBox::from_id_salt("persp")
                .selected_text(match self.s.solve.perspective {
                    PerspectiveMode::Auto => "Auto-detect",
                    PerspectiveMode::Off => "Off (far camera)",
                    PerspectiveMode::Manual => "Manual",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.s.solve.perspective, PerspectiveMode::Auto, "Auto-detect");
                    ui.selectable_value(&mut self.s.solve.perspective, PerspectiveMode::Off, "Off (far camera)");
                    ui.selectable_value(&mut self.s.solve.perspective, PerspectiveMode::Manual, "Manual");
                });
            if self.s.solve.perspective == PerspectiveMode::Manual {
                ui.add(egui::DragValue::new(&mut self.s.solve.ratio).range(0.5..=50.0).speed(0.05).prefix("distance ÷ height "));
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.s.solve.fix_gaps, "Repair outliers along the string");
            if self.s.solve.fix_gaps {
                ui.add(egui::DragValue::new(&mut self.s.solve.gap_factor).range(1.5..=6.0).speed(0.05).prefix("× spacing "));
            }
        });
        let can = views >= 2 && !self.is_scanning();
        if ui
            .add_enabled(can, egui::Button::new(RichText::new("⚙ Compute 3D positions").strong()))
            .on_disabled_hover_text("Scan at least two views from different angles first")
            .clicked()
        {
            self.run_solve(n);
        }
        if let Some(e) = &self.scan.solve_error {
            ui.label(RichText::new(e).color(Color32::from_rgb(255, 120, 100)));
        }
        let Some(r) = &self.scan.result else { return };
        let px = self.scan.frame_size[1].max(1) as f32;
        ui.label(format!(
            "Measured {} · partly measured {} · interpolated {} · repaired {}",
            r.count(LedStatus::Measured),
            r.count(LedStatus::Partial),
            r.count(LedStatus::Interpolated),
            r.count(LedStatus::Fixed)
        ));
        ui.label(
            RichText::new(format!(
                "Fit error {:.1} px{}{}",
                r.rms * px,
                r.camera_ratio.map(|c| format!(" · camera distance ≈ {c:.1}× tree height")).unwrap_or_default(),
                if r.rejected > 0 { format!(" · {} detections ignored as outliers", r.rejected) } else { String::new() }
            ))
            .weak(),
        );
        for w in &r.warnings {
            ui.label(RichText::new(format!("⚠ {w}")).color(Color32::from_rgb(255, 180, 80)));
        }
        let mut apply = false;
        let mut mirror = false;
        ui.horizontal_wrapped(|ui| {
            apply = ui.button(RichText::new("✔ Use these positions").strong()).clicked();
            mirror = ui.button("Mirror").on_hover_text("If the tree looks mirrored (turned the other way between views)").clicked();
        });
        if mirror {
            if let Some(r) = &mut self.scan.result {
                for p in r.positions.iter_mut() {
                    p[0] = -p[0];
                }
                normalize_gift(&mut r.positions);
            }
        }
        if apply {
            let r = self.scan.result.as_ref().unwrap();
            self.project.leds = r.positions.clone();
            self.project.uncertain = r.uncertain();
            self.toast(format!("Saved {} LED positions to the tree", self.project.leds.len()));
        }
        self.review_list(ui);
    }

    /// Used by the development tour (desktop only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run_solve_public(&mut self, n: usize) {
        self.run_solve(n);
    }

    fn run_solve(&mut self, n: usize) {
        let Some(scan) = &self.project.scan else { return };
        let n = n.max(scan.views.iter().map(|v| v.points.len()).max().unwrap_or(0));
        let opts = SolveOptions {
            perspective: match self.s.solve.perspective {
                PerspectiveMode::Auto => Perspective::Auto,
                PerspectiveMode::Off => Perspective::Off,
                PerspectiveMode::Manual => Perspective::Ratio(self.s.solve.ratio),
            },
            outlier_sigma: self.s.solve.outlier_sigma,
            chain_breaks: self.project.chain_breaks(),
            fix_gaps: self.s.solve.fix_gaps,
            gap_factor: self.s.solve.gap_factor,
        };
        match solve(&scan.views, n, &opts) {
            Ok(r) => {
                self.scan.result = Some(r);
                self.scan.solve_error = None;
            }
            Err(e) => {
                self.scan.result = None;
                self.scan.solve_error = Some(e);
            }
        }
    }

    fn review_list(&mut self, ui: &mut Ui) {
        let Some(r) = &self.scan.result else { return };
        let uncertain = r.uncertain();
        if uncertain.is_empty() {
            return;
        }
        let status = r.status.clone();
        egui::CollapsingHeader::new(format!("Check {} estimated LEDs", uncertain.len())).show(ui, |ui| {
            ui.label(RichText::new("Click an LED to select it, light it on the tree, or scan it again by hand.").weak());
            ui.horizontal_wrapped(|ui| {
                for i in uncertain.iter().take(400) {
                    let color = match status[*i] {
                        LedStatus::Interpolated => Color32::from_rgb(255, 110, 90),
                        LedStatus::Fixed => Color32::from_rgb(255, 170, 60),
                        _ => Color32::from_rgb(240, 220, 90),
                    };
                    if ui.selectable_label(self.scan.selected_led == Some(*i), RichText::new(i.to_string()).color(color)).clicked() {
                        self.scan.selected_led = Some(*i);
                    }
                }
            });
        });
        if let Some(sel) = self.scan.selected_led {
            if sel < status.len() {
                self.selected_led_ui(ui, sel, status[sel]);
            }
        }
    }

    fn selected_led_ui(&mut self, ui: &mut Ui, led: usize, status: LedStatus) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(RichText::new(format!("LED {led}: {status:?}")).strong());
            if let Some(scan) = &self.project.scan {
                for (k, v) in scan.views.iter().enumerate() {
                    let seen = match v.points.get(led).copied().flatten() {
                        Some(p) => format!("seen ({:.0}%{})", p.confidence * 100.0, if p.manual { ", placed by hand" } else { "" }),
                        None => "not seen".into(),
                    };
                    ui.label(format!("View {} ({:.0}°): {seen}", k + 1, v.angle));
                }
            }
            let views = self.project.scan.as_ref().map_or(0, |s| s.views.len());
            ui.horizontal_wrapped(|ui| {
                if ui.button("💡 Light it").clicked() {
                    let n = self.project.controller_led_count();
                    let mut colors = vec![Rgb::BLACK; n.max(led + 1)];
                    colors[led] = Rgb::WHITE;
                    self.playback.set_static(format!("LED {led}"), colors);
                    self.s.live_output = true;
                    let c = self.playback.colors.clone();
                    self.output.send(&c);
                }
                for k in 0..views {
                    if ui
                        .add_enabled(!self.is_scanning(), egui::Button::new(format!("Rescan in view {}", k + 1)))
                        .on_hover_text("Turn the tree to that view first")
                        .clicked()
                    {
                        self.start_scan(k, false, Some(vec![led]));
                    }
                }
            });
        });
    }

    fn scan_center(&mut self, ui: &mut Ui) {
        // After solving (and when not scanning), show the 3D result.
        let scanning = self.scan.scanner.as_ref().is_some_and(|s| s.is_active() || s.phase() == Phase::Paused);
        if let (Some(r), false) = (&self.scan.result, scanning) {
            let colors: Vec<Rgb> = r
                .status
                .iter()
                .map(|s| match s {
                    LedStatus::Measured => Rgb::new(255, 230, 190),
                    LedStatus::Partial => Rgb::new(255, 220, 60),
                    LedStatus::Fixed => Rgb::new(255, 140, 30),
                    LedStatus::Interpolated => Rgb::new(255, 50, 40),
                })
                .collect();
            let positions = r.positions.clone();
            let marked = r.uncertain();
            let resp = self.s.viewer.show(
                ui,
                &positions,
                &colors,
                &Overlay {
                    marked: &marked,
                    selected: self.scan.selected_led,
                    caption: Some("Result: white = measured, yellow = partly, orange = repaired, red = interpolated".into()),
                },
            );
            if let Some(i) = resp.clicked {
                self.scan.selected_led = Some(i);
            }
            return;
        }
        let Some(tex) = &self.scan.texture else {
            ui.centered_and_justified(|ui| {
                ui.label(if self.scan.camera.is_some() { "Waiting for the camera…" } else { "Start the camera to begin" });
            });
            return;
        };
        let avail = ui.available_rect_before_wrap();
        let [w, h] = tex.size();
        let scale = (avail.width() / w as f32).min(avail.height() / h as f32);
        let size = vec2(w as f32 * scale, h as f32 * scale);
        let rect = Rect::from_center_size(avail.center(), size);
        let resp = ui.allocate_rect(rect, Sense::click());
        let painter = ui.painter_at(avail);
        painter.image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let to_screen = |u: f32, v: f32| -> Pos2 { pos2(rect.min.x + u * rect.width(), rect.min.y + v * rect.height()) };

        if let Some(sc) = &mut self.scan.scanner {
            for p in sc.view.points.iter().flatten() {
                let c = if p.manual { Color32::from_rgb(80, 200, 255) } else { Color32::from_rgba_unmultiplied(80, 255, 120, 160) };
                painter.circle_filled(to_screen(p.u, p.v), 2.2, c);
            }
            if let (Some(d), Some(led)) = (sc.detection, sc.current_led()) {
                let s = to_screen(d.u, d.v);
                let col = if d.confidence >= sc.settings.min_confidence { Color32::from_rgb(120, 255, 120) } else { Color32::from_rgb(255, 210, 60) };
                painter.circle_stroke(s, 10.0, Stroke::new(2.0, col));
                painter.line_segment([s - vec2(16.0, 0.0), s - vec2(6.0, 0.0)], Stroke::new(1.5, col));
                painter.line_segment([s + vec2(6.0, 0.0), s + vec2(16.0, 0.0)], Stroke::new(1.5, col));
                painter.text(
                    s + vec2(14.0, -14.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("LED {led} · {:.0}%", d.confidence * 100.0),
                    egui::FontId::proportional(14.0),
                    col,
                );
            }
            if matches!(sc.phase(), Phase::Review | Phase::Lit) {
                if let Some(pos) = resp.hover_pos() {
                    painter.circle_stroke(pos, 8.0, Stroke::new(1.0, Color32::WHITE));
                }
                if resp.clicked() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let u = (pos.x - rect.min.x) / rect.width();
                        let v = (pos.y - rect.min.y) / rect.height();
                        sc.accept_at(u, v);
                    }
                }
            }
            let msg = match sc.phase() {
                Phase::Review => Some("Accept (Enter), click the right spot, or skip (S)"),
                Phase::Paused => Some("Paused"),
                Phase::Done => Some("View complete — turn the tree and scan the next view"),
                _ => None,
            };
            if let Some(m) = msg {
                painter.text(rect.center_top() + vec2(0.0, 12.0), egui::Align2::CENTER_TOP, m, egui::FontId::proportional(16.0), Color32::WHITE);
            }
        }
    }
}

fn scan_settings_ui(ui: &mut Ui, s: &mut ScanSettings) {
    egui::Grid::new("scan_settings").num_columns(2).show(ui, |ui| {
        ui.label("Measure camera delay").on_hover_text(
            "At the start of each view, light all LEDs dimly and time how long the camera takes to show it",
        );
        ui.checkbox(&mut s.measure_latency, "and set the wait automatically");
        ui.end_row();
        ui.label("Wait after lighting").on_hover_text("Allow for network and camera delay before using a frame");
        ui.add_enabled(!s.measure_latency, egui::DragValue::new(&mut s.settle_ms).range(50..=3000).suffix(" ms"));
        ui.end_row();
        ui.label("Advance automatically");
        ui.checkbox(&mut s.auto_advance, "when confident");
        ui.end_row();
        ui.label("Confidence needed");
        ui.add(egui::Slider::new(&mut s.min_confidence, 0.1..=1.0));
        ui.end_row();
        ui.label("Stop when not found");
        ui.checkbox(&mut s.pause_on_miss, "");
        ui.end_row();
        ui.label("Refresh dark frame every");
        ui.add(egui::DragValue::new(&mut s.dark_refresh).range(0..=500).suffix(" LEDs"));
        ui.end_row();
        ui.label("Brightness threshold");
        ui.add(egui::DragValue::new(&mut s.min_peak).range(5.0..=200.0));
        ui.end_row();
        ui.label("Processing width");
        ui.add(egui::DragValue::new(&mut s.max_width).range(160..=1920).suffix(" px"));
        ui.end_row();
        ui.label("LED colour");
        let mut c = [s.color.r, s.color.g, s.color.b];
        if ui.color_edit_button_srgb(&mut c).changed() {
            s.color = Rgb::new(c[0], c[1], c[2]);
        }
        ui.end_row();
    });
    if ui.button("Reset to defaults").clicked() {
        *s = ScanSettings::default();
    }
}
